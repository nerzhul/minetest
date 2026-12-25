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
use crate::sim::{
    BlockPos, FactorySim, ItemStack, MachineType, ManualDigPoststate, MinerExtractPoststate,
    NativeDepositState,
};
use std::os::raw::c_char;
use std::os::raw::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// Opaque handle to the simulation instance.
/// The C++ does not know the internal structure.
pub struct FactoryHandle {
    magic: u32,
    sim: Mutex<FactorySim>,
    /// F08 persistence state (manager + pending batches). LOCK ORDER: always
    /// locked AFTER the sim lock and never before — one order across the whole
    /// FFI surface. The rayon worker never touches either mutex (it works on
    /// clones + Arc queues).
    persistence: Mutex<Option<PersistenceState>>,
    /// F04 `SimWriteTransaction` guard discipline: the owning thread token of
    /// the active write transaction (0 = none). Every `_locked` mutation FFI
    /// fails fast unless this equals the calling thread's token, so an unlocked
    /// or cross-thread mutation attempt can never slip past the drained-batch
    /// boundary. The token is never the simulation/persistence mutex (which are
    /// acquired per call under the guard); it only records ownership.
    write_tx_owner: AtomicU64,
    /// F07 first-use init: the world seed the drained batch feeds to
    /// `deposit_init_candidate` when a deposit is first extracted while still
    /// Uninitialized. Runtime-only (never persisted — the handle is opaque to
    /// C++ and the seed is re-supplied each world load via
    /// `factory_set_world_seed`). `WORLD_SEED_UNSET` means "not supplied yet":
    /// an Uninitialized deposit then fails closed (refused) rather than deriving
    /// a candidate from a wrong seed.
    world_seed: AtomicU64,
}

/// Sentinel for "world seed not yet supplied" (see `FactoryHandle::world_seed`).
/// `u64::MAX` is chosen because a real world seed equal to it is astronomically
/// unlikely, so the sentinel never collides with a genuine seed.
const WORLD_SEED_UNSET: u64 = u64::MAX;

/// Per-thread owner token for the `SimWriteTransaction` guard. Each thread gets
/// a stable, unique non-zero u64 (lazily assigned from a global counter). The
/// address-free counter keeps the token deterministic and never 0.
static NEXT_WRITE_TX_TOKEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static WRITE_TX_TOKEN: u64 = NEXT_WRITE_TX_TOKEN.fetch_add(1, Ordering::Relaxed) + 1;
}

/// The calling thread's write-transaction owner token (never 0).
fn write_tx_token() -> u64 {
    WRITE_TX_TOKEN.with(|t| *t)
}

const FACTORY_MAGIC: u32 = 0xFACC_7709;

/// The F08 persistence state attached to a handle: the world manager plus the
/// single pending prepared batch (at most one, §4.2).
struct PersistenceState {
    manager: PersistenceManager,
    /// The pending prepared batch awaiting `factory_batch_commit_locked`.
    pending: Option<PendingBatch>,
    /// The unresolved prepared batch handed to the caller by recovery
    /// (plan 2), completed by `factory_persistence_finish_prepared`.
    recovery_pending: Option<RecoveryPending>,
}

/// The data of one prepared batch, stashed between prepare and commit (§4.6:
/// the commit references the exact prepared record, delta hash and
/// high-water).
struct PendingBatch {
    batch_id: u64,
    generation: u64,
    base_snapshot_id: u64,
    next_intent_id: u64,
    prepared_record_sha256: [u8; 32],
    /// The canonical Rust delta bytes (replayed into the sim at commit).
    rust_delta: Vec<u8>,
    /// The poststate native manifest advanced by the batch (§4.6).
    poststate_manifest: DurableHashManifest,
    /// Every touched native store with its recorded pre/postimage hashes and
    /// keys. `factory_batch_verify_preimages_locked` re-probes the live stores
    /// against these preimage hashes (the commit-time CAS revalidation): a
    /// mismatch after `prepared` stops mutation and leaves the record prepared
    /// for read-only recovery.
    store_images: Vec<StoreImage>,
    /// DiscoverOre base resource item ids of the drill extractions in this
    /// batch (deduplicated). Fired by `factory_batch_commit_locked` only after
    /// the commit is durable — discovery is reported after an actual
    /// extraction, never after a refusal or a read-only view (guide 11a F07
    /// step 8).
    discover_ores: Vec<u16>,
    /// F07 manual dig: the deposits this batch exhausted (initialized zero
    /// counter). `factory_batch_commit_locked` clears every miner targeting
    /// each of them (`factory_clear_miners_targeting_locked`) once the commit
    /// is durable — an exhausted deposit stops all attached drills.
    exhausted_deposits: Vec<BlockPos>,
}

/// The recovery-resolved prepared batch awaiting `finish_prepared`.
struct RecoveryPending {
    journal_valid_bytes: u64,
    resolution: PreparedResolution,
    /// Every touched store with its recorded postimage hash (§6.1
    /// verification): `factory_prepared_verify_store` checks each live store
    /// against it before the sole commit append.
    verification_stores: Vec<StoreImage>,
}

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
            persistence: Mutex::new(None),
            write_tx_owner: AtomicU64::new(0),
            world_seed: AtomicU64::new(WORLD_SEED_UNSET),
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

/// Supplies the world seed for F07 first-use deposit initialization. The C++
/// adapter calls this once per world load (from `ServerMap::getSeed()`); the
/// drained batch then derives the deterministic init candidate
/// (`deposit_init_candidate`) for a deposit first extracted while still
/// Uninitialized. Runtime-only (never persisted — the seed is re-supplied each
/// load). Until it is called, an Uninitialized deposit fails closed (refused)
/// rather than deriving a candidate from a wrong seed.
///
/// # Safety
/// `handle` must come from `factory_init()` and stay valid.
#[no_mangle]
pub unsafe extern "C" fn factory_set_world_seed(handle: *mut FactoryHandle, seed: u64) {
    if handle.is_null() {
        return;
    }
    let h = &*handle;
    if h.magic != FACTORY_MAGIC {
        return;
    }
    h.world_seed.store(seed, Ordering::SeqCst);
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

/// Registry id of the item `name` (0 when unknown). The adapter capture path
/// maps engine stack names back to registry ids for the canonical store.
///
/// # Safety
/// `name` must be a valid NUL-terminated C string (or null).
#[no_mangle]
pub unsafe extern "C" fn factory_item_id_from_name(name: *const c_char) -> u16 {
    catch_unwind(AssertUnwindSafe(|| {
        if name.is_null() {
            return 0u16;
        }
        let Ok(name) = unsafe { std::ffi::CStr::from_ptr(name) }.to_str() else {
            return 0u16;
        };
        content::item_registry().name_to_id(name)
    }))
    .unwrap_or(0)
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

/// F07 step 1: the single ore-deposit identity resolver, exported for C++.
/// True only when `name` resolves to a known canonical base deposit (or an
/// approved F16 visual stage once those land); unknown names fail closed. This
/// is what replaces the former C++ `factuanti:ore_` prefix check (F07 step
/// 13): a caller that only needs "is this a deposit node" consumes this instead
/// of guessing by prefix.
///
/// # Safety
/// `name` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_is_ore_identity(name: *const c_char) -> bool {
    if name.is_null() {
        return false;
    }
    let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
        return false;
    };
    content::ores::is_ore_identity(name)
}

/// F07 step 2: derive the native deposit-counter state from the four raw
/// metadata fields (each pointer null = the key is absent). Returns
/// 0 = Uninitialized, 1 = Initialized, 2 = Invalid (corrupt). The C++
/// native-storage adapter consumes this to decide whether a deposit is
/// uninitialized (first use initializes it atomically), the storage of record
/// (Initialized), or corrupt (quarantine). The initialized purity/max/remaining
/// are read from the same metadata by the caller; this only classifies.
///
/// # Safety
/// Each pointer must be null or a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_deposit_amount_state(
    ore_type: *const c_char,
    ore_purity: *const c_char,
    ore_max: *const c_char,
    ore_remaining: *const c_char,
) -> i32 {
    // Owned Strings avoid any borrow lifetimes across the FFI boundary.
    unsafe fn field(p: *const c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr(p)
            .to_str()
            .ok()
            .map(|s| s.to_string())
    }
    catch_unwind(AssertUnwindSafe(|| {
        let ot = field(ore_type);
        let op = field(ore_purity);
        let om = field(ore_max);
        let or = field(ore_remaining);
        match content::ores::deposit_amount_from_metadata(
            ot.as_deref(),
            op.as_deref(),
            om.as_deref(),
            or.as_deref(),
        ) {
            content::ores::DepositAmount::Uninitialized => 0,
            content::ores::DepositAmount::Initialized { .. } => 1,
            content::ores::DepositAmount::Invalid => 2,
        }
    }))
    .unwrap_or(2)
}

/// F07 step 2: the depletion tier of a native deposit, derived from the four
/// raw metadata fields (each pointer null = key absent). Returns -1 when there
/// is no authoritative tier (uninitialized or corrupt), else 0 = Stone, 1 =
/// Low, 2 = Medium, 3 = Full (roadmap thresholds under u64 arithmetic). The
/// presentation / native-storage adapter consumes this; it never invents a
/// tier for an absent or corrupt counter.
///
/// # Safety
/// Each pointer must be null or a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn factory_deposit_depletion(
    ore_type: *const c_char,
    ore_purity: *const c_char,
    ore_max: *const c_char,
    ore_remaining: *const c_char,
) -> i32 {
    unsafe fn field(p: *const c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr(p)
            .to_str()
            .ok()
            .map(|s| s.to_string())
    }
    catch_unwind(AssertUnwindSafe(|| {
        let ot = field(ore_type);
        let op = field(ore_purity);
        let om = field(ore_max);
        let or = field(ore_remaining);
        let amount = content::ores::deposit_amount_from_metadata(
            ot.as_deref(),
            op.as_deref(),
            om.as_deref(),
            or.as_deref(),
        );
        match content::ores::deposit_depletion(amount) {
            None => -1,
            Some(content::ores::DepositDepletion::Stone) => 0,
            Some(content::ores::DepositDepletion::Low) => 1,
            Some(content::ores::DepositDepletion::Medium) => 2,
            Some(content::ores::DepositDepletion::Full) => 3,
        }
    }))
    .unwrap_or(-1)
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

// === F08 persistence FFI (guarded boundaries, guide 11a §0.3 / F08 §5) =====
//
// The persistence lifecycle and the drained-batch substrate. Every entry
// point is guarded (magic check + `catch_unwind`) and locks the sim mutex
// FIRST and the persistence mutex second (one documented lock order; the
// C++ callbacks run inside the scope and must never re-enter the FFI).
//
// Store key conventions (adapter-level, documented in factory_persistence.h):
// - map block store key: 12 bytes = 3 × i32 LE block coordinates;
// - per-node nodemeta entries inside a block store use the list/metadata key
//   convention `pos(12 bytes LE i32×3) || 0x00 || field-or-list name`.

use crate::sim::persistence::journal::{CommitPayload, PreparedPayload};
use crate::sim::persistence::manager::{PersistenceManager, RecoveryStatus};
use crate::sim::persistence::manifest::DurableHashManifest;
use crate::sim::persistence::native_store::{
    canonical_store_hash, InventoryList, InventorySlot, ItemMetadata, MapBlockStore, MapNode,
    PlayerList, PlayerStore, StoreImage, StoreImageList, STORE_VERSION,
};
use crate::sim::persistence::operation_results::{
    OperationResult, OperationResults, OP_KIND_CYCLE_COMPLETE, OP_KIND_MANUAL_DIG,
    OP_KIND_MINER_EXTRACT, OP_STATUS_APPLIED, OP_STATUS_INVALID,
};
use crate::sim::persistence::recovery::{poststate_manifest, PreparedResolution, WorldOrigin};
use crate::sim::persistence::rust_delta::{DeltaSection, RustDelta};
use crate::sim::persistence::sections::{MachineRecord, MachinesSection, MACHINES_SECTION_VERSION};
use crate::sim::persistence::snapshot_payload::{SectionData, SECTION_MACHINE_PROGRESS};
use crate::sim::persistence::PersistenceError;
use crate::types::{
    FactoryBatchOpPod, FactoryBatchPrepareOutPod, FactoryInvWritePod, FactoryInventoryVetoPod,
    FactoryMetaWritePod, FactoryPersistenceStatusPod, FactoryPlayerWritePod, FactoryRawListPod,
    FactoryRawMapBlockPod, FactoryRawMetaPod, FactoryRawNodePod, FactoryRawPlayerPod,
    FactoryRawSlotPod, FactoryRecoverOutPod, FactoryStoreApplierFn, FactoryStoreProviderFn,
    FactoryStoreRefPod,
};

/// Prepare-result statuses (FactoryBatchPrepareOutPod.status).
const PREP_STATUS_OK: u32 = 0;
const PREP_STATUS_REFUSED: u32 = 1;
const PREP_STATUS_READ_ONLY: u32 = 2;
const PREP_STATUS_CAP: u32 = 3;
const PREP_STATUS_INVALID: u32 = 4;
const PREP_STATUS_NOT_INITIALIZED: u32 = 5;
const PREP_STATUS_INTERNAL: u32 = 6;
/// F04 guard discipline: the call was made without the active
/// SimWriteTransaction owned by the calling thread (fail fast).
const PREP_STATUS_NO_TRANSACTION: u32 = 7;

/// General FFI statuses (recover/finish/save/checkpoint/status calls).
const PERSIST_STATUS_OK: u32 = 0;
const PERSIST_STATUS_INVALID: u32 = 1;
const PERSIST_STATUS_INTERNAL: u32 = 2;
const PERSIST_STATUS_READ_ONLY: u32 = 3;
const PERSIST_STATUS_CAP: u32 = 4;
const PERSIST_STATUS_NOT_INITIALIZED: u32 = 5;
/// F04 guard discipline: the call was made without the active
/// SimWriteTransaction owned by the calling thread (fail fast).
const PERSIST_STATUS_NO_TRANSACTION: u32 = 6;
/// Commit-time CAS revalidation: a touched store's live canonical hash no
/// longer matches its recorded preimage (native changed after `prepared`).
const PERSIST_STATUS_CAS_MISMATCH: u32 = 7;

/// The dual lock guard pair: the sim mutex FIRST, the persistence mutex
/// second (one documented lock order across the whole FFI surface).
type DualGuards<'a> = (
    MutexGuard<'a, FactorySim>,
    MutexGuard<'a, Option<PersistenceState>>,
);

/// Lock the sim AND persistence state in the documented order (sim first).
/// Returns `None` on null/invalid/poison.
///
/// # Safety
/// `handle` must come from `factory_init` (or null).
unsafe fn dual_lock(handle: *mut FactoryHandle) -> Option<DualGuards<'static>> {
    if handle.is_null() {
        return None;
    }
    let h = &*handle;
    if h.magic != FACTORY_MAGIC {
        return None;
    }
    // The guards' lifetime is tied to the handle pointer; transmuting the
    // anonymous lifetime is safe because the handle outlives the call (the
    // C++ owns it) and no other code can drop it mid-scope (factory_destroy
    // requires quiescence, guide F04 §7).
    let sim = h.sim.lock().ok()?;
    let persistence = h.persistence.lock().ok()?;
    Some(unsafe {
        (
            std::mem::transmute::<MutexGuard<'_, FactorySim>, MutexGuard<'static, FactorySim>>(sim),
            std::mem::transmute::<
                MutexGuard<'_, Option<PersistenceState>>,
                MutexGuard<'static, Option<PersistenceState>>,
            >(persistence),
        )
    })
}

// === F04 SimWriteTransaction guard discipline (§F04 step 1 / §4) ============
//
// A write transaction is the locked scope a drained batch runs in. The C++
// adapter opens it AFTER holding `EnvAutoLock` (lock order: engine environment
// first, Rust side second) and closes it BEFORE releasing `EnvAutoLock`
// (reverse order). The guard records the owning thread; every `_locked`
// mutation FFI fails fast unless the calling thread owns the active transaction,
// so an unlocked or cross-thread mutation attempt is refused on every thread.
// Startup/no-guard registration is explicit and is never a mutation path.

/// Open the write transaction on `handle` for the calling thread. Requires the
/// caller to already hold the engine `EnvAutoLock` (C++ contract; Rust records
/// ownership and enforces the `_locked` boundary). At most one transaction is
/// active per handle: a nested or cross-thread `begin` fails.
///
/// Returns true when the transaction is open for the calling thread.
///
/// # Safety
/// `handle` from `factory_init` (or null).
#[no_mangle]
pub unsafe extern "C" fn factory_write_transaction_begin(handle: *mut FactoryHandle) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return false;
        }
        let h = &*handle;
        if h.magic != FACTORY_MAGIC {
            return false;
        }
        let token = write_tx_token();
        // CAS 0 -> token: at most one active transaction per handle. A second
        // begin (nested on the same thread, or a different thread) loses the
        // race and fails fast.
        h.write_tx_owner
            .compare_exchange(0, token, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }))
    .unwrap_or(false)
}

/// Close the write transaction on `handle`. Only the owning thread may close
/// it; a mismatched `end` fails and leaves the transaction (the caller must not
/// proceed to release `EnvAutoLock` over an open guard it does not own).
///
/// Returns true when the transaction was closed by its owner.
///
/// # Safety
/// `handle` from `factory_init` (or null).
#[no_mangle]
pub unsafe extern "C" fn factory_write_transaction_end(handle: *mut FactoryHandle) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return false;
        }
        let h = &*handle;
        if h.magic != FACTORY_MAGIC {
            return false;
        }
        let token = write_tx_token();
        h.write_tx_owner
            .compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }))
    .unwrap_or(false)
}

/// True when the calling thread currently owns the active write transaction of
/// `handle`. Every `_locked` mutation FFI requires this and fails fast otherwise.
///
/// # Safety
/// `handle` from `factory_init` (or null).
unsafe fn write_transaction_active(handle: *mut FactoryHandle) -> bool {
    if handle.is_null() {
        return false;
    }
    let h = &*handle;
    if h.magic != FACTORY_MAGIC {
        return false;
    }
    h.write_tx_owner.load(Ordering::Acquire) == write_tx_token()
}

/// Canonicalize a raw C++ store capture into the §4.4 canonical form.
/// Returns `None` when the class is unknown or a pointer/count is invalid.
///
/// # Safety
/// `map_block`/`player` must be valid PODs whose internal pointers are valid
/// for `count` elements during this call (the C++ owns the buffers).
unsafe fn canonicalize_raw_store(
    store_class: u32,
    map_block: *const FactoryRawMapBlockPod,
    player: *const FactoryRawPlayerPod,
) -> Option<Vec<u8>> {
    const STORE_CLASS_MAP: u32 = 0;
    const STORE_CLASS_PLAYER: u32 = 1;

    type RawLists = Vec<(Vec<u8>, u32, Vec<InventorySlot>)>;
    let raw_lists = |pod_lists: *const FactoryRawListPod, list_count: u32| -> Option<RawLists> {
        if list_count == 0 {
            return Some(Vec::new());
        }
        if pod_lists.is_null() {
            return None;
        }
        let src = std::slice::from_raw_parts(pod_lists, list_count as usize);
        let mut out = Vec::with_capacity(src.len());
        for l in src {
            if l.name.is_null() {
                return None;
            }
            let name = std::slice::from_raw_parts(l.name, l.name_len as usize).to_vec();
            let mut slots = Vec::new();
            if l.slot_count > 0 {
                if l.slots.is_null() {
                    return None;
                }
                let slot_src = std::slice::from_raw_parts(l.slots, l.slot_count as usize);
                for s in slot_src {
                    slots.push(InventorySlot {
                        slot_index: s.slot_index,
                        item_id: s.item_id,
                        count: s.count,
                        item_metadata: ItemMetadata::default(),
                    });
                }
            }
            out.push((name, l.list_size, slots));
        }
        Some(out)
    };

    if store_class == STORE_CLASS_MAP {
        if map_block.is_null() {
            return None;
        }
        let pod = &*map_block;
        let mut nodes = Vec::new();
        if pod.node_count > 0 {
            if pod.nodes.is_null() {
                return None;
            }
            let src = std::slice::from_raw_parts(pod.nodes, pod.node_count as usize);
            for n in src {
                nodes.push(MapNode {
                    content_id: n.content_id,
                    param1: n.param1,
                    param2: n.param2,
                });
            }
        }
        let mut metadata = Vec::new();
        if pod.metadata_count > 0 {
            if pod.metadata.is_null() {
                return None;
            }
            let src = std::slice::from_raw_parts(pod.metadata, pod.metadata_count as usize);
            for m in src {
                if m.key.is_null() || m.value.is_null() {
                    return None;
                }
                metadata.push((
                    std::slice::from_raw_parts(m.key, m.key_len as usize).to_vec(),
                    std::slice::from_raw_parts(m.value, m.value_len as usize).to_vec(),
                ));
            }
        }
        let lists = raw_lists(pod.lists, pod.list_count)?;
        let inventory_lists = lists
            .into_iter()
            .map(|(name, _size, slots)| InventoryList { name, slots })
            .collect();
        let store = MapBlockStore {
            version: STORE_VERSION,
            nodes,
            metadata,
            inventory_lists,
        };
        store.canonical_bytes().ok()
    } else if store_class == STORE_CLASS_PLAYER {
        if player.is_null() {
            return None;
        }
        let pod = &*player;
        let lists = raw_lists(pod.lists, pod.list_count)?;
        let touched_lists = lists
            .into_iter()
            .map(|(name, list_size, slots)| PlayerList {
                name,
                list_size,
                touched_slots: slots,
            })
            .collect();
        let store = PlayerStore {
            version: STORE_VERSION,
            touched_lists,
        };
        store.canonical_bytes().ok()
    } else {
        None
    }
}

/// Build the live native-store probe from the C++ provider callback. A null
/// provider makes every store unreadable (fail-closed probing).
unsafe fn make_probe(
    provider: Option<FactoryStoreProviderFn>,
    provider_user_data: *mut c_void,
) -> impl Fn(u32, &[u8]) -> Option<Vec<u8>> {
    move |class: u32, key: &[u8]| -> Option<Vec<u8>> {
        let provider = provider?;
        let mut map_out = FactoryRawMapBlockPod {
            nodes: std::ptr::null(),
            node_count: 0,
            metadata: std::ptr::null(),
            metadata_count: 0,
            lists: std::ptr::null(),
            list_count: 0,
        };
        let mut player_out = FactoryRawPlayerPod {
            lists: std::ptr::null(),
            list_count: 0,
        };
        let ok = provider(
            class,
            key.as_ptr(),
            key.len() as u32,
            &mut map_out,
            &mut player_out,
            provider_user_data,
        );
        if ok == 0 {
            return None;
        }
        canonicalize_raw_store(class, &map_out, &player_out)
    }
}

/// The canonical list name for a nodemeta inventory list inside a block
/// store: `pos(12 bytes LE i32×3) || 0x00 || list name` (the adapter's
/// documented convention; one block store carries every node's lists).
/// The position fields are widened to i32 so the key is exactly 12 bytes —
/// the C++ adapter writes the same convention.
fn block_store_list_name(pos: BlockPos, list: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(13 + list.len());
    key.extend_from_slice(&i32::from(pos.x).to_le_bytes());
    key.extend_from_slice(&i32::from(pos.y).to_le_bytes());
    key.extend_from_slice(&i32::from(pos.z).to_le_bytes());
    key.push(0x00);
    key.extend_from_slice(list.as_bytes());
    key
}

/// The map block store key for a position: 12 bytes = 3 × i32 LE block
/// coordinates (floor division by 16, negative-safe). The block coordinates
/// are i32 (a block index range exceeds i16 after widening the node
/// positions), matching the C++ adapter's `blockToKey`.
fn block_store_key(pos: BlockPos) -> Vec<u8> {
    let bx = i32::from(pos.x).div_euclid(16);
    let by = i32::from(pos.y).div_euclid(16);
    let bz = i32::from(pos.z).div_euclid(16);
    let mut key = Vec::with_capacity(12);
    key.extend_from_slice(&bx.to_le_bytes());
    key.extend_from_slice(&by.to_le_bytes());
    key.extend_from_slice(&bz.to_le_bytes());
    key
}

/// F07: read the native finite-counter state of the deposit at
/// `deposit_pos` from the map block store that contains it. Each metadata
/// field is extracted as its raw string value (the engine stores integers as
/// decimal strings via `metaSetInt`); an absent key yields `None`. Returns
/// `None` when the store is unreadable — the caller fails closed (never
/// fabricates a counter). The single `deposit_amount_from_metadata` authority
/// classifies the result downstream.
fn read_deposit_native(
    probe: &impl Fn(u32, &[u8]) -> Option<Vec<u8>>,
    deposit_pos: BlockPos,
) -> Option<NativeDepositState> {
    let key = block_store_key(deposit_pos);
    let preimage = probe(0, &key)?;
    let store = MapBlockStore::from_canonical_bytes(&preimage).ok()?;
    let field = |name: &str| -> Option<String> {
        let meta_key = block_store_list_name(deposit_pos, name);
        store
            .metadata
            .iter()
            .find(|(k, _)| *k == meta_key)
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
    };
    Some(NativeDepositState {
        ore_type: field("ore_type"),
        ore_purity: field("ore_purity"),
        ore_max: field("ore_max"),
        ore_remaining: field("ore_remaining"),
    })
}

/// Parse a fixed-buffer batch-op field (player key / ore name) into a `Vec`,
/// failing closed when the length is 0 or exceeds the buffer capacity — a
/// truncated player key or ore name would alias another player or misresolve
/// the deposit identity, so it is never accepted.
fn parse_op_field(buf: &[u8], len: u32, cap: usize) -> Option<Vec<u8>> {
    let n = usize::try_from(len).ok()?;
    if n == 0 || n > cap {
        return None;
    }
    Some(buf[..n].to_vec())
}

/// Push one deposit metadata field write (key/value are NUL-terminated in the
/// fixed POD buffers; `value_len` is the payload byte count). Shared by the
/// miner-extraction and manual-dig deposit counter poststate writes.
fn push_meta_field(
    meta_writes: &mut Vec<FactoryMetaWritePod>,
    deposit_pos: BlockPos,
    field: &str,
    value_str: &str,
) {
    let mut key = [0u8; 16];
    let kb = field.as_bytes();
    key[..kb.len().min(15)].copy_from_slice(&kb[..kb.len().min(15)]);
    let mut value = [0u8; 32];
    let vb = value_str.as_bytes();
    let n = vb.len().min(31);
    value[..n].copy_from_slice(&vb[..n]);
    meta_writes.push(FactoryMetaWritePod {
        x: deposit_pos.x,
        y: deposit_pos.y,
        z: deposit_pos.z,
        _pad: 0,
        key,
        value,
        value_len: n as u32,
        _pad2: 0,
    });
}

/// F07 manual dig: read the player's COMPLETE inventory snapshot through the
/// provider (store class 1, key = canonical player id). Returns `None` when
/// the store is unreadable or undecodable — the caller fails closed (never
/// fabricates an inventory).
fn read_player_inventory(
    probe: &impl Fn(u32, &[u8]) -> Option<Vec<u8>>,
    player_key: &[u8],
) -> Option<PlayerStore> {
    let preimage = probe(1, player_key)?;
    PlayerStore::from_canonical_bytes(&preimage).ok()
}

/// Attach a persistence manager to a world path (F08 §5 step 1). Call once
/// per handle before any persistence/batch operation.
///
/// # Safety
/// `handle` from `factory_init`; `world_path` a valid NUL-terminated UTF-8
/// path. The callback-free call cannot re-enter the FFI.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_init(
    handle: *mut FactoryHandle,
    world_path: *const c_char,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || world_path.is_null() {
            return false;
        }
        let Ok(path) = std::ffi::CStr::from_ptr(world_path).to_str() else {
            return false;
        };
        let Some((_sim, mut persistence)) = dual_lock(handle) else {
            return false;
        };
        let mut slot = persistence.take().unwrap_or_else(|| PersistenceState {
            manager: PersistenceManager::new(std::path::PathBuf::new()),
            pending: None,
            recovery_pending: None,
        });
        slot.manager = PersistenceManager::new(std::path::PathBuf::from(path));
        slot.pending = None;
        slot.recovery_pending = None;
        *persistence = Some(slot);
        true
    }))
    .unwrap_or(false)
}

/// Startup recovery (F08 §5 step 8 / §6.1): run the decision engine BEFORE
/// any new mutation. `origin`: 0 = proven-new world, 1 = existing/unknown.
/// `provider`: the C++ live-store probe (null = every store unreadable).
///
/// The Loaded plan is applied to the simulation inside this call (snapshot
/// sections + committed deltas); the Prepared plan is completed through
/// `factory_prepared_apply` + `factory_persistence_finish_prepared`.
///
/// Returns: 0 ok, 1 invalid args, 2 internal, 3 read-only, 4 cap,
/// 5 not initialized.
///
/// # Safety
/// `handle`/`out` valid; the provider callback runs inside the locked scope
/// and must not re-enter the FFI.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_recover(
    handle: *mut FactoryHandle,
    origin: u32,
    provider: Option<FactoryStoreProviderFn>,
    provider_user_data: *mut c_void,
    out: *mut FactoryRecoverOutPod,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || out.is_null() {
            return PERSIST_STATUS_INVALID;
        }
        let world_origin = match origin {
            0 => WorldOrigin::ProvenNew,
            1 => WorldOrigin::Existing,
            _ => return PERSIST_STATUS_INVALID,
        };
        let Some((mut sim, mut persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let probe = make_probe(provider, provider_user_data);
        match slot.manager.recover(world_origin, &probe) {
            Ok(outcome) => {
                let out_pod = &mut *out;
                std::ptr::write_bytes(
                    (out_pod as *mut FactoryRecoverOutPod).cast::<u8>(),
                    0,
                    std::mem::size_of::<FactoryRecoverOutPod>(),
                );
                match outcome.status {
                    RecoveryStatus::Fresh => {
                        out_pod.plan = 0;
                    }
                    RecoveryStatus::Loaded {
                        snapshot,
                        deltas,
                        next_intent_id,
                        committed_through_batch,
                    } => {
                        // Apply the loaded state: snapshot sections first,
                        // then the committed deltas in batch order (complete
                        // poststates — application is an idempotent
                        // overwrite, never a duplication).
                        let mut machines_applied = 0u32;
                        let mut machines_created = 0u32;
                        let mut belts_applied = 0u32;
                        let mut belts_created = 0u32;
                        let mut logistics_applied = 0u32;
                        let mut power_applied = 0u32;
                        let mut fluid_applied = 0u32;
                        let mut progression_applied = 0u8;
                        if let Some(snapshot) = &snapshot {
                            if let Ok(report) = sim.restore_persistence_sections(&snapshot.sections)
                            {
                                machines_applied = report.machines_applied as u32;
                                machines_created = report.machines_created as u32;
                                belts_applied = report.belts_applied as u32;
                                belts_created = report.belts_created as u32;
                                logistics_applied = report.logistics_applied as u32;
                                power_applied = report.power_applied as u32;
                                fluid_applied = report.fluid_applied as u32;
                                progression_applied = u8::from(report.progression_applied);
                            }
                        }
                        for delta in &deltas {
                            let sections: Vec<SectionData> = delta
                                .sections
                                .iter()
                                .map(|s| SectionData {
                                    section_id: s.section_id,
                                    version: s.version,
                                    bytes: s.bytes.clone(),
                                })
                                .collect();
                            if let Ok(report) = sim.restore_persistence_sections(&sections) {
                                machines_applied =
                                    machines_applied.saturating_add(report.machines_applied as u32);
                                machines_created =
                                    machines_created.saturating_add(report.machines_created as u32);
                                belts_applied =
                                    belts_applied.saturating_add(report.belts_applied as u32);
                                belts_created =
                                    belts_created.saturating_add(report.belts_created as u32);
                                logistics_applied = logistics_applied
                                    .saturating_add(report.logistics_applied as u32);
                                power_applied =
                                    power_applied.saturating_add(report.power_applied as u32);
                                fluid_applied =
                                    fluid_applied.saturating_add(report.fluid_applied as u32);
                                progression_applied = progression_applied
                                    .saturating_add(u8::from(report.progression_applied));
                            }
                        }
                        sim.note_intents_completed(next_intent_id);
                        out_pod.plan = 1;
                        out_pod.next_intent_id = next_intent_id;
                        out_pod.committed_through_batch = committed_through_batch;
                        out_pod.machines_applied = machines_applied;
                        out_pod.machines_created = machines_created;
                        out_pod.belts_applied = belts_applied;
                        out_pod.belts_created = belts_created;
                        out_pod.logistics_applied = logistics_applied;
                        out_pod.power_applied = power_applied;
                        out_pod.fluid_applied = fluid_applied;
                        out_pod.progression_applied = progression_applied;
                    }
                    RecoveryStatus::Prepared {
                        journal_valid_bytes,
                        resolution,
                        verification_stores,
                    } => {
                        out_pod.plan = 2;
                        out_pod.journal_valid_bytes = journal_valid_bytes;
                        out_pod.verification_store_count = verification_stores.len() as u32;
                        slot.recovery_pending = Some(RecoveryPending {
                            journal_valid_bytes,
                            resolution: resolution.clone(),
                            verification_stores,
                        });
                        match &resolution {
                            PreparedResolution::RollForward { stores, commit } => {
                                out_pod.prepared_resolution = 0;
                                out_pod.prepared_store_count = stores.len() as u32;
                                out_pod.next_intent_id = commit.next_intent_id;
                            }
                            PreparedResolution::CommitOnly { commit } => {
                                out_pod.prepared_resolution = 1;
                                out_pod.next_intent_id = commit.next_intent_id;
                            }
                        }
                    }
                    RecoveryStatus::Quarantined { reason } => {
                        out_pod.plan = 3;
                        out_pod.quarantine_reason = reason.discriminant();
                    }
                }
                PERSIST_STATUS_OK
            }
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(PersistenceError::CapExceeded) => PERSIST_STATUS_CAP,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Apply one roll-forward store's postimage (recovery plan 2): Rust decodes
/// the store's canonical postimage, writes its expected domain-separated
/// hash (§4.4) to `out_postimage_hash` (32 bytes, for readback verification)
/// and hands the raw engine fields to the `applier` callback during the
/// call. Returns 1 applied, 0 failed.
///
/// # Safety
/// `handle` valid; the applier runs inside the locked scope and must not
/// re-enter the FFI; `user_data` is the caller's context.
#[no_mangle]
pub unsafe extern "C" fn factory_prepared_apply(
    handle: *mut FactoryHandle,
    store_index: u32,
    applier: Option<FactoryStoreApplierFn>,
    user_data: *mut c_void,
    out_postimage_hash: *mut u8,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(applier) = applier else {
            return 0;
        };
        let Some((_sim, persistence)) = dual_lock(handle) else {
            return 0;
        };
        let Some(slot) = persistence.as_ref() else {
            return 0;
        };
        let Some(recovery) = slot.recovery_pending.as_ref() else {
            return 0;
        };
        let PreparedResolution::RollForward { stores, .. } = &recovery.resolution else {
            return 0;
        };
        let Some(image) = stores.get(store_index as usize) else {
            return 0;
        };
        // The expected postimage hash for readback verification (§4.4).
        if !out_postimage_hash.is_null() {
            std::ptr::copy_nonoverlapping(image.postimage_sha256.as_ptr(), out_postimage_hash, 32);
        }
        // Decode the canonical postimage and hand raw fields to C++.
        if image.store_class == 0 {
            let Ok(store) = MapBlockStore::from_canonical_bytes(&image.postimage) else {
                return 0;
            };
            let nodes: Vec<FactoryRawNodePod> = store
                .nodes
                .iter()
                .map(|n| FactoryRawNodePod {
                    content_id: n.content_id,
                    param1: n.param1,
                    param2: n.param2,
                    _pad: 0,
                })
                .collect();
            let metadata: Vec<FactoryRawMetaPod> = store
                .metadata
                .iter()
                .map(|(k, v)| FactoryRawMetaPod {
                    key: k.as_ptr(),
                    key_len: k.len() as u32,
                    value: v.as_ptr(),
                    value_len: v.len() as u32,
                })
                .collect();
            // Names + slots must outlive the POD construction: keep owned
            // buffers alive for the whole call.
            let list_names: Vec<Vec<u8>> = store
                .inventory_lists
                .iter()
                .map(|l| l.name.clone())
                .collect();
            let list_slots: Vec<Vec<FactoryRawSlotPod>> = store
                .inventory_lists
                .iter()
                .map(|l| {
                    l.slots
                        .iter()
                        .map(|s| FactoryRawSlotPod {
                            slot_index: s.slot_index,
                            item_id: s.item_id,
                            count: s.count,
                            _pad: 0,
                        })
                        .collect()
                })
                .collect();
            let lists: Vec<FactoryRawListPod> = store
                .inventory_lists
                .iter()
                .enumerate()
                .map(|(i, l)| FactoryRawListPod {
                    name: list_names[i].as_ptr(),
                    name_len: list_names[i].len() as u32,
                    list_size: l.slots.len() as u32,
                    slot_count: list_slots[i].len() as u32,
                    slots: list_slots[i].as_ptr(),
                })
                .collect();
            let map_pod = FactoryRawMapBlockPod {
                nodes: nodes.as_ptr(),
                node_count: nodes.len() as u32,
                metadata: metadata.as_ptr(),
                metadata_count: metadata.len() as u32,
                lists: lists.as_ptr(),
                list_count: lists.len() as u32,
            };
            let empty_player = FactoryRawPlayerPod {
                lists: std::ptr::null(),
                list_count: 0,
            };
            u32::from(applier(
                image.store_class,
                image.key.as_ptr(),
                image.key.len() as u32,
                &map_pod,
                &empty_player,
                user_data,
            ))
        } else {
            let Ok(store) = PlayerStore::from_canonical_bytes(&image.postimage) else {
                return 0;
            };
            let list_names: Vec<Vec<u8>> =
                store.touched_lists.iter().map(|l| l.name.clone()).collect();
            let list_slots: Vec<Vec<FactoryRawSlotPod>> = store
                .touched_lists
                .iter()
                .map(|l| {
                    l.touched_slots
                        .iter()
                        .map(|s| FactoryRawSlotPod {
                            slot_index: s.slot_index,
                            item_id: s.item_id,
                            count: s.count,
                            _pad: 0,
                        })
                        .collect()
                })
                .collect();
            let lists: Vec<FactoryRawListPod> = store
                .touched_lists
                .iter()
                .enumerate()
                .map(|(i, l)| FactoryRawListPod {
                    name: list_names[i].as_ptr(),
                    name_len: list_names[i].len() as u32,
                    list_size: l.list_size,
                    slot_count: list_slots[i].len() as u32,
                    slots: list_slots[i].as_ptr(),
                })
                .collect();
            let player_pod = FactoryRawPlayerPod {
                lists: lists.as_ptr(),
                list_count: lists.len() as u32,
            };
            let empty_map = FactoryRawMapBlockPod {
                nodes: std::ptr::null(),
                node_count: 0,
                metadata: std::ptr::null(),
                metadata_count: 0,
                lists: std::ptr::null(),
                list_count: 0,
            };
            u32::from(applier(
                image.store_class,
                image.key.as_ptr(),
                image.key.len() as u32,
                &empty_map,
                &player_pod,
                user_data,
            ))
        }
    }))
    .unwrap_or(0)
}

/// Verify one touched store of the recovery-resolved prepared batch against
/// its recorded postimage hash (§6.1 "verify hashes/readback, then commit"):
/// the live store is captured through `provider`, canonicalized, hashed and
/// compared. `*out_match` receives 1 when the live store matches the
/// recorded postimage. Returns 0 ok, 1 invalid args, 2 internal,
/// 5 not initialized.
///
/// # Safety
/// `handle` valid; the provider runs inside the locked scope and must not
/// re-enter the FFI; `out_match` writable.
#[no_mangle]
pub unsafe extern "C" fn factory_prepared_verify_store(
    handle: *mut FactoryHandle,
    store_index: u32,
    provider: Option<FactoryStoreProviderFn>,
    provider_user_data: *mut c_void,
    out_match: *mut u8,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || out_match.is_null() {
            return PERSIST_STATUS_INVALID;
        }
        *out_match = 0;
        let Some((_sim, persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_ref() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let Some(recovery) = slot.recovery_pending.as_ref() else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(image) = recovery.verification_stores.get(store_index as usize) else {
            return PERSIST_STATUS_INVALID;
        };
        let probe = make_probe(provider, provider_user_data);
        let Some(live) = probe(image.store_class, &image.key) else {
            // Unreadable: never guessed — the caller treats a 0 match as
            // verification failure and must not commit.
            return PERSIST_STATUS_OK;
        };
        let Ok(hash) = canonical_store_hash(image.store_class, &live) else {
            return PERSIST_STATUS_OK;
        };
        if hash == image.postimage_sha256 {
            *out_match = 1;
        }
        PERSIST_STATUS_OK
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Complete the recovery-resolved prepared batch: truncate any non-durable
/// journal tail, append the sole committed record, apply the Rust delta.
/// Call after every roll-forward apply + grouped durable save + readback
/// verification (or, for commit-only, after verification). Returns: 0 ok,
/// 1 invalid, 2 internal, 3 read-only, 5 not initialized.
///
/// # Safety
/// `handle` from `factory_init`.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_finish_prepared(handle: *mut FactoryHandle) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some((mut sim, mut persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let Some(recovery) = slot.recovery_pending.take() else {
            return PERSIST_STATUS_INVALID;
        };
        let commit_spec = match &recovery.resolution {
            PreparedResolution::RollForward { commit, .. } => commit,
            PreparedResolution::CommitOnly { commit } => commit,
        };
        match slot
            .manager
            .finish_prepared(recovery.journal_valid_bytes, &recovery.resolution)
        {
            Ok(()) => {
                // Apply the resolved batch's Rust delta to the simulation.
                let sections: Vec<SectionData> = commit_spec
                    .rust_delta
                    .sections
                    .iter()
                    .map(|s| SectionData {
                        section_id: s.section_id,
                        version: s.version,
                        bytes: s.bytes.clone(),
                    })
                    .collect();
                let _ = sim.restore_persistence_sections(&sections);
                sim.note_intents_completed(commit_spec.next_intent_id);
                PERSIST_STATUS_OK
            }
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Save a snapshot of the current committed Rust state (§5 step 2): capture
/// the sections, write atomically under the 32 MiB cap. Returns the snapshot
/// ID through `out_snapshot_id`; 0 ok, 2 internal, 3 read-only,
/// 5 not initialized.
///
/// # Safety
/// `handle` valid; `out_snapshot_id` writable.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_save_snapshot(
    handle: *mut FactoryHandle,
    out_snapshot_id: *mut u64,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if out_snapshot_id.is_null() {
            return PERSIST_STATUS_INVALID;
        }
        let Some((sim, mut persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        if slot.manager.is_read_only() {
            return PERSIST_STATUS_READ_ONLY;
        }
        let Ok(sections) = sim.capture_persistence_sections() else {
            return PERSIST_STATUS_INTERNAL;
        };
        let manifest = slot.manager.current_manifest().clone();
        let committed_through = slot.manager.committed_through_batch();
        let next_intent = slot.manager.next_intent_id();
        match slot
            .manager
            .save_snapshot(sections, &manifest, committed_through, next_intent)
        {
            Ok((snapshot_id, _hash)) => {
                *out_snapshot_id = snapshot_id;
                PERSIST_STATUS_OK
            }
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Maybe run the 60 s / 8 MiB checkpoint (§5 step 7): capture the sections,
/// write the new snapshot, atomically replace the journal with the compacted
/// image. Returns 1 when a checkpoint ran, 0 when deferred, 3 read-only,
/// 5 not initialized.
///
/// # Safety
/// `handle` from `factory_init`.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_maybe_checkpoint(handle: *mut FactoryHandle) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some((sim, mut persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        if slot.manager.is_read_only() {
            return PERSIST_STATUS_READ_ONLY;
        }
        let Ok(sections) = sim.capture_persistence_sections() else {
            return PERSIST_STATUS_INTERNAL;
        };
        let manifest = slot.manager.current_manifest().clone();
        match slot
            .manager
            .maybe_checkpoint(sections, &manifest, std::time::Instant::now())
        {
            Ok(true) => 1,
            Ok(false) => 0,
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// The persistence status (diagnostics/logging). Returns 0 ok, 1 invalid,
/// 5 not initialized.
///
/// # Safety
/// `handle` valid; `out` writable.
#[no_mangle]
pub unsafe extern "C" fn factory_persistence_status(
    handle: *mut FactoryHandle,
    out: *mut FactoryPersistenceStatusPod,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return PERSIST_STATUS_INVALID;
        }
        let Some((_sim, persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_ref() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let out_pod = &mut *out;
        out_pod.read_only = u8::from(slot.manager.is_read_only());
        out_pod.quarantine_reason = slot
            .manager
            .quarantine_reason()
            .map(|r| r.discriminant())
            .unwrap_or(0);
        out_pod.retention_bytes = slot.manager.retention_bytes();
        out_pod.next_intent_id = slot.manager.next_intent_id();
        out_pod.committed_through_batch = slot.manager.committed_through_batch();
        out_pod.initialized = 1;
        PERSIST_STATUS_OK
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Canonicalize a raw C++ store capture and return its domain-separated
/// §4.4 hash (readback verification helper). Returns 1 on success (hash
/// written to `out_hash`, 32 bytes), 0 on invalid class/POD.
///
/// # Safety
/// `map_block`/`player` valid per `store_class`; `out_hash` writable (32
/// bytes).
#[no_mangle]
pub unsafe extern "C" fn factory_canonical_store_hash(
    store_class: u32,
    map_block: *const FactoryRawMapBlockPod,
    player: *const FactoryRawPlayerPod,
    out_hash: *mut u8,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        if out_hash.is_null() {
            return 0;
        }
        let Some(canonical) = canonicalize_raw_store(store_class, map_block, player) else {
            return 0;
        };
        let Ok(hash) = canonical_store_hash(store_class, &canonical) else {
            return 0;
        };
        std::ptr::copy_nonoverlapping(hash.as_ptr(), out_hash, 32);
        1
    }))
    .unwrap_or(0)
}
/// Prepare a drained batch (F04/F08 §0.3 `factory_batch_prepare_locked`):
/// under the locked scope, dry-run every `RecipeCycleOperation` hint against
/// the verified native baseline, capture the touched map-block stores'
/// canonical pre/postimages, durably write the prepared record and return the
/// approved native apply plan. Expected refusals (NoInput/OutputFull) are
/// part of the computed poststate. No native mutation happens here.
///
/// `ops` are hints collected OUTSIDE the locks; `provider` captures the live
/// native stores (null = every store unreadable → typed refusal). `out`
/// points to C++-owned buffers (`stores`/`writes`, capacities in the pod).
///
/// Statuses: 0 ok, 1 refused (no operation applied), 2 read-only, 3 cap
/// exceeded, 4 invalid operation/capacity, 5 not initialized.
///
/// # Safety
/// `handle`/`ops`/`out` valid for `op_count` entries; the provider runs
/// inside the locked scope and must not re-enter the FFI.
#[no_mangle]
pub unsafe extern "C" fn factory_batch_prepare_locked(
    handle: *mut FactoryHandle,
    ops: *const FactoryBatchOpPod,
    op_count: u32,
    provider: Option<FactoryStoreProviderFn>,
    provider_user_data: *mut c_void,
    out: *mut FactoryBatchPrepareOutPod,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || out.is_null() {
            return PREP_STATUS_INVALID;
        }
        // F04 guard discipline: a drained-batch prepare is a mutation path and
        // requires the active SimWriteTransaction owned by the calling thread.
        // Fail fast otherwise (no silent unlocked mutation).
        if !write_transaction_active(handle) {
            return PREP_STATUS_NO_TRANSACTION;
        }
        // Sanity bound: the drained-batch window is bounded by the journal
        // caps; refuse absurd counts instead of allocating wildly.
        if op_count > 4096 {
            return PREP_STATUS_INVALID;
        }
        let Some((sim, mut persistence)) = dual_lock(handle) else {
            return PREP_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PREP_STATUS_NOT_INITIALIZED;
        };
        if slot.manager.is_read_only() {
            return PREP_STATUS_READ_ONLY;
        }
        let out_pod = &mut *out;
        // Clear only the OUTPUT scalars: `stores`/`stores_cap`/`writes`/
        // `writes_cap`/`meta_writes`/`meta_writes_cap`/`player_writes`/
        // `player_writes_cap` are caller-owned inputs and must survive.
        out_pod.status = 0;
        out_pod.batch_id = 0;
        out_pod.prepared_hash = [0; 32];
        out_pod.store_count = 0;
        out_pod.write_count = 0;
        out_pod.meta_write_count = 0;
        out_pod.player_write_count = 0;
        out_pod.manual_dig_decision = 0;
        out_pod.manual_dig_exhausted = 0;

        // 1. Copy + validate the hints (recipe cycle or miner extract).
        let op_slice: &[FactoryBatchOpPod] = if op_count == 0 {
            &[]
        } else if ops.is_null() {
            return PREP_STATUS_INVALID;
        } else {
            std::slice::from_raw_parts(ops, op_count as usize)
        };
        for op in op_slice {
            if op.kind != OP_KIND_CYCLE_COMPLETE
                && op.kind != OP_KIND_MINER_EXTRACT
                && op.kind != OP_KIND_MANUAL_DIG
            {
                return PREP_STATUS_INVALID;
            }
        }

        // 2. Dry-run every hint (no mutation). Recipe cycles use the machine
        //    poststate; miner extractions read the NATIVE deposit counter
        //    through the provider and run the F07 rule. Two miners on one
        //    deposit share an evolving poststate overlay, so the native counter
        //    is never spent twice within the batch (the conservation guarantee).
        let probe = make_probe(provider, provider_user_data);
        let mut recipe_applied: Vec<(BlockPos, crate::sim::CyclePoststate)> = Vec::new();
        // (miner_pos, deposit_pos, poststate), in op order.
        let mut miner_applied: Vec<(BlockPos, BlockPos, MinerExtractPoststate)> = Vec::new();
        let mut op_status: Vec<u32> = Vec::with_capacity(op_slice.len());
        // deposit_pos -> the batch-final `ore_remaining` after every extraction
        // on that deposit so far (the evolving shared poststate).
        let mut deposit_overlay: std::collections::HashMap<BlockPos, u32> =
            std::collections::HashMap::new();
        // F07 first-use init: the world seed (the handle is valid — `dual_lock`
        // above checked the magic) feeds `deposit_init_candidate` for a deposit
        // first extracted while Uninitialized. `initialized_deposits` records
        // the deposits this batch initializes in-batch (deposit -> identity,
        // purity, max) so a SECOND op on the same fresh deposit re-applies the
        // Initialized state the remaining-only overlay would otherwise lose.
        let world_seed = (*handle).world_seed.load(Ordering::SeqCst);
        let mut initialized_deposits: std::collections::HashMap<BlockPos, (String, u8, u32)> =
            std::collections::HashMap::new();
        // F07 manual dig: the applied manual-dig ops (deposit_pos, player_key,
        // poststate), the batch's manual-dig decision/exhausted flags, the
        // exhausted deposits (their miners are cleared at commit) and the
        // DiscoverOre base ids of the manual digs.
        let mut manual_dig_applied: Vec<(BlockPos, Vec<u8>, ManualDigPoststate)> = Vec::new();
        let mut manual_dig_decision: u32 = 0;
        let mut manual_dig_exhausted: u32 = 0;
        let mut exhausted_deposits: Vec<BlockPos> = Vec::new();
        let mut manual_dig_discover: Vec<u16> = Vec::new();
        for op in op_slice {
            let pos = BlockPos {
                x: op.x,
                y: op.y,
                z: op.z,
            };
            if op.kind == OP_KIND_MINER_EXTRACT {
                let deposit_pos = BlockPos {
                    x: pos.x,
                    y: pos.y - 1,
                    z: pos.z,
                };
                // Read the native deposit state; an unreadable store fails this
                // op closed (never fabricates a counter).
                let mut native = match read_deposit_native(&probe, deposit_pos) {
                    Some(n) => n,
                    None => {
                        op_status.push(OP_STATUS_INVALID);
                        continue;
                    }
                };
                // Fold in any prior extraction on this deposit within the batch.
                if let Some(remaining) = deposit_overlay.get(&deposit_pos) {
                    native.ore_remaining = Some(remaining.to_string());
                }
                // F07 first-use init. Re-apply an in-batch initialization (a
                // second op on a deposit this batch already freshened must see
                // the Initialized identity/purity/max the remaining-only overlay
                // drops), then derive the candidate for a genuinely
                // Uninitialized deposit. Attempt-local: only the APPLIED
                // poststate + the 4-field meta write persist it; every refusal
                // discards it. Fail closed when the seed is unset or the deposit
                // identity is not recoverable from the drill's raw target item.
                if let Some((ore_name, purity, max)) = initialized_deposits.get(&deposit_pos) {
                    native.ore_type = Some(ore_name.clone());
                    native.ore_purity = Some(purity.to_string());
                    native.ore_max = Some(max.to_string());
                }
                if content::ores::deposit_amount_from_metadata(
                    native.ore_type.as_deref(),
                    native.ore_purity.as_deref(),
                    native.ore_max.as_deref(),
                    native.ore_remaining.as_deref(),
                ) == content::ores::DepositAmount::Uninitialized
                    && world_seed != WORLD_SEED_UNSET
                {
                    let deposit_node = sim
                        .machines
                        .get(&pos)
                        .and_then(|m| content::ores::ore_node_from_raw_item(m.miner_target_item));
                    if let Some(node) = deposit_node {
                        if let Some(candidate) = content::ores::deposit_init_candidate(
                            world_seed,
                            deposit_pos.x,
                            deposit_pos.y,
                            deposit_pos.z,
                            node,
                        ) {
                            native.ore_type = Some(node.to_string());
                            native.ore_purity = Some(candidate.purity.to_string());
                            native.ore_max = Some(candidate.max.to_string());
                            native.ore_remaining = Some(candidate.max.to_string());
                            initialized_deposits.insert(
                                deposit_pos,
                                (node.to_string(), candidate.purity, candidate.max),
                            );
                        }
                    }
                }
                let ore_name = native.ore_type.clone().unwrap_or_default();
                let run = sim.dry_run_miner_extract(pos, &ore_name, &native);
                let status = run.status;
                if status == OP_STATUS_APPLIED {
                    if let Some(post) = run.poststate {
                        deposit_overlay.insert(deposit_pos, post.deposit_remaining);
                        miner_applied.push((pos, deposit_pos, post));
                    }
                }
                op_status.push(status);
            } else if op.kind == OP_KIND_MANUAL_DIG {
                // F07 manual dig: the dug node IS the deposit. Read the native
                // deposit state and the digger's COMPLETE inventory through the
                // provider (an unreadable store fails this op closed — never
                // fabricates a counter or an inventory).
                let deposit_pos = pos;
                let mut native = match read_deposit_native(&probe, deposit_pos) {
                    Some(n) => n,
                    None => {
                        op_status.push(OP_STATUS_INVALID);
                        continue;
                    }
                };
                // Fold in any prior extraction on this deposit within the batch
                // (shared poststate overlay, conservation) and re-apply an
                // in-batch initialization so a second dig on a deposit this
                // batch already freshened sees the Initialized fields.
                if let Some(remaining) = deposit_overlay.get(&deposit_pos) {
                    native.ore_remaining = Some(remaining.to_string());
                }
                if let Some((ore_name_s, purity, max)) = initialized_deposits.get(&deposit_pos) {
                    native.ore_type = Some(ore_name_s.clone());
                    native.ore_purity = Some(purity.to_string());
                    native.ore_max = Some(max.to_string());
                }
                // Parse the op's player key + ore name (fail closed on an
                // absent or oversized field — never truncate/alias).
                let Some(player_key) = parse_op_field(&op.player_key, op.player_key_len, 64) else {
                    op_status.push(OP_STATUS_INVALID);
                    continue;
                };
                let Some(ore_name) = parse_op_field(&op.ore_name, op.ore_name_len, 32) else {
                    op_status.push(OP_STATUS_INVALID);
                    continue;
                };
                let ore_name = String::from_utf8_lossy(&ore_name).into_owned();
                // The digger's COMPLETE player inventory through the provider.
                let Some(inventory) = read_player_inventory(&probe, &player_key) else {
                    op_status.push(OP_STATUS_INVALID);
                    continue;
                };
                let seed = if world_seed != WORLD_SEED_UNSET {
                    Some(world_seed)
                } else {
                    None
                };
                let run = sim.dry_run_manual_dig(deposit_pos, &ore_name, &native, &inventory, seed);
                let status = run.status;
                manual_dig_decision = run.decision;
                if status == OP_STATUS_APPLIED {
                    if let Some(post) = run.poststate {
                        if post.first_use {
                            initialized_deposits.insert(
                                deposit_pos,
                                (
                                    post.deposit_ore_type.clone(),
                                    post.deposit_purity,
                                    post.deposit_max,
                                ),
                            );
                        }
                        deposit_overlay.insert(deposit_pos, post.deposit_remaining);
                        if post.exhausts {
                            exhausted_deposits.push(deposit_pos);
                            manual_dig_exhausted = 1;
                        }
                        if !manual_dig_discover.contains(&post.discover_base_item) {
                            manual_dig_discover.push(post.discover_base_item);
                        }
                        manual_dig_applied.push((deposit_pos, player_key.clone(), post));
                    }
                }
                op_status.push(status);
            } else {
                let run = sim.dry_run_cycle(pos);
                if run.status == OP_STATUS_APPLIED {
                    if let Some(post) = run.poststate {
                        recipe_applied.push((pos, post));
                    }
                }
                op_status.push(run.status);
            }
        }

        if recipe_applied.is_empty() && miner_applied.is_empty() && manual_dig_applied.is_empty() {
            // Nothing applied: a typed refusal, no journal record. The
            // manual-dig decision is still surfaced (the C++ dig handler reads
            // it for the refusal chat + prediction fixup even on a refused
            // batch — a refused dig mutates nothing).
            out_pod.status = PREP_STATUS_REFUSED;
            out_pod.manual_dig_decision = manual_dig_decision;
            out_pod.manual_dig_exhausted = manual_dig_exhausted;
            return PREP_STATUS_OK;
        }

        // 3. The native apply plan: full poststate slot values for every
        //    applied machine's input/output lists. Recipe machines write both
        //    lists; a miner extraction writes its output list only (the deposit
        //    counter is a node-metadata write, step 3b).
        let mut writes: Vec<FactoryInvWritePod> = Vec::new();
        for (pos, post) in &recipe_applied {
            for (list, slots) in [("input", &post.input_slots), ("output", &post.output_slots)] {
                let mut name = [0u8; 16];
                name[..list.len()].copy_from_slice(list.as_bytes());
                for &(slot_index, item_id, count) in slots {
                    writes.push(FactoryInvWritePod {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                        _pad: 0,
                        list_name: name,
                        slot_index,
                        item_id: item_id as u32,
                        count: count as u32,
                    });
                }
            }
        }
        for (miner_pos, _deposit_pos, post) in &miner_applied {
            let mut name = [0u8; 16];
            name[..6].copy_from_slice(b"output");
            for &(slot_index, item_id, count) in &post.output_slots {
                writes.push(FactoryInvWritePod {
                    x: miner_pos.x,
                    y: miner_pos.y,
                    z: miner_pos.z,
                    _pad: 0,
                    list_name: name,
                    slot_index,
                    item_id: item_id as u32,
                    count: count as u32,
                });
            }
        }

        // 3b. The deposit counter metadata writes (F07): one write per distinct
        //     deposit. A deposit first-used (initialized) by this batch gets all
        //     four fields (ore_type, ore_purity, ore_max, ore_remaining) written
        //     atomically with the first extraction — the init candidate is
        //     committed together with the decrement. An already-initialized
        //     deposit gets only the `ore_remaining` decrement (the overlay
        //     already folded every extraction on it), so two miners on one
        //     deposit decrement the counter exactly once each in sequence and
        //     never double-spend it. Manual digs share the same deduplicated
        //     counter writes (a manual dig is the deposit's first-use
        //     initializer when its metadata is absent).
        let mut meta_writes: Vec<FactoryMetaWritePod> = Vec::new();
        let mut seen_deposits: Vec<BlockPos> = Vec::new();
        for (_miner_pos, deposit_pos, post) in &miner_applied {
            if seen_deposits.contains(deposit_pos) {
                continue;
            }
            seen_deposits.push(*deposit_pos);
            let final_remaining = deposit_overlay
                .get(deposit_pos)
                .copied()
                .unwrap_or(post.deposit_remaining);
            if let Some((ore_name, purity, max)) = initialized_deposits.get(deposit_pos) {
                push_meta_field(&mut meta_writes, *deposit_pos, "ore_type", ore_name);
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_purity",
                    &purity.to_string(),
                );
                push_meta_field(&mut meta_writes, *deposit_pos, "ore_max", &max.to_string());
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_remaining",
                    &final_remaining.to_string(),
                );
            } else {
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_remaining",
                    &final_remaining.to_string(),
                );
            }
        }
        // F07 manual dig: the deposit counter poststate (first-use init writes
        // all four fields; a later dig only the `ore_remaining` decrement).
        for (deposit_pos, _player_key, post) in &manual_dig_applied {
            if seen_deposits.contains(deposit_pos) {
                continue;
            }
            seen_deposits.push(*deposit_pos);
            let final_remaining = deposit_overlay
                .get(deposit_pos)
                .copied()
                .unwrap_or(post.deposit_remaining);
            if post.first_use {
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_type",
                    &post.deposit_ore_type,
                );
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_purity",
                    &post.deposit_purity.to_string(),
                );
                push_meta_field(
                    &mut meta_writes,
                    *deposit_pos,
                    "ore_max",
                    &post.deposit_max.to_string(),
                );
            }
            push_meta_field(
                &mut meta_writes,
                *deposit_pos,
                "ore_remaining",
                &final_remaining.to_string(),
            );
        }

        // 3c. F07 manual dig: the player inventory postimage writes (the 1-unit
        //     yield placed in the digger's "main" list). Each write carries the
        //     digger's canonical player store key so the C++ applier targets the
        //     right `PlayerSAO::Inventory`.
        let mut player_writes: Vec<FactoryPlayerWritePod> = Vec::new();
        for (_deposit_pos, player_key, post) in &manual_dig_applied {
            let mut list_name = [0u8; 16];
            list_name[..4].copy_from_slice(b"main");
            for &(slot_index, item_id, count) in &post.player_writes {
                let mut key = [0u8; 64];
                let n = player_key.len().min(64);
                key[..n].copy_from_slice(&player_key[..n]);
                player_writes.push(FactoryPlayerWritePod {
                    player_key_len: n as u32,
                    player_key: key,
                    list_name,
                    slot_index,
                    item_id: item_id as u32,
                    count,
                    _pad: 0,
                });
            }
        }

        // 4. Touched stores (distinct (class, key), canonical order): recipe/
        //    miner machine blocks plus every deposit block (class 0), and every
        //    digger's player store (class 1, F07 manual dig).
        let mut store_keys: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut push_store = |class: u32, key: Vec<u8>| {
            if !store_keys.contains(&(class, key.clone())) {
                store_keys.push((class, key));
            }
        };
        for (pos, _) in &recipe_applied {
            push_store(0, block_store_key(*pos));
        }
        for (miner_pos, deposit_pos, _) in &miner_applied {
            push_store(0, block_store_key(*miner_pos));
            push_store(0, block_store_key(*deposit_pos));
        }
        for (deposit_pos, player_key, _) in &manual_dig_applied {
            push_store(0, block_store_key(*deposit_pos));
            push_store(1, player_key.clone());
        }
        store_keys.sort();

        // Capacity checks BEFORE any durable write (§4.1: never truncate).
        if writes.len() > out_pod.writes_cap as usize
            || meta_writes.len() > out_pod.meta_writes_cap as usize
            || player_writes.len() > out_pod.player_writes_cap as usize
            || store_keys.len() > out_pod.stores_cap as usize
        {
            out_pod.status = PREP_STATUS_CAP;
            return PREP_STATUS_OK;
        }

        // 5. Capture preimages + compute postimages per touched store. The
        //    probe was built in step 2 (the dry-run reads the deposit/player
        //    stores through the same provider). Map block stores (class 0)
        //    carry the machine inventory writes + deposit counter metadata
        //    writes; player stores (class 1, F07 manual dig) carry the
        //    digger's inventory yield writes.
        let mut images = StoreImageList {
            images: Vec::with_capacity(store_keys.len()),
        };
        for (class, key) in &store_keys {
            let Some(preimage) = probe(*class, key) else {
                // An unreadable touched store: refuse (never guess a
                // baseline).
                out_pod.status = PREP_STATUS_INVALID;
                return PREP_STATUS_OK;
            };
            let postimage = if *class == 0 {
                let Ok(mut store) = MapBlockStore::from_canonical_bytes(&preimage) else {
                    out_pod.status = PREP_STATUS_INVALID;
                    return PREP_STATUS_OK;
                };
                // Apply the batch's field-scoped writes to the postimage.
                for write in &writes {
                    let wpos = BlockPos {
                        x: write.x,
                        y: write.y,
                        z: write.z,
                    };
                    if &block_store_key(wpos) != key {
                        continue;
                    }
                    let list_name = {
                        let end = write.list_name.iter().position(|&b| b == 0).unwrap_or(16);
                        block_store_list_name(
                            wpos,
                            &String::from_utf8_lossy(&write.list_name[..end]),
                        )
                    };
                    if !store.inventory_lists.iter().any(|l| l.name == list_name) {
                        // The machine's list does not exist yet: create it with
                        // the machine inventory size (4 empty slots).
                        store.inventory_lists.push(InventoryList {
                            name: list_name.clone(),
                            slots: (0..4u32)
                                .map(|i| InventorySlot {
                                    slot_index: i,
                                    item_id: 0,
                                    count: 0,
                                    item_metadata: ItemMetadata::default(),
                                })
                                .collect(),
                        });
                    }
                    if let Some(list) = store
                        .inventory_lists
                        .iter_mut()
                        .find(|l| l.name == list_name)
                    {
                        if let Some(slot) = list
                            .slots
                            .iter_mut()
                            .find(|s| s.slot_index == write.slot_index)
                        {
                            slot.item_id = write.item_id;
                            slot.count = write.count;
                        } else if write.slot_index < 64 {
                            list.slots.push(InventorySlot {
                                slot_index: write.slot_index,
                                item_id: write.item_id,
                                count: write.count,
                                item_metadata: ItemMetadata::default(),
                            });
                        }
                    }
                }
                // Apply the deposit counter metadata writes (F07): set the
                // `ore_remaining` field on the deposit node within this store so
                // the postimage reflects the native counter the applier writes.
                for mw in &meta_writes {
                    let mpos = BlockPos {
                        x: mw.x,
                        y: mw.y,
                        z: mw.z,
                    };
                    if &block_store_key(mpos) != key {
                        continue;
                    }
                    let field_name = {
                        let end = mw.key.iter().position(|&b| b == 0).unwrap_or(16);
                        String::from_utf8_lossy(&mw.key[..end]).into_owned()
                    };
                    let meta_key = block_store_list_name(mpos, &field_name);
                    let n = (mw.value_len as usize).min(16);
                    let value_bytes = mw.value[..n].to_vec();
                    match store.metadata.iter_mut().find(|(k, _)| *k == meta_key) {
                        Some((_, v)) => *v = value_bytes,
                        None => store.metadata.push((meta_key, value_bytes)),
                    }
                }
                match store.canonical_bytes() {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        out_pod.status = PREP_STATUS_INTERNAL;
                        return PREP_STATUS_OK;
                    }
                }
            } else {
                // F07 manual dig: the player store postimage = the preimage
                // with the digger's yield writes applied to their list.
                let Ok(mut store) = PlayerStore::from_canonical_bytes(&preimage) else {
                    out_pod.status = PREP_STATUS_INVALID;
                    return PREP_STATUS_OK;
                };
                for write in &player_writes {
                    let n = (write.player_key_len as usize).min(64);
                    if &write.player_key[..n] != key {
                        continue;
                    }
                    let list_name = {
                        let end = write.list_name.iter().position(|&b| b == 0).unwrap_or(16);
                        String::from_utf8_lossy(&write.list_name[..end]).into_owned()
                    };
                    if !store
                        .touched_lists
                        .iter()
                        .any(|l| l.name.as_slice() == list_name.as_bytes())
                    {
                        // The player list does not exist yet: create it with
                        // the stock player main-list size.
                        store.touched_lists.push(PlayerList {
                            name: list_name.as_bytes().to_vec(),
                            list_size: 32,
                            touched_slots: Vec::new(),
                        });
                    }
                    if let Some(list) = store
                        .touched_lists
                        .iter_mut()
                        .find(|l| l.name.as_slice() == list_name.as_bytes())
                    {
                        if let Some(slot) = list
                            .touched_slots
                            .iter_mut()
                            .find(|s| s.slot_index == write.slot_index)
                        {
                            slot.item_id = write.item_id;
                            slot.count = write.count;
                        } else if write.slot_index < 64 {
                            list.touched_slots.push(InventorySlot {
                                slot_index: write.slot_index,
                                item_id: write.item_id,
                                count: write.count,
                                item_metadata: ItemMetadata::default(),
                            });
                        }
                    }
                }
                match store.canonical_bytes() {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        out_pod.status = PREP_STATUS_INTERNAL;
                        return PREP_STATUS_OK;
                    }
                }
            };
            match StoreImage::new(*class, STORE_VERSION, key.clone(), preimage, postimage) {
                Ok(image) => images.images.push(image),
                Err(_) => {
                    out_pod.status = PREP_STATUS_INTERNAL;
                    return PREP_STATUS_OK;
                }
            }
        }

        // 6. The Rust poststate delta: section 1 with the applied machines'
        //    complete poststates (touched-only forward delta over the base
        //    snapshot — restore merges by position). Miner records mirror the
        //    batch-final native counter back into the derived hint so the drill
        //    stops at a zero counter (native-wins; the mirror is never the
        //    authority).
        let mut records = Vec::with_capacity(recipe_applied.len() + miner_applied.len());
        for (pos, post) in &recipe_applied {
            let Some(machine) = sim.machines.get(pos) else {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            };
            records.push(MachineRecord {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                machine_type: machine.machine_type as u32,
                state: post.state as u32,
                progress: post.progress,
                recipe_id: machine.recipe_id,
                input: post.input.map(|s| (s.item_id, s.count)),
                output: post.output.map(|s| (s.item_id, s.count)),
                miner_target_item: machine.miner_target_item,
                miner_ore_remaining: machine.miner_ore_remaining,
                miner_ore_purity: machine.miner_ore_purity,
            });
        }
        for (miner_pos, deposit_pos, post) in &miner_applied {
            let Some(machine) = sim.machines.get(miner_pos) else {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            };
            let final_remaining = deposit_overlay
                .get(deposit_pos)
                .copied()
                .unwrap_or(post.deposit_remaining);
            records.push(MachineRecord {
                x: miner_pos.x,
                y: miner_pos.y,
                z: miner_pos.z,
                machine_type: machine.machine_type as u32,
                state: machine.state as u32,
                // The extraction consumes the completed cycle: the hint-only
                // worker held progress at the cycle length, so the committed
                // poststate resets it to zero (the batch delta is applied
                // through restore_persistence_sections, which also clears
                // cycle_pending).
                progress: 0,
                recipe_id: machine.recipe_id,
                input: machine.input.map(|s| (s.item_id, s.count)),
                output: post.output.map(|s| (s.item_id, s.count)),
                miner_target_item: machine.miner_target_item,
                miner_ore_remaining: final_remaining,
                miner_ore_purity: machine.miner_ore_purity,
            });
        }
        let delta = RustDelta {
            base_snapshot_id: slot.manager.current_snapshot_id(),
            base_batch_id: slot.manager.committed_through_batch(),
            next_intent_id: slot.manager.next_intent_id(),
            sections: vec![DeltaSection {
                section_id: SECTION_MACHINE_PROGRESS,
                version: MACHINES_SECTION_VERSION,
                bytes: match (MachinesSection { machines: records }).canonical_bytes() {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        out_pod.status = PREP_STATUS_INTERNAL;
                        return PREP_STATUS_OK;
                    }
                },
            }],
        };
        let delta_bytes = match delta.canonical_bytes() {
            Ok(bytes) => bytes,
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };

        // 7. The operation results (expected outcomes are poststate).
        let results = OperationResults {
            results: op_slice
                .iter()
                .enumerate()
                .map(|(i, op)| OperationResult {
                    operation_id: i as u64,
                    kind: op.kind,
                    status: op_status[i],
                    payload: vec![
                        op.x.to_le_bytes()[0],
                        op.x.to_le_bytes()[1],
                        op.y.to_le_bytes()[0],
                        op.y.to_le_bytes()[1],
                        op.z.to_le_bytes()[0],
                        op.z.to_le_bytes()[1],
                    ],
                })
                .collect(),
        };
        let results_bytes = match results.canonical_bytes() {
            Ok(bytes) => bytes,
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };
        let images_bytes = match images.canonical_bytes() {
            Ok(bytes) => bytes,
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };

        // 8. The poststate manifest (baseline advanced by the batch).
        let baseline = slot.manager.current_manifest().clone();
        let poststate_manifest = match poststate_manifest(&baseline, &images) {
            Ok(manifest) => manifest,
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };

        // 9. Durably write the prepared record (§5 step 4).
        let batch_id = slot.manager.allocate_batch_id();
        let generation = sim.current_generation();
        let next_intent_id = slot.manager.next_intent_id();
        let base_snapshot_id = slot.manager.current_snapshot_id();
        let payload = PreparedPayload {
            operation_count: op_slice.len() as u32,
            store_count: images.images.len() as u32,
            manifest: baseline,
            rust_delta: delta_bytes.clone(),
            operation_results: results_bytes,
            store_images: images_bytes,
        };
        let prepared_hash = match slot.manager.prepare_batch(
            batch_id,
            generation,
            next_intent_id,
            base_snapshot_id,
            &payload,
        ) {
            Ok(hash) => hash,
            Err(PersistenceError::ReadOnly) => {
                out_pod.status = PREP_STATUS_READ_ONLY;
                return PREP_STATUS_OK;
            }
            Err(PersistenceError::CapExceeded) => {
                out_pod.status = PREP_STATUS_CAP;
                return PREP_STATUS_OK;
            }
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };

        // 9b. DiscoverOre base resource ids of the drill extractions AND the
        //     manual digs in this batch (deduplicated). The commit fires them
        //     only after the commit is durable (guide 11a F07 step 8):
        //     discovery is reported after an actual extraction, never after a
        //     refusal or a read-only view. The base id resolves through the
        //     single OreIdentity authority from each extraction's deposit node.
        let mut discover_ores: Vec<u16> = Vec::new();
        for (_miner_pos, _deposit_pos, post) in &miner_applied {
            if let Some(identity) = crate::content::ores::parse_ore_identity(&post.deposit_ore_type)
            {
                let id = identity.base_resource_item;
                if !discover_ores.contains(&id) {
                    discover_ores.push(id);
                }
            }
        }
        // F07 manual dig: the dig's DiscoverOre base id (already resolved by
        // `dry_run_manual_dig` through the same authority).
        for id in &manual_dig_discover {
            if !discover_ores.contains(id) {
                discover_ores.push(*id);
            }
        }

        // 10. Stash the pending batch + fill the out pod.
        slot.pending = Some(PendingBatch {
            batch_id,
            generation,
            base_snapshot_id,
            next_intent_id,
            prepared_record_sha256: prepared_hash,
            rust_delta: delta_bytes,
            poststate_manifest,
            store_images: images.images.clone(),
            discover_ores,
            exhausted_deposits,
        });
        out_pod.status = PREP_STATUS_OK;
        out_pod.batch_id = batch_id;
        out_pod.prepared_hash = prepared_hash;
        out_pod.store_count = images.images.len() as u32;
        out_pod.write_count = writes.len() as u32;
        out_pod.meta_write_count = meta_writes.len() as u32;
        out_pod.player_write_count = player_writes.len() as u32;
        out_pod.manual_dig_decision = manual_dig_decision;
        out_pod.manual_dig_exhausted = manual_dig_exhausted;
        if !out_pod.stores.is_null() {
            let dst = std::slice::from_raw_parts_mut(out_pod.stores, out_pod.stores_cap as usize);
            for (i, image) in images.images.iter().enumerate().take(dst.len()) {
                dst[i] = FactoryStoreRefPod {
                    store_class: image.store_class,
                    key: {
                        let mut k = [0u8; 64];
                        let n = image.key.len().min(64);
                        k[..n].copy_from_slice(&image.key[..n]);
                        k
                    },
                    key_len: (image.key.len().min(64)) as u32,
                    postimage_hash: image.postimage_sha256,
                };
            }
        }
        if !out_pod.writes.is_null() {
            let dst = std::slice::from_raw_parts_mut(out_pod.writes, out_pod.writes_cap as usize);
            for (i, write) in writes.iter().enumerate().take(dst.len()) {
                dst[i] = *write;
            }
        }
        if !out_pod.meta_writes.is_null() {
            let dst = std::slice::from_raw_parts_mut(
                out_pod.meta_writes,
                out_pod.meta_writes_cap as usize,
            );
            for (i, mw) in meta_writes.iter().enumerate().take(dst.len()) {
                dst[i] = *mw;
            }
        }
        if !out_pod.player_writes.is_null() {
            let dst = std::slice::from_raw_parts_mut(
                out_pod.player_writes,
                out_pod.player_writes_cap as usize,
            );
            for (i, pw) in player_writes.iter().enumerate().take(dst.len()) {
                dst[i] = *pw;
            }
        }
        PREP_STATUS_OK
    }))
    .unwrap_or(PREP_STATUS_INTERNAL)
}

/// Commit a prepared batch (F04/F08 §0.3 `factory_batch_commit_locked`): the
/// SOLE commit/close path. Call only after the native apply is durable and
/// every touched store's readback hash verified. Rust durably appends the
/// committed record, applies the prepared Rust delta, advances the baseline
/// manifest and the durable high-water, and closes the generation once.
///
/// Returns: 0 ok, 1 invalid (unknown/mismatched batch), 2 internal,
/// 3 read-only, 5 not initialized.
///
/// # Safety
/// `handle` from `factory_init`; `batch_id` from the matching prepare.
#[no_mangle]
pub unsafe extern "C" fn factory_batch_commit_locked(
    handle: *mut FactoryHandle,
    batch_id: u64,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        // F04 guard discipline: the sole commit/close path is a mutation and
        // requires the active SimWriteTransaction owned by the calling thread.
        if !write_transaction_active(handle) {
            return PERSIST_STATUS_NO_TRANSACTION;
        }
        let Some((mut sim, mut persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_mut() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let Some(pending) = slot.pending.as_ref() else {
            return PERSIST_STATUS_INVALID;
        };
        if pending.batch_id != batch_id {
            return PERSIST_STATUS_INVALID;
        }
        let pending = slot.pending.take().expect("checked above");
        let commit = CommitPayload {
            batch_id: pending.batch_id,
            prepared_record_sha256: pending.prepared_record_sha256,
            rust_delta_sha256: crate::sim::persistence::sha256(&pending.rust_delta),
            next_intent_id: pending.next_intent_id,
            poststate_manifest_hash: match pending.poststate_manifest.manifest_hash() {
                Ok(hash) => hash,
                Err(_) => return PERSIST_STATUS_INTERNAL,
            },
        };
        match slot
            .manager
            .commit_batch(&commit, pending.generation, pending.base_snapshot_id)
        {
            Ok(()) => {
                // The commit is durable: adopt the poststate manifest and
                // apply the prepared Rust delta (complete poststates —
                // idempotent overwrite, never duplication).
                slot.manager.set_manifest(pending.poststate_manifest);
                if let Ok(delta) = RustDelta::from_canonical_bytes(&pending.rust_delta) {
                    let sections: Vec<SectionData> = delta
                        .sections
                        .iter()
                        .map(|s| SectionData {
                            section_id: s.section_id,
                            version: s.version,
                            bytes: s.bytes.clone(),
                        })
                        .collect();
                    let _ = sim.restore_persistence_sections(&sections);
                }
                sim.note_intents_completed(pending.next_intent_id);
                // F07 step 8: report DiscoverOre for the drill extractions in
                // this batch — only now that the commit is durable. A refused
                // or uncommitted batch never reaches here, so discovery is
                // reported after an actual extraction only. `note_ore_mined`
                // is idempotent (a set), so overlapping batches are safe.
                for ore_id in pending.discover_ores {
                    sim.note_ore_mined(ore_id);
                }
                // F07 manual-dig exhaustion: clear every miner targeting a
                // deposit this batch exhausted (initialized zero counter) — an
                // exhausted deposit stops all attached drills
                // (`factory_clear_miners_targeting_locked`, guide 11a F07 step
                // 10). Derived state only: the native counter stays the storage
                // of record, so conservation holds regardless.
                for deposit_pos in pending.exhausted_deposits {
                    sim.clear_miners_targeting_deposit(deposit_pos);
                }
                PERSIST_STATUS_OK
            }
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// Commit-time native CAS revalidation (F04 §5 step 7 / roadmap §6.3 step 3):
/// after `prepared` and BEFORE the native apply, re-probe every touched store
/// and compare its live canonical hash against the recorded preimage hash. A
/// mismatch (or an unreadable store) means the native state changed since the
/// prepare: the caller must STOP — no apply, no commit — leaving the record
/// `prepared` so recovery enters read-only (§6.1). Returns 0 when every
/// preimage still matches; `PERSIST_STATUS_CAS_MISMATCH` on the first
/// divergent/unreadable store; the general error statuses otherwise.
///
/// # Safety
/// `handle` valid; the provider runs inside the locked scope and must not
/// re-enter the FFI.
#[no_mangle]
pub unsafe extern "C" fn factory_batch_verify_preimages_locked(
    handle: *mut FactoryHandle,
    provider: Option<FactoryStoreProviderFn>,
    provider_user_data: *mut c_void,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        // F04 guard discipline: the CAS revalidation runs inside the write
        // transaction that spans prepare -> apply -> commit.
        if !write_transaction_active(handle) {
            return PERSIST_STATUS_NO_TRANSACTION;
        }
        let Some((_sim, persistence)) = dual_lock(handle) else {
            return PERSIST_STATUS_INVALID;
        };
        let Some(slot) = persistence.as_ref() else {
            return PERSIST_STATUS_NOT_INITIALIZED;
        };
        let Some(pending) = slot.pending.as_ref() else {
            return PERSIST_STATUS_INVALID;
        };
        let probe = make_probe(provider, provider_user_data);
        for image in &pending.store_images {
            let Some(live) = probe(image.store_class, &image.key) else {
                // Unreadable: never guessed — treat as a CAS mismatch.
                return PERSIST_STATUS_CAS_MISMATCH;
            };
            let Ok(hash) = canonical_store_hash(image.store_class, &live) else {
                return PERSIST_STATUS_INTERNAL;
            };
            if hash != image.preimage_sha256 {
                return PERSIST_STATUS_CAS_MISMATCH;
            }
        }
        PERSIST_STATUS_OK
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

#[cfg(test)]
mod ffi_persistence_tests {
    use super::*;
    use crate::sim::BlockPos;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::Path;
    use std::path::PathBuf;

    // The test world's live native stores: block store key -> list of
    // (list name, slots). The provider callback serves them.
    type StoreLists = Vec<(Vec<u8>, Vec<(u32, u32, u32)>)>;
    thread_local! {
        static TEST_STORES: RefCell<HashMap<Vec<u8>, StoreLists>> =
            RefCell::new(HashMap::new());
    }

    // F07: native node-metadata per block store (the deposit `ore_remaining`
    // counter and friends). Keyed by block store key; each entry is
    // (metadata key, metadata value) using the `pos(12)||0x00||field`
    // convention. The provider serves them so the batch miner path reads the
    // deposit's native counter through `read_deposit_native`.
    type StoreMeta = Vec<(Vec<u8>, Vec<u8>)>;
    thread_local! {
        static TEST_META: RefCell<HashMap<Vec<u8>, StoreMeta>> =
            RefCell::new(HashMap::new());
    }

    // F07 manual dig: the diggers' COMPLETE player inventory stores (the
    // provider serves them for store class 1). Keyed by the canonical player
    // store key (the player name); each entry is the list of
    // (list name, slots) — the full "main" list contents.
    thread_local! {
        static TEST_PLAYERS: RefCell<HashMap<Vec<u8>, StoreLists>> =
            RefCell::new(HashMap::new());
    }

    /// The provider's persistent scratch: the out POD's pointers must remain
    /// valid until the calling FFI function returns (the C++ adapter uses
    /// member scratch; the test stands in with thread-local storage).
    struct ProviderScratch {
        names: Vec<Vec<u8>>,
        slot_vecs: Vec<Vec<FactoryRawSlotPod>>,
        lists: Vec<FactoryRawListPod>,
        meta_keys: Vec<Vec<u8>>,
        meta_values: Vec<Vec<u8>>,
        meta_pods: Vec<FactoryRawMetaPod>,
    }

    thread_local! {
        static TEST_PROVIDER_SCRATCH: RefCell<Option<ProviderScratch>> = const { RefCell::new(None) };
    }

    /// The C++ provider stand-in: serves the seeded store images as raw
    /// engine fields held in persistent thread-local scratch (the out POD's
    /// pointers must remain valid until the calling FFI function returns —
    /// the C++ adapter uses member scratch the same way).
    unsafe extern "C" fn test_provider(
        store_class: u32,
        key: *const u8,
        key_len: u32,
        out_map: *mut FactoryRawMapBlockPod,
        out_player: *mut FactoryRawPlayerPod,
        _user_data: *mut c_void,
    ) -> u8 {
        if key.is_null() {
            return 0;
        }
        // F07 manual dig: serve the digger's COMPLETE player inventory store
        // (class 1, key = canonical player id) from TEST_PLAYERS.
        if store_class == 1 {
            if out_player.is_null() {
                return 0;
            }
            let key = std::slice::from_raw_parts(key, key_len as usize).to_vec();
            let lists_data = TEST_PLAYERS
                .with(|s| s.borrow().get(&key).cloned())
                .unwrap_or_default();
            if lists_data.is_empty() {
                // Unknown player: unreadable (fail closed).
                return 0;
            }
            TEST_PROVIDER_SCRATCH.with(|cell| {
                let mut scratch = ProviderScratch {
                    names: lists_data.iter().map(|(n, _)| n.clone()).collect(),
                    slot_vecs: lists_data
                        .iter()
                        .map(|(_, slots)| {
                            slots
                                .iter()
                                .map(|&(si, iid, cnt)| FactoryRawSlotPod {
                                    slot_index: si,
                                    item_id: iid,
                                    count: cnt,
                                    _pad: 0,
                                })
                                .collect()
                        })
                        .collect(),
                    lists: Vec::new(),
                    meta_keys: Vec::new(),
                    meta_values: Vec::new(),
                    meta_pods: Vec::new(),
                };
                scratch.lists = lists_data
                    .iter()
                    .enumerate()
                    .map(|(i, (name, slots))| FactoryRawListPod {
                        name: scratch.names[i].as_ptr(),
                        name_len: name.len() as u32,
                        list_size: slots.len() as u32,
                        slot_count: slots.len() as u32,
                        slots: scratch.slot_vecs[i].as_ptr(),
                    })
                    .collect();
                // Build the pod (capturing the pointers) BEFORE moving the
                // scratch: storing preserves the Vecs' heap buffers, so the
                // pointers stay valid for the caller's canonicalization.
                let pod = FactoryRawPlayerPod {
                    lists: scratch.lists.as_ptr(),
                    list_count: scratch.lists.len() as u32,
                };
                *cell.borrow_mut() = Some(scratch);
                *out_player = pod;
            });
            return 1;
        }
        if store_class != 0 || out_map.is_null() {
            return 0;
        }
        let key = std::slice::from_raw_parts(key, key_len as usize).to_vec();
        let lists_data = TEST_STORES
            .with(|s| s.borrow().get(&key).cloned())
            .unwrap_or_default();
        let meta_data = TEST_META
            .with(|s| s.borrow().get(&key).cloned())
            .unwrap_or_default();
        if lists_data.is_empty() && meta_data.is_empty() {
            // Unknown block: unreadable (fail closed).
            return 0;
        }
        TEST_PROVIDER_SCRATCH.with(|cell| {
            let mut scratch = ProviderScratch {
                names: lists_data.iter().map(|(n, _)| n.clone()).collect(),
                slot_vecs: lists_data
                    .iter()
                    .map(|(_, slots)| {
                        slots
                            .iter()
                            .map(|&(si, iid, cnt)| FactoryRawSlotPod {
                                slot_index: si,
                                item_id: iid,
                                count: cnt,
                                _pad: 0,
                            })
                            .collect()
                    })
                    .collect(),
                lists: Vec::new(),
                meta_keys: meta_data.iter().map(|(k, _)| k.clone()).collect(),
                meta_values: meta_data.iter().map(|(_, v)| v.clone()).collect(),
                meta_pods: Vec::new(),
            };
            scratch.lists = lists_data
                .iter()
                .enumerate()
                .map(|(i, (name, slots))| FactoryRawListPod {
                    name: scratch.names[i].as_ptr(),
                    name_len: name.len() as u32,
                    list_size: 4,
                    slot_count: slots.len() as u32,
                    slots: scratch.slot_vecs[i].as_ptr(),
                })
                .collect();
            // F07: serve the deposit node-metadata so the batch miner path can
            // read the native `ore_remaining` counter through the provider.
            scratch.meta_pods = scratch
                .meta_keys
                .iter()
                .enumerate()
                .map(|(i, k)| FactoryRawMetaPod {
                    key: k.as_ptr(),
                    key_len: k.len() as u32,
                    value: scratch.meta_values[i].as_ptr(),
                    value_len: scratch.meta_values[i].len() as u32,
                })
                .collect();
            let pod = FactoryRawMapBlockPod {
                nodes: std::ptr::null(),
                node_count: 0,
                metadata: scratch.meta_pods.as_ptr(),
                metadata_count: scratch.meta_pods.len() as u32,
                lists: scratch.lists.as_ptr(),
                list_count: scratch.lists.len() as u32,
            };
            // Storing moves the Vecs but preserves their heap buffers, so
            // the pod's pointers stay valid for the caller's canonicalization.
            *cell.borrow_mut() = Some(scratch);
            *out_map = pod;
        });
        1
    }

    /// A unique temporary world directory per test, removed on drop.
    struct TempWorld(PathBuf);

    impl TempWorld {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "factuanti_ffi_persist_{tag}_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp world");
            TempWorld(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempWorld {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn init_world(handle: *mut FactoryHandle, world: &TempWorld) {
        let path = std::ffi::CString::new(world.path().to_str().unwrap()).unwrap();
        assert!(unsafe { factory_persistence_init(handle, path.as_ptr()) });
    }

    fn zeroed<T: Copy>() -> T {
        unsafe { std::mem::zeroed::<T>() }
    }

    /// Seed a furnace at `pos` with recipe 0 and one input; returns the
    /// recipe's input/output item ids.
    fn seed_furnace(handle: *mut FactoryHandle, pos: BlockPos) -> (u16, u16, u16) {
        assert!(unsafe { factory_add_machine(handle, pos.x, pos.y, pos.z, 1) });
        let (input_item, output_item) = {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let recipe = sim.recipes.get(0).expect("recipe 0 registered");
            (recipe.inputs[0].item, recipe.outputs[0].item)
        };
        assert!(unsafe { factory_set_recipe(handle, pos.x, pos.y, pos.z, 0) });
        assert!(unsafe {
            factory_machine_put_input(handle, pos.x, pos.y, pos.z, input_item, 1, 0)
        });
        (0, input_item, output_item)
    }

    /// F07 manual dig: seed the player's "main" inventory store with `size`
    /// slots, where `filled` carries the `(slot_index, item_id, count)` of the
    /// occupied slots (every other slot is empty). Mirrors a real player main
    /// list (every slot present, so an empty-but-valid inventory still has
    /// room).
    fn seed_player_main(key: &[u8], size: u32, filled: &[(u32, u16, u32)]) {
        let slots: Vec<(u32, u32, u32)> = (0..size)
            .map(|i| {
                filled
                    .iter()
                    .find(|&&f| f.0 == i)
                    .map(|&(_, iid, cnt)| (i, iid as u32, cnt))
                    .unwrap_or((i, 0, 0))
            })
            .collect();
        TEST_PLAYERS.with(|s| {
            s.borrow_mut()
                .insert(key.to_vec(), vec![(b"main".to_vec(), slots)]);
        });
    }

    /// F07 manual dig: seed the deposit's native metadata (the four ore
    /// fields) into the test provider's block store. An empty `fields` seeds a
    /// READABLE but Uninitialized deposit (an unrelated marker keeps the store
    /// readable while the ore fields stay absent — the first-use case).
    fn seed_deposit_meta(dpos: BlockPos, fields: Vec<(&str, &str)>) {
        let mut meta: StoreMeta = fields
            .iter()
            .map(|(k, v)| (block_store_list_name(dpos, k), v.as_bytes().to_vec()))
            .collect();
        if meta.is_empty() {
            meta.push((
                block_store_list_name(dpos, "unrelated_marker"),
                b"1".to_vec(),
            ));
        }
        TEST_META.with(|s| {
            s.borrow_mut().insert(block_store_key(dpos), meta);
        });
    }

    /// F07 manual dig: build an `OP_KIND_MANUAL_DIG` op carrying the dug
    /// deposit position, the digger's canonical player store key and the dug
    /// ore node name.
    fn manual_dig_op(pos: BlockPos, player_key: &[u8], ore_name: &str) -> FactoryBatchOpPod {
        let kn = player_key.len().min(64);
        let mut player_key_buf = [0u8; 64];
        player_key_buf[..kn].copy_from_slice(&player_key[..kn]);
        let ore_bytes = ore_name.as_bytes();
        let on = ore_bytes.len().min(32);
        let mut ore_name_buf = [0u8; 32];
        ore_name_buf[..on].copy_from_slice(&ore_bytes[..on]);
        FactoryBatchOpPod {
            kind: OP_KIND_MANUAL_DIG,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            player_key_len: kn as u32,
            player_key: player_key_buf,
            ore_name_len: on as u32,
            ore_name: ore_name_buf,
            ..Default::default()
        }
    }

    #[test]
    fn fresh_recover_then_batch_round_trip() {
        let world = TempWorld::new("batch");
        let handle = factory_init();
        init_world(handle, &world);

        // Fresh recovery on the empty world.
        let mut out = zeroed::<FactoryRecoverOutPod>();
        let st =
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) };
        assert_eq!(st, PERSIST_STATUS_OK);
        assert_eq!(out.plan, 0, "proven-new world starts fresh");

        // Seed a furnace with recipe 0 and seed its block's native
        // pre-state (input list holding the ore).
        let pos = BlockPos {
            x: 10,
            y: 64,
            z: -20,
        };
        let (_recipe_id, input_item, output_item) = seed_furnace(handle, pos);
        let key = block_store_key(pos);
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                key.clone(),
                vec![
                    (
                        block_store_list_name(pos, "input"),
                        vec![(0u32, input_item as u32, 1u32)],
                    ),
                    (block_store_list_name(pos, "output"), vec![]),
                ],
            );
        });

        // F04 guard discipline: the drained batch runs inside one write
        // transaction (prepare -> native apply -> commit), opened on this thread.
        assert!(unsafe { factory_write_transaction_begin(handle) });

        // Prepare the drained batch: one cycle-complete hint.
        let ops = [FactoryBatchOpPod {
            kind: OP_KIND_CYCLE_COMPLETE,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            ..Default::default()
        }];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: std::ptr::null_mut(),
            meta_write_count: 0,
            meta_writes_cap: 0,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the batch applies");
        assert_eq!(prep.store_count, 1);
        assert_eq!(prep.write_count, 8, "4 input + 4 output slot writes");
        let batch_id = prep.batch_id;

        // The apply plan carries the validated poststate: the output slot
        // produced one ingot.
        let output_written = writes_buf
            .iter()
            .any(|w| w.count == 1 && w.item_id == output_item as u32);
        assert!(output_written, "the output write produces the ingot");

        // The prepared record is durable before any native apply (§5 step 4).
        let journal = std::fs::read(world.path().join("factuanti_journal.log")).unwrap();
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal);
        assert_eq!(
            scan.tail,
            super::super::sim::persistence::journal_file::JournalTail::Complete
        );
        assert!(scan.unresolved_prepared().is_some());

        // The adapter applied + saved + verified; commit (sole close path).
        let st = unsafe { factory_batch_commit_locked(handle, batch_id) };
        assert_eq!(st, PERSIST_STATUS_OK);
        assert!(unsafe { factory_write_transaction_end(handle) });
        let journal = std::fs::read(world.path().join("factuanti_journal.log")).unwrap();
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal);
        assert!(scan.unresolved_prepared().is_none());
        assert_eq!(scan.records.len(), 2);

        // Restart: a fresh handle + manager over the same world replays the
        // committed batch exactly once — no duplication.
        let handle2 = factory_init();
        init_world(handle2, &world);
        let mut out2 = zeroed::<FactoryRecoverOutPod>();
        let st = unsafe {
            factory_persistence_recover(handle2, 1, None, std::ptr::null_mut(), &mut out2)
        };
        assert_eq!(st, PERSIST_STATUS_OK);
        assert_eq!(out2.plan, 1, "the committed chain loads");
        assert_eq!(out2.machines_created, 1, "the machine is restored");
        let stack = unsafe { factory_machine_take_output(handle2, pos.x, pos.y, pos.z, 100) };
        assert_eq!(stack.item_id, output_item);
        assert_eq!(stack.count, 1);
        unsafe {
            factory_destroy(handle);
            factory_destroy(handle2);
        }
    }

    /// F07: a drill extraction runs through the drained batch. The batch reads
    /// the NATIVE deposit counter through the provider (never the worker's
    /// derived mirror), runs the extraction rule, and emits the drill output
    /// write plus the deposit `ore_remaining` metadata write — native-wins. The
    /// worker is hint-only; this is the authoritative mutation path.
    #[test]
    fn miner_extract_batch_native_wins() {
        let world = TempWorld::new("miner");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // A drill at `mpos` over a deposit at `mpos - Y` (a different block:
        // y=64 -> block y=4, y=63 -> block y=3), proving the cross-block read.
        let mpos = BlockPos { x: 5, y: 64, z: 7 };
        let dpos = BlockPos { x: 5, y: 63, z: 7 };
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        // Target raw item 10; the worker mirror says 100 (a derived hint only).
        assert!(unsafe { factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, 10, 100, 50) });

        // Seed the deposit block's NATIVE metadata (the storage of record) and
        // the drill block's output list.
        TEST_META.with(|s| {
            s.borrow_mut().insert(
                block_store_key(dpos),
                vec![
                    (
                        block_store_list_name(dpos, "ore_type"),
                        b"factuanti:ore_iron".to_vec(),
                    ),
                    (block_store_list_name(dpos, "ore_purity"), b"50".to_vec()),
                    (block_store_list_name(dpos, "ore_max"), b"1000".to_vec()),
                    (
                        block_store_list_name(dpos, "ore_remaining"),
                        b"100".to_vec(),
                    ),
                ],
            );
        });
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(mpos),
                vec![(block_store_list_name(mpos, "output"), vec![])],
            );
        });

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [FactoryBatchOpPod {
            kind: OP_KIND_MINER_EXTRACT,
            x: mpos.x,
            y: mpos.y,
            z: mpos.z,
            ..Default::default()
        }];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the extraction applies");

        // The drill output write carries the raw target item.
        let writes = &writes_buf[..prep.write_count as usize];
        assert!(
            writes.iter().any(|w| w.item_id == 10 && w.count == 1),
            "the drill output gains the raw item"
        );

        // The deposit counter metadata write decrements the NATIVE 100 -> 99.
        let meta = &meta_buf[..prep.meta_write_count as usize];
        assert_eq!(meta.len(), 1, "one deposit counter write");
        let key_end = meta[0].key.iter().position(|&b| b == 0).unwrap_or(16);
        assert_eq!(
            std::str::from_utf8(&meta[0].key[..key_end]).unwrap(),
            "ore_remaining"
        );
        let val = std::str::from_utf8(&meta[0].value[..meta[0].value_len as usize]).unwrap();
        assert_eq!(val, "99", "the native counter decrements by the yield");

        // Commit (sole close path), then the drill's Rust output reflects it.
        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        let stack = unsafe { factory_machine_take_output(handle, mpos.x, mpos.y, mpos.z, 10) };
        assert_eq!(stack.item_id, 10);
        assert_eq!(stack.count, 1);
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 step 8: a committed drill extraction reports DiscoverOre. The
    /// discovery used to be chained inside the eager `applyMinerOreDepletion`
    /// (now removed); it is re-hooked onto the drained-batch commit, so a
    /// committed coal extraction records the canonical BASE resource (item 2)
    /// and the Coal Discovery milestone fires on the next delta poll. The
    /// milestone is the observable proof the base id — not a raw grade or a
    /// stage id — was recorded.
    #[test]
    fn miner_extract_batch_fires_discovery() {
        let world = TempWorld::new("miner_discovery");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // A drill over a COAL deposit (base resource item 2 — the condition
        // of the Coal Discovery milestone).
        let mpos = BlockPos { x: 21, y: 64, z: 9 };
        let dpos = BlockPos { x: 21, y: 63, z: 9 };
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        // Target raw coal, normal grade (purity 50) = item 201.
        assert!(unsafe { factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, 201, 100, 50) });

        TEST_META.with(|s| {
            s.borrow_mut().insert(
                block_store_key(dpos),
                vec![
                    (
                        block_store_list_name(dpos, "ore_type"),
                        b"factuanti:ore_coal".to_vec(),
                    ),
                    (block_store_list_name(dpos, "ore_purity"), b"50".to_vec()),
                    (block_store_list_name(dpos, "ore_max"), b"1000".to_vec()),
                    (
                        block_store_list_name(dpos, "ore_remaining"),
                        b"100".to_vec(),
                    ),
                ],
            );
        });
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(mpos),
                vec![(block_store_list_name(mpos, "output"), vec![])],
            );
        });

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [FactoryBatchOpPod {
            kind: OP_KIND_MINER_EXTRACT,
            x: mpos.x,
            y: mpos.y,
            z: mpos.z,
            ..Default::default()
        }];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the coal extraction applies");
        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Polling deltas runs check_milestones: the committed extraction
        // recorded the coal base resource, so Coal Discovery (id 0,
        // DiscoverOre(2)) fires.
        let mut deltas = vec![SimDelta::dummy(); 16];
        let n = unsafe { factory_poll_deltas(handle, deltas.as_mut_ptr(), 16) };
        let fired: Vec<u8> = deltas[..n as usize]
            .iter()
            .filter(|d| d.delta_type == crate::sim::delta::DeltaType::MilestoneReached)
            .map(|d| unsafe { d.payload.milestone }.milestone_id)
            .collect();
        assert!(
            fired.contains(&0),
            "the committed coal extraction fires Coal Discovery (got {fired:?})"
        );

        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 first-use init: a drill extracting a deposit still UNINITIALIZED
    /// (readable store, no ore fields) derives the deterministic candidate
    /// (purity + capacity from content + world seed + position) and commits it
    /// atomically — the FOUR metadata fields (ore_type, ore_purity, ore_max,
    /// ore_remaining) plus the output write in one batch. The counter starts at
    /// max and decrements by the yield. The deposit identity is recovered from
    /// the drill's raw target item (the C++ sets it from the node below).
    #[test]
    fn miner_extract_batch_first_use_init() {
        let world = TempWorld::new("miner_init");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // The drill's raw target: iron normal grade. Resolve its id through the
        // registry so the test does not hard-code the sparse id scheme.
        let raw_item_id =
            crate::content::item_registry().name_to_id("factuanti:raw_iron_ore_normal");
        assert_ne!(raw_item_id, 0, "raw_iron_ore_normal must be registered");

        // A drill at `mpos` over an uninitialized deposit at `dpos = mpos - Y`.
        let mpos = BlockPos {
            x: 31,
            y: 64,
            z: 11,
        };
        let dpos = BlockPos {
            x: 31,
            y: 63,
            z: 11,
        };
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        assert!(unsafe {
            factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, raw_item_id, 3000, 50)
        });
        // Supply the world seed exactly as the C++ adapter does per world load.
        let seed = 0xC0FFEEu64;
        unsafe { factory_set_world_seed(handle, seed) };

        // The deposit block is READABLE but carries no ore metadata: an
        // unrelated marker field makes the store readable (the real provider
        // captures every loaded block) and the absent ore fields classify it
        // Uninitialized.
        TEST_META.with(|s| {
            s.borrow_mut().insert(
                block_store_key(dpos),
                vec![(
                    block_store_list_name(dpos, "unrelated_marker"),
                    b"1".to_vec(),
                )],
            );
        });
        // The drill block's (empty) output list gives the output write a home.
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(mpos),
                vec![(block_store_list_name(mpos, "output"), vec![])],
            );
        });

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [FactoryBatchOpPod {
            kind: OP_KIND_MINER_EXTRACT,
            x: mpos.x,
            y: mpos.y,
            z: mpos.z,
            ..Default::default()
        }];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the first-use extraction applies");

        // The output write carries the raw target item.
        let writes = &writes_buf[..prep.write_count as usize];
        assert!(
            writes
                .iter()
                .any(|w| w.item_id == raw_item_id as u32 && w.count == 1),
            "the drill output gains the raw item"
        );

        // The init commits ALL FOUR deposit fields (not just ore_remaining).
        let meta = &meta_buf[..prep.meta_write_count as usize];
        let field = |name: &str| -> Option<String> {
            meta.iter().find_map(|w| {
                let end = w.key.iter().position(|&b| b == 0).unwrap_or(16);
                let k = std::str::from_utf8(&w.key[..end]).ok()?;
                (k == name).then(|| {
                    std::str::from_utf8(&w.value[..w.value_len as usize])
                        .unwrap_or("")
                        .to_string()
                })
            })
        };
        assert_eq!(
            field("ore_type").as_deref(),
            Some("factuanti:ore_iron"),
            "the identity is recovered from the raw target"
        );
        assert_eq!(
            field("ore_max").as_deref(),
            Some("3000"),
            "iron initial_amount"
        );
        let purity: u8 = field("ore_purity").unwrap().parse().unwrap();
        assert!(matches!(purity, 25 | 50 | 75 | 100), "a valid grade");
        let remaining: u32 = field("ore_remaining").unwrap().parse().unwrap();
        assert_eq!(
            remaining, 2999,
            "the counter starts at max and decrements by the yield (1)"
        );

        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        let stack = unsafe { factory_machine_take_output(handle, mpos.x, mpos.y, mpos.z, 10) };
        assert_eq!(stack.item_id, raw_item_id);
        assert_eq!(stack.count, 1);

        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 conservation (guide 11a F07 §6 test 2): two extraction ops resolving
    /// to ONE deposit cannot duplicate it. The shared poststate overlay folds
    /// the first extraction's decrement into the second, exactly one
    /// first-use initialization is committed (a single 4-field metadata write),
    /// and the counter ends at `max - 2*yield` — so `consumed + remaining ==
    /// max` (no double-spend, no second independent init).
    ///
    /// NOTE on the proxy: `deposit_pos = miner_pos - Y` is injective, so two
    /// DISTINCT miners can never share a deposit node under the current model;
    /// the guide's literal two-miners-one-deposit race needs a shared-deposit
    /// target (a deposit-model decision). This drives the same machinery with
    /// two ops on one deposit. (A second op on the same MINER position is not a
    /// live scenario — one drill emits one hint per cycle — so the drill output
    /// accumulation for that unreachable case is deliberately not asserted.)
    #[test]
    fn miner_extract_batch_two_ops_conserve_one_deposit() {
        let world = TempWorld::new("miner_conserve");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let raw_item_id =
            crate::content::item_registry().name_to_id("factuanti:raw_iron_ore_normal");
        assert_ne!(raw_item_id, 0);

        let mpos = BlockPos {
            x: 41,
            y: 64,
            z: 13,
        };
        let dpos = BlockPos {
            x: 41,
            y: 63,
            z: 13,
        };
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        assert!(unsafe {
            factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, raw_item_id, 3000, 50)
        });
        unsafe { factory_set_world_seed(handle, 0xC0FFEEu64) };

        // Uninitialized but readable deposit (marker field, no ore fields).
        TEST_META.with(|s| {
            s.borrow_mut().insert(
                block_store_key(dpos),
                vec![(
                    block_store_list_name(dpos, "unrelated_marker"),
                    b"1".to_vec(),
                )],
            );
        });
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(mpos),
                vec![(block_store_list_name(mpos, "output"), vec![])],
            );
        });

        assert!(unsafe { factory_write_transaction_begin(handle) });
        // Two extraction ops resolving to the SAME deposit (same drill position).
        let ops = [
            FactoryBatchOpPod {
                kind: OP_KIND_MINER_EXTRACT,
                x: mpos.x,
                y: mpos.y,
                z: mpos.z,
                ..Default::default()
            },
            FactoryBatchOpPod {
                kind: OP_KIND_MINER_EXTRACT,
                x: mpos.x,
                y: mpos.y,
                z: mpos.z,
                ..Default::default()
            },
        ];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                2,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "both extractions apply");

        // Exactly one first-use init: a single set of four metadata fields for
        // the deposit (deduplicated), with the counter folded across both ops.
        let meta = &meta_buf[..prep.meta_write_count as usize];
        assert_eq!(
            meta.len(),
            4,
            "one deposit => one 4-field init write set, got {}",
            meta.len()
        );
        let field = |name: &str| -> Option<String> {
            meta.iter().find_map(|w| {
                let end = w.key.iter().position(|&b| b == 0).unwrap_or(16);
                let k = std::str::from_utf8(&w.key[..end]).ok()?;
                (k == name).then(|| {
                    std::str::from_utf8(&w.value[..w.value_len as usize])
                        .unwrap_or("")
                        .to_string()
                })
            })
        };
        assert_eq!(field("ore_type").as_deref(), Some("factuanti:ore_iron"));
        assert_eq!(field("ore_max").as_deref(), Some("3000"));
        let remaining: u32 = field("ore_remaining").unwrap().parse().unwrap();
        // Conservation: two yields consumed, counter folded to max - 2.
        assert_eq!(remaining, 2998, "max - 2*yield (overlay folded both ops)");
        assert_eq!(2u32 + remaining, 3000, "consumed + remaining == max");

        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 manual dig (guide 11a F07 §6 test 4): a successful first manual dig
    /// through the drained batch atomically writes the initial deposit fields
    /// and `remaining = max - 1` together with the player output (exactly one
    /// raw item); a subsequent initialized dig decrements the ACTUAL native
    /// counter by 1 without resetting it (a single `ore_remaining` write).
    #[test]
    fn manual_dig_batch_first_use_init_and_decrement() {
        let world = TempWorld::new("mdig_init");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let dpos = BlockPos {
            x: 51,
            y: 63,
            z: 15,
        };
        let player_key = b"mdig01".to_vec();
        // A readable but Uninitialized deposit + an empty (but valid) player
        // main inventory.
        seed_deposit_meta(dpos, vec![]);
        seed_player_main(&player_key, 32, &[]);
        let seed = 0xC0FFEEu64;
        unsafe { factory_set_world_seed(handle, seed) };

        // The expected drop: the raw grade drawn from the deterministic purity.
        let purity = crate::content::ores::compute_ore_purity(
            seed,
            dpos.x,
            dpos.y,
            dpos.z,
            "factuanti:ore_iron",
        );
        let drop_name = crate::content::ores::raw_item_name("factuanti:ore_iron", purity).unwrap();
        let drop_id = crate::content::item_registry().name_to_id(&drop_name) as u32;

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [manual_dig_op(dpos, &player_key, "factuanti:ore_iron")];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the first-use dig applies");
        assert_eq!(prep.manual_dig_decision, 1, "Extract");
        assert_eq!(prep.manual_dig_exhausted, 0);

        // The player write yields exactly the raw grade item (count 1) for the
        // digger.
        let pw = &player_buf[..prep.player_write_count as usize];
        assert_eq!(pw.len(), 1, "one player output write");
        assert_eq!(pw[0].item_id, drop_id);
        assert_eq!(pw[0].count, 1);
        assert_eq!(
            &pw[0].player_key[..pw[0].player_key_len as usize],
            &player_key[..],
            "the write targets the digger"
        );

        // The init commits ALL FOUR deposit fields (not just ore_remaining).
        let meta = &meta_buf[..prep.meta_write_count as usize];
        let field = |name: &str| -> Option<String> {
            meta.iter().find_map(|w| {
                let end = w.key.iter().position(|&b| b == 0).unwrap_or(16);
                let k = std::str::from_utf8(&w.key[..end]).ok()?;
                (k == name).then(|| {
                    std::str::from_utf8(&w.value[..w.value_len as usize])
                        .unwrap_or("")
                        .to_string()
                })
            })
        };
        assert_eq!(field("ore_type").as_deref(), Some("factuanti:ore_iron"));
        assert_eq!(field("ore_max").as_deref(), Some("3000"));
        let purity_w: u8 = field("ore_purity").unwrap().parse().unwrap();
        assert_eq!(purity_w, purity, "the committed grade matches the draw");
        let remaining: u32 = field("ore_remaining").unwrap().parse().unwrap();
        assert_eq!(
            remaining, 2999,
            "the counter starts at max and decrements by the yield (1)"
        );

        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Simulate the native apply (the C++ adapter's job): the deposit is now
        // initialized at 2999 and the player holds the raw item in slot 0. A
        // subsequent dig decrements the ACTUAL counter by 1 (a single
        // ore_remaining write — no re-init) and merges the yield into the
        // existing stack.
        let purity_s = purity.to_string();
        seed_deposit_meta(
            dpos,
            vec![
                ("ore_type", "factuanti:ore_iron"),
                ("ore_purity", &purity_s),
                ("ore_max", "3000"),
                ("ore_remaining", "2999"),
            ],
        );
        seed_player_main(&player_key, 32, &[(0, drop_id as u16, 1)]);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops2 = [manual_dig_op(dpos, &player_key, "factuanti:ore_iron")];
        let mut meta_buf2: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf2: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf2: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut writes_buf2: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut prep2 = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf2.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf2.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf2.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf2.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops2.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep2,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep2.status, 0, "the second dig applies");
        assert_eq!(prep2.manual_dig_decision, 1);
        // A single ore_remaining write (no re-init): 2999 -> 2998.
        let meta2 = &meta_buf2[..prep2.meta_write_count as usize];
        assert_eq!(
            meta2.len(),
            1,
            "an initialized dig writes only ore_remaining"
        );
        let end = meta2[0].key.iter().position(|&b| b == 0).unwrap_or(16);
        assert_eq!(
            std::str::from_utf8(&meta2[0].key[..end]).unwrap(),
            "ore_remaining"
        );
        let val = std::str::from_utf8(&meta2[0].value[..meta2[0].value_len as usize]).unwrap();
        assert_eq!(
            val, "2998",
            "the actual counter decrements by 1 without resetting"
        );
        // The player write merges into the existing stack (slot 0: 1 -> 2).
        let pw2 = &player_buf2[..prep2.player_write_count as usize];
        assert_eq!(pw2.len(), 1);
        assert_eq!(pw2[0].slot_index, 0);
        assert_eq!(pw2[0].count, 2, "merges into the existing stack");
        let batch_id2 = prep2.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id2) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 manual dig (guide 11a F07 §6 test 3): a full player inventory
    /// refuses the dig BEFORE any mutation — the batch reports
    /// RefusedInventoryFull with NO player output and NO deposit metadata
    /// write, so an absent deposit stays absent (never zero/initialized) and
    /// no journal record is durably written.
    #[test]
    fn manual_dig_batch_full_inventory_refuses() {
        let world = TempWorld::new("mdig_full");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let dpos = BlockPos {
            x: 61,
            y: 63,
            z: 17,
        };
        let player_key = b"mdig02".to_vec();
        // An UNINITIALIZED (absent-metadata) deposit + a FULL player inventory
        // (every slot at the registry limit with the drawn drop item, so the
        // 1-unit yield cannot fit).
        seed_deposit_meta(dpos, vec![]);
        let seed = 0xC0FFEEu64;
        unsafe { factory_set_world_seed(handle, seed) };
        let purity = crate::content::ores::compute_ore_purity(
            seed,
            dpos.x,
            dpos.y,
            dpos.z,
            "factuanti:ore_iron",
        );
        let drop_name = crate::content::ores::raw_item_name("factuanti:ore_iron", purity).unwrap();
        let drop_id = crate::content::item_registry().name_to_id(&drop_name);
        let limit = crate::sim::stack_limit(drop_id);
        let full: Vec<(u32, u16, u32)> = (0..32).map(|i| (i, drop_id, limit)).collect();
        seed_player_main(&player_key, 32, &full);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [manual_dig_op(dpos, &player_key, "factuanti:ore_iron")];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 1, "the full-inventory dig is refused");
        assert_eq!(prep.manual_dig_decision, 2, "RefusedInventoryFull");
        assert_eq!(prep.player_write_count, 0, "no player output on refusal");
        assert_eq!(prep.meta_write_count, 0, "no deposit init on refusal");
        assert!(unsafe { factory_write_transaction_end(handle) });

        // The refusal wrote NO durable record: the fresh world's journal holds
        // no prepared batch (the absent deposit stays absent).
        let journal = world.path().join("factuanti_journal.log");
        if journal.exists() {
            let bytes = std::fs::read(&journal).unwrap();
            let scan = super::super::sim::persistence::journal_file::scan_journal(&bytes);
            assert!(
                scan.unresolved_prepared().is_none(),
                "a refused dig leaves no prepared record"
            );
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 manual dig (guide 11a F07 §6 test 3, initialized case): a full
    /// inventory refuses a dig on an ALREADY-INITIALIZED deposit too — no
    /// decrement, no player output, and the deposit keeps its initialized
    /// counter (never reset, never zeroed).
    #[test]
    fn manual_dig_batch_full_inventory_refuses_initialized() {
        let world = TempWorld::new("mdig_full_init");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let dpos = BlockPos {
            x: 62,
            y: 63,
            z: 17,
        };
        let player_key = b"mdig04".to_vec();
        // An initialized deposit (purity 50 -> the normal raw grade) + a FULL
        // player inventory (every slot at the registry limit with that grade).
        seed_deposit_meta(
            dpos,
            vec![
                ("ore_type", "factuanti:ore_iron"),
                ("ore_purity", "50"),
                ("ore_max", "3000"),
                ("ore_remaining", "2500"),
            ],
        );
        let drop_id = crate::content::item_registry().name_to_id("factuanti:raw_iron_ore_normal");
        let limit = crate::sim::stack_limit(drop_id);
        let full: Vec<(u32, u16, u32)> = (0..32).map(|i| (i, drop_id, limit)).collect();
        seed_player_main(&player_key, 32, &full);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [manual_dig_op(dpos, &player_key, "factuanti:ore_iron")];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(
            prep.status, 1,
            "the full-inventory dig on an initialized deposit is refused"
        );
        assert_eq!(prep.manual_dig_decision, 2, "RefusedInventoryFull");
        assert_eq!(prep.player_write_count, 0, "no player output on refusal");
        assert_eq!(
            prep.meta_write_count, 0,
            "no decrement on refusal (the counter stays 2500)"
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 manual dig (guide 11a F07 §6 test 5): only an initialized ZERO
    /// counter returns RefusedEmpty; an Uninitialized deposit is NOT empty (it
    /// first-use initializes and applies).
    #[test]
    fn manual_dig_batch_refused_empty_only_initialized_zero() {
        let world = TempWorld::new("mdig_empty");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );
        let seed = 0xC0FFEEu64;
        unsafe { factory_set_world_seed(handle, seed) };
        let player_key = b"mdig03".to_vec();

        // Case A: an initialized ZERO counter -> RefusedEmpty (decision 3).
        let dpos_a = BlockPos {
            x: 71,
            y: 63,
            z: 19,
        };
        seed_deposit_meta(
            dpos_a,
            vec![
                ("ore_type", "factuanti:ore_iron"),
                ("ore_purity", "50"),
                ("ore_max", "3000"),
                ("ore_remaining", "0"),
            ],
        );
        seed_player_main(&player_key, 32, &[]);
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [manual_dig_op(dpos_a, &player_key, "factuanti:ore_iron")];
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 1, "the initialized-zero dig is refused");
        assert_eq!(prep.manual_dig_decision, 3, "RefusedEmpty");
        assert_eq!(prep.player_write_count, 0);
        assert_eq!(prep.meta_write_count, 0);
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Case B: an UNINITIALIZED deposit is NOT empty — it first-use
        // initializes and applies (decision 1).
        let dpos_b = BlockPos {
            x: 72,
            y: 63,
            z: 19,
        };
        seed_deposit_meta(dpos_b, vec![]);
        seed_player_main(&player_key, 32, &[]);
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops_b = [manual_dig_op(dpos_b, &player_key, "factuanti:ore_iron")];
        let mut meta_buf_b: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf_b: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf_b: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut writes_buf_b: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut prep_b = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf_b.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf_b.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf_b.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf_b.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops_b.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep_b,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(
            prep_b.status, 0,
            "the uninitialized dig applies (not empty)"
        );
        assert_eq!(prep_b.manual_dig_decision, 1, "Extract");
        assert!(unsafe { factory_write_transaction_end(handle) });

        unsafe {
            factory_destroy(handle);
        }
    }

    /// F07 manual dig (guide 11a F07 §6 test 4, exhaustion): a manual dig that
    /// brings an initialized deposit to its initialized zero marks it exhausted
    /// and the commit clears every miner targeting it
    /// (`factory_clear_miners_targeting_locked`) — an exhausted deposit stops
    /// all attached drills.
    #[test]
    fn manual_dig_batch_exhaustion_clears_targeting_miners() {
        let world = TempWorld::new("mdig_exhaust");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // A drill over an initialized deposit holding exactly 1 unit:
        // `dpos = mpos - Y`, so the drill at `mpos` targets `dpos`.
        let mpos = BlockPos {
            x: 81,
            y: 64,
            z: 13,
        };
        let dpos = BlockPos {
            x: 81,
            y: 63,
            z: 13,
        };
        let raw_item_id =
            crate::content::item_registry().name_to_id("factuanti:raw_iron_ore_normal");
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        assert!(unsafe {
            factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, raw_item_id, 3000, 50)
        });
        // The drill targets the deposit (non-zero) before the dig.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            assert_ne!(
                sim.get_machine(mpos).unwrap().miner_target_item,
                0,
                "the drill targets the deposit before the dig"
            );
        }

        // An initialized deposit with 1 unit: one manual dig exhausts it.
        let player_key = b"mdig05".to_vec();
        seed_deposit_meta(
            dpos,
            vec![
                ("ore_type", "factuanti:ore_iron"),
                ("ore_purity", "50"),
                ("ore_max", "3000"),
                ("ore_remaining", "1"),
            ],
        );
        seed_player_main(&player_key, 32, &[]);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [manual_dig_op(dpos, &player_key, "factuanti:ore_iron")];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut meta_buf: [FactoryMetaWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut player_buf: [FactoryPlayerWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: meta_buf.as_mut_ptr(),
            meta_write_count: 0,
            meta_writes_cap: 16,
            player_writes: player_buf.as_mut_ptr(),
            player_write_count: 0,
            player_writes_cap: 16,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the exhausting dig applies");
        assert_eq!(prep.manual_dig_decision, 1, "Extract");
        assert_eq!(prep.manual_dig_exhausted, 1, "the dig exhausts the deposit");

        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // The commit cleared the drill targeting the exhausted deposit.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            assert_eq!(
                sim.get_machine(mpos).unwrap().miner_target_item,
                0,
                "the exhausted deposit clears the targeting drill"
            );
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    #[test]
    fn batch_cas_revalidation_detects_native_change() {
        let world = TempWorld::new("cas");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // Seed a furnace and its block's native pre-state (unique position so
        // the thread-local test store never collides with another case).
        let pos = BlockPos {
            x: 11,
            y: 64,
            z: -21,
        };
        let (_recipe_id, input_item, _output_item) = seed_furnace(handle, pos);
        let key = block_store_key(pos);
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                key.clone(),
                vec![
                    (
                        block_store_list_name(pos, "input"),
                        vec![(0u32, input_item as u32, 1u32)],
                    ),
                    (block_store_list_name(pos, "output"), vec![]),
                ],
            );
        });

        // Open the transaction and prepare the drained batch.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [FactoryBatchOpPod {
            kind: OP_KIND_CYCLE_COMPLETE,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            ..Default::default()
        }];
        let mut writes_buf: [FactoryInvWritePod; 64] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 8] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 8,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 64,
            meta_writes: std::ptr::null_mut(),
            meta_write_count: 0,
            meta_writes_cap: 0,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the batch prepares");

        // CAS revalidation with the native store untouched: every preimage
        // still matches.
        assert_eq!(
            unsafe {
                factory_batch_verify_preimages_locked(
                    handle,
                    Some(test_provider),
                    std::ptr::null_mut(),
                )
            },
            PERSIST_STATUS_OK
        );

        // Simulate a concurrent native edit to the touched store (a player
        // changed the input stack). The live hash now diverges from the
        // recorded preimage.
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                key.clone(),
                vec![
                    (
                        block_store_list_name(pos, "input"),
                        vec![(0u32, input_item as u32, 99u32)],
                    ),
                    (block_store_list_name(pos, "output"), vec![]),
                ],
            );
        });

        // The CAS revalidation now detects the mismatch: the caller must stop
        // (no apply, no commit) and leave the record prepared for read-only
        // recovery (§6.1).
        assert_eq!(
            unsafe {
                factory_batch_verify_preimages_locked(
                    handle,
                    Some(test_provider),
                    std::ptr::null_mut(),
                )
            },
            PERSIST_STATUS_CAS_MISMATCH
        );

        // The batch was never committed: the prepared record stays unresolved.
        let journal = std::fs::read(world.path().join("factuanti_journal.log")).unwrap();
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal);
        assert!(scan.unresolved_prepared().is_some());

        unsafe {
            factory_write_transaction_end(handle);
            factory_destroy(handle);
        }
    }

    #[test]
    fn legacy_world_quarantines_read_only() {
        let world = TempWorld::new("legacy");
        let handle = factory_init();
        init_world(handle, &world);

        // An existing world without Rust files quarantines (§6.1).
        let mut out = zeroed::<FactoryRecoverOutPod>();
        let st =
            unsafe { factory_persistence_recover(handle, 1, None, std::ptr::null_mut(), &mut out) };
        assert_eq!(st, PERSIST_STATUS_OK);
        assert_eq!(out.plan, 3);
        assert_eq!(out.quarantine_reason, 8, "LegacyWorldNoRustState");

        // Every mutator refuses explicitly.
        let mut snapshot_id = 0u64;
        assert_eq!(
            unsafe { factory_persistence_save_snapshot(handle, &mut snapshot_id) },
            PERSIST_STATUS_READ_ONLY
        );
        let mut status = zeroed::<FactoryPersistenceStatusPod>();
        assert_eq!(
            unsafe { factory_persistence_status(handle, &mut status) },
            PERSIST_STATUS_OK
        );
        assert_eq!(status.read_only, 1);
        // No files were created by the quarantined recovery.
        assert!(!world.path().join("factuanti_sim.dat").exists());
        assert!(!world.path().join("factuanti_journal.log").exists());

        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn snapshot_save_and_restore_round_trip() {
        let world = TempWorld::new("snapshot");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // Seed a furnace with an input and save a snapshot.
        let pos = BlockPos {
            x: -5,
            y: 70,
            z: 33,
        };
        let (_recipe_id, input_item, _output_item) = seed_furnace(handle, pos);
        let mut snapshot_id = 0u64;
        assert_eq!(
            unsafe { factory_persistence_save_snapshot(handle, &mut snapshot_id) },
            PERSIST_STATUS_OK
        );
        assert_eq!(snapshot_id, 1);
        assert!(world.path().join("factuanti_sim.dat").exists());

        // Restart: the snapshot restores the machine state.
        let handle2 = factory_init();
        init_world(handle2, &world);
        let mut out2 = zeroed::<FactoryRecoverOutPod>();
        let st = unsafe {
            factory_persistence_recover(handle2, 1, None, std::ptr::null_mut(), &mut out2)
        };
        assert_eq!(st, PERSIST_STATUS_OK);
        assert_eq!(out2.plan, 1);
        assert_eq!(out2.machines_created, 1);
        // The input survived the round trip. The guard scope ends BEFORE
        // the handles are destroyed (a guard outliving its mutex is a
        // use-after-free on unlock).
        {
            let h = unsafe { &*handle2 };
            let sim = h.sim.lock().unwrap();
            let machine = sim.machines.get(&pos).expect("machine restored");
            assert_eq!(machine.input[0].item_id, input_item);
            assert_eq!(machine.input[0].count, 1);
            assert_eq!(machine.recipe_id, 0);
        }

        unsafe {
            factory_destroy(handle);
            factory_destroy(handle2);
        }
    }

    #[test]
    fn checkpoint_writes_snapshot_and_compacts_journal() {
        let world = TempWorld::new("checkpoint");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // The manager's 60 s deadline has not elapsed: no checkpoint.
        assert_eq!(unsafe { factory_persistence_maybe_checkpoint(handle) }, 0);
        assert!(!world.path().join("factuanti_sim.dat").exists());

        // Drive the deadline: rewind the manager's last-checkpoint origin by
        // constructing the situation directly (the FFI exposes no clock).
        {
            let h = unsafe { &*handle };
            let mut persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_mut().unwrap();
            // Shift the deadline origin 61 s into the past.
            slot.manager.force_checkpoint_deadline_for_test();
        }
        assert_eq!(
            unsafe { factory_persistence_maybe_checkpoint(handle) },
            1,
            "the deadline checkpoint runs"
        );
        assert!(world.path().join("factuanti_sim.dat").exists());
        // The journal is compacted to its anchor.
        let journal = std::fs::read(world.path().join("factuanti_journal.log")).unwrap();
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal);
        assert!(scan.records.is_empty());
        assert_eq!(
            scan.tail,
            super::super::sim::persistence::journal_file::JournalTail::Complete
        );

        unsafe { factory_destroy(handle) };
    }

    // === F04 SimWriteTransaction guard discipline ===========================

    #[test]
    fn locked_batch_calls_fail_fast_without_transaction() {
        let world = TempWorld::new("guard_notx");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // Prepare without an open transaction: fail fast, no mutation, no
        // journal record. Capture the journal baseline first.
        let journal_before =
            std::fs::read(world.path().join("factuanti_journal.log")).unwrap_or_default();
        let mut prep = zeroed::<FactoryBatchPrepareOutPod>();
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                std::ptr::null(),
                0,
                None,
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_NO_TRANSACTION);

        // Commit without an open transaction: fail fast.
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, 1) },
            PERSIST_STATUS_NO_TRANSACTION
        );

        // The refused calls wrote nothing: the journal is byte-identical and
        // holds no unresolved prepared record.
        let journal_after =
            std::fs::read(world.path().join("factuanti_journal.log")).unwrap_or_default();
        assert_eq!(
            journal_before, journal_after,
            "refused calls mutated nothing"
        );
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal_after);
        assert!(scan.unresolved_prepared().is_none());

        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn write_transaction_nested_begin_and_unowned_end_fail() {
        let handle = factory_init();
        // begin on this thread succeeds.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        // A nested begin (same thread) fails: at most one active transaction.
        assert!(!unsafe { factory_write_transaction_begin(handle) });
        // end on the owning thread succeeds.
        assert!(unsafe { factory_write_transaction_end(handle) });
        // end without an open transaction fails.
        assert!(!unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn write_transaction_cross_thread_locked_call_fails() {
        let world = TempWorld::new("guard_xthread");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        // Open the transaction on THIS thread.
        assert!(unsafe { factory_write_transaction_begin(handle) });

        // A different thread calling the locked prepare must fail fast (it does
        // not own the transaction), even though the transaction is active. The
        // handle crosses as a `usize` (Send) and is cast back inside the thread.
        let handle_addr = handle as usize;
        let result = std::thread::spawn(move || {
            let h = handle_addr as *mut FactoryHandle;
            let mut prep = zeroed::<FactoryBatchPrepareOutPod>();
            unsafe {
                factory_batch_prepare_locked(
                    h,
                    std::ptr::null(),
                    0,
                    None,
                    std::ptr::null_mut(),
                    &mut prep,
                )
            }
        })
        .join()
        .expect("cross-thread prepare must not panic");
        assert_eq!(result, PREP_STATUS_NO_TRANSACTION);

        // The owning thread can still close its transaction.
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn write_transaction_invalid_handles_fail() {
        // Null handle: begin/end refuse.
        assert!(!unsafe { factory_write_transaction_begin(std::ptr::null_mut()) });
        assert!(!unsafe { factory_write_transaction_end(std::ptr::null_mut()) });
        // Bogus handle (wrong magic): refuse without touching memory.
        let bogus = Box::into_raw(Box::new(FactoryHandle {
            magic: 0xDEAD_BEEF,
            sim: Mutex::new(FactorySim::new(1)),
            persistence: Mutex::new(None),
            write_tx_owner: AtomicU64::new(0),
            world_seed: AtomicU64::new(WORLD_SEED_UNSET),
        }));
        assert!(!unsafe { factory_write_transaction_begin(bogus) });
        assert!(!unsafe { factory_write_transaction_end(bogus) });
        unsafe {
            drop(Box::from_raw(bogus));
        }
    }
}
/// NODEMETA list of a client inventory action. The engine adapter calls it
/// beside `check_inv_access` and BEFORE `a->apply(...)`; denial applies
/// nothing and the engine's inventory re-send repairs the client prediction.
///
/// Rules (WP2 first landing):
/// - a position that is not a Factuanti machine inventory: ALLOW — the
///   engine owns native-wins for every other inventory;
/// - a destination write into a machine "output" list: DENY — players never
///   write machine output (it would corrupt production accounting);
/// - every other machine list (source takes, input puts): ALLOW — the
///   engine's own merge semantics apply; F10 unlock gating and F11
///   recipe-aware rules extend this query later.
///
/// Fail-closed: a null handle/pod or a caught panic denies.
///
/// # Safety
/// `handle` from `factory_init` (or null); `pod` valid for the call.
#[no_mangle]
pub unsafe extern "C" fn factory_inventory_edit_veto_locked(
    handle: *mut FactoryHandle,
    pod: *const FactoryInventoryVetoPod,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || pod.is_null() {
            return 0; // fail closed
        }
        let Some(sim) = sim_lock(handle) else {
            return 0; // fail closed
        };
        let query = &*pod;
        let list = {
            let end = query.list_name.iter().position(|&b| b == 0).unwrap_or(16);
            String::from_utf8_lossy(&query.list_name[..end]).into_owned()
        };
        let pos = BlockPos {
            x: query.x,
            y: query.y,
            z: query.z,
        };
        // Only machine inventories are Factuanti-gated in WP2; every other
        // inventory is engine-owned (native-wins).
        if !sim.machines.contains_key(&pos) {
            return 1;
        }
        if query.role == 1 && list == "output" {
            return 0; // players never write machine output
        }
        1
    }))
    .unwrap_or(0)
}

#[cfg(test)]
mod veto_tests {
    use super::*;
    use crate::sim::MachineType;

    fn veto_pod(x: i16, y: i16, z: i16, list: &str, role: u32) -> FactoryInventoryVetoPod {
        let mut pod = FactoryInventoryVetoPod {
            x,
            y,
            z,
            _pad: 0,
            list_name: [0; 16],
            role,
            item_id: 0,
            count: 0,
            _pad2: 0,
        };
        let bytes = list.as_bytes();
        pod.list_name[..bytes.len().min(15)].copy_from_slice(&bytes[..bytes.len().min(15)]);
        pod
    }

    #[test]
    fn veto_rules_on_machine_lists() {
        let handle = factory_init();
        assert!(!handle.is_null());
        // A furnace at (0, 0, 0).
        unsafe {
            assert!(factory_add_machine(handle, 0, 0, 0, 1)); // MTP_FURNACE

            // Destination write into "output": DENIED.
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, &veto_pod(0, 0, 0, "output", 1)),
                0
            );
            // Destination write into "input": allowed (engine merge).
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, &veto_pod(0, 0, 0, "input", 1)),
                1
            );
            // Source takes from "output": allowed.
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, &veto_pod(0, 0, 0, "output", 0)),
                1
            );
            // Source takes from "input": allowed.
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, &veto_pod(0, 0, 0, "input", 0)),
                1
            );
            // A position that is not a Factuanti machine: allowed
            // (engine-owned inventory, native-wins).
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, &veto_pod(42, 7, -3, "main", 1)),
                1
            );
            // Fail-closed: null pod denies.
            assert_eq!(
                factory_inventory_edit_veto_locked(handle, std::ptr::null()),
                0
            );
            factory_destroy(handle);
        }
    }

    #[test]
    fn pod_layout_abi() {
        // The C++ mirror in factory_bridge.h pins the same layout.
        assert_eq!(std::mem::size_of::<FactoryInventoryVetoPod>(), 36);
        assert_eq!(std::mem::align_of::<FactoryInventoryVetoPod>(), 4);
        let _ = MachineType::Furnace as u32;
    }
}
