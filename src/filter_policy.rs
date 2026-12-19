//! Unified filter policy for Lumen (Gates 1, 2A, 2B, and 3).
//!
//! This module is the single source of truth for:
//! - Filename-level exclusions (`FilenameFilter`, Tier-A build/dependency blackholes,
//!   transient noise files, `CACHEDIR.TAG` / PEP 405 `pyvenv.cfg` detection)
//! - Content-level exclusions (`ContentFilter`, Tier-B content noise directories/files,
//!   unbypassable IM internal directory guards delegated to `scope_paths`)
//! - Differentiated document text extraction byte caps (`MAX_CODE_DOCUMENT`) and
//!   minified single-line blob filtering
//! - Ranking down-weight classifiers (`backup_or_archive_segment`, `development_noise_name`)

use crate::{MAX_DOCUMENT, image_decode, scope_paths};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Maximum byte size extracted for code and structured text files (`.json`,
/// `.csv`, `.tsv`, `.xml`, `.log`, and `CODE_EXTENSIONS`).
/// Natural-language documents keep `MAX_DOCUMENT` (2 MiB).
pub const MAX_CODE_DOCUMENT: u64 = 256 * 1024;

pub(crate) const PROSE_EXTENSIONS: &[&str] = &["txt", "md", "markdown", "log", "csv", "tsv"];
pub(crate) const CODE_EXTENSIONS: &[&str] = &[
    "rs", "swift", "ts", "tsx", "js", "jsx", "py", "go", "java", "c", "cpp", "h", "hpp", "m", "mm",
    "rb", "php", "kt", "lua", "dart", "vue", "svelte", "sh", "zsh", "bash", "sql", "json", "yaml",
    "yml", "toml", "xml", "html", "htm", "css", "scss",
];

/// Fixed project-root marker filenames checked via fast `symlink_metadata`
/// before treating a sibling build-output directory (`target`, `build`, `dist`,
/// `out`, `obj`, `Debug`, `Release`, `.next`, `.nuxt`, `.output`, `*-build`,
/// `*_build`) as a Tier-A build artifact blackhole.
const PROJECT_ROOT_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pom.xml",
    "build.sbt",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Makefile",
    "pyproject.toml",
    "go.mod",
    "Package.swift",
];

/// Extension-based project root markers in parent directories (checked only
/// when a candidate build-output directory name is encountered and no fixed
/// marker matched, bounded to avoid stalling on large non-project directories).
const PROJECT_ROOT_MARKER_EXTENSIONS: &[&str] = &[".sln", ".csproj", ".xcodeproj"];
const MAX_EXTENSION_MARKER_SCAN: usize = 256;

/// Unconditional Tier-A machine artifact directory names excluded from BOTH
/// filename and content catalogs (and down-weighted in ranking).
const UNCONDITIONAL_DEV_NOISE_DIRS: &[&str] = &[
    "node_modules",
    "DerivedData",
    "__pycache__",
    "Pods",
    "bower_components",
    "CMakeFiles",
    "site-packages",
    "dist-packages",
    "_build",
    "bazel-bin",
    "bazel-out",
    "bazel-testlogs",
    "__MACOSX",
    "xcuserdata",
    "apktool_out",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".turbo",
    ".parcel-cache",
    ".svelte-kit",
    ".vite",
];

/// Generated, dependency, cache, benchmark, fixture and build output directories.
/// Their files keep their names in the filename index (unless also Tier-A
/// excluded) while their content and vectors are skipped.
const CONTENT_NOISE_DIRS: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".output",
    "coverage",
    "vendor",
    "site-packages",
    "__pycache__",
    ".venv",
    "venv",
    // Build `target` dirs are already dropped from names by the marker-checked
    // development_noise; a user folder named "Target" keeps its content.
    "logs",
    "tmp",
    "temp",
    ".cache",
    "cache",
    "caches",
    "pods",
    "deriveddata",
    "paddleocr",
    "ocr_output",
    "cmakefiles",
    "bower_components",
    "wandb",
    "checkpoints",
    "comfyui",
    "huggingface",
    "modelscope",
    ".ollama",
    ".omlx",
    "third_party",
    "deps",
    "_deps",
    "worktrees",
    "generated",
    "gen",
    "htmlcov",
    "storybook-static",
    "__snapshots__",
    "benchmarks",
    "fixtures",
    "testdata",
];

const CONTENT_NOISE_NAMES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "cargo.lock",
    "poetry.lock",
];

const CONTENT_NOISE_SUFFIXES: &[&str] = &[
    ".lock",
    ".min.js",
    ".min.css",
    ".map",
    ".ocr.txt",
    ".dom.txt",
    ".transcript.md",
    ".summary.md",
    ".response.md",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilenameFilter {
    /// File extensions, with or without the leading dot.
    pub deny_extensions: Vec<String>,
    /// Bare directory names, matched as whole components at any depth.
    pub deny_folders: Vec<String>,
}

impl FilenameFilter {
    /// Returns `true` when no custom filename extension or folder exclusions are configured.
    pub fn is_empty(&self) -> bool {
        self.deny_extensions.is_empty() && self.deny_folders.is_empty()
    }

    /// Canonicalizes extensions (trim, strip leading `.`/`*`, ASCII lowercase, dedup)
    /// and bare folder names (trim, strip trailing slashes, drop empty, case-insensitive dedup).
    pub fn normalized(&self) -> Self {
        let mut deny_extensions = Vec::with_capacity(self.deny_extensions.len());
        for raw in &self.deny_extensions {
            let ext = raw
                .trim()
                .trim_start_matches(['.', '*'])
                .trim()
                .to_ascii_lowercase();
            if !ext.is_empty() && !deny_extensions.iter().any(|e| e == &ext) {
                deny_extensions.push(ext);
            }
        }
        let mut deny_folders = Vec::with_capacity(self.deny_folders.len());
        for raw in &self.deny_folders {
            let folder = raw.trim().trim_end_matches(['/', '\\']).trim();
            if !folder.is_empty()
                && !deny_folders
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(folder))
            {
                deny_folders.push(folder.to_string());
            }
        }
        Self {
            deny_extensions,
            deny_folders,
        }
    }

    /// Returns `true` when `path` should be excluded from the entire filename & content catalog.
    ///
    /// Extension matching applies only to files; directory-name matching is evaluated strictly
    /// below the deepest matching scan root in `roots` (matching `ContentFilter::excludes`) so a
    /// scan root or user home directory whose own name matches a denied folder is never wiped.
    pub(crate) fn excludes(&self, path: &Path, directory: bool, roots: &[PathBuf]) -> bool {
        if !directory
            && !self.deny_extensions.is_empty()
            && let Some(ext) = path.extension().and_then(|s| s.to_str())
            && !ext.is_empty()
            && listed(&self.deny_extensions, ext)
        {
            return true;
        }
        self.excludes_folder(path, directory, roots)
    }

    /// Checks only directory-name exclusions below the deepest matching scan root in `roots`.
    pub(crate) fn excludes_folder(&self, path: &Path, directory: bool, roots: &[PathBuf]) -> bool {
        // Watch events can arrive for a child without visiting its parents.
        if self.deny_folders.is_empty() {
            return false;
        }
        let relative = roots
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path);
        let folder = if directory {
            Some(relative)
        } else {
            relative.parent()
        };
        folder.is_some_and(|dir| {
            dir.components().any(|part| {
                self.deny_folders.iter().any(|name| {
                    let denied = name.trim().trim_end_matches(['/', '\\']).trim();
                    !denied.is_empty() && part.as_os_str().eq_ignore_ascii_case(denied)
                })
            })
        })
    }
}

/// Content-only selection rules. Every field is optional in JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentFilter {
    pub enable_pdf: bool,
    pub enable_docx: bool,
    pub enable_text: bool,
    pub enable_images: bool,
    pub enable_code: bool,
    pub allow_extensions: Vec<String>,
    pub deny_extensions: Vec<String>,
    /// Absolute folder paths (prefix match) or bare folder names (matched
    /// case-insensitively against any directory below a content root).
    pub deny_folders: Vec<String>,
}

impl Default for ContentFilter {
    fn default() -> Self {
        Self {
            enable_pdf: true,
            enable_docx: true,
            enable_text: true,
            enable_images: true,
            enable_code: false,
            allow_extensions: Vec::new(),
            deny_extensions: Vec::new(),
            deny_folders: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContentCategory {
    Pdf,
    Docx,
    Text,
    Image,
    Code,
}

fn listed(list: &[String], extension: &str) -> bool {
    list.iter().any(|item| {
        item.trim()
            .trim_start_matches('.')
            .eq_ignore_ascii_case(extension)
    })
}

pub(crate) fn content_noise_dir(name: &str) -> bool {
    CONTENT_NOISE_DIRS
        .iter()
        .any(|noise| name.eq_ignore_ascii_case(noise))
        || development_noise_name(name)
}

impl ContentFilter {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The category this filter enables for `path`, from its name alone.
    pub(crate) fn category(&self, path: &Path) -> Option<ContentCategory> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        let category = match extension.as_str() {
            "pdf" => ContentCategory::Pdf,
            "docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt" | "rtf" => ContentCategory::Docx,
            "srt" | "vtt" => ContentCategory::Text,
            ext if PROSE_EXTENSIONS.contains(&ext) => ContentCategory::Text,
            ext if CODE_EXTENSIONS.contains(&ext) => ContentCategory::Code,
            _ if image_decode::supported_path(path) => ContentCategory::Image,
            _ => return None,
        };
        if listed(&self.allow_extensions, &extension) {
            return Some(category);
        }
        match category {
            ContentCategory::Pdf => self.enable_pdf,
            ContentCategory::Docx => self.enable_docx,
            ContentCategory::Text => self.enable_text,
            ContentCategory::Image => self.enable_images,
            ContentCategory::Code => self.enable_code,
        }
        .then_some(category)
    }

    /// Noise folders/files, unbypassable IM internal boundaries, and explicit
    /// denials. Folder noise is judged below the deepest matching root so a
    /// content root may itself live under e.g. `tmp` or `fixtures`, while
    /// Gate 1 IM internal exclusions (`db_storage`, `cache`, `temp`, `tmp`,
    /// WeChat `Thumb`/`Thumbs`) are always enforced on the full path
    /// (preserving the WeWork `Caches/Files` and `WXWork/<account>/Cache/File`
    /// carve-outs).
    /// Pure path inspection: never touches the filesystem.
    pub(crate) fn excludes(&self, path: &Path, roots: &[PathBuf]) -> bool {
        if scope_paths::has_im_content_internal_segment(path) {
            return true;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return true;
        };
        let lower = name.to_ascii_lowercase();
        if CONTENT_NOISE_NAMES.contains(&lower.as_str())
            || CONTENT_NOISE_SUFFIXES
                .iter()
                .any(|suffix| lower.ends_with(suffix))
        {
            return true;
        }
        if let Some(extension) = path.extension().and_then(|ext| ext.to_str())
            && listed(&self.deny_extensions, extension)
        {
            return true;
        }
        let matched_root = roots
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.as_os_str().len());
        let (root_component_count, relative) = match matched_root
            .and_then(|root| path.strip_prefix(root).ok().map(|rel| (root, rel)))
        {
            Some((root, rel)) => (root.components().count(), rel),
            None => (0, path),
        };
        let carved_wework_idx = scope_paths::wework_carved_cache_component_index(path);
        let folders: Vec<(usize, &str)> = relative
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .enumerate()
            .filter_map(|(offset, part)| {
                part.as_os_str()
                    .to_str()
                    .map(|seg| (root_component_count + offset, seg))
            })
            .collect();
        folders.iter().any(|&(abs_idx, folder)| {
            Some(abs_idx) != carved_wework_idx && content_noise_dir(folder)
        }) || self.deny_folders.iter().any(|denied| {
            #[cfg(windows)]
            let denied = denied.trim().trim_end_matches(['/', '\\']);
            #[cfg(not(windows))]
            let denied = denied.trim().trim_end_matches('/');
            if denied.is_empty() {
                false
            } else if Path::new(denied).is_absolute() || denied.starts_with('/') {
                path.starts_with(denied)
            } else {
                folders
                    .iter()
                    .any(|&(_, folder)| folder.eq_ignore_ascii_case(denied))
            }
        })
    }
}

/// Returns `true` when `dir` contains a PEP 405 `pyvenv.cfg` marker file.
pub(crate) fn is_python_venv_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join("pyvenv.cfg")).is_ok()
}

/// Returns `true` when `dir` contains a standard `CACHEDIR.TAG` marker file.
pub(crate) fn is_cachedir_tag_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join("CACHEDIR.TAG")).is_ok()
}

/// Returns `true` when `path` (or any directory ancestor strictly below the
/// deepest matching root in `roots`) contains a `CACHEDIR.TAG` marker file.
/// Never excludes an explicit scan root itself (`INV-13`).
pub(crate) fn has_cachedir_tag_ancestor(path: &Path, roots: &[PathBuf]) -> bool {
    let matched_root = roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.as_os_str().len());
    let Some(root) = matched_root else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    for part in relative.components() {
        current.push(part.as_os_str());
        if is_cachedir_tag_dir(&current) {
            return true;
        }
    }
    false
}

pub(crate) fn is_venv_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "venv"
        || lower.starts_with("venv-")
        || lower.starts_with("venv_")
        || lower.ends_with("-venv")
        || lower.ends_with("_venv")
    {
        return true;
    }
    lower.strip_prefix("venv").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    })
}

pub(crate) fn development_noise_name(name: &str) -> bool {
    UNCONDITIONAL_DEV_NOISE_DIRS
        .iter()
        .any(|noise| name.eq_ignore_ascii_case(noise))
        || name
            .get(..12)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cmake-build-"))
        || is_venv_dir_name(name)
}

/// Candidate build-output directory names that are excluded from BOTH filename
/// and content catalogs ONLY when their parent directory holds a project root
/// marker (or the candidate itself contains `CMakeCache.txt` / `CACHEDIR.TAG`).
pub(crate) fn is_build_output_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "target"
            | "build"
            | "dist"
            | "out"
            | "obj"
            | "debug"
            | "release"
            | ".next"
            | ".nuxt"
            | ".output"
    ) || (lower.len() > 6 && (lower.ends_with("-build") || lower.ends_with("_build")))
}

fn has_extension_project_marker(parent: &Path) -> bool {
    // Fast O(1) probe matching the common `<folder>.xcodeproj` / `.sln` / `.csproj` naming.
    if let Some(stem) = parent.file_name().and_then(|n| n.to_str())
        && !stem.is_empty()
    {
        for ext in PROJECT_ROOT_MARKER_EXTENSIONS {
            if fs::symlink_metadata(parent.join(format!("{stem}{ext}"))).is_ok() {
                return true;
            }
        }
    }
    // Bounded directory scan fallback for differently named `.sln`/`.csproj`/`.xcodeproj`.
    let Ok(entries) = fs::read_dir(parent) else {
        return false;
    };
    for entry in entries.take(MAX_EXTENSION_MARKER_SCAN).flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if PROJECT_ROOT_MARKER_EXTENSIONS
            .iter()
            .any(|ext| lower.len() > ext.len() && lower.ends_with(ext))
        {
            return true;
        }
    }
    false
}

/// Generalized project-marker guard for build output directories (`target`,
/// `build`, `dist`, `out`, `obj`, `Debug`, `Release`, `.next`, `.nuxt`,
/// `.output`, `*-build`, `*_build`).
pub(crate) fn is_project_build_output_dir(parent: &Path, candidate_dir: &Path) -> bool {
    if fs::symlink_metadata(candidate_dir.join("CMakeCache.txt")).is_ok()
        || is_cachedir_tag_dir(candidate_dir)
    {
        return true;
    }
    if parent.as_os_str().is_empty() {
        return false;
    }
    if PROJECT_ROOT_MARKERS
        .iter()
        .any(|marker| fs::symlink_metadata(parent.join(marker)).is_ok())
    {
        return true;
    }
    has_extension_project_marker(parent)
}

/// High-frequency transient sidecars, database journals, heartbeat files and
/// Office lock files that churn FSEvents without representing user documents.
pub(crate) fn transient_noise_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with("~$") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    [
        "-wal",
        "-shm",
        "-journal",
        ".heartbeat",
        ".part",
        ".crdownload",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

/// Backup, retention, staging, and explicit archive folders stay searchable
/// by name but rank behind live user files in the in-memory index.
pub(crate) fn backup_or_archive_segment(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "backups" | "backup" | "retention" | "staging" | "archive" | "archives"
    ) || name.contains("作废归档")
        || name.contains("旧版归档")
}

/// Gate 2A: Tier-A build/dependency blackhole exclusion evaluated strictly
/// below the deepest matching scan root in `roots` (preserving `INV-13`).
pub(crate) fn development_noise(path: &Path, roots: &[PathBuf]) -> bool {
    let (base, relative) = roots
        .iter()
        .filter_map(|root| {
            path.strip_prefix(root)
                .ok()
                .map(|tail| (Some(root.as_path()), tail))
        })
        .max_by_key(|(root, _)| root.map_or(0, |r| r.as_os_str().len()))
        .unwrap_or((None, path));
    let components: Vec<_> = relative.components().collect();
    let total = components.len();
    for (depth, part) in components.iter().enumerate() {
        if let Some(name) = part.as_os_str().to_str() {
            if development_noise_name(name) {
                return true;
            }
            if is_build_output_dir_name(name) {
                let mut parent = base.map(Path::to_path_buf).unwrap_or_default();
                for prefix in &components[..depth] {
                    parent.push(prefix.as_os_str());
                }
                let candidate_dir = parent.join(part.as_os_str());
                // When the candidate is the leaf component and exists as a regular
                // file (e.g. an executable script named `./build`), do not treat it
                // as a build-output directory.
                if depth + 1 == total
                    && fs::symlink_metadata(&candidate_dir).is_ok_and(|meta| !meta.is_dir())
                {
                    continue;
                }
                if is_project_build_output_dir(&parent, &candidate_dir) {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` for code and structured text file extensions capped at
/// `MAX_CODE_DOCUMENT` (256 KiB) rather than `MAX_DOCUMENT` (2 MiB).
pub(crate) fn is_code_or_structured_text_ext(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    matches!(lower.as_str(), "log" | "csv" | "tsv") || CODE_EXTENSIONS.contains(&lower.as_str())
}

/// Maximum byte size allowed for extracting a plain-text / code file.
/// Natural-language prose keeps `MAX_DOCUMENT` (2 MiB); code and structured
/// data (`.json`/`.csv`/`.tsv`/`.xml`/`.log` and `CODE_EXTENSIONS`) are capped
/// at `MAX_CODE_DOCUMENT` (256 KiB).
pub(crate) fn max_text_document_bytes(path: &Path) -> u64 {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_code_or_structured_text_ext)
    {
        MAX_CODE_DOCUMENT
    } else {
        MAX_DOCUMENT
    }
}

/// Detects minified single-line blobs that bloat FTS5 and add zero search value.
///
/// A payload is flagged as minified when:
/// - its size exceeds 8 KiB,
/// - it contains fewer than 2 newlines in the first 4 KiB,
/// - its average line length exceeds 500 bytes, AND
/// - either its extension is code/structured text (`.js`, `.css`, `.json`, etc.)
///   OR (for `.txt`/`.md`) the first 4 KiB is overwhelmingly compact ASCII with
///   fewer than 5% whitespace (protecting single-paragraph natural-language prose).
pub(crate) fn is_minified_text_blob(path: &Path, bytes: &[u8]) -> bool {
    const MIN_BLOB_BYTES: usize = 8 * 1024;
    const PROBE_BYTES: usize = 4 * 1024;
    const MAX_AVG_LINE_BYTES: usize = 500;
    if bytes.len() <= MIN_BLOB_BYTES {
        return false;
    }
    let prefix = &bytes[..bytes.len().min(PROBE_BYTES)];
    let prefix_newlines = prefix.iter().filter(|&&b| b == b'\n').count();
    if prefix_newlines >= 2 {
        return false;
    }
    let total_lines = bytes.iter().filter(|&&b| b == b'\n').count() + 1;
    if bytes.len() / total_lines <= MAX_AVG_LINE_BYTES {
        return false;
    }
    let is_code_or_structured = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_code_or_structured_text_ext);
    if is_code_or_structured {
        return true;
    }
    // For prose extensions (`.txt`, `.md`), only reject compact ASCII machine
    // dumps (base64, minified JSON/JS saved as `.txt`, etc.) so single-paragraph
    // English or CJK articles remain searchable.
    let non_ascii = prefix.iter().filter(|&&b| b >= 0x80).count();
    let whitespace = prefix.iter().filter(|b| b.is_ascii_whitespace()).count();
    non_ascii * 20 < prefix.len() && whitespace * 20 < prefix.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconditional_dev_noise_names_cover_gate_2a_additions() {
        for noise in [
            "node_modules",
            "DerivedData",
            "__pycache__",
            "Pods",
            "bower_components",
            "CMakeFiles",
            "site-packages",
            "dist-packages",
            "venv",
            "venv-py312",
            "my_venv",
            "_build",
            "cmake-build-debug",
            "CMake-Build-Release",
            "bazel-bin",
            "bazel-out",
            "bazel-testlogs",
            "__MACOSX",
            "xcuserdata",
            "apktool_out",
            ".mypy_cache",
            ".pytest_cache",
            ".ruff_cache",
            ".tox",
            ".nox",
            ".turbo",
            ".parcel-cache",
            ".svelte-kit",
            ".vite",
        ] {
            assert!(
                development_noise_name(noise),
                "expected Tier-A dev noise: {noise}"
            );
            assert!(
                content_noise_dir(noise),
                "expected Tier-A dir also treated as content noise: {noise}"
            );
        }
        for allowed in [
            "src",
            "docs",
            "build",
            "dist",
            "out",
            "target",
            "cmake-build",
        ] {
            assert!(
                !development_noise_name(allowed),
                "unexpected unconditional dev noise: {allowed}"
            );
        }
    }

    #[test]
    fn build_output_dir_names_and_caps_match_specification() {
        for candidate in [
            "target",
            "build",
            "dist",
            "out",
            "obj",
            "Debug",
            "Release",
            ".next",
            ".nuxt",
            ".output",
            "web-build",
            "android_build",
            "Xcode-BUILD",
        ] {
            assert!(
                is_build_output_dir_name(candidate),
                "expected build output candidate: {candidate}"
            );
        }
        for non_candidate in ["src", "docs", "builder", "rebuild", "output", "-build"] {
            assert!(
                !is_build_output_dir_name(non_candidate),
                "unexpected build output candidate: {non_candidate}"
            );
        }
        assert_eq!(max_text_document_bytes(Path::new("notes.md")), MAX_DOCUMENT);
        assert_eq!(max_text_document_bytes(Path::new("book.txt")), MAX_DOCUMENT);
        assert_eq!(
            max_text_document_bytes(Path::new("data.json")),
            MAX_CODE_DOCUMENT
        );
        assert_eq!(
            max_text_document_bytes(Path::new("table.csv")),
            MAX_CODE_DOCUMENT
        );
        assert_eq!(
            max_text_document_bytes(Path::new("table.tsv")),
            MAX_CODE_DOCUMENT
        );
        assert_eq!(
            max_text_document_bytes(Path::new("feed.xml")),
            MAX_CODE_DOCUMENT
        );
        assert_eq!(
            max_text_document_bytes(Path::new("app.log")),
            MAX_CODE_DOCUMENT
        );
        assert_eq!(
            max_text_document_bytes(Path::new("lib.rs")),
            MAX_CODE_DOCUMENT
        );
    }

    #[test]
    fn minified_blob_detector_skips_bundles_and_preserves_prose() {
        let minified_js = "function a(b){return b+1;}".repeat(500);
        assert!(is_minified_text_blob(
            Path::new("bundle.js"),
            minified_js.as_bytes()
        ));
        let minified_json = r#"{"k":"v","n":123},"#.repeat(600);
        assert!(is_minified_text_blob(
            Path::new("payload.json"),
            minified_json.as_bytes()
        ));
        let minified_txt_dump = "SGVsbG8gd29ybGQh".repeat(800);
        assert!(is_minified_text_blob(
            Path::new("dump.txt"),
            minified_txt_dump.as_bytes()
        ));
        // Multi-line normal code is kept.
        let normal_js = "function a(b) {\n  return b + 1;\n}\n".repeat(400);
        assert!(!is_minified_text_blob(
            Path::new("app.js"),
            normal_js.as_bytes()
        ));
        // Small single-line code (<= 8 KiB) is kept.
        let small_js = "function a(b){return b+1;}".repeat(100);
        assert!(!is_minified_text_blob(
            Path::new("tiny.js"),
            small_js.as_bytes()
        ));
        // Long single-paragraph natural-language prose (.txt) is kept.
        let prose = "semantic anchor phrase ".repeat(6000);
        assert!(!is_minified_text_blob(
            Path::new("large.txt"),
            prose.as_bytes()
        ));
        let cjk_prose = "这是自然语言中文长段落文本用于测试不分段文档。".repeat(400);
        assert!(!is_minified_text_blob(
            Path::new("article.txt"),
            cjk_prose.as_bytes()
        ));
    }
}
