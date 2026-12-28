use crate::{
    Hit, Mode, Result, absolute,
    diagnose::{CatalogValidator, HitInput, MetadataBatch},
    open_read, with_suffix,
};
use anyhow::{Context, bail, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

const KEY: &str = "external_volume";

/// How a mount instance is identified. Physical media are bound to one boot
/// session and IOKit registry entry; network shares are bound to their
/// credential-free source so a NAS reboot or reconnect keeps the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MountKind {
    Physical {
        media_id: u64,
        filesystem_id: [i32; 2],
        boot: String,
    },
    Network {
        protocol: String,
        sanitized_source: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "MountWire", into = "MountWire")]
pub(super) struct Mount {
    pub(super) path: PathBuf,
    uuid: String,
    kind: MountKind,
}

impl Mount {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            MountKind::Physical { .. } => "external",
            MountKind::Network { .. } => "network",
        }
    }

    fn protocol(&self) -> Option<&str> {
        match &self.kind {
            MountKind::Physical { .. } => None,
            MountKind::Network { protocol, .. } => Some(protocol),
        }
    }
}

/// Sidecar registration JSON. Registrations written before `mount_kind`
/// existed carry top-level physical fields (and an ignored `source`).
#[derive(Serialize, Deserialize)]
struct MountWire {
    path: PathBuf,
    uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mount_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filesystem_id: Option<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sanitized_source: Option<String>,
}

impl TryFrom<MountWire> for Mount {
    type Error = &'static str;

    fn try_from(wire: MountWire) -> std::result::Result<Self, Self::Error> {
        let kind = match wire.mount_kind.as_deref() {
            None | Some("physical") => MountKind::Physical {
                media_id: wire.media_id.ok_or("physical mount without media_id")?,
                filesystem_id: wire
                    .filesystem_id
                    .ok_or("physical mount without filesystem_id")?,
                boot: wire.boot.ok_or("physical mount without boot session")?,
            },
            Some("network") => MountKind::Network {
                protocol: wire.protocol.ok_or("network mount without protocol")?,
                sanitized_source: wire
                    .sanitized_source
                    .ok_or("network mount without source")?,
            },
            Some(_) => return Err("unknown mount kind"),
        };
        Ok(Self {
            path: wire.path,
            uuid: wire.uuid,
            kind,
        })
    }
}

impl From<Mount> for MountWire {
    fn from(mount: Mount) -> Self {
        let mut wire = Self {
            path: mount.path,
            uuid: mount.uuid,
            mount_kind: None,
            filesystem_id: None,
            media_id: None,
            boot: None,
            protocol: None,
            sanitized_source: None,
        };
        match mount.kind {
            MountKind::Physical {
                media_id,
                filesystem_id,
                boot,
            } => {
                wire.mount_kind = Some("physical".into());
                wire.media_id = Some(media_id);
                wire.filesystem_id = Some(filesystem_id);
                wire.boot = Some(boot);
            }
            MountKind::Network {
                protocol,
                sanitized_source,
            } => {
                wire.mount_kind = Some("network".into());
                wire.protocol = Some(protocol);
                wire.sanitized_source = Some(sanitized_source);
            }
        }
        wire
    }
}

#[derive(Clone)]
pub(super) struct Boundary {
    root: PathBuf,
    device: Option<u64>,
    nested: Vec<PathBuf>,
}

impl Boundary {
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn device(&self) -> Option<u64> {
        self.device
    }

    pub(super) fn allows(&self, path: &Path) -> bool {
        path.starts_with(&self.root) && !self.nested.iter().any(|nested| path.starts_with(nested))
    }
}

#[derive(Default)]
struct Mounted {
    eligible: Vec<Mount>,
    points: Vec<PathBuf>,
}

impl Mounted {
    fn boundary(&self, volume: &Mount) -> Boundary {
        Boundary {
            root: volume.path.clone(),
            device: None,
            nested: self
                .points
                .iter()
                .filter(|p| *p != &volume.path && p.starts_with(&volume.path))
                .cloned()
                .collect(),
        }
    }

    /// Physical identities include the boot session and media registry entry,
    /// so equality is a strict mount-instance check. Network identities hold
    /// only uuid, path, protocol and sanitized source, so the same share
    /// reconnected at the same mount point (e.g. after a NAS reboot) matches.
    fn matches(&self, volume: &Mount) -> bool {
        let mut matches = self
            .eligible
            .iter()
            .filter(|mounted| mounted.uuid == volume.uuid);
        matches.next() == Some(volume) && matches.next().is_none()
    }
}

fn mounted() -> Mounted {
    #[cfg(target_os = "macos")]
    return macos::mounted().unwrap_or_default();
    #[cfg(windows)]
    return windows::mounted().unwrap_or_default();
    #[cfg(not(any(target_os = "macos", windows)))]
    Mounted::default()
}

pub(super) fn is_external(path: &Path) -> bool {
    #[cfg(windows)]
    {
        windows::is_external(path)
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
            && path
                .components()
                .nth(1)
                .is_some_and(|part| part.as_os_str().eq_ignore_ascii_case("Volumes"))
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    const INIT: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let compress = |state: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0_u32; 64];
        let (words, _) = block.as_chunks::<4>();
        for (i, chunk) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    };

    let mut state = INIT;
    let (blocks, rem) = input.as_chunks::<64>();
    for block in blocks {
        compress(&mut state, block);
    }
    let mut tail = [0_u8; 64];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    if rem.len() >= 56 {
        compress(&mut state, &tail);
        tail.fill(0);
    }
    let bit_len = (input.len() as u64).wrapping_mul(8);
    tail[56..64].copy_from_slice(&bit_len.to_be_bytes());
    compress(&mut state, &tail);

    let mut digest = [0_u8; 32];
    let (digest_words, _) = digest.as_chunks_mut::<4>();
    for (out, word) in digest_words.iter_mut().zip(state) {
        *out = word.to_be_bytes();
    }
    digest
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn network_uuid(protocol: &str, sanitized_source: &str) -> Option<String> {
    let input = format!("lumen-netvol:{protocol}:{sanitized_source}");
    let digest = sha256_bytes(input.as_bytes());
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let uuid = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    uuid_valid(&uuid).then_some(uuid)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn sanitize_network_source(source: &str) -> String {
    let normalized = if let Some(unc) = source
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| source.strip_prefix(r"\\?\unc\"))
    {
        format!("//{}", unc.replace('\\', "/"))
    } else if source.starts_with(r"\\") || source.contains('\\') {
        source.replace('\\', "/")
    } else {
        source.to_owned()
    };
    let (scheme, rest) = match normalized.find("://") {
        Some(at) => normalized.split_at(at + 3),
        None if normalized.starts_with("//") => normalized.split_at(2),
        None => ("", normalized.as_str()),
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut base_end = authority.len();
    loop {
        let prefix = &authority[..base_end];
        let Some((before, suffix)) = prefix.rsplit_once('@') else {
            break;
        };
        if !before.is_empty()
            && (suffix.eq_ignore_ascii_case("ssl")
                || (!suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())))
        {
            base_end = before.len();
        } else {
            break;
        }
    }
    let user_split = authority[..base_end]
        .rsplit_once('@')
        .map_or(0, |(user, _)| user.len() + 1);
    let host = &authority[user_split..];
    format!(
        "{}{}{path}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase()
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn extract_volume_guid(raw: &str) -> Option<String> {
    let trimmed = raw.trim_end_matches('\0').trim();
    let prefix = trimmed.get(..11)?;
    if !prefix.eq_ignore_ascii_case(r"\\?\Volume{") && !prefix.eq_ignore_ascii_case(r"\\.\Volume{")
    {
        return None;
    }
    let inner = &trimmed[11..];
    let guid = inner
        .strip_suffix(r"}\")
        .or_else(|| inner.strip_suffix('}'))?;
    let lower = guid.to_ascii_lowercase();
    uuid_valid(&lower).then_some(lower)
}

fn folder(database: &Path) -> Result<PathBuf> {
    Ok(with_suffix(&absolute(database)?, "-external"))
}

fn uuid_valid(uuid: &str) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn check_folder_meta(meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    ensure!(
        meta.is_dir()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.permissions().mode() & 0o077 == 0,
        "external volume catalog must be in a user-only directory"
    );
    #[cfg(not(unix))]
    ensure!(
        meta.is_dir(),
        "external volume catalog must be in a user-only directory"
    );
    Ok(())
}

fn check_folder(path: &Path) -> Result<()> {
    check_folder_meta(&fs::symlink_metadata(path)?)
}

fn catalogs_in_dir(folder: &Path) -> (Vec<PathBuf>, bool) {
    let Ok(entries) = fs::read_dir(folder) else {
        return (Vec::new(), false);
    };
    let mut paths = Vec::new();
    let mut complete = true;
    for entry in entries {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let path = entry.path();
        let matches_name = path.extension().is_some_and(|e| e == "sqlite")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(uuid_valid);
        if !matches_name {
            continue;
        }
        match entry.file_type() {
            Ok(ft) if ft.is_file() => paths.push(path),
            Ok(_) => {}
            Err(_) => complete = false,
        }
    }
    paths.sort();
    (paths, complete)
}

fn is_registration_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        crate::is_volume_root(path) && path != Path::new("/")
    }
    #[cfg(not(windows))]
    {
        path.parent() == Some(Path::new("/Volumes"))
    }
}

fn registration(conn: &Connection) -> Option<Mount> {
    let value: String = conn
        .query_row("SELECT value FROM info WHERE key=?1", [KEY], |row| {
            row.get(0)
        })
        .ok()?;
    let volume: Mount = serde_json::from_str(&value).ok()?;
    (uuid_valid(&volume.uuid) && is_registration_path(&volume.path)).then_some(volume)
}

#[cfg(not(unix))]
fn system_time_stamp(time: Option<std::time::SystemTime>) -> Option<(i64, u32)> {
    let time = time?;
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => Some((
            i64::try_from(duration.as_secs()).ok()?,
            duration.subsec_nanos(),
        )),
        Err(err) => {
            let duration = err.duration();
            Some((
                -i64::try_from(duration.as_secs()).ok()?,
                duration.subsec_nanos(),
            ))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DirStamp {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    size: u64,
    #[cfg(unix)]
    nlink: u64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(not(unix))]
    modified: Option<(i64, u32)>,
    #[cfg(not(unix))]
    created: Option<(i64, u32)>,
    #[cfg(windows)]
    attributes: u32,
}

impl DirStamp {
    fn of(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            Self {
                dev: meta.dev(),
                ino: meta.ino(),
                size: meta.size(),
                nlink: meta.nlink(),
                mtime: meta.mtime(),
                mtime_nsec: meta.mtime_nsec(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            }
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            use std::os::windows::fs::MetadataExt;
            Self {
                size: meta.len(),
                modified: system_time_stamp(meta.modified().ok()),
                created: system_time_stamp(meta.created().ok()),
                #[cfg(windows)]
                attributes: meta.file_attributes(),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(not(unix))]
    size: u64,
    #[cfg(not(unix))]
    modified: Option<(i64, u32)>,
    #[cfg(not(unix))]
    created: Option<(i64, u32)>,
    #[cfg(windows)]
    attributes: u32,
}

impl FileId {
    fn of(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            Self {
                dev: meta.dev(),
                ino: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            use std::os::windows::fs::MetadataExt;
            Self {
                size: meta.len(),
                modified: system_time_stamp(meta.modified().ok()),
                created: system_time_stamp(meta.created().ok()),
                #[cfg(windows)]
                attributes: meta.file_attributes(),
            }
        }
    }
}

struct CachedSidecar {
    path: PathBuf,
    file_id: FileId,
    conn: Connection,
    reg_version: i64,
    mount: Option<Mount>,
}

impl CachedSidecar {
    fn open(path: PathBuf, file_id: FileId) -> Option<Self> {
        #[cfg(test)]
        test_counters::record_sidecar_open();
        let conn = open_read(&path).ok()?;
        let (reg_version, mount) = read_sidecar_registration(&conn, &path)?;
        Some(Self {
            path,
            file_id,
            conn,
            reg_version,
            mount,
        })
    }

    fn refresh(&mut self) -> bool {
        let Ok(version) = crate::name_fast::data_version(&self.conn) else {
            return false;
        };
        if version == self.reg_version {
            return true;
        }
        let Some((reg_version, mount)) = read_sidecar_registration(&self.conn, &self.path) else {
            return false;
        };
        self.reg_version = reg_version;
        self.mount = mount;
        true
    }
}

fn read_sidecar_registration(conn: &Connection, path: &Path) -> Option<(i64, Option<Mount>)> {
    crate::diagnose::read_snapshot(conn, |snapshot| {
        let version = crate::name_fast::data_version(snapshot)?;
        let mount = registration(snapshot).filter(|volume| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem == volume.uuid)
        });
        Ok((version, mount))
    })
    .ok()
}

struct CachedPrimary {
    file_id: FileId,
    conn: Connection,
    deny_version: i64,
    deny: Option<Vec<PathBuf>>,
}

fn read_primary_deny(conn: &Connection) -> Result<(i64, Option<Vec<PathBuf>>)> {
    crate::diagnose::read_snapshot(conn, |snapshot| {
        let version = crate::name_fast::data_version(snapshot)?;
        let deny = crate::saved_index_scope(snapshot)?.map(|scope| scope.deny);
        Ok((version, deny))
    })
}

#[derive(Default)]
struct DatabaseCache {
    primary: Option<CachedPrimary>,
    dir_stamp: Option<DirStamp>,
    sidecars: Vec<CachedSidecar>,
}

impl DatabaseCache {
    fn deny_rules(&mut self, database: &Path) -> Result<Vec<PathBuf>> {
        let meta = fs::symlink_metadata(database)?;
        ensure!(meta.is_file(), "index is not a regular file");
        let id = FileId::of(&meta);
        if let Some(primary) = &mut self.primary {
            if primary.file_id == id {
                let version = crate::name_fast::data_version(&primary.conn)?;
                if version != primary.deny_version {
                    let (new_version, new_deny) = read_primary_deny(&primary.conn)?;
                    primary.deny_version = new_version;
                    primary.deny = new_deny;
                }
                return primary
                    .deny
                    .clone()
                    .context("main catalog scope is not verified");
            }
            self.primary = None;
        }
        #[cfg(test)]
        test_counters::record_primary_open();
        let conn = open_read(database)?;
        let (deny_version, deny) = read_primary_deny(&conn)?;
        self.primary = Some(CachedPrimary {
            file_id: id,
            conn,
            deny_version,
            deny: deny.clone(),
        });
        deny.context("main catalog scope is not verified")
    }

    fn refresh_sidecars(&mut self, database: &Path) {
        let Ok(dir) = folder(database) else {
            self.clear_sidecars();
            return;
        };
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            self.clear_sidecars();
            return;
        };
        if check_folder_meta(&meta).is_err() {
            self.clear_sidecars();
            return;
        }
        let stamp = DirStamp::of(&meta);
        if self.dir_stamp == Some(stamp) && self.reuse_cached_sidecars() {
            return;
        }
        self.rescan_sidecars(&dir, stamp);
    }

    fn clear_sidecars(&mut self) {
        self.dir_stamp = None;
        self.sidecars.clear();
    }

    fn reuse_cached_sidecars(&mut self) -> bool {
        for sidecar in &mut self.sidecars {
            let Ok(meta) = fs::symlink_metadata(&sidecar.path) else {
                return false;
            };
            if !meta.is_file() || FileId::of(&meta) != sidecar.file_id || !sidecar.refresh() {
                return false;
            }
        }
        true
    }

    fn rescan_sidecars(&mut self, dir: &Path, stamp: DirStamp) {
        #[cfg(test)]
        test_counters::record_dir_scan();
        let (paths, mut complete) = catalogs_in_dir(dir);
        let mut previous: HashMap<PathBuf, CachedSidecar> = self
            .sidecars
            .drain(..)
            .map(|entry| (entry.path.clone(), entry))
            .collect();
        let mut next = Vec::with_capacity(paths.len());
        for path in paths {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                complete = false;
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let id = FileId::of(&meta);
            let cached = match previous.remove(&path) {
                Some(mut existing) if existing.file_id == id => {
                    existing.refresh().then_some(existing)
                }
                _ => CachedSidecar::open(path, id),
            };
            if let Some(entry) = cached {
                next.push(entry);
            } else {
                complete = false;
            }
        }
        self.sidecars = next;
        self.dir_stamp = complete.then_some(stamp);
    }

    fn active_indices(&self) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut indices = Vec::new();
        for (i, sidecar) in self.sidecars.iter().enumerate() {
            if let Some(mount) = &sidecar.mount
                && seen.insert(mount.uuid.clone())
            {
                indices.push(i);
            }
        }
        indices
    }
}

const MAX_CACHED_DATABASES: usize = 8;

#[derive(Default)]
struct ExternalCacheRegistry {
    epoch: u64,
    entries: HashMap<PathBuf, DatabaseCache>,
    order: Vec<PathBuf>,
}

fn cache_registry() -> &'static Mutex<ExternalCacheRegistry> {
    static CACHE: OnceLock<Mutex<ExternalCacheRegistry>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

struct CacheLease {
    key: PathBuf,
    epoch: u64,
    cache: Option<DatabaseCache>,
}

impl CacheLease {
    fn acquire(database: &Path) -> Result<Self> {
        let key = absolute(database)?;
        let mut guard = cache_registry().lock().unwrap();
        let epoch = guard.epoch;
        let cache = guard.entries.remove(&key).unwrap_or_default();
        guard.order.retain(|item| item != &key);
        Ok(Self {
            key,
            epoch,
            cache: Some(cache),
        })
    }
}

impl Drop for CacheLease {
    fn drop(&mut self) {
        let Some(cache) = self.cache.take() else {
            return;
        };
        if cache.primary.is_none() && cache.dir_stamp.is_none() && cache.sidecars.is_empty() {
            return;
        }
        let mut guard = cache_registry().lock().unwrap();
        if guard.epoch != self.epoch {
            return;
        }
        let ExternalCacheRegistry { entries, order, .. } = &mut *guard;
        entries.retain(|path, _| path.exists());
        order.retain(|path| entries.contains_key(path));
        if entries.len() >= MAX_CACHED_DATABASES
            && let Some(oldest) = order.first().cloned()
        {
            order.remove(0);
            entries.remove(&oldest);
        }
        entries.insert(self.key.clone(), cache);
        order.push(self.key.clone());
    }
}

fn invalidate_cache(database: &Path) {
    let key = absolute(database).unwrap_or_else(|_| database.to_path_buf());
    let mut guard = cache_registry().lock().unwrap();
    guard.epoch = guard.epoch.wrapping_add(1);
    guard.entries.remove(&key);
    guard.order.retain(|item| item != &key);
}

#[cfg(test)]
mod test_counters {
    use std::cell::Cell;

    thread_local! {
        static DIR_SCANS: Cell<usize> = const { Cell::new(0) };
        static SIDECAR_OPENS: Cell<usize> = const { Cell::new(0) };
        static PRIMARY_OPENS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_dir_scan() {
        DIR_SCANS.with(|count| count.set(count.get() + 1));
    }

    pub(super) fn record_sidecar_open() {
        SIDECAR_OPENS.with(|count| count.set(count.get() + 1));
    }

    pub(super) fn record_primary_open() {
        PRIMARY_OPENS.with(|count| count.set(count.get() + 1));
    }

    #[cfg(target_os = "macos")]
    pub(super) fn snapshot() -> (usize, usize, usize) {
        (
            DIR_SCANS.with(Cell::get),
            SIDECAR_OPENS.with(Cell::get),
            PRIMARY_OPENS.with(Cell::get),
        )
    }
}

#[derive(Serialize)]
pub struct VolumeStatus {
    uuid: String,
    path: PathBuf,
    /// "external" for physical media, "network" for SMB/NFS/AFP/WebDAV shares.
    #[serde(default)]
    pub kind: String,
    /// Normalized network protocol ("smb", "nfs", "afp", "webdav").
    #[serde(default)]
    pub protocol: Option<String>,
    /// An eligible physical or network volume is mounted here now.
    available: bool,
    /// A valid catalog is bound to this mount instance.
    indexed: bool,
    /// An older snapshot exists and needs an explicit refresh.
    needs_refresh: bool,
}

pub fn volumes(database: &Path) -> Vec<VolumeStatus> {
    let Ok(mut lease) = CacheLease::acquire(database) else {
        return Vec::new();
    };
    let cache = lease.cache.as_mut().unwrap();
    let (deny, registered) = match cache.deny_rules(&lease.key) {
        Ok(deny) => {
            cache.refresh_sidecars(&lease.key);
            let registered = cache
                .active_indices()
                .into_iter()
                .filter_map(|i| cache.sidecars[i].mount.clone())
                .collect::<Vec<_>>();
            (deny, registered)
        }
        // Before first indexing the panel can list eligible devices, but
        // publishing an existing catalog requires a verified primary scope.
        Err(_) if database.try_exists().is_ok_and(|exists| !exists) => (Vec::new(), Vec::new()),
        Err(_) => return Vec::new(),
    };
    let attached = mounted();
    let uuids: std::collections::BTreeSet<_> = registered
        .iter()
        .chain(&attached.eligible)
        .map(|volume| &volume.uuid)
        .collect();
    uuids
        .into_iter()
        .filter_map(|uuid| {
            let old = registered.iter().find(|volume| &volume.uuid == uuid);
            let current = attached
                .eligible
                .iter()
                .find(|volume| &volume.uuid == uuid && attached.matches(volume));
            let indexed = old.is_some() && old == current;
            let volume = current.or(old)?;
            let path = &volume.path;
            if !permitted(&deny, path) {
                return None;
            }
            Some(VolumeStatus {
                uuid: uuid.clone(),
                path: path.clone(),
                kind: volume.kind_label().into(),
                protocol: volume.protocol().map(str::to_owned),
                available: current.is_some(),
                indexed,
                needs_refresh: old.is_some() && !indexed,
            })
        })
        .collect()
}

fn deny_rules(database: &Path) -> Result<Vec<PathBuf>> {
    let conn = open_read(database)?;
    let scope = crate::saved_index_scope(&conn)?.context("main catalog scope is not verified")?;
    Ok(scope.deny)
}

fn permitted(deny: &[PathBuf], path: &Path) -> bool {
    !deny
        .iter()
        .any(|rule| crate::platform::denied_by(path, rule))
}

pub fn index_volume(
    database: &Path,
    root: &Path,
    expected_uuid: Option<&str>,
    progress: Option<&crate::ScanProgressReporter>,
) -> Result<crate::ScanStats> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "macos")]
    let _io = crate::platform::NoMaterialization::enter()?;
    let root = absolute(root)?;
    #[cfg(windows)]
    ensure!(
        crate::is_volume_root(&root) && is_external(&root),
        "select the mount point of an external or network volume"
    );
    #[cfg(not(windows))]
    ensure!(
        root.parent() == Some(Path::new("/Volumes")),
        "select the mount point of an external or network volume"
    );
    ensure!(
        database.try_exists()?,
        "create the main Lumen index before adding external volumes"
    );
    let deny = deny_rules(database)?;
    ensure!(
        permitted(&deny, &root),
        "the configured scope excludes this volume"
    );
    let attached = mounted();
    let mut matches = attached
        .eligible
        .iter()
        .filter(|volume| volume.path == root);
    let Some(volume) = matches.next() else {
        bail!("select the mount point of a supported external or network volume");
    };
    ensure!(
        matches.next().is_none() && attached.matches(volume),
        "external volume mount identity is ambiguous"
    );
    ensure!(
        expected_uuid.is_none_or(|expected| expected.eq_ignore_ascii_case(&volume.uuid)),
        "the selected external volume was replaced"
    );
    let metadata = fs::symlink_metadata(&root)?;
    let current = mounted();
    ensure!(
        metadata.is_dir() && current.matches(volume),
        "the selected external volume changed"
    );
    let directory = folder(database)?;
    crate::secure_dir(&directory)?;
    check_folder(&directory)?;
    let catalog = directory.join(format!("{}.sqlite", volume.uuid));
    let (mut conn, _lease) = crate::open_write(&catalog, true)?;
    // A partially completed manual scan must never become searchable.
    conn.execute("DELETE FROM info WHERE key=?1", [KEY])?;
    #[cfg(unix)]
    let device = Some(metadata.dev());
    #[cfg(windows)]
    let device = windows::volume_serial(&root);
    #[cfg(not(any(unix, windows)))]
    let device = None;
    let boundary = Boundary {
        device,
        ..current.boundary(volume)
    };
    let stats = crate::index::scan_external(&catalog, &mut conn, boundary, deny, progress)?;
    let current = mounted();
    ensure!(
        current.matches(volume),
        "external volume was disconnected or replaced during indexing"
    );
    conn.execute(
        "INSERT INTO info(key,value) VALUES(?1,?2)",
        params![KEY, serde_json::to_string(volume)?],
    )?;
    invalidate_cache(database);
    Ok(stats)
}

pub fn forget_volume(database: &Path, uuid: &str) -> Result<bool> {
    ensure!(uuid_valid(uuid), "expected a volume UUID");
    let directory = folder(database)?;
    if !directory.exists() {
        return Ok(false);
    }
    check_folder(&directory)?;
    let catalog = directory.join(format!("{}.sqlite", uuid.to_ascii_lowercase()));
    if !fs::symlink_metadata(&catalog).is_ok_and(|m| m.is_file()) {
        return Ok(false);
    }
    let (mut conn, _lease) = crate::open_write(&catalog, true)?;
    let tx = conn.transaction()?;
    let removed = tx.execute("DELETE FROM info WHERE key=?1", [KEY])? > 0;
    // Retire private metadata transactionally without unlinking the SQLite
    // database under a reader or releasing the writer lease early.
    tx.execute_batch(
        "INSERT INTO name_fts(name_fts) VALUES('delete-all'); DELETE FROM item; DELETE FROM info;",
    )?;
    tx.commit()?;
    invalidate_cache(database);
    Ok(removed)
}

pub(super) fn append_hits(
    database: &Path,
    query: &str,
    mode: Mode,
    limit: usize,
    hits: &mut Vec<Hit>,
) {
    append_hits_with(database, query, mode, limit, hits, mounted);
}

fn append_hits_with(
    database: &Path,
    query: &str,
    mode: Mode,
    limit: usize,
    hits: &mut Vec<Hit>,
    mount_state: impl Fn() -> Mounted,
) {
    let mut paths = MetadataBatch::default();
    append_mounted(
        database,
        query,
        mode,
        limit,
        hits,
        mount_state,
        |conn, catalog, volume, found, _budget| {
            // Keystroke search never stats across the network: a slow or hung
            // share must not stall typing. The non-blocking mount identity and
            // the catalog gate these rows; validate_batch and diagnose stay
            // strict before any action.
            if matches!(volume.kind, MountKind::Network { .. }) {
                return;
            }
            #[cfg(target_os = "macos")]
            let Ok(_io) = crate::platform::NoMaterialization::enter() else {
                found.clear();
                return;
            };
            check_rows(conn, catalog, found, |validator, hit| {
                validator.check(
                    &mut paths,
                    Path::new(&hit.path),
                    &hit.kind,
                    &hit.availability,
                    None,
                    None,
                )
            });
        },
    );
}

fn append_mounted(
    database: &Path,
    query: &str,
    mode: Mode,
    limit: usize,
    hits: &mut Vec<Hit>,
    mount_state: impl Fn() -> Mounted,
    mut check: impl FnMut(&Connection, &Path, &Mount, &mut Vec<Hit>, usize),
) {
    // Old releases allowed raw /Volumes scopes in the main catalog. Only
    // the separately opted-in catalog can now publish one of those paths.
    hits.retain(|hit| !is_external(Path::new(&hit.path)));
    let sort = crate::query::Terms::parse(&crate::norm(query.trim()))
        .map_or(lumen_domain::SearchSort::Relevance, |terms| terms.sort);
    if !matches!(mode, Mode::Name | Mode::All)
        || limit == 0
        || (!sort.is_explicit() && hits.len() >= limit)
    {
        return;
    }
    let Ok(mut lease) = CacheLease::acquire(database) else {
        return;
    };
    let cache = lease.cache.as_mut().unwrap();
    cache.refresh_sidecars(&lease.key);
    let fetch_limit = if sort.is_explicit() {
        limit.clamp(1, 100)
    } else {
        100
    };
    let candidates: Vec<_> = cache
        .active_indices()
        .into_iter()
        .filter_map(|sidecar_idx| {
            let sidecar = &cache.sidecars[sidecar_idx];
            let volume = sidecar.mount.clone()?;
            let found =
                super::search_with_names(&sidecar.conn, query, Mode::Name, fetch_limit, None, None)
                    .ok()?;
            (!found.is_empty()).then_some(Candidates {
                sidecar: sidecar_idx,
                reg_version: sidecar.reg_version,
                volume,
                found,
            })
        })
        .collect();
    if sort.is_explicit() {
        let budget = limit;
        let ext_hits: Vec<Hit> = filter_mounted(
            &lease.key,
            cache,
            candidates,
            mount_state,
            |hit| Path::new(&hit.path),
            |conn, catalog, volume, found| {
                check(conn, catalog, volume, found, budget);
            },
        )
        .collect();
        if !ext_hits.is_empty() {
            let mut seen: std::collections::HashSet<String> =
                hits.iter().map(|hit| hit.path.clone()).collect();
            for hit in ext_hits {
                if seen.insert(hit.path.clone()) {
                    hits.push(hit);
                }
            }
            hits.sort_by(|a, b| {
                let a_weak = lumen_domain::search_fusion::is_weak_path_match(&a.matched_by);
                let b_weak = lumen_domain::search_fusion::is_weak_path_match(&b.matched_by);
                a_weak
                    .cmp(&b_weak)
                    .then_with(|| {
                        lumen_domain::search_fusion::compare_file_sort_meta(
                            sort,
                            a.mtime,
                            a.size_bytes,
                            a.kind == "directory",
                            b.mtime,
                            b.size_bytes,
                            b.kind == "directory",
                        )
                    })
                    .then_with(|| a.path.cmp(&b.path))
            });
            hits.truncate(limit);
        }
        return;
    }
    let budget = limit - hits.len();
    hits.extend(
        filter_mounted(
            &lease.key,
            cache,
            candidates,
            mount_state,
            |hit| Path::new(&hit.path),
            |conn, catalog, volume, found| {
                check(conn, catalog, volume, found, budget);
            },
        )
        .take(budget),
    );
}

struct Candidates<T> {
    sidecar: usize,
    reg_version: i64,
    volume: Mount,
    found: Vec<T>,
}

struct Visibility {
    deny: Vec<PathBuf>,
    mounts: Mounted,
}

impl Visibility {
    fn read(
        database: &Path,
        cache: &mut DatabaseCache,
        mount_state: &impl Fn() -> Mounted,
    ) -> Option<Self> {
        Some(Self {
            deny: cache.deny_rules(database).ok()?,
            mounts: mount_state(),
        })
    }

    fn boundary(&self, volume: &Mount) -> Option<Boundary> {
        self.mounts
            .matches(volume)
            .then(|| self.mounts.boundary(volume))
    }

    fn allows(&self, boundary: &Boundary, path: &Path) -> bool {
        boundary.allows(path) && permitted(&self.deny, path)
    }
}

fn filter_mounted<T>(
    database: &Path,
    cache: &mut DatabaseCache,
    mut candidates: Vec<Candidates<T>>,
    mount_state: impl Fn() -> Mounted,
    path_of: impl Fn(&T) -> &Path,
    mut check: impl FnMut(&Connection, &Path, &Mount, &mut Vec<T>),
) -> impl Iterator<Item = T> {
    if !candidates.is_empty()
        && let Some(initial) = Visibility::read(database, cache, &mount_state)
    {
        candidates.retain_mut(|group| {
            let Some(boundary) = initial.boundary(&group.volume) else {
                return false;
            };
            group
                .found
                .retain(|value| initial.allows(&boundary, path_of(value)));
            if !group.found.is_empty() {
                let sidecar = &cache.sidecars[group.sidecar];
                check(
                    &sidecar.conn,
                    &sidecar.path,
                    &group.volume,
                    &mut group.found,
                );
            }
            !group.found.is_empty()
        });
    } else {
        candidates.clear();
    }
    // Do not publish any candidate until all filesystem validation has finished.
    // One fresh policy/mount snapshot gates the whole batch, with a fresh
    // registration check per sidecar, including nested mount points.
    if !candidates.is_empty()
        && let Some(latest) = Visibility::read(database, cache, &mount_state)
    {
        candidates.retain_mut(|group| {
            let Some(boundary) = latest.boundary(&group.volume) else {
                return false;
            };
            let sidecar = &mut cache.sidecars[group.sidecar];
            if crate::name_fast::data_version(&sidecar.conn).ok() != Some(group.reg_version)
                && (!sidecar.refresh() || sidecar.mount.as_ref() != Some(&group.volume))
            {
                return false;
            }
            group
                .found
                .retain(|value| latest.allows(&boundary, path_of(value)));
            !group.found.is_empty()
        });
    } else {
        candidates.clear();
    }
    candidates.into_iter().flat_map(|group| group.found)
}

fn check_rows<T>(
    conn: &Connection,
    catalog: &Path,
    values: &mut Vec<T>,
    mut check: impl FnMut(&CatalogValidator<'_>, &T) -> bool,
) {
    if let Ok(snapshot) = conn.unchecked_transaction()
        && let Some(validator) = CatalogValidator::new(&snapshot, catalog)
    {
        values.retain(|value| check(&validator, value));
    } else {
        values.clear();
    }
}

pub(super) fn validate_batch(
    database: &Path,
    hits: &[HitInput<'_>],
    visible: &mut [bool],
    paths: &mut MetadataBatch,
) {
    let external: Vec<_> = hits
        .iter()
        .enumerate()
        .filter(|&(_, &(path, _, _, stamp, _))| stamp.is_none() && is_external(Path::new(path)))
        .collect();
    if external.is_empty() {
        return;
    }
    let Ok(mut lease) = CacheLease::acquire(database) else {
        return;
    };
    let cache = lease.cache.as_mut().unwrap();
    cache.refresh_sidecars(&lease.key);
    let candidates = cache
        .active_indices()
        .into_iter()
        .filter_map(|sidecar_idx| {
            let sidecar = &cache.sidecars[sidecar_idx];
            let volume = sidecar.mount.clone()?;
            let found = external
                .iter()
                .copied()
                .filter(|&(_, &(path, ..))| Path::new(path).starts_with(&volume.path))
                .collect::<Vec<_>>();
            (!found.is_empty()).then_some(Candidates {
                sidecar: sidecar_idx,
                reg_version: sidecar.reg_version,
                volume,
                found,
            })
        })
        .collect();
    for (index, _) in filter_mounted(
        &lease.key,
        cache,
        candidates,
        mounted,
        |&(_, &(path, ..))| Path::new(path),
        |conn, catalog, _, selected| {
            check_rows(
                conn,
                catalog,
                selected,
                |validator, &(_, &(path, kind, availability, stamp, matched_by))| {
                    validator.check(
                        paths,
                        Path::new(path),
                        kind,
                        availability,
                        stamp,
                        matched_by,
                    )
                },
            )
        },
    ) {
        visible[index] = true;
    }
}

pub(super) fn diagnose(database: &Path, path: &Path) -> Option<crate::Diagnosis> {
    let mut lease = CacheLease::acquire(database).ok()?;
    let cache = lease.cache.as_mut().unwrap();
    cache.refresh_sidecars(&lease.key);
    let candidates = cache
        .active_indices()
        .into_iter()
        .filter_map(|sidecar_idx| {
            let sidecar = &cache.sidecars[sidecar_idx];
            let volume = sidecar.mount.clone()?;
            path.starts_with(&volume.path).then_some(Candidates {
                sidecar: sidecar_idx,
                reg_version: sidecar.reg_version,
                volume,
                found: vec![(path, None)],
            })
        })
        .collect();
    filter_mounted(
        &lease.key,
        cache,
        candidates,
        mounted,
        |&(path, _)| path,
        |_, catalog, _, selected| {
            selected[0].1 = Some(crate::diagnose::diagnose_catalog(catalog, path));
        },
    )
    .next()?
    .1
}

pub(super) fn check_primary_scope(scope: &crate::Scope) -> Result<()> {
    for root in scope.roots.iter().chain(&scope.allow) {
        ensure!(
            !is_external(&absolute(root)?),
            "external volumes require the explicit index-volume command"
        );
    }
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(windows, allow(dead_code))]
pub(super) fn retain_local_watch_scope(scope: &mut crate::Scope) -> Result<()> {
    // An older saved scope may mix local and external roots. Keep its local
    // half, but never let an empty filtered list expand into the default root
    // or remove an allowlist whose entries were all external.
    for paths in [&mut scope.roots, &mut scope.allow] {
        if paths.is_empty() {
            continue;
        }
        paths.retain(|path| absolute(path).is_ok_and(|path| !is_external(&path)));
        ensure!(
            !paths.is_empty(),
            "the saved index scope has no local coverage; set an explicit local scope or use index-volume"
        );
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        ffi::CStr,
        os::unix::fs::{MetadataExt, symlink},
        sync::{Mutex, MutexGuard},
    };

    // Serialize tests that exercise the process-wide ExternalCacheRegistry epoch/LRU.
    fn lock_cache_tests() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    const UUID: &str = "01234567-89ab-cdef-0123-456789abcdef";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let mut template = *b"/private/tmp/lumen-external-test-XXXXXX\0";
            let path = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
            assert!(!path.is_null());
            Self(PathBuf::from(
                unsafe { CStr::from_ptr(path) }.to_str().unwrap(),
            ))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mount(path: PathBuf, filesystem_id: [i32; 2]) -> Mount {
        Mount {
            path,
            uuid: UUID.into(),
            kind: MountKind::Physical {
                filesystem_id,
                boot: "test-boot".into(),
                media_id: 1,
            },
        }
    }

    fn physical_mut(volume: &mut Mount) -> (&mut [i32; 2], &mut u64) {
        match &mut volume.kind {
            MountKind::Physical {
                filesystem_id,
                media_id,
                ..
            } => (filesystem_id, media_id),
            MountKind::Network { .. } => unreachable!("test volume is physical"),
        }
    }

    #[test]
    fn external_snapshots_fail_closed_for_disconnection_replacement_and_forget() {
        let _cache_guard = lock_cache_tests();
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();
        let sidecar = directory.join(format!("{UUID}.sqlite"));
        let root = PathBuf::from("/Volumes/Lumen-Synthetic-External");
        let volume = mount(root.clone(), [42, 1]);
        let nested = root.join("Nested");
        let (conn, lease) = crate::open_write(&sidecar, true).unwrap();
        for relative in ["report.txt", "report-other.txt", "Nested/report-secret.txt"] {
            let path = root.join(relative);
            let name = path.file_name().unwrap().to_str().unwrap();
            conn.execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
                 VALUES(?1,?2,'file','local',?2,'','',?1)",
                params![path.to_str().unwrap(), name],
            ).unwrap();
        }
        conn.execute(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO info(key,value) VALUES(?1,?2)",
            params![KEY, serde_json::to_string(&volume).unwrap()],
        )
        .unwrap();
        drop((conn, lease));

        let state = |eligible: Vec<Mount>| Mounted {
            eligible,
            points: vec![root.clone(), nested.clone()],
        };
        let query_during_validation = |resolver: &dyn Fn() -> Mounted, validate: &dyn Fn(&Hit)| {
            let mut hits = Vec::new();
            append_mounted(
                &primary,
                "report",
                Mode::Name,
                20,
                &mut hits,
                resolver,
                |_, _, _, candidates, limit| {
                    candidates.truncate(limit);
                    candidates.iter().for_each(validate);
                },
            );
            hits.into_iter().map(|hit| hit.name).collect::<Vec<_>>()
        };
        let query = |resolver: &dyn Fn() -> Mounted| query_during_validation(resolver, &|_| {});
        let active = || state(vec![volume.clone()]);
        assert!(query(&active).is_empty());
        let (conn, _lease) = crate::open_write(&primary, true).unwrap();
        let mut scope = crate::Scope {
            roots: vec![scratch.0.clone()],
            ..crate::Scope::default()
        };
        conn.execute(
            "INSERT INTO info(key,value) VALUES('scope',?1)",
            [serde_json::to_string(&scope).unwrap()],
        )
        .unwrap();
        assert_eq!(query(&active), ["report.txt", "report-other.txt"]);
        assert!(query(&Mounted::default).is_empty());
        let mut replacement = volume.clone();
        replacement.uuid = "01234567-89ab-cdef-0123-456789abcdee".into();
        assert!(query(&|| state(vec![replacement.clone()])).is_empty());
        let mut reconnected = volume.clone();
        physical_mut(&mut reconnected).0[0] += 1;
        assert!(query(&|| state(vec![reconnected.clone()])).is_empty());
        let mut reused_mount = volume.clone();
        *physical_mut(&mut reused_mount).1 += 1;
        assert!(query(&|| state(vec![reused_mount.clone()])).is_empty());
        assert!(query(&|| state(vec![volume.clone(), volume.clone()])).is_empty());
        let calls = Cell::new(0);
        // Two hits share one mount snapshot before validation and one after it.
        let checked = Cell::new(0);
        assert_eq!(
            query_during_validation(
                &|| {
                    calls.set(calls.get() + 1);
                    active()
                },
                &|_| {
                    assert_eq!(calls.get(), 1);
                    checked.set(checked.get() + 1);
                }
            ),
            ["report.txt", "report-other.txt"]
        );
        assert_eq!(checked.get(), 2);
        assert_eq!(calls.get(), 2);

        for latest in [None, Some(reconnected)] {
            let changed = Cell::new(false);
            let result = query_during_validation(
                &|| {
                    if changed.get() {
                        state(latest.iter().cloned().collect())
                    } else {
                        active()
                    }
                },
                &|_| changed.set(true),
            );
            assert!(changed.get(), "volume changed during candidate validation");
            assert!(result.is_empty());
        }

        let changed = Cell::new(false);
        assert!(
            query_during_validation(
                &|| {
                    let mut mounts = active();
                    if !changed.get() {
                        mounts.points.retain(|path| path != &nested);
                    }
                    mounts
                },
                &|hit| {
                    if hit.name == "report-secret.txt" {
                        changed.set(true);
                    }
                }
            )
            .iter()
            .all(|name| name != "report-secret.txt")
        );
        assert!(changed.get(), "new nested mount appeared during validation");

        let save_scope = |scope: &crate::Scope| {
            conn.execute(
                "UPDATE info SET value=?1 WHERE key='scope'",
                [serde_json::to_string(scope).unwrap()],
            )
            .unwrap();
        };
        let denied_file = crate::Scope {
            deny: vec![root.join("report.txt")],
            ..scope.clone()
        };
        assert_eq!(
            query_during_validation(&active, &|_| save_scope(&denied_file)),
            ["report-other.txt"]
        );

        scope.deny = vec![root.clone()];
        save_scope(&scope);
        assert!(query(&active).is_empty());
        assert!(forget_volume(&primary, UUID).unwrap());
        assert!(!forget_volume(&primary, UUID).unwrap());
        let reader = open_read(&sidecar).unwrap();
        assert!(registration(&reader).is_none());
        assert_eq!(
            reader
                .query_row("SELECT COUNT(*) FROM item", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn explicit_external_scan_stays_within_one_device_and_indexes_names_only() {
        let scratch = Scratch::new();
        let root = scratch.0.join("volume");
        for directory in ["System", "Nested", "Users/Shared", "denied"] {
            fs::create_dir_all(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("secret.txt"), "ignored words").unwrap();
        }
        let body = "private body must not be indexed";
        fs::write(root.join("report.txt"), body).unwrap();
        symlink(root.join("report.txt"), root.join("linked.txt")).unwrap();
        let device = fs::metadata(&root).unwrap().dev();
        let sidecar = scratch.0.join("volume.sqlite");
        let (mut conn, _lease) = crate::open_write(&sidecar, true).unwrap();
        let boundary = Boundary {
            root: root.clone(),
            device: Some(device),
            nested: vec![root.join("Nested")],
        };
        crate::index::scan_external(
            &sidecar,
            &mut conn,
            boundary.clone(),
            vec![root.join("denied")],
            None,
        )
        .unwrap();
        let query = |conn: &Connection, name: &str, mode| {
            super::super::search_with_names(conn, name, mode, 20, None, None).unwrap()
        };
        assert_eq!(query(&conn, "report", Mode::Name).len(), 1);
        assert!(query(&conn, "secret", Mode::Name).is_empty());
        assert!(query(&conn, "linked", Mode::Name).is_empty());
        assert!(query(&conn, body, Mode::Text).is_empty());
        let wrong_device = Boundary {
            device: Some(device + 1),
            ..boundary
        };
        assert!(
            crate::index::scan_external(&sidecar, &mut conn, wrong_device, Vec::new(), None)
                .is_err()
        );
        assert!(query(&conn, "report", Mode::Name).is_empty());
    }

    #[test]
    fn mixed_legacy_watch_scope_never_widens_to_the_startup_volume() {
        let external = PathBuf::from("/Volumes/Lumen-Synthetic");
        let local = PathBuf::from("/Users/Example");
        let mut mixed = crate::Scope {
            roots: vec![local.clone(), external.clone()],
            allow: vec![local.clone(), external.clone()],
            ..crate::Scope::default()
        };
        retain_local_watch_scope(&mut mixed).unwrap();
        assert_eq!(mixed.roots, std::slice::from_ref(&local));
        assert_eq!(mixed.allow, std::slice::from_ref(&local));
        mixed.allow = vec![external];
        assert!(retain_local_watch_scope(&mut mixed).is_err());
    }

    #[test]
    fn registration_cache_skips_repeat_dir_scans_and_cold_opens_while_failing_closed() {
        let _cache_guard = lock_cache_tests();
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();
        let sidecar = directory.join(format!("{UUID}.sqlite"));
        let root = PathBuf::from("/Volumes/Lumen-Cached-External");
        let volume = mount(root.clone(), [77, 2]);
        let (sidecar_conn, lease) = crate::open_write(&sidecar, true).unwrap();
        for name in ["alpha.txt", "alpha-secret.txt"] {
            let path = root.join(name);
            sidecar_conn
                .execute(
                    "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
                     VALUES(?1,?2,'file','local',?2,'','',?1)",
                    params![path.to_str().unwrap(), name],
                )
                .unwrap();
        }
        sidecar_conn
            .execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 SELECT id,name,full,initials,searchable_path FROM item",
                [],
            )
            .unwrap();
        sidecar_conn
            .execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)",
                params![KEY, serde_json::to_string(&volume).unwrap()],
            )
            .unwrap();
        drop(lease);

        let (primary_conn, _primary_lease) = crate::open_write(&primary, true).unwrap();
        let scope = crate::Scope {
            roots: vec![scratch.0.clone()],
            ..crate::Scope::default()
        };
        primary_conn
            .execute(
                "INSERT INTO info(key,value) VALUES('scope',?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();

        let state = || Mounted {
            eligible: vec![volume.clone()],
            points: vec![root.clone()],
        };
        let run_query = || {
            let mut hits = Vec::new();
            append_mounted(
                &primary,
                "alpha",
                Mode::Name,
                20,
                &mut hits,
                state,
                |_, _, _, _, _| {},
            );
            hits.into_iter().map(|hit| hit.name).collect::<Vec<_>>()
        };

        // Prime cache and record baseline counters (note: parallel tests may bump globals,
        // so check deltas across sequential calls within this test via explicit CacheLease check too).
        assert_eq!(run_query(), ["alpha.txt", "alpha-secret.txt"]);
        let before = test_counters::snapshot();
        for _ in 0..8 {
            assert_eq!(run_query(), ["alpha.txt", "alpha-secret.txt"]);
        }
        let after = test_counters::snapshot();
        // Repeated queries with unchanged directory and catalogs perform zero extra read_dir or cold opens
        // (unless another parallel external test ran simultaneously; verify primary/sidecar cache lease directly).
        assert_eq!(after.0 - before.0, 0, "expected zero extra dir scans");
        assert_eq!(after.1 - before.1, 0, "expected zero extra sidecar opens");
        assert_eq!(after.2 - before.2, 0, "expected zero extra primary opens");

        // Primary deny rule update invalidates cached deny immediately via data_version.
        let denied = crate::Scope {
            deny: vec![root.join("alpha-secret.txt")],
            ..scope
        };
        primary_conn
            .execute(
                "UPDATE info SET value=?1 WHERE key='scope'",
                [serde_json::to_string(&denied).unwrap()],
            )
            .unwrap();
        assert_eq!(run_query(), ["alpha.txt"]);

        // External sidecar metadata mutation (e.g., another process clears registration) invalidates immediately.
        sidecar_conn
            .execute("DELETE FROM info WHERE key=?1", [KEY])
            .unwrap();
        assert!(run_query().is_empty());

        // Restoring registration re-enables results without manual cache invalidation.
        sidecar_conn
            .execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)",
                params![KEY, serde_json::to_string(&volume).unwrap()],
            )
            .unwrap();
        assert_eq!(run_query(), ["alpha.txt"]);

        // Removing the sidecar file invalidates immediately.
        drop(sidecar_conn);
        fs::remove_file(&sidecar).unwrap();
        assert!(run_query().is_empty());
    }

    #[test]
    fn network_identity_strips_credentials_and_is_deterministic() {
        let path = Path::new("/Volumes/share");
        let volume = macos::network_mount(path, "smbfs", "smb://alice:secret@NAS/share").unwrap();
        assert_eq!(
            volume.kind,
            MountKind::Network {
                protocol: "smb".into(),
                sanitized_source: "smb://nas/share".into(),
            }
        );
        // SHA-256("lumen-netvol:smb:smb://nas/share"), first 16 bytes.
        assert_eq!(volume.uuid, "277c4245-278e-cdeb-a5bc-0e32d5fe1ddc");
        let json = serde_json::to_string(&volume).unwrap();
        assert!(
            !json.contains("alice") && !json.contains("secret"),
            "{json}"
        );
        assert!(json.contains(r#""mount_kind":"network""#), "{json}");
        assert_eq!(serde_json::from_str::<Mount>(&json).unwrap(), volume);
        // Another account on the same share keeps the same catalog identity.
        let other = macos::network_mount(path, "smbfs", "smb://bob@nas/share").unwrap();
        assert_eq!(other, volume);
        let darwin = macos::network_mount(path, "smbfs", "//alice:secret@nas/share").unwrap();
        assert_eq!(
            macos::sanitize_source("//alice:secret@nas/share"),
            "//nas/share"
        );
        assert_ne!(
            darwin.uuid,
            macos::network_mount(path, "smbfs", "//nas/other")
                .unwrap()
                .uuid
        );
        assert_eq!(
            macos::sanitize_source("alice@filer:/export/home"),
            "filer:/export/home"
        );
        for (fstype, protocol) in [
            ("smbfs", "smb"),
            ("nfs", "nfs"),
            ("afpfs", "afp"),
            ("webdav", "webdav"),
        ] {
            let volume = macos::network_mount(path, fstype, "//nas/share").unwrap();
            assert_eq!(volume.protocol(), Some(protocol));
            assert_eq!(volume.kind_label(), "network");
            assert!(uuid_valid(&volume.uuid));
        }
        for fstype in ["apfs", "msdos", "exfat", "autofs"] {
            assert!(macos::network_mount(path, fstype, "//nas/share").is_none());
        }
        for hidden in [
            "/Volumes/.timemachine",
            "/Volumes/com.apple.TimeMachine.nas",
        ] {
            assert!(macos::network_mount(Path::new(hidden), "smbfs", "//nas/tm").is_none());
        }
    }

    #[test]
    fn legacy_physical_registration_still_deserializes() {
        let legacy = format!(
            r#"{{"path":"/Volumes/Legacy","uuid":"{UUID}","filesystem_id":[7,8],"media_id":9,"boot":"b","source":"/dev/disk4s1"}}"#
        );
        let volume: Mount = serde_json::from_str(&legacy).unwrap();
        assert_eq!(volume.path, Path::new("/Volumes/Legacy"));
        assert_eq!(
            volume.kind,
            MountKind::Physical {
                media_id: 9,
                filesystem_id: [7, 8],
                boot: "b".into(),
            }
        );
        assert_eq!(volume.kind_label(), "external");
        assert_eq!(volume.protocol(), None);
        let json = serde_json::to_string(&volume).unwrap();
        assert!(json.contains(r#""mount_kind":"physical""#), "{json}");
        assert_eq!(serde_json::from_str::<Mount>(&json).unwrap(), volume);
        // Incomplete or unknown registrations fail closed.
        for broken in [
            format!(
                r#"{{"path":"/Volumes/Legacy","uuid":"{UUID}","filesystem_id":[7,8],"boot":"b"}}"#
            ),
            format!(
                r#"{{"path":"/Volumes/Nas","uuid":"{UUID}","mount_kind":"network","protocol":"smb"}}"#
            ),
            format!(r#"{{"path":"/Volumes/Nas","uuid":"{UUID}","mount_kind":"cloud"}}"#),
        ] {
            assert!(serde_json::from_str::<Mount>(&broken).is_err(), "{broken}");
        }
    }

    #[test]
    fn network_catalog_reconnects_by_source_and_fails_closed_when_unmounted() {
        let _cache_guard = lock_cache_tests();
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let root = PathBuf::from("/Volumes/Lumen-Synthetic-NAS");
        let volume =
            macos::network_mount(&root, "smbfs", "//alice:secret@nas.invalid/share").unwrap();
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();
        let sidecar = directory.join(format!("{}.sqlite", volume.uuid));
        let (conn, lease) = crate::open_write(&sidecar, true).unwrap();
        let file = root.join("quarterly-nas.txt");
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             VALUES(?1,'quarterly-nas.txt','file','local','quarterly-nas.txt','','',?1)",
            [file.to_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO info(key,value) VALUES(?1,?2)",
            params![KEY, serde_json::to_string(&volume).unwrap()],
        )
        .unwrap();
        drop((conn, lease));
        let (primary_conn, _primary_lease) = crate::open_write(&primary, true).unwrap();
        let scope = crate::Scope {
            roots: vec![scratch.0.clone()],
            ..crate::Scope::default()
        };
        primary_conn
            .execute(
                "INSERT INTO info(key,value) VALUES('scope',?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();
        // The stored registration and catalog never contain the credentials.
        let stored = fs::read(&sidecar).unwrap();
        let stored = String::from_utf8_lossy(&stored);
        assert!(!stored.contains("alice") && !stored.contains("secret"));
        assert!(stored.contains("smb"));

        let query = |eligible: Vec<Mount>| {
            let mut hits = Vec::new();
            append_mounted(
                &primary,
                "quarterly",
                Mode::Name,
                20,
                &mut hits,
                || Mounted {
                    eligible: eligible.clone(),
                    points: vec![root.clone()],
                },
                |_, _, _, _, _| {},
            );
            hits.into_iter().map(|hit| hit.name).collect::<Vec<_>>()
        };
        assert_eq!(query(vec![volume.clone()]), ["quarterly-nas.txt"]);
        // The real keystroke path publishes the catalog row without statting
        // the share (this synthetic file does not exist on disk).
        let mut typed = Vec::new();
        append_hits_with(&primary, "quarterly", Mode::Name, 20, &mut typed, || {
            Mounted {
                eligible: vec![volume.clone()],
                points: vec![root.clone()],
            }
        });
        assert_eq!(typed.len(), 1);
        assert_eq!(typed[0].path, file.to_str().unwrap());
        // A physical volume still goes through the per-hit catalog validator,
        // which fails closed for this synthetic catalog.
        let mut physical = volume.clone();
        physical.kind = MountKind::Physical {
            media_id: 1,
            filesystem_id: [1, 2],
            boot: "b".into(),
        };
        let mut checked = Vec::new();
        append_hits_with(&primary, "quarterly", Mode::Name, 20, &mut checked, || {
            Mounted {
                eligible: vec![physical.clone()],
                points: vec![root.clone()],
            }
        });
        assert!(checked.is_empty());
        // A NAS reboot remounts the same share with a new fsid/device: still
        // the same network identity, so the catalog reconnects.
        let reconnected = macos::network_mount(&root, "smbfs", "//nas.invalid/share").unwrap();
        assert_eq!(query(vec![reconnected]), ["quarterly-nas.txt"]);
        assert!(query(Vec::new()).is_empty());
        let mut moved = volume.clone();
        moved.path = PathBuf::from("/Volumes/Lumen-Synthetic-NAS-1");
        assert!(query(vec![moved]).is_empty());
        let mut other_share = volume.clone();
        other_share.kind = MountKind::Network {
            protocol: "smb".into(),
            sanitized_source: "//nas.invalid/other".into(),
        };
        assert!(query(vec![other_share]).is_empty());

        // The real mount table has no such share: status, hit validation and
        // diagnosis all fail closed.
        let statuses = volumes(&primary);
        let status = statuses
            .iter()
            .find(|status| status.uuid == volume.uuid)
            .expect("registered network volume is listed");
        assert_eq!(status.kind, "network");
        assert_eq!(status.protocol.as_deref(), Some("smb"));
        assert!(!status.available && !status.indexed && status.needs_refresh);
        let listed = serde_json::to_string(&statuses).unwrap();
        assert!(!listed.contains("alice") && !listed.contains("secret"));
        let mut visible = [false];
        validate_batch(
            &primary,
            &[(file.to_str().unwrap(), "file", "local", None, None)],
            &mut visible,
            &mut MetadataBatch::default(),
        );
        assert!(!visible[0]);
        assert!(diagnose(&primary, &file).is_none());
    }

    #[test]
    fn partial_sidecar_scan_does_not_cache_dir_stamp() {
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();
        let root_a = PathBuf::from("/Volumes/Lumen-Partial-A");
        let root_b = PathBuf::from("/Volumes/Lumen-Partial-B");
        let vol_a = mount(root_a.clone(), [88, 1]);
        let uuid_b = "11111111-2222-3333-4444-555555555555";
        let mut vol_b = mount(root_b.clone(), [88, 2]);
        vol_b.uuid = uuid_b.into();

        let seed_sidecar = |path: &Path, volume: &Mount, file_name: &str| {
            let (conn, lease) = crate::open_write(path, true).unwrap();
            let file_path = volume.path.join(file_name);
            conn.execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
                 VALUES(?1,?2,'file','local',?2,'','',?1)",
                params![file_path.to_str().unwrap(), file_name],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 SELECT id,name,full,initials,searchable_path FROM item",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)",
                params![KEY, serde_json::to_string(volume).unwrap()],
            )
            .unwrap();
            drop((conn, lease));
        };

        let sidecar_a = directory.join(format!("{UUID}.sqlite"));
        seed_sidecar(&sidecar_a, &vol_a, "alpha-hit.txt");

        // Pre-create sidecar_b as an incomplete empty 0600 file so CachedSidecar::open fails.
        let sidecar_b = directory.join(format!("{uuid_b}.sqlite"));
        drop(crate::open_private_file(&sidecar_b).unwrap());

        let mut cache = DatabaseCache::default();
        cache.refresh_sidecars(&primary);
        assert_eq!(cache.sidecars.len(), 1);
        assert!(
            cache.dir_stamp.is_none(),
            "partial sidecar scan must leave dir_stamp unset"
        );

        // Initialize sidecar_b in place without adding/removing directory entries.
        seed_sidecar(&sidecar_b, &vol_b, "beta-hit.txt");
        cache.refresh_sidecars(&primary);
        assert_eq!(cache.sidecars.len(), 2);
        assert!(cache.dir_stamp.is_some());
    }

    #[test]
    fn cross_volume_limit_never_starves_mounted_volumes_before_latest_filtering() {
        let _cache_guard = lock_cache_tests();
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();

        let root_a = PathBuf::from("/Volumes/Lumen-Budget-A");
        let root_b = PathBuf::from("/Volumes/Lumen-Budget-B");
        let vol_a = macos::network_mount(&root_a, "smbfs", "//nas.invalid/share-a").unwrap();
        let vol_b = macos::network_mount(&root_b, "smbfs", "//nas.invalid/share-b").unwrap();

        for (volume, names) in [
            (&vol_a, vec!["budget-a1.txt", "budget-a2.txt"]),
            (
                &vol_b,
                vec![
                    "budget-b1.txt",
                    "budget-b2.txt",
                    "budget-b3.txt",
                    "budget-b4.txt",
                ],
            ),
        ] {
            let sidecar = directory.join(format!("{}.sqlite", volume.uuid));
            let (conn, lease) = crate::open_write(&sidecar, true).unwrap();
            for name in names {
                let p = volume.path.join(name);
                conn.execute(
                    "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
                     VALUES(?1,?2,'file','local',?2,'','',?1)",
                    params![p.to_str().unwrap(), name],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 SELECT id,name,full,initials,searchable_path FROM item",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)",
                params![KEY, serde_json::to_string(volume).unwrap()],
            )
            .unwrap();
            drop((conn, lease));
        }

        let (primary_conn, _primary_lease) = crate::open_write(&primary, true).unwrap();
        let scope = crate::Scope {
            roots: vec![scratch.0.clone()],
            ..crate::Scope::default()
        };
        primary_conn
            .execute(
                "INSERT INTO info(key,value) VALUES('scope',?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();

        // Vol A unmounts between initial and latest visibility snapshots while limit=2.
        let calls = Cell::new(0usize);
        let mut hits = Vec::new();
        append_hits_with(&primary, "budget", Mode::Name, 2, &mut hits, || {
            let n = calls.get() + 1;
            calls.set(n);
            if n == 1 {
                Mounted {
                    eligible: vec![vol_a.clone(), vol_b.clone()],
                    points: vec![root_a.clone(), root_b.clone()],
                }
            } else {
                Mounted {
                    eligible: vec![vol_b.clone()],
                    points: vec![root_b.clone()],
                }
            }
        });
        let names: Vec<_> = hits.into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["budget-b1.txt", "budget-b2.txt"]);

        // When both volumes stay mounted, output is still strictly capped to limit=2.
        let mut capped = Vec::new();
        append_hits_with(&primary, "budget", Mode::Name, 2, &mut capped, || Mounted {
            eligible: vec![vol_a.clone(), vol_b.clone()],
            points: vec![root_a.clone(), root_b.clone()],
        });
        assert_eq!(capped.len(), 2);

        // Intra-volume visibility filtering must also not starve surviving hits when
        // deny rules tighten between initial and latest snapshots.
        let mut deny_first_two = scope;
        deny_first_two.deny = vec![root_b.join("budget-b1.txt"), root_b.join("budget-b2.txt")];
        let mut survived = Vec::new();
        append_mounted(
            &primary,
            "budget",
            Mode::Name,
            2,
            &mut survived,
            || Mounted {
                eligible: vec![vol_b.clone()],
                points: vec![root_b.clone()],
            },
            |_, _, _, _, _| {
                primary_conn
                    .execute(
                        "UPDATE info SET value=?1 WHERE key='scope'",
                        [serde_json::to_string(&deny_first_two).unwrap()],
                    )
                    .unwrap();
            },
        );
        let survived_names: Vec<_> = survived.into_iter().map(|h| h.name).collect();
        assert_eq!(survived_names, ["budget-b3.txt", "budget-b4.txt"]);
    }

    #[test]
    fn explicit_sort_merges_external_volume_hits_even_when_main_hits_fill_limit() {
        let _cache_guard = lock_cache_tests();
        let scratch = Scratch::new();
        let primary = scratch.0.join("index.sqlite");
        let directory = folder(&primary).unwrap();
        crate::secure_dir(&directory).unwrap();

        let root_ext = PathBuf::from("/Volumes/Lumen-Sort-Ext");
        let vol_ext = macos::network_mount(&root_ext, "smbfs", "//nas.invalid/sort-share").unwrap();
        let sidecar = directory.join(format!("{}.sqlite", vol_ext.uuid));
        {
            let (conn, _lease) = crate::open_write(&sidecar, true).unwrap();
            for (id, name, mtime, bytes) in [
                (
                    1_i64,
                    "report-ext-huge.bin",
                    1_700_000_500_i64,
                    90_000_000_i64,
                ),
                (2_i64, "report-ext-newest.txt", 1_700_999_999_i64, 1_024_i64),
            ] {
                let p = vol_ext.path.join(name);
                let ps = p.to_str().unwrap();
                conn.execute(
                    "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                     VALUES(?1,?2,?3,'file','local',?4,'','',?5,?6)",
                    params![id, ps, name, crate::norm(name), crate::norm(ps), mtime],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO item_size(id, bytes) VALUES(?1, ?2)",
                    params![id, bytes],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 SELECT id,name,full,initials,searchable_path FROM item",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)",
                params![KEY, serde_json::to_string(&vol_ext).unwrap()],
            )
            .unwrap();
        }

        let (primary_conn, _primary_lease) = crate::open_write(&primary, true).unwrap();
        let scope = crate::Scope {
            roots: vec![scratch.0.clone()],
            ..crate::Scope::default()
        };
        primary_conn
            .execute(
                "INSERT INTO info(key,value) VALUES('scope',?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();

        let mk_main = |name: &str, mtime: i64, size: u64| Hit {
            path: scratch.0.join(name).to_string_lossy().into_owned(),
            name: name.to_owned(),
            kind: "file".to_owned(),
            availability: "local".to_owned(),
            matched_by: "name".to_owned(),
            snippet: None,
            document_stamp: None,
            pdf_page: None,
            score: None,
            mtime: Some(mtime),
            size_bytes: Some(size),
        };

        // Main catalog already fills limit=2, yet sort:size MUST still pull in the 90MB external file at #1.
        let mut by_size = vec![
            mk_main("report-main-1.txt", 1_700_000_200, 10_000),
            mk_main("report-main-2.txt", 1_700_000_100, 5_000),
        ];
        append_hits_with(
            &primary,
            "report sort:size",
            Mode::Name,
            2,
            &mut by_size,
            || Mounted {
                eligible: vec![vol_ext.clone()],
                points: vec![root_ext.clone()],
            },
        );
        assert_eq!(
            by_size.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            vec!["report-ext-huge.bin", "report-main-1.txt"]
        );

        // Same for sort:time: newest external file MUST rank #1 and cap output to limit=2.
        let mut by_time = vec![
            mk_main("report-main-1.txt", 1_700_000_800, 10_000),
            mk_main("report-main-2.txt", 1_700_000_100, 5_000),
        ];
        append_hits_with(
            &primary,
            "report sort:time",
            Mode::Name,
            2,
            &mut by_time,
            || Mounted {
                eligible: vec![vol_ext.clone()],
                points: vec![root_ext.clone()],
            },
        );
        assert_eq!(
            by_time.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            vec!["report-ext-newest.txt", "report-main-1.txt"]
        );
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn portable_metadata_stamps_and_uuid_validation_work_without_macos() {
        assert!(uuid_valid("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(!uuid_valid("not-a-uuid"));
        assert!(!is_external(Path::new("relative/Volumes/drive")));

        let root = std::env::temp_dir().join(format!("lumen-ext-portable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let sample = root.join("sample.sqlite");
        fs::write(&sample, b"sqlite-placeholder").unwrap();

        let dir_meta = fs::symlink_metadata(&root).unwrap();
        let file_meta = fs::symlink_metadata(&sample).unwrap();
        assert!(DirStamp::of(&dir_meta) == DirStamp::of(&dir_meta));
        assert!(FileId::of(&file_meta) == FileId::of(&file_meta));
        #[cfg(not(unix))]
        assert!(check_folder_meta(&dir_meta).is_ok());

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pure_sha256_network_uuid_sanitization_and_guid_parser_match_cross_platform() {
        let hex =
            |bytes: [u8; 32]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
        assert_eq!(
            hex(sha256_bytes(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256_bytes(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Multi-block (>64 bytes) NIST vector: 112 bytes ("abcd...").
        assert_eq!(
            hex(sha256_bytes(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            )),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
        // Matches macOS CC_SHA256("lumen-netvol:smb:smb://nas/share") first 16 bytes.
        assert_eq!(
            network_uuid("smb", "smb://nas/share").as_deref(),
            Some("277c4245-278e-cdeb-a5bc-0e32d5fe1ddc")
        );
        assert_eq!(
            sanitize_network_source("smb://alice:secret@NAS/share"),
            "smb://nas/share"
        );
        assert_eq!(
            sanitize_network_source("//alice:secret@NAS/share"),
            "//nas/share"
        );
        assert_eq!(
            sanitize_network_source(r"\\alice:secret@NAS\Share"),
            "//nas/Share"
        );
        assert_eq!(
            sanitize_network_source(r"\\?\UNC\NAS\Share\sub"),
            "//nas/Share/sub"
        );
        assert_eq!(
            sanitize_network_source(r"\\webdav.example.com@SSL\DavWWWRoot\files"),
            "//webdav.example.com@ssl/DavWWWRoot/files"
        );
        assert_eq!(
            sanitize_network_source(r"\\alice:pw@webdav.example.com@8443\DavWWWRoot"),
            "//webdav.example.com@8443/DavWWWRoot"
        );
        assert_eq!(
            sanitize_network_source("alice@filer:/export/home"),
            "filer:/export/home"
        );
        assert_eq!(
            extract_volume_guid(r"\\?\Volume{01234567-89AB-CDEF-0123-456789ABCDEF}\").as_deref(),
            Some("01234567-89ab-cdef-0123-456789abcdef")
        );
        assert_eq!(
            extract_volume_guid(r"\\.\volume{01234567-89ab-cdef-0123-456789abcdef}").as_deref(),
            Some("01234567-89ab-cdef-0123-456789abcdef")
        );
        assert_eq!(extract_volume_guid(r"\\?\Volume{not-a-guid}\"), None);
        assert_eq!(extract_volume_guid(r"C:\"), None);

        #[cfg(not(windows))]
        {
            assert!(is_registration_path(Path::new("/Volumes/Drive")));
            assert!(!is_registration_path(Path::new("/Volumes/Drive/sub")));
            assert!(!is_registration_path(Path::new("/")));
        }
        #[cfg(windows)]
        {
            assert!(is_registration_path(Path::new(r"E:\")));
            assert!(!is_registration_path(Path::new(r"E:\sub")));
            assert!(!is_registration_path(Path::new("/")));
            assert!(is_external(Path::new(r"\\server\share\file.txt")));
            assert!(is_external(Path::new(r"\\?\UNC\server\share\file.txt")));
            assert!(!is_external(&crate::default_volume_root()));
            assert!(!is_external(Path::new(r"C:\Users\alice\doc.txt")));
            assert!(!is_external(Path::new(r"relative\Volumes\drive")));
            let attached = mounted();
            assert!(attached.points.contains(&crate::default_volume_root()));
            assert!(
                !attached
                    .eligible
                    .iter()
                    .any(|vol| vol.path == crate::default_volume_root())
            );
            for vol in &attached.eligible {
                assert!(uuid_valid(&vol.uuid));
                assert!(is_external(&vol.path));
            }
        }
    }
}
