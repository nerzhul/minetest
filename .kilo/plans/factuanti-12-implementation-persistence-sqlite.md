# Factuanti — F08 Persistence Convergence on SQLite (Implementation Plan)

Status: **IMPLEMENTED** (2026-12-26) — `<world>/factuanti.db` (rusqlite against the system
SQLite3) is the Rust-owned snapshot home; the existing Rust journal stays the WAL; the legacy
`factuanti_sim.dat`/`.bak` pair migrates once at recovery (records as-is, files retired by
rename). Decisions D1–D4 took their recommended values. The document below specified the
convergence of the two Factuanti persistence approaches into a single model: one SQLite-backed
Factuanti save (Rust-owned snapshot/state) plus the existing Rust append-only journal. Native
engine stores stay in the engine's own SQLite databases.

Supersedes the physical-save rows of `factuanti-roadmap.md` §6.2/§6.3 (the `factuanti_sim.dat`
+ `.bak` file pair) once approved. The record framing (§4.2), payload (§4.3), journal format,
caps, recovery decision engine (§6.1) and the batch/CAS protocol are **unchanged**.

## 1. Goal

Converge the two persistence approaches that exist today into one model:

- **Target:** all Factuanti-owned durable state (the simulation snapshot and its single backup,
  plus the durable high-waters) lives in **one SQLite database** `<world>/factuanti.db`, owned by
  the Rust `PersistenceManager`. The **existing Rust journal** `<world>/factuanti_journal.log`
  stays as the write-ahead log, byte-format and lifecycle unchanged.
- **Native stores** (map blocks, node metadata, player inventories) remain in the engine's own
  SQLite databases (`map.sqlite`, player database) via the stock engine save path. This is the
  engine's storage home per roadmap §6.1/§6.2 and is **not** duplicated by Factuanti.
- Result: every durable state store in the process is SQLite, Factuanti has one save home with
  one owner (Rust), and the journal remains the single proven WAL mechanism.

Non-goals: no change to the journal format/semantics, no change to the drained-batch/CAS/
generation protocol, no FFI signature or POD layout change, no gameplay change, no change to
the engine's map/player save path.

## 2. Current state — the two approaches (evidence)

### 2.1 Approach A — Rust-owned binary save files (F08)

- `factory_rust/src/sim/persistence/manager.rs`: `PersistenceManager` owns
  `<world>/factuanti_sim.dat` + `factuanti_sim.dat.bak` (`SNAPSHOT_FILE`/`BACKUP_FILE`,
  lines 54–56) and `<world>/factuanti_journal.log` (`JOURNAL_FILE`). It runs startup recovery
  (`recover()` reads the three file images, lines 240–242), journals prepared/committed records,
  writes snapshots (`save_snapshot`, line 469), checkpoints every 60 s / 8 MiB
  (`maybe_checkpoint`, line 511), enforces the 80 MiB retention cap (line 45) and the
  read-only quarantine.
- `factory_rust/src/sim/persistence/snapshot.rs`: hand-rolled atomic file replacement
  (temp file → fsync → validated `.bak` rotation → rename → directory fsync) under the 32 MiB
  cap (`SNAPSHOT_CAP`, line 18).
- `factory_rust/src/sim/persistence/snapshot_file.rs` / `snapshot_payload.rs` / `sections.rs`:
  the §4.2 record framing and §4.3 snapshot payload codecs.
- `factory_rust/src/sim/persistence/journal_file.rs`: append-only writer/scanner/compaction
  (16 MiB journal cap, 8 MiB checkpoint trigger, 8 MiB prepared+commit pair cap, fsync per
  record).
- `factory_rust/src/sim/persistence/recovery.rs` + `recovery/tests.rs`: the §6.1 decision
  engine. **Storage-agnostic**: `RecoveryInput` carries the snapshot primary/backup and journal
  as byte images (`Option<&[u8]>`), so the engine does not care where the bytes came from.
- `factory_rust/Cargo.toml`: dependencies are `rayon`, `crossbeam`, `sha2` only — **no SQLite**.

### 2.2 Approach B — engine SQLite databases + the C++ adapter's grouped saves

- The engine requires the system SQLite3 (`src/CMakeLists.txt:218`
  `find_package(SQLite3 REQUIRED)`, `cmake/Modules/FindSQLite3.cmake`); map blocks and player
  inventories are persisted through `src/database/database-sqlite3.cpp`.
- `src/factuanti/persistence.cpp/h` (`NativePersistenceAdapter`): captures canonical native
  stores (provider thunk), applies approved field-scoped postimages (applier thunk), performs
  the grouped per-database durable saves (`saveMapBlocks` → `ServerMap::saveBlock`,
  `savePlayers` → `ServerEnvironment::savePlayer`) and verifies readback hashes. It owns
  nothing authoritative (header comment, lines 1–11).
- Server wiring (`src/server.cpp`): `proven_new_world` computed before
  `loadGameConfAndInitWorld` (line 504); adapter init + `recover()` run **before any new
  mutation** (lines 643–673); the drained batch runs through `runDrainedBatch` (line 978);
  `maybeCheckpoint()` runs every 10 step-loop iterations (lines 996–1005).
- Observation (out of scope): `NativePersistenceAdapter::saveSnapshot()` (the admin/shutdown
  path) has **no Server call site** — only FFI and tests exercise it. Flagged here, not fixed
  by this plan.

### 2.3 Why converge

One feature, two storage technologies, two durability mechanisms, two inspection/repair
toolchains:

- Rust-owned state = custom binary files with hand-written atomicity, backup rotation and
  fsync ordering.
- Engine-owned state = SQLite databases with the engine's save path.

Converging on SQLite for the Factuanti save home gives transactional snapshot replacement
(no temp/rename dance), one inspection tool (`sqlite3`), consistency with the engine's
storage, and crash atomicity provided by SQLite itself — while keeping the proven journal.

## 3. Target model

### 3.1 The single save: `<world>/factuanti.db`

- Opened and owned by the Rust `PersistenceManager`; path derived from the `world_path`
  already passed to `factory_persistence_init(handle, world_path)` — **no FFI change**.
- Holds the Rust-owned data classes of roadmap §6.2 (machine progress, belts, buffers,
  power/fluid sim, progression, statistics, weather override, reactor/rocket state,
  `next_intent_id`) — the same classes as today, same §4.2/§4.3 record bytes.
- Snapshot records are stored **byte-identical** to today's file content (the exact
  `encode_record` output as a BLOB), so `parse_snapshot_record`, the §6.1 validation ladder
  and the anchor binding are unchanged.

Proposed schema:

```sql
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value BLOB NOT NULL
);
-- keys: storage_version (1 = file pair, 2 = SQLite), next_snapshot_id,
--       next_batch_id, committed_through_batch, next_intent_id

CREATE TABLE snapshot (
    slot                    INTEGER PRIMARY KEY CHECK (slot IN (0, 1)),
    snapshot_id             INTEGER NOT NULL,
    record                  BLOB NOT NULL,   -- the §4.2-framed record bytes
    record_sha256           BLOB NOT NULL,   -- the record trailer hash
    committed_through_batch INTEGER NOT NULL,
    next_intent_id          INTEGER NOT NULL,
    base_snapshot_id        INTEGER NOT NULL,
    written_at              INTEGER NOT NULL
);
-- slot 0 = current, slot 1 = the single backup (preserves §4.1 "at most one
-- validated backup" semantics).
```

### 3.2 The journal stays

`<world>/factuanti_journal.log` keeps its current format, append/fsync/compaction lifecycle
and caps. Rationale: it is the write-ahead log; its semantics are proven by the WP3
crash-point suite (`recovery/tests.rs`, `manager.rs` tests) and SQLite adds nothing to an
append-only log. The directive explicitly keeps the existing Rust journal.

### 3.3 Durability and atomicity

- `PRAGMA synchronous=FULL` (matches today's fsync-per-record durability).
- `PRAGMA journal_mode=DELETE` recommended — keeps the world directory to a single Factuanti
  file (no `-wal`/`-shm`), matching the retention accounting. WAL is the alternative
  (decision D2).
- Snapshot replacement = **one SQLite transaction**: validate the current record → demote it
  to slot 1 (only when valid) → insert the new record into slot 0 → update `meta`. This
  replaces the tmp/rename/`.bak` machinery and preserves both existing guards:
  - a corrupt primary is never rotated over a valid backup (validate before demote, mirroring
    `is_valid_snapshot` in `snapshot.rs`);
  - the 32 MiB cap is enforced before the write (mirrors `write_snapshot_atomic_capped`).

### 3.4 Caps and retention (unchanged numbers, new accounting)

- 32 MiB per snapshot record (checked before INSERT), 16 MiB journal, 8 MiB prepared+commit
  pair, 80 MiB steady-state total.
- `retention_bytes()` becomes `size(factuanti.db) + size(factuanti_journal.log)` (replacing
  `file_len(snapshot) + file_len(backup) + file_len(journal)`). A cap excess still stops
  mutation read-only (`QuarantineReason::CapExceeded`), never truncates state.

### 3.5 Ownership invariants (must not change)

- The Rust `PersistenceManager` remains the **sole owner** of the save format, recovery
  decisions and durable high-waters (roadmap §6.1).
- The C++ adapter remains a **thin bridge**: provider/applier for native stores, grouped
  per-database durable saves, readback verification. It never becomes authoritative. Native
  stores stay in the engine SQLite databases; the adapter's `runDrainedBatch` protocol
  (prepare → CAS → apply → grouped save → readback → sole commit) is unchanged.
- FFI signatures and POD layouts are unchanged → no C++ FFI churn, no `static_assert` churn
  in `src/test/test_factuanti.cpp`.

### 3.6 Rejected alternatives

| Alternative | Why rejected |
|---|---|
| Factuanti tables inside the engine `map.sqlite` | Violates roadmap §6.1 layer ownership (the engine map save owns map storage; the Rust save has its own home per §6.2); couples the Factuanti save lifecycle to engine schema migrations, backups and restores. |
| Journal moved into SQLite | Loses the proven append/fsync/compaction semantics, complicates the crash-point proofs, and contradicts the directive to keep the existing Rust journal. |
| `rusqlite` with `bundled` SQLite | Puts a second sqlite3 implementation into the process link (the engine already requires the system SQLite3). System linking keeps one implementation; see D4. |

## 4. Migration of existing worlds

Migration runs inside `PersistenceManager::recover()`, **before** the §6.1 decision engine,
and is keyed on `meta.storage_version`:

1. **`factuanti.db` present** → open it; snapshot bytes come from the DB. (Post-migration
   steady state.)
2. **No DB, `factuanti_sim.dat` present** → one-time migration:
   - create the DB + schema; validate the primary with `parse_snapshot_record`; insert as
     slot 0; if `.bak` exists and validates, insert as slot 1 (a corrupt backup is skipped,
     mirroring "never rotate a corrupt one over a valid backup");
   - set `meta.storage_version = 2` and commit — **one atomic transaction**;
   - retire the old files by rename (`factuanti_sim.dat.retired`,
     `factuanti_sim.dat.bak.retired`) and log it; retirement happens only after the commit
     (decision D3: rename vs delete);
   - continue with the existing decision engine over the byte images (now sourced from the
     DB). The journal logic is untouched.
3. **Neither DB nor snapshot files** → the existing Fresh/Quarantine logic is unchanged: a
   legitimate new world (`proven_new_world`) starts fresh; an existing world with no Rust
   state stays quarantined (`LegacyWorldNoRustState`). Migration must never turn a legacy
   world into a fresh start.

Crash safety:

- Crash before the migration commit → the DB transaction rolls back, the files are
  untouched, the next startup re-migrates (idempotent).
- Crash after the commit but before retirement → the DB is authoritative; the retired files
  are ignored (they only confuse a human, never the engine).
- Crash during a later snapshot upsert → SQLite rolls back; the previous current/backup
  stay intact (same guarantee the file-swap machinery provides today).

## 5. Changes per module

### 5.1 Rust (`factory_rust/`)

| File | Change |
|---|---|
| `Cargo.toml` | Add `rusqlite` (system SQLite3, no `bundled`); pinned via `Cargo.lock`; `cargo audit`. |
| `src/sim/persistence/snapshot_db.rs` (new) | Schema DDL, open/create, `load_snapshot(slot)`, transactional `write_snapshot` with the demote/cap guards, `sizes()`, migration helpers. |
| `src/sim/persistence/manager.rs` | Replace `snapshot_path`/`backup_path` with the DB handle; `recover()` sources snapshot bytes from the DB and runs the migration hook; `save_snapshot`/`maybe_checkpoint` write through the DB; `retention_bytes()` = DB + journal sizes. The decision-engine call sites are unchanged (byte images). |
| `src/sim/persistence/snapshot.rs` | Delete the file-swap machinery (`write_snapshot_atomic*`, temp/`.bak`/rename/dir-fsync helpers, `is_valid_snapshot`); keep the cap constant (moved to `snapshot_db.rs` or kept as a shared constant). |
| `src/sim/persistence/snapshot_file.rs`, `snapshot_payload.rs`, `sections.rs`, `journal.rs`, `journal_file.rs`, `manifest.rs`, `migrate.rs`, `native_store.rs`, `operation_results.rs`, `recovery.rs`, `recovery/tests.rs`, `rust_delta.rs`, `platform_fs.rs` | **Unchanged.** (`platform_fs` stays: the journal still uses atomic replace + dir fsync.) |

### 5.2 C++ (`src/`) — minimal; the deletion permission is not exercised

- `src/test/test_factuanti.cpp`: the file-existence assertions (around lines 1481,
  1525–1527, 1627) switch from `factuanti_sim.dat` to `factuanti.db`; the
  `factuanti_journal.log` checks stay. This is the **only** required C++ edit.
- `src/factuanti/persistence.cpp/h`, `factory_persistence.h`, `CMakeLists.txt`: **untouched**
  (FFI stable; the adapter's native-store path remains). The user's permission to delete C++
  code is recorded as available but not needed under this recommendation; if a future
  decision moves the journal into SQLite or removes the grouped-save path, that is a separate
  protocol change with its own plan.
- The engine database layer is **explicitly unchanged and not disconnected**: every backend in
  `src/database/` (`database-sqlite3.cpp`, `database-postgresql.cpp`, the leveldb/redis/dummy/
  files backends), `src/database/CMakeLists.txt` and the `find_package(SQLite3 REQUIRED)`
  wiring stay as they are. `factuanti.db` is an additive, separate database opened by the Rust
  crate (`rusqlite` → system sqlite3); it does not go through the engine `Database` layer, and
  the engine's map/player/auth storage keeps using its existing backend. A server configured
  with a non-SQLite engine backend (e.g. postgresql) keeps its native storage there —
  `factuanti.db` remains SQLite, the Factuanti save home being fixed by design. Pruning engine
  database backends would be an upstream-engine decision outside this plan's scope.

### 5.3 Docs (updated during implementation, not by this document)

- `factuanti-roadmap.md` §6.2 (the Rust-save home row) and §6.3 (physical save paragraph):
  `factuanti_sim.dat` + `.bak` → `factuanti.db`; retention accounting wording.
- `factuanti-09-ffi-reference.md`: persistence table note — storage home changed, signatures
  unchanged (the `.bak` rotation note becomes the DB transaction note).
- `factuanti-10-code-reference.md`: update any reference to the snapshot files.

## 6. Test and verification plan

Rust (per AGENTS.md: `cargo fmt`, `cargo build --all-targets`, `cargo clippy`, `cargo audit`,
relevant tests; zero warnings):

- `snapshot_db` unit tests: round-trip; slot rotation (current → backup); cap rejection before
  write; corrupt-primary guard (valid backup survives); monotonic `snapshot_id` rules.
- Migration tests: file world → DB world (byte-identical records); idempotent re-run;
  crash-before-commit (files intact, re-migrate); crash-after-commit (DB authoritative,
  retired files ignored); legacy world with no Rust state still quarantines; proven-new world
  still starts fresh.
- Manager tests: all existing recovery/checkpoint/crash-point/retention tests re-run against
  DB storage with **unchanged outcomes** (the decision engine is untouched).
- Retention accounting test: `size(db) + size(journal)` vs the 80 MiB cap.

C++ (regression gates, unchanged FFI):

- Build + `test_factuanti` + `test_factuanti_e2e` must pass; the only expected edits are the
  file-name assertions above.

Manual checks:

- An existing world with `factuanti_sim.dat` migrates on first start (log line + retired
  files); a fresh world is unaffected; a quarantined world stays quarantined.

## 7. Decision points (to confirm before implementation)

| # | Decision | Recommendation |
|---|---|---|
| D1 | Target model = SQLite snapshot + existing file journal | As recommended (matches the directive) |
| D2 | SQLite journal mode | `DELETE` (single-file world dir); WAL only if checkpoint latency demands it |
| D3 | Retired-file policy after migration | Rename to `.retired` + log; deletion is a manual cleanup decision |
| D4 | SQLite linkage | `rusqlite` against the system SQLite3 the engine already requires |

## 8. Risks and mitigations

| Risk | Mitigation |
|---|---|
| SQLite file size does not shrink immediately after deletes | Retention uses upsert-stable sizes (current + one backup); the 32 MiB cap is checked before the write, so the DB never grows past cap + backup. |
| System SQLite3 version variance across platforms | The engine already requires the system SQLite3; `rusqlite` links the same library. Document the version floor; `cargo audit` + pinned lock for the new dependency. |
| Concurrency | One `PersistenceManager` per world, used under the simulation mutex; the engine's map/player DBs are separate connections — no shared-connection contention. |
| Migration corrupting an existing world | The migration is a single atomic transaction over validated records; a crash rolls back; the decision engine still owns every post-migration outcome; the legacy-world quarantine path is unchanged. |
| Recovery-engine regression | The engine is storage-agnostic (byte images) and untouched; its full test suite is the gate. |