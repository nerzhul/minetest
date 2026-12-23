# Factuanti — Current FFI Reference

Source of truth: `factory_rust/src/ffi.rs` and its C++ mirrors in
`src/factuanti/factory_bridge.h`. Line counts are intentionally omitted because they drift.

## Conventions

1. `FactoryHandle` is opaque. Entry points validate null handles and the magic value, then lock
   the simulation mutex.
2. Returned Rust strings are valid only until the next related FFI call on the same thread.
   C++ must copy them immediately.
3. Output buffers are allocated and reused by the caller. Rust does not transfer ownership of
   temporary buffers to C++.
4. Shared structs use `#[repr(C)]` and contain POD data only. Update both language mirrors and
   the `static_assert` checks in `src/test/test_factuanti.cpp` together.
5. Many entry points use `catch_unwind`, but release currently uses `panic = "abort"`. See the
   remaining Phase 7 panic-strategy work before relying on those guards in production.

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
`3 = Boiler`, `4 = Turbine`, `5 = Refinery`.

## Items and content events

| Function | Purpose |
|---|---|
| `factory_item_name(item_id)` | Return an item name or null for an unknown ID |
| `factory_item_count()` | **Currently returns registry entry count, not maximum ID + 1; see the Phase 6 sparse-ID blocker** |
| `factory_set_time_of_day(handle, time)` | Drive dynamic solar generators with normalized time |
| `factory_note_ore_mined(handle, base_item_id)` | Record resource discovery for milestones |
| `factory_note_node_built(handle, node_name)` | Record a placed factory node for milestones |
| `factory_set_miner_target(handle, x, y, z, ore_item_id, ore_remaining, ore_purity)` | Set or clear a drill target |

Raw purity is encoded in distinct item IDs (`raw_<resource>_<grade>`), so `ItemStack` and belt
entries continue to carry only item ID and count. Use `factory_note_ore_mined` for discovery;
the older planned name `factory_notify_ore_discovered` is not the current API.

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

`CyclePayload` and `CyclePayloadPod` currently carry two input slots and two output slots.
Unused slots have item ID and count zero.

## Planned functions not yet implemented

| Function | Phase | Purpose |
|---|---|---|
| `factory_serialize_machine(...)` | 7 | Save machine state |
| `factory_restore_machine(...)` | 7 | Restore machine state |
| `factory_get_stats(...)` | 7 | Return simulation statistics |
| `factory_rocket_submit_part(...)` | 6c | Submit a rocket assembly part |
| `factory_rocket_get_stage(...)` | 6c | Read rocket assembly state |
