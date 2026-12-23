# Factuanti — Current Luanti Integration Reference

This document describes integration points that exist now. Use symbol names as the stable
reference; line numbers drift as the fork evolves.

Approved future work is planned in `factuanti-11-approved-roadmap.md` and the detailed guides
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
- `src/factuanti/ore_registration.cpp`: registers eight `ORE_SCATTER` definitions with the
  existing `OreManager` and computes deterministic purity/metadata helpers.
- `factory_rust/src/content/node_defs.rs`: exact-name classification, placeability and param2
  roles for all 37 current nodes. Its three direct tests pass, but no runtime C++ path consumes
  the registry or its two new FFI queries yet.

Registration order matters: ore definitions must be installed before
`NodeDefManager::runNodeResolveCallbacks()` and `EmergeManager::initMapgens()`.

## Runtime hooks

| Concern | Current location and role |
|---|---|
| Time, tick and deltas | `Server::AsyncRunStep()` in `src/server.cpp`: sends time of day, requests a Rust tick, applies deltas and broadcasts milestone messages |
| Simulation map edits | `Server::onMapEditEvent()` in `src/server.cpp`: registers machines, belts, power, fluids, logistics and drill targets |
| Player node placement | `INTERACT_PLACE` in `src/network/serverpackethandler.cpp`: currently calls only Lua `item_OnPlace`; the native fallback is a P0 blocker. Rust exact-name classification and two FFI queries exist but are not consumed |
| Manual digging | `Server::handleCommand_Interact()` in `src/network/serverpackethandler.cpp`: falls back to `factuanti::digFactuantiNode()` when Lua does not handle the dig |
| Formspec opening | Interaction handler in `src/network/serverpackethandler.cpp` and `src/factuanti/formspec_bridge.cpp` |
| Formspec submission | `Server::handleCommand_InventoryFields()` in `src/network/serverpackethandler.cpp`: checks the last shown form name, but still needs distance/privilege revalidation |
| Native inventory edits | `nodemeta:<pos>` formspec lists and `TOSERVER_INVENTORY_ACTION`; no custom drag-and-drop protocol |
| Delta application | `FactoryBridge::pollAndApplyDeltas()` and `applyDelta()` in `src/factuanti/factory_bridge.cpp` |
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

- `src/factuanti/ore_registration.cpp`: ore definitions and deterministic purity.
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

The Rust suite was run during the plan audit: 71/71 tests passed. The C++ command above passed:
26 test cases and 313 assertions. Removing the session's incompatible loader variables was
necessary in this environment. These tests do not constitute stock-client, full packet-handler,
journal-recovery, scale or soak acceptance.
