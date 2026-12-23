# Factuanti — Project Overview

## Goal

Build `factuantiserver`, a fork of `luantiserver` that adds a Factorio/Satisfactory-style
factory simulation written in **Rust**, with:

- **Stock Luanti client**: no client or protocol changes.
- **Native game logic**: nodes, items, recipes, machines, belts and networks are defined
  and simulated in Rust, without Lua mods.
- **Reused C++ engine infrastructure**: protocol, map/DB, players, emerge/mapgen and
  serialization remain Luanti's.
- **Lua present but idle**: the VM remains in the build but loads no game mods.

The long-term goal is progression from coal discovery through steam, electricity,
renewables and nuclear power to a rocket launch and victory.

## Approved implementation pack

`factuanti-11-approved-roadmap.md` is the scope and dependency authority for the approved
F01–F25 pack. Its detailed, step-by-step guides are:

- `factuanti-11a-implementation-foundation.md`: F01–F09, correctness, survival, deposits,
  persistence and stock-client verification.
- `factuanti-11b-implementation-content.md`: F10–F19, progression, production chains, factory
  depth, statistics, reactor and rocket/victory.
- `factuanti-11c-implementation-world-systems.md`: F20–F25, native oil biome and refining,
  gangue terrain engineering, geological scanner, abstract logistic item network and global
  weather.

Fixed decisions include a stock client and unchanged protocol, idle game Lua and a Rust-first
architecture. Rust owns Factuanti game rules and simulation. The stock C++ engine retains security,
native map/inventory/metadata storage and packets; Factuanti C++ is reduced to thin adapters and
obsolete game-logic paths are removed rather than preserved. Atomic native compare-and-swap,
generation-safe async deltas and a versioned/checksummed Rust snapshot plus bounded append-only
write-ahead batch journal protect conservation.
The logistics feature is an abstract item network, not a circuit-signal network. Weather is global
and server-side. Oil uses stock engine biomes/liquid nodes, Rust-owned reservoir rules and finite
native-metadata counters.
Gangue has construction and terrain uses. Rocket v1 ends with launch feedback and a victory
formspec; no remote Moon, custom entity, robots, blueprints or circuit network is in this pack.

Implement in the roadmap's delivery waves, not by restarting the older phase checklists from
scratch. Existing phase documents below retain status and acceptance criteria; the guides own
the exact implementation steps.

## Audited status

| Phase | Status | Current evidence and remaining work |
|---|---|---|
| 0 — Fork and Rust build | **DONE** | Corrosion, `factory_bridge.cpp/h`, FFI round trip |
| 1 — Nodes from Rust | **DONE** | `node_registration.cpp`, `nodes.rs`, `types.rs` |
| 2 — Machine simulation | **DONE** | `sim/machine.rs`, `sim/mod.rs`, `machine_inventory.cpp` |
| 3 — Belts | **DONE** | `sim/belt.rs` |
| 4 — Power grid | **DONE** | `sim/power.rs`: BFS, solver, load shedding, batteries |
| 4b — Fluids and heat | **DONE** | `sim/fluid.rs`: pipes, pumps, boilers, turbines |
| 5 — UI and interaction | **DONE** | `ui/formspec.rs`, `formspec_bridge.cpp` |
| 5b — Advanced logistics | **DONE** | `sim/logistics.rs`: sorters, mergers, splitters |
| 6 — Game content | **IN PROGRESS** | Item/recipe registries, solar, batteries and milestones exist. Native placement, crafting, progression enforcement and complete chains remain; F01–F19 define the approved work. |
| 6b — Deposits and purification | **IN PROGRESS** | Eight ore registrations, deterministic purity, raw drops, drills, purification and gangue exist. Representative sparse-ID round-trips pass in C++; boiler dual registration and count-aware stack/output edges still require real-path verification. Deposit authority, digging, UI, integration and real emerge tests remain. |
| 6c — Multiblocks and rocket | **TO DO** | Rocket items/recipes exist; no multiblock detection, rocket state machine, launch pad, reactor or victory flow. F18/F19 define the approved v1 ending. |
| 7 — Hardening | **PARTIAL** | FFI `catch_unwind` and small benchmarks exist. F08 persistence, release panic strategy, scale targets, F17 stats and 72 h acceptance remain. |
| Approved F01–F25 pack | **IN PROGRESS** | F01's exact-name Rust classification foundation exists with direct tests; no feature has completed its real adapter and stock-client acceptance criteria. |

**Verification:** this audit ran `cargo test --manifest-path factory_rust/Cargo.toml`: **71/71 tests passed**.
The current C++ binary also passed `[factuanti]`: **26 test cases, 313 assertions**. Neither suite
exercises the complete stock-client path or the remaining real packet-handler scenarios.

## Immediate priority: a playable survival vertical slice

Do not start Phase 6c before these blockers are resolved:

1. **Restore native node placement.** `INTERACT_PLACE` only calls Lua `item_OnPlace`; nodes
   registered from C++ have no Lua `on_place` callback while Lua is idle. The client predicts
   placement and the server then reverts it. The exact-name Rust registry and two classification
   FFI queries now exist and their registry tests pass, but no C++ path consumes them. Reuse that
   foundation in a thin native adapter fallback: the engine validates security and native
   placement, Rust supplies content/progression rules, and the adapter consumes the wielded item
   through `addNodeWithEvent`, as already done for digging
   (`src/network/serverpackethandler.cpp`, `src/script/cpp_api/s_item.cpp`).
2. **Finish the unified registry and real-path ID integration.** The additive
   `factory_item_id_space()`/`FactoryBridge::buildItemMaps()` path and the representative high-ID
   C++ round-trip checks now pass. Complete F03's remaining node-backed IDs, sorted dropdown
   mapping and C++/Rust stack-limit unification; verify drill targeting, formspec sync and cycle
   completion with raw ore/gangue through the real server path. Verify the existing `stack_limit()`
   WIP rather than recreating any of it.
3. **Verify the boiler dual-registration WIP.** The dirty tree already sets
   `factuanti:boiler` `group_factory_machine = 1` while retaining its fluid group. Prove through
   the real placement hook that exactly one machine and one fluid node are created, with
   idempotent metadata and working coal consumption; direct Rust tests are insufficient.
4. **Add a survival acquisition path.** Register native crafts through the existing
   `CraftDefManager`, including machines, batteries and wind turbines. At present there is no
   crafting system and no battery/wind recipe.
5. **Harden formspec submission.** The Factuanti branch validates the last shown form name but
   does not re-check distance or privileges. Add those checks and emit a `formspec_version`
   clamped to the client's announced version before using modern formspec elements.
6. **Test with a stock client.** Verify manual mining, placement, crafting, belt transport,
   purification, boiler fuel, turbine EU and inventory persistence through the real C++ hooks,
   not only direct Rust method calls.

## Remaining phases

| Phase | File | Current next action |
|---|---|---|
| Approved pack | `factuanti-11-approved-roadmap.md` | Implement F01–F25 in delivery waves with the three detailed guides |
| 6 — Content | `factuanti-07-phase-6-content.md` | Phase acceptance for F01–F19; no separate recipe/oil/weather design |
| 6b — Deposits | `factuanti-07b-phase-6b-ores.md` | Phase acceptance for F07/F15/F16/F22/F23 |
| 6c — Rocket | `factuanti-07c-phase-6c-rocket.md` | Phase acceptance for F18/F19 and the v1 victory ending |
| 7 — Hardening | `factuanti-08-phase-7.md` | F08/F02/F17 references plus release, scale and soak acceptance |

**Recommended order:** follow roadmap waves 0–5: correctness foundation → survival and
persistence → exploration/world systems → factory depth/operability → nuclear and rocket →
scale and soak. Do not postpone persistence until after long playtests.

## Target architecture

```text
Stock Luanti client
        |
        | unchanged Luanti protocol
        v
Stock C++ engine + thin Factuanti adapters
  - security, map/native inventory/metadata storage and mapgen execution
  - typed player/map events and atomic native compare-and-swap
  - content registration and stock formspec/chat/HUD/particle packets
        |
        | internal calls; replaceable and removable with the adapted path
        v
factory_core (Rust) — authoritative Factuanti game rules and state
  - items, nodes, recipes and progression
  - machines, belts, power, fluids and logistics
  - deposits, scanner, terrain, weather and production counters
  - multiblocks, reactor, rocket, statistics and Factuanti persistence
```

Rust owns game rules and simulation. The engine owns security and native storage; it does not
contain a second Factuanti rules engine. Native mutations return actual compare-and-swap results
before Rust commits. Every adapter-visible native edit invalidates the relevant generation;
engine-internal map/liquid changes are caught by CAS revalidation and block-load reconciliation.
Node metadata inventories use the stock `nodemeta:<pos>` formspec source, so drag and drop remains
native behind a pre-apply Rust veto. Replaced Factuanti C++ logic and its dead FFI are removed
with call-site/test updates and, only when saved IDs or layouts change, a tested world migration.
This is the approved target, not a claim that the current tree already has this structure.

## Current source layout

```text
src/factuanti/                     (thin engine adapters; target architecture)
├── factory_bridge.cpp/h
├── node_registration.cpp/h
├── ore_registration.cpp/h
├── formspec_bridge.cpp/h
└── machine_inventory.cpp/h

factory_rust/src/
├── ffi.rs                         (transitional internal ABI)
├── nodes.rs
├── types.rs
├── content/
│   ├── node_defs.rs               (exact-name classification; not yet wired into C++)
│   ├── items.rs
│   ├── recipes.rs
│   └── progression.rs
├── sim/
│   ├── mod.rs
│   ├── machine.rs
│   ├── recipe.rs
│   ├── belt.rs
│   ├── power.rs
│   ├── fluid.rs
│   ├── logistics.rs
│   ├── delta.rs
│   └── tests.rs
└── ui/formspec.rs

games/factuanti/
├── game.conf                      (mg_name = flat)
└── textures/
```

There is currently no `sim/rocket.rs`, `sim/persistence.rs`, `sim/multiblock.rs` or
`content/machines.rs`. The target puts these game rules in Rust, not in new C++ game modules.

## Target game vision

This is the target progression, not a claim that every step is playable today:

```text
Tier 0  — Survival: manual mining and basic crafting
Tier 1  — Coal and steam: drills, purification, pump, boiler, turbine
Tier 2  — Electrification: electric machines, solar, wind, batteries
Tier 3  — Advanced industry: electronics, oil, uranium and nuclear power
Tier 4  — Space: launch pad, rocket assembly, launch and victory
```

Resources: stone, coal, iron, copper, limestone, silica, silver, gold and uranium.
Deposits have four purity grades (25/50/75/100%). Raw variants are purified into a
concentrate plus crushed gangue; gangue is reusable as concrete aggregate or construction
gravel.

Target production chains:

- Raw resource → purifier → concentrate + gangue
- Coal + water → steam → EU
- Limestone → lime → cement → concrete, using stone or gangue as aggregate
- Silica → glass/silicon → wafers → circuits
- Uranium → U-235 → nuclear fuel → EU and depleted fuel
- Oil → refinery → rocket fuel
- Rocket parts → multiblock assembly → barrel fuel → launch → Moon milestone/victory formspec

## Known deviations and integration risks

| Area | Current reality |
|---|---|
| Node classification | Rust exact-name classification covers all 37 current nodes and its three direct tests pass. C++ still uses substring/group branches; the two new FFI queries have no consumer. |
| Player placement | `INTERACT_PLACE` has no native Factuanti fallback. With Lua idle, C++-registered nodes cannot be placed even though the client predicts them. |
| Formspec submission | The last shown form name is checked, but distance/privileges are not revalidated; no `formspec_version` tag is emitted, so parsing defaults to version 1. |
| Item IDs | `factory_item_id_space()`/`buildItemMaps()` and representative high-ID C++ round-trips pass in the executed suite. Unified node-backed IDs, dropdown mapping, stack-limit unification and real server-path integration remain F03 work. |
| Boiler | Dirty WIP sets the machine group while retaining the fluid group. Exactly-once real-hook registration, metadata idempotence and in-game coal consumption still require integration proof. |
| Crafting and tiers | No native craft registration exists. Item tiers and milestone unlocks are informational; recipes and machines are not gated. |
| Coal generator | It produces 100 EU/tick without fuel consumption, bypassing the intended steam progression. |
| Recipes | Bounded 2-input/2-output recipes work. Fluid inputs are not consumed, several recipes remain simplified, stone-aggregate concrete is absent, and oil/nuclear chains lack sources or consumers. |
| Mapgen | `flat` calls `placeAllOres` when `MG_ORES` is enabled, but no end-to-end generation test exists. Limestone uses scatter, not horizontal strata. |
| Deposits | Metadata is initialized lazily. Each miner keeps its own remaining counter, so multiple miners can desynchronize a shared deposit. Manual digging removes the whole deposit for one item. |
| UI and art | Purity is not displayed, intermediate depletion textures and uranium glow are absent. `factuanti_item_gangue.png` exists as an untracked 16×16 PNG and needs engine/stock-client validation. |
| Inventory capacity | Dirty WIP adds registry-based `stack_limit()` and count-aware output reservation with direct Rust tests. The 71/71 Rust and general 26-case C++ suites pass, but these full-output edges still lack real C++ bridge/stock-client integration and commit-time revalidation. |
| Renewable energy | Solar uses the day/night cycle and batteries store EU. Wind is fixed at 40 EU/tick; weather/altitude are absent. The 100 EU/tick battery cap is per network, not per battery. |
| Persistence and panics | Native inventories and ore metadata persist, but Rust progress, belts and networks are not restored. Release uses `panic = "abort"`, limiting the value of `catch_unwind`. |

## References

- Approved scope and delivery waves: `factuanti-11-approved-roadmap.md`
- Detailed foundation guide (F01–F09): `factuanti-11a-implementation-foundation.md`
- Detailed content/endgame guide (F10–F19): `factuanti-11b-implementation-content.md`
- Detailed world-systems guide (F20–F25): `factuanti-11c-implementation-world-systems.md`
- Remaining content work: `factuanti-07-phase-6-content.md`
- Remaining deposit work: `factuanti-07b-phase-6b-ores.md`
- Rocket and multiblocks: `factuanti-07c-phase-6c-rocket.md`
- Hardening: `factuanti-08-phase-7.md`
- Current FFI: `factuanti-09-ffi-reference.md`
- Current engine integration points: `factuanti-10-code-reference.md`
- `multi-dimensions.md` is a separate, unimplemented design that requires protocol/client
  work and is therefore outside the current stock-client constraint.
