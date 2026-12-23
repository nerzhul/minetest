# Factuanti — Current Luanti Integration Reference

This document describes integration points that exist now. Use symbol names as the stable
reference; line numbers drift as the fork evolves.

## Build and content registration

- Root `CMakeLists.txt`: project `factuanti`, `BUILD_FACTUANTI_RUST` and Corrosion.
- `src/CMakeLists.txt`: includes `src/factuanti/` and links the Rust core into the server.
- `Server` initialization in `src/server.cpp`: creates `FactoryBridge`, registers Rust nodes and
  items, registers ore definitions, resolves node names, then initializes mapgens.
- `src/factuanti/node_registration.cpp`: converts Rust POD definitions into `ContentFeatures`
  and `ItemDefinition`, and registers mapgen aliases.
- `src/factuanti/ore_registration.cpp`: registers eight `ORE_SCATTER` definitions with the
  existing `OreManager` and computes deterministic purity/metadata helpers.

Registration order matters: ore definitions must be installed before
`NodeDefManager::runNodeResolveCallbacks()` and `EmergeManager::initMapgens()`.

## Runtime hooks

| Concern | Current location and role |
|---|---|
| Time, tick and deltas | `Server::AsyncRunStep()` in `src/server.cpp`: sends time of day, requests a Rust tick, applies deltas and broadcasts milestone messages |
| Node placement/removal | `Server::onMapEditEvent()` in `src/server.cpp`: registers machines, belts, power, fluids, logistics and drill targets |
| Manual digging | `Server::handleCommand_Interact()` in `src/network/serverpackethandler.cpp`: falls back to `factuanti::digFactuantiNode()` when Lua does not handle the dig |
| Formspec opening | Interaction handler in `src/network/serverpackethandler.cpp` and `src/factuanti/formspec_bridge.cpp` |
| Formspec submission | `Server::handleCommand_InventoryFields()` in `src/network/serverpackethandler.cpp` |
| Native inventory edits | `nodemeta:<pos>` formspec lists and `TOSERVER_INVENTORY_ACTION`; no custom drag-and-drop protocol |
| Delta application | `FactoryBridge::pollAndApplyDeltas()` and `applyDelta()` in `src/factuanti/factory_bridge.cpp` |
| Deposit depletion | `FactoryBridge::applyMinerOreDepletion()` in `src/factuanti/factory_bridge.cpp` |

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

`flat` can generate the registered ores. A real emerge acceptance test is still required, and a
richer terrain mapgen remains a separate game-content decision.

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
| Formspecs | `TOCLIENT_SHOW_FORMSPEC`, `TOSERVER_INVENTORY_FIELDS` | Tech tree, recipe book, deposit scanner, blueprints, statistics, victory |
| Chat and commands | `TOCLIENT_CHAT_MESSAGE`, `Server::handleCommand_ChatMessage` | Alerts, countdowns, admin/test commands, `/factuanti_stats` |
| HUD | `TOCLIENT_HUDADD`, `TOCLIENT_HUDRM` | Objective tracker, power warnings, scanner results, production counters |
| Particles | `TOCLIENT_SPAWN_PARTICLE`, `TOCLIENT_ADD_PARTICLESPAWNER`, `TOCLIENT_SPAWN_PARTICLE_BATCH` | Smoke, steam, rocket launch, weather and effect feedback |
| Sounds | `TOCLIENT_PLAY_SOUND` | Machine feedback, alarms and launch sequence |
| Sky and clouds | `TOCLIENT_SET_SKY`, `TOCLIENT_CLOUD_PARAMS` | Weather and per-player environmental presentation |
| Teleportation | `TOCLIENT_MOVE_PLAYER`, `TOCLIENT_MOVE_PLAYER_REL`, `PlayerSAO::setPos` | Remote mission areas within the same map |
| Map updates | Existing block/node packets and `MapEditEvent` | Multiblocks, depletion stages, machine states and rocket node animation |

Custom entity types should not be assumed to work with an unmodified client: they commonly need
client-side definitions. Prefer nodes, formspecs, HUD, chat, particles and sounds for the
current scope.

## Current constraint

Do not add opcodes, change existing packet layouts or require client Lua mods for current
features. `multi-dimensions.md` proposes `TOCLIENT_SET_DIMENSION` plus a client reset and is
therefore outside this constraint. A remote Moon region in the same map, using existing map,
teleport and per-player sky mechanisms, is a possible short-term alternative but is not
implemented.

## Useful verification commands

```bash
cargo test --manifest-path /home/nerzhul/Devel/luanti/factory_rust/Cargo.toml
cmake --build /home/nerzhul/Devel/luanti/build -j$(nproc)
ctest --test-dir /home/nerzhul/Devel/luanti/build --output-on-failure
```

The Rust suite was run during the plan audit: 67/67 tests passed. The C++ commands above require
a configured and built test target; no C++ test result is claimed by this reference.
