# Phase 6 — Remaining Content and Survival Integration

**Status:** IN PROGRESS  
**Scope:** only work that is missing or not functional through the real server/client path.
Implemented registries, recipe examples and simulation code are intentionally not repeated here.

## P0 — Integration blockers

### 6.1 Sparse item ID mapping

`factory_item_count()` currently returns the number of registry entries, but item IDs are
sparse up to 260. The C++ map builder iterates `0..count`, so high IDs are missing.

Required outcome:

- Expose the actual ID space or an explicit ID list to C++.
- Round-trip at least `raw_coal_normal = 201`, `raw_uranium_ore_pure = 259`,
  `gangue = 260`, oil and rocket part IDs in C++ tests.
- Verify drill targeting, formspec inventory sync and `applyCycleComplete` with raw ore and
  gangue through the real bridge.

References: `factory_rust/src/ffi.rs:802`, `src/factuanti/factory_bridge.cpp:77`,
`factory_rust/src/content/items.rs`.

### 6.2 Boiler placement

The boiler simulation and raw-coal fuel table exist, but the node has
`group_factory_machine = 0`. The real `MEET_ADDNODE` hook therefore never creates the
`Machine` used by `tick_boilers()`.

Required outcome:

- Register the boiler through the normal machine placement path without registering it twice
  as a fluid node.
- Add an integration test that places the node through the C++ hook, inserts raw coal, boils
  water and powers a consumer through the turbine.
- Keep the direct Rust tests, but do not use them as evidence that the in-game path works.

Reference: `factory_rust/src/nodes.rs:514-542`, `src/server.cpp:1516-1542`.

### 6.3 Remove the free-power progression bypass

`generator_coal` currently produces 100 EU/tick without consuming fuel. Either implement its
fuel inventory and consumption or remove it from survival progression. Add a test proving that
an unfueled generator cannot unlock the electrification milestone.

## P1 — Survival acquisition and progression

### 6.4 Native crafting

Register crafts from Rust through the existing C++ `CraftDefManager`; this uses the stock
crafting inventory and protocol and does not require Lua or client changes.

Required content:

- Starting tools and basic machines needed to leave Tier 0.
- Every machine required by the intended progression, including boiler, purifier, mixer,
  refinery and enricher.
- Battery and wind turbine recipes; add a wind turbine registry entry if needed by UI or
  simulation.
- Clear output items for node-backed machines, avoiding duplicate item registration.

Acceptance: a new survival player can reach steam EU without `/give`, creative inventory or
manual FFI calls.

References: `src/craftdef.h`, `src/server.cpp:3495`, `src/inventorymanager.cpp:1020`.

### 6.5 Enforce progression

Milestones currently broadcast chat messages, but item tiers and unlock lists are not consumed.

Required outcome:

- Gate craft availability, machine placement and recipe selection on completed milestones.
- Filter the formspec recipe list with the same server-side rule; never rely only on hiding UI.
- Evaluate milestones in a defined order and add a test where a later condition is satisfied
  before an earlier one.
- Keep nuclear and Moon milestones unreachable until their real Phase 6c nodes exist; do not
  add placeholder nodes solely to make the counters fire.

References: `factory_rust/src/content/progression.rs`,
`factory_rust/src/sim/mod.rs:216-232,673-710`, `factory_rust/src/ui/formspec.rs`.

## P1 — Incomplete production chains

| Chain | Remaining work |
|---|---|
| Concrete | Add the stone-aggregate alternative. The current legacy `cement -> concrete` recipe needs no aggregate. Decide and implement water consumption through the fluid network, or explicitly revise the recipe design. |
| Steel | The current recipe consumes iron ingots only despite the intended iron + coal design. Use real multi-input requirements or update the design explicitly. |
| Solar panel | The current recipe consumes glass only. Support the intended glass + silver + copper recipe, which exceeds the current two-input bound, or decompose it deliberately. |
| General recipes | Decide whether bounded 2x2 recipes are sufficient. If not, generalize the internal representation and delta batching without changing the client protocol. |
| Oil | `crude_oil_barrel` has no legitimate source. Add an oil deposit and extraction path, or mark the refinery/rocket-fuel chain unavailable until that content exists. |
| Nuclear | `nuclear_fuel` has no consumer and `depleted_uranium` has no producer. Implement these with the Phase 6c reactor rather than treating the current fuel-rod recipe as a complete chain. |
| Rocket parts | Several recipes use one input despite multi-ingredient design comments. Align recipes with the intended costs before Phase 6c balancing. |

## P2 — Balance and presentation decisions

- Rename purified `*_ore` display names to concentrates, or revise the naming scheme consistently.
- Decide whether wind remains fixed at 40 EU/tick or gains server-side altitude/weather
  variability. Document the choice and test it.
- Decide whether the 100 EU/tick battery limit is per battery or per network; current code
  applies it per network.
- Recheck solar output against the intended daily average after the day/night curve is final.
- Ensure every referenced texture exists and every obtainable item has a usable display name.

## Exit criteria for the remaining Phase 6 work

- [ ] High and sparse item IDs round-trip through Rust and C++ without truncation.
- [ ] A stock-client survival player can mine, craft, place a drill and purifier, fuel a boiler
      and power a machine without admin items.
- [ ] The real placement hook registers the boiler exactly once and coal is consumed in game.
- [ ] Every required machine has a survival acquisition path.
- [ ] Locked crafts, placements and recipes are rejected server-side, not merely hidden.
- [ ] The coal generator cannot bypass fuel or milestone progression.
- [ ] Concrete works with the documented aggregate and fluid rules.
- [ ] Oil and nuclear milestones reference only content that exists and is obtainable.
- [ ] Rust tests and C++ integration tests covering these paths pass.
