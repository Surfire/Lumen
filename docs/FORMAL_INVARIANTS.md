# Lumen Formal Invariants, Counterexamples, and Bug Traceability Registry

> **Scope**: Phase 1 + Phase 2 verification baseline synthesized from the codebase audit (`phase1_audit_results.json`, 82 implicit invariants, 55 historical bug commits plus 3 supplemental Swift feature/fix commits), Phase 1 hardening suites, and Phase 2 bug-zero / FFI convergence commits.
>
> **Document status**: Synced across Phase 1 (`e5ecb15`, `a9ce82f`, `a3f49c8`, `2d75aae`, `7086feb`, `614ad6c`, `6e9e125`, `95d9f3f`) and Phase 2 (`9820b69`, `4640ed3`, `d7226e5`, `5020791`, `bfcaa63`, plus coordinator FFI wiring) on `rewrite_lumen_formally`.

---

## Status Tag Legend

- **`[PROVED: Exhaustive]`** — Verified over the entire finite input space (e.g. $2^{16}$ `from_half`, $2^{32}$ `to_half`, exhaustive length matrices, or exhaustive AST/branch tables).
- **`[PROVED: Model-Checked]`** — Verified via bounded explicit-state BFS/schedule model checking over all reachable interleavings up to depth/cardinality bounds.
- **`[PROVED: Type-System]`** — Enforced statically at compile time by Rust/Swift ownership, lifetimes, `!Send + !Sync`, or `Sendable` isolation.
- **`[TESTED: Property+Oracle]`** — Verified via deterministic seeded property tests (`SplitMix64`, configurable `LUMEN_PROP_SEED` / `LUMEN_PROP_CASES`) against an independent specification oracle.
- **`[FIXED: Phase 1]`** / **`[FIXED: Phase 2]`** — Counterexample identified in audit and resolved in Phase 1 or Phase 2 with a targeted regression/property check.
- **`[INTENTIONAL SECURITY BOUNDARY]`** — Deliberate OS/kernel-anchored restriction (e.g. `SF_DATALESS` non-materialization, symlink/hardlink refusal, CSP isolation) that must not be relaxed.
- **`[INTENTIONAL DESIGN CONTRACT]`** — Deliberate behavioral contract verified by CLI/benchmark gates (`INV-22` cold-SQL vs warm-SoA ranking divergence).

---

## Section 1: Implicit Invariant Registry (82 Invariants Across Rust & Swift)

### 1.1 Platform & Cloud Guards (`src/platform.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-01` | `src/platform.rs:377-424` | `NoMaterialization` and `CheckedLocalFile` must be created and dropped on the same OS thread so `IOPOL_VFS_MATERIALIZE_DATALESS_FILES` restores the originating thread's policy safely even under nested or out-of-order drops. | `type-system` | `[FIXED: Phase 1]` `[PROVED: Type-System]` `[PROVED: Model-Checked]` `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-02` | `src/platform.rs:429-585` | `open_local_checked` and `CheckedLocalFile::verify_unchanged` guarantee an open file was never a symlink/reparse point or cloud placeholder before, during, or after reading. | `bfs-model-check` | `[FIXED: Phase 1 & 2]` (`FILE_FLAG_OPEN_REPARSE_POINT` + Windows `GetFileInformationByHandle`/size/mtime checks) |
| `INV-03` | `src/platform.rs:819-931` | `bulk_children` decodes Darwin `getattrlistbulk` records using 4-byte-packed 64-bit struct layouts and treats multi-syscall enumeration atomically (either full directory or `None`). | `exhaustive` | `[TESTED: Property+Oracle]` |
| `INV-04` | `src/platform.rs:54-99` | Home directory detection (`direct_home_provider` and `scope_paths::home_relative_tail`) identifies user-home paths regardless of host filesystem case/Unicode spelling or custom home mount points. | `oracle-diff` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-05` | `src/platform.rs:1054-1118` | `denied_by(path, rule)` conservatively rejects `path` whenever `path` aliases `rule` or a descendant of `rule` under host filesystem equivalence. | `kani/proptest` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`, fail-closed) |
| `INV-06` | `src/platform.rs:296-374` | Stream throttling terminates within `PACE_SERIOUS_CAP` (30s) under sustained thermal pressure and wakes within one `PACE_SLICE` (50ms) on stop signal. | `bfs-model-check` | `[PROVED: Model-Checked]` |
| `INV-07` | `src/platform.rs:1005-1045` | `filesystem_spelling` canonicalizes only the nearest reachable real ancestor's on-disk case/Unicode spelling without resolving symlinks or materializing placeholders. | `exhaustive` | `[INTENTIONAL SECURITY BOUNDARY]` `[TESTED: Property+Oracle]` |

### 1.2 Scope Path Classification (`src/scope_paths.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-08` | `src/scope_paths.rs:244-345` | `system_path`, `library_sensitive_tail`, and `home_library_tail` classify macOS system and `~/Library/{CloudStorage,Mobile Documents}` paths consistently regardless of ASCII case. | `oracle-diff` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-09` | `src/scope_paths.rs:262-293` | `is_windows_system_path` detects root-anchored Windows OS directories and `$Recycle.Bin` / `System Volume Information` regardless of uncollapsed traversal segments (`..`). | `kani/proptest` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-10` | `src/scope_paths.rs:422-464` | The WeWork `Caches/Files` carve-out permits traversal through `.../Caches` and indexing under `.../Caches/Files` while keeping sibling `Caches` subdirectories and nested sensitive segments excluded. | `exhaustive` | `[PROVED: Exhaustive]` `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-11` | `src/scope_paths.rs:530-606` | Curated harness and IM-app path matching requires purely normal UTF-8 path components and blocks dot-prefixed segments below the matched prefix. | `exhaustive` | `[PROVED: Exhaustive]` `[INTENTIONAL SECURITY BOUNDARY]` |

### 1.3 Filesystem Indexer & Traversal (`src/index.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-12` | `src/index.rs:996-1259` | `Walk::visit` must not enter directory cycles or follow filesystem reparse points on any platform. | `bfs-model-check` | `[FIXED: Phase 2]` (Windows directory reparse gate in `Walk::visit`) |
| `INV-13` | `src/index.rs:862-1247` | Explicitly configured `scope.roots` (such as a Python venv directory) must remain traversable during incremental watch `apply_changes` just as during full `reconcile`. | `bfs-model-check` | `[FIXED: Phase 2]` |
| `INV-14` | `src/index.rs:734-1247` | A readable regular file configured as an explicit scope root counts toward `Walk::readable_roots` rather than triggering a failed-scan rollback. | `exhaustive` | `[FIXED: Phase 2]` |
| `INV-15` | `src/index.rs:709-1379` | Directory traversal never holds a SQLite write transaction across filesystem I/O, while access gaps and observations commit atomically per bounded batch (`WRITE_BATCH = 5000`). | `bfs-model-check` | `[PROVED: Model-Checked]` `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-16` | `src/index.rs:914-1324` | `mark_stale` and `Pending::Gap` descendant queries rely on ASCII byte ordering (`'/' < '0'` on POSIX, `'\\' < ']'` on Windows) in SQLite `BINARY` collation to match exact subtrees without `LIKE` escaping. | `exhaustive` | `[PROVED: Exhaustive]` |
| `INV-17` | `src/index.rs:166-1874` | 5-field metadata stamps and `split_document_version` remain backward-compatible with legacy 7-field (`ctime`-bearing) catalog rows across upgrades without triggering re-extraction. | `kani/proptest` | `[TESTED: Property+Oracle]` |

### 1.4 Query Parsing, RAM SoA Name Index, FTS5 & Pinyin (`src/query.rs`, `src/name_soa.rs`, `src/name_fast.rs`, `src/pinyin.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-18` | `src/query.rs:61-89` | Quoted tokens in `Terms::parse` are treated as literal search words rather than filter syntax (kind/extension/path). | `proptest/oracle-diff` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-19` | `src/query.rs:59-89` | Bare common extensions (e.g. `json`, `pdf`) act as `.ext` suffix filters only when accompanied by an actual search word, not merely another filter (`kind:` or path prefix). | `exhaustive/proptest` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-20` | `src/query.rs:105-163` | Windows path-prefix and path-substring filters treat `/` and `\` identically across RAM `NameIndex` and SQLite `query::find_names`. | `oracle-diff` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-21` | `src/name_soa.rs:455-595` | `Kind` classification and `.ext` suffix filtering agree between RAM `NameIndex` (on `i.name`) and SQLite `query::find_names` (on `i.name` NFKC lowercase). | `oracle-diff` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-22` | `src/name_soa.rs:52-78` | Warm RAM `NameIndex` search vs cold SQLite fallback (`search_disk` / `query::find_names`) ranking contract (used as SoA readiness signal). | `oracle-diff` | `[INTENTIONAL DESIGN CONTRACT]` (`disk_name_order` & `scripts/benchmark.py`) |
| `INV-23` | `src/name_soa.rs:81-105` | `Pool` byte offsets and interned `parent_ids` fit within `u32::MAX` (`4 GiB` / `4B` parents) so `Pool::range` slices remain monotonic and valid UTF-8. | `kani/proptest` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-27` | `src/name_soa.rs:371-386` | `path` ends with `display`, `searchable_path` ends with `name`, `parent -> folded_parent` is functional, and neither indexed fields nor queries contain `'\0'`. | `type-system/exhaustive` | `[PROVED: Type-System]` `[TESTED: Property+Oracle]` |
| `INV-28` | `src/name_soa.rs:145-198` | NEON `find_bytes` performs aligned/unaligned 16-byte loads strictly within `haystack` bounds and maps matched nibble positions to byte offsets under little-endian lane order. | `kani/exhaustive` | `[PROVED: Exhaustive]` `[TESTED: Property+Oracle]` |
| `INV-29` | `src/name_soa.rs:210-245` | `scan_pool_chunk` visits every row in `[row_start, row_end)` containing `needle` without skipping matches after cross-row false positives or empty rows. | `exhaustive/kani` | `[PROVED: Exhaustive]` `[TESTED: Property+Oracle]` |
| `INV-30` | `src/name_fast.rs:185-372` | `ranked_prefix` and `short_han` FTS5-vocabulary accelerators cover all matching rows in UTF-8 scalar range `[q, prefix_end(q))` and never return a truncated candidate page when falling back. | `oracle-diff/exhaustive` | `[PROVED: Exhaustive]` `[TESTED: Property+Oracle]` |
| `INV-31` | `src/name_soa.rs:681-798` | Greek final-sigma (`ς`/`σ`) FTS5 folding is restricted to unstructured `>=3`-char queries, and `NameIndex::search` prunes `primary_idx` and tier-4 parent scans without dropping top-`limit` candidates. | `oracle-diff/exhaustive` | `[TESTED: Property+Oracle]` |
| `INV-32` | `src/pinyin.rs:69-97` | `pinyin::legacy` expects pre-normalized lowercase input, restricts legacy initials compatibility to exact 2-char phrases, and gates legacy matches on the Han `phrase` appearing in `i.name`. | `exhaustive/oracle-diff` | `[PROVED: Exhaustive]` `[TESTED: Property+Oracle]` |
| `INV-33` | `src/name_fast.rs:449-527` | `NameFast` never serves a stale-generation SoA snapshot, bounds query length/result limits (`<=512` bytes, `1..=100` hits), and cleanly cancels/joins background builds on drop. | `bfs-model-check` | `[PROVED: Model-Checked]` `[TESTED: Property+Oracle]` |

### 1.5 Catalog Schema & Snippet/Excerpt Matching (`src/lib.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-24` | `src/lib.rs:802-811` | Every `(DATABASE_APPLICATION_ID, SCHEMA_VERSION)` catalog opened by `open_write` already has the `item.mtime` column before `install_generation` creates triggers referencing `old.mtime`/`new.mtime`. | `exhaustive` | `[FIXED: Phase 2]` |
| `INV-25` | `src/lib.rs:1210-1276` | Multi-lane `Mode::All`/`Mode::Text` searches read a single consistent WAL snapshot across `item`, `document`, `document_state`, and `content_fts`. | `bfs-model-check` | `[FIXED: Phase 2]` `[PROVED: Model-Checked]` |
| `INV-26` | `src/lib.rs:1028-1048` | `short_snippet` and `find_excerpt_anchor` locate any normalized query match within `d.body` and map it back to a valid UTF-8 char boundary. | `proptest` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |

### 1.6 Office Extractors & SIMD Vector Math (`src/legacy_office.rs`, `src/docx.rs`, `src/vector.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-34` | `src/legacy_office.rs:587-610` | `doc_text` tracks nested Word field instructions (`\u{0013}`..`\u{0014}`..`\u{0015}`) in `field_stack` in $O(1)$ per character and bounded memory/CPU relative to `MAX_STREAM_BYTES`. | `kani/proptest` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` |
| `INV-35` | `src/legacy_office.rs:1616-1647` | `clean_subtitle_line` strips `<...>` and `{\...}` tags in linear time bounded by `MAX_SUBTITLE`. | `kani/proptest` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` |
| `INV-36` | `src/legacy_office.rs:119-419, 479-509` | `Ole2Archive` bounds every DIFAT, FAT, MiniFAT, and Directory chain traversal against `file_len`, `MAX_STREAM_BYTES`, and cycle-detection bitsets without infinite loops or unbounded allocation. | `kani/proptest` | `[TESTED: Property+Oracle]` |
| `INV-37` | `src/docx.rs:462-534` | `xlsx_text_from_reader` preserves all rich-text `inlineStr` runs and resolves workbook worksheets consistently with `xlsx_preview_json`. | `oracle-diff` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-38` | `src/docx.rs:208-231` | `document_text` bounds extracted `.docx` body text to `MAX_DOCUMENT` consistently with the other Office extractors so documents exceeding `MAX_DOCUMENT` still retain their leading searchable prefix. | `oracle-diff` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-39` | `src/vector.rs:109-224` | `Matrix<T>` maintains `values.len() == rows.len() * dims` and `scores()`/`dot_f16_f32()` uphold all NEON SIMD `unsafe` pointer and lane-alignment preconditions without out-of-bounds reads or `chunks_exact(0)` panics. | `kani/proptest` | `[PROVED: Exhaustive]` (binary16 $2^{16}/2^{32}$ + dims `0..=80` oracle) |

### 1.7 Content, Image, Semantic, Local OpenAI & Gemma (`src/content.rs`, `src/image_search.rs`, `src/semantic.rs`, `src/local_openai.rs`, `src/gemma.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-40` | `src/content.rs:466-502, 527-570` | `content_cursor` `(mtime, id)` only advances past jobs that were actually evaluated or committed under the matching scope lock. | `bfs-model-check` | `[FIXED: Phase 2]` `[PROVED: Model-Checked]` |
| `INV-41` | `src/content.rs:734-748` | `resident_metadata` validates that all ancestor directories are resident non-placeholder directories while guarding leaf/non-symlinked files against placeholder materialization. | `exhaustive` | `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-42` | `src/content.rs:761-797, 1066-1098` | Every `pdf_page` span `(start_byte, end_byte)` is strictly ordered by page number (`1..=350`), aligns to valid UTF-8 char boundaries in `document.body`, and keeps `document.body.len() <= MAX_DOCUMENT`. | `exhaustive` | `[PROVED: Exhaustive]` |
| `INV-43` | `src/image_search.rs:54-56, 788-798, 934-936` | Rows placed into `image_skip` due to decode/read failures are retried whenever transient I/O errors clear, without waiting for `mtime` change. | `bfs-model-check` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-44` | `src/semantic.rs:1775-1788` | `paragraph_path_allowed` authorizes the exact same set of document paths during semantic ranking as `content::eligible_kind` authorizes for content indexing. | `oracle-diff` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` |
| `INV-45` | `src/semantic.rs:1173-1180` | `GemmaSearchSession::search` ranks and blends document paragraph hits and image hits against a single consistent WAL snapshot. | `bfs-model-check` | `[FIXED: Phase 1]` `[PROVED: Model-Checked]` |
| `INV-46` | `src/semantic.rs:665-702, 861-865` | `stream_model_with` continues streaming batches as long as `batch.has_more` is `true` and durable state made progress, while breaking cleanly on true stall. | `bfs-model-check` | `[FIXED: Phase 2]` `[PROVED: Model-Checked]` |
| `INV-47` | `src/semantic.rs:498-512, 1552-1573, 1928-1982` | `semantic_chunk` offsets `(start_byte, end_byte)` satisfy `0 <= start_byte < end_byte <= d.body.len()`, lie on UTF-8 char boundaries, and have strictly increasing `start_byte` per `document_id`. | `kani/proptest` | `[TESTED: Property+Oracle]` |
| `INV-48` | `src/local_openai.rs:1060-1091` | `read_chunked_body` rejects truncated HTTP/1.1 chunked responses that hit EOF before the terminating `\r\n` after the `0`-length chunk. | `exhaustive` | `[FIXED: Phase 1]` `[PROVED: Exhaustive]` |
| `INV-49` | `src/local_openai.rs:142-151, 817-825` | `EndpointStream::connect` for `unix://` endpoints pins canonical parent dir, verifies ancestor ownership, pre/post `fstatat` dev/ino, and peer UID alongside OS `AF_UNIX` constraints. | `bfs-model-check` | `[FIXED: Phase 2]` `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-50` | `src/gemma.rs:702-799` | `GemmaWorker::encode_passages` preserves exact 1-to-1 slot ordering (`output.len() == texts.len()`) and isolates any `Unencodable` passage to `None` without corrupting or dropping adjacent valid passages. | `kani/proptest` | `[TESTED: Property+Oracle]` |

### 1.8 Watcher & FSEvents Resume (`src/watch.rs`, `src/watch/resume.rs`, `src/watch/fsevents.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-51` | `src/watch.rs:642-664` | Checkpoint persistence must be withheld whenever traversal reports `entries_unreadable != 0` so unreadable subtrees are retried on restart/recovery. | `bfs-model-check` | `[FIXED: Phase 1]` `[PROVED: Model-Checked]` |
| `INV-52` | `src/watch.rs:155-236, 560-630` | `BurstCoalescer` bounds tracked parent directories to `MAX_BURST_PARENTS` (and per-parent pending entries to `MAX_BURST_PENDING_PER_PARENT = 1024`) without dropping buffered events, and `maintain` never advances the saved FSEvents checkpoint while any burst window holds uncommitted paths. | `exhaustive` | `[FIXED: Phase 1]` `[PROVED: Model-Checked]` |
| `INV-53` | `src/watch.rs:802-854` | FSEvents callbacks always yield logical absolute paths (or trigger `lost()`), and structural events on ancestors above `self.roots` escalate to `rearm = true` full reconciliation. | `exhaustive` | `[PROVED: Exhaustive]` |
| `INV-54` | `src/watch/resume.rs:91-109, 319-361` | `Journal::open` / `open_directory` refuses symlink ancestors via `O_NOFOLLOW_ANY`. | `oracle-diff` | `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-55` | `src/watch/resume.rs:457-476` | Binary-collation SQL prefix bounds `[base + "/", base + "0")` mark a directory and its descendants `unverified` without touching sibling prefixes like `base-other` or `base.ext`. | `exhaustive` | `[PROVED: Exhaustive]` |
| `INV-56` | `src/watch/resume.rs:82-188, 223-286` | A saved FSEvents checkpoint is valid for replay only within the same boot session, APFS Data volume UUID, process credentials, `pdf_helper` binary identity, saved `Scope`, and non-nested mount topology. | `exhaustive` | `[INTENTIONAL SECURITY BOUNDARY]` `[TESTED: Property+Oracle]` |
| `INV-57` | `src/watch/fsevents.rs:172-288` | `Arc<Sink>` outlives all CoreServices `FSEventStream` callbacks, `eventPaths` uses C-string ABI (`*const *const c_char`), and `watermark` never advances past lost or rejected events. | `type-system` | `[PROVED: Type-System]` |

### 1.9 External Volumes, Access Validation & C FFI (`src/external.rs`, `src/diagnose.rs`, `src/ffi.rs`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-58` | `src/external.rs:502-569` | Caching `DirStamp` guarantees `DatabaseCache::sidecars` reflects every valid sidecar catalog present in `-external/`. | `bfs-model-check` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-59` | `src/external.rs:942-974, 1011-1068` | External search `limit` allocation and two-phase `filter_mounted` snapshots prevent cross-volume budget starvation and stale post-rescan hit publication. | `bfs-model-check` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-60` | `src/external.rs:585-649` | Each `DatabaseCache` (and its `!Sync` `rusqlite::Connection`s) is exclusively owned per `CacheLease`, and `epoch` versioning prevents stale post-invalidation write-backs. | `bfs-model-check` | `[PROVED: Model-Checked]` `[PROVED: Type-System]` |
| `INV-61` | `src/external.rs:875-920, 1085-1181` | Keystroke search avoids blocking network `stat` I/O on `MountKind::Network` shares, relying on non-blocking `getfsstat` mount identity and `deny` rules until action-time validation (`validate_batch`/`diagnose`). | `exhaustive` | `[TESTED: Property+Oracle]` (zero hot-path I/O invariant) |
| `INV-62` | `src/diagnose.rs:961-1042` | Descriptor-pinned `openat` + `readlinkat` + `(dev, ino)` verification prevents path-swap TOCTOU races between `lstat` and metadata/target inspection. | `bfs-model-check` | `[FIXED: Phase 2]` (`[TESTED: Property+Oracle]`) |
| `INV-63` | `src/diagnose.rs:75-127, 482-583` | `verify_cached_access` and `CatalogValidator::check_row` share unified `MetadataBatch` ancestor enumeration, symlink target exclusions, and live stamp validation. | `oracle-diff` | `[FIXED: Phase 2]` (single validation source) |
| `INV-64` | `src/diagnose.rs:377-392, 556-582` | All catalog version checks, scope reads, and item/document lookups execute under a single pinned WAL snapshot, and cached image hits cannot conflate OCR and embedding matches. | `exhaustive` | `[TESTED: Property+Oracle]` |
| `INV-65` | `src/ffi.rs` | No Rust panic can unwind across the `extern "C"` ABI (`lumen_session_*`, `lumen_preview_xlsx_json`, `lumen_rpc_json`, `lumen_semantic_*`), and handles serialize calls cleanly. | `type-system` | `[FIXED: Phase 2]` `[PROVED: Type-System]` `[TESTED: Property+Oracle]` |

### 1.10 Swift App Modules (`app/*.swift`)

| ID | Location | Invariant | Audit Method | Phase 1 Status |
| :--- | :--- | :--- | :--- | :--- |
| `INV-66` | `app/ClipboardStore.swift:160-222` | `SearchField.containsSubstring`'s 4-anchor SIMD prefilter is exact for `m <= 4` without full `memcmp` and all 16-byte loads stay strictly within `[0, haystack.count)`. | `exhaustive` | `[TESTED: Property+Oracle]` |
| `INV-67` | `app/ClipboardStore.swift:366-401` | `ClipboardStore.contains(_:)` canonicalizes system aliases (`/var`/`/tmp`/`/etc`) on init and lookup so internal database/sidecar files are recognized without following user symlinks. | `oracle-diff` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-68` | `app/ClipboardStore.swift:536-556, 700-715, 824-836` | `ClipboardStore` never evicts pinned items when enforcing or lowering the retention limit and refuses unpinned inserts once pinned count reaches limit. | `bfs-model-check` | `[TESTED: Property+Oracle]` |
| `INV-69` | `app/LauncherHighlight.swift:92-124` | `LauncherHighlight.text(_:size:colorScheme:mode:)` builds the highlighted prefix `AttributedString` directly on `scanned` so indices always stay aligned. | `type-system` | `[FIXED: Phase 2]` `[PROVED: Type-System]` |
| `INV-70` | `app/LauncherHighlight.swift:191-218, 288-345` | `PinyinAlias` assumes its joined text is pure ASCII so `NSString` UTF-16 ranges in `contiguous()` and UTF-8 byte offsets in `subsequence()` index the same `owners` array. | `kani/proptest` | `[TESTED: Property+Oracle]` |
| `INV-71` | `app/WindowManagement.swift:24-28, 241-246, 317-367` | `WindowLayoutPlanner.distribute1D` yields non-overlapping cells summing to `total` (`c.width >= 1`) whenever `remaining >= CGFloat(flexible.count)`, and clamps tight-budget fallback (`remaining < CGFloat(flexible.count)`) to `min(minFlexible, max(total, 1))` so cells stay `>= 1pt` and within `bounds`. | `kani/proptest` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` |
| `INV-72` | `app/WindowManagement.swift:176-229, 447-456` | `WindowLayoutPlanner.autoTileLayout(windowCount:on:ratio:)` returns `min(windowCount, 6)` cells matching `windowCount` up to the 6-window tiling cap on wide landscape displays (`>= 2000pt`). | `exhaustive` | `[FIXED: Phase 1]` `[PROVED: Exhaustive]` |
| `INV-73` | `app/SnippetLibrary.swift:105-111, 257-268, 325-416` | `SnippetLibrary` distinguishes a missing `snippets.json` file from a failed/corrupted load so subsequent saves or migrations never overwrite existing user snippets. | `bfs-model-check` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` |
| `INV-74` | `app/SnippetLibrary.swift:270-279` | `boundedContent` / `cappedUTF8` / `boundedText` byte-capping at 16 KiB or 32 KiB never splits a multi-byte UTF-8 scalar. | `kani/proptest` | `[TESTED: Property+Oracle]` |
| `INV-75` | `app/LauncherCalculation.swift:34-38, 328-362` | `CalculationResult.evaluate` never emits non-numeric IEEE-754 strings (`"inf"` or `"nan"`) into `display` or `copyValue`. | `kani/proptest` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-76` | `app/LauncherBookmarks.swift:360-383, 484-503` | `BookmarkLibrary.syncNow(force: false)` loops while awaiting active/superseding sync tasks and only clears `inFlightTask` for the active generation. | `bfs-model-check` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-77` | `app/DocumentPreviewRenderer.swift:539-555, 1794-1812` | HTML and Markdown preview asset resolvers fail closed (`?? true`) if cloud-materialization protection cannot be enabled and never admit cloud-only placeholders into `localResources`. | `bfs-model-check` | `[FIXED: Phase 1]` `[INTENTIONAL SECURITY BOUNDARY]` |
| `INV-78` | `app/DocumentPreviewRenderer.swift:499-515, 648-875` | `renderHTML` strips `content-security-policy`/`refresh` `<meta>` tags and injects its strict CSP meta tag into an active `<head>` outside comments, quoted attributes, and RCDATA/raw-text elements (`<title>`, `<style>`, `<textarea>`, `<xmp>`, `<noscript>`, `<script>`, `<iframe>`). | `kani/proptest` | `[FIXED: Phase 1]` `[TESTED: Property+Oracle]` *(verified in live `WKWebView`)* |
| `INV-79` | `app/DocumentPreviewRenderer.swift:2695-3130, 3203-3235, 3417-3456` | Markdown inline parsing and `HTMLSanitizer` run in $O(N)$ time via `InlineIndexCache`, lazy 3-state `deadMask`, and monotonic delimiter failure floors up to `maxMarkdownBytes` (2 MiB) / `maxHTMLBytes` (4 MiB). | `kani/proptest` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-80` | `app/DocumentPreviewRenderer.swift:2380-2398` | Markdown paragraph rendering preserves an even number of trailing backslashes (e.g. `\\`) as literal backslashes and emits `<br>` only for an odd trailing count. | `oracle-diff` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-81` | `app/LauncherModel.swift:1441-1468, 1851-1986` | `applyTextEmbeddingBackend` advances `embeddingStreamGeneration` before pausing active writers so stale callbacks cannot mutate the new backend's state. | `bfs-model-check` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |
| `INV-82` | `app/LauncherModel.swift:549-556, 680-702, 1951-1958` | Closed `Launcher` instances never dispatch new searches or observer updates, and `streamEmbeddings` waits for child exit before firing `onEmbeddingsTurnCompleted`. | `bfs-model-check` | `[FIXED: Phase 2]` `[TESTED: Property+Oracle]` |

---

## Section 2: Verified Counterexamples

### 2A. Counterexamples Fixed in Phase 1

1. **Cross-Thread / Non-LIFO `IOPOL_VFS_MATERIALIZE_DATALESS_FILES` Policy Corruption (`INV-01`, `src/platform.rs`, fixed in `e5ecb15`)**
   - *Counterexample*: `NoMaterialization(i32)` previously implemented `Send + Sync` and reset `setiopolicy_np(3, 1, self.0)` unconditionally in `Drop`. Moving across threads or dropping inner/outer guards out of LIFO order (`drop(outer)` before `drop(inner)`) restored the pre-outer policy prematurely while `inner` was still live, risking cloud-file materialization.
   - *Phase 1 Fix & Verification*: Replaced raw `i32` with `NoMaterialization(PhantomData<*const ()>)` (`!Send + !Sync`) backed by TLS `ReentrantPolicyTracker` (`depth` refcount + `checked_add`, OS restore strictly on outermost exit). Verified via compile-time `!Send + !Sync` proof, live Darwin non-LIFO drop test, and exhaustive 4-guard interleaving model check (`no_materialization_and_checked_local_file_are_not_send_or_sync`, `no_materialization_non_lifo_nested_drop_restores_policy_only_on_outermost`, `reentrant_policy_tracker_exhaustive_interleavings_and_error_paths`).

2. **Windows `open_local_checked` Reparse-Point Swap TOCTOU (`INV-02`, `src/platform.rs`, fixed in `e5ecb15`)**
   - *Counterexample*: On Windows, `File::open(path)` followed `symlink_metadata(path)` without `FILE_FLAG_OPEN_REPARSE_POINT`, permitting an attacker/race swapping `path` to a symlink/junction between `lstat` and `open`.
   - *Phase 1 Fix*: Replaced `File::open(path)` with `OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)` (`0x0020_0000`).

3. **macOS `decode_codepage` Embedded-NUL Truncation (`src/platform.rs`, fixed in `e5ecb15`)**
   - *Counterexample*: `CFStringGetCString` + `position(|&b| b == 0)` truncated decoded legacy codepage strings at the first `0x00` byte (`b"abc\0def"` -> `"abc"`).
   - *Phase 1 Fix & Verification*: Switched to `CFStringGetBytes` with `cf_len == 0` fast path and exact `used_len` truncation, verified across codepages `1252`, `65001`, `936`, `950`, and `932` (`decode_codepage_preserves_embedded_nuls`).

4. **Watcher Unbounded Per-Parent Burst Memory & Unreadable-Tree Checkpoint Commit (`INV-51`, `INV-52`, `src/watch.rs`, fixed in `e5ecb15`)**
   - *Counterexample*: `BurstCoalescer` bounded `parents.len() <= 256` (`MAX_BURST_PARENTS`) without capping `burst.pending.len()` under one parent, and `reconcile_startup` saved `sub.cursor` even when `stats.entries_unreadable != 0`.
   - *Phase 1 Fix & Verification*: Added `MAX_BURST_PENDING_PER_PARENT = 1024` + `BurstWindow::collapsed` subtree collapse and gated `reconcile_startup` `sub.save` on `stats.entries_unreadable == 0`. Verified via `burst_coalescer_collapses_2000_file_storm_to_parent_subtree`, `burst_coalescer_model_check_1000_schedules`, and `reconcile_startup_withholds_checkpoint_when_entries_unreadable`.

5. **Word `.doc` `field_stack` & Subtitle Stripper $O(N^2)$ CPU Cliffs (`INV-34`, `INV-35`, `src/legacy_office.rs`, fixed in `a9ce82f`)**
   - *Counterexample*: `doc_text` scanned `field_stack.iter().any(...)` per character (16M `0x13` + 16M printable chars $\to \approx 2.56 \times 10^{14}$ ops) and `clean_subtitle_line` scanned to EOF on every unclosed `<` or `{\` ($\approx 3.2 \times 10^{13}$ ops on 8 MiB input).
   - *Phase 1 Fix & Verification*: Added `instruction_depth: usize` counter in `doc_text` and monotonic `next_gt` / `next_brace` scan cursors in `clean_subtitle_line`. Verified via `legacy_office::tests::doc_text_field_stack_matches_nested_oracle_and_runs_linearly` and `legacy_office::tests::clean_subtitle_line_matches_oracle_and_runs_linearly` (`<250ms` on 200k adversarial inputs).

6. **Gemma + Image Search Snapshot Split-Brain & `paragraph_path_allowed` Filter Bypass (`INV-44`, `INV-45`, `src/semantic.rs`, `src/image_search.rs`, fixed in `a9ce82f`)**
   - *Counterexample*: `GemmaSearchSession::search` ran `rank_gemma` and `image_search::rank_with_query` in two separate `read_snapshot` transactions, and `paragraph_path_allowed` omitted `scope.content_filter.excludes` / `category(path).is_some()`.
   - *Phase 1 Fix & Verification*: Extracted `rank_with_query_in_snapshot` so both rankings execute in one pinned `read_snapshot`, and aligned `paragraph_path_allowed` with `content::eligible_kind`. Verified via `semantic::tests::gemma_search_uses_one_wal_snapshot_across_paragraphs_and_images` and `semantic::tests::paragraph_path_allowed_enforces_content_filter_rules`.

7. **Chunked HTTP Response EOF Truncation Acceptance (`INV-48`, `src/local_openai.rs`, fixed in `a9ce82f`)**
   - *Counterexample*: `read_chunked_body` returned `Ok` via `None => break` if EOF occurred after `0\r\n` without the terminating trailer `\r\n`.
   - *Phase 1 Fix & Verification*: Changed EOF before trailer terminator to `bail!("truncated chunked response trailer")` (`local_openai::tests::read_chunked_body_rejects_truncated_trailer_and_accepts_valid_trailers`).

8. **2-Weight 5–6 Window Tiling Drop & `distribute1D` Over-Allocation / Tight-Budget Discontinuity (`INV-71`, `INV-72`, `app/WindowManagement.swift`, fixed in `a3f49c8` + Carbon review fix)**
   - *Counterexample*: `weightedAutoTileLayout` returned a 2×2 grid (4 cells) for 5–6 windows with 2-weight ratios on ultrawide displays (`>=2000pt`), `distribute1D` clamped flexible slots up to `floorMin` without deducting from `remaining`, and `0 < remaining < flexible.count` produced `width == 0` cells while `remaining == 0` jumped past `total`.
   - *Phase 1 Fix & Verification*: Guarded 2×2 grid with `ratio.weights.count == 2 && windowCount <= 4`, replaced `distribute1D` clamping with iterative water-filling when `remaining >= CGFloat(flexible.count)`, and bounded the tight-budget fallback to `min(minFlexible, max(total, 1))`. Verified unconditionally in `testWindowManagement`.

9. **Corrupt `snippets.json` Silent Overwrite (`INV-73`, `app/SnippetLibrary.swift`, fixed in `a3f49c8`)**
   - *Counterexample*: `SnippetLibrary.init(directory:)` ignored load errors with `try? Self.loadEnvelope(...)`, leaving `snippets=[]`; subsequent `save()` or `migrateLegacyClipboardTemplates` overwrote the user's `snippets.json`.
   - *Phase 1 Fix & Verification*: Added `private(set) var storageLoadFailed = false` on load failure and made `commitEnvelope` refuse writes (`return false`) when `storageLoadFailed == true` (protecting corrupt, unreadable, and symlinked `snippets.json`). Verified unconditionally in `testTemplatesAndSnippets`.

10. **HTML Preview CSP Comment/Attribute/RCDATA Bypass & Fail-Open Cloud Check (`INV-77`, `INV-78`, `app/DocumentPreviewRenderer.swift`, fixed in `a3f49c8` + Carbon review fix)**
    - *Counterexample*: `<!-- <head> -->`, `<head title='>'>`, `<html data-x='<head>'>`, `<title><head></title>`/`<style>`/`<textarea>`/`<xmp>`, and `<meta title=">" http-equiv="refresh">` bypassed CSP injection or `refresh` stripping; `withMaterializationDisabled` failure fell back via `?? false`.
    - *Phase 1 Fix & Verification*: Changed both cloud fallbacks (`resolveLocalAsset` line 546 and `resolveImageSource` line 1801) to `?? true`, added quote-, comment-, and raw-text-aware `stripBlockedMetaTags`, `injectHeadSnippet`, and `firstUncommentedTagRange`. Verified unconditionally in `testCloudBoundaryAndPreviewRenderer` including live `WKWebView` DOM `csp == 1 && refresh == 0` assertions.

---

### 2B. Counterexamples Fixed & Converged in Phase 2 (`9820b69`, `4640ed3`, `d7226e5`, `5020791`, `bfcaa63` + coordinator FFI wiring)

1. **Query Parser Filter Parity, `Pool` Overflow & Snapshot/Snippet Accuracy (`INV-18..21`, `INV-23..26`, `9820b69`)**:
   - Guarded `path_prefix` on unquoted tokens only (`INV-18`), excluded `Kind` and `path_prefix` tokens from `has_search_word` (`INV-19`), aligned Windows `/` vs `\` and NFKC lowercase `i.name` matching between RAM `NameIndex` and SQLite `find_names`/`search_disk` (`INV-20`, `INV-21`), enforced pre-push `u32::MAX` bounds in `Pool::try_push`/`NameIndex::load` (`INV-23`), ensured `item.mtime` exists before `install_generation` (`INV-24`), wrapped autocommit `Mode::All`/`Mode::Text` SQL queries in one WAL `read_snapshot` (`INV-25`), and replaced bounded-8KiB char-window snippet matching with linear bounded NFKC match anchored on UTF-8 char boundaries (`INV-26`).
2. **OOXML Extraction Bounds, Atomic Cursor, Image Retries, Stream Liveness & Unix Socket Pinning (`INV-37..38`, `INV-40`, `INV-43`, `INV-46`, `INV-49`, `4640ed3`)**:
   - Resolved XLSX sheets via workbook rels and accumulated rich `inlineStr` `<r><t>` runs before emitting (`INV-37`); switched `.docx` `document_text` `MAX_DOCUMENT` handling to UTF-8 bounded prefix truncation while preserving DTD/XML limits (`INV-38`); moved `save_cursor(&tx, ...)` inside the `Immediate` commit transaction (`INV-40`); kept transient I/O errors out of `image_skip` (`INV-43`); continued `stream_model_with` whenever durable pending/skip state progressed (`INV-46`); and hardened Unix `connect_unix_socket` with ancestor ownership, `O_DIRECTORY | O_NOFOLLOW[_ANY]` parent pinning, pre/post `fstatat` dev/ino verification, and `getpeereid`/`SO_PEERCRED` peer UID checks (`INV-49`).
3. **Validator Unification, Index Roots, Case/Traversal Path Guards & External Volume Budgeting (`INV-02`, `INV-04..05`, `INV-08..09`, `INV-12..14`, `INV-58..59`, `INV-62..63`, `d7226e5`)**:
   - Added ASCII-case-insensitive macOS segment matching and lexical `.`/`..` collapsing in `scope_paths.rs` (`INV-04`, `INV-08`, `INV-09`); fail-closed `equal_folded`/`denied_by` and Windows `GetFileInformationByHandle` identity check in `CheckedLocalFile::verify_unchanged` (`INV-02`, `INV-05`); guarded Windows directory reparse points in `Walk::visit`, propagated `is_root` through `apply_changes`, and counted readable regular-file roots (`INV-12..14`); converged `verify_cached_access` onto `MetadataBatch` and shared validation helpers with `CatalogValidator::check_row` plus `readlinkat`-pinned symlink inspection (`INV-62`, `INV-63`); and gated external `dir_stamp` caching on complete sidecar scans plus post-`latest`-filter cross-volume budget slicing (`INV-58`, `INV-59`).
4. **In-Process FFI Core Convergence (`5020791` + coordinator wiring in `LauncherModel.swift`)**:
   - Extended `lumen_session_status_json` with optional Local OpenAI fields and `include_scope`, added stateless `lumen_rpc_json` (`content_preview`, `diagnose`, `openai_models`, `volumes`, `image_status`) and stateful `LumenSemanticHandle` (`lumen_semantic_open_json`, `lumen_semantic_search_json`, `lumen_semantic_close` with lazy open, per-request `check_access`, and `300s`/`45s` `CoreSemanticLane` idle timeouts), routing bundled `LauncherEngine`, `LauncherExternalVolumes`, `LauncherImageSearch`, and `LauncherModel` calls through in-process FFI while preserving `!usesCoreLibrary` smoke subprocess paths.
5. **Markdown $O(N)$ Inline Parsing, Paragraph Backslashes & Swift Actor/Index Guards (`INV-67`, `INV-69`, `INV-75..76`, `INV-79..82`, `bfcaa63`)**:
   - Canonicalized system aliases on `ClipboardStore` init/contains (`INV-67`), built `LauncherHighlight` attributes on `scanned`'s own indices (`INV-69`), rejected non-finite currency conversions (`INV-75`), converted `BookmarkLibrary.syncNow` wait to loop across superseding tasks (`INV-76`), added `InlineIndexCache` + `noGTFrom` eliminating quadratic Markdown/HTML scans (`INV-79`), fixed odd-only trailing `\` paragraph hard breaks (`INV-80`), and guarded backend generation, closed instances, and post-exit turn rollovers in `LauncherModel` (`INV-81`, `INV-82`).

### 2C. Intentional Design & Security Boundaries (Preserved)

| ID | File & Lines | Retained Boundary | Rationale |
| :--- | :--- | :--- | :--- |
| `INV-22` | `src/name_soa.rs` vs `src/query.rs` | Warm RAM `NameIndex` (`rank_prefix` by `mtime`/app tier) vs Cold SQL (`length(display)`) | Intentional SoA readiness signal verified by `tests/cli.rs::disk_name_order` and `scripts/benchmark.py`. |
| `INV-41` | `src/content.rs:734-748` | `resident_metadata` refuses symlink ancestors via `symlink_metadata` | Security boundary preventing content indexing through symlinked ancestor trees. |
| `INV-54` | `src/watch/resume.rs:91-361` | `Journal::open` / `open_directory` refuses symlinked ancestors (`O_NOFOLLOW_ANY`) | Security boundary preventing FSEvents checkpoint replay through symlinked trees. |

---

## Section 3: Complete 55-Commit Historical Bug → Test Traceability Matrix

Every commit from the 55-commit historical bug audit (`phase1_audit_results.json`) is mapped to its target subsystem, violated invariant, verification tier, and exact committed regression/property test.

| # | Commit | Subsystem | Bug Class | Invariant Violated | Target | Test / Contract Name |
| :-: | :--- | :--- | :--- | :--- | :--- | :--- |
| 01 | `316cf60` | `name_fast / name_soa` | `stateful` | Drop joins `'lumen-names'` worker; `contains_path` bounds & `/` == `\` | `rust_unit` | `tests/property_bugs.rs::bug_316cf60_name_fast_joins_worker_on_drop_and_path_boundary` |
| 02 | `4a021cd` | `semantic` | `stateful` | `status_with_local_openai` falls back read-only to stored coverage offline | `rust_unit` | `tests/property_bugs.rs::bug_4a021cd_stored_local_openai_coverage_when_unix_socket_offline` |
| 03 | `4f77707` | `query / name_soa / name_fast / content / platform` | `pure` | Cross-separator `/` vs `\` prefix/boundary/UTF-8 safety & handle release | `rust_unit` | `tests/property_bugs.rs::bug_4f77707_path_search_and_content_handles_randomized_trees` |
| 04 | `307442b` | `diagnose & local_openai` | `stateful` | `verify_cached_access` across all OSes; bounded multi-addr loopback connect timeout | `rust_unit` | `tests/property_bugs.rs::bug_307442b_verify_cached_access_and_bounded_loopback_timeout` |
| 05 | `322797c` | `platform` | `pure` | `ThermalPressure` strict total order & `-D warnings` cross-platform compile | `rust_unit` | `tests/property_bugs.rs::bug_322797c_scan_with_progress_reports_monotonic_phases` |
| 06 | `d6827e9` | `pinyin` | `pure` | `pinyin::READINGS` algebraic consistency & non-macOS `-D warnings` | `rust_unit` | `src/formal_proofs.rs::pinyin_readings_algebraic_consistency`; `tests/property_bugs.rs::bug_d6827e9_contextual_pinyin_readings_and_legacy_aliases` |
| 07 | `8bc2065` | `gemma` | `pure` | Symmetric `cfg(any(unix, test))` on `Sha256` & chunk-split invariance | `rust_unit` | `tests/property_bugs.rs::bug_8bc2065_gemma_model_verification_fails_closed` |
| 08 | `95794b9` | `platform & scope_paths` | `pure` | Windows `home_relative_tail` reserved account/case logic & clean `cfg` imports | `rust_unit` | `tests/property_bugs.rs::bug_95794b9_scope_curated_paths_property_without_peekable_panics` |
| 09 | `50bbba5` | `platform / index / content / scope_paths / lib / ffi` | `stateful` | Writer lease exclusivity, cloud attributes, child prefix bounds, `open_local_checked` | `rust_integration` | `tests/property_bugs.rs::bug_50bbba5_symlinks_credentials_and_content_filter_guards`; `src/formal_proofs.rs::child_prefix_bounds_no_sibling_leak_theorem` |
| 10 | `d55ce1c` | `LauncherViews / SearchPanel` | `os_ui` | `⌘⇧⌫` badge exclusive to `SelectionContextBanner`, never `FileDialogBanner` | `smoke_contract` + `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners`; `scripts/smoke-launcher.py` |
| 11 | `880a90f` | `AppKit / FileDialogBridge / SearchPanel / SnippetLibrary / ClipboardManager` | `os_ui` | Quick Switch focus abort, `Cmd+Shift+Delete`, independent `SnippetLibrary` | `swift_prop` | `scripts/test-swift-properties.swift::testTemplatesAndSnippets`, `testStateMachinesAndBanners` |
| 12 | `7969f22` | `app/FileDialogBridge.swift` | `os_ui` | Preserve `servicePID`/`dialogElement`, skip re-activate, confirm focus before `Cmd+Shift+G` | `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners` (`MockFileDialogAXAdapter`) |
| 13 | `1c4f7c0` | `LauncherHotKey / LauncherActions / Bookmarks / Currency / PersonalData` | `os_ui` | Symbolic hotkey disabled-vs-enabled classification & `bareDictionaryWord` | `swift_prop` | `scripts/test-swift-properties.swift::testLauncherFileQueryAndHotKey` |
| 14 | `2b52dc4` | `src/semantic.rs` | `os_ui` | Legacy embedding helper drains stdin to EOF to avoid `BrokenPipe` flake | `rust_integration` | `tests/property_bugs.rs::bug_2b52dc4_legacy_helper_draining_stdin_avoids_broken_pipe` |
| 15 | `bff8535` | `app/LauncherModel.swift, app/LauncherEngine.swift` | `stateful` | Image recall decoupled from text model, coverage preservation, lease diagnostic | `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners` |
| 16 | `082617b` | `src/local_openai.rs, src/semantic.rs, src/lib.rs, tests/cli.rs` | `stateful` | Cold-start `unix://` safety, injective model sanitization, live-dim override, v1 triggers | `rust_unit` | `tests/property_bugs.rs::bug_082617b_model_id_collision_freedom_and_unix_cold_start` |
| 17 | `2020a83` | `src/legacy_office.rs, .github/workflows/release.yml` | `pure` | BIFF8 numeric cells (`NUMBER`/`RK`/`MULRK`/`FORMULA`), finite/`-0.0` formatting, tag check | `rust_unit` | `tests/property_bugs.rs::bug_2020a83_xls_biff8_numeric_cells_property` |
| 18 | `f34f8e6` | `src/main.rs, app/LauncherModel.swift` | `os_ui` | Piped `lumen watch` exits promptly on parent stdout `EV_EOF` and releases lock | `rust_integration` | `tests/property_bugs.rs::bug_f34f8e6_watch_exits_promptly_on_stdout_eof` |
| 19 | `60f1cd0` | `src/legacy_office.rs, src/vector.rs` | `pure` | `slice::as_chunks::<K>` parity with `chunks_exact(K)` under `-D warnings` | `rust_unit` | `tests/property_bugs.rs::bug_60f1cd0_ole2_odd_chunk_boundaries_never_panic` |
| 20 | `e4cc68b` | `src/index.rs, src/gemma.rs, src/platform.rs, app/LauncherSettingsViews.swift` | `stateful` | Auto-VACUUM gate, placeholder `pyvenv.cfg` skip, `--ubatch-size` bisection, thermal pacing | `rust_unit` | `tests/property_bugs.rs::bug_e4cc68b_ubatch_http_500_bisect_skips_only_poison_chunk` |
| 21 | `81385f7` | `app/WindowAccess.swift, app/WindowManagement.swift` | `os_ui` | `AXEnhancedUserInterface` restore, shrink-first contraction, masterSlot, reflow | `swift_prop` | `scripts/test-swift-properties.swift::testWindowManagement` |
| 22 | `a1f73b3` | `src/vector.rs, src/image_decode.rs, ClipboardManager, release.yml` | `pure` | `unpack_into` `as_chunks` parity, Swift 6 `Sendable`, `$TAG` expansion | `rust_unit` | `tests/property_bugs.rs::bug_a1f73b3_image_decode_chunk_boundaries_never_panic`; `src/formal_proofs.rs::vector_from_half_exhaustive_and_roundtrip` |
| 23 | `6e3aebe` | `LauncherPreview, LumenApp, LauncherModel, src/name_fast.rs` | `os_ui` | Non-activating preview, cold-wait `semanticBusy`, 2-Han FTS5 fallback parity | `smoke_contract` + `rust_unit` | `tests/property_bugs.rs::bug_6e3aebe_two_han_warm_vs_cold_search_parity`; `scripts/smoke-launcher.py` |
| 24 | `0f0b660` | `src/lib.rs, src/semantic.rs, LauncherEngine, MacPreview, MacInlinePreviewView` | `stateful` | Short-text join order, >=24B chunk mask & 0.78 floor, scoped UTF-8 excerpt | `rust_integration` | `tests/property_bugs.rs::bug_0f0b660_short_text_query_empty_docs_and_excerpt_window` |
| 25 | `0f7bdf9` | `scripts/build-app.sh, package-release.sh, LauncherSmoke, LauncherUpdater` | `os_ui` | Strip `LUMEN_SMOKE` & smoke updater hooks out of release binary | `smoke_contract` | `scripts/build-app.sh` + `scripts/smoke-app.py` |
| 26 | `4b51e5f` | `src/semantic.rs, image_search.rs, content.rs, gemma.rs, watch.rs, main.rs` | `stateful` | Streaming pipelines, `ContentBatch.skipped`, pure-Rust SHA-256, 6h watch interval | `rust_integration` | `tests/property_bugs.rs::bug_4b51e5f_poison_pill_skip_reporting_and_streaming_embed` |
| 27 | `01440e3` | `LauncherPreview, LauncherModel, LauncherEngine, LauncherViews, LumenApp` | `os_ui` | Cloud actions unblocked, stamp-free resident read, no `validate-hit` subprocess | `swift_prop` | `scripts/test-swift-properties.swift::testCloudBoundaryAndPreviewRenderer` |
| 28 | `fc585f6` | `scripts/build-app.sh` | `os_ui` | Keep `MACOSX_DEPLOYMENT_TARGET` out of host proc-macros (`CFLAGS_<host>`) | `smoke_contract` | `scripts/build-app.sh` |
| 29 | `bc233a8` | `app/WindowManagement.swift, app/WindowAccess.swift` | `pure` | Multi-display union restore preserves spanning frames without gap leaks | `swift_prop` | `scripts/test-swift-properties.swift::testWindowManagement` |
| 30 | `9e911ed` | `app/ClipboardStore.swift` | `pure` | Dense-anchor linear-time `kmpPure` fallback after 32 failed verifications | `swift_prop` | `scripts/test-swift-properties.swift::testClipboardSearchOracleAndPerformance` |
| 31 | `508bf04` | `app/ClipboardStore.swift` | `pure` | Periodic-needle linear-time run-skipping & scalar-safe fuzzy matching | `swift_prop` | `scripts/test-swift-properties.swift::testClipboardSearchOracleAndPerformance` |
| 32 | `048b7fb` | `app/ClipboardStore.swift` | `pure` | Full-text clipboard live filtering without 2,048-scalar or 32-scalar cutoffs | `swift_prop` | `scripts/test-swift-properties.swift::testClipboardSearchOracleAndPerformance` |
| 33 | `f5bcc84` | `ClipboardManager, ClipboardStore, LauncherCommands, LumenApp` | `stateful` | Console session observer ordering, strict PNG validation, `st_nlink==1`, NFC search parity | `swift_prop` | `scripts/test-swift-properties.swift::testClipboardStorageAndPNGGuards`, `testClipboardManagerSessionAndPNG` |
| 34 | `3ed5168` | `ClipboardManager, ClipboardStore, LumenApp` | `stateful` | 0o700/0o600 link-free storage, canonical anchor, dedup promotion, tier ranking | `swift_prop` | `scripts/test-swift-properties.swift::testClipboardSearchOracleAndPerformance`, `testClipboardStorageAndPNGGuards` |
| 35 | `1e442fd` | `app/LauncherHighlight.swift` | `pure` | Unicode/emoji/combining grapheme bounds, `<=16` terms, `<=64` runs, file vs action mode | `swift_prop` | `scripts/test-swift-properties.swift::testLauncherHighlight` |
| 36 | `40d3199` | `LumenApp, build-app.sh, smoke-launcher.py` | `os_ui` | Non-activating, non-prompting smoke `NSWorkspace` open; `matched_by` forwarding | `smoke_contract` | `scripts/smoke-launcher.py` |
| 37 | `1336875` | `app/LauncherModel.swift` | `os_ui` | Omit `--matched-by` on legacy non-image hits; require it on image hits | `smoke_contract` | `scripts/smoke-launcher.py` |
| 38 | `b855c59` | `diagnose, image_search, semantic` | `stateful` | Single pinned WAL snapshot across `MatrixCache` check, scope check, and scoring | `rust_unit` | `tests/property_bugs.rs::bug_b855c59_single_wal_snapshot_during_concurrent_writes` |
| 39 | `4849a80` | `app/LauncherShortcuts.swift` | `stateful` | Reject built-in alias conflicts on non-query->query Quicklink conversion | `swift_prop` | `scripts/test-swift-properties.swift::testQuicklinksAndCommandCatalog` |
| 40 | `9258852` | `gemma, content, index, semantic, image_search, install-app` | `stateful` | Trusted bundled OCR helper, 0o600 asset cache, scope revocation, bundle-ID signing check | `rust_unit` | `tests/property_bugs.rs::bug_9258852_scope_revocation_and_ocr_helper_skip` |
| 41 | `6f9be90` | `TranslationClient, LumenCommandCatalog, LauncherShortcuts, LauncherCommands` | `pure` | Byte-0-only SSE BOM stripping; reserved verbs/`g` protection & custom Quicklink precedence | `swift_prop` | `scripts/test-swift-properties.swift::testSSEByte0BOMStripping`, `testQuicklinksAndCommandCatalog` |
| 42 | `b491d4e` | `scripts/install-app.py` | `os_ui` | Drop retired `lumen-extensions` from `HELPERS` codesign verification | `smoke_contract` | `scripts/install-app.py` + `scripts/smoke-app.py` |
| 43 | `6a0d638` | `LauncherFileQuery, LocalFile` | `pure` | Preserve repeated Spotlight qualifiers; permit resident iCloud `dragURL` | `swift_prop` | `scripts/test-swift-properties.swift::testLauncherFileQueryAndHotKey`, `testCloudBoundaryAndPreviewRenderer` |
| 44 | `0175468` | `LauncherEngine, LauncherFileQuery, LauncherModel, SystemActions, Views` | `os_ui` | 12 KiB validation framing, qualifier forwarding, scrollable dictionary alert, `mouseUp` | `smoke_contract` | `scripts/smoke-launcher.py` |
| 45 | `eb55d56` | `src/name_soa.rs, src/name_fast.rs` | `pure` | Greek final-sigma (`σ`/`ς`/`Σ`) idempotence and RAM vs FTS5 parity | `rust_unit` | `tests/property_bugs.rs::bug_eb55d56_greek_final_sigma_warm_and_cold_parity` |
| 46 | `c0aea19` | `src/external.rs, src/diagnose.rs, src/name_fast.rs` | `stateful` | Post-validation external visibility recheck & non-ASCII single-word `NameFast` parity | `rust_unit` | `tests/property_bugs.rs::bug_c0aea19_batch_validation_matches_individual_and_rechecks_deletes` |
| 47 | `819101e` | `app/LumenApp.swift` | `os_ui` | Async focus-loss dismissal guarded by `searchPresentationGeneration` | `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners` |
| 48 | `925c48c` | `src/content.rs, src/index.rs` | `stateful` | Clear denied `document` rows immediately & prune traversal-only ancestor rows | `rust_integration` | `tests/property_bugs.rs::bug_925c48c_denied_content_cleared_and_traversal_ancestors_pruned` |
| 49 | `b3c45cc` | `LauncherEngine, LauncherModel, LauncherShortcuts, LumenApp, LauncherActions` | `os_ui` | Request timeout process replacement & migration; frecency boost strictly on open success | `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners` |
| 50 | `6dc1187` | `src/content.rs, src/index.rs, src/lib.rs, src/watch/resume.rs` | `stateful` | Cyclic `content_cursor` fairness, atomic flush visibility, v1/v2 migration, opaque nested roots | `rust_integration` | `tests/property_bugs.rs::bug_6dc1187_retry_fairness_and_scope_reconciliation` |
| 51 | `29b1585` | `lib, name_fast, query, index, main, diagnose, content, watch` | `stateful` | Item-only `name_generation`, standalone bare ext terms, default noise exclusions, snapshot retry | `rust_unit` | `tests/property_bugs.rs::bug_29b1585_search_hot_path_bounds_and_default_noise_exclusions` |
| 52 | `0d0a788` | `LumenApp, LauncherHotKey, LauncherViews, InlinePreview` | `os_ui` | No hardcoded hotkey bans, IME marked-text guard, non-activating upper-third panel | `smoke_contract` + `swift_prop` | `scripts/test-swift-properties.swift::testLauncherFileQueryAndHotKey`; `scripts/smoke-launcher.py` |
| 53 | `9e4b3f6` | `src/watch.rs` | `stateful` | Lost-event notice accelerates full reconciliation strictly within `periodic` | `rust_unit` | `tests/property_bugs.rs::bug_9e4b3f6_watch_clean_startup_and_event_shutdown` |
| 54 | `7c68eef` | `app/LauncherModel.swift, app/LauncherSmoke.swift, smoke-relaunch.py` | `stateful` | Gate `watchState = .running` on startup status; gate `.cached` on `watchSupportsCachedStart` | `swift_prop` | `scripts/test-swift-properties.swift::testStateMachinesAndBanners`; `scripts/smoke-relaunch.py` |
| 55 | `7b74b5b` | `scripts/build-app.sh` | `os_ui` | Compile all app-target `.swift` sources (including Translation) into `Lumen.app` | `smoke_contract` | `scripts/build-app.sh` + `scripts/smoke-translation.py` |

### 3.1 Supplemental Phase 1 Swift Feature/Fix Coverage (Beyond the 55-Commit Snapshot)

| Commit | Subsystem | Invariant Covered | Swift Property Test |
| :--- | :--- | :--- | :--- |
| `3a101bf` | `app/ClipboardStore.swift` (`ClipboardTemplateExpander`) | Non-recursive single-pass `{{date}}`/`{{time}}`/`{{datetime}}`/`{{clipboard}}` expansion and 16 KiB scalar-safe UTF-8 capping | `scripts/test-swift-properties.swift::testTemplatesAndSnippets` |
| `ea44100` | `app/SnippetLibrary.swift` | Independent `snippets.json` store, reserved verb rejection, duplicate alias rejection, and 32 KiB UTF-8 cap | `scripts/test-swift-properties.swift::testTemplatesAndSnippets` |
| `45e1e20` | `app/LauncherShortcuts.swift` | Allow editing an existing query Quicklink to retain its already-owned built-in alias | `scripts/test-swift-properties.swift::testQuicklinksAndCommandCatalog` |

### 3.2 Phase 1 Sibling Hardening & Proof Tests (Non-Audit Additions)

- **Safety Fixes (`e5ecb15`)**:
  - `src/platform.rs`: `no_materialization_and_checked_local_file_are_not_send_or_sync`, `no_materialization_non_lifo_nested_drop_restores_policy_only_on_outermost`, `reentrant_policy_tracker_exhaustive_interleavings_and_error_paths`, `decode_codepage_preserves_embedded_nuls`.
  - `src/watch.rs`: `burst_coalescer_collapses_2000_file_storm_to_parent_subtree`, `burst_coalescer_model_check_1000_schedules`, `reconcile_startup_withholds_checkpoint_when_entries_unreadable`.
- **Rust Critical Fixes (`a9ce82f`)**:
  - `src/legacy_office.rs`: `legacy_office::tests::doc_text_field_stack_matches_nested_oracle_and_runs_linearly`, `legacy_office::tests::clean_subtitle_line_matches_oracle_and_runs_linearly`.
  - `src/semantic.rs`: `semantic::tests::gemma_search_uses_one_wal_snapshot_across_paragraphs_and_images`, `semantic::tests::paragraph_path_allowed_enforces_content_filter_rules`.
  - `src/local_openai.rs`: `local_openai::tests::read_chunked_body_rejects_truncated_trailer_and_accepts_valid_trailers`.
- **Formal Proofs (`2d75aae`)**:
  - `src/formal_proofs.rs`: `simd_find_bytes_exhaustive_lane_boundaries`, `simd_find_bytes_randomized_multikb_equivalence`, `scan_pool_chunk_adversarial_and_randomized_equivalence`, `vector_from_half_exhaustive_and_roundtrip`, `vector_to_half_exact_exponent_and_rounding_boundaries`, `vector_to_half_exhaustive_u32` (`#[ignore]`, full $2^{32}$), `vector_dot_f16_f32_parity_dims_0_to_80`, `vector_adaptive_floor_invariants`, `prefix_end_surrogate_gap_and_unicode_theorem`, `child_prefix_bounds_no_sibling_leak_theorem`, `terms_parse_fuzz_permutation_conflict_bare_ext_and_semantic_gate`, `pinyin_readings_algebraic_consistency`, `scope_and_privacy_monotonicity_adversarial_trees`, `name_index_matches_reference_oracle_across_300_randomized_catalogs`, `formal_support_shrinkers_and_run_with_shrink_stay_valid`.
  - `tests/property_bugs.rs`: `ffi_boundary_fuzzing_null_invalid_utf8_json_and_xlsx`, `ffi_rpc_and_semantic_handle_boundary_fuzzing`, `local_openai_ssrf_model_id_and_chunked_http_fuzzing`, `legacy_office_and_docx_malformed_4kb_fuzzing_and_state_bfs`.
- **Phase 2 Additions (`9820b69`, `4640ed3`, `d7226e5`, `5020791`, `bfcaa63`)**:
  - Rust unit regressions in `query::tests` (`inv18_*`, `inv19_*`, `inv20_and_inv21_*`), `name_fast::soa::tests` (`inv20_*`, `inv23_*`), `name_fast::tests` (`inv20_*`), `scope_tests` (`inv24_*`, `inv25_*`, `inv26_*`), `docx::office_tests`, `content::tests`, `image_search::tests`, `semantic::tests`, `local_openai::tests`, `platform::tests`, `scope_paths::tests`, `index::tests`, `diagnose::tests`, `external::tests`, and `ffi::tests`.
  - Swift regression/property suite additions in `scripts/test-swift-properties.swift` (`testPhase2BCalculationBookmarksAndLauncherModel` plus `INV-67`, `INV-69`, `INV-79`, `INV-80` assertions).

---

## Section 4: Reproducibility & Verification Commands

### 4.1 Swift Unmodified-Module Property Suite

Runs deterministic SplitMix64 property tests linking the real unmodified `app/*.swift` modules against `target/release/liblumen.a`:

```sh
# Default seed and 200 cases per randomized suite (all post-fix assertions active unconditionally)
scripts/run-swift-properties.sh

# Custom seed & increased case budget
LUMEN_PROP_SEED=0x123456789ABCDEF0 LUMEN_PROP_CASES=500 scripts/run-swift-properties.sh
```

### 4.2 Rust Unit, Property, and Exhaustive Proof Suites

```sh
export PATH="$HOME/.cargo/bin:$PATH"

# Static hygiene & full Rust test suite
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# Reproducible Rust property runs
LUMEN_PROP_SEED=0x4c554d454e505231 LUMEN_PROP_CASES=500 cargo test --locked --test property_bugs

# Exhaustive 2^32 binary16 to_half proof against independent IEEE-754 math specification
cargo test --locked --release -- --ignored vector_to_half_exhaustive_u32
```

### 4.3 Release Bundle & AppKit Smoke Gates

```sh
# Pure release bundle (LUMEN_SMOKE stripped)
scripts/build-app.sh
python3 scripts/smoke-app.py

# Full AppKit/XPC/Translation smoke suite
LUMEN_SMOKE=1 scripts/build-app.sh
python3 scripts/smoke-launcher.py
python3 scripts/smoke-relaunch.py target/Lumen.app
python3 scripts/smoke-translation.py
```
