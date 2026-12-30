//! SQLite bucket-generation adapters over the pure-Rust `lumen-vector` crate.
#[cfg(test)]
pub(crate) use lumen_vector::test_api;
pub use lumen_vector::{
    DeltaOutcome, DeltaWatermark, Matrix, QuantizedMatrix, SidecarRow, adaptive_floor,
    dot_blob_f32, dot_i8_i8, dot_i8_i8_scalar, fnv1a_64, pack, quantized_row_bytes, read_i64_le,
    read_i64_le_stream, read_sidecar_str, read_sidecar_str_stream, read_u64_le, read_u64_le_stream,
    write_private_sidecar, write_sidecar_str,
};

use anyhow::Result;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// Build a safe private sidecar cache path `<db>-vec-<model>.bin` next to a disk SQLite database.
/// Returns `None` for in-memory databases or unresolvable paths.
pub(crate) fn sidecar_path_for(conn: &Connection, model_id: &str) -> Option<PathBuf> {
    let raw = conn.path()?;
    if raw.is_empty() || raw == ":memory:" {
        return None;
    }
    lumen_vector::sidecar_path_for_db(Path::new(raw), model_id)
}

/// Owned by one search connection. Wraps `lumen_vector::QuantizedMatrixCache` with
/// SQLite bucket-generation versioning.
pub(crate) struct QuantizedMatrixCache<T>(lumen_vector::QuantizedMatrixCache<T>);

impl<T> Default for QuantizedMatrixCache<T> {
    fn default() -> Self {
        Self(lumen_vector::QuantizedMatrixCache::default())
    }
}

impl<T> QuantizedMatrixCache<T> {
    /// Drop-in compatible bucket loader (used by existing snapshot tests).
    #[allow(dead_code)]
    pub fn get_for_bucket(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        load: impl FnOnce(&Connection) -> Result<QuantizedMatrix<T>>,
    ) -> Result<&QuantizedMatrix<T>> {
        debug_assert!(!snapshot.is_autocommit());
        let version = crate::bucket_generation(snapshot, bucket_key)?;
        self.0.get_for_version(version, || load(snapshot))
    }

    /// Bucket-versioned loader with in-memory hit, private sidecar warm start,
    /// incremental append delta path, and clean full reload fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_update<FDelta, FLoad>(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        model_id: &str,
        dims: usize,
        scope_hash: u64,
        sidecar_path: Option<&Path>,
        try_delta: FDelta,
        full_load: FLoad,
    ) -> Result<&QuantizedMatrix<T>>
    where
        T: SidecarRow,
        FDelta: FnOnce(
            &Connection,
            &mut QuantizedMatrix<T>,
            &mut DeltaWatermark,
        ) -> Result<DeltaOutcome>,
        FLoad: FnOnce(&Connection) -> Result<(QuantizedMatrix<T>, DeltaWatermark)>,
    {
        debug_assert!(!snapshot.is_autocommit());
        let version = crate::bucket_generation(snapshot, bucket_key)?;
        self.0.get_or_update_for_version(
            version,
            model_id,
            dims,
            scope_hash,
            sidecar_path,
            |matrix, watermark| try_delta(snapshot, matrix, watermark),
            || full_load(snapshot),
        )
    }

    #[allow(dead_code)]
    pub fn is_loaded(&self) -> bool {
        self.0.is_loaded()
    }

    #[allow(dead_code)]
    pub fn full_load_count(&self) -> usize {
        self.0.full_load_count()
    }

    #[allow(dead_code)]
    pub fn delta_append_count(&self) -> usize {
        self.0.delta_append_count()
    }

    #[allow(dead_code)]
    pub fn sidecar_hit_count(&self) -> usize {
        self.0.sidecar_hit_count()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn approx_bytes(&self) -> usize {
        self.0.approx_bytes()
    }

    pub fn clear(&mut self) -> bool {
        self.0.clear()
    }

    pub fn evict_if_idle(&mut self, max_idle: std::time::Duration) -> bool {
        self.0.evict_if_idle(max_idle)
    }
}

#[cfg(test)]
struct CachedMatrix<T> {
    version: i64,
    matrix: Matrix<T>,
    last_used: std::time::Instant,
}

/// Owned by one search connection, with the model fixed by its loader. Read
/// data_version inside the ranking transaction before other catalog reads so
/// matrix rows, scope rules and hit metadata all belong to the same snapshot.
#[cfg(test)]
pub(super) struct MatrixCache<T>(Option<CachedMatrix<T>>);

#[cfg(test)]
impl<T> Default for MatrixCache<T> {
    fn default() -> Self {
        Self(None)
    }
}

#[cfg(test)]
impl<T> MatrixCache<T> {
    fn get_with_version(
        &mut self,
        snapshot: &Connection,
        version: i64,
        load: impl FnOnce(&Connection) -> Result<Matrix<T>>,
    ) -> Result<&Matrix<T>> {
        debug_assert!(!snapshot.is_autocommit());
        if self.0.as_ref().is_none_or(|saved| saved.version != version) {
            // Drop the old matrix before allocating its replacement.
            self.0 = None;
            self.0 = Some(CachedMatrix {
                version,
                matrix: load(snapshot)?,
                last_used: std::time::Instant::now(),
            });
        } else if let Some(saved) = self.0.as_mut() {
            saved.last_used = std::time::Instant::now();
        }
        Ok(&self.0.as_ref().expect("loaded matrix").matrix)
    }

    pub fn get_for_bucket(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        load: impl FnOnce(&Connection) -> Result<Matrix<T>>,
    ) -> Result<&Matrix<T>> {
        let version = crate::bucket_generation(snapshot, bucket_key)?;
        self.get_with_version(snapshot, version, load)
    }

    pub fn is_loaded(&self) -> bool {
        self.0.is_some()
    }

    pub fn approx_bytes(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, |saved| saved.matrix.approx_bytes())
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) -> bool {
        self.0.take().is_some()
    }

    pub fn evict_if_idle(&mut self, max_idle: std::time::Duration) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|saved| saved.last_used.elapsed() >= max_idle)
        {
            self.0 = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_for_bucket_ignores_unrelated_writes_and_falls_back_on_legacy_dbs() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-vector-bucket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");

        // Legacy DB without bucket counters falls back to PRAGMA data_version.
        let legacy_db = dir.join("legacy.sqlite");
        let legacy_writer = Connection::open(&legacy_db).unwrap();
        legacy_writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE info(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE other(n INTEGER);",
            )
            .unwrap();
        let legacy_reader =
            Connection::open_with_flags(&legacy_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let mut legacy_cache = MatrixCache::<i64>::default();
        let mut legacy_loads = 0;
        let load_const = |loads: &mut usize, marker: i64| {
            *loads += 1;
            let mut m = Matrix::new(1);
            m.push(marker, &pack(&[1.0]));
            Ok(m)
        };
        let tx = legacy_reader.unchecked_transaction().unwrap();
        tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
            .unwrap()
            .exists([])
            .unwrap();
        assert_eq!(
            legacy_cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(&mut legacy_loads, 1))
                .unwrap()
                .rows,
            [1]
        );
        tx.commit().unwrap();
        assert_eq!(legacy_loads, 1);

        legacy_writer
            .execute("INSERT INTO other VALUES (1)", [])
            .unwrap();
        let tx = legacy_reader.unchecked_transaction().unwrap();
        tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
            .unwrap()
            .exists([])
            .unwrap();
        assert_eq!(
            legacy_cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(&mut legacy_loads, 2))
                .unwrap()
                .rows,
            [2]
        );
        tx.commit().unwrap();
        assert_eq!(legacy_loads, 2);

        // Full Lumen DB with independent buckets does not evict on unrelated writes.
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let reader = crate::open_read(&db).unwrap();
        let mut cache = MatrixCache::<i64>::default();
        let mut loads = 0;

        let read_once = |cache: &mut MatrixCache<i64>, loads: &mut usize, marker: i64| {
            let tx = reader.unchecked_transaction().unwrap();
            tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
                .unwrap()
                .exists([])
                .unwrap();
            let rows = cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(loads, marker))
                .unwrap()
                .rows
                .clone();
            tx.commit().unwrap();
            rows
        };

        assert_eq!(read_once(&mut cache, &mut loads, 10), [10]);
        assert_eq!(loads, 1);

        // Unrelated item + image writes advance data_version and other buckets, NOT vec_generation.
        writer
            .execute_batch(
                "INSERT INTO item VALUES(1,'/a','a','file','local','a','','','/a',0);
                 INSERT INTO image_scope VALUES(1,'/img',1);",
            )
            .unwrap();
        assert_eq!(read_once(&mut cache, &mut loads, 20), [10]);
        assert_eq!(loads, 1);

        // Semantic write advances vec_generation and reloads the matrix.
        writer
            .execute_batch(
                "INSERT INTO document VALUES(1,'body','body');
                 INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(1,1,0,4);",
            )
            .unwrap();
        assert_eq!(read_once(&mut cache, &mut loads, 30), [30]);
        assert_eq!(loads, 2);

        drop((legacy_reader, legacy_writer, reader, writer));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matrix_cache_tracks_bytes_and_evicts_when_idle() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-vector-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let reader = crate::open_read(&db).unwrap();
        let mut cache = MatrixCache::<usize>::default();
        assert!(!cache.is_loaded());
        assert_eq!(cache.approx_bytes(), 0);
        assert!(!cache.evict_if_idle(std::time::Duration::ZERO));

        let tx = reader.unchecked_transaction().unwrap();
        let _ = cache
            .get_for_bucket(&tx, "vec_generation", |_| {
                let mut m = Matrix::new(16);
                let row = [0.25_f32; 16];
                assert!(m.push(1, &pack(&row)));
                Ok(m)
            })
            .unwrap();
        tx.commit().unwrap();
        assert!(cache.is_loaded());
        assert!(cache.approx_bytes() >= 32);
        assert!(!cache.evict_if_idle(std::time::Duration::from_secs(3600)));
        assert!(cache.is_loaded());
        assert!(cache.evict_if_idle(std::time::Duration::ZERO));
        assert!(!cache.is_loaded());
        assert_eq!(cache.approx_bytes(), 0);

        drop((reader, writer));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
