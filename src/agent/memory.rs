//! Transparent file-based Personal Agent storage:
//! - `<agent_home>/MEMORY.md` (human-editable preferences & local machine profile)
//! - `<agent_home>/skills/*.md` (reusable multi-step workflows)
//! - `<agent_home>/backups/` (automatic pre-edit snapshots with one-click restore)
//! - Export of deterministic workflows into Lumen's native script directory.

use crate::agent::types::{MemoryDocument, RestoreBackupResult, SkillSummary};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const MAX_MEMORY_BYTES: usize = 12 * 1024;
pub const MAX_SKILL_BYTES: usize = 32 * 1024;
const MAX_BACKUP_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
const MAX_SINGLE_BACKUP_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct AgentHome {
    root: PathBuf,
}

impl AgentHome {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        crate::secure_dir(&root)?;
        crate::secure_dir(&root.join("skills"))?;
        crate::secure_dir(&root.join("backups"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn memory_path(&self) -> PathBuf {
        self.root.join("MEMORY.md")
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    pub fn load_memory(&self) -> Result<MemoryDocument> {
        let path = self.memory_path();
        let content = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && !meta.file_type().is_symlink(),
                    "MEMORY.md must be a regular file"
                );
                let bytes =
                    crate::platform::read_local_checked(&path, MAX_MEMORY_BYTES as u64, None)
                        .or_else(|_| fs::read(&path).map_err(anyhow::Error::from))?;
                let mut s = String::from_utf8_lossy(&bytes).into_owned();
                if s.len() > MAX_MEMORY_BYTES {
                    s = truncate_utf8(&s, MAX_MEMORY_BYTES);
                }
                s
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err.into()),
        };
        let bytes = content.len();
        Ok(MemoryDocument {
            path: path.to_string_lossy().into_owned(),
            content,
            bytes,
            max_bytes: MAX_MEMORY_BYTES,
        })
    }

    pub fn save_memory(&self, content: &str) -> Result<MemoryDocument> {
        ensure!(
            content.len() <= MAX_MEMORY_BYTES,
            "MEMORY.md exceeds {MAX_MEMORY_BYTES} byte limit"
        );
        let path = self.memory_path();
        atomic_write_private(&path, content.as_bytes(), false)?;
        Ok(MemoryDocument {
            path: path.to_string_lossy().into_owned(),
            content: content.to_owned(),
            bytes: content.len(),
            max_bytes: MAX_MEMORY_BYTES,
        })
    }

    pub fn list_skills(&self) -> Result<Vec<SkillSummary>> {
        let dir = self.skills_dir();
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(out);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file()
                || meta.file_type().is_symlink()
                || meta.len() > MAX_SKILL_BYTES as u64
            {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let slug = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            if slug.is_empty() {
                continue;
            }
            let (title, description, body) = parse_skill_markdown(&slug, &raw);
            out.push(SkillSummary {
                slug,
                title,
                description,
                path: path.to_string_lossy().into_owned(),
                body,
            });
        }
        out.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(out)
    }

    pub fn load_skill(&self, slug: &str) -> Result<Option<SkillSummary>> {
        let clean = sanitize_slug(slug)?;
        let path = self.skills_dir().join(format!("{clean}.md"));
        if !path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let (title, description, body) = parse_skill_markdown(&clean, &raw);
        Ok(Some(SkillSummary {
            slug: clean,
            title,
            description,
            path: path.to_string_lossy().into_owned(),
            body,
        }))
    }

    pub fn save_skill(
        &self,
        slug: &str,
        title: &str,
        description: &str,
        body: &str,
    ) -> Result<SkillSummary> {
        let clean = sanitize_slug(slug)?;
        let clean_title = title.trim();
        let final_title = if clean_title.is_empty() {
            clean.clone()
        } else {
            clean_title.to_owned()
        };
        let clean_desc = description.trim();
        let doc = format!(
            "---\ntitle: {final_title}\ndescription: {clean_desc}\n---\n\n{}\n",
            body.trim()
        );
        ensure!(
            doc.len() <= MAX_SKILL_BYTES,
            "skill exceeds {MAX_SKILL_BYTES} byte limit"
        );
        let path = self.skills_dir().join(format!("{clean}.md"));
        atomic_write_private(&path, doc.as_bytes(), false)?;
        Ok(SkillSummary {
            slug: clean,
            title: final_title,
            description: clean_desc.to_owned(),
            path: path.to_string_lossy().into_owned(),
            body: body.trim().to_owned(),
        })
    }

    pub fn delete_skill(&self, slug: &str) -> Result<bool> {
        let clean = sanitize_slug(slug)?;
        let path = self.skills_dir().join(format!("{clean}.md"));
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// Snapshots an existing file before `write_file` / `edit_file` modifies it.
    pub fn create_backup(&self, target: &Path) -> Result<Option<PathBuf>> {
        let meta = match fs::symlink_metadata(target) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_SINGLE_BACKUP_BYTES
        {
            return Ok(None);
        }
        let bytes = crate::platform::read_local_checked(target, MAX_SINGLE_BACKUP_BYTES, None)?;
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        let safe_name: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let backup_file = self.backups_dir().join(format!(
            "{}_{}",
            crate::agent::store::new_id("bak"),
            safe_name
        ));
        atomic_write_private(&backup_file, &bytes, false)?;
        let _ = self.prune_backups();
        Ok(Some(backup_file))
    }

    pub fn restore_backup(
        &self,
        backup_path: &Path,
        target_path: &Path,
    ) -> Result<RestoreBackupResult> {
        let canonical_backups = fs::canonicalize(self.backups_dir())?;
        let canonical_backup = fs::canonicalize(backup_path)
            .with_context(|| format!("backup file not found: {}", backup_path.display()))?;
        ensure!(
            canonical_backup.starts_with(&canonical_backups),
            "refusing to restore backup outside Lumen agent backups directory"
        );
        ensure!(
            !crate::rag::is_blocked_direct_path(target_path),
            "refusing to restore over protected credential path"
        );
        let bytes = fs::read(&canonical_backup)?;
        atomic_write_existing_or_new(target_path, &bytes)?;
        Ok(RestoreBackupResult {
            target_path: target_path.to_string_lossy().into_owned(),
            backup_path: canonical_backup.to_string_lossy().into_owned(),
            restored: true,
        })
    }

    /// Exports a deterministic script with `@lumen.*` headers into Lumen's script folder.
    pub fn export_lumen_script(
        &self,
        scripts_dir: &Path,
        slug: &str,
        title: &str,
        description: &str,
        script_body: &str,
        extension: &str,
    ) -> Result<PathBuf> {
        let clean = sanitize_slug(slug)?;
        let ext = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let allowed_ext = if cfg!(windows) {
            matches!(ext.as_str(), "ps1" | "cmd" | "bat" | "py")
        } else {
            matches!(ext.as_str(), "sh" | "zsh" | "py")
        };
        ensure!(allowed_ext, "unsupported script extension '.{ext}'");
        crate::secure_dir(scripts_dir)?;

        let clean_title = title.replace(['\r', '\n'], " ").trim().to_string();
        let clean_desc = description.replace(['\r', '\n'], " ").trim().to_string();
        let body = script_body.trim();
        let content = match ext.as_str() {
            "py" => format!(
                "#!/usr/bin/env python3\n# @lumen.title {clean_title}\n# @lumen.description {clean_desc}\n# @lumen.mode fullOutput\n\n{body}\n"
            ),
            "ps1" => format!(
                "# @lumen.title {clean_title}\n# @lumen.description {clean_desc}\n# @lumen.mode fullOutput\n\n{body}\n"
            ),
            "cmd" | "bat" => format!(
                "@echo off\r\nREM @lumen.title {clean_title}\r\nREM @lumen.description {clean_desc}\r\nREM @lumen.mode fullOutput\r\n\r\n{body}\r\n"
            ),
            _ => {
                let shebang = if ext == "zsh" {
                    "#!/bin/zsh"
                } else {
                    "#!/bin/sh"
                };
                format!(
                    "{shebang}\n# @lumen.title {clean_title}\n# @lumen.description {clean_desc}\n# @lumen.mode fullOutput\nset -eu\n\n{body}\n"
                )
            }
        };
        let path = scripts_dir.join(format!("{clean}.{ext}"));
        atomic_write_private(&path, content.as_bytes(), cfg!(unix))?;
        Ok(path)
    }

    fn prune_backups(&self) -> Result<()> {
        let Ok(entries) = fs::read_dir(self.backups_dir()) else {
            return Ok(());
        };
        let mut items: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total = 0u64;
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&path)
                && meta.is_file()
            {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                total = total.saturating_add(len);
                items.push((path, len, mtime));
            }
        }
        if total <= MAX_BACKUP_TOTAL_BYTES {
            return Ok(());
        }
        items.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, len, _) in items {
            if total <= MAX_BACKUP_TOTAL_BYTES {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
        Ok(())
    }
}

pub fn sanitize_slug(raw: &str) -> Result<String> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if matches!(ch, '-' | '_' | ' ') && !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    ensure!(
        !slug.is_empty() && slug.len() <= 64,
        "slug must contain 1..=64 ASCII alphanumeric/dash characters"
    );
    Ok(slug)
}

fn parse_skill_markdown(slug: &str, raw: &str) -> (String, String, String) {
    let mut title = slug.to_owned();
    let mut description = String::new();
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        let front = &rest[..end];
        let body = rest[end + 4..].trim().to_owned();
        for line in front.lines() {
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "title" if !v.trim().is_empty() => title = v.trim().to_owned(),
                    "description" => description = v.trim().to_owned(),
                    _ => {}
                }
            }
        }
        return (title, description, body);
    }
    (title, description, raw.trim().to_owned())
}

pub fn atomic_write_private(path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .context("target path has no parent directory")?;
    crate::secure_dir(parent)?;
    if let Ok(existing) = fs::symlink_metadata(path) {
        if existing.file_type().is_symlink() || !existing.is_file() {
            bail!("refusing to overwrite symlink or non-regular file");
        }
        #[cfg(windows)]
        if crate::platform::is_windows_reparse_point(
            std::os::windows::fs::MetadataExt::file_attributes(&existing),
        ) {
            bail!("refusing to overwrite Windows reparse point");
        }
    }
    let tmp = parent.join(format!(".lumen-tmp-{}", crate::agent::store::new_id("w")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mode = if executable { 0o700 } else { 0o600 };
        #[cfg(target_os = "macos")]
        let flags = libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "macos"))]
        let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(flags)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = executable;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// Safe atomic write for normal user workspace files (preserves regular permissions).
pub fn atomic_write_existing_or_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .context("target path has no parent directory")?;
    fs::create_dir_all(parent)?;
    if let Ok(existing) = fs::symlink_metadata(path) {
        if existing.file_type().is_symlink() || !existing.is_file() {
            bail!("refusing to overwrite symlink or non-regular file");
        }
        if crate::platform::availability(path, &existing) == "placeholder" {
            bail!("refusing to write over cloud-only placeholder file");
        }
        #[cfg(windows)]
        if crate::platform::is_windows_reparse_point(
            std::os::windows::fs::MetadataExt::file_attributes(&existing),
        ) {
            bail!("refusing to overwrite Windows reparse point");
        }
    }
    let tmp = parent.join(format!(
        ".lumen-edit-{}",
        crate::agent::store::new_id("tmp")
    ));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
