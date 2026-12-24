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

## Landed since the last audit (do not redo)

These phase items are implemented and covered by the executed suites (Rust now 193; C++ 36
`[factuanti]` cases, of which 3 are unexecuted — last recorded run 30 cases/368 assertions). They are kept here only as acceptance evidence, not as
remaining work:

- **6.1 Native node placement (F01 core).** `src/factuanti/placement.cpp` is the native
  `INTERACT_PLACE` fallback: engine-equivalent `buildable_to`/`under`/`above` resolution,
  protection check, client-formula `param2`, placement through `addNodeWithEvent` (simulation
  hooks fire), exactly-one-item consumption on success, and honest prediction from readback.
  It consumes the Rust `factory_node_placeable` exact-name registry. Unit tests cover the
  `param2` formula and the buildable-target resolution. Remaining F01 guide work (real
  packet-handler tests, batch/CAS/journal integration, idempotent registration proof) is owned
  by F01/F04/F08, not by this phase.
- **6.2 Unified item registry (F03 core).** Node-backed items are derived from the Rust node
  defs with `stack_max` and explicit `item_ref`; `get_item_definitions` emits plain items only,
  so node and item registration are disjoint and no `ItemDefinition` is registered twice. The
  additive `factory_item_id_space()`/`buildItemMaps()` sparse mapping is retained.
- **6.4 Coal-generator fuel (F05/6.4).** The free-power bypass is removed: the coal generator
  is a fuel-driven dynamic power node that starts at zero. Rust tests prove an unfueled
  generator produces no EU, accrues no production counter and cannot fire the Electrification
  milestone, while a fueled one reaches it exactly once.
- **6.5 Tier-1 crafting bootstrap (F06 partial).** `content/crafts.rs` + `craft_registration.cpp`
  register the validated stone bootstrap (furnace, chest, generator, purifier) through the stock
  `CraftDefManager` before `initHashes`.

## P0 — Integration blockers (remaining)

### 6.2 Sparse item ID mapping — real-path verification

The unified registry and the additive ID-space mapping are in place and representative
high/sparse-ID round-trips pass. Remaining:

- Extend the executed checks to **every** remaining node-backed ID and prove each actual
  `ItemDefinition.stack_max` equals `factory_item_stack_max(id)` for every registered entry,
  not a sample (F03 done criteria).
- Verify drill targeting, formspec inventory sync and the authoritative cycle-commit path
  (`applyCycleComplete`) with raw ore and gangue, including IDs 201/259/260, through the real
  server adapter path — not only direct Rust/FFI calls.

References: `factory_rust/src/ffi.rs`, `src/factuanti/factory_bridge.cpp` (`buildItemMaps`),
`factory_rust/src/content/items.rs`; detailed steps: roadmap F03/F04 in guide 11a.

### 6.3 Boiler placement — real-path proof

The boiler dual classification (machine **and** fluid node) is encoded and unit-tested in the
Rust `NodeRegistry`. Remaining: prove through the real `MEET_ADDNODE` path that exactly one
machine and exactly one fluid node are created, with idempotent metadata creation and working
coal consumption (place the node through the C++ hook, insert raw coal, boil water, power a
consumer through the turbine). Direct Rust tests are not evidence that the in-game path works.
Detailed steps: roadmap F05 in guide 11a.

## P1 — Survival acquisition and progression (remaining)

### 6.5 Native crafting — complete the survival set

**Craft set: LANDED (registered, not yet unlock-gated).** `content/crafts.rs` now owns the full
player-craft set — 24 shapeless crafts: the Tier-1 stone bootstrap (furnace_mk1, chest,
generator_coal, purifier_mk1), the component hand-crafts (gear, wire), and every progression
machine (miner_mk1/drill, belt_mk1, boiler, pump, pipe, steam_turbine, power_pole, tank,
electric_furnace, assembler_mk1, mixer, battery, wind_turbine, sorter, merger, splitter,
refinery, enricher). `CraftDef` is multi-input (`inputs: Vec<(name, count)>`); the
`CraftDefPod`/`CraftInputPod` ABI (Rust `types.rs` + the `craft_registration.h` mirror, locked by
`craft_pod_layout` and the C++ static_asserts) carries an input array, and the C++ adapter expands
each pair into per-slot recipe entries (Luanti shapeless matches per slot; the total must be ≤ 9 =
the 3×3 grid). `validate_crafts` resolves every name through the F03 unified item registry, bounds
the grid, rejects zero counts and duplicate outputs, and the acquisition-graph tests prove no
player-craft cycle and that the first assembler requires no electronics (circuit_board/processor
are assembler *machine* outputs per F11). Counts are tunable balance (F06 non-goal: final
balance); several guide-era counts were fitted to the 9-slot grid.

Remaining: the real craft action's typed Rust veto before `a->apply` (F02/F06 — the crafts are
registered but **not** unlock-gated yet), `SURVIVAL.md`, and machine-internal recipe-chain
completion (F11). `solar_panel` is obtained via the assembler machine recipe (F11), not a player
craft.

References: `factory_rust/src/content/crafts.rs`, `src/factuanti/craft_registration.cpp`,
`factory_rust/src/types.rs` (`CraftDefPod`/`CraftInputPod`); detailed steps: roadmap F06/F11 in
guide 11a/11b.

### 6.6 Enforce progression

**F10 Rust rule engine + data model: LANDED (staged, tested).** `content/progression.rs` owns
the tier-ceiling rule engine — `tech_ceiling` (max `unlocks_up_to_tier` over completed
milestones; order-independent per rule M1), `item_unlocked` (U1), `recipe_items_unlocked` (U2),
`node_placeable` (U3). The dead per-item `MilestoneUnlocks.items` list is replaced by a single
`unlocks_up_to_tier` ceiling (M0=1, M1=2, M2=2, M3=3, M4=3, M5=4, M6=4); M5/M6 use inert
functional sinks (F18/F19 fire them from committed results) instead of placeholder nodes.
`FactorySim` exposes `tech_ceiling` / `is_item_unlocked` / `is_recipe_unlocked`. Tested (ceiling
max + order independence, U1/U2/U3 tier boundaries, fresh-world lock, milestone-driven rise);
the rule engine and query methods are transitional `#[allow(dead_code)]` until the adapter wires
them.

**Node `unlock_tier` mapping: LANDED (staged, tested).** Every player-placeable node now carries
an `unlock_tier` (F10 rule U3): tier 0 = passive basics (chest, belt_mk1, power_pole); tier 1 =
steam/iron era (generator_coal, steam_turbine, furnace_mk1, purifier_mk1, miner_mk1, boiler, pump,
pipe, tank); tier 2 = electricity/solar/construction (solar_panel, wind_turbine, battery,
electric_furnace, assembler_mk1, mixer, sorter, merger, splitter); tier 3 = oil/nuclear
(refinery, enricher). Ore deposits and terrain are mapgen-placed and keep tier 0 (U3 never gates
them). The guide anchors are honored (turbine=1, solar/wind/battery=2, reactor=3 when F18 lands);
the rest follow the tech era + milestone reachability. `node_placeable` (U3) is tested against the
real tiers (fresh-world lock, M1 turbine at ceiling 1, M3 solar at ceiling 2, tier-3 at ceiling 3)
and the mapping is locked by `node_unlock_tier_table_is_stable`. The field is transitional
`#[allow(dead_code)]` until placement enforcement wires it.

**Read-only tech-tree view + `/factuanti_tech`: LANDED (tested).**
`ui/formspec.rs::build_tech_tree_formspec` renders the milestone tech tree (name + description +
the tier each unlocks) and the current ceiling from the F10 rule engine, consuming the
previously-dead `Milestone.name`/`description` content. It emits only `label`s (no
buttons/lists/fields), so a client cannot submit progression state; `FactorySim::is_milestone_completed`
drives the per-milestone mark. It is reachable in-game through the **F02 generic command
transport**: `Server::handleChat` intercepts `/factuanti_tech` (every-player, no privilege gate),
`FactoryBridge::dispatchCommand` calls `factory_dispatch_command`, and the Rust `command.rs`
handler registry dispatches to the view, shown via the stock `TOCLIENT_SHOW_FORMSPEC` path. Tested
at the Rust level (command dispatch, read-only, no-mutation) and at the FFI level (response ABI).
The unlock-filtered machine recipe list (step 3) is deferred with enforcement, since filtering
changes live formspec behaviour.

**Enforcement (refuse locked content before mutation): NOT DONE — blocked.** The F02 generic
command transport + `/factuanti_tech` have landed (above), so the read-only view is reachable; what
remains for enforcement is F02's typed event forwarding for placement/craft, F06 (the
craft-rejection path), F08 (progression snapshot/journal persistence), a gating test strategy
(enforcement changes behaviour the current sim tests assume unlocked), and C++
craft/placement/recipe/formspec wiring. Filter the formspec recipe list with the same server-side
rule; never rely only on hiding UI.

References: `factory_rust/src/content/progression.rs`, `factory_rust/src/sim/mod.rs`,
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
  name. The gangue PNG is committed and must be validated through the engine decoder and a
  stock-client render, not reported as missing.

## Exit criteria for the remaining Phase 6 work

- [x] Representative high and sparse IDs 90/91/100/104/201/259/260 round-trip through Rust and
      C++ without truncation in the executed tests.
- [x] Node-backed items derive from the Rust node defs; node and plain registration are
      disjoint and no item is registered twice (F03 core landed).
- [x] Server-confirmed native placement consumes exactly one item and reverts an unmatched
      prediction (F01 core landed; real packet-handler tests remain under F01/F09).
- [x] The coal generator cannot bypass fuel or milestone progression (fueled-generator Rust
      tests landed).
- [ ] Every unified node-backed ID and the drill/formspec/cycle-commit paths use the same
      mapping through the real server adapter.
- [ ] The real placement hook registers the boiler exactly once and coal is consumed in game.
- [ ] A stock-client survival player can mine, craft, place a drill and purifier, fuel a boiler
      and power a machine without admin items.
- [ ] Every required machine has a survival acquisition path.
- [ ] Locked crafts, placements and recipes are rejected server-side, not merely hidden.
- [ ] Concrete works with the documented aggregate and fluid rules.
- [ ] Oil and nuclear milestones reference only content that exists and is obtainable.
- [ ] Rust tests and C++ integration tests covering these paths pass.