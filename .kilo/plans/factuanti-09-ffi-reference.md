# Factuanti — Current FFI Reference

Source of truth for existing APIs: `factory_rust/src/ffi.rs` and its C++ mirrors in
`src/factuanti/factory_bridge.h`. Line counts are intentionally omitted because they drift.

Approved future internal ABI and transaction designs are specified by
`factuanti-11-approved-roadmap.md` and guides
`factuanti-11a-implementation-foundation.md`, `factuanti-11b-implementation-content.md` and
`factuanti-11c-implementation-world-systems.md`. Those documents are plans, not evidence that
an API exists. Update this reference during each implementation; do not copy planned functions
into the current-API tables prematurely. Dirty working-tree additions are marked
present-to-verify.

The architecture is Rust-first: internal FFI/POD layouts are not external compatibility
requirements. A Rust replacement must remove the obsolete Factuanti C++ hook, mirror and FFI in
the same change, with call-site/test updates and a tested world migration only when saved IDs or
layouts change. Only the stock client/protocol and migrated world data constrain compatibility;
do not preserve dead ABI for its own sake.

## Conventions

1. `FactoryHandle` is opaque. Entry points validate null handles and the magic value, then lock
   the simulation mutex.
2. Returned Rust strings are valid only until the next related FFI call on the same thread.
   C++ must copy them immediately.
3. Output buffers are allocated and reused by the caller. Rust does not transfer ownership of
   temporary buffers to C++.
4. While an FFI path exists, shared structs use `#[repr(C)]` and contain POD data only. Update
   both language mirrors and the `static_assert` checks in `src/test/test_factuanti.cpp` together;
   remove them when the path is replaced.
5. Many entry points use `catch_unwind`, but release currently uses `panic = "abort"`. Phase 7
   requires release unwinding and an audited catch at every boundary before relying on these
   guards in production.

## Lifecycle, registration and ticking

| Function | Purpose |
|---|---|
| `factory_init()` | Create the simulation and return an opaque handle |
| `factory_destroy(handle)` | Destroy the handle |
| `factory_version_string()` | Return the core version string |
| `factory_register_nodes(callback)` | Emit every Rust node definition through a C++ callback |
| `factory_register_items(callback)` | Emit every Rust item definition through a C++ callback |
| `factory_request_tick(handle, dtime)` | Request an asynchronous simulation tick |
| `factory_tick_blocking(handle)` | Run a synchronous tick for tests |
| `factory_poll_deltas(handle, buffer, capacity)` | Drain deltas into caller-owned storage |

## Machines

| Function | Purpose |
|---|---|
| `factory_add_machine(handle, x, y, z, type)` | Add a machine and its power-grid node |
| `factory_remove_machine(handle, x, y, z)` | Remove a machine |
| `factory_set_recipe(handle, x, y, z, recipe_id)` | Select a compatible recipe |
| `factory_machine_put_input(handle, x, y, z, item_id, count, slot)` | Insert an input stack |
| `factory_machine_take_output(handle, x, y, z, count)` | Take and return an output stack |
| `factory_machine_count(handle)` | Return the machine count |
| `factory_sync_machine_inventories(...)` | Replace Rust inventories from the C++ metadata view |

Current `machine_type` values:

| Value | Machine |
|---:|---|
| 0 | Miner |
| 1 | Furnace |
| 2 | Assembler |
| 3 | Generator |
| 4 | Electric furnace |
| 5 | Mixer |
| 6 | Refinery |
| 7 | Enricher |
| 8 | Boiler |
| 9 | Purifier |

The roadmap reserves future internal values `Inserter = 10` (F12) and `Reactor = 11` (F18);
they are not current entries until implemented and mirrored.

## Belts and logistics

| Function | Purpose |
|---|---|
| `factory_add_belt(handle, x, y, z, direction, speed)` | Add a belt |
| `factory_remove_belt(handle, x, y, z)` | Remove a belt |
| `factory_belt_count(handle)` | Return the belt count |
| `factory_add_logistics(handle, x, y, z, type, param2)` | Add a sorter, merger or splitter |
| `factory_remove_logistics(handle, x, y, z)` | Remove a logistics node |
| `factory_logistics_count(handle)` | Return the logistics node count |
| `factory_set_sorter_filter(...)` | Set PassAll, BlockList, AllowList or SortByType mode |
| `factory_set_sorter_mapping(...)` | Map an item ID to a sorter output |
| `factory_set_splitter_config(...)` | Set round-robin/priority mode and four priorities |

Logistics types are `0 = Sorter`, `1 = Merger`, `2 = Splitter`. Sorter modes are
`0 = PassAll`, `1 = BlockList`, `2 = AllowList`, `3 = SortByType`. Splitter modes are
`0 = RoundRobin`, `1 = Priority`.

## Power and fluids

| Function | Purpose |
|---|---|
| `factory_add_power_node(handle, x, y, z, type, production, demand, priority, capacity)` | Add a power node |
| `factory_remove_power_node(handle, x, y, z)` | Remove a power node |
| `factory_power_network_count(handle)` | Return the power network count |
| `factory_power_node_count(handle)` | Return the power node count |
| `factory_add_fluid_node(handle, x, y, z, type)` | Add a fluid node |
| `factory_remove_fluid_node(handle, x, y, z)` | Remove a fluid node |
| `factory_fluid_network_count(handle)` | Return the fluid network count |
| `factory_fluid_node_count(handle)` | Return the fluid node count |

Power types are `0 = Pole`, `1 = Generator`, `2 = Consumer`, `3 = Storage`,
`4 = DynamicGenerator`. Fluid types are `0 = Pipe`, `1 = Pump`, `2 = Tank`,
`3 = Boiler`, `4 = Turbine`, `5 = Refinery`. The roadmap reserves future internal values
`PowerNodeType::Wind = 5` (F25), `FluidNodeType::Valve = 6` (F14) and
`FluidNodeType::FuelFiller = 7` (F21); these are not current until implemented.

## Items and content events

| Function | Purpose |
|---|---|
| `factory_item_name(item_id)` | Return an item name or null for an unknown ID |
| `factory_item_count()` | Return the registry **entry count**; never use it as the sparse ID iteration bound |
| `factory_item_id_space()` | Return highest ID + 1; `buildItemMaps()` iterates this space and skips gaps. Verified by the executed C++ high/sparse-ID round-trip checks |
| `factory_set_time_of_day(handle, time)` | Drive dynamic solar generators with normalized time |
| `factory_note_ore_mined(handle, base_item_id)` | Record resource discovery for milestones |
| `factory_note_node_built(handle, node_name)` | Record a placed factory node for milestones |
| `factory_set_miner_target(handle, x, y, z, ore_item_id, ore_remaining, ore_purity)` | Set or clear a drill target |

Raw purity is encoded in distinct item IDs (`raw_<resource>_<grade>`), so `ItemStack` and belt
entries continue to carry only item ID and count. Use `factory_note_ore_mined` for discovery;
the older planned name `factory_notify_ore_discovered` is not the current API.

## Node classification — dirty WIP, not wired into C++

| Function | Purpose |
|---|---|
| `factory_node_placeable(name)` | Return exact-name player placeability from `content::node_registry()`; false for unknown names |
| `factory_node_machine_type(name)` | Return the exact-name Rust machine type, or 255 for a non-machine/unknown name |

`factory_rust/src/content/node_defs.rs` covers all 37 current engine nodes and its three registry
tests pass in the 71/71 Rust suite. These two Rust entry points exist, but there is no C++ mirror,
caller or FFI-level test yet; `machineTypeFromNodeName` and the C++ map-event branches remain the
active path. Do not treat this table as completed F01 integration.

## Formspecs

| Function | Purpose |
|---|---|
| `factory_get_node_formspec(handle, x, y, z, node_name)` | Build a node formspec or return null |
| `factory_handle_formspec_submit(handle, x, y, z, fields)` | Apply submitted fields |
| `factory_sync_machine_inventories(...)` | Synchronize native inventory edits back to Rust |

## Benchmarks

Existing entry points:

- `factory_benchmark_machines(count, ticks)`
- `factory_benchmark_belts(count, ticks)`
- `factory_benchmark_power(count)`
- `factory_benchmark_fluids(count, ticks)`
- `factory_benchmark_logistics(count, ticks)`

These are micro-benchmarks, not evidence for the Phase 7 scale targets.

## Delta ABI

Current `DeltaType` values are:

| Value | Delta |
|---:|---|
| 0 | `MachineStateChange` |
| 1 | `MachineProgress` |
| 2 | `CycleComplete` |
| 3 | `NodeChange` |
| 4 | `InventoryPut` |
| 5 | `InventoryTake` |
| 6 | `BeltVisualUpdate` |
| 7 | `FluidStateChange` |
| 8 | `TurbinePowerOutput` |
| 9 | `MilestoneReached` |

The roadmap reserves future internal delta values `MinerExtractRequest = 10` (F07) and
`TransferIntent = 11` (F12/F24), with 12 as the next unassigned value. They become current only
when both mirrors, the union and compiler-confirmed size assertions are updated.

`CyclePayload` and `CyclePayloadPod` currently carry two input slots and two output slots.
Unused slots have item ID and count zero. F11 plans a four-input/four-output internal boundary
with fluid requirements separate; this is not the current layout and does not change the
network protocol.

## Approved future work — not current API

Do not implement the older per-machine save or direct rocket-submit placeholders from previous
revisions. The approved designs are:

| Feature | Guide | Scope |
|---|---|---|
| F04/F07/F08 | `factuanti-11a-implementation-foundation.md` | Write transactions, generation boundaries, miner permit/grant and the versioned snapshot plus bounded journal |
| F11/F12/F17/F18/F19 | `factuanti-11b-implementation-content.md` | Recipe capacity, shared transfer intents, stats, reactor and rocket/victory interfaces |
| F20–F25 | `factuanti-11c-implementation-world-systems.md` | Oil, terrain, scanner, abstract logistics and global weather interfaces |

Add each new function to the current-API tables only when its Rust entry point, C++ mirror,
POD assertions and tests land together.
