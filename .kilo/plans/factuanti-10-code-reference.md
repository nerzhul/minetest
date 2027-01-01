# Factuanti — Luanti Integration Reference

**Status authority:** `factuanti-roadmap.md` §3–§5. This reference needs the E5 synchronization
pass — the debt now covers F10 enforcement (including the 2027-01-01 steel/furnace_mk2 tier
move), F11 (incl. the T6 mk2 furnace), the early-game waves, guidance/ownership hooks, the
2026-12-30 inventory migration (A1–A3) and the sounds registration. Dated claims below
(including staged unlocks, eager miner paths and unfinished formspec validation) are not
current-status authority; inspect the named source symbols directly.

This document describes integration points that exist now. Use symbol names as the stable
reference; line numbers drift as the fork evolves.

Approved future work is planned in `factuanti-roadmap.md` and the detailed guides
`factuanti-11a-implementation-foundation.md`, `factuanti-11b-implementation-content.md` and
`factuanti-11c-implementation-world-systems.md`. Do not treat their proposed hooks or APIs as
current evidence; update this reference when the corresponding implementation lands.

The target is Rust-first. Current Factuanti C++ helpers describe the existing tree, not a mandate
to preserve them. Rust owns game rules; C++ remains only for engine security, native storage and
stock packet adapters. Replace and remove obsolete Factuanti C++ logic with call-site/test updates
and, only when saved IDs or layouts change, a tested migration instead of adding a parallel Rust
path beside it.

## Build and content registration

- Root `CMakeLists.txt`: project `factuanti`, `BUILD_FACTUANTI_RUST` and Corrosion.
- `src/CMakeLists.txt`: includes `src/factuanti/` and links the Rust core into the server.
- `Server` initialization in `src/server.cpp`: creates `FactoryBridge`, registers Rust nodes and
  items, registers ore definitions, resolves node names, then initializes mapgens.
- `src/factuanti/node_registration.cpp`: converts Rust POD definitions into `ContentFeatures`
  and `ItemDefinition`, and registers mapgen aliases.
- `src/factuanti/ore_registration.cpp`: a thin native-storage adapter. The deposit definitions,
  the deterministic purity hash, the raw-item mapping and the conservative manual-dig plan live in
  Rust `factory_rust/src/content/ores.rs` (F07 steps 1–3); C++ registers the Rust definitions with
  the stock `OreManager` (via `factory_register_ore_deposits`), reads/writes the node metadata
  counter and applies the Rust plans. `isOreNodeName`/`computeOrePurity`/`oreNameToRawItemName`
  remain only as thin delegating wrappers.
- `factory_rust/src/content/ores.rs`: the single Rust authority for ore deposit content and rules
  (definitions, purity, raw-item mapping, manual-dig planner). The purity hash is a byte-for-byte
  port of the former C++ algorithm (verified by known-answer vectors); the deposit-table order is
  content ABI (the hash mixes the deposit index).
- `factory_rust/src/content/node_defs.rs`: exact-name classification, placeability, param2
  roles and `registration_info()` (logical roles + the belt-speed / power production / capacity
  content values) for all 37 current nodes. Each player-placeable node also carries its F10
  `unlock_tier` (tier 0–3 by tech era; ore/terrain are mapgen-only and keep 0), staged
  `#[allow(dead_code)]` for placement enforcement and tested against rule U3.
  `factory_node_placeable` is consumed by the native
  placement fallback (`src/factuanti/placement.cpp`); `machineTypeFromNodeName` is a thin wrapper
  over `factory_node_machine_type`; `factory_node_registration_info` is the single dispatch
  authority for `Server::onMapEditEvent` — every role branch (machine/belt/power/fluid/logistics)
  dispatches on the Rust `NodeRegInfoPod` roles instead of C++ `factory_*` group lookups, and
  forwards the Rust exact-name types + content values instead of C++ name substrings / hardcoded
  constants. The swap is behaviour-preserving (`engine_groups_match_registry_roles` locks the two
  node tables together). The residual F01/F05 work is the F04/F08/F09 real-path proofs (the
  map-event path still has no direct unit test).
- `factory_rust/src/content/progression.rs`: the F10 progression rule engine. The milestone
  ceiling table (`unlocks_up_to_tier`) replaces the former per-item unlock lists (which named only
  concentrate ids and would have locked every raw ore); rules U1/U2/U3/M1 are single functions
  (`tech_ceiling`, `item_unlocked`, `node_placeable`, `recipe_items_unlocked`); M5/M6 are inert
  functional sinks (`ReactorPower`/`RocketLaunched` — no placeholder nodes); and `FactorySim`
  exposes the unlock query interface (`tech_ceiling`/`is_item_unlocked`/`is_recipe_unlocked`).
  The node `unlock_tier` mapping and the read-only tech-tree view have landed: `tech_ceiling` and
  `is_milestone_completed` are consumed by `build_tech_tree_formspec`, reachable in-game through
  the F02 generic command transport (`/factuanti_tech`, see `command.rs` + the runtime-hooks table).
  The unlock *enforcement* — `item_unlocked`/`recipe_items_unlocked`/`node_placeable` and the
  `is_item_unlocked`/`is_recipe_unlocked` queries — stays staged `#[allow(dead_code)]` (the
  NodeRegistry pattern) until the F02 typed event forwarding, F06 craft veto and F08 persistence
  wiring refuse locked content before mutation.
- `factory_rust/src/content/crafts.rs`: the authoritative player-craft set (6.5) — 24 shapeless
  crafts (Tier-1 stone bootstrap, gear/wire components, every progression machine). `CraftDef` is
  multi-input (`inputs: Vec<(name, count)>`); `validate_crafts` resolves every name through the F03
  unified item registry, bounds the 3×3 grid (total ≤ 9 per-slot entries), rejects zero counts and
  duplicate outputs, and the tests prove acquisition-graph acyclicity plus that the first assembler
  needs no electronics. `factory_register_crafts` emits the `CraftDefPod`/`CraftInputPod` ABI (Rust
  `types.rs` + the `craft_registration.h` mirror, locked by static_asserts) and
  `src/factuanti/craft_registration.cpp` expands each pair into per-slot recipe entries; counts are
  tunable balance fitted to the grid.
- `factory_rust/src/sim/persistence.rs` + `persistence/` (F08 steps 1–2 + the §4.2–§4.6 codecs,
  staged): the persistence foundation. Step 1 (`persistence.rs`) — bounded little-endian
  `LeWriter`/`LeReader` codecs with typed `PersistenceError`s (no panic, no serde, counts
  prevalidated against the buffer), `sha256`/`sha256_domain` over the pinned `sha2` 0.10 crate, and
  the §4.2 common record framing (`RecordHeader` + `encode_record`/`decode_record`: 128-byte header
  + payload + 32-byte trailer with payload/record hash validation). Step 2
  (`persistence/platform_fs.rs`, `persistence/snapshot_db.rs`) — the platform-fs helper (atomic
  rename + Unix directory fsync) and the SQLite snapshot home (`<world>/factuanti.db`, rusqlite
  against the system SQLite3): `write_snapshot` replaces the current record in ONE transaction —
  validate the current → demote it to the single backup slot (never a corrupt one over a valid
  backup) → insert the new record → mirror the high-waters — under the §4.1 32 MiB cap, with
  `synchronous=FULL` + `journal_mode=DELETE`; the one-time `migrate_from_files` moves the legacy
  `factuanti_sim.dat`/`.bak` pair in as-is (the §6.1 ladder owns validity) and retires the files
  by rename. `persistence/manifest.rs` — the §4.5
  `DurableHashManifest`: canonically sorted `(store_class, key)` entries, bounded decode with
  entry-count prevalidation, and the domain-separated `manifest_hash`. `persistence/journal.rs` —
  the §4.2 journal anchor (the type-2 record payload binding a journal chain to its exact snapshot
  record). `persistence/native_store.rs` — the §4.4 canonical store codecs (`ItemMetadata`,
  `MapBlockStore`, `PlayerStore`) with key-sorted fields and index-sorted slots, count-prevalidated
  bounded decode, and the domain-separated `map_hash`/`player_hash`. `persistence/snapshot_payload.rs`
  — the §4.3 snapshot payload (fixed header + embedded manifest + 8-byte-aligned section directory
  with ordering/alignment/bounds validation). `persistence/journal.rs` also carries the §4.6
  prepared (type 3) and committed (type 4) record payloads. `persistence/sections.rs` — the §4.3
  section codecs for the Rust-owned state: machines (section 1: position/type/state/progress/recipe/
  inventories/miner target), belts + physical logistics in-transit buffers (section 2; logistics
  configuration stays native), power (section 3: per-node battery charge; connectivity and
  production are derived/recomputed), fluid (section 4: fluid type/volume/temperature; node
  type/capacity/rate are native config), progression (section 5: completed milestones + counters;
  the unlock ceiling is derived, never stored), statistics (section 6: cumulative production
  counters — the sole statistics home, empty until F17) and the durable `next_intent_id`
  (section 7). The bounded codec gained `i16` for `BlockPos`.
  The codec tests cover the SHA-256 vectors, codec bounds, record framing/tamper rejection, the
   snapshot slot rotation and the manifest/anchor/store/payload/commit/section round-trips.

  **Landed 2026-12-24 (WP1) — the lifecycle consuming these codecs:**
  `persistence/journal_file.rs` (append-only journal writer: 16 MiB cap, chained fsynced appends,
  tail rules, compaction re-chaining; scanner with framing/chain/pairing validation and
  incomplete/corrupt tail reporting), `persistence/snapshot_file.rs` (full snapshot record
  build/parse, monotonic snapshot IDs), `persistence/rust_delta.rs` (complete per-section
  poststate delta), `persistence/operation_results.rs` (canonical operation results),
  `persistence/native_store.rs` additions (journal `StoreImage` entries + `canonical_store_hash`),
  `persistence/recovery.rs` (the §6.1 decision engine — `plan_recovery` is a pure function over
  file images + a live-store probe; every table row tested in `recovery/tests.rs`),
  `persistence/migrate.rs` (typed migration chain + synthetic v1→v2 vectors) and
  `persistence/manager.rs` (`PersistenceManager`: recovery execution with the one-time file →
  `factuanti.db` migration, snapshot save through the database, batch prepare/commit, 60 s /
  8 MiB checkpoint with compaction, 80 MiB retention accounting (database + journal sizes),
  read-only mode). `FactorySim` gained `capture_persistence_sections`/`restore_persistence_sections` and the
  durable `next_intent_id`. The guarded FFI surface (`ffi.rs`: `factory_persistence_*`,
  `factory_batch_prepare/commit_locked`, `factory_batch_verify_preimages_locked`,
  `factory_write_transaction_begin/end`, `factory_prepared_apply/verify_store`,
  `factory_canonical_store_hash`, `factory_inventory_edit_veto_locked`,
  `factory_item_id_from_name`) is mirrored in `src/factuanti/factory_persistence.h` +
  `factory_bridge.h`; the C++ `NativePersistenceAdapter` (`src/factuanti/persistence.cpp/h`)
  captures canonical map-block stores, applies field-scoped postimages, performs grouped
  `ServerMap::saveBlock` saves and verifies readback hashes. The F04 drained-batch live path is
  landed: `SimWriteTransaction` (RAII, owner-thread guard) wraps `runDrainedBatch`
  (prepare → commit-time CAS revalidation → field-scoped apply → grouped save → readback → sole
  commit), and `Server::AsyncRunStep` drains the hint-only recipe-worker cycle positions
  (`FactoryBridge::drainCyclePositions`) into it under the same `EnvAutoLock`; miners keep the
  eager `applyCycleComplete` path until WP4. `server.cpp` also wires startup recovery
  (`world.mt`-based origin evidence) and the step-loop checkpoint. `src/test/
  test_factuanti_e2e.cpp` hosts the F09 Tier-1 scenario matrix. The Rust suite stands at 305
  tests; a live dedicated-server run proved fresh start → 60 s checkpoint → restart-load.

Registration order matters: ore definitions must be installed before
`NodeDefManager::runNodeResolveCallbacks()` and `EmergeManager::initMapgens()`.

## Runtime hooks

| Concern | Current location and role |
|---|---|
| Time, tick and deltas | `Server::AsyncRunStep()` in `src/server.cpp`: sends time of day, requests a Rust tick, applies deltas and broadcasts milestone messages |
| Simulation map edits | `Server::onMapEditEvent()` in `src/server.cpp`: registers machines, belts, power, fluids, logistics and drill targets. Every role branch dispatches on the Rust `factory_node_registration_info` roles + content values and forwards them (F01 step 6 / F05 typed dispatch); the C++ `factory_*` group lookups are gone, the forwarding calls are unchanged, and `engine_groups_match_registry_roles` locks the dispatch to the registry. |
| Player node placement | `INTERACT_PLACE` in `src/network/serverpackethandler.cpp`: Lua `item_OnPlace` first, then the native fallback `factuanti::tryNativeNodePlacement` (`src/factuanti/placement.cpp`) places C++-registered Factuanti nodes with engine-equivalent rules, consumes one item and fixes prediction honestly. Real packet-handler tests, batch/CAS and idempotent-registration proof remain (F01/F04/F08). |
| Manual digging | `Server::handleCommand_Interact()` in `src/network/serverpackethandler.cpp`: falls back to `factuanti::digFactuantiNode()` when Lua does not handle the dig |
| Formspec opening | Interaction handler in `src/network/serverpackethandler.cpp` and `src/factuanti/formspec_bridge.cpp` |
| Formspec submission | `Server::handleCommand_InventoryFields()` in `src/network/serverpackethandler.cpp`: checks the last shown form name, but still needs distance/privilege revalidation |
| Native inventory edits | `nodemeta:<pos>` formspec lists and `TOSERVER_INVENTORY_ACTION`; no custom drag-and-drop protocol |
| Factuanti commands | `Server::handleChat()` in `src/server.cpp`: intercepts `/factuanti_tech` (read-only progression view, every-player) and the `/giveme` dev command. The tech command dispatches through `FactoryBridge::dispatchCommand` → `factory_dispatch_command` to the Rust `command.rs` feature-handler registry and shows the returned read-only formspec via the stock `TOCLIENT_SHOW_FORMSPEC` path (F02 generic transport / F10 step 7). Feature owners register handlers in `command.rs`; F02 owns no game rules. |
| Delta application | `FactoryBridge::pollAndApplyDeltas()` and `applyDelta()` in `src/factuanti/factory_bridge.cpp`; recipe-cycle completions are collected as drained-batch hints (`drainCyclePositions`) and run by `Server::AsyncRunStep` through `NativePersistenceAdapter::runDrainedBatch` (one durable adapter transaction per batch, inside one `SimWriteTransaction`); miners keep the eager `applyCycleComplete` path until WP4 |
| Deposit depletion | `FactoryBridge::applyMinerOreDepletion()` in `src/factuanti/factory_bridge.cpp` |

Factuanti formspecs currently omit `formspec_version[...]`; clients therefore parse them as
version 1. Modern elements require an explicit version clamped to the version announced by the
client. Only the most recently shown formspec can be submitted through the existing engine
state check.

## Existing native systems to reuse

### Crafting

- `src/craftdef.h`: `CraftDefinition`, `CraftInput`, `CraftOutput` and
  `IWritableCraftDefManager::registerCraft`.
- `Server::UpdateCrafting()` in `src/server.cpp`: sends crafting information through the normal
  inventory path.
- `src/inventorymanager.cpp`: resolves craft results through `getCraftResult`.

Native crafts can therefore be registered from Rust through a C++ bridge without Lua and
without changing the stock crafting UI.

### Mapgen

- `factory_rust/src/content/ores.rs`: ore deposit definitions and deterministic purity (Rust
  authority); `src/factuanti/ore_registration.cpp` registers them with the stock `OreManager`
  through `factory_register_ore_deposits`.
- `src/mapgen/mapgen.cpp`: default `mg_flags` includes `MG_ORES`.
- `src/mapgen/mapgen_flat.cpp`: calls `m_emerge->oremgr->placeAllOres(...)` when `MG_ORES` is
  enabled.
- `src/mapgen/mg_ore.cpp`: deterministic `OreScatter::generate` using the block seed.

`flat` can generate the registered ores and remains the deterministic test mapgen. A real
emerge acceptance test is still required. F15 owns the approved richer Rust biome/terrain
definitions and limestone strata, with only stock-engine registration adapters in C++; F20
extends the same path for oil fields. Existing-world regeneration behavior is tested explicitly.

### Metadata and inventories

- `src/factuanti/machine_inventory.cpp`: creates node metadata and `input`/`output` lists.
- `src/inventory.h` and `src/itemstackmetadata.cpp`: native item stacks support metadata and
  serialization.
- The current Factuanti inventory bridge reads only item name and count; custom item metadata
  is not yet preserved through every Rust/FFI/belt path.

## Stock-client presentation mechanisms

These mechanisms already exist in the engine and require no protocol or client fork:

| Mechanism | Existing engine surface | Potential use |
|---|---|---|
| Formspecs | `TOCLIENT_SHOW_FORMSPEC`, `TOSERVER_INVENTORY_FIELDS` | Tech tree, recipe book, deposit information/scanner, logistics configuration, statistics, reactor and victory |
| Chat and commands | `TOCLIENT_CHAT_MESSAGE`, `Server::handleCommand_ChatMessage` | Alerts, countdowns, admin/test commands, `/factuanti_stats` |
| HUD | `TOCLIENT_HUDADD`, `TOCLIENT_HUDRM` | Objective tracker, power warnings, scanner results/waypoints, production counters |
| Particles | `TOCLIENT_SPAWN_PARTICLE`, `TOCLIENT_ADD_PARTICLESPAWNER`, `TOCLIENT_SPAWN_PARTICLE_BATCH` | Smoke, steam, rocket launch, weather and effect feedback; enforce server-side LOD/budgets |
| Sounds | `TOCLIENT_PLAY_SOUND` | Machine feedback, alarms and launch sequence |
| Sky and clouds | `TOCLIENT_SET_SKY`, `TOCLIENT_CLOUD_PARAMS` | Weather and per-player environmental presentation |
| Player physics | `AO_CMD_SET_PHYSICS_OVERRIDE` in `PlayerSAO::generateUpdatePhysicsOverrideCommand()` | Per-player gravity and movement for a remote Moon region |
| Teleportation | `TOCLIENT_MOVE_PLAYER`, `TOCLIENT_MOVE_PLAYER_REL`, `PlayerSAO::setPos` | Remote mission areas within the same map |
| Map updates | Existing block/node packets and `MapEditEvent` | Multiblocks, depletion stages, machine states and rocket node animation |

Custom entity types should not be assumed to work with an unmodified client: they commonly need
client-side definitions. Prefer nodes, formspecs, HUD, chat, particles and sounds for the
current scope.

## Current constraint

Do not add opcodes, change existing packet layouts or require client Lua mods for current
features. `multi-dimensions.md` proposes `TOCLIENT_SET_DIMENSION` plus a client reset and is
therefore outside this constraint. The approved v1 rocket ending is a server-authoritative
launch plus victory formspec; no remote Moon region, custom entity or per-player physics
override is required. Circuit-signal networks, blueprints, robots and trains are likewise
outside the approved pack.

## Useful verification commands

```bash
cargo test --manifest-path /home/nerzhul/Devel/luanti/factory_rust/Cargo.toml
cmake --build /home/nerzhul/Devel/luanti/build -j$(nproc)
env -u LD_LIBRARY_PATH -u LD_PRELOAD /home/nerzhul/Devel/luanti/bin/factuantiserver --run-tests "[factuanti]"
```

The Rust suite was run during the 2026-12-24 audit: 193/193 tests passed. The C++ command above
last passed (before the three newest test cases were added): 30 test cases and 368 assertions; the
suite now has 36 cases (3 unexecuted, no prebuilt binary). Removing the session's incompatible loader variables was
necessary in this environment. These tests do not constitute stock-client, full packet-handler,
journal-recovery, scale or soak acceptance.
