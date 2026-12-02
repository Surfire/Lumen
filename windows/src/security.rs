//! Private directory/file ACL persistence and Windows DPAPI secret storage.

use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(not(windows))]
const DEV_FALLBACK_PREFIX: &[u8] = b"lumen-dev-v1:";

/// Creates `path` (and missing parents) and restricts permissions to the current user.
pub fn ensure_private_dir(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        bail!("private directory path cannot be empty");
    }
    fs::create_dir_all(path)
        .with_context(|| format!("failed to create private directory {}", path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!(
                "failed to set 0700 permissions on private directory {}",
                path.display()
            )
        })?;
    }

    #[cfg(windows)]
    {
        apply_current_user_only_dacl(path, true)?;
    }

    Ok(())
}

/// Atomically writes `bytes` to `path` with current-user-only permissions.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.as_os_str().is_empty() {
        bail!("private file path cannot be empty");
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_private_dir(parent)?;

    let stem = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("private.dat");
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = ATOMIC_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.{pid}.{seq}.tmp"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to create private temp file {}", candidate.display())
                });
            }
        }
    };

    let mut cleanup = TempFileGuard::new(tmp_path.clone());
    tmp_file
        .write_all(bytes)
        .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
    tmp_file
        .sync_all()
        .with_context(|| format!("failed to sync temp file {}", tmp_path.display()))?;
    drop(tmp_file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).with_context(|| {
            format!(
                "failed to set 0600 permissions on temp file {}",
                tmp_path.display()
            )
        })?;
        fs::rename(&tmp_path, path).with_context(|| {
            format!(
                "failed to atomically replace {} with {}",
                path.display(),
                tmp_path.display()
            )
        })?;
    }

    #[cfg(windows)]
    {
        apply_current_user_only_dacl(&tmp_path, false)?;
        replace_file_windows(&tmp_path, path)?;
    }

    cleanup.disarm();
    Ok(())
}

/// Encrypts `plaintext` with Windows DPAPI (`CryptProtectData`) for the current user.
pub fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HLOCAL;
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        };
        use windows_core::PCWSTR;

        let len = u32::try_from(plaintext.len()).context("secret exceeds u32 length")?;
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: plaintext.as_ptr().cast_mut(),
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &data_in,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        }
        .context("CryptProtectData failed")?;

        let _out_guard = LocalAllocGuard(HLOCAL(data_out.pbData.cast()));
        if data_out.cbData == 0 {
            return Ok(Vec::new());
        }
        if data_out.pbData.is_null() {
            bail!("CryptProtectData returned null buffer with non-zero size");
        }
        let slice =
            unsafe { std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize) };
        Ok(slice.to_vec())
    }

    #[cfg(not(windows))]
    {
        let mut out = Vec::with_capacity(DEV_FALLBACK_PREFIX.len() + plaintext.len());
        out.extend_from_slice(DEV_FALLBACK_PREFIX);
        out.extend_from_slice(plaintext);
        Ok(out)
    }
}

/// Decrypts a DPAPI-protected `blob` created by [`protect_secret`].
pub fn unprotect_secret(blob: &[u8]) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HLOCAL;
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        };

        let len = u32::try_from(blob.len()).context("encrypted blob exceeds u32 length")?;
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: blob.as_ptr().cast_mut(),
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &data_in,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        }
        .context("CryptUnprotectData failed")?;

        let _out_guard = LocalAllocGuard(HLOCAL(data_out.pbData.cast()));
        if data_out.cbData == 0 {
            return Ok(Vec::new());
        }
        if data_out.pbData.is_null() {
            bail!("CryptUnprotectData returned null buffer with non-zero size");
        }
        let slice =
            unsafe { std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize) };
        Ok(slice.to_vec())
    }

    #[cfg(not(windows))]
    {
        blob.strip_prefix(DEV_FALLBACK_PREFIX)
            .map(|rest| rest.to_vec())
            .ok_or_else(|| anyhow::anyhow!("invalid non-Windows dev secret blob"))
    }
}

/// Persisted DPAPI-backed secret store (`%LOCALAPPDATA%\Lumen\secrets.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretStore {
    path: PathBuf,
    entries: BTreeMap<String, String>,
}

impl SecretStore {
    /// Returns the default per-user `secrets.json` path.
    pub fn default_path() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(dir) = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return dir.join("Lumen").join("secrets.json");
            }
            if let Some(profile) = std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return profile
                    .join("AppData")
                    .join("Local")
                    .join("Lumen")
                    .join("secrets.json");
            }
        }
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(".lumen").join("secrets.json")
    }

    /// Loads secrets from `path`, returning an empty store if the file does not exist yet.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let entries: BTreeMap<String, String> = serde_json::from_str(&raw)
                    .with_context(|| format!("failed to parse secret store {}", path.display()))?;
                Ok(Self { path, entries })
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                path,
                entries: BTreeMap::new(),
            }),
            Err(err) => {
                Err(err).with_context(|| format!("failed to read secret store {}", path.display()))
            }
        }
    }

    /// Returns the backing file path of this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns whether `key` has a stored encrypted entry.
    pub fn has_secret(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Decrypts and returns the secret associated with `key`, if present.
    pub fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let Some(encoded) = self.entries.get(key) else {
            return Ok(None);
        };
        let blob = base64_decode(encoded)
            .with_context(|| format!("failed to decode secret blob for key '{key}'"))?;
        let plaintext = unprotect_secret(&blob)
            .with_context(|| format!("failed to decrypt secret for key '{key}'"))?;
        let text = String::from_utf8(plaintext)
            .with_context(|| format!("decrypted secret for key '{key}' is not valid UTF-8"))?;
        Ok(Some(text))
    }

    /// Encrypts and persists `value` under `key` atomically.
    pub fn set_secret(&mut self, key: &str, value: &str) -> Result<()> {
        if key.trim().is_empty() {
            bail!("secret key cannot be empty");
        }
        let protected = protect_secret(value.as_bytes())?;
        let encoded = crate::apps::base64_encode(&protected);
        let mut next = self.entries.clone();
        next.insert(key.to_string(), encoded);
        self.persist_map(&next)?;
        self.entries = next;
        Ok(())
    }

    /// Removes `key` from the store and persists the updated file if it existed.
    pub fn remove_secret(&mut self, key: &str) -> Result<bool> {
        if !self.entries.contains_key(key) {
            return Ok(false);
        }
        let mut next = self.entries.clone();
        next.remove(key);
        self.persist_map(&next)?;
        self.entries = next;
        Ok(true)
    }

    fn persist_map(&self, entries: &BTreeMap<String, String>) -> Result<()> {
        let mut payload = serde_json::to_vec_pretty(entries)?;
        payload.push(b'\n');
        write_private_atomic(&self.path, &payload)
    }
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
struct LocalAllocGuard(windows::Win32::Foundation::HLOCAL);

#[cfg(windows)]
impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::LocalFree(Some(self.0));
            }
        }
    }
}

#[cfg(windows)]
struct HandleGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn to_wide_null(raw: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    raw.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn current_user_sid_string() -> Result<String> {
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_core::{HRESULT, PWSTR};

    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .context("OpenProcessToken failed")?;
    let _token_guard = HandleGuard(token);

    let mut needed: u32 = 0;
    let first = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if let Err(err) = first
        && err.code() != HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0)
    {
        return Err(err).context("GetTokenInformation(TokenUser) size query failed");
    }
    if (needed as usize) < std::mem::size_of::<TOKEN_USER>() {
        bail!("unexpected TokenUser size: {needed}");
    }

    let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .context("GetTokenInformation(TokenUser) failed")?;

    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    if token_user.User.Sid.is_invalid() {
        bail!("current process token returned invalid user SID");
    }

    let mut sid_pwstr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }
        .context("ConvertSidToStringSidW failed")?;
    let _sid_guard = LocalAllocGuard(HLOCAL(sid_pwstr.0.cast()));
    let sid_string = unsafe { sid_pwstr.to_string() }
        .context("ConvertSidToStringSidW returned invalid UTF-16")?;
    Ok(sid_string)
}

#[cfg(windows)]
fn apply_current_user_only_dacl(path: &Path, is_dir: bool) -> Result<()> {
    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
        SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };
    use windows_core::{BOOL, Error, HRESULT, PCWSTR};

    let sid = current_user_sid_string()?;
    let sddl = if is_dir {
        format!("D:P(A;OICI;FA;;;{sid})")
    } else {
        format!("D:P(A;;FA;;;{sid})")
    };
    let sddl_w = to_wide_null(OsStr::new(&sddl));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR::from_raw(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .context("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;
    let _sd_guard = LocalAllocGuard(HLOCAL(sd.0));

    let mut dacl_present = BOOL(0);
    let mut dacl_defaulted = BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    unsafe { GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted) }
        .context("GetSecurityDescriptorDacl failed")?;
    if !dacl_present.as_bool() || dacl.is_null() {
        bail!("security descriptor did not contain a valid DACL");
    }

    let path_w = to_wide_null(path.as_os_str());
    let status = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR::from_raw(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(Error::from_hresult(HRESULT::from_win32(status.0)))
            .with_context(|| format!("SetNamedSecurityInfoW failed for {}", path.display()));
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file_windows(tmp_path: &Path, dest_path: &Path) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows_core::PCWSTR;

    let src_w = to_wide_null(tmp_path.as_os_str());
    let dst_w = to_wide_null(dest_path.as_os_str());
    unsafe {
        MoveFileExW(
            PCWSTR::from_raw(src_w.as_ptr()),
            PCWSTR::from_raw(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .with_context(|| {
        format!(
            "failed to atomically replace {} with {}",
            dest_path.display(),
            tmp_path.display()
        )
    })
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        bail!("invalid base64 length: {}", bytes.len());
    }

    fn decode_char(b: u8) -> Result<u8> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => bail!("invalid base64 byte: 0x{b:02x}"),
        }
    }

    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (chunk_idx, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let is_last = (chunk_idx + 1) * 4 == bytes.len();
        let a = decode_char(chunk[0])?;
        let b = decode_char(chunk[1])?;
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                out.push((a << 2) | (b >> 4));
            }
            (c3, b'=') if is_last => {
                let c = decode_char(c3)?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            (b'=', _) => bail!("invalid base64 padding"),
            (_, b'=') => bail!("invalid base64 padding"),
            (c3, c4) => {
                let c = decode_char(c3)?;
                let d = decode_char(c4)?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-security-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn ensure_private_dir_and_atomic_write_enforce_permissions() {
        let root = unique_temp_dir("atomic");
        let target = root.join("nested").join("secret.json");

        write_private_atomic(&target, br#"{"v":1}"#).expect("initial private write");
        assert_eq!(fs::read(&target).unwrap(), br#"{"v":1}"#);

        write_private_atomic(&target, br#"{"v":2}"#).expect("overwrite private write");
        assert_eq!(fs::read(&target).unwrap(), br#"{"v":2}"#);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(target.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let leftovers: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protect_and_unprotect_secret_roundtrip() {
        let plaintext = b"sk-test-1234567890-abcdef";
        let protected = protect_secret(plaintext).expect("protect secret");
        assert_ne!(protected, plaintext);
        let restored = unprotect_secret(&protected).expect("unprotect secret");
        assert_eq!(restored, plaintext);

        let empty_protected = protect_secret(b"").expect("protect empty");
        assert_eq!(unprotect_secret(&empty_protected).unwrap(), b"");

        assert!(unprotect_secret(b"corrupt-blob").is_err());
    }

    #[test]
    fn secret_store_roundtrips_and_writes_zero_plaintext_api_key_to_disk() {
        let root = unique_temp_dir("store");
        let path = root.join("Lumen").join("secrets.json");

        let mut store = SecretStore::load(&path).expect("missing file loads empty");
        assert!(!store.has_secret("openai"));
        assert_eq!(store.get_secret("openai").unwrap(), None);

        let api_key = "sk-lumen-super-secret-api-key-42";
        store
            .set_secret("openai", api_key)
            .expect("persist encrypted secret");
        assert!(store.has_secret("openai"));
        assert_eq!(
            store.get_secret("openai").unwrap().as_deref(),
            Some(api_key)
        );

        let raw_disk = fs::read_to_string(&path).expect("read secrets.json");
        assert!(
            !raw_disk.contains(api_key),
            "plaintext API key leaked onto disk: {raw_disk}"
        );

        let mut reloaded = SecretStore::load(&path).expect("reload secrets.json");
        assert!(reloaded.has_secret("openai"));
        assert_eq!(
            reloaded.get_secret("openai").unwrap().as_deref(),
            Some(api_key)
        );

        assert!(reloaded.remove_secret("openai").expect("remove secret"));
        assert!(!reloaded.has_secret("openai"));
        assert!(!reloaded.remove_secret("openai").expect("idempotent remove"));

        let reloaded_after_remove = SecretStore::load(&path).expect("reload after remove");
        assert!(!reloaded_after_remove.has_secret("openai"));
        assert_eq!(reloaded_after_remove.get_secret("openai").unwrap(), None);

        assert!(reloaded.set_secret("   ", "bad").is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn base64_decode_roundtrips_and_rejects_invalid_inputs() {
        for sample in [
            b"".as_slice(),
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
            &[0, 1, 2, 253, 254, 255],
        ] {
            let encoded = crate::apps::base64_encode(sample);
            let decoded = base64_decode(&encoded).expect("decode encoded base64");
            assert_eq!(decoded, sample);
        }

        assert!(base64_decode("abc").is_err());
        assert!(base64_decode("ab=d").is_err());
        assert!(base64_decode("a===").is_err());
        assert!(base64_decode("ab!d").is_err());
    }
}
