// FFI definitions — Phase 2: factory simulation.
//
// Cardinal rule (plan, principle #5): no panic crosses the FFI boundary.
// Every entry point is wrapped in catch_unwind(). In release profile
// (`panic = "abort"`) a panic aborts the process; in dev/tests (unwind) it
// is caught and a neutral value is returned.
//
// Thread safety: FactoryHandle encapsulates the simulation in a Mutex —
// FFI entries can come from different threads (AsyncRunStep server-side,
// onMapEditEvent from the map). The rayon task never touches the Mutex (it
// works on clones + Arc queues).

use crate::content;
use crate::sim::delta::SimDelta;
use crate::sim::{BlockPos, FactorySim, ItemStack, MachineType};
use std::os::raw::c_char;
use std::os::raw::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;
use std::time::Instant;

/// Opaque handle to the simulation instance.
/// The C++ does not know the internal structure.
pub struct FactoryHandle {
    magic: u32,
    sim: Mutex<FactorySim>,
}

const FACTORY_MAGIC: u32 = 0xFACC_7709;

/// Locked access to the handle, or None if null/poison/invalid magic.
///
/// # Safety
/// `handle` must come from `factory_init()` and stay valid.
unsafe fn sim_lock<'a>(
    handle: *mut FactoryHandle,
) -> Option<std::sync::MutexGuard<'a, FactorySim>> {
    if handle.is_null() {
        return None;
    }
    let h = &*handle;
    if h.magic != FACTORY_MAGIC {
        return None;
    }
    h.sim.lock().ok()
}

/// Initialise la simulation factory.
/// Retourne un handle opaque, ou null en cas d'erreur.
#[no_mangle]
pub extern "C" fn factory_init() -> *mut FactoryHandle {
    catch_unwind(AssertUnwindSafe(|| {
        let num_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);

        let handle = Box::new(FactoryHandle {
            magic: FACTORY_MAGIC,
            sim: Mutex::new(FactorySim::new(num_threads)),
        });
        Box::into_raw(handle)
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Destroys the handle. To be called at server shutdown.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed.
#[no_mangle]
pub unsafe extern "C" fn factory_destroy(handle: *mut FactoryHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = Box::from_raw(handle);
    }));
}

/// Returns a version string. For FFI round-trip tests.
#[no_mangle]
pub extern "C" fn factory_version_string() -> *const c_char {
    c"factory_core 0.2.0".as_ptr()
}

// Phase 1 — Node/item registration from Rust

use crate::nodes;
use crate::types::{
    CraftDefPod, CraftInputPod, ItemDefPod, NodeDefPod, NodeRegInfoPod, OreDepositPod,
    OreDigPlanPod,
};

/// Callback called by Rust for each node to register.
/// The C++ must copy all the data during this call.
pub type NodeRegisterCallback = extern "C" fn(*const NodeDefPod);

/// Callback called by Rust for each item to register.
pub type ItemRegisterCallback = extern "C" fn(*const ItemDefPod);

/// Calls the C++ callback for each node defined in Rust.
///
/// # Safety
/// `callback` must be a valid C++ function that copies the POD data before
/// returning.
#[no_mangle]
pub unsafe extern "C" fn factory_register_nodes(callback: Option<NodeRegisterCallback>) -> u32 {
    let callback = match callback {
        Some(c) => c,
        None => return 0,
    };
    catch_unwind(AssertUnwindSafe(|| {
        let defs = nodes::get_node_definitions();
        let count = defs.len() as u32;
        for def in &defs {
            callback(def);
        }
        count
    }))
    .unwrap_or(0)
}

/// Calls the C++ callback for each item defined in Rust.
///
/// # Safety
/// See factory_register_nodes.
#[no_mangle]
pub unsafe extern "C" fn factory_register_items(callback: Option<ItemRegisterCallback>) -> u32 {
    let callback = match callback {
        Some(c) => c,
        None => return 0,
    };
    catch_unwind(AssertUnwindSafe(|| {
        let defs = nodes::get_item_definitions();
        let count = defs.len() as u32;
        for def in &defs {
            callback(def);
        }
        count
    }))
    .unwrap_or(0)
}

/// Callback called by Rust for each player craft to register (F06).
/// The C++ must copy the data during this call.
pub type CraftRegisterCallback = extern "C" fn(*const CraftDefPod);

/// Calls the C++ callback for each validated player craft (F06). Returns the
/// number of crafts emitted. Validation failure emits nothing (returns 0) so
/// invalid content never reaches the engine.
///
/// # Safety
/// `callback` must be a valid C++ function that copies the POD data before
/// returning.
#[no_mangle]
pub unsafe extern "C" fn factory_register_crafts(callback: Option<CraftRegisterCallback>) -> u32 {
    let callback = match callback {
        Some(c) => c,
        None => return 0,
    };
    catch_unwind(AssertUnwindSafe(|| {
        let crafts = content::crafts::load_all_crafts();
        if let Err(e) = content::crafts::validate_crafts(&crafts) {
            eprintln!("WARNING: player craft validation failed: {}", e);
            return 0;
        }
        let mut count = 0u32;
        for craft in &crafts {
            // The output CString, the per-input CStrings and the input pod
            // array are all owned by this iteration and outlive the
            // synchronous callback call (built and dropped within it).
            let Ok(output) = std::ffi::CString::new(craft.output.as_str()) else {
                continue;
            };
            let input_names: Vec<std::ffi::CString> = craft
                .inputs
                .iter()
                .map(|(name, _)| std::ffi::CString::new(name.as_str()))
                .collect::<Result<_, _>>()
                .unwrap_or_default();
            if input_names.len() != craft.inputs.len() {
                // An input name contained an interior NUL; skip this craft.
                continue;
            }
            let input_pods: Vec<CraftInputPod> = craft
                .inputs
                .iter()
                .zip(input_names.iter())
                .map(|(input, name)| CraftInputPod {
                    name: name.as_ptr(),
                    count: input.1,
                })
                .collect();
            let pod = CraftDefPod {
                output: output.as_ptr(),
                inputs: input_pods.as_ptr(),
                output_count: craft.output_count,
                input_count: input_pods.len() as u16,
            };
            callback(&pod);
            count += 1;
        }
        count
    }))
    .unwrap_or(0)
}

// Phase 2 — Simulation: async tick, deltas, machines

/// Requests an asynchronous simulation tick.
/// Returns false if a tick is already in progress or there is nothing to do.
///
/// # Safety
/// `handle` must be a valid pointer from `factory_init()`.
#[no_mangle]
pub unsafe extern "C" fn factory_request_tick(handle: *mut FactoryHandle, dtime: f32) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| sim.request_tick(dtime))).unwrap_or(false)
}

/// Drains the deltas produced by the simulation into the provided buffer.
///
/// # Safety
/// `buffer` must point to a buffer of at least `capacity` SimDelta.
#[no_mangle]
pub unsafe extern "C" fn factory_poll_deltas(
    handle: *mut FactoryHandle,
    buffer: *mut SimDelta,
    capacity: u32,
) -> u32 {
    if buffer.is_null() || capacity == 0 {
        return 0;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return 0;
    };
    let slice = std::slice::from_raw_parts_mut(buffer, capacity as usize);
    catch_unwind(AssertUnwindSafe(|| sim.poll_deltas(slice) as u32)).unwrap_or(0)
}

/// Adds a machine to the simulation (node placed).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_add_machine(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    machine_type: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let mtype = match machine_type {
        0 => MachineType::Miner,
        1 => MachineType::Furnace,
        2 => MachineType::Assembler,
        3 => MachineType::Generator,
        // Phase 6 (additive): extended machines — the C++ mapping
        // (machineTypeFromNodeName) returns these values for
        // electric_furnace/mixer/refinery/enricher/boiler.
        4 => MachineType::ElectricFurnace,
        5 => MachineType::Mixer,
        6 => MachineType::Refinery,
        7 => MachineType::Enricher,
        8 => MachineType::Boiler,
        // Phase 6b: purifier (raw ore -> concentrate + gangue).
        9 => MachineType::Purifier,
        _ => return false,
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_machine(BlockPos { x, y, z }, mtype);
    }))
    .is_ok()
}

/// Removes a machine from the simulation (node broken).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_remove_machine(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) {
    let Some(mut sim) = sim_lock(handle) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        sim.remove_machine(BlockPos { x, y, z });
    }));
}

/// Selects a machine's recipe. Returns false if the machine does not exist
/// or the recipe does not match its type.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_set_recipe(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    recipe_id: u16,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.set_machine_recipe(BlockPos { x, y, z }, recipe_id)
    }))
    .unwrap_or(false)
}

/// Adds an item to a machine's input inventory.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_machine_put_input(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    item_id: u16,
    count: u16,
    slot: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let item = ItemStack { item_id, count };
    catch_unwind(AssertUnwindSafe(|| {
        sim.machine_put_input(BlockPos { x, y, z }, item, slot)
    }))
    .unwrap_or(false)
}

/// Removes up to `count` items from a machine's output.
/// Returns the stack actually removed (item_id=0 if nothing).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_machine_take_output(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    count: u16,
) -> ItemStack {
    let Some(mut sim) = sim_lock(handle) else {
        return ItemStack::EMPTY;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.machine_take_output(BlockPos { x, y, z }, count)
    }))
    .unwrap_or(ItemStack::EMPTY)
}

/// Nombre de machines dans la simulation.
///
/// # Safety
/// `handle` valide.
#[no_mangle]
pub unsafe extern "C" fn factory_machine_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.machine_count() as u32
}

// Phase 3 — Belts

/// Adds a belt to the simulation (node placed).
/// `direction`: the node param2 (CPT2_FACEDIR, 0-5). `speed`: progress units
/// per tick (belt_mk1 = 8).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_add_belt(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    direction: u8,
    speed: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let dir = crate::sim::BeltDirection::from_param2(direction);
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_belt(BlockPos { x, y, z }, dir, speed);
    }))
    .is_ok()
}

/// Removes a belt from the simulation. Returns true if it existed.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_remove_belt(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.remove_belt(BlockPos { x, y, z }).is_some()
    }))
    .unwrap_or(false)
}

/// Number of belts in the simulation.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_belt_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.belt_count() as u32
}

// Phase 4 — Power grid

/// Adds a power node (pole, battery...). `node_type`: 0=Pole, 1=Generator,
/// 2=Consumer, 3=Storage. Machines are coupled to the power grid
/// automatically by factory_add_machine — this function serves conductors
/// and batteries.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_add_power_node(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    node_type: u8,
    production: u32,
    demand: u32,
    priority: u8,
    capacity: u32,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let ntype = match node_type {
        0 => crate::sim::PowerNodeType::Pole,
        1 => crate::sim::PowerNodeType::Generator,
        2 => crate::sim::PowerNodeType::Consumer,
        3 => crate::sim::PowerNodeType::Storage,
        // Phase 6: dynamic generator (solar — production recomputed every
        // tick from the day/night cycle).
        4 => crate::sim::PowerNodeType::DynamicGenerator,
        _ => return false,
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_power_node(
            BlockPos { x, y, z },
            ntype,
            production,
            demand,
            priority,
            capacity,
        );
    }))
    .is_ok()
}

/// Removes a power node. Returns true if it existed.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_remove_power_node(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.remove_power_node(BlockPos { x, y, z })
    }))
    .unwrap_or(false)
}

/// Number of detected power networks. For tests/debug.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_power_network_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.power_network_count() as u32
}

/// Number of power nodes in the simulation.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_power_node_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.power_node_count() as u32
}

/// Benchmark: `count` poles in a line, then measures ONE full network
/// rebuild (BFS). Returns the duration in milliseconds (-1.0 on error).
/// Phase 4 criterion: < 10ms for 1000 nodes.
#[no_mangle]
pub extern "C" fn factory_benchmark_power(count: u32) -> f64 {
    use crate::sim::PowerGridManager;
    use crate::sim::PowerNode;

    catch_unwind(AssertUnwindSafe(|| {
        if count == 0 {
            return -1.0;
        }
        let mut grid = PowerGridManager::new();
        // Line of poles (a single rebuild for the batch)
        let nodes: Vec<PowerNode> = (0..count)
            .map(|i| {
                PowerNode::new_pole(BlockPos {
                    x: i as i16,
                    y: 0,
                    z: 0,
                })
            })
            .collect();
        grid.add_nodes(nodes);

        // Measure one full rebuild
        let start = Instant::now();
        grid.rebuild();
        start.elapsed().as_secs_f64() * 1000.0 // milliseconds
    }))
    .unwrap_or(-1.0)
}

// Phase 4b — Fluids

/// Adds a fluid node. `node_type`: 0=Pipe, 1=Pump, 2=Tank, 3=Boiler,
/// 4=Turbine, 5=Refinery (phase 6 placeholder).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_add_fluid_node(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    node_type: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let ftype = match node_type {
        0 => crate::sim::FluidNodeType::Pipe,
        1 => crate::sim::FluidNodeType::Pump,
        2 => crate::sim::FluidNodeType::Tank,
        3 => crate::sim::FluidNodeType::Boiler,
        4 => crate::sim::FluidNodeType::Turbine,
        5 => crate::sim::FluidNodeType::Refinery,
        _ => return false,
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_fluid_node(BlockPos { x, y, z }, ftype);
    }))
    .is_ok()
}

/// Removes a fluid node. Returns true if it existed.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_remove_fluid_node(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.remove_fluid_node(BlockPos { x, y, z })
    }))
    .unwrap_or(false)
}

/// Number of detected fluid networks. For debug.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_fluid_network_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.fluid_network_count() as u32
}

/// Number of fluid nodes in the simulation.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_fluid_node_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.fluid_node_count() as u32
}

/// Benchmark: `count` fluid nodes (1 pump + pipes in a line, water
/// circulating), `ticks` ticks, returns the AVERAGE duration per tick in
/// seconds (-1.0 on error). Phase 4b criterion: < 10ms for 1000 nodes.
/// Usage: dev tools only.
#[no_mangle]
pub extern "C" fn factory_benchmark_fluids(count: u32, ticks: u32) -> f64 {
    use crate::sim::{FluidNode, FluidNodeType};

    catch_unwind(AssertUnwindSafe(|| {
        if count < 2 || ticks == 0 {
            return -1.0;
        }
        let mut sim = crate::sim::FactorySim::new(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4),
        );

        // Pump at (0,0,0) + pipes in a line — a single network, water
        // circulates by equalisation.
        sim.add_fluid_node(BlockPos { x: 0, y: 0, z: 0 }, FluidNodeType::Pump);
        let pipes: Vec<FluidNode> = (1..count)
            .map(|i| {
                FluidNode::new_pipe(BlockPos {
                    x: i as i16,
                    y: 0,
                    z: 0,
                })
            })
            .collect();
        sim.add_fluid_nodes(pipes);

        let start = Instant::now();
        for _ in 0..ticks {
            sim.tick_blocking();
        }
        let elapsed = start.elapsed().as_secs_f64();
        elapsed / ticks as f64
    }))
    .unwrap_or(-1.0)
}

/// Benchmark: `count` belts in closed rings with circulating items,
/// `ticks` ticks, returns the AVERAGE duration per tick in seconds (-1.0 on
/// error). Usage: dev tools only.
#[no_mangle]
pub extern "C" fn factory_benchmark_belts(count: u32, ticks: u32) -> f64 {
    use crate::sim::{BeltDirection, BeltItem, BELT_MK1_SPEED};

    catch_unwind(AssertUnwindSafe(|| {
        // Round to a multiple of 4 (ring geometry).
        let count = count & !3u32;
        if count < 8 || ticks == 0 {
            return -1.0;
        }
        let num_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let mut sim = crate::sim::FactorySim::new(num_threads);

        // Closed rectangular ring: side `side`, exact perimeter
        // 4*(side-1) == count. Items circulate forever.
        let side = (count / 4) as i32 + 1;
        let mut positions: Vec<BlockPos> = Vec::new();
        // Top edge: +X
        for x in 0..side {
            positions.push(BlockPos {
                x: x as i16,
                y: 0,
                z: 0,
            });
        }
        // Right edge: +Z
        for z in 1..side {
            positions.push(BlockPos {
                x: (side - 1) as i16,
                y: 0,
                z: z as i16,
            });
        }
        // Bottom edge: -X
        for x in (0..side - 1).rev() {
            positions.push(BlockPos {
                x: x as i16,
                y: 0,
                z: (side - 1) as i16,
            });
        }
        // Left edge: -Z
        for z in (1..side - 1).rev() {
            positions.push(BlockPos {
                x: 0,
                y: 0,
                z: z as i16,
            });
        }
        debug_assert_eq!(positions.len(), count as usize);

        // Direction of each belt toward the next (the ring closes).
        let n = positions.len();
        for i in 0..n {
            let cur = positions[i];
            let next = positions[(i + 1) % n];
            let dir = if next.x > cur.x {
                BeltDirection::East
            } else if next.x < cur.x {
                BeltDirection::West
            } else if next.z > cur.z {
                BeltDirection::South
            } else if next.z < cur.z {
                BeltDirection::North
            } else {
                BeltDirection::Up // should not happen (planar loop)
            };
            sim.add_belt(cur, dir, BELT_MK1_SPEED);
        }

        // One item per belt — they will circulate endlessly in the ring.
        // (direct push: the benchmark does not test insertion rules.)
        for &pos in &positions {
            sim.belt_push_item(
                pos,
                BeltItem {
                    item_id: 1,
                    count: 1,
                    progress: 0,
                },
            );
        }

        let start = Instant::now();
        for _ in 0..ticks {
            sim.tick_blocking();
        }
        let elapsed = start.elapsed().as_secs_f64();
        elapsed / ticks as f64
    }))
    .unwrap_or(-1.0)
}

/// Synchronous tick — usage RESTRICTED to tests and benchmarks.
/// The server uses factory_request_tick + factory_poll_deltas.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_tick_blocking(handle: *mut FactoryHandle) {
    let Some(mut sim) = sim_lock(handle) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| sim.tick_blocking()));
}

/// Benchmark: adds `count` furnaces fed with ore, ticks `ticks` times,
/// returns the AVERAGE duration per tick in seconds (-1.0 on error).
#[no_mangle]
pub extern "C" fn factory_benchmark_machines(count: u32, ticks: u32) -> f64 {
    catch_unwind(AssertUnwindSafe(|| {
        if count == 0 || ticks == 0 {
            return -1.0;
        }
        let num_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let mut sim = FactorySim::new(num_threads);

        // Spaced grid (4 nodes apart) to spread the machines over several
        // chunks and exercise rayon parallelism.
        for i in 0..count {
            let x = ((i as i32) % 64) * 4;
            let z = ((i as i32) / 64) * 16;
            let pos = BlockPos {
                x: x as i16,
                y: 0,
                z: z as i16,
            };
            sim.add_machine(pos, MachineType::Furnace);
            sim.set_machine_recipe(pos, 0); // iron_ore -> iron_ingot
            sim.machine_put_input(
                pos,
                ItemStack {
                    item_id: 1, // iron_ore_item
                    count: 99,
                },
                0,
            );
        }

        let start = Instant::now();
        for _ in 0..ticks {
            sim.tick_blocking();
        }
        let elapsed = start.elapsed().as_secs_f64();
        elapsed / ticks as f64
    }))
    .unwrap_or(-1.0)
}

// Item registry (C++ mapping: item_id <-> name)

// Thread-local buffer for factory_item_name — String::as_ptr() is NOT
// null-terminated; the C++ copies immediately (FFI contract).
thread_local! {
    static ITEM_NAME_BUFFER: RefCell<CString> =
        RefCell::new(CString::new("").unwrap());
}

/// Name of the item `item_id` (null-terminated string, null if unknown/empty).
/// The C++ must copy the string before returning (valid until the next call
/// of this function on the same thread).
#[no_mangle]
pub extern "C" fn factory_item_name(item_id: u16) -> *const c_char {
    catch_unwind(AssertUnwindSafe(|| {
        let name = content::item_registry().id_to_name(item_id);
        if name.is_empty() {
            // Null rather than a dangling pointer (the C++ tests null).
            return std::ptr::null();
        }
        ITEM_NAME_BUFFER.with(|buf| {
            let mut b = buf.borrow_mut();
            *b = CString::new(name).unwrap_or_else(|_| CString::new("").unwrap());
            b.as_ptr()
        })
    }))
    .unwrap_or(std::ptr::null())
}

/// Number of items in the registry (ids 0..count-1).
#[no_mangle]
pub extern "C" fn factory_item_count() -> u32 {
    content::item_registry().len() as u32
}

/// Size of the item ID space (highest id + 1). C++ iterates 0..this to
/// build the id<->name maps, skipping empty entries, because item ids are
/// sparse (raw ore variants at 200-259, gangue at 260) and the entry count
/// would truncate those high ids.
#[no_mangle]
pub extern "C" fn factory_item_id_space() -> u32 {
    content::item_registry().id_space()
}

/// Stack limit for an item id — the single derived source for adapter
/// caches (F03). Returns 0 for an unknown/gap id: 0 is never a valid limit
/// (valid limits are 1..=65535), so a derived C++ cache can reject it
/// instead of fabricating one.
#[no_mangle]
pub extern "C" fn factory_item_stack_max(id: u16) -> u32 {
    content::item_registry().stack_max_of(id).unwrap_or(0)
}

// --- F01: node classification registry (Rust is the classification authority) ---

/// Placeability of a node by exact name (F01 `NodeRegistry`). False for
/// unknown nodes. This is the bridge the native placement adapter consumes
/// (F01 next increment); it replaces ad-hoc C++ placement guessing.
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_node_placeable(name: *const c_char) -> bool {
    if name.is_null() {
        return false;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return false;
    };
    content::node_registry().is_placeable(name)
}

/// Machine type by exact name (F01 `NodeRegistry`) — the replacement for the
/// C++ substring `machineTypeFromNodeName`. Returns 255 for a non-machine or
/// unknown node (matching that function's "unknown" sentinel).
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_node_machine_type(name: *const c_char) -> u8 {
    if name.is_null() {
        return 255;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return 255;
    };
    content::node_registry()
        .machine_type(name)
        .map_or(255, |m| m as u8)
}

/// Full logical-registration info for a node by exact name (F01 step 6 /
/// F05) — the single source the C++ map-event adapter consumes instead of
/// deriving power/fluid/logistics types from name substrings or hardcoding the
/// belt-speed / power production / capacity content values. Role fields are 255
/// when the node has no such role; an unregistered name returns all-none/zero.
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_node_registration_info(name: *const c_char) -> NodeRegInfoPod {
    let mut pod = NodeRegInfoPod {
        machine_type: 255,
        is_belt: false,
        belt_speed: 0,
        power_type: 255,
        power_production: 0,
        power_capacity: 0,
        fluid_type: 255,
        logistics_type: 255,
    };
    if name.is_null() {
        return pod;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return pod;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(info) = content::node_registry().registration_info(name) {
            pod.machine_type = info.machine.map_or(255, |m| m as u8);
            pod.is_belt = info.belt;
            pod.belt_speed = info.belt_speed;
            pod.power_type = info.power.map_or(255, |p| p as u8);
            pod.power_production = info.power_production;
            pod.power_capacity = info.power_capacity;
            pod.fluid_type = info.fluid.map_or(255, |f| f as u8);
            pod.logistics_type = info.logistics.map_or(255, |l| l as u8);
        }
    }));
    pod
}
// Phase 5 — Formspecs UI

use std::cell::RefCell;
use std::ffi::CString;

// Thread-local buffer for the generated formspec string. The returned
// pointer is valid until the next call of this function on the same thread
// — the C++ MUST copy immediately.
thread_local! {
    static FORMSPEC_BUFFER: RefCell<CString> =
        RefCell::new(CString::new("").unwrap());
}

/// Generates the formspec of the node at (x,y,z) and returns a pointer to
/// the string (null if the node has no formspec).
///
/// `node_name`: the node name (copied immediately — it must be
/// null-terminated and valid during the call).
///
/// # Safety
/// `handle` and `node_name` must be valid.
#[no_mangle]
pub unsafe extern "C" fn factory_get_node_formspec(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    node_name: *const c_char,
) -> *const c_char {
    if handle.is_null() || node_name.is_null() {
        return std::ptr::null();
    }
    // Immediate copy of the name (the C++ may free/mutate the buffer after).
    let name = match std::ffi::CStr::from_ptr(node_name).to_str() {
        Ok(s) => s.to_owned(),
        Err(_) => return std::ptr::null(),
    };

    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null();
    };
    let pos = BlockPos { x, y, z };
    catch_unwind(AssertUnwindSafe(
        || match crate::ui::formspec::build_node_formspec(&sim, pos, &name) {
            Some(fs) => FORMSPEC_BUFFER.with(|buf| {
                let mut b = buf.borrow_mut();
                *b = CString::new(fs).unwrap_or_else(|_| CString::new("").unwrap());
                b.as_ptr()
            }),
            None => std::ptr::null(),
        },
    ))
    .unwrap_or(std::ptr::null())
}

/// Handles a factory formspec submission.
///
/// `fields`: "key=value" string separated by '\n' (the C++ serialises the
/// packet's StringMap). Fields understood:
///
/// Machine (phase 5):
/// - "recipe_list=CHG:<idx>" (or "DCL:<idx>"): textlist selection,
///   idx 1-based -> applies the recipe at index idx-1 to the machine.
///
/// Logistics node (phase 5b) — dropdowns in index mode (value =
/// 1-based selection):
/// - Sorter: "sorter_mode=<n>" (1=PassAll, 2=BlockList, 3=AllowList,
///   4=SortByType), "filter0..3=<n>" (1=None, k>=2 -> the k-2nd entry of
///   the registry sorted by id, i.e. sorted_entries()[k-2].id — F03 §4),
///   "sort_out0..2=<n>" (same id mapping, paired with output k).
/// - Splitter: "splitter_mode=<n>" (1=RoundRobin, 2=Priority),
///   "prio0..2=<n>" (1->0, 2->64, 3->128, 4->192, 5->255 — 0 = high).
///
/// Other fields (set_recipe, apply_config, quit, ...) are ignored.
///
/// # Safety
/// `handle` and `fields` must be valid (fields null-terminated).
#[no_mangle]
pub unsafe extern "C" fn factory_handle_formspec_submit(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    fields: *const c_char,
) -> bool {
    if handle.is_null() || fields.is_null() {
        return false;
    }
    let fields_str = match std::ffi::CStr::from_ptr(fields).to_str() {
        Ok(s) => s.to_owned(),
        Err(_) => return false,
    };

    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let pos = BlockPos { x, y, z };
    catch_unwind(AssertUnwindSafe(|| {
        // Logistics node? -> configuration (phase 5b)
        if sim.get_logistics(pos).is_some() {
            return apply_logistics_config(&mut sim, pos, &fields_str);
        }

        // Machine -> recipe selection (phase 5)
        let mut applied = false;
        for line in fields_str.split('\n') {
            if let Some(eq) = line.find('=') {
                let key = &line[..eq];
                let value = &line[eq + 1..];
                if key == "recipe_list" {
                    // Luanti textlist format: "CHG:<idx>" / "DCL:<idx>"
                    // (idx 1-based) — see GUITable::checkEvent.
                    if let Some(colon) = value.find(':') {
                        let kind = &value[..colon];
                        if kind == "CHG" || kind == "DCL" {
                            if let Ok(idx1) = value[colon + 1..].parse::<usize>() {
                                if idx1 >= 1 {
                                    applied = sim.apply_recipe_index(pos, idx1 - 1);
                                }
                            }
                        }
                    }
                }
            }
        }
        applied
    }))
    .unwrap_or(false)
}

/// Parses the logistics configuration fields (index-based dropdowns,
/// 1-based values: 1 = None/first entry). Returns true if a configuration
/// was applied.
fn apply_logistics_config(
    sim: &mut crate::sim::FactorySim,
    pos: BlockPos,
    fields_str: &str,
) -> bool {
    use crate::sim::{SorterMode, SplitterMode};

    // Stepped priorities (prio0..2 dropdowns)
    const PRIO_STEPS: [u8; 5] = [0, 64, 128, 192, 255];

    let mut sorter_mode: Option<u8> = None;
    let mut filter_items: Vec<u16> = Vec::new();
    let mut sort_mappings: Vec<(u16, u8)> = Vec::new();
    let mut splitter_mode: Option<u8> = None;
    let mut priorities: [u8; 4] = [128, 128, 128, 128];

    // F03 §4: dropdown selections map to real item ids through the registry
    // sorted order (selection 1 = None, k>1 = sorted_entries()[k-2]). This
    // replaces the former dense-index assumption (id = n-1), which was wrong
    // for sparse ids and is kept consistent with item_dropdown_items().
    let sorted = content::item_registry().sorted_entries();
    let selection_to_id = |n: u32| -> Option<u16> {
        if n < 2 {
            return None;
        }
        sorted.get(n as usize - 2).map(|e| e.id)
    };

    for line in fields_str.split('\n') {
        let Some(eq) = line.find('=') else { continue };
        let key = &line[..eq];
        let value = &line[eq + 1..];
        let Ok(n) = value.parse::<u32>() else {
            continue;
        };

        match key {
            "sorter_mode" if (1..=4).contains(&n) => sorter_mode = Some((n - 1) as u8),
            "filter0" | "filter1" | "filter2" | "filter3" if n >= 2 => {
                if let Some(id) = selection_to_id(n) {
                    filter_items.push(id);
                }
            }
            "sort_out0" | "sort_out1" | "sort_out2" if n >= 2 => {
                let out_idx: u8 = if key.ends_with('0') {
                    0
                } else if key.ends_with('1') {
                    1
                } else {
                    2
                };
                if let Some(id) = selection_to_id(n) {
                    sort_mappings.push((id, out_idx));
                }
            }
            "splitter_mode" if (1..=2).contains(&n) => splitter_mode = Some((n - 1) as u8),
            "prio0" | "prio1" | "prio2" if (1..=5).contains(&n) => {
                let idx: usize = if key.ends_with('0') {
                    0
                } else if key.ends_with('1') {
                    1
                } else {
                    2
                };
                priorities[idx] = PRIO_STEPS[(n - 1) as usize];
            }
            _ => {}
        }
    }

    // Application: the sorter filter first (it resets the mapping to
    // zero), then the mappings; the splitter next.
    let mut applied = false;
    if let Some(mode) = sorter_mode {
        let sorter_mode = match mode {
            1 => SorterMode::BlockList,
            2 => SorterMode::AllowList,
            3 => SorterMode::SortByType,
            _ => SorterMode::PassAll,
        };
        if let Some(node) = sim.get_logistics_mut(pos) {
            node.set_sorter_filter(sorter_mode, filter_items);
            applied = true;
        }
    }
    if !sort_mappings.is_empty() {
        if let Some(node) = sim.get_logistics_mut(pos) {
            for (item_id, out_idx) in &sort_mappings {
                node.set_sorter_mapping(*item_id, *out_idx);
            }
            applied = true;
        }
    }
    if let Some(mode) = splitter_mode {
        let splitter_mode = if mode == 1 {
            SplitterMode::Priority
        } else {
            SplitterMode::RoundRobin
        };
        if let Some(node) = sim.get_logistics_mut(pos) {
            node.set_splitter_priorities(priorities, splitter_mode);
            applied = true;
        }
    }

    applied
}

/// Synchronises a machine's inventories from the C++ view (node metadata
/// -> Rust). The input/output arrays are buffers of ItemStack (repr(C) — ABI
/// identical to SimItemStackPod on the C++ side; item_id=0 -> empty slot).
///
/// # Safety
/// `handle` valid; `input`/`output` point to buffers of `n_in`/`n_out`
/// valid elements.
#[no_mangle]
pub unsafe extern "C" fn factory_sync_machine_inventories(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    input: *const ItemStack,
    n_in: u32,
    output: *const ItemStack,
    n_out: u32,
) -> bool {
    if handle.is_null() || input.is_null() || output.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let pos = BlockPos { x, y, z };
    let in_slice = std::slice::from_raw_parts(input, n_in as usize);
    let out_slice = std::slice::from_raw_parts(output, n_out as usize);
    catch_unwind(AssertUnwindSafe(|| {
        sim.sync_machine_inventories(pos, in_slice, out_slice)
    }))
    .unwrap_or(false)
}

// Phase 5c — Generic command transport (F02) + feature handlers (F10 step 7)

/// Callback delivering a command response to the C++ transport (F02). Each
/// string is null when absent; the callback copies them before returning (the
/// CStrings are owned by the dispatch call and live only for the synchronous
/// callback).
pub type CommandResponseCallback = extern "C" fn(
    user_data: *mut c_void,
    chat: *const c_char,
    formspec: *const c_char,
    formname: *const c_char,
);

/// Dispatches a `/factuanti_*` command to its registered Rust feature handler
/// (F02 transport). The C++ parses the stock chat command and enforces the
/// feature-declared privilege, then calls this; the response (an optional chat
/// line and/or read-only formspec) is delivered through `callback`. Returns
/// false on a null/invalid handle or argument. A read-only view handler never
/// mutates game state.
///
/// # Safety
/// `handle` must come from `factory_init()`; `command` must be a valid
/// null-terminated string; `args` may be null (treated as empty); `callback`
/// must be a valid function that copies the strings before returning.
#[no_mangle]
pub unsafe extern "C" fn factory_dispatch_command(
    handle: *mut FactoryHandle,
    command: *const c_char,
    args: *const c_char,
    peer_id: u32,
    user_data: *mut c_void,
    callback: Option<CommandResponseCallback>,
) -> bool {
    let Some(sim) = sim_lock(handle) else {
        return false;
    };
    let callback = match callback {
        Some(c) => c,
        None => return false,
    };
    if command.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(command) = std::ffi::CStr::from_ptr(command).to_str() else {
            return false;
        };
        let args = if args.is_null() {
            ""
        } else {
            std::ffi::CStr::from_ptr(args).to_str().unwrap_or("")
        };
        let envelope = crate::command::CommandEnvelope {
            command,
            peer_id,
            args,
        };
        let response = crate::command::dispatch_command(&envelope, &sim);
        // The CStrings are owned by this scope and live for the synchronous
        // callback call; the C++ copies them before returning.
        let chat = response
            .chat
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        let formspec = response
            .formspec
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        let formname = std::ffi::CString::new(response.formname.as_str()).ok();
        callback(
            user_data,
            chat.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            formspec.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            formname.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
        );
        true
    }))
    .unwrap_or(false)
}

// Phase 5b — Logistics nodes (sorters, mergers, splitters)

/// Adds a logistics node. `logistics_type`: 0=Sorter, 1=Merger, 2=Splitter.
/// `param2`: the node facedir (the FRONT face = main output; sorter/splitter
/// outputs are [front, left, right]).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_add_logistics(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    logistics_type: u8,
    param2: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let ltype = match logistics_type {
        0 => crate::sim::LogisticsType::Sorter,
        1 => crate::sim::LogisticsType::Merger,
        2 => crate::sim::LogisticsType::Splitter,
        _ => return false,
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_logistics(BlockPos { x, y, z }, ltype, param2);
    }))
    .is_ok()
}

/// Removes a logistics node. Returns true if it existed.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_remove_logistics(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.remove_logistics(BlockPos { x, y, z })
    }))
    .unwrap_or(false)
}

/// Number of logistics nodes in the simulation.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_logistics_count(handle: *mut FactoryHandle) -> u32 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    sim.logistics_count() as u32
}

/// Configures a sorter's filter. `mode`: 0=PassAll, 1=BlockList, 2=AllowList,
/// 3=SortByType. Resets the sort mapping to zero.
///
/// # Safety
/// `handle` valid; `item_ids` points to `item_count` valid u16.
#[no_mangle]
pub unsafe extern "C" fn factory_set_sorter_filter(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    mode: u8,
    item_ids: *const u16,
    item_count: u8,
) -> bool {
    if item_ids.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let sorter_mode = match mode {
        0 => crate::sim::SorterMode::PassAll,
        1 => crate::sim::SorterMode::BlockList,
        2 => crate::sim::SorterMode::AllowList,
        3 => crate::sim::SorterMode::SortByType,
        _ => return false,
    };
    let ids = std::slice::from_raw_parts(item_ids, item_count as usize).to_vec();
    catch_unwind(AssertUnwindSafe(|| {
        if let Some(node) = sim.get_logistics_mut(BlockPos { x, y, z }) {
            node.set_sorter_filter(sorter_mode, ids);
            true
        } else {
            false
        }
    }))
    .unwrap_or(false)
}

/// Configures a sorter's sort mapping (item -> output index).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_set_sorter_mapping(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    item_id: u16,
    output_idx: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        if let Some(node) = sim.get_logistics_mut(BlockPos { x, y, z }) {
            node.set_sorter_mapping(item_id, output_idx);
            true
        } else {
            false
        }
    }))
    .unwrap_or(false)
}

/// Configures a splitter's priorities. `mode`: 0=RoundRobin, 1=Priority.
/// `priorities`: 4 bytes (0 = high priority).
///
/// # Safety
/// `handle` valid; `priorities` points to 4 valid u8.
#[no_mangle]
pub unsafe extern "C" fn factory_set_splitter_config(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    mode: u8,
    priorities: *const u8,
) -> bool {
    if priorities.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let splitter_mode = match mode {
        0 => crate::sim::SplitterMode::RoundRobin,
        1 => crate::sim::SplitterMode::Priority,
        _ => return false,
    };
    let prio = std::slice::from_raw_parts(priorities, 4);
    let mut prio_array = [128u8; 4];
    prio_array.copy_from_slice(prio);
    catch_unwind(AssertUnwindSafe(|| {
        if let Some(node) = sim.get_logistics_mut(BlockPos { x, y, z }) {
            node.set_splitter_priorities(prio_array, splitter_mode);
            true
        } else {
            false
        }
    }))
    .unwrap_or(false)
}

/// Benchmark: `count` sorters in a grid with filled buffers, `ticks`
/// ticks, returns the AVERAGE duration per tick in seconds (-1.0 on error).
/// Phase 5b criterion: < 5ms for 1000 nodes.
#[no_mangle]
pub extern "C" fn factory_benchmark_logistics(count: u32, ticks: u32) -> f64 {
    use crate::sim::{BeltItem, LogisticsType};

    catch_unwind(AssertUnwindSafe(|| {
        if count == 0 || ticks == 0 {
            return -1.0;
        }
        let mut sim = crate::sim::FactorySim::new(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4),
        );

        // Grid spaced by 4: adjacent targets are empty -> transfers fall
        // into the "chest" case (InventoryPut delta) — we measure process +
        // resolution + delta push.
        for i in 0..count {
            let x = ((i as i32) % 64) * 4;
            let z = ((i as i32) / 64) * 16;
            let pos = BlockPos {
                x: x as i16,
                y: 0,
                z: z as i16,
            };
            sim.add_logistics(pos, LogisticsType::Sorter, 0);
            if let Some(node) = sim.get_logistics_mut(pos) {
                // Buffer filled to the max (8 items)
                for _ in 0..crate::sim::LOGISTICS_MAX_BUFFER {
                    let _ = node.try_input(BeltItem {
                        item_id: 1,
                        count: 1,
                        progress: 0,
                    });
                }
            }
        }

        let start = Instant::now();
        for _ in 0..ticks {
            sim.tick_blocking();
        }
        let elapsed = start.elapsed().as_secs_f64();
        elapsed / ticks as f64
    }))
    .unwrap_or(-1.0)
}

// Phase 6 — Content: time of day, mining, built nodes, extended power

/// Time of day (0.0-1.0) — called by the C++ every step before
/// request_tick (Environment::getTimeOfDayF). Drives solar production
/// (dynamic generators).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_set_time_of_day(handle: *mut FactoryHandle, time_of_day: f32) {
    let Some(mut sim) = sim_lock(handle) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        sim.set_time_of_day(time_of_day);
    }));
}

/// DiscoverOre milestone: an ore was mined (the ore's item_id in the
/// registry). Called by the engine-side mining (phase 6).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_note_ore_mined(handle: *mut FactoryHandle, ore_item_id: u16) {
    let Some(mut sim) = sim_lock(handle) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        sim.note_ore_mined(ore_item_id);
    }));
}

/// BuildMachine milestone: a factory node was placed (the node name).
///
/// # Safety
/// `handle` and `node_name` valid (null-terminated).
#[no_mangle]
pub unsafe extern "C" fn factory_note_node_built(
    handle: *mut FactoryHandle,
    node_name: *const c_char,
) {
    if node_name.is_null() {
        return;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return;
    };
    let name = match std::ffi::CStr::from_ptr(node_name).to_str() {
        Ok(s) => s.to_owned(),
        Err(_) => return,
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        sim.note_node_built(&name);
    }));
}

// Phase 6b — Resource deposits: drill targets

/// Sets a drill's target deposit (phase 6b). Called by the C++ when a drill
/// is placed: the node below is a factuanti:ore_* — the C++ transmits the
/// raw variant (per the deposit's purity), the remaining units and the
/// purity. `ore_item_id` 0 = no deposit under the drill (it stops). Each
/// mining cycle decrements ore_remaining on the Rust side; the C++ mirrors
/// the node meta and replaces it with stone at 0.
///
/// Returns false if the machine does not exist or is not a miner.
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_set_miner_target(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    ore_item_id: u16,
    ore_remaining: u32,
    ore_purity: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.set_miner_target(BlockPos { x, y, z }, ore_item_id, ore_remaining, ore_purity)
    }))
    .unwrap_or(false)
}

// Phase 6b / F07 — Ore deposits: Rust is the single authority for the deposit
// content and rules (definitions, deterministic purity, raw-item mapping and
// the conservative manual-dig plan). C++ keeps only the native storage
// adapter: OreManager registration, the metadata counter read/write and
// applying the plans below. These are static content queries (no simulation
// handle needed), matching the factory_item_name / factory_node_placeable
// convention.

/// Callback invoked for each ore deposit definition during registration.
pub type OreDepositRegisterCallback = extern "C" fn(*const OreDepositPod);

/// Calls the C++ callback for each ore deposit defined in Rust (F07 step 3).
/// Returns the number of deposits emitted. The C++ OreManager registration
/// adapter consumes these; Rust owns the deposit content.
///
/// # Safety
/// `callback` must be a valid C++ function that copies the POD data (including
/// `node_name`) before returning.
#[no_mangle]
pub unsafe extern "C" fn factory_register_ore_deposits(
    callback: Option<OreDepositRegisterCallback>,
) -> u32 {
    let callback = match callback {
        Some(c) => c,
        None => return 0,
    };
    catch_unwind(AssertUnwindSafe(|| {
        let mut count = 0u32;
        for def in content::ores::ORE_DEPOSITS.iter() {
            // The CString outlives the synchronous callback call (built and
            // dropped within each iteration).
            let Ok(node_name) = std::ffi::CString::new(def.node_name) else {
                continue;
            };
            let pod = OreDepositPod {
                node_name: node_name.as_ptr(),
                y_min: def.y_min,
                y_max: def.y_max,
                clust_scarcity: def.clust_scarcity,
                clust_num_ores: def.clust_num_ores,
                clust_size: def.clust_size,
                initial_amount: def.initial_amount,
                purity_weights: def.purity_weights,
            };
            callback(&pod);
            count += 1;
        }
        count
    }))
    .unwrap_or(0)
}

/// Deterministic deposit purity (25/50/75/100 %) from the world seed, the node
/// position and the ore name (F07). Unknown ore returns the normal grade (50).
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_compute_ore_purity(
    seed: u64,
    x: i16,
    y: i16,
    z: i16,
    name: *const c_char,
) -> u8 {
    if name.is_null() {
        return 50;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return 50;
    };
    catch_unwind(AssertUnwindSafe(|| {
        content::ores::compute_ore_purity(seed, x, y, z, name)
    }))
    .unwrap_or(50)
}

// Thread-local buffer for factory_ore_raw_item_name — same contract as
// factory_item_name: the C++ copies the string immediately.
thread_local! {
    static ORE_RAW_NAME_BUFFER: RefCell<CString> =
        RefCell::new(CString::new("").unwrap());
}

/// Raw item name for a deposit and its purity (null-terminated, null when the
/// ore is unknown). Valid until the next call of this function on the same
/// thread.
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_ore_raw_item_name(
    name: *const c_char,
    purity: u8,
) -> *const c_char {
    if name.is_null() {
        return std::ptr::null();
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return std::ptr::null();
    };
    catch_unwind(AssertUnwindSafe(|| {
        match content::ores::raw_item_name(name, purity) {
            Some(n) => ORE_RAW_NAME_BUFFER.with(|buf| {
                let mut b = buf.borrow_mut();
                *b = CString::new(n).unwrap_or_else(|_| CString::new("").unwrap());
                b.as_ptr()
            }),
            None => std::ptr::null(),
        }
    }))
    .unwrap_or(std::ptr::null())
}

/// Plan a conservative manual dig (F07/6b.2). `remaining` is the current
/// native counter, `purity` the deposit grade and `inventory_fits` whether the
/// player main inventory accepts the full yield. The raw drop name is fetched
/// separately via `factory_ore_raw_item_name` (string lifetime).
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_plan_manual_dig(
    remaining: i32,
    purity: u8,
    name: *const c_char,
    inventory_fits: bool,
) -> OreDigPlanPod {
    let mut pod = OreDigPlanPod {
        decision: 0,
        new_remaining: 0,
        exhausts: false,
    };
    if name.is_null() {
        return pod;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return pod;
    };
    let Ok(plan) = catch_unwind(AssertUnwindSafe(|| {
        content::ores::plan_manual_dig(remaining, purity, name, inventory_fits)
    })) else {
        return pod;
    };
    pod.decision = match plan.decision {
        content::ores::OreDigDecision::NotAnOre => 0,
        content::ores::OreDigDecision::Extract => 1,
        content::ores::OreDigDecision::RefuseInventoryFull => 2,
        content::ores::OreDigDecision::RefusedEmpty => 3,
    };
    pod.new_remaining = plan.new_remaining;
    pod.exhausts = plan.exhausts;
    pod
}

/// Deposit units when freshly generated (native metadata initialization).
/// Returns 0 for an unknown ore.
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_ore_initial_amount(name: *const c_char) -> u32 {
    if name.is_null() {
        return 0;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| {
        content::ores::initial_amount(name).unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// Deposit units withdrawn by a single manual dig (tunable content constant,
/// F07/6b.2). Owned by Rust; the C++ adapter reads it for the inventory
/// preflight.
#[no_mangle]
pub extern "C" fn factory_ore_manual_dig_units() -> i32 {
    content::ores::MANUAL_DIG_UNITS
}

/// True when the node name is a Factuanti ore deposit (F07 classification).
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_is_ore_node_name(name: *const c_char) -> bool {
    if name.is_null() {
        return false;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return false;
    };
    content::ores::is_ore_node_name(name)
}
