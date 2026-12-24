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
| 6 — Game content | **IN PROGRESS** | Native placement (F01 core), the unified item registry (F03 core), the fueled coal generator (F05/6.4), the complete player-craft set (6.5: 24 shapeless crafts over a multi-input boundary), the F10 progression rule engine and the node `unlock_tier` mapping (Rust-internal, staged) have landed. Progression enforcement (F10), the full production chains (F11) and `SURVIVAL.md` remain; F10–F19 define the approved work. |
| 6b — Deposits and purification | **IN PROGRESS** | Eight ore registrations, deterministic purity, raw drops, drills, purification, gangue and registry-based count-aware output reservation are committed with direct tests. Deposit single-authority, conservative manual digging, drill discovery, UI, real-path integration and real emerge tests remain (F07/F15/F16/F22/F23). |
| 6c — Multiblocks and rocket | **TO DO** | Rocket items/recipes exist; no multiblock detection, rocket state machine, launch pad, reactor or victory flow. F18/F19 define the approved v1 ending. |
| 7 — Hardening | **PARTIAL** | FFI `catch_unwind` sites and small benchmarks exist; F04 step 1a landed the RAII `TickGuard` that resets `tick_in_progress` on worker panic. F08 steps 1–2 plus the §4.2 journal anchor, §4.3 snapshot payload + machines/belts-logistics/power/fluid/progression sections, §4.4 native-store canonicalization, §4.5 manifest and the §4.6 prepared + committed record payloads landed the persistence foundation (bounded LE codecs, SHA-256 via the pinned `sha2` crate, §4.2 record framing, the journal anchor, the section-directory snapshot payload, the canonical map/player/item-metadata stores with domain-separated hashes, the durable-hash manifest, the machines/belts-logistics/power/fluid/progression sections and the prepared/committed record payloads) and the snapshot atomic-replacement lifecycle (temp → fsync → validated-primary `.bak` rotation → rename → directory fsync, 32 MiB cap). Release `panic = "unwind"`, worker `catch_unwind`, the F08 remaining section codecs (statistics/next-intent) / journal writer / FFI `factory_batch_*` / recovery / compaction, scale targets, F17 stats and 72 h acceptance remain. |
| Approved F01–F25 pack | **IN PROGRESS** | F01 (native placement adapter), F03 (unified registry), F05 (fueled generator), F06 (Tier-1 crafts, extended to the full 6.5 craft set), F04 step 1a (TickGuard), the F10 progression rule engine + node `unlock_tier` mapping + read-only tech-tree view, the F02 generic command transport (`/factuanti_tech`) and the F08 persistence foundation (bounded LE codecs, SHA-256, §4.2 record framing + journal anchor, §4.4 native-store canonicalization, §4.5 manifest, snapshot atomic replacement) have landed with tests. No feature has yet completed its full real-adapter + stock-client acceptance (batch/CAS/journal, F02 formspec hardening, F09 harness) — those are owned by F04/F08/F02/F09. |

**Verification (audit 2026-12-24):** `cargo test --manifest-path factory_rust/Cargo.toml`:
**193/193 tests passed** (the tree grew from the previous 96-test audit with the F07 `content/ores.rs`
rules, the F08 persistence foundation incl. the machines/belts-logistics/power/fluid/progression
section codecs, and the F02 command transport; `cargo build --all-targets` is warning-free). The
working tree also carries **uncommitted WIP** on top of the four Factuanti commits: the F01 step-6
reginfo dispatch, the F02 `/factuanti_tech` transport, the F07 conservative digging, the F08
persistence foundation and the tech-tree view.
The C++ `[factuanti]` suite now has **36 test cases** in `src/test/test_factuanti.cpp`, of which
three (player crafts F06/6.5, generic command transport F02, conservative manual digging F07/6b.2)
have **never been executed** — no prebuilt C++ binary exists. The last recorded C++ run was
**30 cases / 368 assertions passed**. Neither suite exercises the complete stock-client path or
the remaining real packet-handler scenarios.

**Tree is in flux:** the F08 persistence work was being edited during this audit and the tree
changed under the audit (96 → 178 → 193 tests). Before starting any new work package, re-run both
suites and refresh the numbers here (backlog WP0).

## Immediate priority: a playable survival vertical slice

Do not start Phase 6c before these blockers are resolved:

1. **Native node placement — LANDED (F01 core).** `src/factuanti/placement.cpp` is the native
   `INTERACT_PLACE` fallback: engine-equivalent `buildable_to`/`under`/`above` rules, protection,
   client-formula `param2`, placement via `addNodeWithEvent` (simulation hooks fire), exactly-one
   item consumption and honest prediction from readback. It consumes the Rust
   `factory_node_placeable` exact-name registry. Remaining F01 work (real packet-handler tests,
   batch/CAS/journal, idempotent-registration proof) is owned by F01/F04/F08/F09.
 2. **Unified registry — LANDED (F03 core + the 6b.3 fallback removal); real-path ID verification remains.** Node-backed items
    derive from the Rust node defs with `stack_max` and explicit `item_ref`; node and plain
    registration are disjoint. The additive `factory_item_id_space()`/`buildItemMaps()` sparse
    mapping is retained. The unknown-id `MAX_STACK_SIZE` fallback is **removed**: `stack_limit()`
    returns the registry ceiling or 0 (reject), and the belt merge / `machine_put_input` reject
    unknown ids (6b.3, Rust-tested). Remaining: extend round-trip checks to every node-backed ID,
    prove every `ItemDefinition.stack_max` equals the registry limit, verify drill targeting /
    formspec sync / `applyCycleComplete` with raw ore and gangue through the real server path, and
    the F04 batch/CAS transaction work (F03/F04).
3. **Boiler dual registration — Rust side LANDED.** The boiler machine **and** fluid classification
   is encoded and unit-tested in the Rust `NodeRegistry`. Remaining: prove through the real
   `MEET_ADDNODE` path that exactly one machine and one fluid node are created, with idempotent
   metadata and working coal consumption (F05 integration test).
4. **Survival acquisition — full craft set LANDED (F06 partial, not unlock-gated).** `content/crafts.rs` +
   `craft_registration.cpp` register the complete player-craft set (24 shapeless crafts: Tier-1 stone
   bootstrap, gear/wire components, every progression machine) through the stock `CraftDefManager`
   with the multi-input `CraftDefPod` ABI. Remaining: the real craft-action Rust veto (F02/F06),
   unlock gating (F10), the survival acquisition stock-client proof and `SURVIVAL.md` (F06/F11).
5. **Harden formspec submission (F02 — remaining).** The Factuanti branch validates the last shown
   form name but does not re-check distance or privileges. Add those checks and emit a
   `formspec_version` clamped to the client's announced version before using modern formspec
   elements; add the pre-apply inventory veto.
6. **Test with a stock client (F09 — remaining).** Verify manual mining, placement, crafting, belt
   transport, purification, boiler fuel, turbine EU and inventory persistence through the real C++
   hooks, not only direct Rust method calls.
7. **Deposit authority and conservative digging (F07 — steps 1–3 LANDED, full target remaining, P0).**
   Rust `content/ores.rs` owns the eight deposit definitions, the deterministic purity hash, the
   raw-item mapping and the conservative 1-unit manual-dig planner (full-inventory refusal before
   mutation); `ore_registration.cpp` is the thin native adapter; drill discovery by base resource id
   and clear-drill-on-exhaustion are wired (WIP, Rust-tested). Remaining: the shared single-counter
   model (remove the per-miner authoritative decrement), the `OreIdentity` resolver and the two-miner
   test — all gated on the F04/F08 atomic CAS / batch / journal plumbing.

## Remaining phases

| Phase | File | Current next action |
|---|---|---|
| Approved pack | `factuanti-11-approved-roadmap.md` | Implement F01–F25 in delivery waves with the three detailed guides |
| 6 — Content | `factuanti-07-phase-6-content.md` | Phase acceptance for F01–F19; no separate recipe/oil/weather design |
| 6b — Deposits | `factuanti-07b-phase-6b-ores.md` | Phase acceptance for F07/F15/F16/F22/F23 |
| 6c — Rocket | `factuanti-07c-phase-6c-rocket.md` | Phase acceptance for F18/F19 and the v1 victory ending |
| 7 — Hardening | `factuanti-08-phase-7.md` | F08/F02/F17 references plus release, scale and soak acceptance |

**Recommended order:** follow the prioritized backlog `factuanti-12-prioritized-backlog.md`
(WP0 tree stabilization → WP1–WP4 launchable foundation → gated waves), which maps roadmap waves
0–5 onto launchable work packages: correctness foundation → survival and persistence →
exploration/world systems → factory depth/operability → nuclear and rocket → scale and soak. Do not
postpone persistence until after long playtests.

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
| Node classification | The Rust exact-name `NodeRegistry` covers all 37 current nodes and is consumed by the native placement fallback (`factory_node_placeable`), by `machineTypeFromNodeName` (a thin wrapper over `factory_node_machine_type`), and — since the F01 step 6 / F05 surgical rewiring — by `Server::onMapEditEvent` via `factory_node_registration_info`: the belt/power/fluid/logistics branches forward Rust exact-name types and content values (belt speed, power production/capacity) instead of C++ name substrings + hardcoded constants, and the ore branch's `find("miner")` pre-filter is removed (the authoritative `machineTypeFromNodeName == MTP_MINER` check is the only guard). Dispatch is now reginfo-driven (the C++ `factory_*` group lookups are gone); forwarding is unchanged, so the swap is behaviour-preserving (locked by `engine_groups_match_registry_roles` + the Rust tests + ABI static_asserts). Remaining F01/F05 work: the F04/F08/F09 real-path proofs — the typed dispatch has landed, but the map-event path still has no direct unit test, so acceptance needs the F09 stock-client harness. |
| Player placement | `INTERACT_PLACE` has the native Factuanti fallback (`placement.cpp`): engine-equivalent rules, `addNodeWithEvent`, one-item consumption and honest prediction. Real packet-handler tests, batch/CAS and idempotent-registration proof remain (F01/F04/F08). |
| Formspec submission | The last shown form name is checked, but distance/privileges are not revalidated; no `formspec_version` tag is emitted, so parsing defaults to version 1. F02 owns the hardening. |
| Item IDs | The unified Rust registry derives node-backed items from node defs (disjoint node/plain registration, single `stack_max` source) and the additive sparse ID-space mapping is retained. The unknown-id `MAX_STACK_SIZE` fallback is removed (6b.3): `stack_limit()` returns the registry ceiling or 0 (reject). Remaining: every-entry/real-server-path verification and the F04 batch/CAS transaction work (F03/F04). |
| Boiler | The machine **and** fluid dual classification is encoded and unit-tested in the Rust `NodeRegistry`. Exactly-once real-hook registration, metadata idempotence and in-game coal consumption still require integration proof (F05). |
| Crafting and tiers | The complete player-craft set is registered through `CraftDefManager` (6.5: 24 shapeless crafts — Tier-1 stone bootstrap, gear/wire components, and every progression machine; multi-input `CraftDef`/`CraftDefPod` ABI; acquisition-graph acyclicity + assembler-no-electronics tested; counts tunable, fitted to the 9-slot grid). The F10 rule engine + node `unlock_tier` mapping have landed Rust-internally (staged `#[allow(dead_code)]`): ceiling table, U1/U2/U3/M1, inert M5/M6 sinks, `FactorySim` unlock queries, and the 23 placeable nodes tiered 0–3 (ore/terrain mapgen-only). Crafts are registered but **not** unlock-gated; enforcement needs the F02/F06/F08 wiring + a gating test strategy, and the real craft-action veto + `SURVIVAL.md` remain (F06/F02). |
| Coal generator | It is a fuel-driven dynamic power node: unfueled it produces zero EU and cannot fire milestones (Rust tests landed). |
| Recipes | The cycle FFI is a transitional 4-input/4-output payload. Fluid inputs are not consumed, several recipes remain simplified, stone-aggregate concrete is absent, and oil/nuclear chains lack sources or consumers (F11/F18/F20/F21). |
| Mapgen | `flat` calls `placeAllOres` when `MG_ORES` is enabled, but no end-to-end generation test exists. Limestone uses scatter, not horizontal strata (F15). |
| Deposits | The deposit content and rules (definitions, deterministic purity hash, raw-item mapping, manual-dig planner) now live in Rust `content/ores.rs` (F07 steps 1–3); C++ `ore_registration.cpp` is a thin native-storage adapter. Metadata is still initialized lazily and each miner keeps its own remaining mirror, so the shared-counter / CAS model (F04/F07 full target) remains. Conservative manual digging (one unit, node kept until zero, full-inventory refusal before mutation), drill discovery by base resource id and clear-drill-on-exhaustion have landed. |
| UI and art | Purity is not displayed, intermediate depletion textures and uranium glow are absent (F16). `factuanti_item_gangue.png` is committed and needs engine/stock-client validation (F06/F16). |
| Inventory capacity | Registry-based `stack_limit()` and count-aware output reservation are committed with direct Rust tests, and the unknown-id 99 fallback is **removed** (6b.3): `stack_limit()` returns the registry ceiling or 0 (reject), the belt merge and `machine_put_input` reject unknown ids, and `all_recipe_items_are_registered` guards the precondition. These full-output edges still lack real C++ bridge/stock-client integration and the F08 commit-time revalidation (F03/F04). |
| Renewable energy | Solar uses the day/night cycle and batteries store EU. Wind is fixed at 40 EU/tick; weather/altitude are absent (F25). The 100 EU/tick battery cap is per network, not per battery. |
| Persistence and panics | Native inventories and ore metadata persist, but Rust progress, belts and networks are not restored yet: the F08 snapshot/journal *foundation* (codecs, framing, sections, atomic replacement) has landed, but there is no journal writer, `factory_batch_*` FFI, C++ persistence adapter, recovery or compaction, so no end-to-end save/restore exists (F08). F04 step 1a landed the RAII `TickGuard` worker-panic reset; release still uses `panic = "abort"` and the worker `catch_unwind`/release-unwind work remains (F04/Phase 7). |

## References

- **Prioritized launchable backlog (start here): `factuanti-12-prioritized-backlog.md`**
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
