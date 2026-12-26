# Factuanti — Plan 14: C++ Database Engine Removal (EXECUTED — 2026-12-26)

Status: **EXECUTED** (all groups G0–G7 ran straight through; left uncommitted per AGENTS.md).
Deviations from the original text, all recorded above or below:
- G0: legacy four-file migration DELETED per the user directive below (no `migrate_legacy`).
- G1: the fixture additionally opens the unified world storage in `setup()` — production opens
  it in `Server::init()`, which the fixture replicates step-by-step instead of calling; without
  this the handle was null and every FFI-backed consumer in the Tier-1 fixture silently no-op'd.
  This FIXED the 3 pre-existing e2e unittest failures (baseline: 74/78 passed, 7 failed
  assertions; final: 77/77 passed, 0 failed, 165756/165756 assertions).
- G7: full-rebuild warnings beyond the documented `rotate_selectionbox` one
  (clientenvironment.cpp:476, guiVolumeChange.cpp:153, util/serialize.h:280,
  IReferenceCounted.h:86) are pre-existing gcc-16 lint findings in untouched files, surfaced by
  the flag-changing reconfigure; none are in touched code.
- Recorded vestige (not in any group): `DatabaseException` (exceptions.h) has no throw sites
  left, but `factuanti/persistence.cpp` (plan 12, out of scope) still catches it — removing the
  class would touch out-of-scope code, so it stays.

Supersedes: plan 13 increment 3 and its increment-2 off-ramp (the rewire is committed, so
the off-ramp no longer applies). Plan 13 §1/§10-E3 (`bundled` switch) is revised by
finding F4 below.

**Directive update (2026-12-26, user):** no backward compatibility with legacy
four-file worlds — `migrate_legacy`/`legacy_path` and the per-storage migration
helpers are DELETED from the Rust engine (G0 executed accordingly). A world
without `world.sqlite` starts fresh; old `*.sqlite` files are ignored. All
plan references to "legacy worlds migrate forward" (F2, G0, G6, G7, §4) are
superseded by this.

## 1. Directive and scope

**Directive (user):** all engine world persistence (map blocks, players, auth, mod
storage) lives on the Rust SQLite engine (`<world>/world.sqlite`, one connection, flat
FFI); the six C++ database backends and the `database.h` virtual interfaces are deleted;
consumers call the Rust FFI directly (plan 13 Level 2). No save-compatibility concerns on
this layer; breaking intermediate steps is allowed. The client no longer needs mod
storage. The client build stays enabled.

**In scope:** everything needed to delete `src/database/` completely — including the
rewire gaps below — plus the migration CLI, the dead backend settings, the client local
map cache, the e2e auth seeding, the docs, and the verification gates.

**Out of scope (recorded, not done here):**
- `src/server/rollback.cpp` — raw sqlite3 for its own `rollback.sqlite`; a separate
  subsystem, not one of the four engine storages. It keeps the C++ sqlite3 linkage alive
  (see F4).
- The pre-existing `factuanti_e2e_driver` link breakage (undefined `Map::getNode`,
  `fs::IsDir/PathExists/AbsolutePath/CreateAllDirs/RecursiveDelete/Rename` — the driver
  links `EngineCommon` but not `map.cpp`/`filesys.cpp`). The cleanup touches the driver's
  seed path; its runtime verification stays blocked until that separate fix lands (F7).
- The rusqlite `bundled` switch (F4) and any GUI-client runtime verification (F7).
- `factuanti.db` (plan 12 simulation persistence) — untouched.

## 2. Current state (evidence, anchors at commit `4b126e53f`; line numbers drift —
symbols are the real anchors)

Already on the Rust FFI (committed, builds green):
- `Server` opens/destroys the unified handle: `factory_world_open` (server.cpp ~532),
  `factory_world_destroy` (~474); `Server::getWorldStorage()` (server.h ~342),
  `m_world_storage` (~837). `IGameDef::getWorldStorage()` defaults to `nullptr`
  (gamedef.h).
- Map: `ServerMap::saveBlock(MapBlock*)`, `loadBlock(v3s16)`, `deleteBlock`,
  `listAllLoadableBlocks` → FFI under `m_db.mutex` (servermap.cpp ~581–880).
- Players: `ServerEnvironment` save/load/remove → FFI via
  `savePlayerToStorage`/`loadPlayerFromStorage` (serverenvironment.cpp ~380–520).
- Auth: `ModApiAuth` all six Lua methods → `factory_world_auth_*` (l_auth.cpp).
- Mod storage: `ModStorage` holds `WorldHandle *m_storage` (mods.h ~125, mods.cpp ~230);
  `StorageRef`/`l_storage` use `gamedef->getWorldStorage()`.
- Client mod storage removed; `AuthEntry` relocated to `src/auth_entry.h`.

Still C++ (the deletion surface):
- `src/database/` — 15 tracked files (`database.{h,cpp}` + six backends) + its
  `CMakeLists.txt`; wired via `add_subdirectory(database)` (src/CMakeLists.txt ~431) and
  `${database_SRCS}` (~486, inside `independent_SRCS` → `EngineCommon`).
- `MapDatabaseAccessor` (servermap.h ~22–33) still holds `MapDatabase *dbase`/`dbase_ro`;
  `ServerMap` ctor still reads/writes world.mt `backend`, calls `createDatabase`
  (~74–93), dtor still deletes `dbase` (~164–171); `createDatabase` (~629) and
  `getDatabaseBackends` (~612) still exist; static 3-arg
  `ServerMap::saveBlock(MapBlock*, MapDatabase*, int)` (~715) still exists.
- `ServerEnvironment::init()` (~206–276) still selects `player_backend`/`auth_backend`
  from world.mt (default `files`!) and opens the C++ player/auth DBs (~273–274); dtor
  deletes them (~314–317); `openPlayerDatabase`/`openAuthDatabase`,
  `migratePlayersDatabase`/`migrateAuthDatabase`, `getPlayerDatabaseBackends`/
  `getAuthDatabaseBackends`, `getAuthDatabase()` (~1999–2210, serverenvironment.h
  ~289–312, ~434–435) still exist.
- `Server` still owns `m_mod_storage_database` (server.h ~834) +
  `m_mod_storage_save_timer` (~838): opened (~538–539), `endSave` in dtor (~451–452),
  `delete` (~473), periodic `endSave/beginSave` (~1162–1167);
  `openModStorageDatabase` ×2 / `getModStorageDatabaseBackends` /
  `migrateModStorageDatabase` (~4961–5065); `IGameDef::getModStorageDatabase()` pure
  virtual (gamedef.h ~58) with overrides in Server (server.h ~341), Client (client.h
  ~389, returns nullptr), DummyGameDef (dummygamedef.h ~55, member ~69, include ~14).
- `main.cpp` migration CLI: options (~418–428: `migrate`, `migrate-players`,
  `migrate-auth`, `migrate-mod-storage`, `recompress`), "Supported database backends"
  help block (~462–476), dispatch (~1168–1182), `migrate_map_database` (~1299–1375),
  `recompress_map_database` (~1377–1461), fwd decls (~123–124), include (~22).
  (`migrate_settings.h` at ~14 is unrelated — settings migration — KEEP.)
- Client local map cache: `m_localdb` (`MapDatabaseSQLite3`, client.cpp ~936),
  `m_localdb_save_interval`, `initLocalMapSaving` (client.h ~481/~614–615; client.cpp
  ~381/~910–939), `Stop()` block (~311–315), step block (~740–744),
  `clientpackethandler.cpp` save call (~333–335), `enable_local_map_saving` setting
  (defaultsettings.cpp ~306), include (~64), fwd decl (client.h ~39).
- `subgames.cpp` (~419–427) writes `backend`/`player_backend`/`auth_backend`/
  `mod_storage_backend` into new worlds' world.mt (incl. the `map_persistent=false` →
  `dummy` branch).
- `MapDatabase::getBlockAsInteger`/`getIntegerAsBlock` (database.cpp ~15–28) are used by
  `serverenvironment.cpp` ~816/~827 (active-block distance walk) and tested by
  `test_mapdatabase.cpp` ~205–225.
- `remoteplayer.h` ~29: `friend class PlayerDatabaseFiles;`.
- Unittests: `test_authdatabase.cpp`, `test_mapdatabase.cpp`,
  `test_modstoragedatabase.cpp` (+ `unittest/CMakeLists.txt` ~7/~24/~29). They
  self-register via `TestManager` — no central list to edit.
- e2e: fixture seeds auth via `m_env->getAuthDatabase()->createAuth(entry)`
  (factuanti_e2e_fixture.cpp ~283–290, include ~11); driver `--seed-auth` writes
  `<world>/auth.sqlite` with raw sqlite3 + the engine DDL (factuanti_e2e_driver.cpp
  ~3815–3900; header comment ~16–20); harness comment (util/test_factuanti_e2e.sh
  ~76–83).
- Vestigial includes: `database/database.h` in l_auth.cpp ~11, mods.cpp ~9, server.cpp
  ~74–80, serverenvironment.cpp ~33–40, servermap.cpp ~29–40, main.cpp ~22,
  dummygamedef.h ~14, client.cpp ~64 (`database-sqlite3.h`), fixture ~11.
  `class ModStorageDatabase;` fwd in mods.h ~13; `class MapDatabase;` fwd in servermap.h
  ~16, client.h ~39.
- CMake backend flags: `USE_POSTGRESQL`/`USE_LEVELDB`/`USE_REDIS` (~159–209) +
  conditional target blocks (~796–802, ~878). `find_package(SQLite3 REQUIRED)` (~218)
  and `${SQLITE3_LIBRARY}` links (~742 client, ~845 server, ~940 driver) STAY (rollback
  + driver + rusqlite system linkage).

## 3. Findings that shape this plan (read before executing)

- **F1 — Split-brain in the async emerge path (correctness bug, fix first).**
  `EmergeThread` loads blocks from disk via `MapDatabaseAccessor::loadBlock` →
  `dbase->loadBlock` → C++ `MapDatabaseSQLite3` → **map.sqlite** (emerge.cpp ~723–726,
  servermap.cpp ~47–53), while every save now goes through FFI → **world.sqlite**. The
  server's map.sqlite is created but never written anymore, so on world reload the async
  loader finds nothing and regenerates blocks — player modifications outside active
  memory are lost on restart. Group G1 rewires the accessor to FFI; this is a bug fix,
  not just deletion prep.
- **F2 — Driver pre-seed vs. `needs_create` (schema gap).** `WorldStorage::open`
  (world_storage/mod.rs ~100–121) applies `SCHEMA` + `migrate_legacy` only when
  `world.sqlite` did not exist. The e2e harness seeds auth BEFORE the server starts
  (G6 retargets the seed to `world.sqlite`), so the server would open a file missing the
  `blocks`/`player`/`entries` tables → runtime failure on first block save. Fix (G0):
  make `SCHEMA` fully idempotent (`player_inventory_items` at mod.rs ~68 lacks
  `IF NOT EXISTS` — add it) and ALWAYS apply it on open; keep `migrate_legacy` gated on
  `needs_create` (fresh worlds have no legacy files; real upgrades create world.sqlite
  themselves, so migration still runs).
- **F3 — `getBlockAsInteger`/`getIntegerAsBlock` must move** out of `database.h` before
  deletion (F3 consumers: serverenvironment.cpp ~816/~827; coverage:
  test_mapdatabase.cpp ~205–225). Relocate to `mapblock.{h,cpp}` as free functions (G1);
  move the round-trip assertions into `test_mapblock.cpp` (match that file's existing
  test style).
- **F4 — `bundled` is blocked by `rollback.cpp` (revises plan 13 E3).** Even after this
  cleanup, C++ still links system sqlite3 (`src/server/rollback.cpp` includes
  `sqlite3.h` directly; the driver's seed-auth does too). Switching rusqlite to `bundled`
  now would put two sqlite3 implementations in the server process — exactly the hazard
  the `factory_rust/Cargo.toml` ~15–20 comment warns about. Decision: rusqlite STAYS on
  system sqlite3; `.cargo/config.toml` (`SQLITE3_LIB_DIR` + rpath) STAYS; the
  "one sqlite3 in the process" goal is met in the weaker, coherent sense (all four engine
  storages + rollback share the one system library). `bundled` returns only if/when
  rollback is ported — future work, recorded here.
- **F5 — `map_persistent=false` behavior change.** The `dummy` backend disappears with
  the C++ engines; games setting `map_persistent=false` (subgames.cpp ~419–423) will now
  persist maps. Accepted per "no compat concerns"; the backend-setting writes are removed
  (G4) and the change is recorded in the docs (G7).
- **F6 — Null-storage tolerance.** `DummyGameDef`/`TestGameDef`/benchmarks may construct
  `ServerMap` with `getWorldStorage() == nullptr`. The rewired
  `MapDatabaseAccessor::loadBlock` must return empty on null storage (block then
  regenerates — same as an absent row), and `EmergeManager::initMap`'s
  `assert(holder->dbase)` (emerge.cpp ~162) must be relaxed/removed accordingly.
- **F7 — Verification limits (pre-existing, do not "fix" here).** (a)
  `factuanti_e2e_driver` does not link (see §1) — G6's seed-path change is verified by
  compilation + DDL/schema review only, and `util/test_factuanti_e2e.sh` cannot run.
  (b) The GUI client binary compiles but cannot execute on this headless Nix machine
  (missing X11/GL/bz2/lzma/crypto/brotli libs) — client-side runtime checks stay with
  the user. (c) Full block round-trip at runtime needs a player; without the driver,
  rely on the Rust `world_storage` tests + the in-process Tier-1 fixture under
  `--run-unittests` + code review.

## 4. Target end state

- `src/database/` gone entirely (tracked files + CMake wiring + `USE_*` backend flags).
- One `<world>/world.sqlite` (Rust) for map/players/auth/mod-storage; schema applied
  idempotently on every open. No legacy four-file migration (deleted per the directive
  update above); `factuanti.db` (sim) and `rollback.sqlite` (rollback) remain
  separate, as today.
- No `Database`/`MapDatabase`/`PlayerDatabase`/`AuthDatabase`/`ModStorageDatabase` types,
  no `createDatabase`/`get*Backends`/`open*Database`/`migrate*Database`, no
  `getModStorageDatabase` on `IGameDef`, no backend settings read or written, no
  `--migrate*`/`--recompress` CLI, no client `m_localdb`/`enable_local_map_saving`.
- `AuthEntry` stays in `src/auth_entry.h` (used by `l_auth.cpp`).
- e2e fixture seeds auth through `factory_world_auth_create`; driver `--seed-auth`
  writes `world.sqlite`.
- Docs reflect the single Rust-owned engine store; plan 13 status updated.

## 5. Execution groups (in order; each C++ group ends with a build gate)

Run straight through — one task, no stopping between groups (AGENTS.md). Line anchors are
from §2; trust symbol names. After every group:

```
cmake --build build --target factuantiserver factuanti -j"$(nproc)" 2>&1 | tee /tmp/b.log
grep -iE "warning" /tmp/b.log   # expect ONLY the pre-existing
                                # serverenvironment.cpp rotate_selectionbox null-deref
```

**G0 — Rust: idempotent schema (F2).** In `factory_rust/src/world_storage/mod.rs`:
add `IF NOT EXISTS` to the `player_inventory_items` CREATE; restructure `WorldStorage::open`
to always `execute_batch(SCHEMA)` + set both PRAGMAs, with `migrate_legacy` still gated on
`needs_create`. Add tests: (1) pre-create a DB containing only the `auth`/`user_privileges`
tables (raw rusqlite), open it, assert every table exists and `save_block`/`load_block`
round-trips; (2) opening an existing complete DB twice succeeds. Gate:
`cd factory_rust && cargo fmt && cargo build --all-targets && cargo clippy --all-targets
&& cargo test && cargo audit` — 0 warnings, all tests pass (371 + new).

**G1 — C++ rewire completion (fixes F1, F3, F6; include swaps).**
1. `MapDatabaseAccessor` (servermap.h ~22–33): replace `dbase`/`dbase_ro` with
   `WorldHandle *storage = nullptr` (non-owning, owned by `Server`); keep `mutex` +
   `loadBlock`; update the TODO comment. Rewire `MapDatabaseAccessor::loadBlock`
   (servermap.cpp ~47–53) to the two-pass FFI read — same pattern as
   `ServerMap::loadBlock` (buf 256, grow on `-3`, `ret.assign` on `0`, empty on `-2`/
   error) — with a null-`storage` early return (F6).
2. `ServerMap` ctor: delete the world.mt backend block (~74–93: `conf` read, `backend`
   default + `updateConfigFile`, `createDatabase`, `readonly_backend`); set
   `m_db.storage = gamedef->getWorldStorage();` keep `m_emerge->initMap(&m_db)`,
   `m_savedir`, metrics. Dtor (~164–171): keep `m_emerge->resetMap()`, drop the
   `MutexAutoLock` + `dbase`/`dbase_ro` deletes. (`createDatabase`/`getDatabaseBackends`
   stay for now — still referenced by main.cpp until G3; they become dead code.)
3. `emerge.cpp` ~162: drop/relax `assert(holder->dbase)` (F6). Verify
   `ServerMap::listAllLoadableBlocks` (~581) is already FFI (it should be — rewire it
   here if not).
4. Relocate `getBlockAsInteger`/`getIntegerAsBlock` (database.cpp ~15–28) to
   `mapblock.{h,cpp}` as free functions (verbatim bodies + the packing comment); update
   serverenvironment.cpp ~816/~827 call sites; move the round-trip assertions from
   test_mapdatabase.cpp ~205–225 into test_mapblock.cpp (F3).
5. Fixture auth seeding (factuanti_e2e_fixture.cpp ~283–290): replace
   `m_env->getAuthDatabase()->createAuth(entry)` with `FactoryWorldAuthInput`
   marshalling (name, password `""`, `last_login = -1`, privs as a
   `std::vector<const char*>` + `priv_count`) and
   `factory_world_auth_create(m_server->getWorldStorage(), &input, &out_id)`; swap the
   `database/database.h` include (~11) for `factuanti/factory_world_persistence.h`
   (add if missing; `auth_entry.h` no longer needed here). Confirm the seeding helper
   runs after `m_server` construction (the real `Server` ctor opens the handle).
6. Include swaps: l_auth.cpp ~11 `database/database.h` → `auth_entry.h`; mods.cpp ~9
   drop the include (add `util/string.h` if `StringMap` was only transitively provided)
   and mods.h ~13 drop `class ModStorageDatabase;`.
Gate: build (§5 header). Also `cmake --build build --target factuanti_e2e_driver` —
compilation of the touched TUs must succeed; the link step may still fail with exactly
the pre-existing undefined refs (F7a) — that is acceptable here, not acceptable-new.

**G2 — Client local map cache removal.** Delete: `m_localdb` +
`m_localdb_save_interval` (client.h ~614–615), `initLocalMapSaving` decl (client.h ~481)
+ call (client.cpp ~381) + impl (~910–939), `Stop()` block (~311–315), step block
(~740–744), `clientpackethandler.cpp` ~333–335 (`ServerMap::saveBlock(block,
m_localdb.get())`), the static 3-arg `ServerMap::saveBlock` (servermap.h ~119,
servermap.cpp ~715–737 — its only caller was the line above), client.cpp ~62 comment +
~64 include, client.h ~39 fwd decl, `enable_local_map_saving` (defaultsettings.cpp
~306; sweep doc/ + misc/ for references). Gate: build.

**G3 — Migration CLI removal (main.cpp).** Delete the option registrations (~418–428),
the "Supported database backends" help block incl. `the_list` (~462–476), the dispatch
arm (~1168–1182), fwd decls (~123–124), `migrate_map_database` (~1299–1375),
`recompress_map_database` (~1377–1461), `#include "database/database.h"` (~22). KEEP
`migrate_settings.h` (~14). Gate: build.

**G4 — Vestigial members/factories/settings writes.**
1. `IGameDef::getModStorageDatabase()` (gamedef.h ~58) + fwd decl (~16) — remove; the
   three overrides go with it: server.h ~341, client.h ~389, dummygamedef.h ~55 (+ member
   ~69, include ~14).
2. `Server`: `m_mod_storage_database` (server.h ~834) lifecycle — dtor `endSave`
   (server.cpp ~451–452) + `delete` (~473), open+`beginSave` (~538–539), periodic
   `endSave/beginSave` block + `m_mod_storage_save_timer` (server.cpp ~1162–1167,
   server.h ~838); implementations `openModStorageDatabase` ×2 /
   `getModStorageDatabaseBackends` / `migrateModStorageDatabase` (~4961–5065) + decls
   (server.h ~456–463); database includes (~74–80). Update the world-storage comment
   (~528–531) to past tense ("legacy per-service databases removed").
3. `ServerEnvironment`: `init()` backend selection + warnings + `updateConfigFile`
   writes + `openPlayerDatabase`/`openAuthDatabase` calls (~211–274) — KEEP the world.mt
   read and the blocksize check (~220–226) and the `m_script` receiver block; dtor
   deletes (~314–317); `getAuthDatabase()` (h ~293), `getPlayerDatabaseBackends`/
   `migratePlayersDatabase`/`getAuthDatabaseBackends`/`migrateAuthDatabase` (h ~289–296),
   `openPlayerDatabase`/`openAuthDatabase` decls (h ~309–312), members (h ~434–435),
   implementations (cpp ~1999–2210+), database includes (~33–40).
4. `ServerMap`: `createDatabase` (cpp ~629, h ~106), `getDatabaseBackends` (cpp ~612,
   h ~105), `class MapDatabase;` fwd (h ~16), database includes (cpp ~29–40).
5. `subgames.cpp` ~419–427: remove the `backend`/`player_backend`/`auth_backend`/
   `mod_storage_backend` writes incl. the `map_persistent`→`dummy` branch (F5); keep
   `world_name`/`gameid`/`creative_mode`/`enable_damage`/`blocksize`.
Gate: build.

**G5 — Deletion.** `git rm src/database/database.{h,cpp}
src/database/database-{sqlite3,postgresql,leveldb,redis,dummy,files}.{h,cpp}
src/database/CMakeLists.txt` then `rm -rf src/database` (untracked build cruft:
CMakeFiles/Makefile/cmake_install.cmake are gitignored). src/CMakeLists.txt: remove
`add_subdirectory(database)` (~431), `${database_SRCS}` (~486), the
`USE_POSTGRESQL`/`USE_LEVELDB`/`USE_REDIS` flag blocks (~159–209) and their conditional
target blocks (~796–802, ~878) — read each before deleting; keep `find_package(SQLite3
REQUIRED)` (~218), `SQLITE3_INCLUDE_DIR` (~619), all `${SQLITE3_LIBRARY}` links. Unittests:
delete `test_authdatabase.cpp`, `test_mapdatabase.cpp`, `test_modstoragedatabase.cpp` +
their `unittest/CMakeLists.txt` lines (~7/~24/~29). `remoteplayer.h` ~29: remove
`friend class PlayerDatabaseFiles;` (safe only HERE — database-files.cpp must still
compile until this group). Gate: build server+client; driver target must show ONLY the
pre-existing link errors (F7a).

**G6 — e2e seed path (F2 consumer).** `factuanti_e2e_driver.cpp` `seedAuth` (~3815–3900):
`db_path = opts.world + "/world.sqlite"` (was `auth.sqlite`); keep the raw-sqlite3 DDL —
it already matches the Rust schema exactly (`auth(id,name,password,last_login)` +
`user_privileges(id,privilege)` FK, verified against mod.rs ~73–78); update the comments
(~16–20, ~3820–3822, ~3847) to reference the unified `world.sqlite` + the Rust schema
factory (the server completes any missing tables via G0's always-SCHEMA; `migrate_legacy`
is skipped for pre-created fresh worlds — correct). `util/test_factuanti_e2e.sh` ~76–83:
update the comment (auth.sqlite → world.sqlite). Gate: driver TU compiles (link may still
fail pre-existing); `bash -n util/test_factuanti_e2e.sh`.

**G7 — Docs, sweep, final verification.**
1. Docs: plan 13 status → increments 1a–1d done (committed), increment 2 superseded
   (off-ramp moot), increment 3 executed by this plan; E3 revised per F4. Roadmap §6.1/
   §6.2 → engine world persistence is Rust-owned (`world.sqlite`), C++ Database layer
   removed, divergence permanent + accepted. `factuanti-09-ffi-reference.md` → ensure the
   full `factory_world_*` surface + PODs are documented (complete if the committed edit
   left it stubbed). `doc/world_format.md` → rewrite the persistence section: single
   `world.sqlite` (list the 8 tables), forward migration of legacy four-file worlds, no
   backend selection, `rollback.sqlite`/`factuanti.db` separate; remove the "migrating
   database backends" guidance (~145). Sweep `doc/` for backend/leveldb/redis/postgresql/
   `enable_local_map_saving` references; update or drop.
2. Sweeps (expect ZERO hits unless noted):
   - `grep -rn "MapDatabase\|PlayerDatabase\|AuthDatabase\|ModStorageDatabase\|createDatabase\|DatabaseBackends\|getModStorageDatabase\|getAuthDatabase\|m_localdb\|enable_local_map_saving\|initLocalMapSaving" src/`
   - `grep -rn 'include "database' src/`
   - `grep -rni "database" src/ --include=*.cpp --include=*.h` (rollback's sqlite3 usage
     is fine; innocuous comments only)
   - `grep -n "database\|USE_POSTGRESQL\|USE_LEVELDB\|USE_REDIS" src/CMakeLists.txt CMakeLists.txt`
3. Final gates: cargo suite (G0 commands) + full C++ build (0 new warnings) +
   `bin/factuantiserver --run-unittests` (and `--run-tests` if the flags exist in this
   fork's main.cpp — both do: ~225/~241) compared against the BASELINE captured before
   G1 (record it first; pre-existing failures are noted, not attributed to this cleanup).
4. Server smoke (fresh world): pick a free port;
   `./bin/factuantiserver --gameid factuanti --world "$W" --port <p>` → wait for
   "listening on" → SIGTERM → clean shutdown, no fatal in log; then
   `sqlite3 "$W/world.sqlite" ".tables"` shows all 8 tables (`auth blocks entries player
   player_inventory_items player_inventories player_metadata user_privileges`);
   `ls "$W"` contains NO `map.sqlite`/`players.sqlite`/`auth.sqlite`/`mod_storage.sqlite`;
   `"$W/world.mt"` exists (loadGameConfAndInitWorld still creates it — FreshStart
   detection at server.cpp ~501–507 depends on this) and contains NO `*backend*` keys.
   Clean up `$W`.
5. Leave everything UNCOMMITTED and summarize the diff (AGENTS.md). Commit only on
   explicit user instruction; then: Conventional Commit title ≤120 chars, body ≤5
   sentences/≤450 chars, trailer `Co-authored-by: Qwen4-35B-A3B <noreply@local>`, never
   push. Suggested split if the user wants several: G0 (Rust schema) / G1–G4 (rewire +
   vestigial removal) / G5 (deletion) / G6–G7 (e2e + docs) — or one logical commit for
   the whole removal.

## 6. Risks and notes

- **G1 changes reload behavior** (blocks now load from world.sqlite instead of silently
  regenerating) — that is the F1 fix; full runtime proof needs a player, which needs the
  driver (F7a/F7c). Mitigations: Rust round-trip tests, Tier-1 fixture under
  `--run-unittests`, careful review of the two-pass buffer logic (mirror
  `ServerMap::loadBlock` exactly).
- **Always-SCHEMA on existing DBs** is safe only because every statement is
  `CREATE TABLE IF NOT EXISTS` after the G0 fix — the G0 tests enforce this.
- **Benchmarks/tests with null storage** (F6) now regenerate blocks instead of reading
  map.sqlite — acceptable; note if any benchmark compares against DB-backed baselines.
- **`enable_local_map_saving` feature loss** — default false; accepted (user directive).
- **Existing worlds' world.mt** keep stale `*backend*` keys — ignored by everyone now;
  harmless. New worlds stop writing them (G4).
- **Do not** touch `factuanti.db`/plan-12 code, `rollback.cpp`, `.cargo/config.toml`,
  `Cargo.toml` rusqlite version, or the driver link breakage.
- The `4b126e53f` commit (already on `origin/game/factoti`) lacks the Co-authored-by
  trailer; it is published, so per AGENTS.md it is NOT amended. Future commits include
  the trailer.

## 7. Single-turn feasibility

Mechanical, dependency-ordered work across ~25 files (≈ −4000/+400 lines); every group
is build-gated, so a single turn can run G0→G7 straight through. The only steps that
cannot be runtime-verified in this environment are flagged (F7): driver link/harness,
GUI client, block round-trip with a real player. Everything else has a concrete gate
above.