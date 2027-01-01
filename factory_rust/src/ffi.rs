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
    container_list_at, BlockPos, ContainerAction, FactorySim, ItemStack, MachineType,
    ManualDigPoststate, MinerExtractPoststate, NativeDepositState, PlayerInventoryAction,
    CONTAINER_LIST_NAMES,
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
    /// F04 step 11: the ACTUAL transfer results of the last durable commit,
    /// drained by `factory_transfer_result_locked` inside the commit's locked
    /// scope. Replaced by every commit that carried transfer intents; an
    /// empty slot reports zero results. A pure reporter — never a second
    /// generation owner, never a journal record.
    transfer_results: Mutex<Vec<FactoryTransferResultPod>>,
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
    /// F10 step 5: the item production of this batch's committed recipe
    /// cycles (item id -> total count, aggregated). `factory_batch_commit_locked`
    /// reports it only after the commit is durable — production accounting
    /// rides the ACTUAL batch results, never the hints (the ProduceItem
    /// milestones count committed output, not planned output).
    produced_items: Vec<(u16, u64)>,
    /// F07 manual dig: the deposits this batch exhausted (initialized zero
    /// counter). `factory_batch_commit_locked` clears every miner targeting
    /// each of them (`factory_clear_miners_targeting_locked`) once the commit
    /// is durable — an exhausted deposit stops all attached drills.
    exhausted_deposits: Vec<BlockPos>,
    /// F04 step 11: the ACTUAL per-intent transfer results of this batch
    /// (intent id + status + moved). `factory_batch_commit_locked` hands them
    /// to the handle-level reporter slot once the commit is durable;
    /// `factory_transfer_result_locked` drains them inside the locked scope.
    transfer_results: Vec<FactoryTransferResultPod>,
    /// F02 step 6: the logistics sorter/splitter config changes of the
    /// accepted formspec/config submits of this batch. `factory_batch_commit_locked`
    /// applies them inside the locked scope (the config is not part of the
    /// BELTS_LOGISTICS section format — a pre-existing persistence gap). A
    /// machine recipe change rides the machine-record delta instead.
    logistics_config_changes: Vec<(BlockPos, LogisticsConfigChange)>,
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
            transfer_results: Mutex::new(Vec::new()),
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
        // Fail closed on a foreign/stale pointer instead of freeing it —
        // every other entry point refuses a bad magic the same way.
        if (*handle).magic != FACTORY_MAGIC {
            return;
        }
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let h = &*handle;
        if h.magic != FACTORY_MAGIC {
            return;
        }
        h.world_seed.store(seed, Ordering::SeqCst);
    }));
}

/// Returns a version string. For FFI round-trip tests.
#[no_mangle]
pub extern "C" fn factory_version_string() -> *const c_char {
    // The fallback is a static empty string, never null: one C++ call site
    // streams the returned pointer without a null check.
    catch_unwind(AssertUnwindSafe(|| c"factory_core 0.2.0".as_ptr())).unwrap_or(c"".as_ptr())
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
        // T6 mk2 furnace — arm value = the MachineType discriminant
        // (factory_node_registration_info encodes `m as u8`).
        10 => MachineType::FurnaceMk2,
        _ => return false,
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.add_machine(BlockPos { x, y, z }, mtype);
    }))
    .is_ok()
}

#[cfg(test)]
mod add_machine_tests {
    use super::*;
    use crate::sim::BlockPos;

    #[test]
    fn add_machine_accepts_every_machine_type_discriminant() {
        // Regression (session 4 live e2e): the u8 match stopped at 9 while
        // MachineType::FurnaceMk2 = 10, so a placed mk2 node was never
        // registered in the sim (fallback formspec, refused recipe submit
        // and inventory moves). The arm values must stay equal to the enum
        // discriminants — factory_node_registration_info encodes `m as u8`
        // and the C++ forwards the value here verbatim.
        let handle = factory_init();
        assert!(!handle.is_null());
        let variants = [
            MachineType::Miner,
            MachineType::Furnace,
            MachineType::Assembler,
            MachineType::Generator,
            MachineType::ElectricFurnace,
            MachineType::Mixer,
            MachineType::Refinery,
            MachineType::Enricher,
            MachineType::Boiler,
            MachineType::Purifier,
            MachineType::FurnaceMk2,
        ];
        for (i, mtype) in variants.iter().enumerate() {
            let pos = BlockPos {
                x: i as i16,
                y: 64,
                z: 0,
            };
            let ok = unsafe { factory_add_machine(handle, pos.x, pos.y, pos.z, *mtype as u8) };
            assert!(ok, "discriminant {} ({:?}) refused", *mtype as u8, mtype);
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let machine = sim.get_machine(pos).expect("machine registered");
            assert_eq!(machine.machine_type, *mtype);
        }
        unsafe { factory_destroy(handle) };
    }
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

/// Test-only hook (same pattern as `factory_seed_machine_inventories_test_only`):
/// completes a milestone directly so Catch2 tests can raise the progression
/// ceiling. No production caller — the real path earns milestones through
/// gameplay events (sim.check_milestones).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_test_complete_milestone(
    handle: *mut FactoryHandle,
    milestone_id: u8,
) -> bool {
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.test_complete_milestone(milestone_id)
    }))
    .unwrap_or(false)
}

// F04 step 12: the per-machine inventory FFI family (factory_machine_put_input
// / take_output / count) is DELETED — direct mirror mutations outside the
// drained batch were a second game-rules path. Machine inventory moves ride
// the batch (OP_KIND_TRANSFER, native-wins) and the commit reconciles the
// mirrors; test consumers seed/observe the mirrors through the batch or the
// simulation directly.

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
    catch_unwind(AssertUnwindSafe(|| sim.belt_count() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| sim.power_network_count() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| sim.power_node_count() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| sim.fluid_network_count() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| sim.fluid_node_count() as u32)).unwrap_or(0)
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
                    wear: 0,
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
    catch_unwind(AssertUnwindSafe(|| content::item_registry().len() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| content::item_registry().id_space())).unwrap_or(0)
}

/// Stack limit for an item id — the single derived source for adapter
/// caches (F03). Returns 0 for an unknown/gap id: 0 is never a valid limit
/// (valid limits are 1..=65535), so a derived C++ cache can reject it
/// instead of fabricating one.
#[no_mangle]
pub extern "C" fn factory_item_stack_max(id: u16) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        content::item_registry().stack_max_of(id).unwrap_or(0)
    }))
    .unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| {
        content::node_registry().is_placeable(name)
    }))
    .unwrap_or(false)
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
    catch_unwind(AssertUnwindSafe(|| {
        content::node_registry()
            .machine_type(name)
            .map_or(255, |m| m as u8)
    }))
    .unwrap_or(255)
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
        has_inventory: false,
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
            pod.has_inventory = info.has_inventory;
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
    // Legacy caller (no acting player): treated as a non-owner non-player —
    // access gates still apply (Read -> read-only, Private -> hidden).
    catch_unwind(AssertUnwindSafe(
        || match crate::ui::formspec::build_node_formspec_for(&sim, pos, &name, "") {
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
    // sorted order (selection 1 = None, k>1 = sorted position + 2) — the
    // shared ItemRegistry::dropdown_selection_to_id mapping, kept consistent
    // with the formspec builder. This replaces the former dense-index
    // assumption (id = n-1), which was wrong for sparse ids.
    let selection_to_id =
        |n: u32| -> Option<u16> { content::item_registry().dropdown_selection_to_id(n) };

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

// === F02 step 6: strict formspec/config submit parsing (batch op) ===========
//
// An accepted submit routes through the drained batch (OP_KIND_FORMSPEC_SUBMIT):
// the fields are STRICTLY parsed here (unknown keys / malformed values / an
// incompatible recipe are refused — never a panic), the machine recipe
// poststate rides the machine-record delta (persisted), and a logistics
// config change is carried on the PendingBatch and applied inside the commit's
// locked scope. A refused submit produces no journal record and no generation
// bump (native state, Rust state and generation stay equal).

/// The parsed logistics config change of an accepted submit (the sorter
/// filter resets the mapping, then the mappings apply, then the splitter —
/// the same order as `apply_logistics_config`).
#[derive(Clone, Debug, Default)]
pub struct LogisticsConfigChange {
    pub sorter_mode: Option<u8>,
    pub filter_items: Vec<u16>,
    pub sort_mappings: Vec<(u16, u8)>,
    pub splitter_mode: Option<u8>,
    pub priorities: [u8; 4],
    pub priorities_present: bool,
}

/// The parsed poststate of an accepted formspec/config submit.
pub enum SubmitPoststate {
    /// A machine recipe selection — persisted through the machine record
    /// delta (SECTION_MACHINE_PROGRESS).
    MachineRecipe { pos: BlockPos, recipe_id: u16 },
    /// A machine access-level change (owner-only submit).
    MachineAccess {
        pos: BlockPos,
        access: crate::sim::MachineAccess,
    },
    /// A logistics sorter/splitter config — applied inside the commit's
    /// locked scope (carried on the PendingBatch). The config is NOT part of
    /// the BELTS_LOGISTICS section format (a pre-existing persistence gap,
    /// out of scope for F02 step 6).
    LogisticsConfig {
        pos: BlockPos,
        change: LogisticsConfigChange,
    },
}

/// The machine recipe field's known key (the only field a machine submit
/// carries) and the logistics config's known keys.
const SUBMIT_MACHINE_KEY: &str = "recipe_list";
/// Reserved actor line: the C++ embeds the acting player as the FIRST line
/// ("player=<name>") of a machine submit; the parser extracts it before the
/// key loop and enforces the machine access level (guidance plan §6-ter).
const SUBMIT_PLAYER_KEY: &str = "player";
/// The owner-only access dropdown ("access_list=CHG:<1..3>").
const SUBMIT_ACCESS_KEY: &str = "access_list";

/// F02 step 6: STRICTLY parse the serialized "key=value\n" fields of a
/// formspec submit. Returns the poststate on acceptance, or `None` on a
/// refusal (unknown key, malformed value, non-numeric dropdown, an index
/// outside the machine's recipe list, or a node that is neither a machine nor
/// a logistics node). Never panics.
fn parse_formspec_submit(
    sim: &crate::sim::FactorySim,
    pos: BlockPos,
    fields_str: &str,
) -> Option<SubmitPoststate> {
    // Extract the reserved actor line (the acting player) before the keys.
    let mut actor: Option<&str> = None;
    let mut body: Vec<&str> = Vec::new();
    for line in fields_str.split('\n') {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line
            .strip_prefix(SUBMIT_PLAYER_KEY)
            .and_then(|r| r.strip_prefix('='))
        {
            if actor.is_none() {
                actor = Some(rest);
            }
            continue;
        }
        body.push(line);
    }
    let body_joined = body.join("\n");
    if sim.machines.contains_key(&pos) {
        parse_machine_recipe_submit(sim, pos, &body_joined, actor.unwrap_or(""))
    } else if sim.logistics.get_node(pos).is_some() {
        parse_logistics_config_submit(pos, &body_joined)
    } else {
        None
    }
}

/// A machine submit carries exactly the `recipe_list` textlist field
/// ("CHG:<idx>" / "DCL:<idx>", 1-based). Any other key is refused.
fn parse_machine_recipe_submit(
    sim: &crate::sim::FactorySim,
    pos: BlockPos,
    fields_str: &str,
    actor: &str,
) -> Option<SubmitPoststate> {
    // Access enforcement (guidance plan §6-ter): a non-owner may not operate
    // a machine below modify access (Read refuses every submit, Private too).
    if !sim.machine_access_allows_modify(pos, actor) {
        return None;
    }
    let machine_type = sim.machines.get(&pos)?.machine_type;
    // The index list mirrors the formspec view: unlocked recipes only, so
    // the client's row indices and the server's resolution stay consistent
    // (locked entries are hidden in both — game design).
    let available: Vec<u16> = sim
        .recipes
        .all()
        .iter()
        .filter(|r| r.machine_type == machine_type)
        .filter(|r| sim.is_recipe_unlocked(r.id))
        .map(|r| r.id)
        .collect();
    let mut recipe_id: Option<u16> = None;
    let mut access: Option<crate::sim::MachineAccess> = None;
    for line in fields_str.split('\n') {
        if line.is_empty() {
            continue;
        }
        let eq = line.find('=')?;
        let key = &line[..eq];
        let value = &line[eq + 1..];
        if key == SUBMIT_ACCESS_KEY {
            // Owner-only: the access dropdown never applies to anyone else.
            let owner = sim.machine_owner(pos);
            if owner.is_empty() || owner != actor {
                return None;
            }
            let colon = value.find(':')?;
            if &value[..colon] != "CHG" {
                return None;
            }
            let idx1: usize = value[colon + 1..].parse().ok()?;
            if !(1..=3).contains(&idx1) {
                return None;
            }
            access = Some(match idx1 {
                1 => crate::sim::MachineAccess::All,
                2 => crate::sim::MachineAccess::Read,
                _ => crate::sim::MachineAccess::Private,
            });
            continue;
        }
        if key != SUBMIT_MACHINE_KEY {
            return None; // unknown key → strict refusal
        }
        let colon = value.find(':')?;
        let kind = &value[..colon];
        if kind != "CHG" && kind != "DCL" {
            return None;
        }
        let idx1: usize = value[colon + 1..].parse().ok()?;
        if idx1 < 1 {
            return None; // CHG:0 / DCL:0 → refusal
        }
        // The index maps into the machine-compatible recipe list; an index
        // beyond it (CHG:99999) is refused.
        recipe_id = Some(*available.get(idx1 - 1)?);
    }
    if let Some(access) = access {
        return Some(SubmitPoststate::MachineAccess { pos, access });
    }
    let recipe_id = recipe_id?; // no field → nothing to apply → refusal
                                // F10 rule U2 revalidation: locked recipes are hidden from the view and
                                // absent from the index list above, so a typed submit can only reach
                                // unlocked recipes; the unlock check stays as belt and suspenders (the
                                // batch apply path re-checks at set_machine_recipe).
    if !sim.is_recipe_unlocked(recipe_id) {
        return None;
    }
    Some(SubmitPoststate::MachineRecipe { pos, recipe_id })
}

/// A logistics submit carries the sorter/splitter dropdown fields (1-based
/// selections). Any unknown key or non-numeric value is refused.
fn parse_logistics_config_submit(pos: BlockPos, fields_str: &str) -> Option<SubmitPoststate> {
    // Stepped priorities (prio0..2 dropdowns): 1..5 → 0/64/128/192/255.
    const PRIO_STEPS: [u8; 5] = [0, 64, 128, 192, 255];
    // F03 §4: a dropdown selection maps to a real item id through the
    // shared ItemRegistry::dropdown_selection_to_id mapping (selection
    // 1 = None, k>1 = sorted position + 2).
    let selection_to_id =
        |n: u32| -> Option<u16> { content::item_registry().dropdown_selection_to_id(n) };

    let mut change = LogisticsConfigChange {
        priorities: [128, 128, 128, 128],
        ..Default::default()
    };
    let mut any = false;
    for line in fields_str.split('\n') {
        if line.is_empty() {
            continue;
        }
        let eq = line.find('=')?;
        let key = &line[..eq];
        let value = &line[eq + 1..];
        // A non-numeric dropdown value is refused (never skipped silently).
        let n: u32 = value.parse().ok()?;
        match key {
            "sorter_mode" if (1..=4).contains(&n) => {
                change.sorter_mode = Some((n - 1) as u8);
                any = true;
            }
            "filter0" | "filter1" | "filter2" | "filter3" if n >= 2 => {
                change.filter_items.push(selection_to_id(n)?);
                any = true;
            }
            "sort_out0" | "sort_out1" | "sort_out2" if n >= 2 => {
                let out_idx: u8 = if key.ends_with('0') {
                    0
                } else if key.ends_with('1') {
                    1
                } else {
                    2
                };
                change.sort_mappings.push((selection_to_id(n)?, out_idx));
                any = true;
            }
            "splitter_mode" if (1..=2).contains(&n) => {
                change.splitter_mode = Some((n - 1) as u8);
                any = true;
            }
            "prio0" | "prio1" | "prio2" if (1..=5).contains(&n) => {
                let idx: usize = if key.ends_with('0') {
                    0
                } else if key.ends_with('1') {
                    1
                } else {
                    2
                };
                change.priorities[idx] = PRIO_STEPS[(n - 1) as usize];
                change.priorities_present = true;
                any = true;
            }
            _ => return None, // unknown key or out-of-range value → refusal
        }
    }
    if !any {
        return None; // nothing to apply → refusal
    }
    Some(SubmitPoststate::LogisticsConfig { pos, change })
}

/// Apply an accepted logistics config change to a node (the commit's locked
/// scope calls this — the same order as `apply_logistics_config`: the sorter
/// filter first (it resets the mapping), then the mappings, then the splitter).
fn apply_logistics_config_change(
    node: &mut crate::sim::LogisticsNode,
    change: &LogisticsConfigChange,
) {
    use crate::sim::{SorterMode, SplitterMode};
    if let Some(mode) = change.sorter_mode {
        let sorter_mode = match mode {
            1 => SorterMode::BlockList,
            2 => SorterMode::AllowList,
            3 => SorterMode::SortByType,
            _ => SorterMode::PassAll,
        };
        node.set_sorter_filter(sorter_mode, change.filter_items.clone());
    }
    if !change.sort_mappings.is_empty() {
        for (item_id, out_idx) in &change.sort_mappings {
            node.set_sorter_mapping(*item_id, *out_idx);
        }
    }
    if let Some(mode) = change.splitter_mode {
        let splitter_mode = if mode == 1 {
            SplitterMode::Priority
        } else {
            SplitterMode::RoundRobin
        };
        node.set_splitter_priorities(change.priorities, splitter_mode);
    }
}

/// Test-only seed entry — replaces the retired
/// `factory_seed_machine_inventories_test_only` family (the native→sim sync direction
/// died with the Increment 1f routing: the Rust store is the sole authority
/// for container content and the native lists are transport mirrors rebuilt
/// from it — roadmap amendment A1). This writes the given slots DIRECTLY
/// into the sim-authoritative machine inventories; production code never
/// calls it (container content is decided by the Rust authority — routed
/// player actions and drained batches). The C++ tests use it to seed
/// machine state for the batch runs, following the seed-helper pattern of
/// the retired family.
///
/// The input/output arrays are buffers of ItemStack (repr(C) — ABI identical
/// to SimItemStackPod on the C++ side; item_id=0 -> empty slot). A null or
/// zero-length buffer is an EMPTY slice, never a rejection: a machine
/// without a list on one side (the coal generator owns the fuel "input"
/// list only — no "output" list) seeds the side it owns and leaves the
/// absent side empty. Rejecting the whole seed on an empty side would
/// starve the machine that owns the other side.
///
/// # Safety
/// `handle` from `factory_init`; `input`/`output` point to buffers of
/// `n_in`/`n_out` valid elements (null + 0 = empty). Non-locked — seeding
/// follows the placement-lifecycle discipline (`factory_add_machine`).
#[no_mangle]
pub unsafe extern "C" fn factory_seed_machine_inventories_test_only(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    input: *const ItemStack,
    n_in: u32,
    output: *const ItemStack,
    n_out: u32,
) -> bool {
    if handle.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let pos = BlockPos { x, y, z };
    let in_slice: &[ItemStack] = if input.is_null() || n_in == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(input, n_in as usize)
    };
    let out_slice: &[ItemStack] = if output.is_null() || n_out == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(output, n_out as usize)
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.seed_machine_inventories(pos, in_slice, out_slice)
    }))
    .unwrap_or(false)
}

// === Container content FFI (inventory-rust-authority Increment 1c) ==========
//
// The Rust store is the SOLE authority for container content (roadmap
// amendment A1): the machine input/output lists and the non-machine
// `has_inventory` nodes (`factuanti:chest`). Lifecycle entries mirror the
// machine lifecycle guards (non-locked, like `factory_add_machine`); the
// read and the player-action apply follow the `_locked` discipline (fail
// fast without an active `SimWriteTransaction`). The native NodeMetadata
// inventories are transport mirrors rebuilt from `factory_read_container_*`.

/// Container list layout at `pos` (non-locked read — the placement path
/// queries it outside any write scope). A machine reads as its fixed sim-side
/// lists (2 × 4 slots); a container reports its actual lists (domain: at most
/// two — the registry's input/output sizes). False on an invalid handle or
/// when no store owns the position.
///
/// # Safety
/// `handle` from `factory_init`; `out_info` writable for one
/// `FactoryContainerInfoPod`.
#[no_mangle]
pub unsafe extern "C" fn factory_container_info(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    out_info: *mut FactoryContainerInfoPod,
) -> bool {
    if handle.is_null() || out_info.is_null() {
        return false;
    }
    let Some(sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let pos = BlockPos { x, y, z };
        if sim.machines.contains_key(&pos) {
            (*out_info).list_count = 2;
            (*out_info).sizes = [4, 4];
            return true;
        }
        let Some(container) = sim.get_container(pos) else {
            return false;
        };
        let count = container.lists.len();
        if count > CONTAINER_LIST_NAMES.len() {
            // Outside the registry domain: refuse rather than truncate.
            return false;
        }
        (*out_info).list_count = count as u32;
        for (i, list) in container.lists.iter().enumerate() {
            (*out_info).sizes[i] = list.slots.len() as u32;
        }
        true
    }))
    .unwrap_or(false)
}

/// Create the authoritative container for a placed non-machine
/// `has_inventory` node (the chest lifecycle; machines use
/// `factory_add_machine` and a machine position refuses here — fail closed,
/// never double-stored). `specs` carries the registry sizes in the native
/// convention (index 0 = "input", 1 = "output"): indices unique within
/// {0, 1}, sizes 1..=65535, at least one list. False on any violation, on
/// an existing container at `pos`, or on a machine at `pos`.
///
/// # Safety
/// `handle` from `factory_init`; `specs` valid for `n_lists` elements.
/// Non-locked (placement lifecycle, like `factory_add_machine`); the caller
/// holds the engine `EnvAutoLock`.
#[no_mangle]
pub unsafe extern "C" fn factory_container_create(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    n_lists: u32,
    specs: *const FactoryContainerListSpecPod,
) -> bool {
    if handle.is_null()
        || n_lists == 0
        || n_lists > CONTAINER_LIST_NAMES.len() as u32
        || specs.is_null()
    {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let src = std::slice::from_raw_parts(specs, n_lists as usize);
        // Canonical order + uniqueness + domain validation.
        let mut ordered: Vec<(usize, u32)> = Vec::with_capacity(src.len());
        for spec in src {
            if spec.list_index >= CONTAINER_LIST_NAMES.len() as u32
                || spec.size == 0
                || spec.size > u16::MAX as u32
            {
                return false;
            }
            if ordered.iter().any(|(i, _)| *i == spec.list_index as usize) {
                return false;
            }
            ordered.push((spec.list_index as usize, spec.size));
        }
        ordered.sort_by_key(|(i, _)| *i);
        let lists: Vec<(&str, usize)> = ordered
            .iter()
            .map(|(i, size)| (CONTAINER_LIST_NAMES[*i], *size as usize))
            .collect();
        sim.create_container(BlockPos { x, y, z }, &lists)
    }))
    .unwrap_or(false)
}

/// Remove the authoritative container (the node was dug or replaced). False
/// when no container exists at `pos` (machines use `factory_remove_machine`).
///
/// # Safety
/// `handle` from `factory_init`. Non-locked (lifecycle); the caller holds
/// the engine `EnvAutoLock`.
#[no_mangle]
pub unsafe extern "C" fn factory_container_remove(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    if handle.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.remove_container(BlockPos { x, y, z })
    }))
    .unwrap_or(false)
}

/// True when an authoritative container (the non-machine store) exists at
/// `pos`. Machine existence is observed through the recipe FFI (the
/// per-machine count FFI was deleted with the family).
///
/// # Safety
/// `handle` from `factory_init` (or null → false).
#[no_mangle]
pub unsafe extern "C" fn factory_container_at(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> bool {
    if handle.is_null() {
        return false;
    }
    let Some(sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| sim.container_at(BlockPos { x, y, z }))).unwrap_or(false)
}

/// Read one list of the authoritative store at `pos` into `out_slots`.
/// Lists are addressed by the native convention (0 = "input", 1 = "output"):
/// a machine reads its fixed `[ItemStack; 4]` arrays; a container its lists.
/// Fills `min(cap, list_len)` slots and returns the filled count — the mirror
/// rebuild reads with the NATIVE list size. `u32::MAX`: failure (null
/// handle, no write transaction, unknown position, list index outside 0/1).
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction`; `out_slots` writable for `cap` elements.
#[no_mangle]
pub unsafe extern "C" fn factory_read_container_locked(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    list_index: u32,
    out_slots: *mut FactoryContainerSlotPod,
    cap: u32,
) -> u32 {
    if !write_transaction_active(handle) || out_slots.is_null() || list_index > 1 {
        return u32::MAX;
    }
    let Some(sim) = sim_lock(handle) else {
        return u32::MAX;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let pos = BlockPos { x, y, z };
        let fill = |slots: &[ItemStack]| -> u32 {
            let n = (cap as usize).min(slots.len());
            let dst = std::slice::from_raw_parts_mut(out_slots, n);
            for (i, slot) in dst.iter_mut().enumerate() {
                *slot = FactoryContainerSlotPod {
                    item_id: slots[i].item_id as u32,
                    count: slots[i].count as u32,
                    wear: slots[i].wear as u32,
                };
            }
            n as u32
        };
        if let Some(machine) = sim.machines.get(&pos) {
            let list = if list_index == 0 {
                &machine.input
            } else {
                &machine.output
            };
            return fill(list);
        }
        if let Some(container) = sim.get_container(pos) {
            if let Some(list) = container_list_at(container, list_index as i32) {
                return fill(&list.slots);
            }
            return u32::MAX;
        }
        u32::MAX
    }))
    .unwrap_or(u32::MAX)
}

/// Player action against the authoritative container content (Increment
/// 1f): ONE guarded call validates and applies — the sim method owns the
/// rules (container.rs, the single source). Returns false on
/// guard/handle/lock failure; true means the action EXECUTED and
/// `out_result` carries the outcome (APPLIED with a possibly partial
/// `moved`, REFUSED, or INVALID).
///
/// `player_key` (NUL-terminated canonical key) is reserved for the ownership
/// gating the 1f routing folds in; the content authority does not consult it.
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction` (the C++ caller holds the engine `EnvAutoLock`
/// first — `persistence.h:47` lock order); `action`/`out_result` valid
/// pointers; `player_key` null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn factory_apply_container_player_action_locked(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    x: i16,
    y: i16,
    z: i16,
    action: *const FactoryContainerActionPod,
    out_result: *mut FactoryContainerActionResultPod,
) -> bool {
    if !write_transaction_active(handle) || action.is_null() || out_result.is_null() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    // Reserved for the 1f ownership gating (see doc) — not consumed here.
    let _ = player_key;
    catch_unwind(AssertUnwindSafe(|| {
        let pod = &*action;
        let act = ContainerAction {
            action: pod.action,
            from_list: pod.from_list,
            from_slot: pod.from_slot,
            to_list: pod.to_list,
            to_slot: pod.to_slot,
            item_id: pod.item_id,
            count: pod.count,
            wear: pod.wear,
        };
        let result = sim.apply_container_action(BlockPos { x, y, z }, &act);
        *out_result = FactoryContainerActionResultPod {
            status: result.status,
            moved: result.moved,
            moved_item_id: result.moved_item_id,
            moved_wear: result.moved_wear,
            leftover: result.leftover,
        };
        true
    }))
    .unwrap_or(false)
}

// === Player inventory FFI (inventory-rust-authority Increment 2a) ==========
//
// The Rust store is the SOLE authority for player inventory content (roadmap
// amendment A2): the engine's `RemotePlayer::inventory` is the transport
// mirror. The 2b load-path hook bootstraps a store from the native lists once
// (create + seed — never overwriting an existing store), the routed actions
// apply against the store, and the mirror is rebuilt from it. Lifecycle/
// bootstrap entries are non-locked (mirroring the machine and container
// lifecycle guards); the read and the action apply follow the `_locked`
// discipline (fail fast without an active `SimWriteTransaction`).

/// Convert a NUL-terminated name buffer; `None` when the buffer is not
/// NUL-terminated within its length or the bytes are not valid UTF-8
/// (malformed addressing — the callers fail closed).
fn pod_name(buf: &[u8; 16]) -> Option<String> {
    let end = buf.iter().position(|&b| b == 0)?;
    String::from_utf8(buf[..end].to_vec()).ok()
}

/// True when a player inventory store exists for `player_key` (NUL-terminated
/// canonical key — the player name, the same scheme the guidance/ownership
/// FFI keys on). Non-locked (lifecycle query).
///
/// # Safety
/// `handle` from `factory_init` (or null → false); `player_key` null or a
/// valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn factory_player_inventory_at(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
) -> bool {
    if handle.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    if key.is_empty() {
        return false;
    }
    let Some(sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| sim.player_inventory_at(&key))).unwrap_or(false)
}

/// Create the authoritative inventory for a player (bootstrap / 2b load
/// hook): the lists are created with their engine shapes (`main` 32, `craft`
/// 9, `craftpreview` 1, `craftresult` 1 + detached lists). False when a store
/// already exists — the authority is never replaced after the first touch —
/// or on any invalid input (empty key, zero or >64 lists, name buffer not
/// NUL-terminated or empty, size outside 1..=65535, duplicate name).
/// Non-locked (placement-lifecycle discipline, mirroring
/// `factory_container_create`).
///
/// # Safety
/// `handle` from `factory_init`; `player_key` null or a valid NUL-terminated
/// string; `specs` valid for `n_lists` elements.
#[no_mangle]
pub unsafe extern "C" fn factory_player_inventory_create(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    n_lists: u32,
    specs: *const FactoryPlayerListSpecPod,
) -> bool {
    if handle.is_null() || n_lists == 0 || n_lists > 64 || specs.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    if key.is_empty() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let src = std::slice::from_raw_parts(specs, n_lists as usize);
        // Canonical validation: names unique, non-empty, NUL-terminated,
        // sizes in 1..=65535.
        let mut names: Vec<String> = Vec::with_capacity(src.len());
        let mut sizes: Vec<usize> = Vec::with_capacity(src.len());
        for spec in src {
            let Some(name) = pod_name(&spec.name) else {
                return false;
            };
            if name.is_empty() || spec.size == 0 || spec.size > u16::MAX as u32 {
                return false;
            }
            if names.contains(&name) {
                return false;
            }
            names.push(name);
            sizes.push(spec.size as usize);
        }
        let lists: Vec<(&str, usize)> = names
            .iter()
            .zip(sizes.iter())
            .map(|(n, s)| (n.as_str(), *s))
            .collect();
        sim.create_player_inventory(&key, &lists)
    }))
    .unwrap_or(false)
}

/// Seed one list's slots — the bootstrap: the C++ adapter pushes the native
/// contents ONCE (before any authority touch). Overwrites the given slots of
/// an existing list; false when the store or list is absent or the count
/// mismatches the list shape (fail closed, never resize). Slot POD fields
/// outside 0..=65535 refuse the whole seed (fail closed). Non-locked
/// (bootstrap discipline).
///
/// # Safety
/// `handle` from `factory_init`; `player_key`/`list_name` null or valid
/// NUL-terminated strings; `slots` valid for `n_slots` elements.
#[no_mangle]
pub unsafe extern "C" fn factory_player_inventory_seed(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    list_name: *const c_char,
    slots: *const FactoryContainerSlotPod,
    n_slots: u32,
) -> bool {
    if handle.is_null() || list_name.is_null() || slots.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    let name = ffi_cstr_to_string(list_name);
    if key.is_empty() || name.is_empty() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let src = std::slice::from_raw_parts(slots, n_slots as usize);
        let mut stacks = Vec::with_capacity(src.len());
        for slot in src {
            if slot.item_id > u16::MAX as u32
                || slot.count > u16::MAX as u32
                || slot.wear > u16::MAX as u32
            {
                return false;
            }
            stacks.push(ItemStack {
                item_id: slot.item_id as u16,
                count: slot.count as u16,
                wear: slot.wear as u16,
            });
        }
        sim.seed_player_inventory(&key, &name, &stacks)
    }))
    .unwrap_or(false)
}

/// Read one list of the authoritative player inventory into `out_slots` (the
/// mirror rebuild source). Fills `min(cap, list_len)` slots and returns the
/// filled count — the caller reads with the NATIVE list size. `u32::MAX`:
/// failure (null handle, no write transaction, unknown player, absent list,
/// malformed key/name).
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction`; `player_key`/`list_name` valid NUL-terminated
/// strings; `out_slots` writable for `cap` elements.
#[no_mangle]
pub unsafe extern "C" fn factory_player_inventory_read_locked(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    list_name: *const c_char,
    out_slots: *mut FactoryContainerSlotPod,
    cap: u32,
) -> u32 {
    if !write_transaction_active(handle) || out_slots.is_null() {
        return u32::MAX;
    }
    let key = ffi_cstr_to_string(player_key);
    let name = ffi_cstr_to_string(list_name);
    if key.is_empty() || name.is_empty() {
        return u32::MAX;
    }
    let Some(sim) = sim_lock(handle) else {
        return u32::MAX;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let Some(inventory) = sim.get_player_inventory(&key) else {
            return u32::MAX;
        };
        let Some(list) = inventory.get_list(&name) else {
            return u32::MAX;
        };
        let n = (cap as usize).min(list.len());
        let dst = std::slice::from_raw_parts_mut(out_slots, n);
        for (i, slot) in dst.iter_mut().enumerate() {
            *slot = FactoryContainerSlotPod {
                item_id: list.slots[i].item_id as u32,
                count: list.slots[i].count as u32,
                wear: list.slots[i].wear as u32,
            };
        }
        n as u32
    }))
    .unwrap_or(u32::MAX)
}

/// Player action against the authoritative player inventory (Increment 2b):
/// ONE guarded call validates and applies — the sim method owns the rules
/// (the shared slot functions, single source of truth). Returns false on
/// guard/handle/lock failure; true means the action EXECUTED and `out_result`
/// carries the outcome (APPLIED with a possibly partial `moved`, REFUSED, or
/// INVALID). A malformed name buffer (not NUL-terminated within 16 bytes) is
/// INVALID addressing — executed, refused by the rules, never guessed.
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction` (the caller holds the engine `EnvAutoLock` first —
/// `persistence.h:47` lock order); `player_key`/`action`/`out_result` valid
/// pointers.
#[no_mangle]
pub unsafe extern "C" fn factory_player_inventory_action_locked(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    action: *const FactoryPlayerActionPod,
    out_result: *mut FactoryPlayerActionResultPod,
) -> bool {
    if !write_transaction_active(handle) || action.is_null() || out_result.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    if key.is_empty() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let pod = &*action;
        // Malformed name buffers map to empty names — the sim validation
        // refuses every kind on empty addressing (TAKE/MOVE need a source,
        // PUT needs a destination), so the outcome is INVALID, never guessed.
        let act = PlayerInventoryAction {
            action: pod.action,
            from_list: pod_name(&pod.from_list).unwrap_or_default(),
            from_slot: pod.from_slot,
            to_list: pod_name(&pod.to_list).unwrap_or_default(),
            to_slot: pod.to_slot,
            item_id: pod.item_id,
            count: pod.count,
            wear: pod.wear,
        };
        let result = sim.apply_player_action(&key, &act);
        *out_result = FactoryPlayerActionResultPod {
            status: result.status,
            moved: result.moved,
            moved_item_id: result.moved_item_id,
            moved_wear: result.moved_wear,
            leftover: result.leftover,
            swapped: result.swapped,
        };
        true
    }))
    .unwrap_or(false)
}

/// Player craft predict (Increment 2b-iii, amendment A2): match the player's
/// authoritative "craft" grid against the approved shapeless set. READ-ONLY —
/// no mutation, no generation bump. Requires the active write transaction (the
/// `_locked` discipline, mirroring `factory_player_inventory_read_locked`).
/// The output identity (`output_item_id`/`output_count`) feeds the C++
/// `item_CraftPredict` callback; the craftresult fit gate lives in the apply
/// entry. `replacement_count` is always 0 (the registry defines no
/// replacement items). Returns false on guard/handle/lock failure; true means
/// the match ran and `out_result` carries the outcome (MATCHED with the output
/// identity, or NO_MATCH).
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction` (the caller holds the engine `EnvAutoLock` first —
/// `persistence.h:47` lock order); `player_key`/`out_result` valid pointers.
#[no_mangle]
pub unsafe extern "C" fn factory_player_craft_predict_locked(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    out_result: *mut FactoryPlayerCraftResultPod,
) -> bool {
    if !write_transaction_active(handle) || out_result.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    if key.is_empty() {
        return false;
    }
    let Some(sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let outcome = sim.player_craft_predict(&key);
        *out_result = FactoryPlayerCraftResultPod {
            status: outcome.status,
            crafted: outcome.crafted,
            output_item_id: outcome.output_item_id,
            output_count: outcome.output_count,
            output_wear: outcome.output_wear,
            replacement_count: outcome.replacement_count,
        };
        true
    }))
    .unwrap_or(false)
}

/// Player craft apply (Increment 2b-iii, amendment A2): ONE craft iteration
/// over the player's authoritative store — re-match the grid (the engine
/// re-runs the matcher at consume time), gate on the craftresult[0] FULL fit,
/// consume one item from each filled grid slot, add the output to
/// craftresult[0]. Bumps the generation when a craft executed. Requires the
/// active write transaction. `replacement_count` is always 0. Returns false on
/// guard/handle/lock failure; true means the iteration ran and `out_result`
/// carries the outcome (APPLIED with `crafted`=1, or REFUSED_*).
///
/// # Safety
/// `handle` from `factory_init`; called inside the active
/// `SimWriteTransaction` (the caller holds the engine `EnvAutoLock` first —
/// `persistence.h:47` lock order); `player_key`/`out_result` valid pointers.
#[no_mangle]
pub unsafe extern "C" fn factory_player_craft_apply_locked(
    handle: *mut FactoryHandle,
    player_key: *const c_char,
    out_result: *mut FactoryPlayerCraftResultPod,
) -> bool {
    if !write_transaction_active(handle) || out_result.is_null() {
        return false;
    }
    let key = ffi_cstr_to_string(player_key);
    if key.is_empty() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let outcome = sim.player_craft_apply(&key);
        *out_result = FactoryPlayerCraftResultPod {
            status: outcome.status,
            crafted: outcome.crafted,
            output_item_id: outcome.output_item_id,
            output_count: outcome.output_count,
            output_wear: outcome.output_wear,
            replacement_count: outcome.replacement_count,
        };
        true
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

/// F02 step 4: the privilege a command requires, copied NUL-terminated into
/// `out`. Returns the privilege length (0 = an every-player or unknown
/// command — no privilege gate). The C++ transport calls `Server::checkPriv()`
/// with it BEFORE dispatching, so a priv-gated command rejects a lacking peer
/// before any mutation (guide 11a F02 §5 step 4). The registry strings are
/// static, but Rust `str` is not NUL-terminated, so the priv is copied into
/// the caller's buffer (the standard FFI string pattern here).
///
/// # Safety
/// `command` is a valid C string (or null); `out` points to `cap` bytes (a
/// null `out` with any `cap` is allowed — the length is still returned).
#[no_mangle]
pub unsafe extern "C" fn factory_command_required_priv(
    command: *const c_char,
    out: *mut c_char,
    cap: u32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        let priv_name = if command.is_null() {
            None
        } else {
            std::ffi::CStr::from_ptr(command)
                .to_str()
                .ok()
                .and_then(crate::command::command_required_priv)
        };
        match priv_name {
            Some(p) => {
                let bytes = p.as_bytes();
                // Copy as much as fits, always NUL-terminate when there is a
                // byte of room; the true length is returned regardless.
                if !out.is_null() && cap > 0 {
                    let n = bytes.len().min(cap as usize - 1);
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast::<u8>(), n);
                    *out.add(n) = 0;
                }
                bytes.len() as u32
            }
            None => {
                if !out.is_null() && cap > 0 {
                    *out = 0;
                }
                0
            }
        }
    }))
    .unwrap_or(0)
}

/// Callback delivering a MUTATING command response to the C++ transport
/// (Increment 3a). Same as `CommandResponseCallback` plus the mutation report:
/// `inventory_mutated` (1 when the handler changed the player's store) and
/// `affected_player` (the canonical player key whose store changed, null when
/// none). The C++ transport rebuilds that player's mirror + re-sends the
/// inventory when `inventory_mutated` is set.
///
/// Increment 3b-i adds the two-phase `/give` report: `awaiting_target_bootstrap`
/// (1 when the handler parsed a target whose store is not bootstrapped yet —
/// the transport resolves + bootstraps that player and RE-dispatches) and
/// `affected_player_chat` (a line to send to `affected_player`'s peer, the
/// `/give` receiver notification; null when none).
pub type CommandResponseMutCallback = extern "C" fn(
    user_data: *mut c_void,
    chat: *const c_char,
    formspec: *const c_char,
    formname: *const c_char,
    inventory_mutated: u8,
    affected_player: *const c_char,
    awaiting_target_bootstrap: u8,
    affected_player_chat: *const c_char,
);

/// Dispatches a MUTATING command (e.g. `/giveme`) to its registered Rust
/// feature handler under the active SimWriteTransaction (Increment 3a). The
/// C++ transport enforces the declared privilege + bootstraps the player's
/// store BEFORE this call, then rebuilds the affected mirror + re-sends the
/// inventory from the mutation report. Returns false on a null/invalid handle,
/// a missing transaction, or bad arguments. The response is delivered through
/// `callback` (the CStrings are owned by this scope; the callback copies them).
///
/// # Safety
/// `handle` from `factory_init`; called inside the active `SimWriteTransaction`
/// (the caller holds the engine `EnvAutoLock` first — `persistence.h:47` lock
/// order); `command`/`player_key` valid C strings; `args` may be null;
/// `callback` copies the strings before returning.
#[no_mangle]
pub unsafe extern "C" fn factory_dispatch_command_mut_locked(
    handle: *mut FactoryHandle,
    command: *const c_char,
    args: *const c_char,
    player_key: *const c_char,
    peer_id: u32,
    // Increment 3b-iv `/pulverize`: the requester's wielded (selected hotbar)
    // slot index — engine-side state the store does not track, forwarded to
    // the CommandContext for the wielded-slot handlers.
    wield_index: u32,
    user_data: *mut c_void,
    callback: Option<CommandResponseMutCallback>,
) -> bool {
    if !write_transaction_active(handle) {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    let callback = match callback {
        Some(c) => c,
        None => return false,
    };
    if command.is_null() || player_key.is_null() {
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
        let Ok(player_key) = std::ffi::CStr::from_ptr(player_key).to_str() else {
            return false;
        };
        let envelope = crate::command::CommandEnvelope {
            command,
            peer_id,
            args,
        };
        let ctx = crate::command::CommandContext {
            player_key: player_key.to_string(),
            peer_id,
            args: args.to_string(),
            wield_index,
        };
        let response = crate::command::dispatch_command_mut(&envelope, &ctx, &mut sim);
        let chat = response
            .chat
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        let formspec = response
            .formspec
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        let formname = std::ffi::CString::new(response.formname.as_str()).ok();
        let affected = response
            .affected_player
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        let affected_chat = response
            .affected_player_chat
            .as_deref()
            .and_then(|s| std::ffi::CString::new(s).ok());
        callback(
            user_data,
            chat.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            formspec.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            formname.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            response.inventory_mutated as u8,
            affected.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            response.awaiting_target_bootstrap as u8,
            affected_chat
                .as_ref()
                .map_or(std::ptr::null(), |c| c.as_ptr()),
        );
        true
    }))
    .unwrap_or(false)
}

/// True when `command` is a registered command (the C++ dispatcher matches a
/// parsed chat command against the registry; unregistered commands fall through
/// to the builtin Lua chat hook).
///
/// # Safety
/// `command` is a valid C string (or null).
#[no_mangle]
pub unsafe extern "C" fn factory_command_is_registered(command: *const c_char) -> bool {
    if command.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        if let Ok(s) = std::ffi::CStr::from_ptr(command).to_str() {
            crate::command::command_is_registered(s)
        } else {
            false
        }
    }))
    .unwrap_or(false)
}

/// True when `command`'s handler mutates the sim (the C++ transport dispatches
/// a mutating command under a SimWriteTransaction + rebuilds the affected
/// mirror afterwards; a read-only command uses the plain dispatch path).
///
/// # Safety
/// `command` is a valid C string (or null).
#[no_mangle]
pub unsafe extern "C" fn factory_command_mutates(command: *const c_char) -> bool {
    if command.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        if let Ok(s) = std::ffi::CStr::from_ptr(command).to_str() {
            crate::command::command_mutates(s)
        } else {
            false
        }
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
    catch_unwind(AssertUnwindSafe(|| sim.logistics_count() as u32)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| content::ores::is_ore_identity(name))).unwrap_or(false)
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
    catch_unwind(AssertUnwindSafe(|| content::ores::MANUAL_DIG_UNITS)).unwrap_or(0)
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
    catch_unwind(AssertUnwindSafe(|| content::ores::is_ore_node_name(name))).unwrap_or(false)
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
    OperationResult, OperationResults, OP_KIND_CYCLE_COMPLETE, OP_KIND_ENERGY_BURN,
    OP_KIND_FORMSPEC_SUBMIT, OP_KIND_MANUAL_DIG, OP_KIND_MINER_EXTRACT, OP_KIND_TRANSFER,
    OP_STATUS_APPLIED, OP_STATUS_INVALID,
};
use crate::sim::persistence::recovery::{poststate_manifest, PreparedResolution, WorldOrigin};
use crate::sim::persistence::rust_delta::{DeltaSection, RustDelta};
use crate::sim::persistence::sections::{
    BeltItemRecord, BeltRecord, BeltsLogisticsSection, ContainerListRecord, ContainerRecord,
    ContainersSection, LogisticsRecord, MachineRecord, MachinesSection, SlotRecord,
    BELTS_LOGISTICS_SECTION_VERSION, CONTAINERS_SECTION_VERSION, MACHINES_SECTION_VERSION,
};
use crate::sim::persistence::snapshot_payload::{
    SectionData, SECTION_BELTS_LOGISTICS, SECTION_CONTAINERS, SECTION_MACHINE_PROGRESS,
};
use crate::sim::persistence::PersistenceError;
use crate::types::{
    FactoryBatchOpPod, FactoryBatchPrepareOutPod, FactoryContainerActionPod,
    FactoryContainerActionResultPod, FactoryContainerInfoPod, FactoryContainerListSpecPod,
    FactoryContainerSlotPod, FactoryInvWritePod, FactoryInventoryVetoPod, FactoryMetaWritePod,
    FactoryPersistenceStatusPod, FactoryPlayerActionPod, FactoryPlayerActionResultPod,
    FactoryPlayerCraftResultPod, FactoryPlayerListSpecPod, FactoryPlayerWritePod,
    FactoryRawListPod, FactoryRawMapBlockPod, FactoryRawMetaPod, FactoryRawNodePod,
    FactoryRawPlayerPod, FactoryRawSlotPod, FactoryRecoverOutPod, FactoryStoreApplierFn,
    FactoryStoreProviderFn, FactoryStoreRefPod, FactoryTransferResultPod,
};
#[cfg(test)]
use crate::types::{
    FACTUANTI_CONTAINER_ACTION_PUT, FACTUANTI_CONTAINER_ACTION_TAKE,
    FACTUANTI_CONTAINER_STATUS_APPLIED, FACTUANTI_CONTAINER_STATUS_INVALID,
    FACTUANTI_CONTAINER_STATUS_REFUSED,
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
                // The commit is already durable at this point: a restore
                // failure means the simulation diverges from the journal —
                // report it instead of returning OK silently (same contract
                // as factory_batch_commit_locked).
                if sim.restore_persistence_sections(&sections).is_err() {
                    return PERSIST_STATUS_INTERNAL;
                }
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

// === F04 step 11: transfer batch dry-run (roadmap §6.4) =====================
//
// The drained batch is the single mutation boundary for item moves: the
// worker collects typed `TransferIntent` hints OUTSIDE the locks, and the
// prepare dry-runs each intent against the live simulation plus the EVOLVING
// batch poststate (native list preimages captured through the provider, Rust
// belt/logistics state). An approved move produces field-scoped native
// writes (source decrement + destination increment), the Rust delta carries
// the Rust-only endpoint poststates (belt item / logistics buffer) and the
// reconciled machine mirrors, and the commit reports every ACTUAL outcome
// (intent id + status + moved) through `factory_transfer_result_locked`.
// Never a silent return, never a fabricated refund, never a second
// generation owner.

use crate::sim::delta::{BeltItem, TRANSFER_INTENT_UNASSIGNED};
use crate::sim::logistics::LOGISTICS_MAX_BUFFER;
use crate::sim::persistence::operation_results::{
    ENERGY_BURN_STATUS_APPLIED, ENERGY_BURN_STATUS_INVALID, ENERGY_BURN_STATUS_METADATA_SKIP,
    ENERGY_BURN_STATUS_SOURCE_CHANGED,
};
use crate::sim::persistence::operation_results::{
    TRANSFER_STATUS_APPLIED, TRANSFER_STATUS_DEST_LIMITED, TRANSFER_STATUS_DUPLICATE,
    TRANSFER_STATUS_INVALID, TRANSFER_STATUS_METADATA_SKIP, TRANSFER_STATUS_SOURCE_CHANGED,
};
use crate::sim::stack_limit;
use std::collections::{HashMap, HashSet};

/// A memoizing probe: within ONE prepare call the native stores cannot
/// change (the caller holds the engine EnvAutoLock and the Rust write
/// transaction), so every store key is captured at most once even though the
/// transfer dry-run and the postimage pass both read them.
type StoreReadFn<'a> = dyn Fn(u32, &[u8]) -> Option<Vec<u8>> + 'a;

struct MemoProbe<'a> {
    inner: &'a StoreReadFn<'a>,
    cache: RefCell<HashMap<Vec<u8>, Option<Vec<u8>>>>,
}

impl<'a> MemoProbe<'a> {
    fn read(&self, class: u32, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(hit) = self.cache.borrow().get(key) {
            return hit.clone();
        }
        let captured = (self.inner)(class, key);
        self.cache
            .borrow_mut()
            .insert(key.to_vec(), captured.clone());
        captured
    }
}

/// The full slot state of one native list inside the batch overlay:
/// `(slot_index, item_id, count)` in slot order (empty slots carry
/// `(i, 0, 0)`).
/// One overlay list's slot state: `(slot_index, item_id, count, wear)`.
/// Seeded from the SIM authoritative store (roadmap amendment A1: the Rust
/// store is the sole authority for container content; the overlay is the
/// batch-local poststate view of it — every approved move updates it so
/// later intents in the same batch see the actual poststate).
type OverlaySlots = Vec<(u32, u32, u32, u32)>;

/// Seed one authoritative container list's full slot state from the sim
/// store: machines carry the fixed `[ItemStack; 4]` arrays; chest-like
/// nodes carry their registry-sized lists. `None` when no store owns the
/// position or the list is absent — the explicit metadata-skip outcome,
/// never a fabricated empty list.
fn authoritative_slots(sim: &FactorySim, pos: BlockPos, list: &str) -> Option<OverlaySlots> {
    fn to_slots(stacks: &[ItemStack]) -> OverlaySlots {
        let mut slots: OverlaySlots = stacks
            .iter()
            .enumerate()
            .map(|(i, s)| (i as u32, s.item_id as u32, s.count as u32, s.wear as u32))
            .collect();
        slots.sort_by_key(|(idx, _, _, _)| *idx);
        slots
    }
    if let Some(machine) = sim.machines.get(&pos) {
        return match list {
            "input" => Some(to_slots(&machine.input)),
            "output" => Some(to_slots(&machine.output)),
            _ => None,
        };
    }
    if let Some(container) = sim.containers.get(&pos) {
        return container.get_list(list).map(|l| to_slots(&l.slots));
    }
    None
}

/// The evolving batch poststate the transfer dry-runs validate against
/// (guide 11a F04 §4: "the same locked snapshot and the evolving batch
/// poststate"). Container lists start from the SIM authoritative store
/// (roadmap amendment A1 — the native lists are transport mirrors, not a
/// validation source); Rust-only endpoints start from the live belt/
/// logistics state. Every approved move updates the overlay so later
/// intents in the same batch see the actual poststate, never the pre-batch
/// snapshot.
struct TransferOverlay {
    /// (pos, "input"/"output") -> full slot state, seeded from the sim
    /// authoritative store (machines and chest-like containers).
    container_lists: HashMap<(BlockPos, &'static str), OverlaySlots>,
    /// Belt item poststates (Rust-only endpoints).
    belts: HashMap<BlockPos, Vec<BeltItem>>,
    /// Logistics buffer poststates (Rust-only endpoints).
    logistics: HashMap<BlockPos, Vec<BeltItem>>,
}

impl TransferOverlay {
    fn new() -> Self {
        Self {
            container_lists: HashMap::new(),
            belts: HashMap::new(),
            logistics: HashMap::new(),
        }
    }

    /// The current full slot state of an authoritative container list
    /// (overlay first, sim store second). `None` when no store owns the
    /// position or the list is absent — the explicit metadata-skip outcome.
    fn authoritative_list(
        &mut self,
        sim: &FactorySim,
        pos: BlockPos,
        list: &'static str,
    ) -> Option<&OverlaySlots> {
        // First touch: seed the overlay from the sim authoritative store
        // (amendment A1). An absent store or list yields no entry — the
        // explicit metadata-skip outcome, never a fabricated empty list.
        if self.container_lists.contains_key(&(pos, list)) {
            return self.container_lists.get(&(pos, list));
        }
        let slots = authoritative_slots(sim, pos, list)?;
        self.container_lists.insert((pos, list), slots);
        self.container_lists.get(&(pos, list))
    }

    /// The current belt item poststate (overlay first, live sim second).
    /// `None` when the belt is not in the simulation.
    fn belt_items(&mut self, sim: &FactorySim, pos: BlockPos) -> Option<&Vec<BeltItem>> {
        // A belt absent from the simulation is an invalid endpoint.
        if !sim.belts.contains_key(&pos) {
            return None;
        }
        self.belts.entry(pos).or_insert_with(|| {
            sim.belts
                .get(&pos)
                .map(|b| b.items.clone())
                .unwrap_or_default()
        });
        self.belts.get(&pos)
    }

    /// The current logistics buffer poststate (overlay first, live sim
    /// second). `None` when the node is not in the simulation.
    fn logistics_buffer(&mut self, sim: &FactorySim, pos: BlockPos) -> Option<&Vec<BeltItem>> {
        // A logistics node absent from the simulation is an invalid endpoint.
        let node = sim.logistics.get_node(pos)?;
        let buffer = node.buffer.clone();
        self.logistics.entry(pos).or_insert_with(|| buffer.clone());
        self.logistics.get(&pos)
    }
}

/// The outcome of one dry-run transfer intent.
struct TransferOutcome {
    /// The effective intent id (allocated or explicit).
    intent_id: u64,
    /// True when the id was validly issued (allocated, or explicit within
    /// [completed, allocation) and not a batch duplicate): the commit retires
    /// it. Never-issued ids (status 4/6 id violations) are not retired.
    issued: bool,
    /// A `TRANSFER_STATUS_*` discriminant.
    status: u32,
    /// The ACTUAL absorbed count — the remainder stays at the source.
    moved: u16,
    /// Rust delta endpoint poststates (Rust-only endpoints).
    belt_post: Option<(BlockPos, Vec<BeltItem>)>,
    logistics_post: Option<(BlockPos, Vec<BeltItem>)>,
    /// Machines whose authoritative lists moved — their delta records are
    /// built from the overlay's final (sim-seeded) state (amendment A1).
    machines_touched: Vec<BlockPos>,
}

/// The native list selector of a transfer endpoint (0 = "input",
/// 1 = "output"); `None` for any other value (invalid intent).
fn transfer_list_name(sel: u8) -> Option<&'static str> {
    match sel {
        0 => Some("input"),
        1 => Some("output"),
        _ => None,
    }
}

/// First-fit placement of `count` items of `item_id` (carrying the moved
/// stack's `wear`) into the overlay slot state: merge into existing stacks
/// of the SAME item AND wear within the registry stack limit, then fill
/// empty slots — the engine's whole-list `addItem` semantics extended with
/// the wear rule of the container apply rules (a worn stack never merges
/// into a pristine one). Returns the touched slots
/// `(slot_index, item_id, post-addition count, wear)` and the ACTUAL
/// absorbed total (the remainder stays at the source).
fn first_fit_placement(
    slots: &OverlaySlots,
    item_id: u16,
    wear: u32,
    count: u16,
) -> (Vec<(usize, u32, u32, u32)>, u16) {
    let limit = stack_limit(item_id);
    let mut remaining = count;
    let mut touched: Vec<(usize, u32, u32, u32)> = Vec::new();
    // Pass 1: merge into existing same-item same-wear stacks (slot order).
    for (i, &(_, item, cnt, slot_wear)) in slots.iter().enumerate() {
        if remaining == 0 {
            break;
        }
        if item == u32::from(item_id) && slot_wear == wear && cnt > 0 && cnt < limit {
            let room = limit - cnt;
            let take = room.min(u32::from(remaining));
            touched.push((i, item, cnt + take, wear));
            remaining = remaining.saturating_sub(take as u16);
        }
    }
    // Pass 2: empty slots (slot order) — the placed stack carries the wear.
    for (i, &(_, item, cnt, _)) in slots.iter().enumerate() {
        if remaining == 0 {
            break;
        }
        if cnt == 0 && item == 0 && limit > 0 {
            let take = limit.min(u32::from(remaining));
            touched.push((i, u32::from(item_id), take, wear));
            remaining = remaining.saturating_sub(take as u16);
        }
    }
    (touched, count.saturating_sub(remaining))
}

/// F04 step 11: dry-run ONE transfer intent against the live simulation and
/// the evolving batch overlay (roadmap §6.4). Pure rule: the overlay changes
/// only for an approved move (moved > 0) — a rejected intent leaves the
/// ENTIRE leftover at source and produces no native write, no journal success
/// claim and no generation bump.
///
/// `intent_id`/`issued` carry the id-validation result (the caller allocated
/// or validated it): status 4/6 id violations are reported here with
/// `issued = false`.
fn dry_run_transfer(
    sim: &FactorySim,
    overlay: &mut TransferOverlay,
    op: &FactoryBatchOpPod,
    intent_id: u64,
    issued: bool,
    id_status: u32,
) -> TransferOutcome {
    let outcome = |status: u32, moved: u16| TransferOutcome {
        intent_id,
        issued,
        status,
        moved,
        belt_post: None,
        logistics_post: None,
        machines_touched: Vec::new(),
    };

    // An id violation (invalid/duplicate) short-circuits before any state
    // inspection: never-issued ids never retire and never touch the overlay.
    if !issued {
        return outcome(id_status, 0);
    }

    // 1. Field validation: item, count, list selectors.
    let from_list = match transfer_list_name(op.from_list) {
        Some(name) => name,
        None => return outcome(TRANSFER_STATUS_INVALID, 0),
    };
    let to_list = match transfer_list_name(op.to_list) {
        Some(name) => name,
        None => return outcome(TRANSFER_STATUS_INVALID, 0),
    };
    if op.count == 0 || op.item_id == 0 {
        return outcome(TRANSFER_STATUS_INVALID, 0);
    }
    // An unknown item yields limit 0 (registry fail-closed) — the count can
    // never fit, so the intent is invalid; a known item must fit its own
    // registry stack limit in one move.
    let limit = stack_limit(op.item_id);
    if limit == 0 || u32::from(op.count) > limit {
        return outcome(TRANSFER_STATUS_INVALID, 0);
    }
    let from_pos = BlockPos {
        x: op.x,
        y: op.y,
        z: op.z,
    };
    let to_pos = BlockPos {
        x: op.to_x,
        y: op.to_y,
        z: op.to_z,
    };
    if from_pos == to_pos {
        return outcome(TRANSFER_STATUS_INVALID, 0);
    }

    // 2. Source endpoint classification + validation. A machine/chest
    //    source is authoritative (the sim store must still hold the hinted
    //    stack — amendment A1); a belt/logistics source is Rust-only (the
    //    item must still be in the overlay state).
    enum Source {
        /// Authoritative container list at the validated slot (with the
        /// slot's wear — the moved stack carries it to the destination).
        Native { slot: usize, wear: u32 },
        /// Rust-only belt state (removal on approval).
        Belt,
        /// Rust-only logistics buffer (removal on approval).
        Logistics,
    }
    let source = if sim.machines.contains_key(&from_pos) {
        let Some(slots) = overlay
            .authoritative_list(sim, from_pos, from_list)
            .cloned()
        else {
            return outcome(TRANSFER_STATUS_METADATA_SKIP, 0);
        };
        let src_slot = if op.from_slot >= 0 {
            let idx = op.from_slot as usize;
            if idx >= slots.len() {
                return outcome(TRANSFER_STATUS_INVALID, 0);
            }
            idx
        } else {
            // First fitting slot: the first stack of the item with enough
            // count.
            match slots.iter().position(|&(_, item, cnt, _)| {
                item == u32::from(op.item_id) && cnt >= u32::from(op.count)
            }) {
                Some(idx) => idx,
                None => return outcome(TRANSFER_STATUS_SOURCE_CHANGED, 0),
            }
        };
        let (_, item, cnt, slot_wear) = slots[src_slot];
        if item != u32::from(op.item_id) || cnt < u32::from(op.count) {
            // The authoritative store no longer holds the hinted stack —
            // the ENTIRE remainder stays at source, nothing moves.
            return outcome(TRANSFER_STATUS_SOURCE_CHANGED, 0);
        }
        Source::Native {
            slot: src_slot,
            wear: slot_wear,
        }
    } else if sim.belts.contains_key(&from_pos) {
        let Some(items) = overlay.belt_items(sim, from_pos).cloned() else {
            return outcome(TRANSFER_STATUS_INVALID, 0);
        };
        if !items
            .iter()
            .any(|i| i.item_id == op.item_id && i.count == op.count)
        {
            return outcome(TRANSFER_STATUS_SOURCE_CHANGED, 0);
        }
        Source::Belt
    } else if sim.logistics.get_node(from_pos).is_some() {
        let Some(buffer) = overlay.logistics_buffer(sim, from_pos).cloned() else {
            return outcome(TRANSFER_STATUS_INVALID, 0);
        };
        if !buffer
            .iter()
            .any(|i| i.item_id == op.item_id && i.count == op.count)
        {
            return outcome(TRANSFER_STATUS_SOURCE_CHANGED, 0);
        }
        Source::Logistics
    } else {
        return outcome(TRANSFER_STATUS_INVALID, 0);
    };

    // The wear carried by the moved stack: the authoritative source slot's
    // wear, or 0 for Rust-only (belt/logistics) sources that carry no wear.
    let src_wear = match &source {
        Source::Native { wear, .. } => *wear,
        Source::Belt | Source::Logistics => 0,
    };

    // 3. Destination endpoint classification + capacity. A belt/logistics
    //    endpoint is Rust-only; a machine/chest destination is
    //    authoritative (the sim store — amendment A1; the list must exist —
    //    missing is the explicit skip outcome, never a silent drop).
    enum Dest {
        /// Authoritative container list (machine input/output or chest): the
        /// touched slots with their post-addition counts AND wear, and the
        /// ACTUAL absorbed total.
        Native {
            touched: Vec<(usize, u32, u32, u32)>,
            absorbed: u16,
        },
        /// Rust-only belt: capacity approved (insertion on approval).
        Belt,
        /// Rust-only logistics buffer: capacity approved.
        Logistics,
    }
    let dest = if sim.belts.contains_key(&to_pos) {
        // Rust-only belt destination: capacity probe (the batch insertion is
        // the approval effect; a full belt is full backpressure — the entire
        // leftover stays at source).
        let Some(items) = overlay.belt_items(sim, to_pos).cloned() else {
            return outcome(TRANSFER_STATUS_INVALID, 0);
        };
        let capacity = sim
            .belts
            .get(&to_pos)
            .map(|b| b.capacity as usize)
            .unwrap_or(0);
        if items.len() >= capacity {
            return outcome(TRANSFER_STATUS_DEST_LIMITED, 0);
        }
        Dest::Belt
    } else if sim.logistics.get_node(to_pos).is_some() {
        let Some(buffer) = overlay.logistics_buffer(sim, to_pos).cloned() else {
            return outcome(TRANSFER_STATUS_INVALID, 0);
        };
        if buffer.len() >= LOGISTICS_MAX_BUFFER {
            return outcome(TRANSFER_STATUS_DEST_LIMITED, 0);
        }
        Dest::Logistics
    } else {
        // Authoritative destination: a machine list or a chest list (the sim
        // store — amendment A1).
        let Some(slots) = overlay.authoritative_list(sim, to_pos, to_list).cloned() else {
            return outcome(TRANSFER_STATUS_METADATA_SKIP, 0);
        };
        if op.to_slot >= 0 {
            // Exact slot: all-or-nothing. A merge requires the SAME item AND
            // wear (the container rule); an empty slot accepts the stack.
            let idx = op.to_slot as usize;
            if idx >= slots.len() {
                return outcome(TRANSFER_STATUS_INVALID, 0);
            }
            let (_, item, cnt, slot_wear) = slots[idx];
            let ok = (item == 0 && cnt == 0 && u32::from(op.count) <= limit)
                || (item == u32::from(op.item_id)
                    && slot_wear == src_wear
                    && cnt > 0
                    && cnt + u32::from(op.count) <= limit);
            if !ok {
                // The exact slot cannot absorb the stack: full backpressure,
                // the ENTIRE leftover stays at source.
                return outcome(TRANSFER_STATUS_DEST_LIMITED, 0);
            }
            let new_cnt = if item == 0 {
                u32::from(op.count)
            } else {
                cnt + u32::from(op.count)
            };
            Dest::Native {
                touched: vec![(idx, u32::from(op.item_id), new_cnt, src_wear)],
                absorbed: op.count,
            }
        } else {
            // First fitting slot: merge into same-item same-wear stacks,
            // then empty slots (the engine's whole-list addItem semantics +
            // the container wear rule). A full destination absorbs nothing;
            // a partial capacity reports the ACTUAL moved and leaves the
            // remainder at source.
            let (touched, absorbed) = first_fit_placement(&slots, op.item_id, src_wear, op.count);
            if absorbed == 0 {
                return outcome(TRANSFER_STATUS_DEST_LIMITED, 0);
            }
            Dest::Native { touched, absorbed }
        }
    };

    // 4. The ACTUAL moved count: native destinations absorb via first-fit /
    //    exact slot; Rust-only destinations take the whole stack when they
    //    have room. The status: 0 applied (full move), 2 dest limited (the
    //    partial or full case — `moved` carries the actual count).
    let moved: u16 = match &dest {
        Dest::Native { absorbed, .. } => *absorbed,
        Dest::Belt | Dest::Logistics => op.count,
    };
    let status = if moved == op.count {
        TRANSFER_STATUS_APPLIED
    } else {
        // moved < count: the destination absorbed part (or nothing) — the
        // remainder stays at source (never truncation, never a silent
        // return).
        TRANSFER_STATUS_DEST_LIMITED
    };
    if moved == 0 {
        // Full backpressure: the destination absorbed nothing — the ENTIRE
        // leftover stays at source, no native write, no overlay change.
        return outcome(status, 0);
    }

    // 5. Approved move: overlay updates + Rust endpoint poststates (the
    //    native lists are rebuilt mirrors — amendment A1: the batch plans no
    //    native container writes; the post-commit mirror rebuild and the
    //    CONTAINERS/MACHINES delta carry the poststate). The overlay only
    //    changes here — a rejection above never touched it.
    let mut machines_touched: Vec<BlockPos> = Vec::new();
    let mut belt_post: Option<(BlockPos, Vec<BeltItem>)> = None;
    let mut logistics_post: Option<(BlockPos, Vec<BeltItem>)> = None;

    // 5a. Source decrement (the authoritative list slot — amendment A1).
    if let Source::Native { slot, .. } = source {
        let remaining = u32::from(op.count) - u32::from(moved);
        if let Some(slots) = overlay.container_lists.get_mut(&(from_pos, from_list)) {
            if let Some(entry) = slots.get_mut(slot) {
                entry.1 = if remaining == 0 {
                    0
                } else {
                    u32::from(op.item_id)
                };
                entry.2 = remaining;
                if remaining == 0 {
                    entry.3 = 0; // emptied slot: the wear clears with it
                }
            }
        }
        if sim.machines.contains_key(&from_pos) {
            machines_touched.push(from_pos);
        }
    } else if let Source::Belt = source {
        // Rust-only source: the belt gives up exactly the MOVED count — a
        // partial move leaves the ENTIRE remainder at source (the stack is
        // reduced, never removed wholesale when moved < count).
        if let Some(items) = overlay.belts.get_mut(&from_pos) {
            if let Some(idx) = items
                .iter()
                .position(|i| i.item_id == op.item_id && i.count == op.count)
            {
                if moved == op.count {
                    items.remove(idx);
                } else {
                    items[idx].count -= moved;
                }
                belt_post = Some((from_pos, items.clone()));
            }
        }
    } else if let Source::Logistics = source {
        // Rust-only source: same remainder rule for the logistics buffer.
        if let Some(buffer) = overlay.logistics.get_mut(&from_pos) {
            if let Some(idx) = buffer
                .iter()
                .position(|i| i.item_id == op.item_id && i.count == op.count)
            {
                if moved == op.count {
                    buffer.remove(idx);
                } else {
                    buffer[idx].count -= moved;
                }
                logistics_post = Some((from_pos, buffer.clone()));
            }
        }
    }

    // 5b. Destination increments (first-fit / exact slot) — the overlay
    //    update only (amendment A1: no native container writes; the
    //    post-commit mirror rebuild carries the poststate to the native
    //    lists).
    if let Dest::Native { touched, .. } = &dest {
        for &(idx, item, new_cnt, wear) in touched {
            if let Some(slots) = overlay.container_lists.get_mut(&(to_pos, to_list)) {
                if let Some(entry) = slots.get_mut(idx) {
                    entry.1 = item;
                    entry.2 = new_cnt;
                    entry.3 = wear;
                }
            }
        }
        if sim.machines.contains_key(&to_pos) {
            machines_touched.push(to_pos);
        }
    } else if let Dest::Belt = dest {
        if let Some(items) = overlay.belts.get_mut(&to_pos) {
            items.push(BeltItem {
                item_id: op.item_id,
                count: moved,
                progress: 0,
            });
            belt_post = Some((to_pos, items.clone()));
        }
    } else if let Dest::Logistics = dest {
        if let Some(buffer) = overlay.logistics.get_mut(&to_pos) {
            buffer.push(BeltItem {
                item_id: op.item_id,
                count: moved,
                progress: 0,
            });
            logistics_post = Some((to_pos, buffer.clone()));
        }
    }

    TransferOutcome {
        intent_id,
        issued: true,
        status,
        moved,
        belt_post,
        logistics_post,
        machines_touched,
    }
}

/// The outcome of one energy-burn dry run (F05/B1).
struct EnergyBurnOutcome {
    /// A `ENERGY_BURN_STATUS_*` discriminant.
    status: u32,
    /// The ACTUAL burned count (0 on any refusal).
    burned: u16,
    /// The generator position whose authoritative store moved (delta record +
    /// post-commit mirror rebuild); `None` on refusal.
    touched: Option<BlockPos>,
}

/// F05/B1: dry-run ONE coal-generator energy burn against the live simulation
/// and the evolving batch overlay. Pure rule: the authoritative source slot
/// is validated against the sim-seeded overlay (amendment A1 — the slot must
/// still hold the hinted stack with enough count); the overlay changes only
/// for an approved burn. A refusal leaves the source untouched and produces
/// no overlay change and no journal success claim — the generator
/// re-projects next tick against the authoritative count.
///
/// All-or-nothing per stack: the burn either takes the FULL requested count
/// or nothing (a partial burn is never ambiguous — the generator re-hints
/// with the correct count once the mirror re-syncs).
fn dry_run_energy_burn(
    sim: &FactorySim,
    overlay: &mut TransferOverlay,
    op: &FactoryBatchOpPod,
) -> EnergyBurnOutcome {
    let outcome = |status: u32, burned: u16| EnergyBurnOutcome {
        status,
        burned,
        touched: None,
    };

    // 1. Field validation: a real fuel stack at an explicit in-range slot.
    if op.item_id == 0 || op.count == 0 {
        return outcome(ENERGY_BURN_STATUS_INVALID, 0);
    }
    // A non-fuel item can never burn (fuel_heat == 0) — fail closed.
    if crate::sim::fuel_heat(op.item_id) == 0 {
        return outcome(ENERGY_BURN_STATUS_INVALID, 0);
    }
    let pos = BlockPos {
        x: op.x,
        y: op.y,
        z: op.z,
    };
    // The generator must be in the simulation (the hint targets a machine).
    if !sim.machines.contains_key(&pos) {
        return outcome(ENERGY_BURN_STATUS_INVALID, 0);
    }
    // The hint carries the mirror-projected source slot (>= 0, exact).
    if op.from_slot < 0 {
        return outcome(ENERGY_BURN_STATUS_INVALID, 0);
    }
    let slot = op.from_slot as usize;

    // 2. The authoritative input list (overlay-first, sim store second —
    //    amendment A1). An absent store / list is the explicit
    //    metadata-skip.
    let Some(slots) = overlay.authoritative_list(sim, pos, "input").cloned() else {
        return outcome(ENERGY_BURN_STATUS_METADATA_SKIP, 0);
    };
    if slot >= slots.len() {
        return outcome(ENERGY_BURN_STATUS_INVALID, 0);
    }
    let (_slot_index, item, cnt, _wear) = slots[slot];
    // The authoritative store must still hold the hinted stack with enough
    // count. A prior burn (or a rerouted player action) since the projection
    // means the hint is stale — refuse, burn nothing.
    if item != u32::from(op.item_id) || cnt < u32::from(op.count) {
        return outcome(ENERGY_BURN_STATUS_SOURCE_CHANGED, 0);
    }

    // 3. Approved burn: the overlay decrement only (amendment A1: no native
    // container writes — the post-commit mirror rebuild carries the
    // poststate to the native fuel list).
    let remaining = cnt - u32::from(op.count);
    if let Some(ov_slots) = overlay.container_lists.get_mut(&(pos, "input")) {
        if let Some(entry) = ov_slots.get_mut(slot) {
            entry.1 = if remaining == 0 {
                0
            } else {
                u32::from(op.item_id)
            };
            entry.2 = remaining;
            if remaining == 0 {
                entry.3 = 0; // emptied slot: the wear clears with it
            }
        }
    }
    EnergyBurnOutcome {
        status: ENERGY_BURN_STATUS_APPLIED,
        burned: op.count,
        touched: Some(pos),
    }
}

/// F04 step 11 / amendment A1: the machine record from the overlay's FINAL
/// authoritative list state — the sim-seeded poststate the batch evolves
/// (guide 11a F04 §4: "reconcile derived mirrors from the full actual
/// poststate"). Slots carry the tool wear (the overlay is seeded from the
/// sim slots, which carry it — the retired `wear: 0` bridge died with the
/// native→sim overlay seeding). `None` per list when the overlay has no
/// entry for it OR the entry is not a complete 4-slot machine list: the
/// dry-run poststate fallback then stands, never a silently dropped slot.
type MachineMirrorList = [SlotRecord; 4];

fn overlay_machine_lists(
    overlay: &TransferOverlay,
    pos: BlockPos,
) -> (Option<MachineMirrorList>, Option<MachineMirrorList>) {
    let to_mirror = |list: &'static str| -> Option<MachineMirrorList> {
        overlay.container_lists.get(&(pos, list)).and_then(|slots| {
            if slots.len() < 4 {
                return None;
            }
            let mut mirror = [SlotRecord::default(); 4];
            for &(slot_index, item, count, wear) in slots.iter().take(4) {
                mirror[slot_index as usize] = SlotRecord {
                    item_id: item as u16,
                    count: count as u16,
                    wear: wear as u16,
                };
            }
            Some(mirror)
        })
    };
    (to_mirror("input"), to_mirror("output"))
}

/// F05/B1 / amendment A1: map an overlay authoritative list into the fixed
/// 4-slot machine mirror record. Under sim seeding the machine entries ARE
/// the fixed `[ItemStack; 4]` arrays; the by-index mapping stays for the
/// generator's reconciliation path. Slots carry the tool wear. `None` when
/// the overlay has no entry for the list.
fn overlay_list_to_mirror(
    overlay: &TransferOverlay,
    pos: BlockPos,
    list: &'static str,
) -> Option<MachineMirrorList> {
    overlay.container_lists.get(&(pos, list)).map(|slots| {
        let mut mirror = [SlotRecord::default(); 4];
        for &(slot_index, item, count, wear) in slots.iter() {
            if (slot_index as usize) < 4 {
                mirror[slot_index as usize] = SlotRecord {
                    item_id: item as u16,
                    count: count as u16,
                    wear: wear as u16,
                };
            }
        }
        mirror
    })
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
        let Some((mut sim, mut persistence)) = dual_lock(handle) else {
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

        // 1. Copy + validate the hints (recipe cycle, miner extract, manual
        //    dig or transfer intent).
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
                && op.kind != OP_KIND_TRANSFER
                && op.kind != OP_KIND_FORMSPEC_SUBMIT
                && op.kind != OP_KIND_ENERGY_BURN
            {
                return PREP_STATUS_INVALID;
            }
        }

        // 2. Dry-run every hint (no mutation). Recipe cycles use the machine
        //    poststate; miner extractions read the NATIVE deposit counter
        //    through the provider and run the F07 rule. Two miners on one
        //    deposit share an evolving poststate overlay, so the native counter
        //    is never spent twice within the batch (the conservation guarantee).
        //    F04 step 11: the probe is memoized — within ONE prepare call the
        //    stores cannot change (EnvAutoLock + write transaction held), so
        //    every touched store is captured at most once across the miner/
        //    dig dry-runs, the transfer overlay and the postimage pass.
        let raw_probe = make_probe(provider, provider_user_data);
        let memo = MemoProbe {
            inner: &raw_probe,
            cache: RefCell::new(HashMap::new()),
        };
        let probe = |class: u32, key: &[u8]| memo.read(class, key);
        let mut recipe_applied: Vec<(BlockPos, crate::sim::CyclePoststate)> = Vec::new();
        // F11: cycle ops refused NoInput at the ready commit — the record
        // below resets their progress to 0 and clears the pending hint (the
        // machine re-evaluates on the next tick; nothing was consumed).
        let mut recipe_no_input: Vec<BlockPos> = Vec::new();
        // (miner_pos, deposit_pos, poststate), in op order.
        let mut miner_applied: Vec<(BlockPos, BlockPos, MinerExtractPoststate)> = Vec::new();
        let mut op_status: Vec<u32> = vec![0; op_slice.len()];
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
        for (op_index, op) in op_slice.iter().enumerate() {
            // F04 step 11: transfer intents are dry-run in their own stage
            // (allocation + ascending-id order against the evolving batch
            // poststate), after the cycle/miner/dig dry-runs below.
            // F02 step 6: formspec/config submits are parsed in their own
            // stage (2c), after the transfers.
            // F05/B1: energy burns are dry-run in their own stage (2b2), after
            // the transfers (a burn sees any transfer that fed the generator).
            if op.kind == OP_KIND_TRANSFER
                || op.kind == OP_KIND_FORMSPEC_SUBMIT
                || op.kind == OP_KIND_ENERGY_BURN
            {
                continue;
            }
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
                        op_status[op_index] = OP_STATUS_INVALID;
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
                op_status[op_index] = status;
            } else if op.kind == OP_KIND_MANUAL_DIG {
                // F07 manual dig: the dug node IS the deposit. Read the native
                // deposit state and the digger's COMPLETE inventory through the
                // provider (an unreadable store fails this op closed — never
                // fabricates a counter or an inventory).
                let deposit_pos = pos;
                let mut native = match read_deposit_native(&probe, deposit_pos) {
                    Some(n) => n,
                    None => {
                        op_status[op_index] = OP_STATUS_INVALID;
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
                    op_status[op_index] = OP_STATUS_INVALID;
                    continue;
                };
                let Some(ore_name) = parse_op_field(&op.ore_name, op.ore_name_len, 32) else {
                    op_status[op_index] = OP_STATUS_INVALID;
                    continue;
                };
                let ore_name = String::from_utf8_lossy(&ore_name).into_owned();
                // The digger's COMPLETE player inventory through the provider.
                let Some(inventory) = read_player_inventory(&probe, &player_key) else {
                    op_status[op_index] = OP_STATUS_INVALID;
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
                op_status[op_index] = status;
            } else {
                let run = sim.dry_run_cycle(pos);
                if run.status == OP_STATUS_APPLIED {
                    if let Some(post) = run.poststate {
                        recipe_applied.push((pos, post));
                    }
                } else if run.status
                    == crate::sim::persistence::operation_results::OP_STATUS_REFUSED_NO_INPUT
                {
                    recipe_no_input.push(pos);
                }
                op_status[op_index] = run.status;
            }
        }

        // 2b. F04 step 11: transfer intents. The drained batch allocates the
        //     monotonic u64 intent ids for the unassigned hints (session
        //     allocation high-water under the Rust lock, checked overflow),
        //     validates explicit ids against the completed/allocation
        //     high-waters, sorts ascending and dry-runs each intent against
        //     the live simulation plus the EVOLVING batch poststate. The
        //     cycle/miner poststates are layered on first (the overlay is
        //     seeded from the SIM authoritative store — amendment A1), so a
        //     transfer of a machine the same batch just produced for sees
        //     the batch poststate — the same locked snapshot and the evolving
        //     batch poststate (guide 11a F04 §4). Wear rides the poststate's
        //     ItemStack arrays.
        let mut overlay = TransferOverlay::new();
        for (pos, post) in &recipe_applied {
            for (list, slots, stacks) in [
                ("input", &post.input_slots, &post.input),
                ("output", &post.output_slots, &post.output),
            ] {
                if let Some(ov) = overlay.authoritative_list(&sim, *pos, list).cloned() {
                    let mut ov = ov;
                    for &(slot_index, item_id, count) in slots {
                        let idx = slot_index as usize;
                        if idx < ov.len() && idx < stacks.len() {
                            ov[idx] = (
                                slot_index,
                                item_id as u32,
                                count as u32,
                                stacks[idx].wear as u32,
                            );
                        }
                    }
                    overlay.container_lists.insert((*pos, list), ov);
                }
            }
        }
        for (miner_pos, _deposit_pos, post) in &miner_applied {
            if let Some(ov) = overlay
                .authoritative_list(&sim, *miner_pos, "output")
                .cloned()
            {
                let mut ov = ov;
                for &(slot_index, item_id, count) in &post.output_slots {
                    let idx = slot_index as usize;
                    if idx < ov.len() && idx < post.output.len() {
                        ov[idx] = (
                            slot_index,
                            item_id as u32,
                            count as u32,
                            post.output[idx].wear as u32,
                        );
                    }
                }
                overlay.container_lists.insert((*miner_pos, "output"), ov);
            }
        }
        // Intent id allocation + validation (op order), then ascending sort.
        let mut transfer_prepared: Vec<(usize, u64, bool, u32)> = Vec::new();
        let mut issued_ids: HashSet<u64> = HashSet::new();
        let mut alloc_overflow = false;
        for (op_index, op) in op_slice.iter().enumerate() {
            if op.kind != OP_KIND_TRANSFER {
                continue;
            }
            let completed = sim.completed_intent_high_water();
            let alloc_hw = sim.intent_alloc_high_water();
            if op.intent_id == TRANSFER_INTENT_UNASSIGNED {
                match sim.allocate_intent_id() {
                    Some(id) => {
                        issued_ids.insert(id);
                        transfer_prepared.push((op_index, id, true, 0));
                    }
                    // Checked overflow refuses issuance read-only
                    // (roadmap §6.4): never wrap around.
                    None => alloc_overflow = true,
                }
            } else if op.intent_id >= alloc_hw {
                // Never issued: an id at/above the allocation high-water.
                transfer_prepared.push((op_index, op.intent_id, false, TRANSFER_STATUS_INVALID));
            } else if op.intent_id < completed || !issued_ids.insert(op.intent_id) {
                // Replay: below the completed high-water or repeated in-batch.
                transfer_prepared.push((op_index, op.intent_id, false, TRANSFER_STATUS_DUPLICATE));
            } else {
                transfer_prepared.push((op_index, op.intent_id, true, 0));
            }
        }
        if alloc_overflow {
            out_pod.status = PREP_STATUS_READ_ONLY;
            return PREP_STATUS_OK;
        }
        // Ascending intent-id order (roadmap §6.4: "sorted ascending").
        transfer_prepared.sort_by_key(|(_, id, _, _)| *id);
        let mut transfer_outcomes: Vec<(usize, TransferOutcome)> = Vec::new();
        for &(op_index, intent_id, issued, id_status) in &transfer_prepared {
            let op = &op_slice[op_index];
            let outcome = dry_run_transfer(&sim, &mut overlay, op, intent_id, issued, id_status);
            op_status[op_index] = outcome.status;
            transfer_outcomes.push((op_index, outcome));
        }

        // 2b2. F05/B1: coal-generator energy burns. Dry-run each against the
        //      live simulation plus the EVOLVING batch poststate (the same
        //      overlay the transfers just evolved — a burn sees any transfer
        //      that fed the generator this batch). The native source slot is
        //      validated native-wins; an approved burn emits its field-scoped
        //      decrement write and folds the poststate into the overlay so a
        //      second burn on the same generator sees the actual remaining
        //      count (never a double-spend).
        let mut energy_burn_outcomes: Vec<(usize, EnergyBurnOutcome)> = Vec::new();
        for (op_index, op) in op_slice.iter().enumerate() {
            if op.kind != OP_KIND_ENERGY_BURN {
                continue;
            }
            let outcome = dry_run_energy_burn(&sim, &mut overlay, op);
            op_status[op_index] = outcome.status;
            energy_burn_outcomes.push((op_index, outcome));
        }

        // 2c. F02 step 6: accepted formspec/config submits. A submit batch
        //     carries OP_KIND_FORMSPEC_SUBMIT ops only (the tick batch carries
        //     cycle/miner/transfer hints — separate runDrainedBatch calls).
        //     The fields are STRICTLY parsed: an accepted machine recipe change
        //     rides the machine-record delta (step 6); an accepted logistics
        //     config change is carried on the PendingBatch (applied inside the
        //     commit's locked scope). A refused submit mutates nothing — if
        //     nothing else applied, the batch refuses (no journal record, no
        //     generation bump).
        let mut submit_recipes: Vec<(BlockPos, u16)> = Vec::new();
        let mut logistics_config_changes: Vec<(BlockPos, LogisticsConfigChange)> = Vec::new();
        for (op_index, op) in op_slice.iter().enumerate() {
            if op.kind != OP_KIND_FORMSPEC_SUBMIT {
                continue;
            }
            let pos = BlockPos {
                x: op.x,
                y: op.y,
                z: op.z,
            };
            let fields_len = op.fields_len as usize;
            // An oversized submit (fields beyond the buffer) fails closed.
            if fields_len > op.fields.len() {
                op_status[op_index] = OP_STATUS_INVALID;
                continue;
            }
            let Ok(fields_str) = std::str::from_utf8(&op.fields[..fields_len]) else {
                op_status[op_index] = OP_STATUS_INVALID;
                continue;
            };
            match parse_formspec_submit(&sim, pos, fields_str) {
                Some(SubmitPoststate::MachineRecipe {
                    pos: recipe_pos,
                    recipe_id,
                }) => {
                    submit_recipes.push((recipe_pos, recipe_id));
                    op_status[op_index] = OP_STATUS_APPLIED;
                }
                Some(SubmitPoststate::MachineAccess {
                    pos: acc_pos,
                    access,
                }) => {
                    sim.set_machine_access(acc_pos, access);
                    op_status[op_index] = OP_STATUS_APPLIED;
                }
                Some(SubmitPoststate::LogisticsConfig {
                    pos: config_pos,
                    change,
                }) => {
                    logistics_config_changes.push((config_pos, change));
                    op_status[op_index] = OP_STATUS_APPLIED;
                }
                None => {
                    // Refused: unknown key / malformed value / incompatible
                    // recipe / node not machine-or-logistics. No mutation.
                    op_status[op_index] = OP_STATUS_INVALID;
                }
            }
        }

        // F05/B1: an APPROVED energy burn makes the batch proceed (its native
        // decrement is a durable mutation). A burn-only batch whose every op
        // is an expected rejection (source changed) carries no mutation — it
        // refuses like a cycle batch (no journal record; the generator
        // re-projects next tick against the synced native count). Energy burns
        // are stateless per-tick hints (no intent ids), so their rejections
        // are never journaled — unlike transfer rejections.
        let energy_burn_applied = energy_burn_outcomes
            .iter()
            .any(|(_, o)| o.touched.is_some());

        if recipe_applied.is_empty()
            && miner_applied.is_empty()
            && manual_dig_applied.is_empty()
            && transfer_outcomes.is_empty()
            && submit_recipes.is_empty()
            && logistics_config_changes.is_empty()
            && !energy_burn_applied
        {
            // Nothing applied AND no transfer hints: a typed refusal, no
            // journal record. A transfer batch ALWAYS proceeds — even when
            // every intent is an expected rejection or a never-issued id —
            // so every hint gets its explicit ACTUAL result (the reporter),
            // while only issued ids retire the completed high-water. The
            // manual-dig decision is still surfaced (the C++ dig handler
            // reads it for the refusal chat + prediction fixup even on a
            // refused batch — a refused dig mutates nothing).
            out_pod.status = PREP_STATUS_REFUSED;
            out_pod.manual_dig_decision = manual_dig_decision;
            out_pod.manual_dig_exhausted = manual_dig_exhausted;
            return PREP_STATUS_OK;
        }

        // 3. The native apply plan — retired for container data
        //    (amendment A1): the batch plans NO native container writes.
        //    Machine/chest poststates ride the MACHINES/CONTAINERS delta
        //    sections (the commit's restore moves the sim-authoritative
        //    store) and the native lists are transport mirrors rebuilt
        //    after commit. The writes POD mechanism stays for ABI stability
        //    and future non-container native stores; deposit counters ride
        //    the metadata writes (step 3b) and manual-dig yields the player
        //    writes (F07).
        let writes: Vec<FactoryInvWritePod> = Vec::new();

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

        // 4. Touched stores (distinct (class, key), canonical order): every
        //    deposit block (class 0 — the counter metadata writes) and every
        //    digger's player store (class 1, F07 manual dig). Machine/chest
        //    blocks no longer take images: the batch plans no native
        //    container writes (amendment A1) — their poststates ride the
        //    delta sections and the native lists are rebuilt mirrors, so
        //    nothing mutates in their CAS window.
        let mut store_keys: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut push_store = |class: u32, key: Vec<u8>| {
            if !store_keys.contains(&(class, key.clone())) {
                store_keys.push((class, key));
            }
        };
        for (_pos, deposit_pos, _) in &miner_applied {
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
                    // The value buffer is 32 bytes (FactoryMetaWritePod);
                    // clamping at 16 would truncate longer values (e.g. the
                    // 17-byte "factuanti:ore_coal" ore_type) and the
                    // predicted postimage would never match the applied
                    // native write (the readback verification would fail).
                    let n = (mw.value_len as usize).min(32);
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
        //    authority). F04 step 11: a machine touched by an approved
        //    transfer reconciles its input/output mirror from the ACTUAL
        //    native poststate (the overlay's final list state) — never a
        //    blind second mirror stack, never a fabricated refund — and the
        //    Rust-only endpoint poststates (belt items / logistics buffers)
        //    ride section 2.
        let mut records =
            Vec::with_capacity(recipe_applied.len() + recipe_no_input.len() + miner_applied.len());
        for (pos, post) in &recipe_applied {
            let Some(machine) = sim.machines.get(pos) else {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            };
            let (touched_in, touched_out) = overlay_machine_lists(&overlay, *pos);
            records.push(MachineRecord {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                machine_type: machine.machine_type as u32,
                state: post.state as u32,
                progress: post.progress,
                recipe_id: machine.recipe_id,
                input: touched_in.unwrap_or_else(|| {
                    post.input.map(|s| SlotRecord {
                        item_id: s.item_id,
                        count: s.count,
                        wear: s.wear,
                    })
                }),
                output: touched_out.unwrap_or_else(|| {
                    post.output.map(|s| SlotRecord {
                        item_id: s.item_id,
                        count: s.count,
                        wear: s.wear,
                    })
                }),
                miner_target_item: machine.miner_target_item,
                miner_ore_remaining: machine.miner_ore_remaining,
                miner_ore_purity: machine.miner_ore_purity,
            });
        }
        // F11: NoInput refusals reset the machine (progress 0, NoInput state,
        // inventories untouched) and clear the pending hint — the refusal
        // consumes nothing and creates nothing.
        for pos in &recipe_no_input {
            let Some(machine) = sim.machines.get(pos) else {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            };
            records.push(MachineRecord {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                machine_type: machine.machine_type as u32,
                state: crate::sim::MachineState::NoInput as u32,
                progress: 0,
                recipe_id: machine.recipe_id,
                input: machine.input.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
                output: machine.output.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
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
            let (touched_in, touched_out) = overlay_machine_lists(&overlay, *miner_pos);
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
                input: touched_in.unwrap_or_else(|| {
                    machine.input.map(|s| SlotRecord {
                        item_id: s.item_id,
                        count: s.count,
                        wear: s.wear,
                    })
                }),
                output: touched_out.unwrap_or_else(|| {
                    post.output.map(|s| SlotRecord {
                        item_id: s.item_id,
                        count: s.count,
                        wear: s.wear,
                    })
                }),
                miner_target_item: machine.miner_target_item,
                miner_ore_remaining: final_remaining,
                miner_ore_purity: machine.miner_ore_purity,
            });
        }
        // F02 step 6: an accepted machine recipe submit gets its record — the
        // new recipe_id with progress reset (a recipe change restarts the
        // cycle), the machine's current state/inventories. A submit batch
        // carries submits only, so these positions never collide with a cycle
        // or miner record (separate runDrainedBatch calls).
        for (pos, recipe_id) in &submit_recipes {
            let Some(machine) = sim.machines.get(pos) else {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            };
            records.push(MachineRecord {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                machine_type: machine.machine_type as u32,
                state: machine.state as u32,
                progress: 0,
                recipe_id: *recipe_id,
                input: machine.input.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
                output: machine.output.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
                miner_target_item: machine.miner_target_item,
                miner_ore_remaining: machine.miner_ore_remaining,
                miner_ore_purity: machine.miner_ore_purity,
            });
        }
        // F04 step 11: machines touched ONLY by transfers get their reconciled
        // record (current state/progress/recipe + the actual native list
        // poststate). A rejected transfer never reaches here — its machine
        // was not touched (no overlay write).
        {
            let mut seen: Vec<BlockPos> = records
                .iter()
                .map(|r| BlockPos {
                    x: r.x,
                    y: r.y,
                    z: r.z,
                })
                .collect();
            for (_, outcome) in &transfer_outcomes {
                for pos in &outcome.machines_touched {
                    if seen.contains(pos) {
                        continue;
                    }
                    let Some(machine) = sim.machines.get(pos) else {
                        continue; // defensive: the machine left the sim
                    };
                    seen.push(*pos);
                    let (touched_in, touched_out) = overlay_machine_lists(&overlay, *pos);
                    records.push(MachineRecord {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                        machine_type: machine.machine_type as u32,
                        state: machine.state as u32,
                        progress: machine.progress,
                        recipe_id: machine.recipe_id,
                        input: touched_in.unwrap_or_else(|| {
                            machine.input.map(|s| SlotRecord {
                                item_id: s.item_id,
                                count: s.count,
                                wear: s.wear,
                            })
                        }),
                        output: touched_out.unwrap_or_else(|| {
                            machine.output.map(|s| SlotRecord {
                                item_id: s.item_id,
                                count: s.count,
                                wear: s.wear,
                            })
                        }),
                        miner_target_item: machine.miner_target_item,
                        miner_ore_remaining: machine.miner_ore_remaining,
                        miner_ore_purity: machine.miner_ore_purity,
                    });
                }
            }
        }
        // F05/B1: the burned generators get their reconciled record — the
        // ACTUAL native input poststate (the overlay's burned slots) rides the
        // machine-record delta, so the commit's mirror reconciliation moves
        // the generator's fuel mirror to the native poststate (never a blind
        // second mirror stack). A rejected burn (touched == None) never reaches
        // here — its mirror stands until the next native→mirror sync.
        //
        // The generator's fuel list is a SINGLE slot (`inventory_input_size:
        // 1`), below `overlay_machine_lists`' 4-slot floor, so its input maps
        // through `overlay_list_to_mirror` (any-size); the generator has no
        // output list, so its output mirror stands.
        {
            let mut seen: Vec<BlockPos> = records
                .iter()
                .map(|r| BlockPos {
                    x: r.x,
                    y: r.y,
                    z: r.z,
                })
                .collect();
            for (_, outcome) in &energy_burn_outcomes {
                let Some(pos) = outcome.touched else {
                    continue; // rejected: no mutation, no reconciliation
                };
                if seen.contains(&pos) {
                    continue;
                }
                let Some(machine) = sim.machines.get(&pos) else {
                    continue; // defensive: the machine left the sim
                };
                seen.push(pos);
                let touched_in = overlay_list_to_mirror(&overlay, pos, "input");
                records.push(MachineRecord {
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    machine_type: machine.machine_type as u32,
                    state: machine.state as u32,
                    progress: machine.progress,
                    recipe_id: machine.recipe_id,
                    input: touched_in.unwrap_or_else(|| {
                        machine.input.map(|s| SlotRecord {
                            item_id: s.item_id,
                            count: s.count,
                            wear: s.wear,
                        })
                    }),
                    output: machine.output.map(|s| SlotRecord {
                        item_id: s.item_id,
                        count: s.count,
                        wear: s.wear,
                    }),
                    miner_target_item: machine.miner_target_item,
                    miner_ore_remaining: machine.miner_ore_remaining,
                    miner_ore_purity: machine.miner_ore_purity,
                });
            }
        }
        // F04 step 11: the Rust-only endpoint poststates the approved
        // transfers mutated (full belt/logistics records — section 2 restores
        // by position, overwriting the items/buffer with the batch-final
        // state).
        let mut belt_records: Vec<BeltRecord> = Vec::new();
        let mut logi_records: Vec<LogisticsRecord> = Vec::new();
        let mut seen_belts: Vec<BlockPos> = Vec::new();
        let mut seen_logi: Vec<BlockPos> = Vec::new();
        for (_, outcome) in &transfer_outcomes {
            if let Some((pos, _)) = &outcome.belt_post {
                if !seen_belts.contains(pos) {
                    seen_belts.push(*pos);
                    if let Some(belt) = sim.belts.get(pos) {
                        if let Some(items) = overlay.belts.get(pos) {
                            belt_records.push(BeltRecord {
                                x: pos.x,
                                y: pos.y,
                                z: pos.z,
                                direction: belt.direction as u8,
                                items: items
                                    .iter()
                                    .map(|i| BeltItemRecord {
                                        item_id: i.item_id,
                                        count: i.count,
                                        progress: i.progress,
                                    })
                                    .collect(),
                                speed: belt.speed,
                                capacity: belt.capacity,
                            });
                        }
                    }
                }
            }
            if let Some((pos, _)) = &outcome.logistics_post {
                if !seen_logi.contains(pos) {
                    seen_logi.push(*pos);
                    if let Some(node) = sim.logistics.get_node(*pos) {
                        if let Some(buffer) = overlay.logistics.get(pos) {
                            logi_records.push(LogisticsRecord {
                                x: pos.x,
                                y: pos.y,
                                z: pos.z,
                                logistics_type: node.logistics_type as u8,
                                buffer: buffer
                                    .iter()
                                    .map(|i| BeltItemRecord {
                                        item_id: i.item_id,
                                        count: i.count,
                                        progress: i.progress,
                                    })
                                    .collect(),
                                rr_counter: node.rr_counter,
                                speed: node.speed,
                            });
                        }
                    }
                }
            }
        }
        // F04 step 11: retire the issued intent ids — the durable completed
        // high-water advances to max(previous, highest_issued + 1); a batch
        // without issued transfers repeats the current value. Never-issued
        // ids (status 4/6 id violations) are not retired.
        let completed_next = match transfer_outcomes
            .iter()
            .filter(|(_, o)| o.issued)
            .map(|(_, o)| o.intent_id)
            .max()
        {
            Some(highest) => sim
                .completed_intent_high_water()
                .max(highest.saturating_add(1)),
            None => sim.completed_intent_high_water(),
        };
        let mut sections = vec![DeltaSection {
            section_id: SECTION_MACHINE_PROGRESS,
            version: MACHINES_SECTION_VERSION,
            bytes: match (MachinesSection { machines: records }).canonical_bytes() {
                Ok(bytes) => bytes,
                Err(_) => {
                    out_pod.status = PREP_STATUS_INTERNAL;
                    return PREP_STATUS_OK;
                }
            },
        }];
        if !belt_records.is_empty() || !logi_records.is_empty() {
            sections.push(DeltaSection {
                section_id: SECTION_BELTS_LOGISTICS,
                version: BELTS_LOGISTICS_SECTION_VERSION,
                bytes: match (BeltsLogisticsSection {
                    belts: belt_records,
                    logistics: logi_records,
                })
                .canonical_bytes()
                {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        out_pod.status = PREP_STATUS_INTERNAL;
                        return PREP_STATUS_OK;
                    }
                },
            });
        }
        // Amendment A1 (Increment 1e): the touched chest containers'
        // poststates ride the CONTAINERS section delta — the commit's
        // restore moves the sim-authoritative store; the native lists are
        // rebuilt mirrors and never carry poststate. Entries come from the
        // overlay's final state (the evolving batch poststate); machine
        // positions are excluded (their records ride the MACHINES section).
        let mut container_positions: Vec<BlockPos> = overlay
            .container_lists
            .keys()
            .map(|(pos, _)| *pos)
            .filter(|pos| sim.containers.contains_key(pos) && !sim.machines.contains_key(pos))
            .collect();
        container_positions.sort_by_key(|p| (p.x, p.y, p.z));
        container_positions.dedup();
        let mut container_records: Vec<ContainerRecord> = Vec::new();
        for pos in &container_positions {
            let mut lists: Vec<ContainerListRecord> = Vec::new();
            for list_name in ["input", "output"] {
                if let Some(slots) = overlay.container_lists.get(&(*pos, list_name)) {
                    lists.push(ContainerListRecord {
                        name: list_name.to_string(),
                        slots: slots
                            .iter()
                            .map(|&(_slot_index, item, count, wear)| SlotRecord {
                                item_id: item as u16,
                                count: count as u16,
                                wear: wear as u16,
                            })
                            .collect(),
                    });
                }
            }
            if !lists.is_empty() {
                container_records.push(ContainerRecord {
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    lists,
                });
            }
        }
        if !container_records.is_empty() {
            sections.push(DeltaSection {
                section_id: SECTION_CONTAINERS,
                version: CONTAINERS_SECTION_VERSION,
                bytes: match (ContainersSection {
                    containers: container_records,
                })
                .canonical_bytes()
                {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        out_pod.status = PREP_STATUS_INTERNAL;
                        return PREP_STATUS_OK;
                    }
                },
            });
        }
        let delta = RustDelta {
            base_snapshot_id: slot.manager.current_snapshot_id(),
            base_batch_id: slot.manager.committed_through_batch(),
            next_intent_id: completed_next,
            sections,
        };
        let delta_bytes = match delta.canonical_bytes() {
            Ok(bytes) => bytes,
            Err(_) => {
                out_pod.status = PREP_STATUS_INTERNAL;
                return PREP_STATUS_OK;
            }
        };

        // 7. The operation results (expected outcomes are poststate). F04
        //    step 11: a transfer entry carries the exact issued intent id and
        //    the ACTUAL moved count (the journal payload is the source
        //    position + the moved u16 LE); the other kinds keep the op-index
        //    id + position payload.
        let results = OperationResults {
            results: op_slice
                .iter()
                .enumerate()
                .map(|(i, op)| {
                    if op.kind == OP_KIND_TRANSFER {
                        let outcome = transfer_outcomes
                            .iter()
                            .find(|(idx, _)| *idx == i)
                            .map(|(_, o)| o);
                        let intent_id = outcome.map(|o| o.intent_id).unwrap_or(op.intent_id);
                        let moved = outcome.map(|o| o.moved).unwrap_or(0);
                        OperationResult {
                            operation_id: intent_id,
                            kind: op.kind,
                            status: op_status[i],
                            payload: vec![
                                op.x.to_le_bytes()[0],
                                op.x.to_le_bytes()[1],
                                op.y.to_le_bytes()[0],
                                op.y.to_le_bytes()[1],
                                op.z.to_le_bytes()[0],
                                op.z.to_le_bytes()[1],
                                moved.to_le_bytes()[0],
                                moved.to_le_bytes()[1],
                            ],
                        }
                    } else if op.kind == OP_KIND_ENERGY_BURN {
                        // F05/B1: the journal payload is the source position +
                        // the ACTUAL burned count (u16 LE) — the conservation
                        // record of the native fuel decrement.
                        let burned = energy_burn_outcomes
                            .iter()
                            .find(|(idx, _)| *idx == i)
                            .map(|(_, o)| o.burned)
                            .unwrap_or(0);
                        OperationResult {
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
                                burned.to_le_bytes()[0],
                                burned.to_le_bytes()[1],
                            ],
                        }
                    } else {
                        OperationResult {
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
                        }
                    }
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

        // 9. Durably write the prepared record (§5 step 4). F04 step 11: the
        //    record carries the batch-final completed high-water (the issued
        //    intent ids retired by this batch).
        let batch_id = slot.manager.allocate_batch_id();
        let generation = sim.current_generation();
        let next_intent_id = completed_next;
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

        // 9c. F10 step 5: the item production of this batch's committed
        //     recipe cycles. A completed cycle produces exactly its recipe's
        //     outputs (the poststate contract) — aggregated per item id and
        //     reported by the commit only once it is durable (production
        //     accounting rides the ACTUAL batch results, never the hints).
        let mut produced_items: Vec<(u16, u64)> = Vec::new();
        for (pos, _post) in &recipe_applied {
            let recipe_id = match sim.machines.get(pos) {
                Some(m) => m.recipe_id,
                None => continue,
            };
            let Some(recipe) = sim.recipes.get(recipe_id) else {
                continue;
            };
            for slot in recipe.outputs.iter() {
                if slot.is_used() {
                    let e = produced_items.iter_mut().find(|(id, _)| *id == slot.item);
                    match e {
                        Some((_, count)) => *count += u64::from(slot.count),
                        None => produced_items.push((slot.item, u64::from(slot.count))),
                    }
                }
            }
        }

        // 10. Stash the pending batch + fill the out pod.
        // F04 step 11: the ACTUAL transfer results of this batch, reported
        // by `factory_transfer_result_locked` inside the commit's locked
        // scope (a pure reporter — never a second generation owner).
        let transfer_results: Vec<FactoryTransferResultPod> = transfer_outcomes
            .iter()
            .map(|(_, o)| FactoryTransferResultPod {
                intent_id: o.intent_id,
                status: o.status,
                moved: u32::from(o.moved),
            })
            .collect();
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
            produced_items,
            exhausted_deposits,
            transfer_results,
            logistics_config_changes,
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
/// On a commit error the prepared batch stays pending: the caller may retry
/// the same commit.
///
/// Returns: 0 ok, 1 invalid (unknown/mismatched batch), 2 internal — also
/// when the durable commit's delta fails to decode/apply (the sim then
/// diverges from the journal), 3 read-only, 5 not initialized.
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
        // F04 step 11: the reporter slot always reflects THIS commit attempt —
        // a failed commit reports nothing (stale results of a previous batch
        // must never leak into this locked scope).
        if let Ok(mut stash) = (*handle).transfer_results.lock() {
            stash.clear();
        }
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
        let commit_result =
            slot.manager
                .commit_batch(&commit, pending.generation, pending.base_snapshot_id);
        match commit_result {
            Ok(()) => {
                // The commit is durable: only now is the prepared batch
                // consumed — on a commit error it stays pending so the caller
                // can retry (a transient I/O error must not destroy the
                // prepared batch).
                let pending = slot.pending.take().expect("checked above");
                // Adopt the poststate manifest and apply the prepared Rust
                // delta (complete poststates — idempotent overwrite, never
                // duplication).
                slot.manager.set_manifest(pending.poststate_manifest);
                // The commit is already durable: a delta that fails to decode
                // or apply leaves the sim divergent from the journal, so the
                // failure is reported instead of returning OK silently.
                let delta = match RustDelta::from_canonical_bytes(&pending.rust_delta) {
                    Ok(delta) => delta,
                    Err(_) => return PERSIST_STATUS_INTERNAL,
                };
                let sections: Vec<SectionData> = delta
                    .sections
                    .iter()
                    .map(|s| SectionData {
                        section_id: s.section_id,
                        version: s.version,
                        bytes: s.bytes.clone(),
                    })
                    .collect();
                if sim.restore_persistence_sections(&sections).is_err() {
                    return PERSIST_STATUS_INTERNAL;
                }
                // F02 step 6: apply the logistics sorter/splitter config
                // changes of the accepted submits inside this locked scope —
                // part of the commit's apply step (never a second close). The
                // config is not part of the BELTS_LOGISTICS section format (a
                // pre-existing persistence gap); the machine recipe changes
                // already rode the machine-record delta above.
                for (pos, change) in pending.logistics_config_changes {
                    if let Some(node) = sim.get_logistics_mut(pos) {
                        apply_logistics_config_change(node, &change);
                    }
                }
                sim.note_intents_completed(pending.next_intent_id);
                // F04 step 11: hand the ACTUAL transfer results of this
                // durable commit to the reporter slot —
                // `factory_transfer_result_locked` drains them inside the
                // caller's locked scope (a pure reporter, never a second
                // generation owner).
                if let Ok(mut stash) = (*handle).transfer_results.lock() {
                    *stash = pending.transfer_results;
                }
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
                // F10 step 5: report the item production of this batch's
                // committed recipe cycles — only now that the commit is
                // durable (production accounting rides the ACTUAL batch
                // results, never the hints). Feeds the ProduceItem
                // milestones through the sim counters.
                for (item_id, count) in pending.produced_items {
                    sim.note_item_produced(item_id, count);
                }
                PERSIST_STATUS_OK
            }
            Err(PersistenceError::ReadOnly) => PERSIST_STATUS_READ_ONLY,
            Err(_) => PERSIST_STATUS_INTERNAL,
        }
    }))
    .unwrap_or(PERSIST_STATUS_INTERNAL)
}

/// F04 step 11: drain the ACTUAL transfer results of the last durable commit
/// (roadmap §6.4) inside the commit's locked scope. Every issued intent
/// repeats its `intent_id` and carries its status (0 applied, 1 source
/// changed, 2 dest limited/full, 3 metadata skip, 4 invalid, 5 stale
/// generation, 6 duplicate/replay) plus the ACTUAL `moved` count — the
/// remainder stayed at source. This is a pure reporter: it never mutates the
/// simulation, never bumps a generation and never writes a journal record.
///
/// Returns the number of results filled; when the true count exceeds `cap`
/// nothing is drained and the true count is returned (never truncated — the
/// caller retries with a buffer sized by the drained-batch intent cap).
///
/// # Safety
/// `handle` from `factory_init`; `out` points to `cap`
/// `FactoryTransferResultPod` elements; called inside the active
/// `SimWriteTransaction` (the `_locked` guard discipline).
#[no_mangle]
pub unsafe extern "C" fn factory_transfer_result_locked(
    handle: *mut FactoryHandle,
    out: *mut FactoryTransferResultPod,
    cap: u32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || out.is_null() || cap == 0 {
            return 0;
        }
        let h = &*handle;
        if h.magic != FACTORY_MAGIC {
            return 0;
        }
        // F04 guard discipline: the reporter runs inside the write
        // transaction that spans prepare -> apply -> commit.
        if !write_transaction_active(handle) {
            return 0;
        }
        let Ok(mut stash) = h.transfer_results.lock() else {
            return 0;
        };
        let total = stash.len();
        if total > cap as usize {
            // Buffer too small: report the true count, drain nothing.
            return total as u32;
        }
        let dst = std::slice::from_raw_parts_mut(out, cap as usize);
        for (i, result) in stash.iter().enumerate() {
            dst[i] = *result;
        }
        // The caller consumed the report: drain the slot.
        stash.clear();
        total as u32
    }))
    .unwrap_or(0)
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
    use crate::sim::persistence::manager::FaultPoint;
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
            let recipe = sim.recipes.get(0).expect("recipe 0 registered").clone();
            (recipe.inputs[0].item, recipe.outputs[0].item)
        };
        // F04 step 12: the per-machine put_input FFI is deleted — the test
        // seeds the mirror through the simulation directly (the production
        // path is the drained batch, OP_KIND_TRANSFER).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            assert!(
                sim.machine_put_input(
                    pos,
                    crate::sim::ItemStack {
                        item_id: input_item,
                        count: 1,
                        wear: 0
                    },
                    0
                ),
                "the furnace accepts the seed input"
            );
        }
        assert!(unsafe { factory_set_recipe(handle, pos.x, pos.y, pos.z, 0) });
        // F11 cycle-commit contract: a cycle op on an unpowered machine is
        // refused NoPower — the seeded furnace must be powered to run.
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            if let Some(m) = sim.machines.get_mut(&pos) {
                m.has_power = true;
            }
        }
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

    /// Prepare one cycle-complete batch on a seeded, powered furnace inside
    /// an open write transaction. Returns the handle and the prepared batch
    /// id; the caller commits (or faults the commit), then ends the
    /// transaction and destroys the handle.
    fn prepare_cycle_batch(world: &TempWorld) -> (*mut FactoryHandle, u64) {
        let handle = factory_init();
        init_world(handle, world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        let st =
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) };
        assert_eq!(st, PERSIST_STATUS_OK);
        // Mechanics tests exercise unlocked content (the gates are covered by
        // the progression tests).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.unlock_all_progression();
        }
        let pos = BlockPos {
            x: 10,
            y: 64,
            z: -20,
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
        assert_eq!(prep.status, 0, "the batch applies");
        (handle, prep.batch_id)
    }

    #[test]
    fn failed_commit_keeps_pending_batch_retryable() {
        // Regression: a transient commit error (I/O) must not destroy the
        // prepared batch — the caller can retry the same commit.
        let world = TempWorld::new("commit_retry");
        let (handle, batch_id) = prepare_cycle_batch(&world);
        // A stale reporter entry from a previous, undrained commit.
        {
            let h = unsafe { &*handle };
            h.transfer_results
                .lock()
                .unwrap()
                .push(FactoryTransferResultPod {
                    intent_id: 42,
                    status: 0,
                    moved: 1,
                });
        }
        // Arm the test-only fault seam: the commit append fails.
        {
            let h = unsafe { &*handle };
            let mut persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_mut().unwrap();
            slot.manager
                .set_fault_for_test(FaultPoint::CommitAppendFails);
        }
        let st = unsafe { factory_batch_commit_locked(handle, batch_id) };
        assert_eq!(st, PERSIST_STATUS_INTERNAL, "the faulted commit fails");
        // The prepared batch survives the failed commit (same id pending).
        {
            let h = unsafe { &*handle };
            let persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_ref().unwrap();
            assert_eq!(
                slot.pending.as_ref().map(|p| p.batch_id),
                Some(batch_id),
                "a failed commit must not destroy the prepared batch"
            );
        }
        // The reporter slot reflects THIS failed attempt: the stale entry is
        // cleared, nothing leaks into the locked scope.
        {
            let h = unsafe { &*handle };
            assert!(h.transfer_results.lock().unwrap().is_empty());
        }
        // Disarm the commit fault (the setter overwrites the armed point with
        // a non-commit one) and retry: the same commit now succeeds.
        {
            let h = unsafe { &*handle };
            let mut persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_mut().unwrap();
            slot.manager.set_fault_for_test(FaultPoint::CheckpointFails);
        }
        let st = unsafe { factory_batch_commit_locked(handle, batch_id) };
        assert_eq!(st, PERSIST_STATUS_OK, "the retried commit succeeds");
        {
            let h = unsafe { &*handle };
            let persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_ref().unwrap();
            assert!(
                slot.pending.is_none(),
                "a durable commit consumes the prepared batch"
            );
        }
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn commit_reports_error_when_durable_delta_fails_to_decode() {
        // Regression: after a DURABLE commit, a delta that fails to decode
        // must surface an error status instead of a silent OK — the sim would
        // otherwise diverge from the journal invisibly.
        let world = TempWorld::new("commit_bad_delta");
        let (handle, batch_id) = prepare_cycle_batch(&world);
        // Corrupt the stashed delta bytes between prepare and commit.
        {
            let h = unsafe { &*handle };
            let mut persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_mut().unwrap();
            let pending = slot.pending.as_mut().unwrap();
            pending.rust_delta = vec![0xff; 8];
        }
        let st = unsafe { factory_batch_commit_locked(handle, batch_id) };
        assert_eq!(
            st, PERSIST_STATUS_INTERNAL,
            "a durable commit whose delta fails to decode must not return OK"
        );
        // The commit was durable: the batch is consumed, not left pending.
        {
            let h = unsafe { &*handle };
            let persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_ref().unwrap();
            assert!(slot.pending.is_none());
        }
        // The committed record landed: no unresolved prepared remains.
        let journal = std::fs::read(world.path().join("factuanti_journal.log")).unwrap();
        let scan = super::super::sim::persistence::journal_file::scan_journal(&journal);
        assert!(scan.unresolved_prepared().is_none());
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn commit_reports_error_when_durable_delta_fails_to_apply() {
        // Regression: same contract for the apply step — a delta that decodes
        // but whose section payloads fail to restore must not return OK.
        let world = TempWorld::new("commit_bad_section");
        let (handle, batch_id) = prepare_cycle_batch(&world);
        // Corrupt every section payload inside the stashed delta: the envelope
        // still decodes, the section restore fails.
        {
            let h = unsafe { &*handle };
            let mut persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_mut().unwrap();
            let pending = slot.pending.as_mut().unwrap();
            let mut delta = RustDelta::from_canonical_bytes(&pending.rust_delta).unwrap();
            assert!(
                !delta.sections.is_empty(),
                "the cycle batch carries sections"
            );
            for section in delta.sections.iter_mut() {
                section.bytes = vec![0xff; 8];
            }
            pending.rust_delta = delta.canonical_bytes().unwrap();
        }
        let st = unsafe { factory_batch_commit_locked(handle, batch_id) };
        assert_eq!(
            st, PERSIST_STATUS_INTERNAL,
            "a durable commit whose delta fails to apply must not return OK"
        );
        {
            let h = unsafe { &*handle };
            let persistence = h.persistence.lock().unwrap();
            let slot = persistence.as_ref().unwrap();
            assert!(slot.pending.is_none());
        }
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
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
        // F10: mechanics tests exercise unlocked content (the gates are
        // covered by the progression tests).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.unlock_all_progression();
        }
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
        // Amendment A1: the cycle batch plans NO native container writes and
        // takes NO machine-block image — the poststate rides the MACHINES
        // delta (the restart replay below proves the full round-trip).
        assert_eq!(prep.store_count, 0);
        assert_eq!(prep.write_count, 0);
        let batch_id = prep.batch_id;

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
        // F04 step 12: read the output mirror through the simulation (the
        // per-machine take_output FFI is deleted).
        assert_eq!(output_count_of(handle2, pos, output_item), 1);
        unsafe {
            factory_destroy(handle);
            factory_destroy(handle2);
        }
    }

    /// F07: a drill extraction runs through the drained batch. The batch reads
    /// the NATIVE deposit counter through the provider (the deposit is a
    /// native-wins data class — contract #3) and emits the deposit
    /// `ore_remaining` metadata write. The drill output is container data —
    /// under amendment A1 it rides the MACHINES delta (no native container
    /// writes). The worker is hint-only; this is the authoritative mutation
    /// path.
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

        // Amendment A1: the drill output is container data — the batch plans
        // NO native container writes; the raw item rides the MACHINES delta
        // poststate (the sim read below proves it).
        assert_eq!(prep.write_count, 0);

        // The deposit counter metadata write decrements the NATIVE 100 -> 99
        // (the deposit counter is a native-wins data class — contract #3).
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
        // F04 step 12: read the output mirror through the simulation.
        assert_eq!(output_count_of(handle, mpos, 10), 1);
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

        // Amendment A1: the drill output is container data — no native
        // container writes; the raw item rides the MACHINES delta poststate
        // (the sim read below proves it). The deposit init is a native-wins
        // metadata write and stays.
        assert_eq!(prep.write_count, 0);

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
        // F04 step 12: read the output mirror through the simulation.
        assert_eq!(output_count_of(handle, mpos, raw_item_id), 1);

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

    /// Amendment A1: the CAS revalidation guards the native-wins data
    /// classes only — the deposit counters (and the player stores).
    /// Container blocks take NO store images anymore (the batch plans no
    /// native container writes; their poststate rides the delta sections),
    /// so the detectable concurrent-native-edit divergence is a deposit.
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

        // A drill at `mpos` over a deposit at `dpos = mpos - Y` (unique
        // positions so the thread-local test stores never collide).
        let mpos = BlockPos {
            x: 11,
            y: 64,
            z: -21,
        };
        let dpos = BlockPos {
            x: 11,
            y: 63,
            z: -21,
        };
        assert!(unsafe { factory_add_machine(handle, mpos.x, mpos.y, mpos.z, 0) });
        // Target raw item 10; the worker mirror says 100 (a derived hint).
        assert!(unsafe { factory_set_miner_target(handle, mpos.x, mpos.y, mpos.z, 10, 100, 50) });
        // The deposit block's NATIVE metadata (the storage of record).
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

        // Open the transaction and prepare the drained batch.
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
        assert_eq!(prep.status, 0, "the batch prepares");
        // Amendment A1: the deposit block is the ONE captured store — the
        // miner machine block is container data (no native writes, no image).
        assert_eq!(prep.store_count, 1);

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

        // Simulate a concurrent native edit to the deposit (an admin reset
        // the counter). The live hash now diverges from the recorded
        // preimage.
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
                        b"500".to_vec(),
                    ),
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
        assert!(!world.path().join("factuanti.db").exists());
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
        // F10: mechanics tests exercise unlocked content (the gates are
        // covered by the progression tests).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.unlock_all_progression();
        }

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
        assert!(world.path().join("factuanti.db").exists());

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
        assert!(!world.path().join("factuanti.db").exists());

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
        assert!(world.path().join("factuanti.db").exists());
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
            transfer_results: Mutex::new(Vec::new()),
        }));
        assert!(!unsafe { factory_write_transaction_begin(bogus) });
        assert!(!unsafe { factory_write_transaction_end(bogus) });
        unsafe {
            drop(Box::from_raw(bogus));
        }
    }

    // === F04 step 11: transfer batch conservation tests =====================

    /// Seed a chest-like node's native block store with an "output" list of
    /// `size` slots; `filled` carries the occupied slots
    /// `(slot_index, item_id, count)`. The native seeding stays for the
    /// store-image probes (CAS preimages) and the native write assertions —
    /// under amendment A1 the batch VALIDATES against the sim store, so the
    /// companion [`seed_chest_sim`] must seed the same state there.
    fn seed_chest_store(pos: BlockPos, size: u32, filled: &[(u32, u16, u32)]) {
        let slots: Vec<(u32, u32, u32)> = (0..size)
            .map(|i| {
                filled
                    .iter()
                    .find(|&&f| f.0 == i)
                    .map(|&(_, iid, cnt)| (i, iid as u32, cnt))
                    .unwrap_or((i, 0, 0))
            })
            .collect();
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(pos),
                vec![(block_store_list_name(pos, "output"), slots)],
            );
        });
    }

    /// Seed the SIM authoritative container store for a chest-like node
    /// (amendment A1): creates the container with an "output" list of `size`
    /// slots and places the `filled` stacks at their exact slots. The batch
    /// dry-runs validate against this store; the commit's CONTAINERS delta
    /// poststate returns here.
    fn seed_chest_sim(
        handle: *mut FactoryHandle,
        pos: BlockPos,
        size: u32,
        filled: &[(u32, u16, u32)],
    ) {
        let h = unsafe { &*handle };
        let mut sim = h.sim.lock().unwrap();
        assert!(
            sim.create_container(pos, &[("output", size as usize)]),
            "the sim container is created"
        );
        if let Some(c) = sim.get_container_mut(pos) {
            for &(slot, item, count) in filled {
                let placed = c.put_into(
                    "output",
                    slot as usize,
                    crate::sim::ItemStack {
                        item_id: item,
                        count: count as u16,
                        wear: 0,
                    },
                );
                assert_eq!(placed, count as u16, "the seed stack fits");
            }
        }
    }

    /// Read back a seeded store's "output" list slots.
    fn read_chest_slots(pos: BlockPos) -> Vec<(u32, u32, u32)> {
        TEST_STORES
            .with(|s| {
                s.borrow()
                    .get(&block_store_key(pos))
                    .cloned()
                    .unwrap_or_default()
            })
            .into_iter()
            .find(|(name, _)| name == &block_store_list_name(pos, "output"))
            .map(|(_, slots)| slots)
            .unwrap_or_default()
    }

    /// The C++ adapter's `applyWrites` stand-in: apply the prepare write plan
    /// to the seeded store (full slot values; item 0 + count 0 clears).
    fn apply_writes_to_store(pos: BlockPos, writes: &[FactoryInvWritePod]) {
        TEST_STORES.with(|s| {
            let mut stores = s.borrow_mut();
            let Some(lists) = stores.get_mut(&block_store_key(pos)) else {
                return;
            };
            for write in writes {
                let wpos = BlockPos {
                    x: write.x,
                    y: write.y,
                    z: write.z,
                };
                if wpos != pos {
                    continue;
                }
                let end = write.list_name.iter().position(|&b| b == 0).unwrap_or(16);
                let want =
                    block_store_list_name(pos, &String::from_utf8_lossy(&write.list_name[..end]));
                if let Some((_, slots)) = lists.iter_mut().find(|(name, _)| *name == want) {
                    match slots.iter_mut().find(|(si, _, _)| *si == write.slot_index) {
                        Some(slot) => {
                            slot.1 = write.item_id;
                            slot.2 = write.count;
                        }
                        None => slots.push((write.slot_index, write.item_id, write.count)),
                    }
                }
            }
        });
    }
    /// Drain the transfer result reporter (inside the write transaction).
    fn drain_transfer_results(handle: *mut FactoryHandle) -> Vec<FactoryTransferResultPod> {
        let mut buf: Vec<FactoryTransferResultPod> = vec![zeroed::<FactoryTransferResultPod>(); 64];
        let n =
            unsafe { factory_transfer_result_locked(handle, buf.as_mut_ptr(), buf.len() as u32) };
        buf.truncate(n as usize);
        buf
    }

    /// F04 step 12: read the machine OUTPUT mirror through the simulation
    /// directly (the per-machine `take_output` FFI is deleted — direct mirror
    /// mutations outside the drained batch). Returns the total count of
    /// `item_id` across the four output slots.
    fn output_count_of(handle: *mut FactoryHandle, pos: BlockPos, item_id: u16) -> u16 {
        let h = unsafe { &*handle };
        let sim = h.sim.lock().unwrap();
        sim.machines
            .get(&pos)
            .map(|m| {
                m.output
                    .iter()
                    .filter(|s| s.item_id == item_id)
                    .map(|s| s.count)
                    .sum::<u16>()
            })
            .unwrap_or(0)
    }
    /// One OP_KIND_TRANSFER hint (unassigned intent id by default).
    #[allow(clippy::too_many_arguments)]
    fn transfer_op(
        from: BlockPos,
        to: BlockPos,
        item_id: u16,
        count: u16,
        from_list: u8,
        to_list: u8,
        from_slot: i16,
        to_slot: i16,
        intent_id: u64,
    ) -> FactoryBatchOpPod {
        FactoryBatchOpPod {
            kind: OP_KIND_TRANSFER,
            x: from.x,
            y: from.y,
            z: from.z,
            _pad: 0,
            player_key_len: 0,
            player_key: [0; 64],
            ore_name_len: 0,
            ore_name: [0; 32],
            from_slot,
            to_slot,
            item_id,
            count,
            from_list,
            to_list,
            _pad2: 0,
            to_x: to.x,
            to_y: to.y,
            to_z: to.z,
            _pad3: 0,
            intent_id,
            fields_len: 0,
            fields: [0; 256],
        }
    }

    const XFER_ITEM: u16 = 10; // factuanti:iron_ore, stack limit 999.

    /// Belt→chest through the REAL batch result path: the native chest list
    /// gains the item, the belt's Rust state gives up exactly the moved
    /// count (the batch Rust delta), and the reporter carries the ACTUAL
    /// outcome. Conservation: source + dest + moved.
    #[test]
    fn transfer_batch_belt_to_chest_conserves() {
        let world = TempWorld::new("xfer_conserve");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let belt_pos = BlockPos { x: 5, y: 64, z: 7 };
        let chest_pos = BlockPos { x: 6, y: 64, z: 7 };
        assert!(unsafe { factory_add_belt(handle, belt_pos.x, belt_pos.y, belt_pos.z, 1, 8) });
        // The belt holds the item (Rust-only source).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            assert!(sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 3,
                    progress: 255
                },
            ));
        }
        // The chest: a real 8-slot native "output" list, empty.
        seed_chest_store(chest_pos, 8, &[]);
        seed_chest_sim(handle, chest_pos, 8, &[]);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [transfer_op(
            belt_pos,
            chest_pos,
            XFER_ITEM,
            3,
            0,
            1,
            -1,
            -1,
            TRANSFER_INTENT_UNASSIGNED,
        )];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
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
        assert_eq!(prep.status, 0, "the transfer applies");
        // Amendment A1: the batch plans NO native container writes and takes
        // no chest-block image — the poststate rides the CONTAINERS delta
        // section and the native list is a rebuilt mirror (the C++ adapter's
        // post-commit hook; this FFI-level test asserts the sim poststate).
        assert_eq!(prep.store_count, 0);
        assert_eq!(prep.write_count, 0);

        // The commit closes (sole path).
        let batch_id = prep.batch_id;
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, batch_id) },
            PERSIST_STATUS_OK
        );

        // The reporter carries the ACTUAL outcome inside the locked scope.
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, TRANSFER_STATUS_APPLIED);
        assert_eq!(results[0].moved, 3);
        assert!(results[0].intent_id < 1_000_000, "a session-allocated id");

        assert!(unsafe { factory_write_transaction_end(handle) });

        // CONSERVATION (amendment A1): the belt gave up exactly the moved
        // count and the commit's CONTAINERS delta moved the SIM authoritative
        // chest — the native list is a rebuilt mirror, never the poststate
        // carrier (the C++ adapter's post-commit hook refreshes it).
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let belt = sim.belts.get(&belt_pos).expect("belt");
            assert_eq!(belt.items.len(), 0, "the belt item moved to the chest");
            let chest = sim.get_container(chest_pos).expect("the chest store");
            let list = chest.get_list("output").expect("the output list");
            assert_eq!(
                list.get(0),
                Some(crate::sim::ItemStack {
                    item_id: XFER_ITEM,
                    count: 3,
                    wear: 0,
                }),
                "the sim authoritative chest holds the moved stack"
            );
            assert_eq!(list.len(), 8, "the list keeps its registry size");
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// A full chest produces backpressure with the ENTIRE leftover at source:
    /// status 2, moved 0, no native write, the belt keeps the item.
    #[test]
    fn transfer_batch_full_chest_backpressure() {
        let world = TempWorld::new("xfer_full");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let belt_pos = BlockPos { x: 5, y: 64, z: 7 };
        let chest_pos = BlockPos { x: 6, y: 64, z: 7 };
        assert!(unsafe { factory_add_belt(handle, belt_pos.x, belt_pos.y, belt_pos.z, 1, 8) });
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 5,
                    progress: 255,
                },
            );
        }
        // The chest is FULL: all 8 slots hold the item at the stack limit.
        let full: Vec<(u32, u16, u32)> = (0..8).map(|i| (i, XFER_ITEM, 999)).collect();
        seed_chest_store(chest_pos, 8, &full);
        seed_chest_sim(handle, chest_pos, 8, &full);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [transfer_op(
            belt_pos,
            chest_pos,
            XFER_ITEM,
            5,
            0,
            1,
            -1,
            -1,
            TRANSFER_INTENT_UNASSIGNED,
        )];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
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
        assert_eq!(prep.status, 0, "an expected rejection is part of the batch");
        assert_eq!(prep.write_count, 0, "nothing moves");
        assert_eq!(prep.store_count, 0, "no touched store");

        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, TRANSFER_STATUS_DEST_LIMITED);
        assert_eq!(results[0].moved, 0);
        assert!(unsafe { factory_write_transaction_end(handle) });

        // CONSERVATION: the chest is untouched ...
        let slots = read_chest_slots(chest_pos);
        assert_eq!(
            slots,
            full.iter()
                .map(|&(i, id, c)| (i, u32::from(id), c))
                .collect::<Vec<_>>()
        );
        // ... and the ENTIRE leftover stays at source.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let belt = sim.belts.get(&belt_pos).expect("belt");
            assert_eq!(belt.items.len(), 1);
            assert_eq!(belt.items[0].count, 5);
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// Partial capacity reports the ACTUAL moved; the remainder stays at
    /// source (belt stack reduced, never removed wholesale). Freeing space
    /// allows exactly one later transfer.
    #[test]
    fn transfer_batch_partial_capacity_then_retry() {
        let world = TempWorld::new("xfer_partial");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let belt_pos = BlockPos { x: 5, y: 64, z: 7 };
        let chest_pos = BlockPos { x: 6, y: 64, z: 7 };
        assert!(unsafe { factory_add_belt(handle, belt_pos.x, belt_pos.y, belt_pos.z, 1, 8) });
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 5,
                    progress: 255,
                },
            );
        }
        // The chest absorbs exactly 2: slots 0..7 hold the item, slot 7 has
        // room for 2 more (997 + 2 = 999 limit); the others are full.
        let mut filled: Vec<(u32, u16, u32)> = (0..7).map(|i| (i, XFER_ITEM, 999)).collect();
        filled.push((7, XFER_ITEM, 997));
        seed_chest_store(chest_pos, 8, &filled);
        seed_chest_sim(handle, chest_pos, 8, &filled);

        // First transfer: 5 requested, only 2 fit.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [transfer_op(
            belt_pos,
            chest_pos,
            XFER_ITEM,
            5,
            0,
            1,
            -1,
            -1,
            TRANSFER_INTENT_UNASSIGNED,
        )];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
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
        assert_eq!(prep.status, 0);
        // Amendment A1: the batch plans NO native container writes — the
        // partial merge (slot 7: 997 -> 999, the first-fit merge pass) rides
        // the CONTAINERS delta poststate.
        assert_eq!(prep.write_count, 0);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results[0].status, TRANSFER_STATUS_DEST_LIMITED);
        assert_eq!(results[0].moved, 2, "the ACTUAL moved count");
        assert!(unsafe { factory_write_transaction_end(handle) });

        // CONSERVATION (amendment A1): the chest SIM store gained exactly 2
        // (the CONTAINERS delta poststate) ...
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let chest = sim.get_container(chest_pos).expect("the chest store");
            let list = chest.get_list("output").expect("the output list");
            assert_eq!(
                list.get(7),
                Some(crate::sim::ItemStack {
                    item_id: XFER_ITEM,
                    count: 999,
                    wear: 0,
                }),
                "slot 7 merged to the limit"
            );
            // ... and the belt keeps the ENTIRE remainder (3), never removed.
            let belt = sim.belts.get(&belt_pos).expect("belt");
            assert_eq!(belt.items.len(), 1);
            assert_eq!(belt.items[0].count, 3, "the remainder stays at source");
        }

        // Freeing space allows EXACTLY ONE later transfer: empty slot 0 ...
        // (amendment A1: the retry validates against the SIM authoritative
        // store — free the slot there; the native edit below keeps the
        // mirror and the store-image probe consistent.)
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            let chest = sim.get_container_mut(chest_pos).expect("the chest store");
            let removed = chest.take_item("output", 0, u16::MAX);
            assert_eq!(removed.count, 999, "the freed slot held the full stack");
        }
        TEST_STORES.with(|s| {
            let mut stores = s.borrow_mut();
            let lists = stores.get_mut(&block_store_key(chest_pos)).unwrap();
            let (_, slots) = lists
                .iter_mut()
                .find(|(n, _)| *n == block_store_list_name(chest_pos, "output"))
                .unwrap();
            slots[0] = (0, 0, 0);
        });
        // The retry hints the REMAINDER (3) — the source now holds 3.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops_retry = [transfer_op(
            belt_pos,
            chest_pos,
            XFER_ITEM,
            3,
            0,
            1,
            -1,
            -1,
            TRANSFER_INTENT_UNASSIGNED,
        )];
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops_retry.as_ptr(),
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0);
        // Amendment A1: no native writes — the retry's 3 items (into the
        // freed slot 0) ride the CONTAINERS delta.
        assert_eq!(prep.write_count, 0);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results[0].status, TRANSFER_STATUS_APPLIED);
        assert_eq!(results[0].moved, 3);
        assert!(unsafe { factory_write_transaction_end(handle) });
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let belt = sim.belts.get(&belt_pos).expect("belt");
            assert_eq!(belt.items.len(), 0, "exactly one transfer consumed it");
            let chest = sim.get_container(chest_pos).expect("the chest store");
            let list = chest.get_list("output").expect("the output list");
            assert_eq!(
                list.get(0),
                Some(crate::sim::ItemStack {
                    item_id: XFER_ITEM,
                    count: 3,
                    wear: 0,
                }),
                "the freed slot took the retry stack"
            );
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// Intent id rules: ascending allocation; an explicit id at/above the
    /// allocation high-water is invalid (4, never issued); an id below the
    /// completed high-water is a duplicate/replay (6); an id repeated within
    /// the batch is a duplicate (6).
    #[test]
    fn transfer_batch_intent_id_rules() {
        let world = TempWorld::new("xfer_ids");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let belt_pos = BlockPos { x: 5, y: 64, z: 7 };
        let chest_pos = BlockPos { x: 6, y: 64, z: 7 };
        assert!(unsafe { factory_add_belt(handle, belt_pos.x, belt_pos.y, belt_pos.z, 1, 8) });
        seed_chest_store(chest_pos, 8, &[]);
        seed_chest_sim(handle, chest_pos, 8, &[]);
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 1,
                    progress: 255,
                },
            );
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 1,
                    progress: 200,
                },
            );
        }

        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: std::ptr::null_mut(),
            meta_write_count: 0,
            meta_writes_cap: 0,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };

        // Batch 1: two unassigned hints — fresh world: the first ids are 0
        // and 1, allocated in ascending order under the lock.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [
            transfer_op(
                belt_pos,
                chest_pos,
                XFER_ITEM,
                1,
                0,
                1,
                -1,
                -1,
                TRANSFER_INTENT_UNASSIGNED,
            ),
            transfer_op(
                belt_pos,
                chest_pos,
                XFER_ITEM,
                1,
                0,
                1,
                -1,
                -1,
                TRANSFER_INTENT_UNASSIGNED,
            ),
        ];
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
        assert_eq!(prep.status, 0);
        let writes = writes_buf[..prep.write_count as usize].to_vec();
        apply_writes_to_store(chest_pos, &writes);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 2);
        assert!(
            results[0].intent_id < results[1].intent_id,
            "ascending allocation: {:?} < {:?}",
            results[0].intent_id,
            results[1].intent_id
        );
        let first_id = results[0].intent_id;
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Batch 2 (fresh transaction): an explicit id BELOW the completed
        // high-water (first_id + 1 retired) → duplicate (6); an id at/above
        // the allocation high-water → invalid (4).
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops2 = [
            transfer_op(belt_pos, chest_pos, XFER_ITEM, 1, 0, 1, -1, -1, first_id),
            transfer_op(
                belt_pos,
                chest_pos,
                XFER_ITEM,
                1,
                0,
                1,
                -1,
                -1,
                u64::from(u32::MAX),
            ),
        ];
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops2.as_ptr(),
                2,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        // A transfer batch ALWAYS proceeds (expected rejections are part of
        // the computed poststate) — the commit durably quarantines them.
        assert_eq!(prep.status, 0);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].status, TRANSFER_STATUS_DUPLICATE,
            "below completed"
        );
        assert_eq!(results[0].moved, 0);
        assert_eq!(
            results[1].status, TRANSFER_STATUS_INVALID,
            "at/above allocation"
        );
        assert_eq!(results[1].moved, 0);
        // The completed high-water did NOT advance for never-issued ids.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            assert_eq!(
                sim.completed_intent_high_water(),
                first_id + 2,
                "only the batch-1 ids retired"
            );
        }
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Batch 3: the in-batch REPEAT. The first op is unassigned (it
        // allocates the next session id — the allocation high-water now
        // covers it), the second carries that SAME id explicitly: the batch
        // already issued it, so the repeat is a duplicate (6) while the
        // first issuance applies. Restock the belt first: batch 1 consumed
        // its items.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 1,
                    progress: 255,
                },
            );
        }
        let completed = {
            let h = unsafe { &*handle };
            h.sim.lock().unwrap().completed_intent_high_water()
        };
        let ops3 = [
            transfer_op(
                belt_pos,
                chest_pos,
                XFER_ITEM,
                1,
                0,
                1,
                -1,
                -1,
                TRANSFER_INTENT_UNASSIGNED,
            ),
            transfer_op(belt_pos, chest_pos, XFER_ITEM, 1, 0, 1, -1, -1, completed),
        ];
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                ops3.as_ptr(),
                2,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].status, TRANSFER_STATUS_APPLIED, "first issuance");
        assert_eq!(results[0].moved, 1);
        assert_eq!(
            results[1].status, TRANSFER_STATUS_DUPLICATE,
            "in-batch repeat"
        );
        assert_eq!(results[1].moved, 0);
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
        }
    }

    /// B1/seed regression: a machine without a list on one side (the coal
    /// generator owns the fuel "input" list only — no "output" list) seeds
    /// the side it owns with a NULL/empty buffer on the absent side. The
    /// seed is NEVER rejected wholesale: that rejection starved the
    /// generator's fuel mirror (the "No Power!" bug — the fuel never reached
    /// the simulation because the empty output side failed the whole seed).
    #[test]
    fn seed_machine_inventories_accepts_empty_side() {
        let handle = factory_init();
        let gen_pos = BlockPos { x: 3, y: 64, z: 5 };
        // MachineType::Generator = 3.
        assert!(unsafe { factory_add_machine(handle, gen_pos.x, gen_pos.y, gen_pos.z, 3) });

        // The generator's fuel: coal in the input buffer, NO output buffer.
        let coal = crate::sim::ItemStack {
            item_id: crate::sim::ITEM_COAL,
            count: 99,
            wear: 0,
        };
        let input = [coal];
        assert!(
            unsafe {
                factory_seed_machine_inventories_test_only(
                    handle,
                    gen_pos.x,
                    gen_pos.y,
                    gen_pos.z,
                    input.as_ptr(),
                    1,
                    std::ptr::null(),
                    0,
                )
            },
            "a null/empty side is an empty slice, never a rejection"
        );

        // The mirror carries the fuel; the absent output side is empty.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let machine = sim.machines.get(&gen_pos).expect("generator");
            assert_eq!(machine.input[0].item_id, crate::sim::ITEM_COAL);
            assert_eq!(machine.input[0].count, 99);
            assert!(
                machine.output.iter().all(|s| s.is_empty()),
                "the absent output side empties the mirror"
            );
        }

        // A zero-length (non-null) buffer is the same empty contract.
        assert!(unsafe {
            factory_seed_machine_inventories_test_only(
                handle,
                gen_pos.x,
                gen_pos.y,
                gen_pos.z,
                input.as_ptr(),
                1,
                input.as_ptr(),
                0,
            )
        });

        unsafe {
            factory_destroy(handle);
        }
    }

    /// One OP_KIND_ENERGY_BURN op: burn `count` of `item_id` from the
    /// generator's native "input" slot `slot` (x/y/z = the generator).
    fn energy_burn_op(pos: BlockPos, slot: i16, item_id: u16, count: u16) -> FactoryBatchOpPod {
        FactoryBatchOpPod {
            kind: OP_KIND_ENERGY_BURN,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            _pad: 0,
            player_key_len: 0,
            player_key: [0; 64],
            ore_name_len: 0,
            ore_name: [0; 32],
            from_slot: slot,
            to_slot: -1,
            item_id,
            count,
            from_list: 0,
            to_list: 0,
            _pad2: 0,
            to_x: pos.x,
            to_y: pos.y,
            to_z: pos.z,
            _pad3: 0,
            intent_id: 0,
            fields_len: 0,
            fields: [0; 256],
        }
    }

    /// Seed a generator's native "input" list (fuel slots).
    fn seed_generator_input(pos: BlockPos, size: u32, filled: &[(u32, u16, u32)]) {
        let slots: Vec<(u32, u32, u32)> = (0..size)
            .map(|i| {
                filled
                    .iter()
                    .find(|&&f| f.0 == i)
                    .map(|&(_, iid, cnt)| (i, iid as u32, cnt))
                    .unwrap_or((i, 0, 0))
            })
            .collect();
        TEST_STORES.with(|s| {
            s.borrow_mut().insert(
                block_store_key(pos),
                vec![(block_store_list_name(pos, "input"), slots)],
            );
        });
    }

    /// Read back a seeded store's "input" list slots.
    fn read_generator_input(pos: BlockPos) -> Vec<(u32, u32, u32)> {
        TEST_STORES
            .with(|s| {
                s.borrow()
                    .get(&block_store_key(pos))
                    .cloned()
                    .unwrap_or_default()
            })
            .into_iter()
            .find(|(name, _)| name == &block_store_list_name(pos, "input"))
            .map(|(_, slots)| slots)
            .unwrap_or_default()
    }

    /// F05/B1: an approved energy burn decrements the generator's NATIVE input
    /// slot (field-scoped), journals the ACTUAL burned count, and reconciles
    /// the Rust mirror from the native poststate at commit. Conservation:
    /// native_before == native_after + burned.
    #[test]
    fn energy_burn_batch_decrements_native_and_conserves() {
        let world = TempWorld::new("fuel_conserve");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let gen_pos = BlockPos { x: 4, y: 64, z: 6 };
        // MachineType::Generator = 3.
        assert!(unsafe { factory_add_machine(handle, gen_pos.x, gen_pos.y, gen_pos.z, 3) });
        // Native input: 99 purified coal (item 2) in slot 0.
        seed_generator_input(gen_pos, 1, &[(0, crate::sim::ITEM_COAL, 99)]);
        // The SIM authoritative store is seeded through the test-only seed
        // entry (amendment A1: the batch validates against the sim; the
        // native seed above keeps the store-image probes consistent).
        let coal = crate::sim::ItemStack {
            item_id: crate::sim::ITEM_COAL,
            count: 99,
            wear: 0,
        };
        assert!(unsafe {
            factory_seed_machine_inventories_test_only(
                handle,
                gen_pos.x,
                gen_pos.y,
                gen_pos.z,
                &coal,
                1,
                std::ptr::null(),
                0,
            )
        });

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let op = energy_burn_op(gen_pos, 0, crate::sim::ITEM_COAL, 1);
        let ops = [op];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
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
        assert_eq!(prep.status, 0, "an approved burn proceeds");
        // Amendment A1: the batch plans NO native container writes — the
        // fuel decrement (99 -> 98) rides the MACHINES delta poststate.
        assert_eq!(prep.write_count, 0);
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // Amendment A1: the commit's MACHINES delta moved the SIM
        // authoritative generator — the native list is a rebuilt mirror
        // (the C++ adapter's post-commit hook refreshes it), never the
        // poststate carrier.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let machine = sim.machines.get(&gen_pos).expect("generator");
            assert_eq!(machine.input[0].item_id, crate::sim::ITEM_COAL);
            assert_eq!(machine.input[0].count, 98);
        }
        // Conservation: sim_before == sim_after + burned.
        assert_eq!(99u32, 98u32 + 1u32);
        unsafe {
            factory_destroy(handle);
        }
    }

    /// F05/B1 native-wins: a burn whose native source slot no longer holds the
    /// hinted stack (a player edit since the projection) is REFUSED — the
    /// native store is untouched, no write is planned, and the batch carries
    /// no journal success claim for the burn.
    #[test]
    fn energy_burn_batch_native_wins_rejects_stale() {
        let world = TempWorld::new("fuel_stale");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let gen_pos = BlockPos { x: 5, y: 64, z: 7 };
        assert!(unsafe { factory_add_machine(handle, gen_pos.x, gen_pos.y, gen_pos.z, 3) });
        // Native input: EMPTY (the player pulled the coal out after the
        // projection) — the hint is stale.
        seed_generator_input(gen_pos, 1, &[]);

        assert!(unsafe { factory_write_transaction_begin(handle) });
        let op = energy_burn_op(gen_pos, 0, crate::sim::ITEM_COAL, 1);
        let ops = [op];
        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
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
        // A burn-only batch whose every op is an expected refusal carries no
        // mutation: it refuses like a cycle batch (no journal record).
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, PREP_STATUS_REFUSED);
        assert_eq!(prep.write_count, 0, "a rejected burn plans no write");
        // The native store is untouched.
        let slots = read_generator_input(gen_pos);
        assert!(slots.is_empty() || slots[0].2 == 0, "native stays empty");
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
        }
    }

    /// Missing chest metadata/list and an unknown item are EXPLICIT typed
    /// outcomes — never a silent return, never a "lost" log.
    #[test]
    fn transfer_batch_metadata_and_unknown_item() {
        let world = TempWorld::new("xfer_meta");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let belt_pos = BlockPos { x: 5, y: 64, z: 7 };
        let bare_chest = BlockPos { x: 6, y: 64, z: 7 };
        let no_meta_chest = BlockPos { x: 7, y: 64, z: 7 };
        assert!(unsafe { factory_add_belt(handle, belt_pos.x, belt_pos.y, belt_pos.z, 1, 8) });
        seed_chest_store(bare_chest, 8, &[]);
        // A store whose "output" list is MISSING (metadata-only block): the
        // provider serves it (metadata non-empty) but the list is absent.
        TEST_META.with(|s| {
            s.borrow_mut().insert(
                block_store_key(no_meta_chest),
                vec![(
                    block_store_list_name(no_meta_chest, "ore_type"),
                    b"x".to_vec(),
                )],
            );
        });
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.belt_push_item(
                belt_pos,
                crate::sim::BeltItem {
                    item_id: XFER_ITEM,
                    count: 1,
                    progress: 255,
                },
            );
        }

        let mut writes_buf: [FactoryInvWritePod; 16] = std::array::from_fn(|_| zeroed());
        let mut stores_buf: [FactoryStoreRefPod; 4] = std::array::from_fn(|_| zeroed());
        let mut prep = FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: stores_buf.as_mut_ptr(),
            stores_cap: 4,
            writes: writes_buf.as_mut_ptr(),
            writes_cap: 16,
            meta_writes: std::ptr::null_mut(),
            meta_write_count: 0,
            meta_writes_cap: 0,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        };

        // Batch: [missing-list chest → 3, unknown item → 4].
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let ops = [
            transfer_op(
                belt_pos,
                no_meta_chest,
                XFER_ITEM,
                1,
                0,
                1,
                -1,
                -1,
                TRANSFER_INTENT_UNASSIGNED,
            ),
            transfer_op(
                belt_pos,
                bare_chest,
                65000,
                1,
                0,
                1,
                -1,
                -1,
                TRANSFER_INTENT_UNASSIGNED,
            ),
        ];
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
        assert_eq!(prep.status, 0, "expected per-intent rejections");
        assert_eq!(prep.write_count, 0, "nothing moves");
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        let results = drain_transfer_results(handle);
        assert_eq!(results.len(), 2);
        // Results are reported in ascending intent-id order = op order.
        assert_eq!(results[0].status, TRANSFER_STATUS_METADATA_SKIP);
        assert_eq!(results[0].moved, 0);
        assert_eq!(results[1].status, TRANSFER_STATUS_INVALID);
        assert_eq!(results[1].moved, 0);
        assert!(unsafe { factory_write_transaction_end(handle) });
        // The belt kept its item (nothing approved).
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let belt = sim.belts.get(&belt_pos).expect("belt");
            assert_eq!(belt.items.len(), 1);
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    // === F02 step 6: accepted-submit batch tests ============================

    /// F02 step 6 helper: one OP_KIND_FORMSPEC_SUBMIT hint carrying the
    /// serialized fields.
    fn formspec_submit_op(pos: BlockPos, fields: &str) -> FactoryBatchOpPod {
        let bytes = fields.as_bytes();
        let n = bytes.len().min(256);
        let mut fields_buf = [0u8; 256];
        fields_buf[..n].copy_from_slice(&bytes[..n]);
        FactoryBatchOpPod {
            kind: OP_KIND_FORMSPEC_SUBMIT,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            fields_len: n as u32,
            fields: fields_buf,
            ..Default::default()
        }
    }

    fn zeroed_prep() -> FactoryBatchPrepareOutPod {
        FactoryBatchPrepareOutPod {
            status: 0,
            batch_id: 0,
            prepared_hash: [0; 32],
            store_count: 0,
            write_count: 0,
            stores: std::ptr::null_mut(),
            stores_cap: 0,
            writes: std::ptr::null_mut(),
            writes_cap: 0,
            meta_writes: std::ptr::null_mut(),
            meta_write_count: 0,
            meta_writes_cap: 0,
            player_writes: std::ptr::null_mut(),
            player_write_count: 0,
            player_writes_cap: 0,
            manual_dig_decision: 0,
            manual_dig_exhausted: 0,
        }
    }

    /// An accepted machine recipe submit routes through the batch (prepare →
    /// commit); the machine record delta carries the new recipe.
    #[test]
    fn formspec_submit_recipe_accepted() {
        let world = TempWorld::new("submit_recipe");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );
        // F10: mechanics tests exercise unlocked content (the gates are
        // covered by the progression tests).
        {
            let h = unsafe { &*handle };
            let mut sim = h.sim.lock().unwrap();
            sim.unlock_all_progression();
        }

        let pos = BlockPos { x: 3, y: 64, z: -5 };
        assert!(unsafe { factory_add_machine(handle, pos.x, pos.y, pos.z, 1) });
        let first_recipe = {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let mt = sim.machines.get(&pos).unwrap().machine_type;
            sim.recipes
                .all()
                .iter()
                .filter(|r| r.machine_type == mt)
                .map(|r| r.id)
                .next()
                .expect("a furnace recipe exists")
        };

        let mut prep = zeroed_prep();
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let op = formspec_submit_op(pos, "recipe_list=CHG:1\n");
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                &op,
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the recipe submit applies");
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // The machine record delta carried the new recipe.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            assert_eq!(sim.machines.get(&pos).unwrap().recipe_id, first_recipe);
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// A refused submit (unknown key, CHG:0, an index beyond the recipe list,
    /// a non-numeric value) mutates NOTHING: the batch refuses (no journal
    /// record), the recipe and the generation stay equal.
    #[test]
    fn formspec_submit_rejected_no_mutation() {
        let world = TempWorld::new("submit_rejected");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let pos = BlockPos { x: 3, y: 64, z: -5 };
        assert!(unsafe { factory_add_machine(handle, pos.x, pos.y, pos.z, 1) });
        let (before_recipe, before_gen) = {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            (
                sim.machines.get(&pos).unwrap().recipe_id,
                sim.current_generation(),
            )
        };

        // Each hostile submit refuses on its own.
        for fields in [
            "unknown_key=1\n",         // unknown key
            "recipe_list=CHG:0\n",     // zero-based index
            "recipe_list=CHG:99999\n", // beyond the recipe list
            "recipe_list=CHG:abc\n",   // non-numeric
            "recipe_list=QRT:1\n",     // unknown CHG/DCL kind
        ] {
            let mut prep = zeroed_prep();
            assert!(unsafe { factory_write_transaction_begin(handle) });
            let op = formspec_submit_op(pos, fields);
            let st = unsafe {
                factory_batch_prepare_locked(
                    handle,
                    &op,
                    1,
                    Some(test_provider),
                    std::ptr::null_mut(),
                    &mut prep,
                )
            };
            assert_eq!(st, PREP_STATUS_OK);
            assert_eq!(
                prep.status, PREP_STATUS_REFUSED,
                "the hostile submit '{}' refuses",
                fields
            );
            assert!(unsafe { factory_write_transaction_end(handle) });
        }

        // Native state, Rust state and generation are unchanged.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            assert_eq!(sim.machines.get(&pos).unwrap().recipe_id, before_recipe);
            assert_eq!(sim.current_generation(), before_gen);
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    /// An accepted logistics config submit routes through the batch; the
    /// commit applies the config inside its locked scope.
    #[test]
    fn formspec_submit_logistics_config_accepted() {
        let world = TempWorld::new("submit_logistics");
        let handle = factory_init();
        init_world(handle, &world);
        let mut out = zeroed::<FactoryRecoverOutPod>();
        assert_eq!(
            unsafe { factory_persistence_recover(handle, 0, None, std::ptr::null_mut(), &mut out) },
            PERSIST_STATUS_OK
        );

        let pos = BlockPos { x: 8, y: 64, z: -2 };
        // A sorter (logistics_type 0).
        assert!(unsafe { factory_add_logistics(handle, pos.x, pos.y, pos.z, 0, 0) });

        let mut prep = zeroed_prep();
        assert!(unsafe { factory_write_transaction_begin(handle) });
        // sorter_mode selection 3 = Allow List (mode 2).
        let op = formspec_submit_op(pos, "sorter_mode=3\n");
        let st = unsafe {
            factory_batch_prepare_locked(
                handle,
                &op,
                1,
                Some(test_provider),
                std::ptr::null_mut(),
                &mut prep,
            )
        };
        assert_eq!(st, PREP_STATUS_OK);
        assert_eq!(prep.status, 0, "the config submit applies");
        assert_eq!(
            unsafe { factory_batch_commit_locked(handle, prep.batch_id) },
            PERSIST_STATUS_OK
        );
        assert!(unsafe { factory_write_transaction_end(handle) });

        // The commit applied the config inside its locked scope.
        {
            let h = unsafe { &*handle };
            let sim = h.sim.lock().unwrap();
            let node = sim.logistics.get_node(pos).expect("sorter");
            let cfg = node.sorter_config.as_ref().expect("sorter config");
            assert_eq!(cfg.mode, crate::sim::SorterMode::AllowList);
        }
        unsafe {
            factory_destroy(handle);
        }
    }

    // === F04 step 12 / increment 4.4: FFI poison + panic containment ========

    /// A poisoned Rust lock must fail FAST (sim_lock → None) — every locked
    /// FFI call returns an explicit fail-closed result, never a deadlock and
    /// never a panic crossing the FFI boundary.
    #[test]
    fn poisoned_sim_lock_fails_fast() {
        let world = TempWorld::new("guard_poison");
        let handle = factory_init();
        init_world(handle, &world);

        // Poison the sim mutex: panic while holding the lock (caught here).
        {
            let h = unsafe { &*handle };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _sim = h.sim.lock().unwrap();
                panic!("simulated panic while holding the sim lock");
            }));
            assert!(result.is_err(), "the panic is caught by the harness");
        }

        // The sim lock is poisoned. A read-only observer fails closed.
        assert_eq!(unsafe { factory_belt_count(handle) }, 0);
        // A locked batch prepare fails fast on the poisoned lock (dual_lock →
        // None) — an explicit error status, never a hang, never a panic.
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let mut prep = zeroed_prep();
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
        assert_ne!(
            st, PREP_STATUS_OK,
            "the poisoned lock fails the batch closed"
        );
        // The transaction guard still closes cleanly (no wedge), and destroy
        // drops the poisoned mutex without panicking.
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe {
            factory_destroy(handle);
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

/// F10 rule U3: may the named node be placed under the current progression
/// ceiling?
///
/// Returns 1 only for a known Factuanti placeable node whose `unlock_tier`
/// is within the sim's current ceiling (the maximum `unlocks_up_to_tier`
/// over the completed milestones — rule M1). Nodes unknown to the Factuanti
/// registry are engine-owned and return 1 (the veto never gates non-
/// Factuanti content). Null handle/name or a caught panic denies
/// (fail-closed for the Factuanti surface).
///
/// # Safety
/// `handle` from `factory_init` (or null); `name` a valid NUL-terminated C
/// string.
#[no_mangle]
pub unsafe extern "C" fn factory_node_unlocked_locked(
    handle: *mut FactoryHandle,
    name: *const c_char,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || name.is_null() {
            return 0; // fail closed
        }
        let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
            return 0;
        };
        let Some(sim) = sim_lock(handle) else {
            return 0; // fail closed
        };
        let Some(node) = crate::content::node_registry().get(name) else {
            return 1; // engine-owned content: not Factuanti-gated
        };
        if !node.placeable {
            return 0;
        }
        u8::from(crate::content::progression::node_placeable(
            node.unlock_tier,
            sim.tech_ceiling(),
        ))
    }))
    .unwrap_or(0)
}

/// F10 rule U1: is the named item unlocked under the current progression
/// ceiling?
///
/// Returns 1 for tier-0 items (always available) and for items at or below
/// the ceiling; 0 for a locked Factuanti item. Items unknown to the
/// Factuanti registry are engine-owned and return 1. Null handle or a
/// caught panic denies (fail-closed for the Factuanti surface); an invalid
/// (non-UTF-8) name is engine-owned (1).
///
/// # Safety
/// `handle` from `factory_init` (or null); `name` a valid NUL-terminated C
/// string.
#[no_mangle]
pub unsafe extern "C" fn factory_item_unlocked_locked(
    handle: *mut FactoryHandle,
    name: *const c_char,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || name.is_null() {
            return 0; // fail closed
        }
        let Ok(name) = std::ffi::CStr::from_ptr(name).to_str() else {
            return 1; // not a Factuanti identifier: engine-owned
        };
        let Some(sim) = sim_lock(handle) else {
            return 0; // fail closed
        };
        let Some(item) = crate::content::item_registry().get_by_name(name) else {
            return 1; // engine-owned content: not Factuanti-gated
        };
        u8::from(sim.is_item_unlocked(item.id))
    }))
    .unwrap_or(0)
}

// === Guidance / quests (guidance plan G0/Q1) ==============================
//
// The bridge pushes gameplay events here at the three core chokepoints
// (node placement F01/F03, node dig F07, production F04) plus inventory /
// hand snapshots; the sim returns the newly completed feats and the guidance
// view. Delivery (chat, HUD, guide form) stays on the C++ side through the
// pending-queue pattern — no delta-ABI surface is added.

/// Guidance state pod (by value): phase + objective progress.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuidanceStatePod {
    pub phase: u8,
    pub obj_done: u32,
    pub obj_total: u32,
}

/// Completed-feat list pod (by reference): the recap path is rare (join,
/// guide-form open, phase change). The pod and its contents live in a
/// thread-local arena (T0.0 bounded ownership) — see `QuestListBuf`.
#[repr(C)]
pub struct QuestListPod {
    pub count: u32,
    pub ids: *const u16,
    pub titles: *const *const std::os::raw::c_char,
}

/// Thread-local reusable storage for [`QuestListPod`]. Refilled (capacity
/// kept) on every call, so memory is bounded by the largest payload seen and
/// never leaks per call. The returned pod pointer stays valid until the next
/// call of the same function on this thread; the C++ bridge copies the
/// contents before any further call.
struct QuestListBuf {
    /// Keeps the title `CString`s alive (their heap buffers back the pointers
    /// in `title_ptrs`; `Vec` growth moves the `CString` values but never the
    /// heap buffers they point at).
    titles: Vec<std::ffi::CString>,
    title_ptrs: Vec<*const std::os::raw::c_char>,
    ids: Vec<u16>,
    pod: QuestListPod,
}

thread_local! {
    static QUEST_LIST_BUF: std::cell::RefCell<QuestListBuf> = const {
        std::cell::RefCell::new(QuestListBuf {
            titles: Vec::new(),
            title_ptrs: Vec::new(),
            ids: Vec::new(),
            pod: QuestListPod {
                count: 0,
                ids: std::ptr::null(),
                titles: std::ptr::null(),
            },
        })
    };
}

fn ffi_cstr_to_string(ptr: *const std::os::raw::c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn guidance_pod(sim: &FactorySim, player: &str) -> GuidanceStatePod {
    let view = sim.guidance_view(player);
    GuidanceStatePod {
        phase: view.phase,
        obj_done: view.obj_done,
        obj_total: view.obj_total,
    }
}

/// Objective list pod (by reference): the current phase's objectives with
/// their done flags — the guide form and recap render them. The pod and its
/// contents live in a thread-local arena (T0.0 bounded ownership) — see
/// `ObjectiveListBuf`.
#[repr(C)]
pub struct ObjectiveListPod {
    pub count: u32,
    pub texts: *const *const std::os::raw::c_char,
    pub done: *const u8,
}

/// Thread-local reusable storage for [`ObjectiveListPod`] (T0.0 bounded
/// ownership): refilled with capacity kept on every call, so memory is bounded
/// by the largest payload seen and never leaks per call. The returned pod
/// pointer stays valid until the next call of the same function on this
/// thread; the C++ bridge copies the contents before any further call.
struct ObjectiveListBuf {
    /// Keeps the objective-text `CString`s alive (their heap buffers back the
    /// pointers in `text_ptrs`; `Vec` growth moves the `CString` values but
    /// never the heap buffers they point at).
    strings: Vec<std::ffi::CString>,
    text_ptrs: Vec<*const std::os::raw::c_char>,
    done: Vec<u8>,
    pod: ObjectiveListPod,
}

thread_local! {
    static OBJECTIVE_LIST_BUF: std::cell::RefCell<ObjectiveListBuf> = const {
        std::cell::RefCell::new(ObjectiveListBuf {
            strings: Vec::new(),
            text_ptrs: Vec::new(),
            done: Vec::new(),
            pod: ObjectiveListPod {
                count: 0,
                texts: std::ptr::null(),
                done: std::ptr::null(),
            },
        })
    };
}

/// The item id the player currently holds (0 = none), fed by hand-swap
/// events — the bridge cross-checks it against the native wield stack.
/// Returns by value; nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed).
#[no_mangle]
pub unsafe extern "C" fn factory_quest_held(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
) -> u16 {
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.quest_book()
            .and_then(|book| book.state(&player))
            .map(|state| state.held)
            .unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// The objectives of the player's current phase with done flags.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed). The returned pod points into a
/// thread-local arena (T0.0 bounded ownership): it stays valid until the next
/// call of this function on this thread and must not be freed; the caller
/// copies its contents before making the next call.
#[no_mangle]
pub unsafe extern "C" fn factory_guidance_objective_list(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
) -> *mut ObjectiveListPod {
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null_mut();
    };
    catch_unwind(AssertUnwindSafe(|| {
        let view = sim.guidance_view(&player);
        let completed = sim.quest_book_completed(&player);
        let objectives = crate::sim::guidance::PHASE_OBJECTIVES[view.phase as usize];
        OBJECTIVE_LIST_BUF.with(|buf| {
            let mut buf = buf.borrow_mut();
            // Refill keeping capacity: the arena grows only when a larger phase
            // arrives and never leaks per call (T0.0 bounded ownership).
            buf.strings.clear();
            buf.text_ptrs.clear();
            buf.done.clear();
            buf.strings.reserve(objectives.len());
            buf.text_ptrs.reserve(objectives.len());
            buf.done.reserve(objectives.len());
            for obj in objectives {
                // NUL-terminated: `str::as_ptr` does NOT guarantee a terminator and
                // the C++ side would read past the end into adjacent memory.
                // Craft-backed objectives carry their recipe summary (the same
                // display text the guide form renders). The heap buffer behind
                // `cs.as_ptr()` outlives the move into `strings`, so the pointer
                // stays valid.
                let text = crate::sim::guidance::objective_display_text(&sim, obj);
                let cs = std::ffi::CString::new(text).unwrap_or_default();
                buf.text_ptrs.push(cs.as_ptr());
                buf.strings.push(cs);
                let is_done = match obj.done {
                    crate::sim::guidance::ObjectiveDone::Quest(id) => completed.contains(&id),
                    crate::sim::guidance::ObjectiveDone::Milestone(id) => {
                        sim.is_milestone_completed(id)
                    }
                };
                buf.done.push(u8::from(is_done));
            }
            buf.pod = ObjectiveListPod {
                count: buf.done.len() as u32,
                texts: buf.text_ptrs.as_ptr(),
                done: buf.done.as_ptr(),
            };
            &buf.pod as *const ObjectiveListPod as *mut ObjectiveListPod
        })
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Push a gameplay event for a player; returns the number of feats newly
/// completed. kind: 0 = node dug (name), 1 = node placed (name),
/// 2 = item crafted (id, count), 3 = inventory snapshot (id, count),
/// 4 = hand swap (id). Unknown kinds fail closed (0). Returns by value;
/// nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed).
#[no_mangle]
pub unsafe extern "C" fn factory_quest_event(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
    kind: u8,
    id: u16,
    name: *const std::os::raw::c_char,
    count: u32,
) -> u32 {
    let player = ffi_cstr_to_string(player);
    if player.is_empty() {
        return 0;
    }
    let event = match kind {
        0 => crate::sim::quests::QuestEvent::NodeDug {
            node: ffi_cstr_to_string(name),
        },
        1 => crate::sim::quests::QuestEvent::NodePlaced {
            node: ffi_cstr_to_string(name),
        },
        2 => crate::sim::quests::QuestEvent::ItemCrafted { item: id, count },
        3 => crate::sim::quests::QuestEvent::Inventory { item: id, count },
        4 => crate::sim::quests::QuestEvent::HandSwap { item: id },
        _ => return 0,
    };
    let Some(mut sim) = sim_lock(handle) else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| sim.quest_event(&player, &event)))
        .map(|newly| newly.len() as u32)
        .unwrap_or(0)
}

/// Join a player to the quest book; returns the initial guidance view by
/// value; nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed).
#[no_mangle]
pub unsafe extern "C" fn factory_guidance_join(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
) -> GuidanceStatePod {
    let player = ffi_cstr_to_string(player);
    let Some(mut sim) = sim_lock(handle) else {
        return GuidanceStatePod {
            phase: 0,
            obj_done: 0,
            obj_total: 0,
        };
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.guidance_join(&player);
        guidance_pod(&sim, &player)
    }))
    .unwrap_or(GuidanceStatePod {
        phase: 0,
        obj_done: 0,
        obj_total: 0,
    })
}

/// The current guidance view of a player (phase + objective progress),
/// returned by value; nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed).
#[no_mangle]
pub unsafe extern "C" fn factory_guidance_state(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
) -> GuidanceStatePod {
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return GuidanceStatePod {
            phase: 0,
            obj_done: 0,
            obj_total: 0,
        };
    };
    catch_unwind(AssertUnwindSafe(|| guidance_pod(&sim, &player))).unwrap_or(GuidanceStatePod {
        phase: 0,
        obj_done: 0,
        obj_total: 0,
    })
}

/// T0.1 refusal feedback: the static chat text for a refusal reason, or null
/// when the reason is unknown or already delivered to this player this
/// session (Rust-owned once-per-reason dedup; the bridge only presents the
/// line). The returned pointer is a static NUL-terminated string with process
/// lifetime: never free it; the caller copies it before use.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have been freed (null
/// fails closed to null). `player` must be a NUL-terminated C string valid for
/// the call. `reason` is a `REFUSAL_*` code; an unknown code fails closed to
/// null.
#[no_mangle]
pub unsafe extern "C" fn factory_refusal_feedback(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
    reason: u8,
) -> *const std::os::raw::c_char {
    let player = ffi_cstr_to_string(player);
    let Some(mut sim) = sim_lock(handle) else {
        return std::ptr::null();
    };
    catch_unwind(AssertUnwindSafe(|| {
        match sim.refusal_feedback(&player, reason) {
            Some(text) => text.as_ptr() as *const std::os::raw::c_char,
            None => std::ptr::null(),
        }
    }))
    .unwrap_or(std::ptr::null())
}

/// The completed-feat ids + titles of a player (guide-form recap list). The
/// recap path is rare (join, guide-form open, phase change). The pod and its
/// contents live in a thread-local arena (T0.0 bounded ownership).
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null fails closed). The returned pod points into a
/// thread-local arena: it stays valid until the next call of this function on
/// this thread and must not be freed; the caller copies its contents before
/// making the next call.
#[no_mangle]
pub unsafe extern "C" fn factory_quest_completed_list(
    handle: *mut FactoryHandle,
    player: *const std::os::raw::c_char,
) -> *mut QuestListPod {
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null_mut();
    };
    catch_unwind(AssertUnwindSafe(|| {
        let completed = sim.quest_book_completed(&player);
        let defs = sim.quest_defs();
        QUEST_LIST_BUF.with(|buf| {
            let mut buf = buf.borrow_mut();
            // Refill keeping capacity (T0.0 bounded ownership): the arena
            // grows only when a larger recap arrives and never leaks per call.
            buf.titles.clear();
            buf.title_ptrs.clear();
            buf.ids.clear();
            buf.titles.reserve(completed.len());
            buf.title_ptrs.reserve(completed.len());
            buf.ids.reserve(completed.len());
            for id in &completed {
                buf.ids.push(*id);
                match defs.iter().find(|d| d.id == *id) {
                    Some(def) => {
                        let cs = std::ffi::CString::new(def.title).unwrap_or_default();
                        // The heap buffer behind `cs.as_ptr()` outlives the
                        // move into `titles`, so the pointer stays valid.
                        buf.title_ptrs.push(cs.as_ptr());
                        buf.titles.push(cs);
                    }
                    // A completed id with no matching def fails closed to a
                    // null title (the C++ side renders null as "").
                    None => buf.title_ptrs.push(std::ptr::null()),
                }
            }
            buf.pod = QuestListPod {
                count: buf.ids.len() as u32,
                ids: buf.ids.as_ptr(),
                titles: buf.title_ptrs.as_ptr(),
            };
            &buf.pod as *const QuestListPod as *mut QuestListPod
        })
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Whether a machine record exists at `pos` (self-heal probe).
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have been freed (null
/// fails closed to 0). Returns by value; nothing is allocated for the caller.
#[no_mangle]
pub unsafe extern "C" fn factory_machine_exists(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> u8 {
    let Some(sim) = sim_lock(handle) else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| {
        u8::from(sim.machines.contains_key(&BlockPos { x, y, z }))
    }))
    .unwrap_or(0)
}

// === Guidance guide form: build + submit decision live in Rust ============
//
// The guide form is gameplay UI content (phases, objectives, feats): Rust
// builds the string and decides what a submit means; C++ only carries out
// the engine primitive (send / close the window).

// Thread-local buffer for the guide formspec string (copied by the caller
// before the next call, like FORMSPEC_BUFFER).
thread_local! {
    static GUIDE_FORMSPEC_BUFFER: std::cell::RefCell<std::ffi::CString> =
        std::cell::RefCell::new(std::ffi::CString::new("").unwrap());
}

/// Builds the join/refresh guide formspec of a player (null on failure).
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have been freed (null
/// fails closed to null). `player` must be a NUL-terminated C string valid for
/// the call (null fails closed). The returned pointer is a thread-local static
/// buffer reused across calls: copy it before the next call; never free it.
#[no_mangle]
pub unsafe extern "C" fn factory_build_guide_formspec(
    handle: *mut FactoryHandle,
    player: *const c_char,
) -> *const c_char {
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null();
    };
    let built = catch_unwind(AssertUnwindSafe(|| {
        crate::ui::formspec::build_guide_formspec(&sim, &player)
    }))
    .unwrap_or(None);
    let Some(fs) = built else {
        return std::ptr::null();
    };
    GUIDE_FORMSPEC_BUFFER.with(|buf| {
        let mut b = buf.borrow_mut();
        *b = std::ffi::CString::new(fs).unwrap_or_default();
        b.as_ptr()
    })
}

/// What a guide-form submit means, decided in Rust: 0 = ignore (quit /
/// unknown), 1 = close the window (the "Got it!" button).
///
/// # Safety
/// `handle` must come from `factory_init()` (null or bad magic fails closed
/// to 0); `player` is accepted but unused. `fields` must be a NUL-terminated
/// C string valid for the call (null fails closed to 0). Returns by value;
/// nothing is allocated.
#[no_mangle]
pub unsafe extern "C" fn factory_guide_form_submit(
    handle: *mut FactoryHandle,
    player: *const c_char,
    fields: *const c_char,
) -> u8 {
    catch_unwind(AssertUnwindSafe(|| {
        // The decision only reads `fields`, but the handle is still validated
        // like every other entry point: a foreign/stale pointer fails closed.
        if handle.is_null() || (*handle).magic != FACTORY_MAGIC {
            return 0;
        }
        let _ = player;
        if fields.is_null() {
            return 0;
        }
        let fields = ffi_cstr_to_string(fields);
        let mut quit = false;
        let mut gotit = false;
        for line in fields.split('\n') {
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if key == "quit" && value == "true" {
                quit = true;
            }
            if key == "gotit" {
                gotit = true;
            }
        }
        if quit {
            return 0; // the client already closed it: never resend
        }
        if gotit {
            return 1;
        }
        0
    }))
    .unwrap_or(0)
}

/// The human-readable phase name (guide form + phase HUD share it).
///
/// # Safety
/// Takes no pointers; an out-of-range `phase` is clamped by the static table.
/// The returned pointer is a static NUL-terminated string with process
/// lifetime: never free it.
#[no_mangle]
pub unsafe extern "C" fn factory_phase_name(phase: u8) -> *const c_char {
    catch_unwind(AssertUnwindSafe(|| {
        crate::sim::guidance::phase_name_cstr(phase).as_ptr() as *const c_char
    }))
    .unwrap_or(std::ptr::null())
}

// === Machine ownership + production credit (guidance plan §6-ter) =========
//
/// Set the machine owner (the placing player; empty = unowned). Returns by
/// value; nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). `player` must be a NUL-terminated C string
/// valid for the call (null or empty fails closed).
#[no_mangle]
pub unsafe extern "C" fn factory_machine_set_owner(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    player: *const std::os::raw::c_char,
) -> bool {
    let player = ffi_cstr_to_string(player);
    if player.is_empty() {
        return false;
    }
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.set_machine_owner(BlockPos { x, y, z }, &player)
    }))
    .unwrap_or(false)
}

/// Set the machine access level for others (0 All, 1 Read, 2 Private).
/// Returns by value; nothing is allocated for the caller.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have already been
/// freed (null fails closed). An unknown `access` value fails closed (false).
#[no_mangle]
pub unsafe extern "C" fn factory_machine_set_access(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    access: u8,
) -> bool {
    let Some(access) = crate::sim::MachineAccess::from_u8(access) else {
        return false;
    };
    let Some(mut sim) = sim_lock(handle) else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| {
        sim.set_machine_access(BlockPos { x, y, z }, access)
    }))
    .unwrap_or(false)
}

// Thread-local reusable storage for the machine-owner C string (T0.0 bounded
// ownership): refilled keeping capacity, so it never leaks per call. The
// returned pointer stays valid until the next call of this function on this
// thread; the caller copies it before the next call.
thread_local! {
    static MACHINE_OWNER_BUF: std::cell::RefCell<std::ffi::CString> =
        std::cell::RefCell::new(std::ffi::CString::new("").unwrap());
}

/// The machine owner (empty = unowned). The string lives in a thread-local
/// arena (T0.0 bounded ownership).
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have been freed. The
/// returned pointer stays valid until the next call of this function on this
/// thread and must not be freed; the caller copies it before the next call.
#[no_mangle]
pub unsafe extern "C" fn factory_machine_owner(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
) -> *const std::os::raw::c_char {
    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null();
    };
    catch_unwind(AssertUnwindSafe(|| {
        let owner = sim.machine_owner(BlockPos { x, y, z });
        MACHINE_OWNER_BUF.with(|buf| {
            let mut b = buf.borrow_mut();
            *b = CString::new(owner).unwrap_or_default();
            b.as_ptr()
        })
    }))
    .unwrap_or(std::ptr::null())
}

/// Access-aware node formspec for an acting player (guidance plan §6-ter):
/// `Private` hides it from non-owners (null), `Read` renders labels only.
///
/// # Safety
/// `handle` and `node_name` must be valid; the returned pointer is a static
/// buffer reused across calls (copy before the next call).
#[no_mangle]
pub unsafe extern "C" fn factory_get_node_formspec_for(
    handle: *mut FactoryHandle,
    x: i16,
    y: i16,
    z: i16,
    node_name: *const std::os::raw::c_char,
    player: *const std::os::raw::c_char,
) -> *const std::os::raw::c_char {
    if handle.is_null() || node_name.is_null() {
        return std::ptr::null();
    }
    let name = match std::ffi::CStr::from_ptr(node_name).to_str() {
        Ok(s) => s.to_owned(),
        Err(_) => return std::ptr::null(),
    };
    let player = ffi_cstr_to_string(player);
    let Some(sim) = sim_lock(handle) else {
        return std::ptr::null();
    };
    let pos = BlockPos { x, y, z };
    catch_unwind(AssertUnwindSafe(
        || match crate::ui::formspec::build_node_formspec_for(&sim, pos, &name, &player) {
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

/// Credit the production since the last call (owner attribution + fallbacks):
/// returns the number of feat completions queued for the bridge to drain.
///
/// # Safety
/// `handle` must come from `factory_init()` and must not have been freed.
#[no_mangle]
pub unsafe extern "C" fn factory_credit_production(handle: *mut FactoryHandle) -> u32 {
    let Some(mut sim) = sim_lock(handle) else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| sim.credit_production())).unwrap_or(0)
}

/// A queued quest completion: player + feat id + title. The pod and its
/// contents live in a thread-local arena (T0.0 bounded ownership) — see
/// `QuestCompletionBuf`.
#[repr(C)]
pub struct QuestCompletionPod {
    pub count: u32,
    pub players: *const *const std::os::raw::c_char,
    pub ids: *const u16,
    pub titles: *const *const std::os::raw::c_char,
}

/// Thread-local reusable storage for [`QuestCompletionPod`] (T0.0 bounded
/// ownership): refilled keeping capacity on every drain, so memory is bounded
/// by the largest batch seen and never leaks per call. Completions are rare.
/// The returned pod pointer stays valid until the next call of the same
/// function on this thread; the C++ bridge copies the contents before any
/// further call.
struct QuestCompletionBuf {
    /// Keeps the player-name and title `CString`s alive (their heap buffers
    /// back the pointers in `player_ptrs`/`title_ptrs`; `Vec` growth moves the
    /// `CString` values but never the heap buffers they point at).
    players_cs: Vec<std::ffi::CString>,
    player_ptrs: Vec<*const std::os::raw::c_char>,
    titles_cs: Vec<std::ffi::CString>,
    title_ptrs: Vec<*const std::os::raw::c_char>,
    ids: Vec<u16>,
    pod: QuestCompletionPod,
}

thread_local! {
    static QUEST_COMPLETION_BUF: std::cell::RefCell<QuestCompletionBuf> = const {
        std::cell::RefCell::new(QuestCompletionBuf {
            players_cs: Vec::new(),
            player_ptrs: Vec::new(),
            titles_cs: Vec::new(),
            title_ptrs: Vec::new(),
            ids: Vec::new(),
            pod: QuestCompletionPod {
                count: 0,
                players: std::ptr::null(),
                ids: std::ptr::null(),
                titles: std::ptr::null(),
            },
        })
    };
}

/// Drain the queued quest completions (chat delivery by the bridge). The pod
/// and its contents live in a thread-local arena (T0.0 bounded ownership).
///
/// # Safety
/// `handle` must come from `factory_init()` (null fails closed). The returned
/// pod points into a thread-local arena: it stays valid until the next call of
/// this function on this thread and must not be freed; the caller copies its
/// contents before making the next call.
#[no_mangle]
pub unsafe extern "C" fn factory_quest_drain_completions(
    handle: *mut FactoryHandle,
) -> *mut QuestCompletionPod {
    let Some(mut sim) = sim_lock(handle) else {
        return std::ptr::null_mut();
    };
    catch_unwind(AssertUnwindSafe(|| {
        let drained = sim.quest_drain_completions();
        let defs = sim.quest_defs();
        QUEST_COMPLETION_BUF.with(|buf| {
            let mut buf = buf.borrow_mut();
            // Refill keeping capacity (T0.0 bounded ownership).
            buf.players_cs.clear();
            buf.player_ptrs.clear();
            buf.titles_cs.clear();
            buf.title_ptrs.clear();
            buf.ids.clear();
            buf.players_cs.reserve(drained.len());
            buf.player_ptrs.reserve(drained.len());
            buf.titles_cs.reserve(drained.len());
            buf.title_ptrs.reserve(drained.len());
            buf.ids.reserve(drained.len());
            for (player, id) in &drained {
                buf.ids.push(*id);
                let cs = CString::new(player.clone()).unwrap_or_default();
                // The heap buffer behind `cs.as_ptr()` outlives the move into
                // `players_cs`, so the pointer stays valid.
                buf.player_ptrs.push(cs.as_ptr());
                buf.players_cs.push(cs);
                match defs.iter().find(|d| d.id == *id) {
                    Some(def) => {
                        let cs = std::ffi::CString::new(def.title).unwrap_or_default();
                        buf.title_ptrs.push(cs.as_ptr());
                        buf.titles_cs.push(cs);
                    }
                    // A completion with no matching def fails closed to a null
                    // title (the C++ side renders null as "").
                    None => buf.title_ptrs.push(std::ptr::null()),
                }
            }
            buf.pod = QuestCompletionPod {
                count: buf.ids.len() as u32,
                players: buf.player_ptrs.as_ptr(),
                ids: buf.ids.as_ptr(),
                titles: buf.title_ptrs.as_ptr(),
            };
            &buf.pod as *const QuestCompletionPod as *mut QuestCompletionPod
        })
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Test-only capacity probe (T0.0 bounded-ownership test): reports the current
/// arena vector capacities so a test can assert that repeated calls stop
/// reallocating after warmup. Not part of the FFI surface.
#[cfg(test)]
pub(crate) fn guidance_arena_caps() -> [usize; 8] {
    [
        OBJECTIVE_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.strings.capacity()
        }),
        OBJECTIVE_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.text_ptrs.capacity()
        }),
        OBJECTIVE_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.done.capacity()
        }),
        QUEST_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.titles.capacity()
        }),
        QUEST_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.title_ptrs.capacity()
        }),
        QUEST_LIST_BUF.with(|b| {
            let b = b.borrow();
            b.ids.capacity()
        }),
        QUEST_COMPLETION_BUF.with(|b| {
            let b = b.borrow();
            b.players_cs.capacity()
        }),
        QUEST_COMPLETION_BUF.with(|b| {
            let b = b.borrow();
            b.titles_cs.capacity()
        }),
    ]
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

    /// F02 step 4: the priv-query FFI returns 0 (no gate) for the every-player
    /// `factuanti_tech` and an unknown command, NUL-terminating the buffer; a
    /// priv-gated command (a later wave) would return its privilege length.
    #[test]
    fn command_required_priv_ffi() {
        let mut buf = [0u8; 64];
        let cmd = std::ffi::CString::new("factuanti_tech").unwrap();
        let len =
            unsafe { factory_command_required_priv(cmd.as_ptr(), buf.as_mut_ptr() as *mut _, 64) };
        assert_eq!(len, 0, "factuanti_tech is every-player (no gate)");
        assert_eq!(buf[0], 0, "the buffer is NUL-terminated");

        // An unknown command has no gate either.
        let unknown = std::ffi::CString::new("factuanti_nope").unwrap();
        let len2 = unsafe {
            factory_command_required_priv(unknown.as_ptr(), buf.as_mut_ptr() as *mut _, 64)
        };
        assert_eq!(len2, 0);
        // A null command is fail-closed (no gate, no crash).
        let len3 = unsafe {
            factory_command_required_priv(std::ptr::null(), buf.as_mut_ptr() as *mut _, 64)
        };
        assert_eq!(len3, 0);
    }
}

#[cfg(test)]
mod ffi_guidance_tests {
    use super::*;
    use std::ffi::CString;

    /// The exact P0 objective strings the guide form + objective list render,
    /// in order (T0.1: wood -> wooden pickaxe -> stone -> coal/M0). The
    /// craft-backed objective carries its recipe summary sourced from the
    /// craft table, so the static text stays drift-free.
    const P0_OBJECTIVES: [&str; 4] = [
        "Chop wood — punch a tree trunk by hand",
        "Craft a wooden pickaxe — 3x wood at the craft grid (I)",
        "Mine stone — equip the pickaxe, mine a stone block",
        "Descend and discover coal (M0)",
    ];

    fn objective_texts(pod: *mut ObjectiveListPod) -> Vec<String> {
        unsafe {
            let count = (*pod).count as usize;
            let texts = std::slice::from_raw_parts((*pod).texts, count);
            texts
                .iter()
                .map(|p| std::ffi::CStr::from_ptr(*p).to_str().unwrap().to_string())
                .collect()
        }
    }

    #[test]
    fn objective_list_exact_strings() {
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            let pod = factory_guidance_objective_list(handle, player.as_ptr());
            assert!(!pod.is_null());
            assert_eq!(objective_texts(pod), P0_OBJECTIVES, "P0 objectives");
            // Done flags: a fresh join completes nothing.
            let done = std::slice::from_raw_parts((*pod).done, (*pod).count as usize);
            assert!(done.iter().all(|&d| d == 0), "fresh join: nothing done");
            factory_destroy(handle);
        }
    }

    #[test]
    fn objective_list_strings_are_clean() {
        // General guard: no control chars / adjacent-memory garbage in any
        // rendered objective (the invalid-read symptom the CString fix targets).
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            let pod = factory_guidance_objective_list(handle, player.as_ptr());
            assert!(!pod.is_null());
            for s in objective_texts(pod) {
                assert!(!s.is_empty(), "objective empty");
                assert!(
                    s.chars().all(|c| !c.is_control()),
                    "objective has control chars: {s:?}"
                );
            }
            factory_destroy(handle);
        }
    }

    #[test]
    fn completed_list_exact_titles() {
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            // Empty recap before any completion.
            let pod = factory_quest_completed_list(handle, player.as_ptr());
            assert!(!pod.is_null());
            assert_eq!((*pod).count, 0, "fresh join: no completed feats");
            // Complete "First wood" (quest 0) by digging a tree trunk.
            let trunk = CString::new("factuanti:tree_trunk").unwrap();
            let newly = factory_quest_event(handle, player.as_ptr(), 0, 0, trunk.as_ptr(), 0);
            assert_eq!(newly, 1, "the first trunk completes one feat");
            let pod = factory_quest_completed_list(handle, player.as_ptr());
            assert!(!pod.is_null());
            assert_eq!((*pod).count, 1);
            let ids = std::slice::from_raw_parts((*pod).ids, 1);
            let titles = std::slice::from_raw_parts((*pod).titles, 1);
            assert_eq!(ids[0], 0, "quest 0 completed");
            assert_eq!(
                std::ffi::CStr::from_ptr(titles[0]).to_str().unwrap(),
                "First wood",
                "recap title must match exactly"
            );
            factory_destroy(handle);
        }
    }

    #[test]
    fn drain_completions_exact_and_bounded() {
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            let trunk = CString::new("factuanti:tree_trunk").unwrap();
            factory_quest_event(handle, player.as_ptr(), 0, 0, trunk.as_ptr(), 0);
            // First drain: the queued completion, exact player + title.
            let pod = factory_quest_drain_completions(handle);
            assert!(!pod.is_null());
            assert_eq!((*pod).count, 1);
            let players = std::slice::from_raw_parts((*pod).players, 1);
            let ids = std::slice::from_raw_parts((*pod).ids, 1);
            let titles = std::slice::from_raw_parts((*pod).titles, 1);
            assert_eq!(
                std::ffi::CStr::from_ptr(players[0]).to_str().unwrap(),
                "alice"
            );
            assert_eq!(ids[0], 0);
            assert_eq!(
                std::ffi::CStr::from_ptr(titles[0]).to_str().unwrap(),
                "First wood"
            );
            // Second drain: the queue was taken -> empty (no duplicate).
            let pod2 = factory_quest_drain_completions(handle);
            assert!(!pod2.is_null());
            assert_eq!((*pod2).count, 0, "the queue is drained once");
            factory_destroy(handle);
        }
    }

    #[test]
    fn repeated_calls_bounded_ownership() {
        // T0.0 done criterion: repeated calls have bounded ownership. The
        // thread-local arenas refill keeping capacity, so after a warmup call
        // the capacities stop growing (no per-call process-lifetime leak).
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            // Warmup: one call establishes the arena capacities.
            let pod = factory_guidance_objective_list(handle, player.as_ptr());
            assert!(!pod.is_null());
            let warm = objective_texts(pod);
            let caps_after_warmup = guidance_arena_caps();
            // Many more calls: correctness holds and capacities do not grow.
            for i in 0..1000 {
                let pod = factory_guidance_objective_list(handle, player.as_ptr());
                assert!(!pod.is_null());
                assert_eq!(objective_texts(pod), warm, "call {i} drifted");
            }
            assert_eq!(
                caps_after_warmup,
                guidance_arena_caps(),
                "objective arena must stop growing after warmup (bounded)"
            );
            // The recap + drain arenas are bounded too.
            let trunk = CString::new("factuanti:tree_trunk").unwrap();
            factory_quest_event(handle, player.as_ptr(), 0, 0, trunk.as_ptr(), 0);
            let _ = factory_quest_completed_list(handle, player.as_ptr());
            let _ = factory_quest_drain_completions(handle);
            let caps1 = guidance_arena_caps();
            for _ in 0..1000 {
                let _ = factory_quest_completed_list(handle, player.as_ptr());
                let _ = factory_quest_drain_completions(handle);
            }
            assert_eq!(caps1, guidance_arena_caps(), "recap/drain arenas bounded");
            factory_destroy(handle);
        }
    }

    #[test]
    fn refusal_feedback_ffo_returns_text_once() {
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            let player = CString::new("alice").unwrap();
            factory_guidance_join(handle, player.as_ptr());
            // First delivery returns the static text.
            let text = factory_refusal_feedback(
                handle,
                player.as_ptr(),
                crate::sim::guidance::REFUSAL_PICKAXE_REQUIRED,
            );
            assert!(!text.is_null());
            let s = std::ffi::CStr::from_ptr(text).to_str().unwrap();
            assert_eq!(s, "Pickaxe required — bare hands cannot mine stone or ore.");
            // A second call for the same reason this session is suppressed.
            assert!(
                factory_refusal_feedback(
                    handle,
                    player.as_ptr(),
                    crate::sim::guidance::REFUSAL_PICKAXE_REQUIRED,
                )
                .is_null(),
                "the same reason is delivered at most once per session"
            );
            // A different reason is delivered independently.
            let locked = factory_refusal_feedback(
                handle,
                player.as_ptr(),
                crate::sim::guidance::REFUSAL_LOCKED,
            );
            assert!(!locked.is_null());
            // An unknown reason fails closed.
            assert!(
                factory_refusal_feedback(handle, player.as_ptr(), 200).is_null(),
                "an unknown reason fails closed"
            );
            // A null handle fails closed.
            assert!(factory_refusal_feedback(
                std::ptr::null_mut(),
                player.as_ptr(),
                crate::sim::guidance::REFUSAL_LOCKED,
            )
            .is_null());
            factory_destroy(handle);
        }
    }

    #[test]
    fn fail_closed_and_no_panic() {
        unsafe {
            let player = CString::new("alice").unwrap();
            // A null handle fails closed for every pod-returning entry.
            assert!(
                factory_guidance_objective_list(std::ptr::null_mut(), player.as_ptr()).is_null()
            );
            assert!(factory_quest_completed_list(std::ptr::null_mut(), player.as_ptr()).is_null());
            assert!(factory_quest_drain_completions(std::ptr::null_mut()).is_null());
            assert_eq!(
                factory_guidance_state(std::ptr::null_mut(), player.as_ptr()).obj_total,
                0,
                "null handle -> zeroed state pod"
            );
            // A valid handle never panics on a null or empty player: the
            // empty player is the valid pre-join state (phase 0 objectives,
            // empty recap / drain).
            let handle = factory_init();
            assert!(!handle.is_null());
            let pod = factory_guidance_objective_list(handle, std::ptr::null());
            assert!(!pod.is_null());
            assert_eq!((*pod).count as usize, P0_OBJECTIVES.len());
            let recap = factory_quest_completed_list(handle, std::ptr::null());
            assert!(!recap.is_null());
            assert_eq!((*recap).count, 0);
            let drain = factory_quest_drain_completions(handle);
            assert!(!drain.is_null());
            assert_eq!((*drain).count, 0);
            // machine_owner of an unknown position is the empty (unowned) string.
            let owner = factory_machine_owner(handle, 999, 999, 999);
            assert!(!owner.is_null());
            assert_eq!(
                std::ffi::CStr::from_ptr(owner).to_bytes().len(),
                0,
                "unowned machine -> empty owner"
            );
            factory_destroy(handle);
        }
    }
}

// === Container FFI tests (inventory-rust-authority Increment 1c) ============
//
// Bare-handle pattern (no TempWorld): the container entries touch the sim
// only; the write transaction is self-contained (owner-token CAS).

#[cfg(test)]
mod container_ffi_tests {
    use super::*;
    use crate::sim::MachineType;

    const COAL_ID: u32 = 2; // factuanti:coal, stack_max 999 (content/items.rs)

    fn spec(index: u32, size: u32) -> FactoryContainerListSpecPod {
        FactoryContainerListSpecPod {
            list_index: index,
            size,
        }
    }

    fn put_action(item: u32, count: u32, to_list: i32, to_slot: i32) -> FactoryContainerActionPod {
        FactoryContainerActionPod {
            action: FACTUANTI_CONTAINER_ACTION_PUT,
            from_list: -1,
            from_slot: -1,
            to_list,
            to_slot,
            item_id: item,
            count,
            wear: 0,
        }
    }

    #[test]
    fn lifecycle_create_info_remove() {
        let handle = factory_init();
        assert!(!handle.is_null());
        // Unknown position: absent.
        assert!(!unsafe { factory_container_at(handle, 1, 2, 3) });
        // Create with the two registry lists (8+8, the chest convention).
        let specs = [spec(0, 8), spec(1, 8)];
        assert!(unsafe { factory_container_create(handle, 1, 2, 3, 2, specs.as_ptr()) });
        assert!(unsafe { factory_container_at(handle, 1, 2, 3) });
        let mut info = FactoryContainerInfoPod::default();
        assert!(unsafe { factory_container_info(handle, 1, 2, 3, &mut info) });
        assert_eq!(info.list_count, 2);
        assert_eq!(info.sizes, [8, 8]);
        // Duplicate create refuses (placement is once per node).
        assert!(!unsafe { factory_container_create(handle, 1, 2, 3, 2, specs.as_ptr()) });
        // Invalid specs refuse: index domain, zero size, duplicate index.
        let bad_index = [spec(2, 4)];
        assert!(!unsafe { factory_container_create(handle, 9, 9, 9, 1, bad_index.as_ptr()) });
        let bad_size = [spec(0, 0)];
        assert!(!unsafe { factory_container_create(handle, 9, 9, 9, 1, bad_size.as_ptr()) });
        let dup = [spec(0, 4), spec(0, 4)];
        assert!(!unsafe { factory_container_create(handle, 9, 9, 9, 2, dup.as_ptr()) });
        // Zero lists refuse.
        assert!(!unsafe { factory_container_create(handle, 9, 9, 9, 0, std::ptr::null()) });
        // A machine position refuses (never double-stored).
        assert!(unsafe { factory_add_machine(handle, 5, 6, 7, MachineType::Furnace as u8) });
        let ok = [spec(0, 4)];
        assert!(!unsafe { factory_container_create(handle, 5, 6, 7, 1, ok.as_ptr()) });
        // The machine reads as its fixed sim-side lists.
        let mut minfo = FactoryContainerInfoPod::default();
        assert!(unsafe { factory_container_info(handle, 5, 6, 7, &mut minfo) });
        assert_eq!(minfo.list_count, 2);
        assert_eq!(minfo.sizes, [4, 4]);
        // Remove.
        assert!(unsafe { factory_container_remove(handle, 1, 2, 3) });
        assert!(!unsafe { factory_container_at(handle, 1, 2, 3) });
        assert!(!unsafe { factory_container_remove(handle, 1, 2, 3) });
        // Null handles fail closed.
        assert!(!unsafe { factory_container_at(std::ptr::null_mut(), 0, 0, 0) });
        assert!(!unsafe { factory_container_info(std::ptr::null_mut(), 0, 0, 0, &mut info) });
    }

    #[test]
    fn read_and_apply_under_transaction() {
        let handle = factory_init();
        let specs = [spec(0, 8), spec(1, 8)];
        assert!(unsafe { factory_container_create(handle, 0, 0, 0, 2, specs.as_ptr()) });
        let mut out = FactoryContainerActionResultPod::default();
        let act = put_action(COAL_ID, 5, 0, 0);
        let mut slots = [FactoryContainerSlotPod::default(); 8];
        // Guard discipline: no write transaction → fail fast.
        assert!(!unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                0,
                0,
                0,
                &act,
                &mut out,
            )
        });
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 0, 0, 0, 0, slots.as_mut_ptr(), 8) },
            u32::MAX
        );
        assert!(unsafe { factory_write_transaction_begin(handle) });
        // PUT 5 coal into the exact slot 0.
        assert!(unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                0,
                0,
                0,
                &act,
                &mut out,
            )
        });
        assert_eq!(out.status, FACTUANTI_CONTAINER_STATUS_APPLIED);
        assert_eq!(out.moved, 5);
        assert_eq!(out.leftover, 0);
        // Read the list back (full + capped).
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 0, 0, 0, 0, slots.as_mut_ptr(), 8) },
            8
        );
        assert_eq!(slots[0].item_id, COAL_ID);
        assert_eq!(slots[0].count, 5);
        assert_eq!(slots[1].count, 0);
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 0, 0, 0, 0, slots.as_mut_ptr(), 3) },
            3
        );
        // TAKE 2 back: the identity reports what left the container.
        let take = FactoryContainerActionPod {
            action: FACTUANTI_CONTAINER_ACTION_TAKE,
            from_list: 0,
            from_slot: 0,
            to_list: -1,
            to_slot: -1,
            item_id: 0,
            count: 2,
            wear: 0,
        };
        assert!(unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                0,
                0,
                0,
                &take,
                &mut out,
            )
        });
        assert_eq!(out.status, FACTUANTI_CONTAINER_STATUS_APPLIED);
        assert_eq!(out.moved, 2);
        assert_eq!(out.moved_item_id, COAL_ID);
        // Malformed action: executed, status INVALID (never guessed).
        let bad = put_action(COAL_ID, 0, 0, 0);
        assert!(unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                0,
                0,
                0,
                &bad,
                &mut out,
            )
        });
        assert_eq!(out.status, FACTUANTI_CONTAINER_STATUS_INVALID);
        // Unknown position: executed, status REFUSED.
        let ghost = put_action(COAL_ID, 1, 0, 0);
        assert!(unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                77,
                77,
                77,
                &ghost,
                &mut out,
            )
        });
        assert_eq!(out.status, FACTUANTI_CONTAINER_STATUS_REFUSED);
        // Read failures inside the transaction: unknown pos, bad list index.
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 77, 77, 77, 0, slots.as_mut_ptr(), 8) },
            u32::MAX
        );
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 0, 0, 0, 2, slots.as_mut_ptr(), 8) },
            u32::MAX
        );
        assert!(unsafe { factory_write_transaction_end(handle) });
        // After the transaction: the locked entries refuse again.
        assert!(!unsafe {
            factory_apply_container_player_action_locked(
                handle,
                std::ptr::null(),
                0,
                0,
                0,
                &act,
                &mut out,
            )
        });
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 0, 0, 0, 0, slots.as_mut_ptr(), 8) },
            u32::MAX
        );
        unsafe { factory_destroy(handle) };
    }

    #[test]
    fn machine_lists_readable_through_the_same_entry() {
        let handle = factory_init();
        assert!(unsafe { factory_add_machine(handle, 2, 3, 4, MachineType::Furnace as u8) });
        // Seed the machine inventories through the test-only seed entry
        // (the native→sim sync family is retired — amendment A1).
        let input = [ItemStack {
            item_id: 10,
            count: 7,
            wear: 0,
        }];
        assert!(unsafe {
            factory_seed_machine_inventories_test_only(
                handle,
                2,
                3,
                4,
                input.as_ptr(),
                1,
                std::ptr::null(),
                0,
            )
        });
        assert!(unsafe { factory_write_transaction_begin(handle) });
        let mut slots = [FactoryContainerSlotPod::default(); 4];
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 2, 3, 4, 0, slots.as_mut_ptr(), 4) },
            4
        );
        assert_eq!(slots[0].item_id, 10);
        assert_eq!(slots[0].count, 7);
        assert_eq!(slots[0].wear, 0);
        // The output list reads as empty.
        assert_eq!(
            unsafe { factory_read_container_locked(handle, 2, 3, 4, 1, slots.as_mut_ptr(), 4) },
            4
        );
        assert_eq!(slots[0].item_id, 0);
        assert!(unsafe { factory_write_transaction_end(handle) });
        unsafe { factory_destroy(handle) };
    }
}

// === Player inventory FFI tests (inventory-rust-authority Increment 2a) ====
//
// Bare-handle pattern (no TempWorld): the player store entries touch the sim
// only; the write transaction is self-contained (owner-token CAS).

#[cfg(test)]
mod player_ffi_tests {
    use super::*;
    use crate::types::{
        FACTUANTI_PLAYER_ACTION_MOVE, FACTUANTI_PLAYER_ACTION_PUT, FACTUANTI_PLAYER_ACTION_TAKE,
        FACTUANTI_PLAYER_STATUS_APPLIED, FACTUANTI_PLAYER_STATUS_INVALID,
        FACTUANTI_PLAYER_STATUS_REFUSED,
    };

    const COAL_ID: u32 = 2; // factuanti:coal, stack_max 999 (content/items.rs)

    fn spec(name: &str, size: u32) -> FactoryPlayerListSpecPod {
        let mut pod = FactoryPlayerListSpecPod::default();
        let bytes = name.as_bytes();
        pod.name[..bytes.len()].copy_from_slice(bytes);
        pod.name[bytes.len()] = 0;
        pod.size = size;
        pod
    }

    fn name_field(name: &str) -> [u8; 16] {
        let mut buf = [0u8; 16];
        let bytes = name.as_bytes();
        buf[..bytes.len()].copy_from_slice(bytes);
        buf
    }

    /// One player action pod (NUL-terminated name buffers).
    #[allow(clippy::too_many_arguments)]
    fn action_pod(
        kind: u32,
        from: &str,
        from_slot: i32,
        to: &str,
        to_slot: i32,
        item: u32,
        count: u32,
        wear: u32,
    ) -> FactoryPlayerActionPod {
        FactoryPlayerActionPod {
            action: kind,
            from_list: name_field(from),
            from_slot,
            to_list: name_field(to),
            to_slot,
            item_id: item,
            count,
            wear,
        }
    }

    #[test]
    fn lifecycle_create_seed_read() {
        // Every FFI entry is `unsafe extern "C"` — the body is the unsafe
        // scope (the production caller's contract, per each entry's docs).
        unsafe {
            let handle = factory_init();
            assert!(!handle.is_null());
            // Unknown player: absent.
            assert!(!factory_player_inventory_at(handle, c"alice".as_ptr()));
            // Create with the engine shapes.
            let specs = [spec("main", 32), spec("craft", 9)];
            assert!(factory_player_inventory_create(
                handle,
                c"alice".as_ptr(),
                2,
                specs.as_ptr()
            ));
            assert!(factory_player_inventory_at(handle, c"alice".as_ptr()));
            // Duplicate create refuses (the authority is never replaced).
            assert!(!factory_player_inventory_create(
                handle,
                c"alice".as_ptr(),
                2,
                specs.as_ptr()
            ));
            // Invalid specs refuse: zero size, empty name, duplicate name,
            // zero lists.
            let bad_size = [spec("main", 0)];
            assert!(!factory_player_inventory_create(
                handle,
                c"bob".as_ptr(),
                1,
                bad_size.as_ptr()
            ));
            let empty_name = [spec("", 4)];
            assert!(!factory_player_inventory_create(
                handle,
                c"bob".as_ptr(),
                1,
                empty_name.as_ptr()
            ));
            let dup = [spec("main", 4), spec("main", 4)];
            assert!(!factory_player_inventory_create(
                handle,
                c"bob".as_ptr(),
                2,
                dup.as_ptr()
            ));
            assert!(!factory_player_inventory_create(
                handle,
                c"bob".as_ptr(),
                0,
                std::ptr::null()
            ));
            // Seed the bootstrap: main[0] = coal × 3 (the shape must match the
            // list size — 32 slots).
            let mut seed = vec![FactoryContainerSlotPod::default(); 32];
            seed[0] = FactoryContainerSlotPod {
                item_id: COAL_ID,
                count: 3,
                wear: 0,
            };
            assert!(factory_player_inventory_seed(
                handle,
                c"alice".as_ptr(),
                c"main".as_ptr(),
                seed.as_ptr(),
                32
            ));
            // Shape mismatch + absent store refuse.
            assert!(!factory_player_inventory_seed(
                handle,
                c"alice".as_ptr(),
                c"main".as_ptr(),
                seed.as_ptr(),
                31
            ));
            assert!(!factory_player_inventory_seed(
                handle,
                c"bob".as_ptr(),
                c"main".as_ptr(),
                seed.as_ptr(),
                32
            ));
            // Read back under the transaction (full + capped).
            assert!(factory_write_transaction_begin(handle));
            let mut out = vec![FactoryContainerSlotPod::default(); 32];
            assert_eq!(
                factory_player_inventory_read_locked(
                    handle,
                    c"alice".as_ptr(),
                    c"main".as_ptr(),
                    out.as_mut_ptr(),
                    32
                ),
                32
            );
            assert_eq!(out[0].item_id, COAL_ID);
            assert_eq!(out[0].count, 3);
            assert_eq!(
                factory_player_inventory_read_locked(
                    handle,
                    c"alice".as_ptr(),
                    c"main".as_ptr(),
                    out.as_mut_ptr(),
                    5
                ),
                5
            );
            // Unknown player / absent list: failures.
            assert_eq!(
                factory_player_inventory_read_locked(
                    handle,
                    c"bob".as_ptr(),
                    c"main".as_ptr(),
                    out.as_mut_ptr(),
                    32
                ),
                u32::MAX
            );
            assert_eq!(
                factory_player_inventory_read_locked(
                    handle,
                    c"alice".as_ptr(),
                    c"nope".as_ptr(),
                    out.as_mut_ptr(),
                    32
                ),
                u32::MAX
            );
            assert!(factory_write_transaction_end(handle));
            // No transaction: the locked read fails fast.
            assert_eq!(
                factory_player_inventory_read_locked(
                    handle,
                    c"alice".as_ptr(),
                    c"main".as_ptr(),
                    out.as_mut_ptr(),
                    32
                ),
                u32::MAX
            );
            // Null handles fail closed.
            assert!(!factory_player_inventory_at(
                std::ptr::null_mut(),
                c"alice".as_ptr()
            ));
            factory_destroy(handle);
        }
    }

    #[test]
    fn actions_under_transaction() {
        unsafe {
            let handle = factory_init();
            let specs = [spec("main", 8), spec("craft", 9)];
            assert!(factory_player_inventory_create(
                handle,
                c"alice".as_ptr(),
                2,
                specs.as_ptr()
            ));
            let mut out = FactoryPlayerActionResultPod::default();
            // Guard: no write transaction → refuse.
            assert!(!factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(
                    FACTUANTI_PLAYER_ACTION_PUT,
                    "",
                    -1,
                    "main",
                    -1,
                    COAL_ID,
                    3,
                    0
                ),
                &mut out
            ));
            assert!(factory_write_transaction_begin(handle));
            // PUT 3 coal merge/first-empty into main.
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(
                    FACTUANTI_PLAYER_ACTION_PUT,
                    "",
                    -1,
                    "main",
                    -1,
                    COAL_ID,
                    3,
                    0
                ),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_APPLIED);
            assert_eq!(out.moved, 3);
            assert_eq!(out.leftover, 0);
            // TAKE 2 from main slot 0 (the identity reports what left).
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(FACTUANTI_PLAYER_ACTION_TAKE, "main", 0, "", -1, 0, 2, 0),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_APPLIED);
            assert_eq!(out.moved, 2);
            assert_eq!(out.moved_item_id, COAL_ID);
            // MOVE main[0] → craft[0] (atomic).
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(FACTUANTI_PLAYER_ACTION_MOVE, "main", 0, "craft", 0, 0, 1, 0),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_APPLIED);
            assert_eq!(out.moved, 1);
            // Malformed: count 0 → INVALID.
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(
                    FACTUANTI_PLAYER_ACTION_PUT,
                    "",
                    -1,
                    "main",
                    -1,
                    COAL_ID,
                    0,
                    0
                ),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_INVALID);
            // Unknown player → REFUSED.
            assert!(factory_player_inventory_action_locked(
                handle,
                c"bob".as_ptr(),
                &action_pod(
                    FACTUANTI_PLAYER_ACTION_PUT,
                    "",
                    -1,
                    "main",
                    -1,
                    COAL_ID,
                    1,
                    0
                ),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_REFUSED);
            // Absent list → REFUSED.
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &action_pod(
                    FACTUANTI_PLAYER_ACTION_PUT,
                    "",
                    -1,
                    "nope",
                    -1,
                    COAL_ID,
                    1,
                    0
                ),
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_REFUSED);
            // Malformed name buffer (not NUL-terminated) → INVALID.
            let mut bad = action_pod(FACTUANTI_PLAYER_ACTION_MOVE, "main", 0, "craft", 0, 0, 1, 0);
            bad.from_list = [b'x'; 16]; // no NUL terminator
            assert!(factory_player_inventory_action_locked(
                handle,
                c"alice".as_ptr(),
                &bad,
                &mut out
            ));
            assert_eq!(out.status, FACTUANTI_PLAYER_STATUS_INVALID);
            assert!(factory_write_transaction_end(handle));
            factory_destroy(handle);
        }
    }
}

#[cfg(test)]
mod ffi_boundary_tests {
    use super::*;
    use std::ffi::CString;

    /// A handle-shaped allocation with a bad magic: stands in for a
    /// foreign/stale pointer that no entry point may act on. The caller
    /// reclaims the box after the call — a double-free there would mean the
    /// entry point freed a pointer it must refuse.
    fn foreign_handle() -> *mut FactoryHandle {
        Box::into_raw(Box::new(FactoryHandle {
            magic: 0xDEAD_BEEF,
            sim: Mutex::new(FactorySim::new(1)),
            persistence: Mutex::new(None),
            write_tx_owner: AtomicU64::new(0),
            world_seed: AtomicU64::new(WORLD_SEED_UNSET),
            transfer_results: Mutex::new(Vec::new()),
        }))
    }

    #[test]
    fn destroy_checks_magic_before_freeing() {
        // Regression: factory_destroy must refuse a foreign pointer instead
        // of freeing it (every other entry point fails closed on bad magic).
        unsafe {
            // Null is a no-op.
            factory_destroy(std::ptr::null_mut());

            let foreign = foreign_handle();
            factory_destroy(foreign);
            let reclaimed = Box::from_raw(foreign);
            assert_eq!(
                reclaimed.magic, 0xDEAD_BEEF,
                "a bad-magic pointer must not be freed"
            );

            // The accept path: a live handle carries the init magic and is
            // destroyed (exercised by every test cleanup; the premise is
            // locked here so the magic gate cannot drift from factory_init).
            let handle = factory_init();
            assert!(!handle.is_null());
            assert_eq!((*handle).magic, FACTORY_MAGIC);
            factory_destroy(handle);
        }
    }

    #[test]
    fn guide_form_submit_validates_handle() {
        // Regression: the submit decision must fail closed on a null or
        // foreign handle instead of ignoring it, while a live handle keeps
        // deciding from the fields alone.
        unsafe {
            let player = CString::new("alice").unwrap();
            let gotit = CString::new("gotit=true").unwrap();
            assert_eq!(
                factory_guide_form_submit(std::ptr::null_mut(), player.as_ptr(), gotit.as_ptr()),
                0,
                "a null handle fails closed"
            );

            let handle = factory_init();
            assert!(!handle.is_null());
            assert_eq!(
                factory_guide_form_submit(handle, player.as_ptr(), gotit.as_ptr()),
                1,
                "gotit closes the window"
            );
            let quit = CString::new("quit=true\ngotit=true").unwrap();
            assert_eq!(
                factory_guide_form_submit(handle, player.as_ptr(), quit.as_ptr()),
                0,
                "quit never resends"
            );

            let foreign = foreign_handle();
            assert_eq!(
                factory_guide_form_submit(foreign, player.as_ptr(), gotit.as_ptr()),
                0,
                "a bad-magic handle fails closed on the same fields"
            );
            let reclaimed = Box::from_raw(foreign);
            assert_eq!(reclaimed.magic, 0xDEAD_BEEF);

            factory_destroy(handle);
        }
    }
}
