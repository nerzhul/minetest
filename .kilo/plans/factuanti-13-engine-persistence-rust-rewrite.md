# Factuanti — Engine Persistence Rewrite on Rust SQLite (IMPLEMENTED via plan 14)

Status: **IMPLEMENTED (2026-12-26).** Increments 1a (unified `WorldStorage` Rust engine), 1b (FFI
surface), 1c (C++ marshalling) and 1d (consumer rewire) are committed (`4b126e53f`). Increment 3
(delete the C++ `database-*` engines) is executed by plan 14
(`factuanti-14-cpp-database-removal.md`): `src/database/` is deleted entirely and every consumer
(map, players, auth, mod storage) calls the Rust FFI directly. Increment 2 (parity validation with
an off-ramp) is **superseded**: the rewire is committed, no save-compatibility is required on this
layer, so the off-ramp no longer applies. §1/§10-E3 (`bundled` switch) is **revised**: rusqlite
stays on the system sqlite3 while C++ still links it (`server/rollback.cpp`, the e2e driver seed) —
`bundled` returns only if/when rollback is ported off raw sqlite3. Per user directive (2026-12-26)
there is **no backward compatibility** with legacy four-file worlds: `migrate_legacy` was deleted
from the Rust engine; a world without `world.sqlite` starts fresh. This document specified the
directive "everything on Rust sqlite3, delete the C++ DB engines" — a **work-package-scale
engine fork** that inverted the ratified roadmap §6.1 layer-ownership contract and permanently
diverges from upstream; the divergence is now permanent and accepted.

Supersedes (once approved + implemented): roadmap §6.1 ("engine primitives remain engine-owned")
and §6.2 (the engine save path owns map/player/auth/mod-storage storage). Factuanti's own
`factuanti.db` (plan 12) is **unaffected** — it stays Rust-owned regardless.

## 1. Goal and the honest trade

**Directive:** all engine world persistence (map blocks, players, auth, mod storage) moves onto
a Rust sqlite3 engine (rusqlite, `bundled`); the six C++ database backends are deleted.

**What this actually buys** (the coherence of the directive): exactly one sqlite3 implementation
per process — the Rust `bundled` one — because the C++ sqlite3 linkage (`database-sqlite3.cpp` →
system `/usr/lib/libsqlite3.so`) disappears. The plan-12 `.cargo/config.toml` toolchain workaround
(`SQLITE3_LIB_DIR` + rpath) and the system/bundled dual-implementation concern dissolve: there is
no longer a C++ sqlite3 to reconcile with. One storage technology, one owner (Rust), one library.

**What this costs** (must be on record before any code):

- The `Database` layer is the engine's **world storage**, not Factuanti code. It backs `ServerMap`
  (voxel blocks), `ServerEnvironment` (players), auth (credentials), `ModStorage` (exposed to Lua
  via `script/lua_api/l_storage.h`), `server/rollback.cpp`, and the client. Rewriting it touches
  the engine core.
- **Permanent upstream divergence.** Luanti supports `backend = sqlite3/postgresql/leveldb/redis/
  files/dummy` by design (postgresql/leveldb for large deployments). Deleting the backends + the
  `backend` setting + the `--migrate-*-backend` CLI forks the engine's persistence forever; every
  upstream change to `src/database/` or the save path conflicts.
- **World-data risk.** A bug in the Rust engine's schema/SQL can corrupt or fail to load existing
  `map.sqlite` / player / auth / mod-storage files. Mitigation: identical schema + SQL semantics
  (§5) and a parity gate (§9) before the default switches.
- **Roadmap §6.1 inversion.** The simulation-adjacent Rust code would own the voxel world's
  durability. This is the opposite of plan 12's "thin bridge" stance and must be a conscious,
  recorded decision.

**Recommendation:** proceed only with the phasing below, and treat increment 2/3 as a hard
go/no-go. Do **not** big-bang.

## 2. Current state (evidence)

### 2.1 The contract — four clean virtual interfaces (`src/database/database.h`, 93 lines)

- `Database` (base): `beginSave` / `endSave` / `initialized` / `verifyDatabase`.
- `MapDatabase : Database`: `saveBlock(v3s16, string_view)`, `loadBlock(v3s16, string*)`,
  `deleteBlock(v3s16)`, `listAllLoadableBlocks(vector<v3s16>&)`; static
  `getBlockAsInteger` / `getIntegerAsBlock`.
- `PlayerDatabase`: `savePlayer(RemotePlayer*)`, `loadPlayer(RemotePlayer*, PlayerSAO*)`,
  `removePlayer(name)`, `listPlayers(vector<string>&)`.
- `AuthDatabase`: `getAuth` / `saveAuth` / `createAuth` / `deleteAuth` / `listNames` / `reload`
  over `AuthEntry { id, name, password, privileges[], last_login }`.
- `ModStorageDatabase : Database`: `getModEntries` / `getModKeys` / `hasModEntry` / `getModEntry`
  / `setModEntry` / `removeModEntry` / `removeModEntries` / `listMods`.

The consumers hold pointers to these interfaces; the backends implement them. This clean seam is
what makes the rewrite tractable.

### 2.2 The six C++ backends (`src/database/`)

`database-sqlite3.cpp` (975 lines), `database-postgresql.cpp`, `database-leveldb.cpp`,
`database-redis.cpp`, `database-dummy.cpp`, `database-files.cpp` (+ `database.cpp`, 29 lines).
Each implements the four interfaces over its engine. `database-sqlite3.cpp` is the template:
raw `sqlite3_*` C API, prepared statements, `PRAGMA synchronous` + `foreign_keys=ON`, and the
schemas below.

### 2.3 Schema (from `database-sqlite3.cpp`) — the parity target

- Map: `CREATE TABLE IF NOT EXISTS blocks (...)` (line 235) + index; `bindPos` packs the
  `v3s16` (line 271); `saveBlock`/`loadBlock`/`deleteBlock`/`listAllLoadableBlocks` via prepared
  statements (lines 290–347).
- Players: `player`, `player_metadata`, `player_inventories` (lines 386–424).
- Auth: `auth` table. Mod storage: `mod_storage` table.

### 2.4 Selection, settings, CLI

- Factory: `ServerMap::createDatabase(backend, savedir, conf)` (`servermap.cpp:620`); the
  `backend` setting (default `sqlite3`, lines 75–79) + `readonly_backend` (line 81);
  `ServerMap::getDatabaseBackends()` (line 603) lists valid names.
- Separate backend settings + `--migrate-map-backend` / `--migrate-players-backend` /
  `--migrate-auth-backend` / `--migrate-mod-storage-backend` CLI (`main.cpp:419–425`,
  `1309–1325`); `mod_storage_backend` (default `files`, `server.cpp:4957`).

### 2.5 Consumers (the surface that must keep working)

`servermap.cpp/h` (map), `serverenvironment.cpp/h` (players), auth (via `AuthDatabase`),
`content/mods.cpp` + `script/lua_api/l_storage.h` (ModStorage / Lua), `server/rollback.cpp`,
`client/client.cpp`, `main.cpp` (migration CLI), plus `unittest/test_{mapdatabase,authdatabase,
modstoragedatabase}.cpp` and the Factuanti e2e fixture/driver.

## 3. Target architecture

### 3.1 Rust storage engine — a single unified `WorldStorage` (implemented, increment 1a)

A single Rust `WorldStorage` type (`factory_rust/src/world_storage/`) unifies all four engine
storages into **one SQLite database** `<world>/world.sqlite` behind **one** `rusqlite` connection:
the `blocks`, `player`/`player_metadata`/`player_inventories`/`player_inventory_items`,
`auth`/`user_privileges`, and `entries` tables coexist (distinct names, no collisions). Per-type
methods live as `impl WorldStorage` blocks (map / players / auth / mod-storage). The engine owns:
open/`PRAGMA`s (`synchronous`, `foreign_keys=ON`, a 3 s busy timeout), the combined schema DDL,
transactions, and the row/blob codecs. It exposes a **flat FFI surface** (plain C ABI) — never
C++ object pointers.

**Unification trade-off (accepted):** because everything lives in one database, the Rust save is
**not** byte-identical to the C++ four-file layout (`map.sqlite` / `players.sqlite` / `auth.sqlite` /
`mod_storage.sqlite`), and the C++ backends cannot read a Rust-written unified world. Existing
four-file worlds are **migrated forward** into `world.sqlite` on first open (non-destructively:
the legacy files are read, then left intact until the increment-3 sign-off retires them). The
increment-2 off-ramp therefore reverts **code**, not the data of a world already run in Rust mode.
This is coherent because increment 3 deletes the C++ backends anyway.

rusqlite links the **system** sqlite3 for now (the C++ backends still link it); the `bundled`
switch (the one sqlite3 in the process) lands with increment 3.

### 3.2 The FFI boundary — Level 2 (chosen): the generic interface is replaced by Rust FFI

Per the directive, the C++ `Database` virtual interfaces (`database.h`) are **deleted**, not kept
as a shim. The consumers (`ServerMap`, `ServerEnvironment`, auth, `ModStorage`/`l_storage`,
`rollback`, client) call the Rust FFI **directly**. There is no C++ backend-polymorphism layer.

- Map / Auth / ModStorage: the consumers call the FFI with flat arguments (positions, names,
  key/value strings, `AuthEntry` POD fields, byte slices for blobs).
- Players: `savePlayer`/`loadPlayer` took `RemotePlayer*` / `PlayerSAO*` (C++ objects Rust cannot
  touch). The player serialization logic is **extracted from `database-sqlite3.cpp`** into C++
  helpers (`RemotePlayer` ↔ field values / byte blob) that `ServerEnvironment` calls before
  handing the bytes to Rust FFI. Rust = storage engine; C++ = object marshalling at the call site.
  Rust never sees C++ object layouts.

### 3.3 Backend diversity is a Rust-side concern

If different storage types are ever wanted (e.g. a postgresql or embedded variant), it is a
**Rust** trait/enum (e.g. `StorageBackend`), selected inside the Rust engine — **not** a C++
virtual interface. The C++ side calls one fixed FFI surface. This is the directive's "on se
débrouillera dans le rust si un jour on veut différents types": backend choice lives behind the
Rust FFI, invisible to C++.

### 3.4 What is deleted (end state)

`src/database/database-{sqlite3,postgresql,leveldb,redis,dummy,files}.{cpp,h}`; **`database.h`
(the four virtual interfaces) and `database.cpp`**; the consumers' virtual-interface usage (they
call Rust FFI directly); the `getDatabaseBackends()` list + `createDatabase` factory branch; the
`backend` / `readonly_backend` / `*_backend` settings handling; the `--migrate-*-backend` CLI.
What stays: the `AuthEntry` POD / block-pos packing helpers the consumers still need (moved out of
`database.h` if anything still references them), and the extracted player-serialization helpers.

## 4. FFI surface (Level 2) — per-database API over one handle

Every FFI function operates on the single `WorldStorage` handle; the per-database API masks the
unification, so each C++ consumer keeps calling its own database's functions:

- Map: `map_open/close`, `map_save_block(handle, x, y, z, bytes, len) -> bool`,
  `map_load_block(handle, x, y, z, out_bytes) -> bool`, `map_delete_block`, `map_list_blocks`.
- Players: `player_save(handle, ...)`, `player_load(handle, name, out)`, `player_remove`,
  `player_list` over the flat `PlayerSaveData` / `PlayerLoadData` PODs.
- Auth: `auth_get/save/create/delete/list/reload` over a flat `AuthEntry` POD.
- ModStorage: `modstorage_get/set/has/remove/remove_mod/list_entries/list_keys/list_mods`.

All errors return a status code + message (no panics across FFI, mirroring the Factuanti FFI
conventions). Blobs are `*const u8 + len`; the C++ caller copies into/out of `std::string`.

## 5. Schema parity and forward migration

The unified engine reproduces `database-sqlite3.cpp`'s per-table DDL and SQL semantics (same
`CREATE TABLE` statements, same `bindPos` packing, same queries, same `PRAGMA`s) — but stores them
all in the one `world.sqlite`. Consequences:

- **Existing four-file worlds migrate forward** — on first open of a world that has no
  `world.sqlite` but has the legacy files, the engine reads `map.sqlite` (converting a legacy
  `blocks(pos, data)` table to the new x/y/z format), `players.sqlite`, `auth.sqlite`, and
  `mod_storage.sqlite` into `world.sqlite`. The migration is **non-destructive**: the legacy files
  are left intact until the increment-3 sign-off retires them.
- **No in-place cross-compatibility** — a Rust-written unified world is **not** readable by the C++
  four-file backends (their separate files are absent/stale). The increment-2 off-ramp reverts the
  consumer rewiring (code), not the data of a world already migrated; validation (increment 2)
  therefore runs on world **copies**, leaving real worlds untouched until increment 3.
- **Version caveat** — rusqlite links the system sqlite3 (3.55.0 here) during the transition, so the
  file format matches the C++ backend's; the `bundled` switch at increment 3 must re-verify the
  sqlite3 version floor (the parity gate, §9).

## 6. Settings and CLI fate

- `backend` / `readonly_backend` / `mod_storage_backend` / players / auth: remove the selection;
  force the Rust engine. Keep reading the keys for one release with a deprecation warning (so
  existing `world.mt` files don't hard-error), then drop.
- `--migrate-*-backend` CLI: becomes meaningless (one engine). Remove in increment 4; keep a
  stub error ("backend migration is no longer applicable") for one release.

## 7. Phasing (Level 2; the old code stays until it is proven dead)

- **Increment 0 — parity study (read-only).** Capture the exact DDL + SQL + `bindPos` packing +
  `PRAGMA`s from `database-sqlite3.cpp` for all four databases; write the parity test vectors
  (a fixture `map.sqlite` + expected block round-trip) + extract the player-serialization logic.
  No production code.
- **Increment 1 — Rust engine + FFI + direct wiring.** Implement the Rust storage engine + FFI +
  the C++ marshalling helpers; rewire the consumers (`ServerMap`, `ServerEnvironment`, auth,
  `ModStorage`, `rollback`, client) to call the Rust FFI **directly** (no C++ interface). The
  Rust engine uses the identical schema/SQL → it loads existing worlds unchanged. The six old
  backends + `database.h` stay compiled but unselected (development reference + cross-read tests).
- **Increment 2 — parity validation (go/no-go).** Load real worlds saved by the old backend with
  the new direct-FFI path (block / player / auth / mod-storage round-trip identical); cross-read
  (a file written by the new path read by the old backend code in a test, and vice-versa); run
  `src/benchmark/benchmark_map_save.cpp` + load benchmarks vs the `sqlite3` baseline (perf gate,
  §9); full test suite + Factuanti e2e + crash-point tests. **Off-ramp:** if correctness or perf
  regresses, revert increment 1's consumer rewiring — the old backends + interfaces are still in
  the tree.
- **Increment 3 — delete the C++ engines.** Remove the six backends, `database.h` interfaces,
  `database.cpp`, the factory branch, the backend settings, the migration CLI (§3.4, §6). Update
  docs (roadmap §6.1/§6.2, ffi-reference). This is where the "generic server interface" is gone
  and only the Rust FFI remains.

## 8. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Map-I/O performance regression (FFI per block on the hot path) | One FFI call per block (blob-scale payload; sqlite3 step + disk I/O dominate). Benchmark gate (§9) with `benchmark_map_save.cpp`; batch bulk ops (save-all/list) if needed. |
| World-data corruption / unreadable existing files | Identical schema + SQL (§5); parity gate loads real worlds before the default switches; cross-read test. |
| `bundled` vs system sqlite3 file-format/version differences | Parity gate cross-read test on supported versions; pin the rusqlite/sqlite3 version. |
| Player marshalling (objects ↔ bytes) drift | Keep marshalling in C++ helpers extracted from `database-sqlite3.cpp`; reuse its serialize/deserialize logic verbatim; Rust never sees object layouts. |
| Upstream divergence / merge pain | Accept and record; keep `database.h` interfaces stable so consumer code is untouched (smaller conflict surface). |
| Loss of postgresql/leveldb/redis backends | Accepted by the directive; document the removal + migration path (export to SQLite) for affected deployments. |
| Lua `ModStorage` API (`l_storage.h`) behavior change | It goes through `ModStorageDatabase` — Level 1 keeps the interface; parity-test the Lua storage API. |

## 9. Validation gates (increment 2 go/no-go)

- **Correctness:** real-world block round-trip (load → re-save → byte-identical blocks); player /
  auth / mod-storage round-trips; cross-read (Rust file ↔ C++ sqlite3 file).
- **Performance:** `src/benchmark/benchmark_map_save.cpp` + a load benchmark, Rust vs `sqlite3`
  baseline — no regression beyond a documented threshold (map save/load p95).
- **Regression:** full C++ test suite (`--run-tests`), Factuanti e2e harness, Rust suite.
- **Crash safety:** the existing journal/quarantine invariants (plan 12) are untouched (Factuanti's
  `factuanti.db` is separate); the engine DB crash behavior must match `database-sqlite3.cpp`
  (`PRAGMA synchronous`, `foreign_keys`).

## 10. Decision points (to confirm before increment 1)

| # | Decision | Recommendation |
|---|---|---|
| E1 | FFI boundary level | **DECIDED — Level 2**: the C++ generic interface is replaced by Rust FFI; consumers call it directly; backend diversity (if ever) is Rust-side (§3.2/§3.3) |
| E2 | `backend` setting fate | Force `rust`; keep keys + deprecation warning one release, then drop |
| E3 | sqlite3 for the engine DB | `bundled` (the directive's point: one sqlite3 in-process); pin the version |
| E4 | `--migrate-*-backend` CLI | Remove in increment 4; stub error for one release |
| E5 | Off-ramp | Hard go/no-go after increment 2; keep the six backends until then |

## 11. Out of scope

Factuanti's `factuanti.db` (plan 12) — stays as-is. The engine's map/player **serialization
formats** (block bytes, player wire format) — unchanged; only the storage engine moves. Game/Lua
APIs — unchanged (`ModStorage` goes through the same Rust FFI).