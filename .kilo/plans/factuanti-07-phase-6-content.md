# Phase 6 — Remaining Content and Survival Integration

**Status:** IN PROGRESS  
**Scope:** only work that is missing or not functional through the real server/client path.
Implemented registries, recipe examples and simulation code are intentionally not repeated here.

**Implementation authority:** the approved F01–F25 roadmap and its detailed guides supersede
the options in this older phase document. See `factuanti-11-approved-roadmap.md`,
`factuanti-11a-implementation-foundation.md` (F01–F09),
`factuanti-11b-implementation-content.md` (F10–F19) and
`factuanti-11c-implementation-world-systems.md` (F20–F25). The sections below retain the
phase-level acceptance criteria; the guides own the exact ABI, transaction and test steps.
Concurrent working-tree changes are marked present-to-verify, not assumed complete.

## P0 — Integration blockers

### 6.1 Native node placement

Node items set `node_placement_prediction`, but `INTERACT_PLACE` only calls Lua
`ScriptApiItem::item_OnPlace`. C++-registered nodes have no Lua `on_place` callback while Lua
is idle, so the client predicts a placement that the server reverts.

The Rust foundation now exists: `content/node_defs.rs` classifies all 37 current nodes by exact
name and its three direct tests pass in the 71/71 Rust suite. `factory_node_placeable()` and
`factory_node_machine_type()` are exposed in `ffi.rs`, but no C++ caller consumes them and the
old C++ classification remains active. Reuse this registry; do not recreate it. The native
placement adapter, prediction handling and real-path tests below remain missing.

Required outcome:

- Add a native fallback when Lua does not handle placement: validate distance, privileges,
  protection, the pointed position, target replaceability and the wielded node item.
- Consume exactly one item and use `addNodeWithEvent` so the existing simulation hooks fire.
- Correct client prediction on every rejection path.
- Test real `INTERACT_PLACE` requests for a belt, drill and boiler, including stack decrement
  and exactly-once machine registration.

References: `src/network/serverpackethandler.cpp` (`INTERACT_PLACE`),
`src/script/cpp_api/s_item.cpp` (`item_OnPlace`), `src/factuanti/node_registration.cpp`,
`factory_rust/src/content/node_defs.rs`, `factory_rust/src/ffi.rs` (existing but unwired
classification foundation); detailed steps: F01 in guide 11a.

### 6.2 Sparse item ID mapping

The dirty working tree contains an additive `ItemRegistry::id_space()` and
`factory_item_id_space()`; `FactoryBridge::buildItemMaps()` iterates that ID space, while
`factory_item_count()` deliberately remains the registry entry count. The executed C++ suite
verified round-trips for oil/rocket IDs 90/91/100/104 and raw/gangue IDs 201/259/260. This proves
the representative `FactoryBridge` mappings, not the complete real-server path. F03 additionally
owns the unified registry for node-backed items, sorted dropdown mapping and one stack-limit source.

Remaining required outcome:

- Extend the executed checks to every remaining node-backed ID. Retain the additive API as a
  transitional adapter or supersede it through F03's unified Rust registry; remove obsolete C++
  mapping in the same change and never run two mapping authorities.
- Verify drill targeting, formspec inventory sync and `applyCycleComplete`/the authoritative
  cycle-commit path with raw ore and gangue, including IDs 201/259/260, through the real server
  adapter path.

References: `factory_rust/src/ffi.rs` (`factory_item_count`, `factory_item_id_space`),
`src/factuanti/factory_bridge.cpp` (`buildItemMaps`), `factory_rust/src/content/items.rs`;
detailed steps: roadmap F03/F04 in guide 11a.

### 6.3 Boiler placement

The boiler simulation and raw-coal fuel table exist. The dirty working tree already sets
`group_factory_machine = 1` while retaining `group_factory_fluid = 1`; this dual registration
is **present-to-verify**. The real `MEET_ADDNODE` path must still be proven to create exactly
one machine and exactly one fluid node, with idempotent metadata creation.

Required outcome:

- Keep the boiler on the normal machine placement path without duplicate machine/fluid
  registration or duplicate inventory lists.
- Add an integration test that places the node through the C++ hook, inserts raw coal, boils
  water and powers a consumer through the turbine.
- Keep the direct Rust tests, but do not use them as evidence that the in-game path works.

Reference: `factory_rust/src/nodes.rs` (`factuanti:boiler`), `src/server.cpp`
(`onMapEditEvent`); detailed steps: roadmap F05 in guide 11a.

### 6.4 Remove the free-power progression bypass

`generator_coal` currently produces 100 EU/tick without consuming fuel. The approved F05 design
keeps it as a fueled Tier-1 power bridge: its power node starts at zero, fuel is consumed through
the native inventory/sync path and EU is counted only when actually produced. F10 gates its
craft/placement behind coal discovery; F05 does not create a second progression system.

Add tests proving that an unfueled generator produces zero EU, cannot unlock the electrification
milestone and cannot accrue production counters, while a fueled generator works through the real
hook. Detailed constants and steps: F05 in guide 11a.

## P1 — Survival acquisition and progression

### 6.5 Native crafting

Register crafts from Rust through the existing C++ `CraftDefManager`; this uses the stock
crafting inventory and protocol and does not require Lua or client changes.

Required content:

- Starting tools and basic machines needed to leave Tier 0.
- Every machine required by the intended progression, including boiler, purifier, mixer,
  refinery and enricher.
- Battery and wind turbine recipes and their explicit node/item registry entries; F25 later
  assigns wind to `PowerNodeType::Wind = 5` without changing the survival craft path.
- Clear output items for node-backed machines through F03's unified registry, avoiding duplicate
  C++ item registration.

Acceptance: a new survival player can reach steam EU without `/give`, creative inventory or
manual FFI calls.

References: `src/craftdef.h`, `src/server.cpp:3495`, `src/inventorymanager.cpp:1020`.

### 6.6 Enforce progression

Milestones currently broadcast chat messages, but item tiers and unlock lists are not consumed.

Required outcome:

- Gate craft availability, machine placement and recipe selection on completed milestones.
- Filter the formspec recipe list with the same server-side rule; never rely only on hiding UI.
- Evaluate milestones in a defined order and add a test where a later condition is satisfied
  before an earlier one.
- Keep nuclear and Moon milestones unreachable until their real Phase 6c nodes exist; do not
  add placeholder nodes solely to make the counters fire.

References: `factory_rust/src/content/progression.rs`,
`factory_rust/src/sim/mod.rs` (`set_machine_recipe`, `check_milestones`),
`factory_rust/src/ui/formspec.rs`.

## P1 — Incomplete production chains

The approved design is fixed; implement it in the linked feature guide rather than choosing a
new alternative in this phase document.

| Chain | Approved remaining work | Owner |
|---|---|---|
| Concrete | Use stone or gangue aggregate and consume water through the type-safe fluid network; the aggregate-less legacy recipe is replaced. | F11 (11b), F21 (11c) |
| Steel | Require iron ingots plus coal as real separate inputs. | F11 (11b) |
| Solar panel | Require glass, silver and copper within the fixed four-input FFI boundary. | F11 (11b) |
| General recipes | Generalize the Rust representation to vectors. A four-input/four-output FFI payload is only transitional while an adapter requires it, with fluids separate; remove that obsolete boundary with the replaced C++ path. No network protocol change. | F11 (11b) |
| Oil | Generate a native oil-field biome with finite oil lakes, source-aware pumping and a refinery/fuel path. | F20/F21 (11c) |
| Nuclear | Consume nuclear fuel and produce depleted uranium in the real reactor; invalid structures shut down immediately without EU. | F18 (11b) |
| Rocket parts | Align costs with the documented multi-ingredient recipes, then use barrel fuel and the server-authoritative assembly/launch state machine. | F11/F19 (11b) |

## P2 — Balance and presentation decisions

- Purified `*_ore` display names use the concentrate naming scheme consistently; raw grades
  remain distinct raw items.
- Wind uses the global server weather state and `PowerNodeType::Wind = 5`; no per-node
  `weather_factor` is stored. Solar keeps the existing day/night interface with the documented
  weather multiplier.
- The 100 EU/tick charge/discharge limit is applied **per battery node**, with explicit limits
  and tests; it is not a single per-network allowance.
- Recheck solar output against the final day/night and weather curve in F14/F25.
- Every referenced texture must exist and every obtainable item must have a usable display
  name. The gangue PNG is present in the dirty working tree and must be validated, not reported
  as missing.

## Exit criteria for the remaining Phase 6 work

- [x] Representative high and sparse IDs 90/91/100/104/201/259/260 round-trip through Rust and
      C++ without truncation in the executed tests.
- [ ] Every unified node-backed ID and the drill/formspec/cycle-commit paths use the same mapping
      through the real server adapter.
- [ ] Server-confirmed placement consumes exactly one item and never leaves a reverted prediction.
- [ ] A stock-client survival player can mine, craft, place a drill and purifier, fuel a boiler
      and power a machine without admin items.
- [ ] The real placement hook registers the boiler exactly once and coal is consumed in game.
- [ ] Every required machine has a survival acquisition path.
- [ ] Locked crafts, placements and recipes are rejected server-side, not merely hidden.
- [ ] The coal generator cannot bypass fuel or milestone progression.
- [ ] Concrete works with the documented aggregate and fluid rules.
- [ ] Oil and nuclear milestones reference only content that exists and is obtainable.
- [ ] Rust tests and C++ integration tests covering these paths pass.
