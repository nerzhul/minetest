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
renewables and nuclear power to a rocket mission to the Moon.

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
| 6 — Game content | **IN PROGRESS** | 73 item entries, 68 recipes, bounded 2x2 recipes, solar, batteries and milestones exist. Survival integration blockers remain. |
| 6b — Deposits and purification | **IN PROGRESS** | Eight ore registrations, deterministic purity, raw drops, drills, purification and gangue exist. Integration and edge cases remain. |
| 6c — Multiblocks and rocket | **TO DO** | Rocket items/recipes exist; no multiblock detection, rocket state machine, launch pad, reactor or victory flow. |
| 7 — Hardening | **PARTIAL** | FFI `catch_unwind` and small benchmarks exist. Persistence, release panic strategy, scale targets, stats and 72 h acceptance remain. |

**Verification:** `cargo test --manifest-path factory_rust/Cargo.toml` passes **67/67 tests**.
The C++ Factuanti tests exist in `src/test/test_factuanti.cpp`, but no built test binary was
available during this audit. The Rust tests do not exercise the complete stock-client path.

## Immediate priority: a playable survival vertical slice

Do not start Phase 6c before these blockers are resolved:

1. **Fix sparse item ID mapping.** `factory_item_count()` returns the registry length (73),
   while IDs are sparse up to 260. `FactoryBridge::buildItemMaps()` therefore omits raw ores,
   gangue, uranium, oil and rocket parts. This breaks drill targets, inventory sync and the
   C++ inventory mirror (`factory_rust/src/ffi.rs:802`, `src/factuanti/factory_bridge.cpp:77`).
2. **Register the boiler as a machine.** Its Rust simulation and fuel table exist, but
   `factuanti:boiler` has `group_factory_machine = 0`; the real placement hook never creates
   the machine whose inventory `tick_boilers()` reads (`factory_rust/src/nodes.rs:523`).
3. **Add a survival acquisition path.** Register native crafts through the existing
   `CraftDefManager`, including machines, batteries and wind turbines. At present there is no
   crafting system and no battery/wind recipe.
4. **Test with a stock client.** Verify manual mining, drill placement, belt transport,
   purification, boiler fuel, turbine EU and inventory persistence through the real C++ hooks,
   not only direct Rust method calls.

## Remaining phases

| Phase | File | Current next action |
|---|---|---|
| 6 — Content | `factuanti-07-phase-6-content.md` | Fix integration blockers, crafting, progression enforcement and incomplete production chains |
| 6b — Deposits | `factuanti-07b-phase-6b-ores.md` | Fix deposit sharing/UI/visuals and add real mapgen acceptance tests |
| 6c — Rocket | `factuanti-07c-phase-6c-rocket.md` | Implement multiblocks, reactor, launch pad, rocket assembly and victory |
| 7 — Hardening | `factuanti-08-phase-7.md` | Pull persistence forward before long playtests; then scale, stats and soak testing |

**Recommended order:** stabilize 6/6b → implement persistence early in 7 → 6c → remaining
scale and soak work in 7.

## Current architecture

```text
Stock Luanti client
        |
        | unchanged Luanti protocol
        v
factuantiserver (C++)
  - map, mapgen, players, inventories and serialization
  - node/item registration and map-edit hooks
  - formspec, chat, inventory and delta application
        |
        | coarse-grained FFI
        v
factory_core (Rust)
  - items, recipes and progression
  - machines, belts and logistics
  - power and fluid networks
  - deposits, purification and production counters
```

Rust owns simulation state. C++ owns the map and native inventories. Synchronization uses
FFI calls and deltas; node metadata inventories use the stock `nodemeta:<pos>` formspec
source, so drag and drop remains native.

## Current source layout

```text
src/factuanti/                     (C++ bridge, about 2,360 lines)
├── factory_bridge.cpp/h           (866 / 465 lines)
├── node_registration.cpp/h        (277 / 123)
├── ore_registration.cpp/h         (234 / 59)
├── formspec_bridge.cpp/h          (199 / 67)
└── machine_inventory.cpp/h        (48 / 26)

factory_rust/src/                  (about 9,470 lines including Rust tests)
├── ffi.rs                         (1,365)
├── nodes.rs                       (1,080)
├── types.rs                       (135)
├── content/
│   ├── items.rs                   (331)
│   ├── recipes.rs                 (277)
│   └── progression.rs             (162)
├── sim/
│   ├── mod.rs                     (1,002)
│   ├── machine.rs                 (401)
│   ├── recipe.rs                  (76)
│   ├── belt.rs                    (472)
│   ├── power.rs                   (459)
│   ├── fluid.rs                   (464)
│   ├── logistics.rs               (498)
│   ├── delta.rs                   (341)
│   └── tests.rs                   (1,683)
└── ui/formspec.rs                 (700)

games/factuanti/
├── game.conf                      (mg_name = flat)
└── textures/
```

There is currently no `sim/rocket.rs`, `sim/persistence.rs`, `multiblock.cpp` or
`content/machines.rs`.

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
- Rocket parts → multiblock assembly → launch → Moon mission

## Known deviations and integration risks

| Area | Current reality |
|---|---|
| Item IDs | Sparse IDs up to 260 are truncated by the current count-based C++ map; this is a release blocker. |
| Boiler | Coal consumption and turbine EU injection work in Rust tests, but the boiler node is not registered as a machine by the real placement hook. |
| Crafting and tiers | No native craft registration exists. Item tiers and milestone unlocks are informational; recipes and machines are not gated. |
| Coal generator | It produces 100 EU/tick without fuel consumption, bypassing the intended steam progression. |
| Recipes | Bounded 2-input/2-output recipes work. Fluid inputs are not consumed, several recipes remain simplified, stone-aggregate concrete is absent, and oil/nuclear chains lack sources or consumers. |
| Mapgen | `flat` calls `placeAllOres` when `MG_ORES` is enabled, but no end-to-end generation test exists. Limestone uses scatter, not horizontal strata. |
| Deposits | Metadata is initialized lazily. Each miner keeps its own remaining counter, so multiple miners can desynchronize a shared deposit. Manual digging removes the whole deposit for one item. |
| UI and art | Purity is not displayed, intermediate depletion textures and uranium glow are absent, and `factuanti_item_gangue.png` is missing. |
| Inventory capacity | Rust uses `MAX_STACK_SIZE = 99` while item definitions allow 999. Output checks do not reserve the full output count, so a nearly full stack can lose units. |
| Renewable energy | Solar uses the day/night cycle and batteries store EU. Wind is fixed at 40 EU/tick; weather/altitude are absent. The 100 EU/tick battery cap is per network, not per battery. |
| Persistence and panics | Native inventories and ore metadata persist, but Rust progress, belts and networks are not restored. Release uses `panic = "abort"`, limiting the value of `catch_unwind`. |

## References

- Remaining content work: `factuanti-07-phase-6-content.md`
- Remaining deposit work: `factuanti-07b-phase-6b-ores.md`
- Rocket and multiblocks: `factuanti-07c-phase-6c-rocket.md`
- Hardening: `factuanti-08-phase-7.md`
- Current FFI: `factuanti-09-ffi-reference.md`
- Current engine integration points: `factuanti-10-code-reference.md`
- `multi-dimensions.md` is a separate, unimplemented design that requires protocol/client
  work and is therefore outside the current stock-client constraint.
