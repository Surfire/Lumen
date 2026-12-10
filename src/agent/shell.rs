//! Controlled cross-platform shell execution (`run_shell`, L2).
//!
//! Safety guarantees:
//! - Strips Lumen internal secrets from child environment; never passes LLM API keys.
//! - macOS: sets `setpgid(0, 0)` for clean subtree kill AND Darwin kernel
//!   `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, OFF)`
//!   in `pre_exec` so subprocesses never silently hydrate iCloud/OneDrive placeholders.
//! - Windows: spawns with `CREATE_NO_WINDOW` (zero stray console flashes) and binds
//!   the child to a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so cancellation
//!   or timeout terminates the entire process tree.

use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_CAPTURED_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct ShellExecResult {
    pub output: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub truncated: bool,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
}

pub fn run_controlled_shell<F>(
    command: &str,
    cwd: &Path,
    timeout_secs: u64,
    cancel: &AtomicBool,
    on_output: F,
) -> Result<ShellExecResult>
where
    F: Fn(&str) + Send + Sync + 'static,
{
    let trimmed = command.trim();
    ensure!(!trimmed.is_empty(), "shell command must not be empty");
    ensure!(
        !trimmed.bytes().any(|b| b == 0),
        "shell command contains interior NUL byte"
    );
    let cwd_meta = std::fs::symlink_metadata(cwd)
        .with_context(|| format!("working directory does not exist: {}", cwd.display()))?;
    ensure!(
        cwd_meta.is_dir() && !cwd_meta.file_type().is_symlink(),
        "working directory must be a regular local directory: {}",
        cwd.display()
    );
    ensure!(
        crate::platform::availability(cwd, &cwd_meta) != "placeholder",
        "working directory is a cloud-only placeholder: {}",
        cwd.display()
    );

    let mut cmd = if let Some(direct) = crate::agent::policy::parse_direct_readonly_command(trimmed)
    {
        build_direct_readonly_command(&direct, cwd)
    } else {
        build_platform_shell(trimmed, cwd)
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("LUMEN_EMBEDDING_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY");

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setpgid` and `setiopolicy_np` are async-signal-safe syscalls executed
        // inside the forked child immediately before `exec`.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setpgid(0, 0);
                #[cfg(target_os = "macos")]
                {
                    // IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES (3), IOPOL_SCOPE_PROCESS (0), OFF (1).
                    let _ = setiopolicy_np(3, 0, 1);
                }
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn().context("failed to spawn shell command")?;
    let child_pid = child.id();

    #[cfg(windows)]
    let _win_job = win_job::JobGuard::attach(&child);

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let captured = Arc::new(Mutex::new((String::new(), false)));
    let callback = Arc::new(on_output);

    let spawn_reader = |reader: Option<Box<dyn Read + Send>>,
                        captured: Arc<Mutex<(String, bool)>>,
                        callback: Arc<F>| {
        reader.map(|mut r| {
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut decoder = Utf8StreamDecoder::new();
                let emit_chunk = |text: &str| {
                    if text.is_empty() {
                        return;
                    }
                    callback(text);
                    let mut guard = captured.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.0.len() < MAX_CAPTURED_BYTES {
                        let remaining = MAX_CAPTURED_BYTES - guard.0.len();
                        if text.len() <= remaining {
                            guard.0.push_str(text);
                        } else {
                            let mut cut = remaining;
                            while cut > 0 && !text.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            guard.0.push_str(&text[..cut]);
                            guard.1 = true;
                        }
                    } else {
                        guard.1 = true;
                    }
                };
                loop {
                    match r.read(&mut buf) {
                        Ok(0) => {
                            let tail = decoder.finish();
                            emit_chunk(&tail);
                            break;
                        }
                        Ok(n) => {
                            let text = decoder.push(&buf[..n]);
                            emit_chunk(&text);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            let tail = decoder.finish();
                            emit_chunk(&tail);
                            break;
                        }
                    }
                }
            })
        })
    };

    let t_out = spawn_reader(
        stdout.map(|s| Box::new(s) as Box<dyn Read + Send>),
        captured.clone(),
        callback.clone(),
    );
    let t_err = spawn_reader(
        stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
        captured.clone(),
        callback,
    );

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(5, 600));
    let mut timed_out = false;
    let mut cancelled = false;
    let mut exit_code: Option<i32> = None;

    loop {
        if cancel.load(Ordering::Acquire) {
            cancelled = true;
            terminate_process_tree(child_pid, &mut child);
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    terminate_process_tree(child_pid, &mut child);
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
            Err(_) => {
                terminate_process_tree(child_pid, &mut child);
                break;
            }
        }
    }

    #[cfg(windows)]
    drop(_win_job);

    if let Some(h) = t_out {
        let _ = h.join();
    }
    if let Some(h) = t_err {
        let _ = h.join();
    }

    let (output, truncated) = {
        let guard = captured.lock().unwrap_or_else(|e| e.into_inner());
        (guard.0.clone(), guard.1)
    };

    Ok(ShellExecResult {
        output,
        exit_code,
        timed_out,
        cancelled,
        truncated,
    })
}

#[cfg(not(windows))]
fn augmented_unix_path() -> String {
    let existing_path = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    for dir in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ] {
        if !existing_path.split(':').any(|p| p == dir) {
            parts.push(dir.to_owned());
        }
    }
    if !existing_path.is_empty() {
        parts.push(existing_path);
    }
    parts.join(":")
}

#[cfg(not(windows))]
fn resolve_direct_program(program: &str, search_path: &str) -> std::path::PathBuf {
    if program.contains('/') {
        return std::path::PathBuf::from(program);
    }
    for dir in search_path.split(':').filter(|d| !d.is_empty()) {
        let candidate = Path::new(dir).join(program);
        if candidate.is_file() {
            return candidate;
        }
    }
    std::path::PathBuf::from(program)
}

fn build_direct_readonly_command(
    direct: &crate::agent::policy::DirectReadonlyCommand,
    cwd: &Path,
) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new(&direct.program);
        cmd.args(&direct.args)
            .current_dir(cwd)
            .creation_flags(CREATE_NO_WINDOW);
        for (k, v) in &direct.env_overrides {
            cmd.env(k, v);
        }
        cmd
    }
    #[cfg(not(windows))]
    {
        let search_path = augmented_unix_path();
        let resolved = resolve_direct_program(&direct.program, &search_path);
        let mut cmd = Command::new(resolved);
        cmd.args(&direct.args)
            .current_dir(cwd)
            .env("PATH", search_path)
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("DEBIAN_FRONTEND", "noninteractive");
        for (k, v) in &direct.env_overrides {
            cmd.env(k, v);
        }
        cmd
    }
}

fn build_platform_shell(command: &str, cwd: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-InputFormat",
            "None",
            "-Command",
            command,
        ])
        .current_dir(cwd)
        .creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let shell = if Path::new("/bin/zsh").is_file() {
            "/bin/zsh"
        } else {
            "/bin/sh"
        };
        let mut cmd = Command::new(shell);
        cmd.args(["-c", command]);
        cmd.current_dir(cwd);
        // Ensure standard Homebrew & user bin paths are visible even from GUI-launched .app bundles.
        cmd.env("PATH", augmented_unix_path());
        cmd.env("HOMEBREW_NO_AUTO_UPDATE", "1");
        cmd.env("DEBIAN_FRONTEND", "noninteractive");
        cmd
    }
}

/// Incremental UTF-8 decoder that carries incomplete trailing multi-byte sequences
/// (1..=3 bytes) across fixed-size pipe reads so CJK/emoji output never splits into U+FFFD.
#[derive(Default)]
pub struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        let mut combined;
        let data: &[u8] = if self.pending.is_empty() {
            chunk
        } else {
            combined = std::mem::take(&mut self.pending);
            combined.extend_from_slice(chunk);
            &combined
        };
        let mut out = String::with_capacity(data.len());
        let mut offset = 0usize;
        while offset < data.len() {
            match std::str::from_utf8(&data[offset..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0 {
                        // SAFETY: `from_utf8` verified `data[offset..offset + valid_len]` is valid UTF-8.
                        out.push_str(
                            std::str::from_utf8(&data[offset..offset + valid_len])
                                .unwrap_or_default(),
                        );
                    }
                    offset += valid_len;
                    if let Some(bad_len) = err.error_len() {
                        out.push('\u{FFFD}');
                        offset += bad_len;
                    } else {
                        // Incomplete trailing multi-byte UTF-8 sequence: carry into next read.
                        self.pending.extend_from_slice(&data[offset..]);
                        break;
                    }
                }
            }
        }
        out
    }

    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let rem = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&rem).into_owned()
    }
}

pub(crate) fn terminate_process_tree(pid: u32, child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = i32::try_from(pid).ok().filter(|&p| p > 0).map(|p| -p);
        if let Some(pg) = pgid {
            unsafe {
                let _ = libc::kill(pg, libc::SIGTERM);
            }
        }
        let grace = Instant::now() + Duration::from_millis(800);
        let mut child_reaped = false;
        while Instant::now() < grace {
            if let Ok(Some(_)) = child.try_wait() {
                child_reaped = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        // Always sweep the entire process group with SIGKILL even after the direct child
        // exits, so wrapper-spawned grandchildren (`npx`, `uvx`, subshells) never leak.
        if let Some(pg) = pgid {
            unsafe {
                let _ = libc::kill(pg, libc::SIGKILL);
            }
        }
        if !child_reaped {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(windows)]
pub(crate) mod win_job {
    use std::{
        ffi::c_void,
        mem::{size_of, zeroed},
        os::windows::io::AsRawHandle,
        process::Child,
        ptr::null,
    };

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct BasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct ExtendedLimitInformation {
        basic_limit_information: BasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *const c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub struct JobGuard(*mut c_void);

    // SAFETY: Win32 Job Object HANDLEs are process-global kernel handles with no thread affinity;
    // `JobGuard` owns the handle exclusively and only closes it once in `Drop`.
    unsafe impl Send for JobGuard {}
    unsafe impl Sync for JobGuard {}

    impl JobGuard {
        pub fn attach(child: &Child) -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if job.is_null() {
                    return None;
                }
                let mut info: ExtendedLimitInformation = zeroed();
                info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok_set = SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const ExtendedLimitInformation).cast(),
                    size_of::<ExtendedLimitInformation>() as u32,
                );
                let ok_assign = AssignProcessToJobObject(job, child.as_raw_handle().cast());
                if ok_set == 0 || ok_assign == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }
    }

    impl Drop for JobGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }
}
