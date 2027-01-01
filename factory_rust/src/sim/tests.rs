// Unit tests for the factory simulation (phase 2).
//
// KEY TEST: `progress persists` — the original plan ticked unmutated
// snapshots (no cycle ever completed). The tests below verify the real
// mutation across async ticks.

#![allow(dead_code)]

use super::delta::{DeltaType, SimDelta};
use super::machine::{
    fuel_heat, stack_limit, ItemStack, MachineState, MachineType, BOIL_FUEL_HEAT, MINER_CYCLE_TICKS,
};
use super::persistence::operation_results::{
    OP_STATUS_APPLIED, OP_STATUS_INVALID, OP_STATUS_REFUSED_NO_INPUT, OP_STATUS_REFUSED_OUTPUT_FULL,
};
use super::{BlockPos, FactorySim, NativeDepositState};

// Full-registry ids (phase 6 — content/items.rs)
const ITEM_IRON_ORE: u16 = 10;
const ITEM_IRON_INGOT: u16 = 20;
const ITEM_IRON_PLATE: u16 = 22;
const ITEM_COAL: u16 = 2;

// Phase 6b ids (content/items.rs)
const ITEM_RAW_COAL_IMPURE: u16 = 200;
const ITEM_RAW_COAL_PURE: u16 = 203;
const ITEM_GANGUE: u16 = 260;
const ITEM_CEMENT: u16 = 31;
const ITEM_CONCRETE: u16 = 32;
// F03: stone is node-backed (id 3), added to the registry for the concrete chain.
const ITEM_STONE: u16 = 3;

fn sim_with_threads() -> FactorySim {
    FactorySim::new(4)
}

fn poll(sim: &mut FactorySim, buffer: &mut [SimDelta]) -> Vec<SimDelta> {
    // NOTE: the buffer is a fixed-capacity arena — poll_deltas fills the
    // first entries. We copy the first n without modifying the buffer (a
    // drain() would permanently reshuffle it).
    let n = sim.poll_deltas(buffer);
    buffer[..n].to_vec()
}

/// Test-only stand-in for the drained batch's fuel decrement. In production
/// the C++ drained batch owns the authoritative fuel decrement (it seeds its
/// overlay from the sim store, decrements per `EnergyBurn` hint, and the
/// commit reconciles the mirror). `tick_blocking` (tests/benchmarks only)
/// does not run that batch, and the burn projections are deliberately
/// read-only (the projection computes the plan + emits the hint; the batch
/// decrements). A sim-only test therefore applies the emitted `EnergyBurn`
/// hints to the machine mirror itself, so it observes the single authoritative
/// decrement exactly as production does — never a double spend.
fn apply_burn_deltas(sim: &mut FactorySim, deltas: &[SimDelta]) {
    for delta in deltas.iter() {
        if delta.delta_type != DeltaType::EnergyBurn {
            continue;
        }
        // SAFETY: EnergyBurn is a POD payload (delta_type discriminates the
        // active union field); the same pattern the turbine/steam tests use.
        let burn = unsafe { delta.payload.energy_burn };
        if burn.slot < 0 {
            continue;
        }
        let slot = burn.slot as usize;
        if let Some(machine) = sim.machines.get_mut(&delta.pos) {
            if slot < machine.input.len() {
                machine.input[slot].count = machine.input[slot].count.saturating_sub(burn.count);
                if machine.input[slot].count == 0 {
                    machine.input[slot].item_id = 0;
                    machine.input[slot].wear = 0;
                }
            }
        }
    }
}

/// Drain the delta queue and apply its `EnergyBurn` hints to the mirror.
/// Tests that also need another delta type (e.g. the steam chain's turbine
/// output) poll once and call [`apply_burn_deltas`] on the same buffer.
fn apply_burn_hints(sim: &mut FactorySim) {
    let mut buffer = vec![SimDelta::dummy(); 512];
    let n = sim.poll_deltas(&mut buffer);
    apply_burn_deltas(sim, &buffer[..n]);
}

#[test]
fn add_and_remove_machine() {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };

    assert_eq!(sim.machine_count(), 0);
    sim.add_machine(p, MachineType::Furnace);
    assert_eq!(sim.machine_count(), 1);
    sim.add_machine(BlockPos { x: 16, y: 0, z: 0 }, MachineType::Miner);
    assert_eq!(sim.machine_count(), 2);

    sim.remove_machine(p);
    assert_eq!(sim.machine_count(), 1);
    sim.remove_machine(p); // double remove: no-op
    assert_eq!(sim.machine_count(), 1);
}

#[test]
fn recipe_validation() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let furnace = BlockPos { x: 0, y: 0, z: 0 };
    let miner = BlockPos { x: 100, y: 0, z: 0 };

    sim.add_machine(furnace, MachineType::Furnace);
    sim.add_machine(miner, MachineType::Miner);

    // Recipe 0 (furnace) valid on a furnace
    assert!(sim.set_machine_recipe(furnace, 0));
    // Recipe 0 (furnace) invalid on a miner
    assert!(!sim.set_machine_recipe(miner, 0));
    // Unknown recipe
    assert!(!sim.set_machine_recipe(furnace, 999));
    // Unknown machine
    assert!(!sim.set_machine_recipe(BlockPos { x: 999, y: 0, z: 0 }, 0));
}

#[test]
fn steel_recipes_require_iron_and_coal() {
    // F11: steel = iron_ingot x2 + coal x1 -> steel_ingot x1. The old recipes
    // used iron alone (coal was a comment-only intention); verify both the
    // mk2-furnace and electric-furnace steel recipes now take coal as a real
    // second input. Identified by the iron_ingot x2 first input (the only
    // mk2/EF recipe with that input — iron_plate uses iron x1).
    let sim = sim_with_threads();
    for machine in [MachineType::FurnaceMk2, MachineType::ElectricFurnace] {
        let steel = sim
            .recipes()
            .all()
            .iter()
            .find(|r| {
                r.machine_type == machine
                    && r.inputs[0].item == ITEM_IRON_INGOT
                    && r.inputs[0].count == 2
            })
            .expect("steel recipe not found");
        assert!(steel.inputs[1].is_used(), "steel needs a second input");
        assert_eq!(steel.inputs[1].item, ITEM_COAL);
        assert_eq!(steel.inputs[1].count, 1);
        assert!(steel.outputs[0].is_used());
    }
}

#[test]
fn solar_recipe_uses_glass_silver_copper() {
    // F11: solar panel = glass x2 + silver_ingot x1 + copper_plate x2 ->
    // solar_panel x1. Three DISTINCT input types within the 4-slot FFI
    // boundary — proves the multi-type input path end to end.
    let sim = sim_with_threads();
    const ITEM_GLASS: u16 = 34;
    const ITEM_SILVER_INGOT: u16 = 51;
    const ITEM_COPPER_PLATE: u16 = 23;
    const ITEM_SOLAR_PANEL: u16 = 60;

    let solar = sim
        .recipes()
        .all()
        .iter()
        .find(|r| {
            r.machine_type == MachineType::Assembler
                && r.outputs.iter().any(|o| o.item == ITEM_SOLAR_PANEL)
        })
        .expect("solar recipe not found");

    // F11 vector shape: three distinct item inputs, no fluid requirement
    // (wave-1 executable), one output.
    assert_eq!(solar.inputs.len(), 3);
    assert_eq!(solar.inputs[0].item, ITEM_GLASS);
    assert_eq!(solar.inputs[0].count, 2);
    assert_eq!(solar.inputs[1].item, ITEM_SILVER_INGOT);
    assert_eq!(solar.inputs[1].count, 1);
    assert_eq!(solar.inputs[2].item, ITEM_COPPER_PLATE);
    assert_eq!(solar.inputs[2].count, 2);
    assert!(solar.fluid_requirements.is_empty());
    assert_eq!(solar.outputs.len(), 1);
    assert_eq!(solar.outputs[0].count, 1);
}

#[test]
fn tick_guard_resets_flag_on_panic() {
    // F04 step 1: the worker RAII guard resets tick_in_progress when the
    // closure unwinds (panic), so a panicked worker never wedges the flag
    // and blocks every later tick.
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = super::TickGuard::new(flag.clone());
        panic!("simulated worker panic");
    }));
    assert!(result.is_err(), "panic must propagate to catch_unwind");
    assert!(
        !flag.load(std::sync::atomic::Ordering::Acquire),
        "TickGuard must reset the flag on unwind"
    );
}

#[test]
fn put_input_merge_semantics() {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);

    let ore = ItemStack {
        item_id: ITEM_IRON_ORE,
        count: 10,
        wear: 0,
    };
    assert!(sim.machine_put_input(p, ore, 0));
    // Merge: same item -> addition
    let ore2 = ItemStack {
        item_id: ITEM_IRON_ORE,
        count: 5,
        wear: 0,
    };
    assert!(sim.machine_put_input(p, ore2, 0));
    // Slot occupied by a different item -> refused
    let ingot = ItemStack {
        item_id: ITEM_IRON_INGOT,
        count: 1,
        wear: 0,
    };
    assert!(!sim.machine_put_input(p, ingot, 0));
    // Slot out of bounds -> refused
    assert!(!sim.machine_put_input(p, ore, 9));
    // Unknown machine -> refused
    assert!(!sim.machine_put_input(BlockPos { x: 9, y: 0, z: 9 }, ore, 0));
}

#[test]
fn take_output_partial() {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);

    // Nothing to take
    let taken = sim.machine_take_output(p, 10);
    assert!(taken.is_empty());

    // Seed one raw item directly and exercise the partial-take semantics.
    // Production is covered elsewhere: recipe machines by
    // `furnace_completes_cycle` (the sync reference path) and drills by the
    // drained-batch FFI tests (the miner is hint-only since F07, so the sync
    // path no longer produces through a drill).
    sim.debug_set_output_slot(
        p,
        0,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0,
        },
    );
    let taken = sim.machine_take_output(p, 10);
    assert_eq!(taken.item_id, ITEM_IRON_ORE);
    assert_eq!(taken.count, 1);
    // Nothing left after
    let taken = sim.machine_take_output(p, 10);
    assert!(taken.is_empty());
}

#[test]
fn furnace_completes_cycle() {
    // Non-regression test for the plan's snapshot: progress must PERSIST
    // between async ticks, otherwise no cycle ever completes.
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    assert!(sim.set_machine_recipe(p, 0)); // iron_ore → iron_ingot, 60 ticks

    // 99 minerai en entrée
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 99,
            wear: 0,
        },
        0,
    );

    // 2 cycles complets = 120 ticks
    for _ in 0..120 {
        sim.tick_blocking();
    }

    // La sortie doit contenir 2 lingots (2 cycles × 1)
    let taken = sim.machine_take_output(p, 10);
    assert_eq!(taken.item_id, ITEM_IRON_INGOT);
    assert_eq!(taken.count, 2);
}

/// Tick once through the async worker WITHOUT applying pending cycles (the
/// production path applies them through the drained-batch commit; the
/// synchronous `tick_blocking` applies them through `apply_ready_cycles`).
/// Used to observe the F04 hint-only worker contract directly.
fn tick_once_raw(sim: &mut FactorySim) {
    let _ = sim.request_tick(0.05);
    let mut spins = 0u32;
    while sim
        .tick_in_progress
        .load(std::sync::atomic::Ordering::Acquire)
    {
        std::thread::yield_now();
        spins += 1;
        if spins > 10_000_000 {
            break;
        }
    }
    sim.apply_results();
}

#[test]
fn hint_only_worker_defers_cycle_mutation_to_commit() {
    // F04 hint-only worker: the worker advances progress and marks the cycle
    // pending, but never consumes inputs or produces outputs itself. The
    // drained-batch commit (mirrored here by `apply_ready_cycles`) owns the
    // authoritative mutation.
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    assert!(sim.set_machine_recipe(p, 0)); // iron_ore -> iron_ingot, 60 ticks
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0,
        },
        0,
    );

    // Tick exactly to the cycle boundary without applying pending cycles.
    for _ in 0..60 {
        tick_once_raw(&mut sim);
    }

    // The worker marked the cycle pending and did NOT mutate the inventories.
    let machine = sim.get_machine(p).expect("machine present");
    assert!(machine.cycle_pending, "the completed cycle is pending");
    assert_eq!(machine.progress, 60, "progress held at the cycle length");
    assert!(
        machine
            .input
            .iter()
            .any(|s| s.item_id == ITEM_IRON_ORE && s.count == 1),
        "the worker did NOT consume the input"
    );
    assert!(
        machine.output.iter().all(|s| s.is_empty()),
        "the worker did NOT produce the output"
    );

    // A further tick must not re-advance or re-hint while pending.
    tick_once_raw(&mut sim);
    let machine = sim.get_machine(p).expect("machine present");
    assert!(machine.cycle_pending, "still pending after an extra tick");
    assert_eq!(
        machine.progress, 60,
        "progress did not advance while pending"
    );

    // Applying the ready cycles (what the batch commit does) mutates state.
    sim.apply_ready_cycles();
    let machine = sim.get_machine(p).expect("machine present");
    assert!(!machine.cycle_pending, "the pending cycle is cleared");
    assert_eq!(machine.progress, 0, "progress reset after the cycle");
    assert!(
        machine
            .output
            .iter()
            .any(|s| s.item_id == ITEM_IRON_INGOT && s.count == 1),
        "the commit produced the ingot"
    );
    assert!(
        machine
            .input
            .iter()
            .all(|s| s.item_id != ITEM_IRON_ORE || s.count == 0),
        "the commit consumed the input"
    );
}

#[test]
fn furnace_emits_cycle_complete_delta() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    sim.set_machine_recipe(p, 0);
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 10,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut cycles = 0;
    for _ in 0..60 {
        sim.tick_blocking();
        let deltas = poll(&mut sim, &mut buffer);
        for d in &deltas {
            if d.delta_type == DeltaType::CycleComplete {
                cycles += 1;
                let payload = unsafe { d.payload.cycle };
                // Phase 6b : format 2 entrées / 2 sorties — la recette 0
                // (1→1) utilise le premier slot, le second est vide.
                assert_eq!(payload.input_item_0, ITEM_IRON_ORE);
                assert_eq!(payload.input_count_0, 1);
                assert_eq!(payload.input_item_1, 0);
                assert_eq!(payload.input_count_1, 0);
                assert_eq!(payload.output_item_0, ITEM_IRON_INGOT);
                assert_eq!(payload.output_count_0, 1);
                assert_eq!(payload.output_item_1, 0);
                assert_eq!(payload.output_count_1, 0);
                assert_eq!(d.pos, p);
            }
        }
    }
    assert_eq!(cycles, 1, "exactement un CycleComplete après 60 ticks");
}

/// Regression: the synchronous path (tick_blocking) applies miner extractions
/// against the sim mirror — the same committed poststate as the production
/// batch (yield into the output, counter decremented, cycle consumed). Before
/// the fix, apply_ready_cycles discarded the pending miner cycle with NO
/// output and NO counter decrement: the drill spun forever without mining.
#[test]
fn sync_path_miner_cycle_produces_output_and_decrements_deposit() {
    let (mut sim, p) = miner_with_target(); // target ITEM_IRON_ORE, 100 remaining
    for _ in 0..MINER_CYCLE_TICKS {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(p, ITEM_IRON_ORE);
    assert_eq!(
        taken.count, 1,
        "one cycle yields one raw ore on the sync path"
    );
    let machine = sim.get_machine(p).unwrap();
    assert_eq!(
        machine.miner_ore_remaining, 99,
        "the mirror counter decrements by the yield"
    );
    assert_eq!(
        machine.progress, 0,
        "the cycle is consumed (progress reset)"
    );
    assert!(!machine.cycle_pending);

    // A second cycle completes too (the reset progress re-arms the drill).
    for _ in 0..MINER_CYCLE_TICKS {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(p, ITEM_IRON_ORE);
    assert_eq!(taken.count, 1, "the second cycle yields as well");
    assert_eq!(sim.get_machine(p).unwrap().miner_ore_remaining, 98);
}

#[test]
fn miner_without_target_stops() {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Miner);
    power_machine(&mut sim, p);
    // Pas de gisement : la foreuse ne produit rien (NoInput). Le hint-only
    // worker n'avance pas sans cible ; la production native-wins est testée
    // au niveau batch FFI (miner_extract_batch_native_wins) et la logique
    // d'extraction par les tests de règle (dry_run_miner_extract).
    for _ in 0..(MINER_CYCLE_TICKS * 2) {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(p, 10);
    assert_eq!(taken.count, 0, "sans gisement la foreuse ne produit rien");
}

#[test]
fn miner_set_target_rejects_non_miner() {
    // set_miner_target refuse les machines qui ne sont pas des miners.
    let mut sim = sim_with_threads();
    sim.add_machine(bp(5, 0, 0), MachineType::Furnace);
    assert!(!sim.set_miner_target(bp(5, 0, 0), ITEM_IRON_ORE, 10, 50));
}

// === F07: drill extraction rule — the native deposit counter is the single
// authority; the rule decrements it by the yield with a full-output reservation
// and refuses fail-closed on any non-Initialized native state. ===

fn iron_deposit_native(remaining: &str) -> NativeDepositState {
    NativeDepositState {
        ore_type: Some("factuanti:ore_iron".to_string()),
        ore_purity: Some("50".to_string()),
        ore_max: Some("1000".to_string()),
        ore_remaining: Some(remaining.to_string()),
    }
}

fn miner_with_target() -> (FactorySim, BlockPos) {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Miner);
    power_machine(&mut sim, p);
    assert!(sim.set_miner_target(p, ITEM_IRON_ORE, 100, 50));
    (sim, p)
}

#[test]
fn miner_extract_decrements_native_counter_and_produces() {
    let (sim, p) = miner_with_target();
    let run = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &iron_deposit_native("100"));
    assert_eq!(run.status, OP_STATUS_APPLIED);
    let post = run
        .poststate
        .expect("applied extraction carries a poststate");
    assert_eq!(
        post.deposit_remaining, 99,
        "the native counter decrements by the yield"
    );
    assert!(!post.deposit_exhausted);
    assert_eq!(post.deposit_ore_type, "factuanti:ore_iron");
    // Exactly one raw item of the target is reserved in the output.
    assert!(
        post.output
            .iter()
            .any(|s| s.item_id == ITEM_IRON_ORE && s.count == 1),
        "the drill output gains exactly the yield"
    );
}

#[test]
fn miner_extract_sequential_extractions_conserve() {
    // Conservation across sequential extractions (what the batch folds for two
    // miners on one deposit against a shared poststate): taken + remaining ==
    // max, the counter is never spent twice.
    let (sim, p) = miner_with_target();
    let mut native = iron_deposit_native("100");
    let r1 = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &native);
    assert_eq!(r1.status, OP_STATUS_APPLIED);
    native.ore_remaining = Some(r1.poststate.as_ref().unwrap().deposit_remaining.to_string());
    let r2 = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &native);
    assert_eq!(r2.status, OP_STATUS_APPLIED);
    let remaining = r2.poststate.as_ref().unwrap().deposit_remaining;
    assert_eq!(
        2u32 + remaining,
        100,
        "two extractions plus the remainder equal the max"
    );
}

#[test]
fn miner_extract_refuses_uninitialized_and_corrupt_fail_closed() {
    let (sim, p) = miner_with_target();
    // Uninitialized (every field absent): refused, never fabricated or clamped.
    let run = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &NativeDepositState::default());
    assert_eq!(run.status, OP_STATUS_INVALID);
    assert!(run.poststate.is_none());
    // Corrupt (a partial metadata set): refused fail-closed.
    let corrupt = NativeDepositState {
        ore_type: Some("factuanti:ore_iron".to_string()),
        ore_purity: Some("50".to_string()),
        ore_max: Some("1000".to_string()),
        ore_remaining: None,
    };
    let run = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &corrupt);
    assert_eq!(run.status, OP_STATUS_INVALID);
    assert!(run.poststate.is_none());
}

#[test]
fn miner_extract_exhausted_and_no_target_refuse() {
    let (sim, p) = miner_with_target();
    // Initialized zero: exhausted, refused without mutation.
    let run = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &iron_deposit_native("0"));
    assert_eq!(run.status, OP_STATUS_REFUSED_NO_INPUT);
    assert!(run.poststate.is_none());
    // No deposit target: the drill is stopped.
    let mut sim2 = sim_with_threads();
    let q = BlockPos { x: 7, y: 0, z: 0 };
    sim2.add_machine(q, MachineType::Miner);
    power_machine(&mut sim2, q);
    // miner_target_item stays 0 (never set) -> refused NoInput.
    let run = sim2.dry_run_miner_extract(q, "factuanti:ore_iron", &iron_deposit_native("100"));
    assert_eq!(run.status, OP_STATUS_REFUSED_NO_INPUT);
}

#[test]
fn miner_extract_output_full_holds_the_deposit() {
    let (mut sim, p) = miner_with_target();
    // Fill every output slot to the registry limit: the next extraction must
    // hold the deposit (OutputFull), neither decrementing nor truncating.
    let machine = sim.machines.get_mut(&p).unwrap();
    let limit = stack_limit(ITEM_IRON_ORE);
    for slot in machine.output.iter_mut() {
        *slot = ItemStack {
            item_id: ITEM_IRON_ORE,
            count: limit as u16,
            wear: 0,
        };
    }
    let run = sim.dry_run_miner_extract(p, "factuanti:ore_iron", &iron_deposit_native("100"));
    assert_eq!(run.status, OP_STATUS_REFUSED_OUTPUT_FULL);
    assert!(
        run.poststate.is_none(),
        "a full output holds the deposit untouched"
    );
}

// === F07: manual-dig rule — Rust owns the dig DECISION (full-inventory
// preflight, first-use init, depletion, discovery); the engine keeps inventory
// STORAGE. The yield simulation is a pure conservation rule: the whole 1-unit
// yield must fit the COMPLETE inventory or the dig is refused before mutation.

use super::persistence::native_store::{InventorySlot, ItemMetadata, PlayerList, PlayerStore};

/// A player inventory with a single "main" list of `size` slots; `filled`
/// carries the `(slot_index, item_id, count)` of the occupied slots (every
/// other slot is empty).
fn player_inventory(size: u32, filled: &[(u32, u16, u32)]) -> PlayerStore {
    let slots: Vec<InventorySlot> = (0..size)
        .map(|i| {
            let mut slot = InventorySlot {
                slot_index: i,
                item_id: 0,
                count: 0,
                item_metadata: ItemMetadata::default(),
            };
            for &(si, iid, cnt) in filled {
                if si == i {
                    slot.item_id = iid as u32;
                    slot.count = cnt;
                }
            }
            slot
        })
        .collect();
    PlayerStore {
        version: 1,
        touched_lists: vec![PlayerList {
            name: b"main".to_vec(),
            list_size: size,
            touched_slots: slots,
        }],
    }
}

fn raw_iron_normal_id() -> u16 {
    crate::content::item_registry().name_to_id("factuanti:raw_iron_ore_normal")
}

#[test]
fn manual_dig_yield_preflight_fits_and_refuses() {
    let drop = ITEM_RAW_COAL_IMPURE; // stack_limit 999
                                     // An empty inventory accepts the yield (an empty slot).
    let inv = player_inventory(32, &[]);
    assert!(super::simulate_manual_dig_yield(&inv, drop, 1));
    // A stack with room accepts it (merge).
    let inv = player_inventory(32, &[(0, drop, 5)]);
    assert!(super::simulate_manual_dig_yield(&inv, drop, 1));
    // Every slot at the registry limit: the yield does not fit -> refused.
    let limit = stack_limit(drop);
    let full: Vec<(u32, u16, u32)> = (0..32).map(|i| (i, drop, limit)).collect();
    let inv = player_inventory(32, &full);
    assert!(!super::simulate_manual_dig_yield(&inv, drop, 1));
    // A multi-unit yield with only partial room and NO empty slot to absorb
    // the leftover refuses the WHOLE yield (conservation: never split off or
    // drop a leftover). 31 slots at the limit + 1 slot with 2 free = 2 free
    // total, less than the 3-unit yield.
    let mut partial: Vec<(u32, u16, u32)> = (0..31).map(|i| (i, drop, limit)).collect();
    partial.push((31, drop, limit - 2));
    let inv = player_inventory(32, &partial);
    assert!(!super::simulate_manual_dig_yield(&inv, drop, 3));
}

#[test]
fn manual_dig_yield_writes_merge_then_use_empty_slot() {
    let drop = ITEM_RAW_COAL_IMPURE;
    // Merge into the existing stack with room.
    let inv = player_inventory(32, &[(0, drop, 5)]);
    let writes = super::manual_dig_yield_writes(&inv, drop, 1).expect("fits");
    assert_eq!(writes, vec![(0, drop, 6)], "merges into the existing stack");
    // No room in existing stacks -> the first empty slot takes the yield.
    let limit = stack_limit(drop);
    let inv = player_inventory(32, &[(0, drop, limit)]);
    let writes = super::manual_dig_yield_writes(&inv, drop, 1).expect("fits");
    assert_eq!(writes, vec![(1, drop, 1)], "uses the next empty slot");
    // Zero units -> no writes.
    let inv = player_inventory(32, &[]);
    assert_eq!(
        super::manual_dig_yield_writes(&inv, drop, 0).unwrap().len(),
        0
    );
    // An unknown item fails closed (no fabricated ceiling).
    let inv = player_inventory(32, &[]);
    assert!(super::manual_dig_yield_writes(&inv, 65535, 1).is_none());
}

#[test]
fn manual_dig_initialized_decrements_and_places_yield() {
    let sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    let inv = player_inventory(32, &[]);
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &iron_deposit_native("100"),
        &inv,
        Some(12345),
    );
    assert_eq!(run.status, OP_STATUS_APPLIED);
    assert_eq!(run.decision, 1, "Extract");
    let post = run.poststate.expect("applied dig carries a poststate");
    assert_eq!(post.deposit_remaining, 99, "decrements by the 1-unit yield");
    assert!(!post.first_use);
    assert!(!post.exhausts);
    assert_eq!(post.deposit_ore_type, "factuanti:ore_iron");
    // The yield is the iron normal-grade raw item in an empty slot.
    assert_eq!(post.player_writes, vec![(0, raw_iron_normal_id(), 1)]);
    // Discovery carries the canonical BASE resource id (never a raw grade).
    assert_eq!(post.discover_base_item, 10, "iron base resource item");
}

#[test]
fn manual_dig_first_use_initializes_atomically() {
    let sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    // Uninitialized (every field absent): the first dig derives the candidate
    // and commits it together with the decrement (remaining = max - 1).
    let inv = player_inventory(32, &[]);
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &NativeDepositState::default(),
        &inv,
        Some(12345),
    );
    assert_eq!(run.status, OP_STATUS_APPLIED);
    let post = run.poststate.expect("first-use dig applies");
    assert!(post.first_use, "uninitialized -> first-use init");
    assert_eq!(post.deposit_ore_type, "factuanti:ore_iron");
    assert_eq!(post.deposit_max, 3000, "iron initial_amount");
    assert_eq!(post.deposit_remaining, post.deposit_max - 1);
    assert!(!post.exhausts);
}

#[test]
fn manual_dig_refusals_are_typed_and_mutation_free() {
    let sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    let inv = player_inventory(32, &[]);
    // Initialized zero -> RefusedEmpty (only an initialized zero is empty).
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &iron_deposit_native("0"),
        &inv,
        Some(12345),
    );
    assert_eq!(run.status, OP_STATUS_REFUSED_NO_INPUT);
    assert_eq!(run.decision, 3);
    assert!(run.poststate.is_none());
    // Uninitialized WITHOUT a seed -> fail closed (never a wrong-seed init).
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &NativeDepositState::default(),
        &inv,
        None,
    );
    assert_eq!(run.status, OP_STATUS_INVALID);
    assert_eq!(run.decision, 0);
    // Corrupt (partial metadata) -> INVALID, never completed/clamped/empty.
    let corrupt = NativeDepositState {
        ore_type: Some("factuanti:ore_iron".to_string()),
        ore_purity: Some("50".to_string()),
        ore_max: Some("1000".to_string()),
        ore_remaining: None,
    };
    let run = sim.dry_run_manual_dig(pos, "factuanti:ore_iron", &corrupt, &inv, Some(12345));
    assert_eq!(run.status, OP_STATUS_INVALID);
    assert_eq!(run.decision, 0);
    // Full inventory -> RefusedInventoryFull (refuse before any mutation).
    let drop = raw_iron_normal_id();
    let limit = stack_limit(drop);
    let full: Vec<(u32, u16, u32)> = (0..32).map(|i| (i, drop, limit)).collect();
    let full_inv = player_inventory(32, &full);
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &iron_deposit_native("100"),
        &full_inv,
        Some(12345),
    );
    assert_eq!(run.status, OP_STATUS_REFUSED_OUTPUT_FULL);
    assert_eq!(run.decision, 2);
    assert!(run.poststate.is_none());
}

#[test]
fn manual_dig_exhaustion_flags_the_last_unit() {
    let sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    let inv = player_inventory(32, &[]);
    // The last unit: remaining 1 -> 0, exhausts.
    let run = sim.dry_run_manual_dig(
        pos,
        "factuanti:ore_iron",
        &iron_deposit_native("1"),
        &inv,
        Some(12345),
    );
    assert_eq!(run.status, OP_STATUS_APPLIED);
    let post = run.poststate.unwrap();
    assert_eq!(post.deposit_remaining, 0);
    assert!(post.exhausts, "the last unit exhausts the deposit");
}

#[test]
fn furnace_no_input_state_delta() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    sim.set_machine_recipe(p, 0);

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();
    let deltas = poll(&mut sim, &mut buffer);

    // Premier tick : état NoInput (recette sélectionnée, rien en entrée)
    let state_changes: Vec<_> = deltas
        .iter()
        .filter(|d| d.delta_type == DeltaType::MachineStateChange)
        .collect();
    assert!(!state_changes.is_empty());
    let payload = unsafe { state_changes[0].payload.state_change };
    assert_eq!(payload.new_state, MachineState::NoInput);
}

#[test]
fn furnace_output_full_state() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    sim.set_machine_recipe(p, 0);

    // Phase 6b.3: fill every output slot to the registry ceiling (999
    // ingots). Reaching that through production would take ~4000 cycles,
    // so the slots are set directly via the test-only helper.
    let ingot_limit = stack_limit(ITEM_IRON_INGOT) as u16;
    for slot in 0..4 {
        sim.debug_set_output_slot(
            p,
            slot,
            ItemStack {
                item_id: ITEM_IRON_INGOT,
                count: ingot_limit,
                wear: 0,
            },
        );
    }
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 99,
            wear: 0
        },
        0
    ));

    // Output full (every slot at the ceiling): the F11 contract holds the
    // machine at the READY commit (progress == time_ticks), never pre-ready.
    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut deltas: Vec<SimDelta> = Vec::new();
    for _ in 0..64 {
        sim.tick_blocking();
        deltas.extend(poll(&mut sim, &mut buffer));
    }
    let has_output_full = deltas.iter().any(|d| {
        d.delta_type == DeltaType::MachineStateChange
            && unsafe { d.payload.state_change }.new_state == MachineState::OutputFull
    });
    assert!(has_output_full, "OutputFull expected when output is full");

    // Phase 6b.3: the input is NOT consumed when the output is full.
    let machine = sim.get_machine(p).unwrap();
    let ore: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_IRON_ORE)
        .map(|s| s.count)
        .sum();
    assert_eq!(ore, 99, "input preserved when output is full");
}

#[test]
fn purifier_count_aware_no_truncation() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Purifier);
    power_machine(&mut sim, p);
    // Recipe 36: 4 raw_coal_impure -> 1 coal (concentrate) + 3 gangue.
    assert!(sim.set_machine_recipe(p, 36));

    // Split semantics (remediation wave 2): the gangue output spreads across
    // partial stacks (the add_to_slots rule). Slots at ceiling-2 offer 6 room
    // total: the 3 gangue fits (2 + 1) and the cycle COMPLETES.
    let gangue_limit = stack_limit(ITEM_GANGUE);
    sim.debug_set_output_slot(
        p,
        0,
        ItemStack {
            item_id: ITEM_COAL,
            count: 500,
            wear: 0,
        },
    );
    for slot in 1..4 {
        sim.debug_set_output_slot(
            p,
            slot,
            ItemStack {
                item_id: ITEM_GANGUE,
                count: (gangue_limit - 2) as u16,
                wear: 0,
            },
        );
    }
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0
        },
        0
    ));

    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut deltas: Vec<SimDelta> = Vec::new();
    for _ in 0..64 {
        sim.tick_blocking();
        deltas.extend(poll(&mut sim, &mut buffer));
    }

    // The cycle completed: inputs consumed, outputs produced, nothing
    // truncated (gangue split 2 + 1 across the partial stacks).
    let machine = sim.get_machine(p).unwrap();
    let gangue: u32 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_GANGUE)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(
        gangue,
        3 * (gangue_limit - 2) + 3,
        "gangue split across partial stacks, nothing truncated"
    );
    let coal: u32 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_COAL)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(coal, 501, "concentrate produced");
    let raw: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_RAW_COAL_IMPURE)
        .map(|s| s.count)
        .sum();
    assert_eq!(raw, 0, "inputs consumed by the completed cycle");

    // Refusal when the TOTAL gangue room is insufficient: two full slots and
    // one at ceiling-2 (room 2 < 3) -> OutputFull hold, input preserved.
    for slot in 1..3 {
        sim.debug_set_output_slot(
            p,
            slot,
            ItemStack {
                item_id: ITEM_GANGUE,
                count: gangue_limit as u16,
                wear: 0,
            },
        );
    }
    sim.debug_set_output_slot(
        p,
        3,
        ItemStack {
            item_id: ITEM_GANGUE,
            count: (gangue_limit - 2) as u16,
            wear: 0,
        },
    );
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0
        },
        0
    ));

    deltas.clear();
    for _ in 0..64 {
        sim.tick_blocking();
        deltas.extend(poll(&mut sim, &mut buffer));
    }
    let has_output_full = deltas.iter().any(|d| {
        d.delta_type == DeltaType::MachineStateChange
            && unsafe { d.payload.state_change }.new_state == MachineState::OutputFull
    });
    assert!(
        has_output_full,
        "OutputFull expected: total gangue room (2) < recipe output (3)"
    );

    // No truncation + input preserved.
    let machine = sim.get_machine(p).unwrap();
    let gangue: u32 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_GANGUE)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(
        gangue,
        2 * gangue_limit + (gangue_limit - 2),
        "gangue stacks untouched (no truncation)"
    );
    let raw: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_RAW_COAL_IMPURE)
        .map(|s| s.count)
        .sum();
    assert_eq!(
        raw, 4,
        "input preserved when output cannot hold the full count"
    );
}

// === 6b.3 / F03: every stack limit comes from the registry ==================
// The fabricated MAX_STACK_SIZE = 99 fallback is gone: stack_limit returns the
// registry ceiling, or 0 (reject) for an id the content never registered.

#[test]
fn stack_limit_unknown_id_is_zero() {
    // id_space() = max registered id + 1, so it is guaranteed unregistered.
    let space = crate::content::item_registry().id_space();
    assert_eq!(
        stack_limit(space as u16),
        0,
        "an unregistered id must yield 0 (reject), never a fabricated 99"
    );
    // A registered raw item keeps its real high registry limit (not 99).
    assert!(
        stack_limit(ITEM_RAW_COAL_IMPURE) > 99,
        "raw coal must use the registry ceiling (999), not the old 99"
    );
}

#[test]
fn machine_put_input_rejects_unknown_id() {
    // F03/6b.3: an id absent from the registry is rejected (limit 0), not
    // stored as a 0-count stack nor silently capped at 99.
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    let unknown = crate::content::item_registry().id_space() as u16;
    assert!(!sim.machine_put_input(
        p,
        ItemStack {
            item_id: unknown,
            count: 5,
            wear: 0
        },
        0
    ));
    let machine = sim.get_machine(p).unwrap();
    assert!(
        machine.input[0].is_empty(),
        "rejected input leaves the slot empty"
    );
}

#[test]
fn belt_merge_uses_registry_limit_not_hardcoded_99() {
    // 6b.3: the belt -> machine input merge caps at the item's real registry
    // limit (raw coal = 999), not the old hardcoded MAX_STACK_SIZE = 99.
    let bp = BlockPos { x: 0, y: 0, z: 0 };
    let mut machine = super::machine::Machine::new(bp, MachineType::Furnace);
    // Fill every input slot so the empty-slot branch cannot fire and the merge
    // branch is the only path. Each slot holds 95 raw coal.
    for slot in machine.input.iter_mut() {
        *slot = ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 95,
            wear: 0,
        };
    }
    // Merging 10 more -> 105 in the first slot: allowed under the 999 registry
    // limit, rejected under the old 99 ceiling.
    let merged = super::belt::insert_into_machine_input(&mut machine, ITEM_RAW_COAL_IMPURE, 10);
    assert_eq!(
        merged,
        Some(0),
        "merge must succeed under the registry limit"
    );
    assert_eq!(
        machine.input[0].count, 105,
        "merged count uses the registry cap"
    );
}

#[test]
fn all_recipe_items_are_registered() {
    // F03/6b.3 precondition guard: every recipe slot a machine can actually
    // consume or produce references a registered item (RecipeBuilder turns an
    // unknown name into an EMPTY slot), so the machine machinery never calls
    // stack_limit with an unknown id. This is what makes removing the
    // fabricated MAX_STACK_SIZE fallback safe.
    let recipes = super::recipe::RecipeRegistry::new();
    let mut checked = 0usize;
    for recipe in recipes.all() {
        for slot in recipe.inputs.iter().chain(recipe.outputs.iter()) {
            if !slot.is_used() {
                continue;
            }
            assert!(
                stack_limit(slot.item) > 0,
                "recipe {} references unregistered item id {}",
                recipe.id,
                slot.item
            );
            checked += 1;
        }
    }
    assert!(
        checked > 0,
        "expected the recipe registry to have used slots"
    );
}

#[test]
fn delta_sequence_is_ordered() {
    // Séquence attendue pour un cycle de furnace :
    //  tick 1 : MachineStateChange(Running) + MachineProgress(1)
    //  ticks 2..59 : MachineProgress(n)
    //  tick 60 : MachineProgress(60) + CycleComplete
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    sim.set_machine_recipe(p, 0);
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 99,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut all: Vec<SimDelta> = Vec::new();
    for _ in 0..60 {
        sim.tick_blocking();
        all.extend(poll(&mut sim, &mut buffer));
    }

    // Premier delta : passage en Running
    assert_eq!(all[0].delta_type, DeltaType::MachineStateChange);
    assert_eq!(
        unsafe { all[0].payload.state_change }.new_state,
        MachineState::Running
    );
    // Dernier delta : CycleComplete
    let last = all[all.len() - 1];
    assert_eq!(last.delta_type, DeltaType::CycleComplete);
    // Un seul CycleComplete
    assert_eq!(
        all.iter()
            .filter(|d| d.delta_type == DeltaType::CycleComplete)
            .count(),
        1
    );
    // Progression strictement croissante sur les MachineProgress
    let mut prev = 0u32;
    for d in all
        .iter()
        .filter(|d| d.delta_type == DeltaType::MachineProgress)
    {
        let n = unsafe { d.payload.progress }.new_progress;
        assert!(n > prev, "progression monotone: {} > {}", n, prev);
        prev = n;
    }
    assert_eq!(prev, 60);
}

#[test]
fn removed_machine_stops_producing() {
    let mut sim = sim_with_threads();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Miner);
    power_machine(&mut sim, p);

    // Un demi-cycle
    for _ in 0..(MINER_CYCLE_TICKS / 2) {
        sim.tick_blocking();
    }
    // Retirer la machine en cours de "production"
    sim.remove_machine(p);
    // Ticker encore : plus rien ne doit se produire
    for _ in 0..(MINER_CYCLE_TICKS * 2) {
        sim.tick_blocking();
    }
    assert_eq!(sim.machine_count(), 0);

    // Remettre une machine neuve au même endroit : état vierge
    sim.add_machine(p, MachineType::Miner);
    let taken = sim.machine_take_output(p, 10);
    assert!(taken.is_empty(), "une machine neuve n'a rien en sortie");
}

#[test]
fn empty_sim_request_tick_returns_false() {
    let mut sim = sim_with_threads();
    assert!(!sim.request_tick(0.05));
    sim.add_machine(BlockPos { x: 0, y: 0, z: 0 }, MachineType::Miner);
    assert!(sim.request_tick(0.05));
}

// ============================================================================
// F04 step 4 — generation-safe worker publication: the worker deltas travel
// inside TickResults and publish (or drop) TOGETHER with the snapshots.
// ============================================================================

fn wait_for_worker(sim: &FactorySim) {
    let mut spins = 0u32;
    while sim
        .tick_in_progress
        .load(std::sync::atomic::Ordering::Acquire)
    {
        std::thread::yield_now();
        spins += 1;
        assert!(spins < 10_000_000, "worker did not finish");
    }
}

#[test]
fn stale_results_and_deltas_dropped_together() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    assert!(sim.set_machine_recipe(p, 0));
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0
        },
        0
    ));

    // The worker runs one tick and publishes its results (generation G).
    assert!(sim.request_tick(0.05));
    wait_for_worker(&sim);

    // An actual native event bumps the generation (and purges the queue).
    let throwaway = BlockPos { x: 99, y: 0, z: 0 };
    sim.add_machine(throwaway, MachineType::Furnace);
    sim.remove_machine(throwaway);
    assert_ne!(sim.current_generation, 0);

    // Poll: the stale results are dropped TOGETHER — no snapshot, no deltas.
    let mut buffer = vec![SimDelta::dummy(); 64];
    let deltas = poll(&mut sim, &mut buffer);
    assert!(
        deltas.is_empty(),
        "a stale tick must not publish any delta, got {:?}",
        deltas.len()
    );

    // The machine reference state is untouched (the stale snapshot dropped).
    let machine = sim.machines.get(&p).expect("machine present");
    assert_eq!(machine.progress, 0, "the stale progress must not apply");
    assert_eq!(machine.input[0].item_id, ITEM_IRON_ORE);
    assert_eq!(machine.input[0].count, 1);
}

#[test]
fn same_generation_publishes_exactly_once() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(p, MachineType::Furnace);
    power_machine(&mut sim, p);
    assert!(sim.set_machine_recipe(p, 0));
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0
        },
        0
    ));

    // One tick, no mutation during it: the results publish exactly once.
    assert!(sim.request_tick(0.05));
    wait_for_worker(&sim);
    let mut buffer = vec![SimDelta::dummy(); 64];
    let deltas = poll(&mut sim, &mut buffer);
    assert!(!deltas.is_empty(), "the fresh tick publishes its deltas");
    assert!(
        deltas
            .iter()
            .any(|d| d.delta_type == DeltaType::MachineProgress),
        "the progress delta publishes with the snapshots"
    );
    let machine = sim.machines.get(&p).expect("machine present");
    assert_eq!(machine.progress, 1, "the fresh snapshot applies");

    // A second poll without a new tick publishes nothing more (no duplicate).
    let deltas2 = poll(&mut sim, &mut buffer);
    assert!(deltas2.is_empty(), "publication is exactly once");
}

// ============================================================================
// Phase 3 — belts
// ============================================================================

use super::belt::BELT_MK1_SPEED;
use super::{BeltDirection, BeltItem};

fn bp(x: i16, y: i16, z: i16) -> BlockPos {
    BlockPos { x, y, z }
}

#[test]
fn belt_add_and_remove() {
    let mut sim = sim_with_threads();
    assert_eq!(sim.belt_count(), 0);

    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    assert_eq!(sim.belt_count(), 2);

    assert!(sim.remove_belt(bp(0, 0, 0)).is_some());
    assert_eq!(sim.belt_count(), 1);
    assert!(sim.remove_belt(bp(0, 0, 0)).is_none()); // déjà retiré
    assert_eq!(sim.belt_count(), 1);
}

#[test]
fn belt_item_progresses_and_arrives() {
    let mut sim = sim_with_threads();
    // Belt toward a chest at (1,0,0): the arrived item emits a typed
    // transfer intent (F04 step 11) toward the known container.
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    assert!(sim.create_container(bp(1, 0, 0), &[("output", 8)]));
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );

    // 255 / 8 ≈ 32 ticks pour traverser
    for _ in 0..32 {
        sim.tick_blocking();
    }

    // F04 step 11: the arrived item STAYS on the belt (progress 255) until
    // its transfer is approved by the drained batch — full backpressure
    // leaves the ENTIRE leftover at source, never a loss.
    assert_eq!(sim.belt_item_total(), 1, "l'item attendu reste sur le belt");

    let mut buffer = vec![SimDelta::dummy(); 64];
    let deltas: Vec<SimDelta> = {
        let n = sim.poll_deltas(&mut buffer);
        buffer[..n].to_vec()
    };
    let intents: Vec<&SimDelta> = deltas
        .iter()
        .filter(|d| {
            if d.delta_type != DeltaType::TransferIntent {
                return false;
            }
            let t = unsafe { d.payload.transfer };
            t.to_x == 1 && t.to_y == 0 && t.to_z == 0
        })
        .collect();
    assert!(
        !intents.is_empty(),
        "l'item arrivé doit émettre un TransferIntent vers la cible"
    );
    let t = unsafe { intents[0].payload.transfer };
    assert_eq!(t.item_id, ITEM_IRON_ORE);
    assert_eq!(t.count, 1);
    assert_eq!(t.from_x, 0); // la source est le belt
    assert_eq!(t.to_slot, -1); // premier slot disponible côté destination
}

#[test]
fn belt_to_belt_transfer() {
    let mut sim = sim_with_threads();
    // A (East) → B (East) → vide
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );

    // ~32 ticks : l'item traverse A, transféré à B, puis traverse B.
    for _ in 0..32 {
        sim.tick_blocking();
    }
    // L'item est sur B (ou vient d'arriver vers le vide)
    // → on vérifie d'abord le transfert intermédiaire : après ~16 ticks
    // l'item devrait être sur B.
    let mut sim2 = sim_with_threads();
    sim2.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim2.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim2.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );
    for _ in 0..20 {
        sim2.tick_blocking();
    }
    // À mi-parcours : l'item a quitté A (32 ticks pour traverser) et
    // est sur B ou a quitté B... vérifions juste qu'il n'est pas perdu :
    // il doit avoir été vu sur B à un moment. On rejoue plus précisément :
    let mut sim3 = sim_with_threads();
    sim3.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim3.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim3.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );
    let mut seen_on_b = false;
    for _ in 0..40 {
        sim3.tick_blocking();
        if let Some(b) = sim3.belts.get(&bp(1, 0, 0)) {
            if !b.items.is_empty() {
                seen_on_b = true;
                break;
            }
        }
    }
    assert!(seen_on_b, "l'item doit transiter par le belt B");
    let _ = sim;
}

#[test]
fn belt_to_machine_emits_transfer_intent() {
    let mut sim = sim_with_threads();
    // Belt (East) → furnace en (1,0,0)
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_machine(bp(1, 0, 0), MachineType::Furnace);
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 3,
            progress: 0,
        },
    );

    // ~32 ticks de traversée + 1 tick de résolution
    for _ in 0..34 {
        sim.tick_blocking();
    }

    // F04 step 11: the belt→machine move is NATIVE-crossing — the worker
    // emits a typed TransferIntent (the drained batch owns the native input
    // list write + the machine mirror reconciliation). The synchronous tick
    // never mutates the machine mirror, and the item stays on the belt until
    // the batch approves (full backpressure, never a loss).
    let machine = sim.machines.get(&bp(1, 0, 0)).unwrap();
    assert!(
        machine.input.iter().all(|s| s.is_empty()),
        "le batch possessif écrit la liste native, pas le tick synchrone"
    );
    assert_eq!(sim.belt_item_total(), 1, "l'item reste à la source");

    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let intents: Vec<&SimDelta> = buffer[..n]
        .iter()
        .filter(|d| {
            if d.delta_type != DeltaType::TransferIntent {
                return false;
            }
            let t = unsafe { d.payload.transfer };
            t.to_x == 1 && t.to_y == 0 && t.to_z == 0
        })
        .collect();
    assert!(
        !intents.is_empty(),
        "l'arrivée sur une machine doit émettre un TransferIntent"
    );
    let t = unsafe { intents[0].payload.transfer };
    assert_eq!(t.item_id, ITEM_IRON_ORE);
    assert_eq!(t.count, 3);
    assert_eq!(t.to_list, 0, "la destination est la liste d'entrée");
    assert_eq!(t.to_slot, -1, "premier slot disponible");
}

#[test]
fn machine_ejects_output_to_adjacent_belt() {
    let mut sim = sim_with_threads();
    // Miner en (0,0,0), belt à sa droite (East)
    sim.add_machine(bp(0, 0, 0), MachineType::Miner);
    power_machine(&mut sim, bp(0, 0, 0));
    sim.set_miner_target(bp(0, 0, 0), ITEM_IRON_ORE, 100, 50);
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);

    // The drill is hint-only since F07 (extraction runs through the drained
    // batch, not the sync tick), so seed its output directly.
    sim.debug_set_output_slot(
        bp(0, 0, 0),
        0,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0,
        },
    );
    for _ in 0..5 {
        sim.tick_blocking();
    }

    // F04 step 11: the ejection is a typed TransferIntent hint — the drained
    // batch owns the native source decrement, the belt insertion (batch Rust
    // delta) and the machine mirror reconciliation. The synchronous tick
    // mutates NOTHING: the item stays in the machine output (full
    // backpressure until approval), and the belt stays empty.
    let miner = sim.machines.get(&bp(0, 0, 0)).unwrap();
    let total_output: u16 = miner.output.iter().map(|s| s.count).sum();
    assert_eq!(
        total_output, 1,
        "la sortie du miner reste à la source tant que le batch ne l'approuve pas"
    );
    assert_eq!(
        sim.belt_item_total(),
        0,
        "le belt ne reçoit l'item qu'après l'approbation du batch"
    );

    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let intents: Vec<&SimDelta> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::TransferIntent)
        .collect();
    assert!(
        !intents.is_empty(),
        "l'éjection doit émettre un TransferIntent vers le belt voisin"
    );
    let t = unsafe { intents[0].payload.transfer };
    assert_eq!(t.from_x, 0, "la source est le miner");
    assert_eq!(t.to_x, 1, "la destination est le belt voisin");
    assert_eq!(t.from_list, 1, "la source est la liste de sortie");
    assert_eq!(t.from_slot, 0, "slot de sortie exact");
    assert_eq!(t.item_id, ITEM_IRON_ORE);
    assert_eq!(t.count, 1);
}

#[test]
fn backpressure_item_not_lost_when_target_full() {
    let mut sim = sim_with_threads();
    // Belt A (East) → belt B (East) → furnace dont l'input est plein.
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_machine(bp(2, 0, 0), MachineType::Furnace);

    // Fill the furnace input with a REGISTERED item that differs from the belt
    // ore (iron ingot != iron ore), so the incoming iron ore finds neither an
    // empty slot nor a matching stack to merge into -> the transfer is refused
    // (backpressure) and the item must bounce, never be lost.
    // (6b.3/F03: an unregistered filler id is now rejected by machine_put_input,
    // so the filler must be a real registry item.)
    for slot in 0..4u8 {
        assert!(sim.machine_put_input(
            bp(2, 0, 0),
            ItemStack {
                item_id: ITEM_IRON_INGOT,
                count: 99,
                wear: 0
            },
            slot,
        ));
    }

    // Poser un item sur A
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );

    // Beaucoup de ticks : l'item arrive à B, B ne peut pas transférer
    // (furnace pleine) → backpressure : l'item rebondit vers A.
    // Il ne doit JAMAIS être perdu.
    for _ in 0..200 {
        sim.tick_blocking();
    }

    assert!(
        sim.belt_item_total() >= 1,
        "l'item doit rester sur les belts (backpressure), pas être perdu"
    );
}

#[test]
fn chain_belt_furnace_belt_chest() {
    // Critère de sortie phase 3, adapté à F04 step 11 : une ligne
    //   belts → furnace → belts → chest
    // transfère des items automatiquement. Les traversées belt→belt (Rust
    // seules) restent pilotées par le tick ; aux frontieres natives
    // (belt→machine, belt→chest) le worker n'émet plus qu'un TransferIntent
    // typé — le batch drainé possède l'écriture native et la réconciliation
    // des miroirs (couvert par les tests FFI du batch). En monde synchrone
    // (sans batch) la chaîne s'arrête donc à la frontière furnace : les items
    // Y RESTENT (backpressure complète, jamais de perte) et un intent vers la
    // furnace est émis.
    let mut sim = sim_with_threads();

    // Belts (1..3, 0, 0) direction East → furnace en (4,0,0)
    for x in 1..4 {
        sim.add_belt(bp(x, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    }
    // Furnace avec la recette ore→ingot
    sim.add_machine(bp(4, 0, 0), MachineType::Furnace);
    power_machine(&mut sim, bp(4, 0, 0));
    sim.set_machine_recipe(bp(4, 0, 0), 0);
    // Belts (5,6, 0, 0) direction East → chest en (7,0,0)
    for x in 5..7 {
        sim.add_belt(bp(x, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    }
    // (7,0,0) : pas dans la simulation → "chest" (intent typé au batch)

    // Seed de quelques minerai sur le premier belt (la source de la chaîne).
    for _ in 0..3 {
        sim.belt_push_item(
            bp(1, 0, 0),
            BeltItem {
                item_id: ITEM_IRON_ORE,
                count: 1,
                progress: 0,
            },
        );
    }

    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut furnace_intents: Vec<u16> = Vec::new();
    let mut chest_intents: Vec<u16> = Vec::new();

    // 400 ticks : les 3 belts d'amont (~96) suffisent à amener les items à
    // la frontière furnace ; au-delà, les items attendent leur approbation.
    for _ in 0..400 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        for d in buffer[..n].iter() {
            if d.delta_type != DeltaType::TransferIntent {
                continue;
            }
            let t = unsafe { d.payload.transfer };
            let to = bp(t.to_x, t.to_y, t.to_z);
            if to == bp(4, 0, 0) {
                furnace_intents.push(t.item_id);
            } else if to == bp(7, 0, 0) {
                chest_intents.push(t.item_id);
            }
        }
    }

    // La frontière furnace a bien émis des intents (le minerai y est arrivé).
    assert!(
        !furnace_intents.is_empty(),
        "la frontière belt→furnace doit émettre un TransferIntent"
    );
    assert!(
        furnace_intents.iter().all(|&id| id == ITEM_IRON_ORE),
        "seul le minerai seedé arrive à la frontière furnace"
    );
    // Le chest (aval de la furnace) ne reçoit RIEN en monde synchrone : la
    // furnace n'a jamais reçu d'entrée (le batch possède l'écriture native),
    // donc aucun cycle, aucune sortie, aucun éjection.
    assert!(
        chest_intents.is_empty(),
        "le chest ne doit rien recevoir sans batch approuvant la frontière"
    );

    // CONSERVATION : les 3 items du seed existent toujours (sur les belts
    // amont ou en attente à la frontière) — jamais perdus, jamais dupliqués.
    assert_eq!(
        sim.belt_item_total(),
        3,
        "les 3 items du seed doivent tous exister (backpressure, pas de perte)"
    );
    // La furnace n'a pas d'entrée ni de sortie (le tick synchrone ne mute
    // jamais son miroir — le batch le réconcilie de la vérité native).
    let furnace = sim.machines.get(&bp(4, 0, 0)).unwrap();
    assert!(
        furnace.input.iter().all(|s| s.is_empty()),
        "l'entrée de la furnace n'est écrite que par le batch"
    );
    assert!(
        furnace.output.iter().all(|s| s.is_empty()),
        "la sortie de la furnace reste vide sans cycle"
    );
}

#[test]
fn belt_visual_delta_emitted() {
    let mut sim = sim_with_threads();
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );

    sim.tick_blocking();
    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let visual: Vec<&SimDelta> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::BeltVisualUpdate)
        .collect();
    assert!(
        !visual.is_empty(),
        "un delta visuel doit émettre pour le belt"
    );
    let payload = unsafe { visual[0].payload.belt_visual };
    assert_eq!(payload.item_count, 1);
    assert_eq!(payload.first_item_id, ITEM_IRON_ORE);
}

// ============================================================================
// Phase 4 — réseau électrique
// ============================================================================

use super::power::{PowerNodeType, DEFAULT_PRIORITY, GENERATOR_PRODUCTION_EU};

/// Alimente une machine directement : pose un node générateur à sa
/// position (réseau d'un node, production 100 >= demande).
fn power_machine(sim: &mut FactorySim, pos: BlockPos) {
    sim.add_power_node(
        pos,
        PowerNodeType::Generator,
        GENERATOR_PRODUCTION_EU,
        0,
        DEFAULT_PRIORITY,
        0,
    );
}

#[test]
fn power_network_detection() {
    let mut sim = sim_with_threads();
    // 3 poteaux adjacents → un seul réseau (BFS 6-connectivité)
    for x in 0..3 {
        sim.add_power_node(bp(x, 0, 0), PowerNodeType::Pole, 0, 0, DEFAULT_PRIORITY, 0);
    }
    assert_eq!(sim.power_node_count(), 3);
    assert_eq!(sim.power_network_count(), 1);

    // Un node isolé → réseau séparé
    sim.add_power_node(bp(10, 0, 0), PowerNodeType::Pole, 0, 0, DEFAULT_PRIORITY, 0);
    assert_eq!(sim.power_network_count(), 2);
}

#[test]
fn power_network_split() {
    let mut sim = sim_with_threads();
    for x in 0..5 {
        sim.add_power_node(bp(x, 0, 0), PowerNodeType::Pole, 0, 0, DEFAULT_PRIORITY, 0);
    }
    assert_eq!(sim.power_network_count(), 1);

    // Détruire le poteau du milieu → le réseau se scinde en deux
    sim.remove_power_node(bp(2, 0, 0));
    assert_eq!(sim.power_network_count(), 2);
    assert_eq!(sim.power_node_count(), 4);
}

#[test]
fn power_satisfaction_and_shedding() {
    // Réseau satisfait : générateur 100, consommateur 30
    let mut sim = sim_with_threads();
    sim.add_power_node(
        bp(0, 0, 0),
        PowerNodeType::Generator,
        100,
        0,
        DEFAULT_PRIORITY,
        0,
    );
    sim.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Consumer,
        0,
        30,
        DEFAULT_PRIORITY,
        0,
    );
    assert_eq!(sim.power_network_count(), 1);
    assert!(sim
        .power_grid
        .is_machine_powered(bp(1, 0, 0), DEFAULT_PRIORITY));

    // Réseau en déficit : générateur 10, consommateur 50
    // satisfaction = 10/50 = 0.2 → cutoff = 51 → priorité 128 délestée
    let mut sim2 = sim_with_threads();
    sim2.add_power_node(
        bp(0, 0, 0),
        PowerNodeType::Generator,
        10,
        0,
        DEFAULT_PRIORITY,
        0,
    );
    sim2.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Consumer,
        0,
        50,
        DEFAULT_PRIORITY,
        0,
    );
    assert!(!sim2
        .power_grid
        .is_machine_powered(bp(1, 0, 0), DEFAULT_PRIORITY));
    // Priorité haute (valeur basse) : survit au délestage
    assert!(sim2.power_grid.is_machine_powered(bp(1, 0, 0), 10));
}

#[test]
fn machine_without_power_goes_nopower() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    // Furnace SANS réseau électrique → NoPower, aucune production
    sim.add_machine(bp(0, 0, 0), MachineType::Furnace);
    sim.set_machine_recipe(bp(0, 0, 0), 0);
    sim.machine_put_input(
        bp(0, 0, 0),
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 10,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();
    let n = sim.poll_deltas(&mut buffer);
    let deltas = &buffer[..n];

    let has_nopower = deltas.iter().any(|d| {
        d.delta_type == DeltaType::MachineStateChange
            && unsafe { d.payload.state_change }.new_state == MachineState::NoPower
    });
    assert!(
        has_nopower,
        "une furnace sans courant doit passer en NoPower"
    );
    assert!(
        !deltas
            .iter()
            .any(|d| d.delta_type == DeltaType::CycleComplete),
        "une machine déalimentée ne produit pas"
    );
}

#[test]
fn powered_machine_ticks_normally() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    // The drill is hint-only since F07 (its extraction runs through the
    // drained batch), so this verifies a POWERED recipe machine produces on
    // the synchronous reference path instead.
    sim.add_machine(bp(0, 0, 0), MachineType::Furnace);
    sim.set_machine_recipe(bp(0, 0, 0), 0); // iron_ore → iron_ingot, 60 ticks
    sim.machine_put_input(
        bp(0, 0, 0),
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0,
        },
        0,
    );
    // Générateur adjacent → même réseau → alimenté
    sim.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Generator,
        GENERATOR_PRODUCTION_EU,
        0,
        DEFAULT_PRIORITY,
        0,
    );

    // 61 ticks : un cycle forge (60) achève et la sortie est produite ;
    // l'entrée unique (1) plafonne la production à un lingot.
    for _ in 0..61 {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(bp(0, 0, 0), 10);
    assert_eq!(taken.item_id, ITEM_IRON_INGOT);
    assert_eq!(taken.count, 1, "une machine alimentée doit produire");
}

#[test]
fn machine_power_node_created_with_machine() {
    let mut sim = sim_with_threads();
    // add_machine crée automatiquement un node électrique (Consumer)
    let before = sim.power_node_count();
    sim.add_machine(bp(0, 0, 0), MachineType::Furnace);
    assert_eq!(sim.power_node_count(), before + 1);
    assert!(sim.power_grid.get_network(bp(0, 0, 0)).is_some());

    // remove_machine retire le node électrique
    sim.remove_machine(bp(0, 0, 0));
    assert_eq!(sim.power_node_count(), before);
    assert!(sim.power_grid.get_network(bp(0, 0, 0)).is_none());

    // A generator is a Generator node (production), not a Consumer. F05/6.4:
    // its production starts at ZERO (fuel-driven via update_coal_generators),
    // not the static base — no free power.
    sim.add_machine(bp(5, 0, 0), MachineType::Generator);
    let node = *sim.power_grid.get_node(bp(5, 0, 0)).unwrap();
    assert_eq!(node.node_type, PowerNodeType::Generator);
    assert_eq!(
        node.production, 0,
        "coal generator starts unfueled (no free power)"
    );
    assert!(
        node.is_dynamic,
        "coal generator is a dynamic (fuel-driven) node"
    );
}

#[test]
fn battery_charges_and_discharges() {
    // Surplus : générateur 100, aucun consommateur → la batterie se charge
    let mut sim = sim_with_threads();
    sim.add_power_node(
        bp(0, 0, 0),
        PowerNodeType::Generator,
        100,
        0,
        DEFAULT_PRIORITY,
        0,
    );
    sim.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Storage,
        0,
        0,
        DEFAULT_PRIORITY,
        200,
    );
    sim.tick_blocking();
    let charge = sim.power_grid.get_node(bp(1, 0, 0)).unwrap().charge;
    assert_eq!(charge, 100, "le surplus charge la batterie");

    // Déficit : générateur 10 + consommateur 50, batterie pré-chargée
    // → décharge de 40 et le consommateur est alimenté
    let mut sim2 = sim_with_threads();
    sim2.add_power_node(
        bp(0, 0, 0),
        PowerNodeType::Generator,
        10,
        0,
        DEFAULT_PRIORITY,
        0,
    );
    sim2.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Consumer,
        0,
        50,
        DEFAULT_PRIORITY,
        0,
    );
    sim2.add_power_node(
        bp(2, 0, 0),
        PowerNodeType::Storage,
        0,
        0,
        DEFAULT_PRIORITY,
        200,
    );
    sim2.power_grid.get_node_mut(bp(2, 0, 0)).unwrap().charge = 100;
    sim2.tick_blocking();
    let charge2 = sim2.power_grid.get_node(bp(2, 0, 0)).unwrap().charge;
    assert_eq!(charge2, 60, "le déficit décharge la batterie de 40");
    assert!(
        sim2.power_grid
            .is_machine_powered(bp(1, 0, 0), DEFAULT_PRIORITY),
        "la batterie comble le déficit"
    );
}

#[test]
fn generator_powers_adjacent_machines() {
    // Critère de sortie phase 4 : générateur + poteaux + machines
    // interconnectées → tout le monde est alimenté.
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    // Générateur en (0,0,0)
    sim.add_machine(bp(0, 0, 0), MachineType::Generator);
    // Poteaux en (1..7, 0, 0)
    for x in 1..8 {
        sim.add_power_node(bp(x, 0, 0), PowerNodeType::Pole, 0, 0, DEFAULT_PRIORITY, 0);
    }
    // Machines adjacentes aux poteaux, espacées pour ne pas se
    // éjecter mutuellement leur sortie (l'éjection vise les voisins) :
    // (2,1,0), (4,1,0), (6,1,0)
    sim.add_machine(bp(2, 1, 0), MachineType::Miner);
    sim.add_machine(bp(4, 1, 0), MachineType::Furnace);
    sim.add_machine(bp(6, 1, 0), MachineType::Assembler);

    // Un seul réseau
    assert_eq!(sim.power_network_count(), 1);
    // Production : générateur machine (100) + générateur posé (100) = 200
    // vs demande 30+50+40 = 120 → satisfaction 1.0
    sim.add_power_node(
        bp(0, 1, 0),
        PowerNodeType::Generator,
        GENERATOR_PRODUCTION_EU,
        0,
        DEFAULT_PRIORITY,
        0,
    );
    assert_eq!(sim.power_network_count(), 1);

    for pos in [bp(2, 1, 0), bp(4, 1, 0), bp(6, 1, 0)] {
        assert!(
            sim.power_grid.is_machine_powered(pos, DEFAULT_PRIORITY),
            "machine en {:?} doit être alimentée",
            pos
        );
    }

    // La furnace alimentée produit (le forage est hint-only depuis F07, son
    // extraction passant par le batch drainé) — sa sortie reste chez elle
    // (aucune machine/belt adjacent).
    sim.set_machine_recipe(bp(4, 1, 0), 0); // iron_ore → iron_ingot, 60 ticks
    sim.machine_put_input(
        bp(4, 1, 0),
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 1,
            wear: 0,
        },
        0,
    );
    for _ in 0..61 {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(bp(4, 1, 0), 10);
    assert_eq!(taken.item_id, ITEM_IRON_INGOT);
    assert_eq!(
        taken.count, 1,
        "la machine alimentée produit du minerai fondu"
    );
}

// ============================================================================
// Phase 4b — fluides
// ============================================================================

use super::fluid::{FluidNodeType, FluidType, BOIL_TEMPERATURE};

#[test]
fn fluid_network_detection() {
    let mut sim = sim_with_threads();
    // 3 tuyaux adjacents → un seul réseau
    for x in 0..3 {
        sim.add_fluid_node(bp(x, 0, 0), FluidNodeType::Pipe);
    }
    assert_eq!(sim.fluid_node_count(), 3);
    assert_eq!(sim.fluid_network_count(), 1);

    // Un node isolé → réseau séparé
    sim.add_fluid_node(bp(10, 0, 0), FluidNodeType::Pipe);
    assert_eq!(sim.fluid_network_count(), 2);

    // Retrait
    sim.remove_fluid_node(bp(10, 0, 0));
    assert_eq!(sim.fluid_network_count(), 1);
    assert_eq!(sim.fluid_node_count(), 3);
}

#[test]
fn fluid_pump_fills_network() {
    let mut sim = sim_with_threads();
    // Pompe + 2 tuyaux (réseau unique)
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Pump);
    sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Pipe);
    sim.add_fluid_node(bp(2, 0, 0), FluidNodeType::Pipe);

    for _ in 0..20 {
        sim.tick_blocking();
    }

    // De l'eau doit s'être répandue dans le réseau (pompe + égalisation)
    let mut total = 0u32;
    for x in 0..3 {
        if let Some(node) = sim.fluid_grid.get_node(bp(x, 0, 0)) {
            total += node.volume;
        }
    }
    assert!(total > 0, "la pompe doit remplir le réseau d'eau");
    // La pompe produit de l'eau (type Water)
    let pump = sim.fluid_grid.get_node(bp(0, 0, 0)).unwrap();
    assert_eq!(pump.fluid_type, FluidType::Water);
}

#[test]
fn fluid_boiler_converts_water_to_steam() {
    let mut sim = sim_with_threads();
    // Pompe + chaudière adjacentes : la chaudière reçoit de l'eau par
    // égalisation, chauffe (au charbon — phase 6), puis convertit en vapeur.
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Pump);
    sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Boiler);
    // Phase 6 : la chaudière est aussi une MACHINE — son inventaire
    // d'entrée contient le charbon (combustible).
    sim.add_machine(bp(1, 0, 0), MachineType::Boiler);
    sim.machine_put_input(
        bp(1, 0, 0),
        ItemStack {
            item_id: ITEM_COAL,
            count: 99,
            wear: 0,
        },
        0,
    );

    // BOIL_TEMPERATURE + marge : la chaudière doit basculer en vapeur
    for _ in 0..(BOIL_TEMPERATURE as u32 + 100) {
        sim.tick_blocking();
    }

    let boiler = sim.fluid_grid.get_node(bp(1, 0, 0)).unwrap();
    assert_eq!(
        boiler.fluid_type,
        FluidType::Steam,
        "la chaudière doit convertir son eau en vapeur"
    );
}

#[test]
fn fluid_turbine_produces_eu() {
    let mut sim = sim_with_threads();
    // Turbine avec de la vapeur injectée directement — le label ET le
    // volume (une turbine neuve porte None : la vapeur doit être injectée,
    // jamais déduite d'un label initial — voir fluid_steam_chain_end_to_end).
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Turbine);
    let turbine_node = sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap();
    turbine_node.fluid_type = FluidType::Steam;
    turbine_node.volume = 10;

    sim.tick_blocking();

    // La turbine consomme min(10, 5) = 5 vapeur → 5 × 5 EU = 25 EU
    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let eu_deltas: Vec<u32> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::TurbinePowerOutput)
        .map(|d| unsafe { d.payload.turbine_power }.eu_produced)
        .collect();
    assert!(!eu_deltas.is_empty(), "la turbine doit émettre un delta EU");
    assert!(
        eu_deltas.contains(&25),
        "5 vapeur × 5 EU/vapeur = 25 EU attendus, reçus: {:?}",
        eu_deltas
    );

    // La vapeur a été consommée (10 - 5 = 5 restants)
    let turbine = sim.fluid_grid.get_node(bp(0, 0, 0)).unwrap();
    assert_eq!(turbine.volume, 5);
}

#[test]
fn fluid_steam_chain_end_to_end() {
    // The steam slice's live geometry (increment-0 spike): pump → pipe →
    // boiler → pipe → turbine, the boiler fuelled through the sim seed path
    // (seed_machine_inventories — not machine_put_input). The chain must
    // deliver: water equalisation → boil → steam → turbine EU, with the
    // coal actually consumed.
    let mut sim = sim_with_threads();
    let pump = bp(0, 0, 0);
    let pipe1 = bp(1, 0, 0);
    let boiler = bp(2, 0, 0);
    let pipe2 = bp(3, 0, 0);
    let turbine = bp(4, 0, 0);
    sim.add_fluid_node(pump, FluidNodeType::Pump);
    sim.add_fluid_node(pipe1, FluidNodeType::Pipe);
    sim.add_fluid_node(boiler, FluidNodeType::Boiler);
    sim.add_fluid_node(pipe2, FluidNodeType::Pipe);
    sim.add_fluid_node(turbine, FluidNodeType::Turbine);
    sim.add_machine(boiler, MachineType::Boiler);

    // Fuel through the sync path (the live route).
    let coal_stack = ItemStack {
        item_id: ITEM_COAL,
        count: 20,
        wear: 0,
    };
    sim.seed_machine_inventories(boiler, &[coal_stack, ItemStack::EMPTY], &[]);
    assert_eq!(
        sim.machines.get(&boiler).unwrap().input[0].count,
        20,
        "the sync must land the boiler fuel"
    );

    // Tick long enough for: water equalisation, the 100-tick boil, steam
    // distribution and turbine consumption.
    for _ in 0..600 {
        sim.tick_blocking();
    }

    // Poll ONCE: the buffer carries both the boils' energy-burn hints and the
    // turbine's power output. Apply the burn hints to the mirror (the batch
    // decrement stand-in — the projection is read-only), then read the turbine
    // EU from the same buffer.
    let mut buffer = vec![SimDelta::dummy(); 512];
    let n = sim.poll_deltas(&mut buffer);
    apply_burn_deltas(&mut sim, &buffer[..n]);

    // The boiler must have boiled (coal consumed).
    let coal_left: u32 = sim
        .machines
        .get(&boiler)
        .unwrap()
        .input
        .iter()
        .map(|s| {
            if s.item_id == ITEM_COAL {
                s.count as u32
            } else {
                0
            }
        })
        .sum();
    assert!(
        coal_left < 20,
        "the boiler must consume coal through the chain (got {} left)",
        coal_left
    );

    // The turbine must have produced EU (steam arrived and was consumed).
    let eu: u32 = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::TurbinePowerOutput)
        .map(|d| unsafe { d.payload.turbine_power.eu_produced })
        .sum();
    assert!(eu > 0, "the steam chain must deliver EU to the turbine");
}

#[test]
fn fluid_equalization_vessels() {
    let mut sim = sim_with_threads();
    // Deux réservoirs connectés : A plein (200), B vide
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Tank);
    sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Tank);
    sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap().volume = 200;

    // Ratio cible = 200/2000 = 0.1 → 100 par réservoir, ±10/tick
    for _ in 0..10 {
        sim.tick_blocking();
    }

    let va = sim.fluid_grid.get_node(bp(0, 0, 0)).unwrap().volume;
    let vb = sim.fluid_grid.get_node(bp(1, 0, 0)).unwrap().volume;
    assert_eq!(va, 100, "le réservoir A se vide vers l'équilibre");
    assert_eq!(vb, 100, "le réservoir B se remplit vers l'équilibre");
}

#[test]
fn fluid_chain_pump_boiler_turbine() {
    // Chaîne phase 4b : pompe → chaudière → turbine.
    // (Modèle simplifié du plan : un réseau = un fluide ; la turbine a
    // le type Steam par défaut et consomme la vapeur reçue.)
    let mut sim = sim_with_threads();
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Pump);
    sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Boiler);
    sim.add_fluid_node(bp(2, 0, 0), FluidNodeType::Turbine);
    // Phase 6 : chaudière = machine avec du charbon (combustion)
    sim.add_machine(bp(1, 0, 0), MachineType::Boiler);
    sim.machine_put_input(
        bp(1, 0, 0),
        ItemStack {
            item_id: ITEM_COAL,
            count: 99,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 256];
    let mut eu_seen = 0u32;
    let mut boiler_steam = false;

    for _ in 0..250 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        for d in buffer[..n].iter() {
            if d.delta_type == DeltaType::TurbinePowerOutput {
                eu_seen += unsafe { d.payload.turbine_power }.eu_produced;
            }
        }
        if sim.fluid_grid.get_node(bp(1, 0, 0)).unwrap().fluid_type == FluidType::Steam {
            boiler_steam = true;
        }
    }

    assert!(
        boiler_steam,
        "la chaudière doit finir par produire de la vapeur"
    );
    assert!(
        eu_seen > 0,
        "la turbine doit produire des EU dans la chaîne"
    );
}

#[test]
fn fluid_state_change_delta_emitted() {
    let mut sim = sim_with_threads();
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Turbine);
    // La vapeur doit être injectée (label + volume) — une turbine neuve
    // porte None (le label Steam initial mangeait l'eau du réseau).
    let node = sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap();
    node.fluid_type = FluidType::Steam;
    node.volume = 3;

    sim.tick_blocking();
    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let fluid_deltas: Vec<&SimDelta> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::FluidStateChange)
        .collect();
    assert!(
        !fluid_deltas.is_empty(),
        "un delta FluidStateChange doit émettre pour la turbine"
    );
    let payload = unsafe { fluid_deltas[0].payload.fluid_state };
    // La turbine a consommé 3 (min(3,5)) → volume 0 → type None
    assert_eq!(payload.fluid_type, FluidType::None as u8);
    assert_eq!(payload.fill_percent, 0);
}

// ============================================================================
// Phase 5b — nodes logistiques (trieurs, groupeurs, répartiteurs)
// ============================================================================

use super::{LogisticsType, SorterMode, SplitterMode, LOGISTICS_MAX_BUFFER};

/// Récolte les deltas InventoryPut émis vers une position donnée.
fn collect_puts(sim: &mut FactorySim, buffer: &mut [SimDelta], target: BlockPos) -> Vec<u16> {
    let n = sim.poll_deltas(buffer);
    buffer[..n]
        .iter()
        .filter_map(|d| {
            // F04 step 11: native-crossing transfers ride typed
            // TransferIntent hints — the delta `pos` is the SOURCE endpoint,
            // the payload carries the destination.
            if d.delta_type != DeltaType::TransferIntent {
                return None;
            }
            let t = unsafe { d.payload.transfer };
            let to = BlockPos {
                x: t.to_x,
                y: t.to_y,
                z: t.to_z,
            };
            if to != target {
                return None;
            }
            Some(t.item_id)
        })
        .collect()
}

/// Poll TOUTE la queue une seule fois et retourne les (position, item_id)
/// des transferts typés — pour filtrer plusieurs cibles sans vider la
/// queue entre les filtres. (F04 step 11: la position est la DESTINATION
/// portée par le payload de l'intent.)
fn poll_all_puts(sim: &mut FactorySim, buffer: &mut [SimDelta]) -> Vec<(BlockPos, u16)> {
    let n = sim.poll_deltas(buffer);
    buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::TransferIntent)
        .map(|d| {
            let t = unsafe { d.payload.transfer };
            (
                BlockPos {
                    x: t.to_x,
                    y: t.to_y,
                    z: t.to_z,
                },
                t.item_id,
            )
        })
        .collect()
}

#[test]
fn sorter_allowlist_filters_items() {
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_logistics(pos, LogisticsType::Sorter, 0); // face avant : Nord
    assert!(sim.create_container(bp(0, 0, -1), &[("output", 8)]));

    // AllowList : seul le minerai (id 1) passe
    assert!(sim.get_logistics_mut(pos).is_some());
    {
        let node = sim.get_logistics_mut(pos).unwrap();
        node.set_sorter_filter(SorterMode::AllowList, vec![ITEM_IRON_ORE]);
    }

    // Minerai (passe) + plaque (bloquée) dans le buffer
    assert!(sim.get_logistics_mut(pos).unwrap().try_input(BeltItem {
        item_id: ITEM_IRON_ORE,
        count: 1,
        progress: 0
    }));
    assert!(sim.get_logistics_mut(pos).unwrap().try_input(BeltItem {
        item_id: ITEM_IRON_PLATE,
        count: 1,
        progress: 0
    }));

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();

    // Le minerai passe le AllowList : sa sortie vers le chest (Nord →
    // 0,0,-1) émet un TransferIntent typé (F04 step 11).
    // La plaque reste au buffer. F04 step 11 : l'item transféré vers une
    // cible native REPART au buffer du nœud (backpressure) tant que le batch
    // drainé ne l'a pas approuvé — il n'en quitte jamais le buffer avant.
    let puts = collect_puts(&mut sim, &mut buffer, bp(0, 0, -1));
    assert_eq!(
        puts,
        vec![ITEM_IRON_ORE],
        "seul le minerai passe le AllowList"
    );

    let node = sim.get_logistics(pos).unwrap();
    assert_eq!(
        node.buffer.len(),
        2,
        "le minerai repart au buffer en attente"
    );
    assert_eq!(
        node.buffer[0].item_id, ITEM_IRON_PLATE,
        "la plaque est bloquée au buffer"
    );
    assert_eq!(
        node.buffer[1].item_id, ITEM_IRON_ORE,
        "le minerai attend son approbation au buffer"
    );
}

#[test]
fn sorter_sortbytype_routes_to_outputs() {
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_logistics(pos, LogisticsType::Sorter, 0); // avant = Nord
                                                      // Sorties : out0=Nord(0,0,-1), out1=Ouest(-1,0,0), out2=Sud(0,0,1)
    assert!(sim.create_container(bp(0, 0, -1), &[("output", 8)]));
    assert!(sim.create_container(bp(1, 0, 0), &[("output", 8)]));

    // SortByType : minerai → out0, charbon (id 5) → out2
    {
        let node = sim.get_logistics_mut(pos).unwrap();
        node.set_sorter_filter(SorterMode::SortByType, vec![]);
        node.set_sorter_mapping(ITEM_IRON_ORE, 0); // minerai → avant (Nord)
        node.set_sorter_mapping(ITEM_COAL, 2); // charbon → Sud
    }

    sim.get_logistics_mut(pos).unwrap().try_input(BeltItem {
        item_id: ITEM_IRON_ORE,
        count: 1,
        progress: 0,
    });
    sim.get_logistics_mut(pos).unwrap().try_input(BeltItem {
        item_id: ITEM_COAL,
        count: 1,
        progress: 0,
    });

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();

    // Un seul poll, puis filtrage par cible (sinon le premier filtre
    // consomme toute la queue).
    let puts = poll_all_puts(&mut sim, &mut buffer);
    let at = |target: BlockPos| -> Vec<u16> {
        puts.iter()
            .filter(|(p, _)| *p == target)
            .map(|(_, id)| *id)
            .collect()
    };

    // Sorties d'un trieur face Nord : out0=Nord(0,0,-1), out1=Ouest(-1,0,0),
    // out2=Est(1,0,0).
    assert_eq!(
        at(bp(0, 0, -1)),
        vec![ITEM_IRON_ORE],
        "minerai → sortie avant (Nord)"
    );
    assert_eq!(
        at(bp(1, 0, 0)),
        vec![ITEM_COAL],
        "charbon → sortie Est (out2)"
    );
    assert!(at(bp(-1, 0, 0)).is_empty());
}

#[test]
fn merger_merges_two_belts_without_loss() {
    let mut sim = sim_with_threads();
    // Groupeur en (0,0,0), face avant = Est (param2=1) → sortie (1,0,0)
    sim.add_logistics(bp(0, 0, 0), LogisticsType::Merger, 1);

    // Belt ouest (-1,0,0) pointant Est (vers le groupeur)
    sim.add_belt(bp(-1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(-1, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );
    // Belt nord (0,0,-1) pointant Sud (vers le groupeur)
    sim.add_belt(bp(0, 0, -1), BeltDirection::South, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(0, 0, -1),
        BeltItem {
            item_id: ITEM_IRON_PLATE,
            count: 1,
            progress: 0,
        },
    );
    // Belt de sortie (1,0,0) pointant Est → chest en (2,0,0)
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    assert!(sim.create_container(bp(2, 0, 0), &[("output", 8)]));

    // ~32 ticks de traversée par belt + merger + traversée de sortie
    let mut buffer = vec![SimDelta::dummy(); 64];
    let mut got: Vec<u16> = Vec::new();
    for _ in 0..80 {
        sim.tick_blocking();
        got.extend(collect_puts(&mut sim, &mut buffer, bp(2, 0, 0)));
    }

    got.sort();
    // F04 step 11 : les deux items ont atteint la frontière chest — un
    // TransferIntent chacun. L'itemAttend à la source tant que le batch
    // n'approuve pas, donc la frontière réémet l'intent à chaque tick : la
    // liste collectée peut se répéter (sémantique d'ensemble, pas de count).
    assert!(
        got.contains(&ITEM_IRON_ORE),
        "le minerai des deux belts fusionnés passe vers la sortie"
    );
    assert!(
        got.contains(&ITEM_IRON_PLATE),
        "la plaque des deux belts fusionnés passe vers la sortie"
    );
    // CONSERVATION : les deux items du seed existent toujours (sur le belt
    // de sortie, en attente à la frontière chest) — jamais perdus.
    assert_eq!(
        sim.belt_item_total(),
        2,
        "les deux items fusionnés doivent tous exister (backpressure, pas de perte)"
    );
}

#[test]
fn splitter_roundrobin_distributes_evenly() {
    let mut sim = sim_with_threads();
    // Répartiteur en (0,0,0), avant = Est → sorties [Est, Nord, Sud]
    sim.add_logistics(bp(0, 0, 0), LogisticsType::Splitter, 1);
    assert!(sim.create_container(bp(1, 0, 0), &[("output", 8)]));
    assert!(sim.create_container(bp(0, 0, -1), &[("output", 8)]));
    assert!(sim.create_container(bp(0, 0, 1), &[("output", 8)]));

    // 6 items → round-robin sur 3 sorties : 2 chacun
    for _ in 0..6 {
        assert!(sim
            .get_logistics_mut(bp(0, 0, 0))
            .unwrap()
            .try_input(BeltItem {
                item_id: ITEM_IRON_ORE,
                count: 1,
                progress: 0
            }));
    }

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();

    // Un seul poll, puis filtrage par cible.
    let puts = poll_all_puts(&mut sim, &mut buffer);
    let count_at =
        |target: BlockPos| -> usize { puts.iter().filter(|(p, _)| *p == target).count() };
    assert_eq!(count_at(bp(1, 0, 0)), 2, "round-robin : 2 items vers l'Est");
    assert_eq!(
        count_at(bp(0, 0, -1)),
        2,
        "round-robin : 2 items vers le Nord"
    );
    assert_eq!(
        count_at(bp(0, 0, 1)),
        2,
        "round-robin : 2 items vers le Sud"
    );
}

#[test]
fn splitter_priority_fills_then_overflows() {
    let mut sim = sim_with_threads();
    // Répartiteur avant = Est → sorties [Est(1,0,0), Nord(0,0,-1), Sud(0,0,1)]
    sim.add_logistics(bp(0, 0, 0), LogisticsType::Splitter, 1);
    assert!(sim.create_container(bp(0, 0, 1), &[("output", 8)]));

    // Priorités : out1 (Nord) = haute (0), out2 (Sud) = 128, out0 (Est) = 255
    {
        let node = sim.get_logistics_mut(bp(0, 0, 0)).unwrap();
        node.set_splitter_priorities([255, 0, 128, 128], SplitterMode::Priority);
    }

    // Remplir la cible haute priorité (belt Nord, capacité 4)
    sim.add_belt(bp(0, 0, -1), BeltDirection::North, BELT_MK1_SPEED);
    for _ in 0..4 {
        sim.belt_push_item(
            bp(0, 0, -1),
            BeltItem {
                item_id: ITEM_IRON_ORE,
                count: 1,
                progress: 0,
            },
        );
    }

    // 2 items dans le répartiteur
    for _ in 0..2 {
        sim.get_logistics_mut(bp(0, 0, 0))
            .unwrap()
            .try_input(BeltItem {
                item_id: ITEM_IRON_ORE,
                count: 1,
                progress: 0,
            });
    }

    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();

    // out1 (Nord) plein → débordement vers out2 (Sud, chest → delta)
    let south = collect_puts(&mut sim, &mut buffer, bp(0, 0, 1));
    assert_eq!(
        south.len(),
        2,
        "débordement vers la sortie suivante par priorité"
    );

    // Le belt Nord n'a pas été enrichi (les 4 items d'origine y sont)
    assert_eq!(
        sim.belt_item_total(),
        4,
        "la sortie haute priorité saturée n'accepte rien"
    );
}

#[test]
fn logistics_backpressure_chain() {
    let mut sim = sim_with_threads();
    // Trieur tout-bloquant (AllowList d'un item inexistant) + belt amont
    sim.add_logistics(bp(0, 0, 0), LogisticsType::Sorter, 0);
    {
        let node = sim.get_logistics_mut(bp(0, 0, 0)).unwrap();
        node.set_sorter_filter(SorterMode::AllowList, vec![99]);
    }
    // Buffer du trieur saturé (8 items)
    for _ in 0..LOGISTICS_MAX_BUFFER {
        assert!(sim
            .get_logistics_mut(bp(0, 0, 0))
            .unwrap()
            .try_input(BeltItem {
                item_id: ITEM_IRON_ORE,
                count: 1,
                progress: 0
            }));
    }
    // Belt amont (-1,0,0) pointant Est (vers le trieur) avec 1 item
    sim.add_belt(bp(-1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(-1, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );

    // Beaucoup de ticks : l'item du belt arrive, le trieur est saturé →
    // backpressure : l'item rebondit sur le belt et n'est JAMAIS perdu.
    for _ in 0..100 {
        sim.tick_blocking();
    }

    assert_eq!(
        sim.belt_item_total(),
        1,
        "l'item doit rester sur le belt (backpressure), pas être perdu"
    );
    assert_eq!(
        sim.get_logistics(bp(0, 0, 0)).unwrap().buffer.len(),
        LOGISTICS_MAX_BUFFER,
        "le buffer du trieur reste saturé"
    );
}

/// Intent guard (remediation wave 2): a belt ending at an UNKNOWN target
/// (stone, air, ...) emits NO transfer intent — the item stays on the belt
/// (backpressure) instead of spamming a refused operation every tick.
#[test]
fn belt_unknown_target_emits_no_intent() {
    let mut sim = sim_with_threads();
    sim.add_belt(bp(0, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.belt_push_item(
        bp(0, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );
    let mut buffer = vec![SimDelta::dummy(); 64];
    for _ in 0..40 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        assert_eq!(
            buffer[..n]
                .iter()
                .filter(|d| d.delta_type == DeltaType::TransferIntent)
                .count(),
            0,
            "no intent toward an unknown target"
        );
    }
    assert_eq!(sim.belt_item_total(), 1, "the item waits on the belt");
}

/// Same guard on the logistics path: an unknown output target is blocked,
/// no intent is emitted and the item returns to the node buffer.
#[test]
fn logistics_unknown_target_emits_no_intent() {
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_logistics(pos, LogisticsType::Sorter, 0); // front = Nord
    {
        let node = sim.get_logistics_mut(pos).unwrap();
        node.set_sorter_filter(SorterMode::AllowList, vec![ITEM_IRON_ORE]);
    }
    assert!(sim.get_logistics_mut(pos).unwrap().try_input(BeltItem {
        item_id: ITEM_IRON_ORE,
        count: 1,
        progress: 0,
    }));
    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();
    let n = sim.poll_deltas(&mut buffer);
    assert_eq!(
        buffer[..n]
            .iter()
            .filter(|d| d.delta_type == DeltaType::TransferIntent)
            .count(),
        0,
        "no intent toward an unknown target"
    );
    assert_eq!(
        sim.get_logistics(pos).unwrap().buffer.len(),
        1,
        "the item is back in the buffer (blocked output)"
    );
}

#[test]
fn chain_belt_sorter_two_belts_two_furnaces() {
    // Critère de sortie phase 5b, adapté à F04 step 11 : une chaîne
    //   belt → trieur → 2 belts → 2 fours différents.
    // Le forage (source) est hint-only depuis F07 ; les traversées Rust
    // seules (belt→belt, trieur→belts) restent pilotées par le tick, mais
    // aux frontieres natives (belt→machine) le worker n'émet plus qu'un
    // TransferIntent typé — le batch drainé possède l'écriture native et la
    // réconciliation des miroirs (couvert par les tests FFI du batch). En
    // monde synchrone la chaîne s'arrête aux deux frontieres fours : les
    // items Y RESTENT (backpressure complète, jamais de perte) et un intent
    // par four est émis.
    let mut sim = sim_with_threads();

    // Belts d'entrée : (-2,0,0) Est → (-1,0,0) Est → trieur (0,0,0)
    sim.add_belt(bp(-2, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_belt(bp(-1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);

    // Minerai + plaque déposés directement sur le belt d'entrée (test du tri
    // multi-items) : le minerai part vers la furnace 1 (Est), la plaque vers
    // la furnace 2 (Sud).
    sim.belt_push_item(
        bp(-2, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_ORE,
            count: 1,
            progress: 0,
        },
    );
    sim.belt_push_item(
        bp(-2, 0, 0),
        BeltItem {
            item_id: ITEM_IRON_PLATE,
            count: 1,
            progress: 0,
        },
    );

    // Trieur : avant = Est → sorties [Est(1,0,0), Nord(0,0,-1), Sud(0,0,1)]
    // SortByType : minerai → out0 (Est), plaque → out2 (Sud)
    sim.add_logistics(bp(0, 0, 0), LogisticsType::Sorter, 1);
    {
        let node = sim.get_logistics_mut(bp(0, 0, 0)).unwrap();
        node.set_sorter_filter(SorterMode::SortByType, vec![]);
        node.set_sorter_mapping(ITEM_IRON_ORE, 0); // minerai → Est
        node.set_sorter_mapping(ITEM_IRON_PLATE, 2); // plaque → Sud
    }

    // Branche Est : belt (1,0,0) → furnace 1 en (2,0,0), recette ore→ingot
    sim.add_belt(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED);
    sim.add_machine(bp(2, 0, 0), MachineType::Furnace);
    power_machine(&mut sim, bp(2, 0, 0));
    sim.set_machine_recipe(bp(2, 0, 0), 0);

    // Branche Sud : belt (0,0,1) → furnace 2 en (0,0,2)
    sim.add_belt(bp(0, 0, 1), BeltDirection::South, BELT_MK1_SPEED);
    sim.add_machine(bp(0, 0, 2), MachineType::Furnace);
    power_machine(&mut sim, bp(0, 0, 2));
    // Pas de recette compatible plaque → la plaque attendrait en entrée

    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut f1_intents: Vec<u16> = Vec::new();
    let mut f2_intents: Vec<u16> = Vec::new();

    // 250 ticks : traversées amont (~96) + tri + traversées de branche.
    for _ in 0..250 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        for d in buffer[..n].iter() {
            if d.delta_type != DeltaType::TransferIntent {
                continue;
            }
            let t = unsafe { d.payload.transfer };
            let to = bp(t.to_x, t.to_y, t.to_z);
            if to == bp(2, 0, 0) {
                f1_intents.push(t.item_id);
            } else if to == bp(0, 0, 2) {
                f2_intents.push(t.item_id);
            }
        }
    }

    // Les deux frontieres fours ont bien émis un intent (le tri a routé
    // chaque item vers sa branche).
    assert!(
        f1_intents.contains(&ITEM_IRON_ORE),
        "le minerai doit émettre un TransferIntent vers la furnace 1"
    );
    assert!(
        f2_intents.contains(&ITEM_IRON_PLATE),
        "la plaque doit émettre un TransferIntent vers la furnace 2"
    );

    // CONSERVATION : ni lingots ni items fantômes — sans batch approuvant
    // les frontieres, aucune furnace ne cycle ; les 2 items du seed existent
    // toujours (sur les belts de branche ou en attente à la frontière).
    let furnace1 = sim.get_machine(bp(2, 0, 0)).unwrap();
    assert!(
        furnace1.input.iter().all(|s| s.is_empty()) && furnace1.output.iter().all(|s| s.is_empty()),
        "la furnace 1 ne mute que par le batch (input/output vides)"
    );
    let furnace2 = sim.get_machine(bp(0, 0, 2)).unwrap();
    assert!(
        furnace2.input.iter().all(|s| s.is_empty()),
        "la plaque n'écrit la furnace 2 que par le batch"
    );
    let on_branch_belts: usize = sim.belts.values().map(|b| b.items.len()).sum();
    let in_sorter: usize = sim
        .logistics
        .get_node(bp(0, 0, 0))
        .map(|n| n.buffer.len())
        .unwrap_or(0);
    assert_eq!(
        on_branch_belts + in_sorter,
        2,
        "les 2 items du seed doivent tous exister (backpressure, pas de perte)"
    );
}

// ============================================================================
// Phase 6 — Contenu : jalons, énergie dynamique, chaudière charbon
// ============================================================================

use crate::sim::power::CHARGE_RATE_PER_TICK;

#[test]
fn milestone_produce_power_fires() {
    let mut sim = sim_with_threads();
    // F05/6.4: the coal generator is fuel-driven — unfueled it produces
    // nothing. Fuel it with purified coal (4 heat/tick = 1 coal/tick, 100
    // EU/tick) so 100 ticks reach the 10 000 EU Electrification milestone.
    sim.add_machine(bp(0, 0, 0), MachineType::Generator);
    // A consumer on the network: the demand-gated burn only fires while the
    // grid is in deficit.
    sim.add_power_node(bp(1, 0, 0), PowerNodeType::Consumer, 0, 100, 128, 0);
    sim.machine_put_input(
        bp(0, 0, 0),
        ItemStack {
            item_id: ITEM_COAL,
            count: 200,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 64];
    let mut milestone_ids: Vec<u8> = Vec::new();
    for _ in 0..110 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        for d in buffer[..n].iter() {
            if d.delta_type == DeltaType::MilestoneReached {
                milestone_ids.push(unsafe { d.payload.milestone }.milestone_id);
            }
        }
    }
    assert!(
        milestone_ids.contains(&2),
        "the Electrification milestone (10 000 EU) must fire, got: {:?}",
        milestone_ids
    );
    // Once only (no spam every tick)
    assert_eq!(milestone_ids.iter().filter(|&&id| id == 2).count(), 1);
}

#[test]
fn progression_queries_fresh_world_locked() {
    let sim = sim_with_threads();
    // Fresh world: no milestones -> ceiling 0.
    assert_eq!(sim.tech_ceiling(), 0);
    // coal (2) is tier 0 -> always unlocked; iron_ore (10) is tier 1 -> locked.
    assert!(sim.is_item_unlocked(2));
    assert!(!sim.is_item_unlocked(10));
    // recipe 0 (iron_ore -> iron_ingot, tier 1) is locked at ceiling 0.
    assert!(!sim.is_recipe_unlocked(0));
}

#[test]
fn progression_queries_track_milestone_ceiling() {
    let mut sim = sim_with_threads();
    assert!(!sim.is_item_unlocked(10)); // ceiling 0: iron_ore locked
                                        // Mine coal (base id 2) -> M0 DiscoverOre(2) -> ceiling 1. check_milestones
                                        // runs inside poll_deltas.
    sim.note_ore_mined(2);
    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();
    let _ = sim.poll_deltas(&mut buffer);
    assert_eq!(sim.tech_ceiling(), 1);
    // iron_ore (tier 1) and recipe 0 are now unlocked at ceiling 1.
    assert!(sim.is_item_unlocked(10));
    assert!(sim.is_recipe_unlocked(0));
}

#[test]
fn steel_recipe_selection_gates_on_tier2_ceiling() {
    // Owner decision (session 4): steel + furnace_mk2 are tier 2. M0 alone
    // (ceiling 1) must leave the steel recipe unselectable on a mk2 furnace;
    // reaching ceiling 2 (M2) opens it.
    let mut sim = sim_with_threads();
    sim.note_ore_mined(ITEM_COAL); // M0 DiscoverOre(coal) -> ceiling 1
    let mut buffer = vec![SimDelta::dummy(); 64];
    sim.tick_blocking();
    let _ = sim.poll_deltas(&mut buffer);
    assert_eq!(sim.tech_ceiling(), 1);

    let steel = crate::content::item_registry().name_to_id("factuanti:steel_ingot");
    let recipe_id = sim
        .recipes()
        .all()
        .iter()
        .find(|r| {
            r.machine_type == MachineType::FurnaceMk2 && r.outputs.iter().any(|o| o.item == steel)
        })
        .expect("steel mk2 recipe")
        .id;
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::FurnaceMk2);
    assert!(!sim.is_item_unlocked(steel));
    assert!(!sim.is_recipe_unlocked(recipe_id));
    assert!(!sim.set_machine_recipe(pos, recipe_id));

    sim.completed_milestones.insert(2); // M2 Electrification -> ceiling 2
    assert_eq!(sim.tech_ceiling(), 2);
    assert!(sim.is_item_unlocked(steel));
    assert!(sim.is_recipe_unlocked(recipe_id));
    assert!(sim.set_machine_recipe(pos, recipe_id));
}

#[test]
fn test_complete_milestone_hook_validates_and_raises_ceiling() {
    // Regression test for the Catch2-only hook: unknown ids are refused and
    // real ids raise the ceiling exactly like gameplay-earned milestones.
    let mut sim = sim_with_threads();
    assert_eq!(sim.tech_ceiling(), 0);
    assert!(!sim.test_complete_milestone(250));
    assert_eq!(sim.tech_ceiling(), 0);
    assert!(sim.test_complete_milestone(0)); // M0 -> ceiling 1
    assert_eq!(sim.tech_ceiling(), 1);
    assert!(sim.is_milestone_completed(0));
    assert!(sim.is_recipe_unlocked(0)); // iron_ore -> iron_ingot, tier 1
    assert!(sim.test_complete_milestone(2)); // M2 -> ceiling 2
    assert_eq!(sim.tech_ceiling(), 2);
}

#[test]
fn coal_generator_unfueled_produces_nothing() {
    // F05/6.4: no free-power bypass. An unfueled coal generator produces
    // zero EU, accrues no production counter, and cannot reach the
    // Electrification milestone — even after many ticks.
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Generator);

    let mut buffer = vec![SimDelta::dummy(); 64];
    let mut milestone_ids: Vec<u8> = Vec::new();
    for _ in 0..120 {
        sim.tick_blocking();
        let n = sim.poll_deltas(&mut buffer);
        for d in buffer[..n].iter() {
            if d.delta_type == DeltaType::MilestoneReached {
                milestone_ids.push(unsafe { d.payload.milestone }.milestone_id);
            }
        }
    }
    assert_eq!(
        sim.power_production_at(pos),
        0,
        "unfueled generator produces nothing"
    );
    assert_eq!(sim.total_eu_produced(), 0, "no EU accrued without fuel");
    assert!(
        !milestone_ids.contains(&2),
        "Electrification milestone must not fire unfueled, got: {:?}",
        milestone_ids
    );
}

#[test]
fn coal_generator_burns_at_the_paced_rate() {
    // Burner capacity model (game design 2026-12-30): a 100 J fuel under a
    // 25 EU/tick deficit produces 25 EU/tick and consumes ONE unit every
    // 4 ticks (accumulator) — gradual, visible consumption, never a stack
    // vanishing at once.
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Generator);
    sim.add_power_node(bp(1, 0, 0), PowerNodeType::Consumer, 0, 25, 128, 0);
    sim.machine_put_input(
        pos,
        ItemStack {
            item_id: ITEM_COAL,
            count: 1,
            wear: 0,
        },
        0,
    );

    sim.tick_blocking();
    assert_eq!(sim.power_production_at(pos), 25, "capacity = deficit here");
    let fuel: u16 = sim.get_machine(pos).unwrap().input[0].count;
    assert_eq!(fuel, 1, "first tick produces without consuming yet");
    // 19 more ticks: at 25 EU/tick the accumulator (coal 500 J) pays for the
    // single coal burn on tick 20.
    for _ in 0..19 {
        sim.tick_blocking();
    }
    // The batch owns the decrement — the sim-only path applies the emitted
    // hint to observe it (the projection is read-only).
    apply_burn_hints(&mut sim);
    let fuel: u16 = sim.get_machine(pos).unwrap().input[0].count;
    assert_eq!(fuel, 0, "the unit is consumed once the accumulator pays");
}

#[test]
fn coal_generator_idle_keeps_its_fuel() {
    // No consumer on the network -> no deficit -> no burn, fuel kept.
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Generator);
    sim.machine_put_input(
        pos,
        ItemStack {
            item_id: ITEM_COAL,
            count: 5,
            wear: 0,
        },
        0,
    );
    for _ in 0..10 {
        sim.tick_blocking();
    }
    let fuel: u16 = sim.get_machine(pos).unwrap().input[0].count;
    assert_eq!(fuel, 5, "idle generator keeps its fuel");
    assert_eq!(sim.power_production_at(pos), 0, "no deficit, no production");
}

#[test]
fn fuel_joules_priced_per_item() {
    // Generator joule values (paced burn): the heat-equivalent by default,
    // per-item overrides where the heat unit would misprice the material.
    assert_eq!(crate::sim::fuel_joules(ITEM_COAL), 500);
    assert_eq!(crate::sim::fuel_joules(crate::sim::ITEM_WOOD), 75);
    assert_eq!(crate::sim::fuel_joules(crate::sim::ITEM_CHARCOAL), 250);
}

#[test]
fn item_lore_covers_the_core_materials() {
    // Tooltip lore (game design 2026-12-30): the core materials carry a
    // description line; unknown items keep the plain display name.
    assert!(!crate::content::items::item_lore("factuanti:coal").is_empty());
    assert!(!crate::content::items::item_lore("factuanti:iron_ore").is_empty());
    assert_eq!(crate::content::items::item_lore("factuanti:unknown"), "");
}

/// Regression: the fuel lore joule values come from the sim's fuel table —
/// a hardcoded lore number drifts on every rebalance (the 2026-12-31 x5
/// rebalance left all seven fuel lores 5x off).
#[test]
fn fuel_lore_joules_match_the_sim_fuel_table() {
    for name in [
        "factuanti:coal",
        "factuanti:wood",
        "factuanti:charcoal",
        "factuanti:raw_coal_impure",
        "factuanti:raw_coal_normal",
        "factuanti:raw_coal_rich",
        "factuanti:raw_coal_pure",
    ] {
        let id = crate::content::item_registry().name_to_id(name);
        assert_ne!(id, 0, "{name} must be registered");
        let lore = crate::content::items::item_lore(name);
        let expected = format!("Fuel ({} J)", crate::sim::fuel_joules(id));
        assert!(
            lore.starts_with(&expected),
            "{name}: lore '{lore}' must start with '{expected}'"
        );
    }
}

#[test]
fn coal_generator_fueled_produces_and_consumes() {
    // F05/6.4: a fueled generator produces EU and consumes its coal through
    // the inventory path (4 heat = 1 purified coal -> 100 EU per tick).
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Generator);
    // A consumer on the network: the demand-gated burn only fires while the
    // grid is in deficit.
    sim.add_power_node(bp(1, 0, 0), PowerNodeType::Consumer, 0, 100, 128, 0);
    sim.machine_put_input(
        pos,
        ItemStack {
            item_id: ITEM_COAL,
            count: 10,
            wear: 0,
        },
        0,
    );

    // 5 ticks: at 100 EU/tick the accumulator (coal 500 J) pays for one coal
    // burn on tick 5.
    for _ in 0..5 {
        sim.tick_blocking();
    }
    assert_eq!(
        sim.power_production_at(pos),
        100,
        "fueled generator produces 100 EU/tick"
    );
    assert!(sim.total_eu_produced() >= 100, "EU counted when produced");

    // Exactly one coal consumed over 5 ticks (10 -> 9). The batch owns the
    // decrement — apply the emitted hint (the projection is read-only).
    apply_burn_hints(&mut sim);
    let coal_left: u16 = sim
        .get_machine(pos)
        .unwrap()
        .input
        .iter()
        .map(|s| if s.item_id == ITEM_COAL { s.count } else { 0 })
        .sum();
    assert_eq!(coal_left, 9, "one coal consumed per production tick");
}

/// Deterministic multi-generator deficit (remediation wave 2): the split
/// between several coal generators of one network must not depend on
/// HashSet iteration order — the lowest position covers the deficit first,
/// every tick, in every process (same world + same inputs = same journal).
#[test]
fn multi_generator_deficit_split_is_deterministic() {
    let build = || {
        let mut sim = sim_with_threads();
        // Eight fueled coal generators in a line plus one consumer at the
        // end: all on the same network (adjacency), demand 100 = exactly one
        // generator cap (GENERATOR_PRODUCTION_EU).
        for i in 0..8i16 {
            let pos = bp(i, 0, 0);
            sim.add_machine(pos, MachineType::Generator);
            sim.machine_put_input(
                pos,
                ItemStack {
                    item_id: ITEM_COAL,
                    count: 10,
                    wear: 0,
                },
                0,
            );
        }
        sim.add_power_node(bp(8, 0, 0), PowerNodeType::Consumer, 0, 100, 128, 0);
        sim
    };
    let productions = |sim: &mut FactorySim| -> Vec<u32> {
        for _ in 0..10 {
            sim.tick_blocking();
        }
        (0..8i16)
            .map(|i| sim.power_production_at(bp(i, 0, 0)))
            .collect()
    };
    let mut a = build();
    let mut b = build();
    let pa = productions(&mut a);
    let pb = productions(&mut b);
    assert_eq!(pa, pb, "identical sims must split the deficit identically");
    let expected: Vec<u32> = vec![GENERATOR_PRODUCTION_EU, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        pa, expected,
        "the lowest position covers the deficit first, stably across ticks"
    );
}

/// Regression (2026-12-30): machine grid demand is synced from the processing
/// intent — an idle furnace (no recipe, no input) draws NOTHING, so the
/// generator keeps its fuel. Before the fix the consumer demand was static
/// (set at placement): every placed machine was a permanent load and the
/// generator burned fuel for machines doing no work.
#[test]
fn idle_machine_does_not_draw_grid_power() {
    let mut sim = sim_with_threads();
    let gen = bp(0, 0, 0);
    let idle_furnace = bp(1, 0, 0); // adjacent -> same power network
    sim.add_machine(gen, MachineType::Generator);
    // Idle furnace: placed, but no recipe selected and no input.
    sim.add_machine(idle_furnace, MachineType::Furnace);
    sim.machine_put_input(
        gen,
        ItemStack {
            item_id: ITEM_COAL,
            count: 10,
            wear: 0,
        },
        0,
    );

    // 4 ticks: IF the idle furnace drew its static 50 EU demand, the
    // accumulator (50/tick) would pay for 2 coal burns (ticks 2 and 4).
    for _ in 0..4 {
        sim.tick_blocking();
    }
    apply_burn_hints(&mut sim);

    let coal: u16 = sim
        .get_machine(gen)
        .unwrap()
        .input
        .iter()
        .map(|s| if s.item_id == ITEM_COAL { s.count } else { 0 })
        .sum();
    assert_eq!(
        coal, 10,
        "an idle (no recipe, no input) furnace must NOT draw grid power — the \
         generator keeps its fuel (coal left: {})",
        coal
    );
}

/// The fix gates the demand, it does not remove it: a furnace that WANTS to
/// run (recipe selected + inputs satisfied) draws its 50 EU/tick and the
/// generator burns for it (2 coal over 4 ticks at a 50 EU deficit).
#[test]
fn active_machine_draws_grid_power() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    let gen = bp(0, 0, 0);
    let furnace = bp(1, 0, 0);
    sim.add_machine(gen, MachineType::Generator);
    sim.add_machine(furnace, MachineType::Furnace);
    let ore = sim.recipes.get(0).expect("recipe 0").inputs[0].item;
    assert!(sim.set_machine_recipe(furnace, 0));
    sim.machine_put_input(
        furnace,
        ItemStack {
            item_id: ore,
            count: 1,
            wear: 0,
        },
        0,
    );
    sim.machine_put_input(
        gen,
        ItemStack {
            item_id: ITEM_COAL,
            count: 10,
            wear: 0,
        },
        0,
    );

    // 20 ticks: at 50 EU/tick the accumulator (coal 500 J) pays for two coal
    // burns (ticks 10 and 20).
    for _ in 0..20 {
        sim.tick_blocking();
    }
    apply_burn_hints(&mut sim);

    let coal: u16 = sim
        .get_machine(gen)
        .unwrap()
        .input
        .iter()
        .map(|s| if s.item_id == ITEM_COAL { s.count } else { 0 })
        .sum();
    assert_eq!(
        coal, 8,
        "an ACTIVE furnace (recipe + input) draws 50 EU/tick — the generator \
         burns 2 coal over 20 ticks (coal left: {})",
        coal
    );
}

#[test]
fn milestone_discover_ore_fires() {
    let mut sim = sim_with_threads();
    // Minage de charbon (item 2) → jalon 0 (Coal Discovery)
    sim.note_ore_mined(2);

    let mut buffer = vec![SimDelta::dummy(); 64];
    // Un seul poll : check_milestones+pource sont drainés dans la foulée
    let n = sim.poll_deltas(&mut buffer);
    let ids: Vec<u8> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::MilestoneReached)
        .map(|d| unsafe { d.payload.milestone }.milestone_id)
        .collect();
    assert!(
        ids.contains(&0),
        "le jalon Coal Discovery doit se déclencher"
    );
}

#[test]
fn milestone_build_machine_fires() {
    let mut sim = sim_with_threads();
    // Pose d'une turbine à vapeur → jalon 1 (Steam Power)
    sim.note_node_built("factuanti:steam_turbine");

    let mut buffer = vec![SimDelta::dummy(); 64];
    let n = sim.poll_deltas(&mut buffer);
    let ids: Vec<u8> = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::MilestoneReached)
        .map(|d| unsafe { d.payload.milestone }.milestone_id)
        .collect();
    assert!(ids.contains(&1), "le jalon Steam Power doit se déclencher");
}

// === F10 enforcement gates (steam-slice increment 1) =========================

#[test]
fn f10_tier1_locked_until_m0() {
    let mut sim = sim_with_threads();
    // Fresh world: ceiling 0 — the tier-1 content is locked.
    assert_eq!(sim.tech_ceiling(), 0);
    // Iron ore (id 10, tier 1) is locked at ceiling 0; tier-0 coal is not.
    assert!(!sim.is_item_unlocked(10));
    assert!(sim.is_item_unlocked(2));

    // M0 (coal discovery) lifts the ceiling to 1 through the real counters.
    sim.note_ore_mined(2);
    let mut buffer = vec![SimDelta::dummy(); 64];
    let _ = sim.poll_deltas(&mut buffer);
    assert_eq!(sim.tech_ceiling(), 1);
    assert!(sim.is_item_unlocked(10));
}

#[test]
fn f10_locked_recipe_selection_refused() {
    let mut sim = sim_with_threads();
    let pos = bp(5, 64, -5);
    sim.add_machine(pos, MachineType::Furnace);
    // The first furnace recipe (iron_ore -> iron_ingot) uses tier-1 items:
    // the selection is refused at ceiling 0 — the single mutation chokepoint.
    let iron_recipe = sim
        .recipes
        .all()
        .iter()
        .find(|r| r.machine_type == MachineType::Furnace)
        .map(|r| r.id)
        .expect("a furnace recipe exists");
    assert!(!sim.set_machine_recipe(pos, iron_recipe));
    // After M0 the same selection applies.
    sim.note_ore_mined(2);
    let mut buffer = vec![SimDelta::dummy(); 64];
    let _ = sim.poll_deltas(&mut buffer);
    assert!(sim.set_machine_recipe(pos, iron_recipe));
}

#[test]
fn f10_production_counts_committed_batches_not_hints() {
    // F10 step 5: the ProduceItem accounting rides the COMMITTED batch
    // results — a hint-only cycle that never commits counts nothing. The
    // full batch-path proof lives in the FFI persistence tests; here the
    // sim-side contract is pinned: note_item_produced feeds the counters
    // and the milestone reads them.
    let mut sim = sim_with_threads();
    sim.note_item_produced(73, 1); // M4: ProduceItem(processor, 1)
    let mut buffer = vec![SimDelta::dummy(); 64];
    let _ = sim.poll_deltas(&mut buffer);
    let ids: Vec<u8> = buffer
        .iter()
        .filter(|d| d.delta_type == DeltaType::MilestoneReached)
        .map(|d| unsafe { d.payload.milestone }.milestone_id)
        .collect();
    assert!(ids.contains(&4), "M4 (processor produced) must fire");
}

#[test]
fn solar_dynamic_generator_day_night() {
    let mut sim = sim_with_threads();
    // Générateur dynamique (solaire, base 30 EU) en (0,0,0)
    sim.add_power_node(bp(0, 0, 0), PowerNodeType::DynamicGenerator, 30, 0, 128, 0);

    // Midi (tod=0.5) : production max
    sim.set_time_of_day(0.5);
    sim.tick_blocking();
    let prod = sim.power_grid.get_node(bp(0, 0, 0)).unwrap().production;
    assert_eq!(prod, 30, "production solaire au zénith = base");

    // Minuit (tod=0.0) : production nulle
    sim.set_time_of_day(0.0);
    sim.tick_blocking();
    let prod = sim.power_grid.get_node(bp(0, 0, 0)).unwrap().production;
    assert_eq!(prod, 0, "pas de production solaire la nuit");
}

#[test]
fn turbine_eu_injected_into_power_grid() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    // Turbine avec 10 vapeur → consomme 5 → 25 EU (5 EU/unité). La
    // vapeur doit être injectée (label + volume) — une turbine neuve
    // porte None (elle ne mange jamais l'eau du réseau).
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Turbine);
    let turbine_node = sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap();
    turbine_node.fluid_type = FluidType::Steam;
    turbine_node.volume = 10;

    sim.tick_blocking();

    // Le node générateur du power grid (à la position de la turbine)
    // porte la production du tick.
    let node = sim.power_grid.get_node(bp(0, 0, 0)).unwrap();
    assert_eq!(node.node_type, PowerNodeType::Generator);
    assert_eq!(node.production, 25, "EU turbine injectés dans le grid");

    // Vapeur consommée (10 - 5 = 5)
    let turbine = sim.fluid_grid.get_node(bp(0, 0, 0)).unwrap();
    assert_eq!(turbine.volume, 5);
}

#[test]
fn battery_charge_rate_capped() {
    let mut sim = sim_with_threads();
    // Générateur 500 EU + batterie capacité 10 000 : le plafond de
    // recharge (100 EU/tick, phase 6) s'applique.
    sim.add_power_node(bp(0, 0, 0), PowerNodeType::Generator, 500, 0, 128, 0);
    sim.add_power_node(bp(1, 0, 0), PowerNodeType::Storage, 0, 0, 128, 10_000);

    sim.tick_blocking();

    let charge = sim.power_grid.get_node(bp(1, 0, 0)).unwrap().charge;
    assert_eq!(
        charge, CHARGE_RATE_PER_TICK,
        "la recharge est plafonnée à {} EU/tick",
        CHARGE_RATE_PER_TICK
    );
}

#[test]
fn electric_furnace_smelts_faster() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    // Four électrique : recette ore→ingot à 30 ticks (2x le four base)
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::ElectricFurnace);
    sim.add_power_node(pos, PowerNodeType::Generator, 100, 0, 128, 0);
    // Recette ElectricFurnace : iron_ore→iron_ingot à 30 ticks — c'est
    // la recette 9 du registre complet.
    sim.set_machine_recipe(pos, 9);
    sim.machine_put_input(
        pos,
        ItemStack {
            item_id: ITEM_IRON_ORE,
            count: 10,
            wear: 0,
        },
        0,
    );

    // 30 ticks → 1 cycle (le four à charbon en faudrait 60)
    for _ in 0..30 {
        sim.tick_blocking();
    }
    let taken = sim.machine_take_output(pos, 10);
    assert_eq!(taken.item_id, ITEM_IRON_INGOT);
    assert_eq!(taken.count, 1, "le four électrique fond en 30 ticks");
}

#[test]
fn boiler_consumes_coal_per_boil() {
    let mut sim = sim_with_threads();
    // Pompe + chaudière (machine avec charbon)
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Pump);
    sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Boiler);
    sim.add_machine(bp(1, 0, 0), MachineType::Boiler);
    sim.machine_put_input(
        bp(1, 0, 0),
        ItemStack {
            item_id: ITEM_COAL,
            count: 10,
            wear: 0,
        },
        0,
    );

    // Assez de ticks pour au moins une ébullition
    for _ in 0..(BOIL_TEMPERATURE as u32 + 60) {
        sim.tick_blocking();
    }
    // Le batch possède le décrément — applique le hint d'ébullition (la
    // projection est lecture seule).
    apply_burn_hints(&mut sim);

    // Le charbon a été consommé (1 par ébullition)
    let coal: u16 = sim
        .get_machine(bp(1, 0, 0))
        .unwrap()
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_COAL)
        .map(|s| s.count)
        .sum();
    assert!(
        coal < 10,
        "le charbon doit être consommé par les ébullitions (reste: {})",
        coal
    );

    // Et la chaudière a produit de la vapeur
    let boiler = sim.fluid_grid.get_node(bp(1, 0, 0)).unwrap();
    assert_eq!(boiler.fluid_type, FluidType::Steam);
}

#[test]
fn boiler_boil_hint_reaches_poll_output() {
    // Increment-0 spike regression: the boil's energy-burn hint must publish
    // on the PUBLIC delta queue — drained by poll_deltas in the SAME tick —
    // NOT inside the generation-gated worker result. The gated result dies
    // whenever the ~2 Hz formspec sync bumps the generation mid-tick (the
    // spike: coal_left froze at its loaded value because the gated hint was
    // dropped with the stale results). The Server polls right after
    // requestTick and BEFORE the refresh sync, so the public-queue hint
    // always reaches the batch — the bump that follows only purges the
    // (already drained) queue and the stale worker snapshots.
    let mut sim = sim_with_threads();
    let boiler = bp(0, 0, 0);
    sim.add_fluid_node(boiler, FluidNodeType::Boiler);
    sim.add_machine(boiler, MachineType::Boiler);
    {
        let node = sim.fluid_grid.get_node_mut(boiler).unwrap();
        node.fluid_type = FluidType::Water;
        node.volume = 100;
        // One heat unit short of the boil: the tick's fluid pass converts.
        node.temperature = BOIL_TEMPERATURE - 1;
    }
    sim.machine_put_input(
        boiler,
        ItemStack {
            item_id: ITEM_COAL,
            count: 10,
            wear: 0,
        },
        0,
    );

    // The tick's fluid pass boils: the hint lands on the public queue and
    // the worker is spawned. Poll IMMEDIATELY (the production order): the
    // public-queue hint drains before any generation bump can purge it.
    let _ = sim.request_tick(0.05);
    let mut buffer = vec![SimDelta::dummy(); 256];
    let n = sim.poll_deltas(&mut buffer);
    let burn_hints = buffer[..n]
        .iter()
        .filter(|d| d.delta_type == DeltaType::EnergyBurn)
        .count();

    assert!(
        burn_hints > 0,
        "the boil hint must reach the poll output (the batch) on the public \
         delta queue, independent of the gated worker results"
    );
}

#[test]
fn sync_noop_does_not_bump_generation() {
    // The ~2 Hz formspec refresh syncs every open machine UNCONDITIONALLY.
    // A bump on every sync would invalidate the in-flight worker tick ~2x per
    // second per open formspec and chronically drop its results (the
    // steam-spike stall: the gated boil hints never reached the batch). The
    // sync is a native→mirror reconciliation: a no-op reconciliation (the
    // mirror already carries the native state) must NOT bump — a real
    // divergence (the player moved items natively, a fuel projection ahead of
    // the native store) still does (the worker snapshot was frozen against
    // the old mirror).
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Boiler);
    let coal = ItemStack {
        item_id: ITEM_COAL,
        count: 20,
        wear: 0,
    };

    // First sync: lands the fuel (the mirror was empty) → a real divergence.
    let g0 = sim.current_generation();
    assert!(sim.seed_machine_inventories(pos, &[coal], &[]));
    assert!(
        sim.current_generation() > g0,
        "a real divergence bumps the generation"
    );

    // Same native state: the reconciliation is a no-op → no bump.
    let g1 = sim.current_generation();
    assert!(sim.seed_machine_inventories(pos, &[coal], &[]));
    assert_eq!(
        sim.current_generation(),
        g1,
        "a no-op sync must not invalidate the in-flight tick"
    );

    // A real divergence still bumps (native-wins invalidation).
    let g2 = sim.current_generation();
    assert!(sim.seed_machine_inventories(pos, &[], &[]));
    assert!(sim.current_generation() > g2);
    assert_eq!(
        sim.machines.get(&pos).unwrap().input[0].count,
        0,
        "the mirror follows the native store"
    );
}

// ============================================================================
// Phase 6b — Gisements de ressources : purification, gangue, combustibles
// ============================================================================

#[test]
fn purifier_refines_raw_ore_into_concentrate_and_gangue() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Purifier);
    power_machine(&mut sim, p);
    // Recette 36 : 4 charbon brut impur → 1 charbon + 3 gangue
    assert!(sim.set_machine_recipe(p, 36));
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 256];
    let mut cycles = 0;
    for _ in 0..60 {
        sim.tick_blocking();
        let deltas = poll(&mut sim, &mut buffer);
        for d in &deltas {
            if d.delta_type == DeltaType::CycleComplete {
                cycles += 1;
                let payload = unsafe { d.payload.cycle };
                assert_eq!(payload.input_item_0, ITEM_RAW_COAL_IMPURE);
                assert_eq!(payload.input_count_0, 4);
                assert_eq!(payload.output_item_0, ITEM_COAL);
                assert_eq!(payload.output_count_0, 1);
                assert_eq!(payload.output_item_1, ITEM_GANGUE);
                assert_eq!(payload.output_count_1, 3);
            }
        }
    }
    assert_eq!(cycles, 1, "un cycle de purification après 60 ticks");

    let machine = sim.machines.get(&p).unwrap();
    let coal: u16 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_COAL)
        .map(|s| s.count)
        .sum();
    let gangue: u16 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_GANGUE)
        .map(|s| s.count)
        .sum();
    assert_eq!(coal, 1, "1 concentré produit");
    assert_eq!(gangue, 3, "3 gangue produites dans le même cycle");
    assert!(
        machine.input.iter().all(|s| s.is_empty()),
        "l'entrée est consommée une seule fois"
    );
}

#[test]
fn purifier_output_full_preserves_input() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Purifier);
    power_machine(&mut sim, p);

    // Sortie pleine de gangue (4 slots × 99) : le concentré n'a aucune
    // place → OutputFull AVANT consommation de l'entrée (piège known du
    // plan 6b : pas de matière détruite).
    {
        let machine = sim.machines.get_mut(&p).unwrap();
        for slot in machine.output.iter_mut() {
            *slot = ItemStack {
                item_id: ITEM_GANGUE,
                count: 99,
                wear: 0,
            };
        }
    }
    assert!(sim.set_machine_recipe(p, 36));
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0,
        },
        0,
    );

    // F11 contract: the hold lands at the ready commit (progress == 60).
    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut deltas: Vec<SimDelta> = Vec::new();
    for _ in 0..64 {
        sim.tick_blocking();
        deltas.extend(poll(&mut sim, &mut buffer));
    }

    assert!(
        deltas.iter().any(|d| {
            d.delta_type == DeltaType::MachineStateChange
                && unsafe { d.payload.state_change }.new_state == MachineState::OutputFull
        }),
        "OutputFull attendu quand les sorties sont pleines"
    );
    assert!(
        !deltas
            .iter()
            .any(|d| d.delta_type == DeltaType::CycleComplete),
        "aucun cycle ne se termine avec les sorties pleines"
    );

    // L'entrée est intacte
    let machine = sim.machines.get(&p).unwrap();
    let raw: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_RAW_COAL_IMPURE)
        .map(|s| s.count)
        .sum();
    assert_eq!(
        raw, 4,
        "l'entrée n'est pas consommée quand la sortie est pleine"
    );
}

/// The purifier detects its recipe from the input ore — there is no recipe
/// selector on its formspec. The detected recipe must be recorded on the
/// machine so the drained-batch commit (dry_run_cycle, which resolves the
/// recipe from `recipe_id`) accepts the cycle. This is the real gameplay
/// path: no `set_machine_recipe` call anywhere.
#[test]
fn purifier_auto_detects_recipe_without_selection() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Purifier);
    power_machine(&mut sim, p);
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0,
        },
        0,
    );

    let mut buffer = vec![SimDelta::dummy(); 256];
    let mut cycles = 0;
    for _ in 0..66 {
        sim.tick_blocking();
        let deltas = poll(&mut sim, &mut buffer);
        cycles += deltas
            .iter()
            .filter(|d| d.delta_type == DeltaType::CycleComplete)
            .count();
    }
    assert_eq!(cycles, 1, "the auto-detected recipe completes a cycle");

    let machine = sim.machines.get(&p).unwrap();
    let coal: u16 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_COAL)
        .map(|s| s.count)
        .sum();
    let gangue: u16 = machine
        .output
        .iter()
        .filter(|s| s.item_id == ITEM_GANGUE)
        .map(|s| s.count)
        .sum();
    assert_eq!(coal, 1, "1 concentrate produced without recipe selection");
    assert_eq!(gangue, 3, "3 gangue produced in the same cycle");
    assert!(
        machine.input.iter().all(|s| s.is_empty()),
        "the input is consumed once"
    );
}

#[test]
fn mixer_concrete_with_gangue() {
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Mixer);
    power_machine(&mut sim, p);
    // Recipe 60: 1 cement + 2 gangue -> 2 concrete (gangue aggregate).
    assert!(sim.set_machine_recipe(p, 60));
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_CEMENT,
            count: 1,
            wear: 0,
        },
        0,
    );
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_GANGUE,
            count: 2,
            wear: 0,
        },
        1,
    );

    // F11 wave 1: the gangue-aggregate concrete recipe carries the Water 10
    // fluid requirement — content-valid but NOT executable (never a waterless
    // fallback): the machine holds at its cycle length (NoInput state, the
    // reason lives in the cycle-decision status) and nothing is consumed.
    // Execution arrives with F21 (wave 3).
    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut cycles = 0;
    let mut no_fluid = false;
    for _ in 0..80 {
        sim.tick_blocking();
        let deltas = poll(&mut sim, &mut buffer);
        for d in &deltas {
            if d.delta_type == DeltaType::CycleComplete {
                cycles += 1;
            }
            if d.delta_type == DeltaType::MachineStateChange
                && unsafe { d.payload.state_change }.new_state == MachineState::NoInput
            {
                no_fluid = true;
            }
        }
    }
    assert_eq!(cycles, 0, "no waterless concrete cycle in wave 1");
    assert!(no_fluid, "input hold expected for the water recipe");
    let machine = sim.get_machine(p).unwrap();
    let cement: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_CEMENT)
        .map(|s| s.count)
        .sum();
    let gangue: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_GANGUE)
        .map(|s| s.count)
        .sum();
    assert_eq!(cement, 1, "input preserved (nothing consumed)");
    assert_eq!(gangue, 2, "input preserved (nothing consumed)");
}

#[test]
fn mixer_concrete_with_stone() {
    // F11: concrete, stone aggregate — 1 cement + 2 stone -> 2 concrete.
    // Stone is node-backed (id 3, F03); this verifies the aggregate recipe
    // resolves stone and the cycle completes. Water is the F21 fluid path.
    let mut sim = sim_with_threads();
    // F10: mechanics tests exercise unlocked content (the gates are
    // covered by the progression tests).
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Mixer);
    power_machine(&mut sim, p);
    assert!(sim.set_machine_recipe(p, 18)); // stone-aggregate concrete
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_CEMENT,
            count: 1,
            wear: 0,
        },
        0,
    );
    sim.machine_put_input(
        p,
        ItemStack {
            item_id: ITEM_STONE,
            count: 2,
            wear: 0,
        },
        1,
    );

    // F11 wave 1: the stone-aggregate concrete recipe carries the Water 10
    // fluid requirement — content-valid but NOT executable (never a waterless
    // fallback): hold at the cycle length (NoInput state), nothing consumed.
    let mut buffer = vec![SimDelta::dummy(); 512];
    let mut cycles = 0;
    let mut no_fluid = false;
    for _ in 0..80 {
        sim.tick_blocking();
        let deltas = poll(&mut sim, &mut buffer);
        for d in &deltas {
            if d.delta_type == DeltaType::CycleComplete {
                cycles += 1;
            }
            if d.delta_type == DeltaType::MachineStateChange
                && unsafe { d.payload.state_change }.new_state == MachineState::NoInput
            {
                no_fluid = true;
            }
        }
    }
    assert_eq!(cycles, 0, "no waterless concrete cycle in wave 1");
    assert!(no_fluid, "input hold expected for the water recipe");
    let machine = sim.get_machine(p).unwrap();
    let cement: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_CEMENT)
        .map(|s| s.count)
        .sum();
    let stone: u16 = machine
        .input
        .iter()
        .filter(|s| s.item_id == ITEM_STONE)
        .map(|s| s.count)
        .sum();
    assert_eq!(cement, 1, "input preserved (nothing consumed)");
    assert_eq!(stone, 2, "input preserved (nothing consumed)");
}

#[test]
fn fuel_table_purity_yield() {
    // Table de combustibles phase 6b : le charbon brut vaut proportionnellement
    // à sa pureté (charbon purifié = 4 unités de chaleur).
    assert_eq!(fuel_heat(ITEM_COAL), 4);
    assert_eq!(fuel_heat(ITEM_RAW_COAL_PURE), 4);
    assert_eq!(fuel_heat(202), 3); // rich
    assert_eq!(fuel_heat(201), 2); // normal
    assert_eq!(fuel_heat(ITEM_RAW_COAL_IMPURE), 1);
    assert_eq!(fuel_heat(999), 0, "item non combustible");
    assert_eq!(BOIL_FUEL_HEAT, 4, "1 ébullition = 1 équivalent charbon");
    // Forest & tools wave: wood burns at 1 heat (a quarter of purified coal
    // — 4x the items per heat, the SAME EU per heat), charcoal at 2.
    assert_eq!(fuel_heat(super::machine::ITEM_WOOD), 1);
    assert_eq!(fuel_heat(super::machine::ITEM_CHARCOAL), 2);
}

#[test]
fn generator_input_rejects_non_fuel_ejection() {
    // The ejection probe must enforce the generator's fuel-only input rule —
    // the same rule FactorySim::slot_accepts applies to player inserts.
    // Without it, eject_machine_outputs dumps non-fuel machine output (ore,
    // gangue) into an adjacent generator's input, where the burn plan skips
    // it: the items vanish from the source machine (the "output de-pop").
    let bp = BlockPos { x: 0, y: 0, z: 0 };
    let gen = super::machine::Machine::new(bp, MachineType::Generator);
    // Empty input: room exists, but non-fuel is still refused.
    assert!(
        !super::belt::machine_input_can_accept(&gen, ITEM_IRON_ORE, 1),
        "ore must not be ejected into a generator fuel slot"
    );
    assert!(
        !super::belt::machine_input_can_accept(&gen, ITEM_GANGUE, 1),
        "gangue must not be ejected into a generator fuel slot"
    );
    // Fuel is still accepted into the empty slot.
    assert!(super::belt::machine_input_can_accept(&gen, ITEM_COAL, 1));
    // Non-generator machines are unaffected: an empty slot accepts anything.
    let furnace = super::machine::Machine::new(bp, MachineType::Furnace);
    assert!(super::belt::machine_input_can_accept(
        &furnace,
        ITEM_IRON_ORE,
        1
    ));
}

#[test]
fn wood_burns_four_items_per_boil_same_heat_as_coal() {
    // The burn PLAN is the fuel decision: the same 4-heat budget consumes
    // 4 wood items (1 heat each) where purified coal consumes 1 (4 heat) —
    // identical EU output (heat * EU_PER_FUEL_HEAT), 4x the consumption
    // ("wood burns faster", same generator power).
    use super::machine::{Machine, ITEM_CHARCOAL, ITEM_WOOD};
    let mut wood_machine = Machine::new(bp(0, 0, 0), MachineType::Generator);
    wood_machine.input[0] = ItemStack {
        item_id: ITEM_WOOD,
        count: 16,
        wear: 0,
    };
    let wood_plan = super::energy_burn_plan(&wood_machine, BOIL_FUEL_HEAT);
    let wood_burned: u32 = wood_plan.iter().map(|&(_, _, c)| c as u32).sum();
    let wood_heat: u32 = wood_plan
        .iter()
        .map(|&(_, item, c)| fuel_heat(item) * c as u32)
        .sum();
    assert_eq!(wood_burned, 4, "4 wood items per 4-heat boil");
    assert_eq!(wood_heat, BOIL_FUEL_HEAT, "the plan delivers the budget");

    let mut coal_machine = Machine::new(bp(0, 0, 0), MachineType::Generator);
    coal_machine.input[0] = ItemStack {
        item_id: ITEM_COAL,
        count: 16,
        wear: 0,
    };
    let coal_plan = super::energy_burn_plan(&coal_machine, BOIL_FUEL_HEAT);
    let coal_burned: u32 = coal_plan.iter().map(|&(_, _, c)| c as u32).sum();
    let coal_heat: u32 = coal_plan
        .iter()
        .map(|&(_, item, c)| fuel_heat(item) * c as u32)
        .sum();
    assert_eq!(coal_burned, 1, "1 coal item per 4-heat boil");
    assert_eq!(
        coal_heat, wood_heat,
        "identical heat per boil = identical EU"
    );

    // Charcoal: 2 items for the boil (the refined wood fuel, heat 2).
    let mut charcoal_machine = Machine::new(bp(0, 0, 0), MachineType::Generator);
    charcoal_machine.input[0] = ItemStack {
        item_id: ITEM_CHARCOAL,
        count: 16,
        wear: 0,
    };
    let charcoal_plan = super::energy_burn_plan(&charcoal_machine, BOIL_FUEL_HEAT);
    let charcoal_burned: u32 = charcoal_plan.iter().map(|&(_, _, c)| c as u32).sum();
    assert_eq!(charcoal_burned, 2, "2 charcoal items per 4-heat boil");
}

#[test]
fn boiler_boils_with_impure_coal() {
    let mut sim = sim_with_threads();
    sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Boiler);
    sim.add_machine(bp(0, 0, 0), MachineType::Boiler);
    {
        let node = sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap();
        node.fluid_type = FluidType::Water;
        node.volume = 100;
    }
    // 4 charbons bruts impurs = 4 unités de chaleur = 1 ébullition
    // (rendement proportionnel à la pureté).
    sim.machine_put_input(
        bp(0, 0, 0),
        ItemStack {
            item_id: ITEM_RAW_COAL_IMPURE,
            count: 4,
            wear: 0,
        },
        0,
    );

    for _ in 0..(BOIL_TEMPERATURE as u32 + 5) {
        sim.tick_blocking();
    }
    // Le batch possède le décrément — applique le hint d'ébullition (la
    // projection est lecture seule).
    apply_burn_hints(&mut sim);

    let boiler = sim.fluid_grid.get_node(bp(0, 0, 0)).unwrap();
    assert_eq!(
        boiler.fluid_type,
        FluidType::Steam,
        "l'ébullition a lieu avec du charbon brut impur"
    );
    let remaining: u16 = sim
        .machines
        .get(&bp(0, 0, 0))
        .unwrap()
        .input
        .iter()
        .map(|s| s.count)
        .sum();
    assert_eq!(
        remaining, 0,
        "les 4 charbons impurs sont consommés pour 1 ébullition"
    );
}

// === F04 step 9 audit: power/fluid registration generation ownership ========

#[test]
fn power_fluid_registration_bumps_generation() {
    // F04 step 9 audit: power/fluid node registration is a mutation that can
    // race an in-flight tick (whose has_power snapshot is frozen from the
    // grid) — like machine/belt registration it must bump the generation so
    // the stale tick is dropped and re-run. One Rust generation owner per
    // mutation.
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    use super::fluid::FluidNodeType;
    use super::power::PowerNodeType;

    let g0 = sim.current_generation();
    sim.add_power_node(pos, PowerNodeType::Pole, 0, 0, 128, 0);
    assert!(
        sim.current_generation() > g0,
        "add_power_node bumps the generation"
    );

    let g1 = sim.current_generation();
    assert!(sim.remove_power_node(pos));
    assert!(
        sim.current_generation() > g1,
        "remove_power_node bumps the generation"
    );

    let g2 = sim.current_generation();
    sim.add_fluid_node(pos, FluidNodeType::Pipe);
    assert!(
        sim.current_generation() > g2,
        "add_fluid_node bumps the generation"
    );

    let g3 = sim.current_generation();
    assert!(sim.remove_fluid_node(pos));
    assert!(
        sim.current_generation() > g3,
        "remove_fluid_node bumps the generation"
    );

    // A no-op removal (node absent) does NOT bump — a rejected mutation is
    // not a mutation.
    let g4 = sim.current_generation();
    assert!(!sim.remove_power_node(pos));
    assert!(!sim.remove_fluid_node(pos));
    assert_eq!(
        sim.current_generation(),
        g4,
        "a no-op removal does not bump the generation"
    );
}

// === Container store (inventory-rust-authority Increment 1, amendment A1) ===

#[test]
fn container_lifecycle_and_generation() {
    let mut sim = sim_with_threads();
    let pos = BlockPos { x: 1, y: 2, z: 3 };
    assert!(!sim.container_at(pos));
    let g = sim.current_generation();
    assert!(sim.create_container(pos, &[("input", 8), ("output", 8)]));
    assert!(sim.current_generation() > g, "create_container bumps");
    // Placement is once: a second create refuses.
    assert!(!sim.create_container(pos, &[("input", 8)]));
    assert_eq!(sim.get_container(pos).unwrap().lists.len(), 2);
    let g2 = sim.current_generation();
    assert!(sim.remove_container(pos));
    assert!(sim.current_generation() > g2, "remove_container bumps");
    assert!(!sim.remove_container(pos));
    assert!(!sim.container_at(pos));
}

#[test]
fn container_content_survives_capture_restore() {
    let mut sim = sim_with_threads();
    let pos = BlockPos { x: -4, y: 64, z: 7 };
    assert!(sim.create_container(pos, &[("input", 8), ("output", 8)]));
    {
        let c = sim.get_container_mut(pos).unwrap();
        c.add_item(
            "input",
            ItemStack {
                item_id: ITEM_COAL,
                count: 12,
                wear: 0,
            },
        );
        c.add_item(
            "output",
            ItemStack {
                item_id: ITEM_IRON_INGOT,
                count: 3,
                wear: 250,
            },
        );
    }
    let sections = sim.capture_persistence_sections().expect("capture");
    let found = sections
        .iter()
        .any(|s| s.section_id == crate::sim::persistence::snapshot_payload::SECTION_CONTAINERS);
    assert!(found, "the containers section is captured");

    let mut restored = sim_with_threads();
    let report = restored
        .restore_persistence_sections(&sections)
        .expect("restore");
    assert_eq!(report.containers_applied, 1);
    let c = restored.get_container(pos).expect("container restored");
    assert_eq!(c.get_list("input").unwrap().get(0).unwrap().count, 12);
    assert_eq!(
        c.get_list("output").unwrap().get(0).unwrap(),
        ItemStack {
            item_id: ITEM_IRON_INGOT,
            count: 3,
            wear: 250
        }
    );
    // The full restore is idempotent: re-applying the same sections
    // overwrites, never duplicates.
    let report2 = restored
        .restore_persistence_sections(&sections)
        .expect("re-restore");
    assert_eq!(report2.containers_applied, 1);
    assert_eq!(restored.get_container(pos).unwrap().lists.len(), 2);
}

#[test]
fn container_add_take_rules_use_registry_limits() {
    let mut sim = sim_with_threads();
    let pos = BlockPos { x: 0, y: 0, z: 0 };
    assert!(sim.create_container(pos, &[("input", 2)]));
    // Coal stack_max is 999 (content/items.rs): 2 slots hold 1998, the rest
    // is refused leftover — never silently dropped (F03 §5).
    let c = sim.get_container_mut(pos).unwrap();
    let leftover = c.add_item(
        "input",
        ItemStack {
            item_id: ITEM_COAL,
            count: 2000,
            wear: 0,
        },
    );
    assert_eq!(leftover.count, 2);
    let taken = c.take_item("input", 0, 999);
    assert_eq!(taken.count, 999);
}

/// A recipe machine mid-cycle PAUSES when the grid loses power: progress is
/// held (not reset) and the inputs are NOT consumed (consumption happens at
/// the cycle commit, not at the start). Restoring power resumes from the
/// held progress — nothing is wasted by an interruption.
#[test]
fn machine_pauses_and_resumes_when_power_is_cut() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    let gen = bp(0, 0, 0);
    let pur = bp(1, 0, 0);
    sim.add_machine(gen, MachineType::Generator);
    sim.add_machine(pur, MachineType::Purifier);
    let recipe = sim
        .recipes
        .all()
        .iter()
        .find(|r| r.machine_type == MachineType::Purifier)
        .expect("a purifier recipe")
        .clone();
    assert!(sim.set_machine_recipe(pur, recipe.id));
    sim.machine_put_input(
        pur,
        ItemStack {
            item_id: recipe.inputs[0].item,
            count: 4,
            wear: 0,
        },
        0,
    );
    sim.machine_put_input(
        gen,
        ItemStack {
            item_id: ITEM_COAL,
            count: 100,
            wear: 0,
        },
        0,
    );

    // Powered: progress advances.
    for _ in 0..10 {
        sim.tick_blocking();
    }
    let held = sim.get_machine(pur).unwrap().progress;
    assert!(held > 0, "progress advances while powered (got {})", held);

    // Power cut: empty the generator's fuel.
    sim.machines.get_mut(&gen).unwrap().input[0] = ItemStack {
        item_id: 0,
        count: 0,
        wear: 0,
    };
    for _ in 0..5 {
        sim.tick_blocking();
    }
    let m = sim.get_machine(pur).unwrap();
    assert_eq!(
        m.progress, held,
        "progress HELD while unpowered (was {})",
        held
    );
    assert!(
        super::machine::inputs_satisfied(&m.input, &recipe),
        "inputs must NOT be consumed mid-cycle"
    );

    // Power restored: refuel and resume from the held progress.
    sim.machine_put_input(
        gen,
        ItemStack {
            item_id: ITEM_COAL,
            count: 100,
            wear: 0,
        },
        0,
    );
    for _ in 0..5 {
        sim.tick_blocking();
    }
    let m = sim.get_machine(pur).unwrap();
    assert!(
        m.progress > held,
        "resumes from held progress (held {} now {})",
        held,
        m.progress
    );
}

// ============================================================================
// Architecture remediation — Phase 0 regression tests (see
// .kilo/plans/factuanti-architecture-remediation.md)
// ============================================================================

use super::machine::Machine;
use super::RecipeRegistry;

/// T1: a completed cycle whose hint never reaches the drained batch must
/// not stall the machine forever. The watchdog releases the hold after a
/// bounded number of ticks and the machine re-hints on its own.
#[test]
fn cycle_pending_watchdog_releases_stale_hold() {
    let recipes = RecipeRegistry::new();
    let mut m = Machine::new(bp(0, 0, 0), MachineType::Furnace);
    m.recipe_id = 0; // iron_ore -> iron_ingot, 60 ticks
    m.has_power = true;
    m.cycle_pending = true;
    m.progress = 60;

    // No batch ever commits: 200 ticks is far beyond any commit round-trip.
    for _ in 0..200 {
        m.tick(&recipes);
    }
    assert!(
        !m.cycle_pending,
        "a lost cycle hint must not stall the machine forever"
    );
    assert_eq!(m.progress, 0, "the released hold resets progress");

    // Self-heal: with inputs present the machine re-hints a fresh cycle.
    m.input[0] = ItemStack {
        item_id: ITEM_IRON_ORE,
        count: 1,
        wear: 0,
    };
    let mut reheinted = false;
    for _ in 0..61 {
        m.tick(&recipes);
        if m.cycle_pending {
            reheinted = true;
            break;
        }
    }
    assert!(
        reheinted,
        "after recovery the machine must re-hint its cycle"
    );
}

/// T3: fluid equalisation must conserve volume exactly. The old per-node
/// clamped adjustment broke the zero-sum property and minted fluid on
/// asymmetric networks (three nodes: 100 -> 110 in a single tick).
#[test]
fn fluid_equalization_conserves_volume() {
    let mut sim = sim_with_threads();
    // Three pipes in a line, A full, B and C empty (asymmetric network).
    for x in 0..3 {
        sim.add_fluid_node(bp(x, 0, 0), FluidNodeType::Pipe);
    }
    {
        let a = sim.fluid_grid.get_node_mut(bp(0, 0, 0)).unwrap();
        a.volume = 100;
        a.fluid_type = FluidType::Water;
    }

    for tick in 0..50 {
        sim.tick_blocking();
        let total: u32 = (0..3)
            .map(|x| sim.fluid_grid.get_node(bp(x, 0, 0)).unwrap().volume)
            .sum();
        assert_eq!(total, 100, "volume must be conserved (tick {tick})");
    }

    // And it still converges towards communicating-vessels equilibrium.
    let volumes: Vec<u32> = (0..3)
        .map(|x| sim.fluid_grid.get_node(bp(x, 0, 0)).unwrap().volume)
        .collect();
    let max = *volumes.iter().max().unwrap();
    let min = *volumes.iter().min().unwrap();
    assert!(
        max - min <= 1,
        "levels must converge towards equilibrium (got {volumes:?})"
    );
}

/// T4: satisfaction must be computed on deliverable FLOW, not on stored
/// charge. A full battery bank must not mark a network as satisfied beyond
/// what its discharge rate can actually deliver this tick.
#[test]
fn battery_charge_does_not_inflate_satisfaction_beyond_discharge_rate() {
    let mut sim = sim_with_threads();
    sim.add_power_node(
        bp(0, 0, 0),
        PowerNodeType::Consumer,
        0,
        500,
        DEFAULT_PRIORITY,
        0,
    );
    sim.add_power_node(
        bp(1, 0, 0),
        PowerNodeType::Storage,
        0,
        0,
        DEFAULT_PRIORITY,
        10_000,
    );
    sim.power_grid.get_node_mut(bp(1, 0, 0)).unwrap().charge = 10_000;
    sim.power_grid.recompute_totals();

    let net = sim.power_grid.get_network(bp(0, 0, 0)).unwrap();
    // Deliverable this tick: 0 production + min(10_000 charge, 100 rate).
    assert!(
        (net.satisfaction - 100.0 / 500.0).abs() < 0.01,
        "satisfaction must use the discharge rate, got {}",
        net.satisfaction
    );
    assert!(
        !sim.power_grid
            .is_machine_powered(bp(0, 0, 0), DEFAULT_PRIORITY),
        "a 100 EU/tick discharge cannot power a 500 EU/tick demand"
    );
}

// ============================================================================
// Remediation wave 2 — generation discipline, determinism, transfers
// ============================================================================

/// Owner/access mutations must invalidate in-flight ticks (the worker
/// snapshot carries them), but a redundant set must NOT bump: the bridge
/// retries pending owner assignments every poll.
#[test]
fn owner_access_changes_bump_generation_only_on_divergence() {
    let mut sim = sim_with_threads();
    let pos = bp(0, 0, 0);
    sim.add_machine(pos, MachineType::Furnace);
    let g0 = sim.current_generation();
    assert!(sim.set_machine_owner(pos, "alice"));
    assert!(
        sim.current_generation() > g0,
        "a real owner change must invalidate in-flight ticks"
    );
    let g1 = sim.current_generation();
    assert!(sim.set_machine_owner(pos, "alice"));
    assert_eq!(
        sim.current_generation(),
        g1,
        "a redundant owner set must not bump (bridge retries every poll)"
    );
    assert!(sim.set_machine_access(pos, super::MachineAccess::Private));
    assert!(sim.current_generation() > g1);
    let g2 = sim.current_generation();
    assert!(sim.set_machine_access(pos, super::MachineAccess::Private));
    assert_eq!(sim.current_generation(), g2);
}

/// Identical sims must produce identical quest completion orders: HashMap /
/// HashSet iteration order must never leak into player-facing delivery.
#[test]
fn credit_production_is_deterministic_across_identical_sims() {
    const ID_STEEL: u16 = 4; // steel recipe id (recipe_tests ID_STEEL_FURNACE)
    let steel = crate::content::item_registry().name_to_id("factuanti:steel_ingot");
    assert_ne!(steel, 0);
    let build = || {
        let mut sim = sim_with_threads();
        sim.quest_join_player("alice");
        sim.quest_join_player("bob");
        for (i, owner) in ["alice", "bob"].iter().enumerate() {
            let pos = bp(i as i16, 0, 0);
            sim.add_machine(pos, MachineType::FurnaceMk2);
            sim.set_machine_owner(pos, owner);
            let m = sim.machines.get_mut(&pos).unwrap();
            m.has_power = true;
            m.recipe_id = ID_STEEL;
        }
        sim.note_item_produced(steel, 1);
        sim
    };
    let mut a = build();
    let mut b = build();
    a.credit_production();
    b.credit_production();
    let da = a.quest_drain_completions();
    let db = b.quest_drain_completions();
    assert!(
        !da.is_empty(),
        "steel production must complete the feat for credited players"
    );
    assert_eq!(
        da, db,
        "identical sims must produce identical completion orders"
    );
}

/// Ejection emits ONE transfer intent per output stack, not one per
/// insertable neighbour (the old code relied on batch-side dedup alone).
#[test]
fn eject_emits_one_intent_per_stack_not_per_neighbour() {
    let source = bp(0, 0, 0);
    let mut machines = std::collections::HashMap::new();
    let mut m = Machine::new(source, MachineType::Furnace);
    m.output[0] = ItemStack {
        item_id: ITEM_IRON_INGOT,
        count: 5,
        wear: 0,
    };
    machines.insert(source, m);
    let mut belts = std::collections::HashMap::new();
    // Two adjacent belts, both insertable (east and west of the source).
    belts.insert(
        bp(1, 0, 0),
        super::Belt::new(bp(1, 0, 0), BeltDirection::East, BELT_MK1_SPEED),
    );
    belts.insert(
        bp(-1, 0, 0),
        super::Belt::new(bp(-1, 0, 0), BeltDirection::West, BELT_MK1_SPEED),
    );
    let mut deltas = Vec::new();
    super::eject_machine_outputs(&mut machines, &mut belts, &mut deltas);
    let intents = deltas
        .iter()
        .filter(|d| d.delta_type == DeltaType::TransferIntent)
        .count();
    assert_eq!(
        intents, 1,
        "one transfer intent per output stack, got {intents}"
    );
}

/// Output reservation splits across partial stacks: 4 stacks with 4 room
/// each fit an output of 8 even though no single stack holds it whole and
/// no slot is empty (the old code returned a false OutputFull).
#[test]
fn reserve_outputs_splits_across_partial_stacks() {
    let item = ITEM_IRON_INGOT;
    let limit = stack_limit(item);
    assert!(limit >= 8, "test needs a stack limit >= 8, got {limit}");
    let near_full = (limit - 4) as u16;
    let current = [
        ItemStack {
            item_id: item,
            count: near_full,
            wear: 0,
        },
        ItemStack {
            item_id: item,
            count: near_full,
            wear: 0,
        },
        ItemStack {
            item_id: item,
            count: near_full,
            wear: 0,
        },
        ItemStack {
            item_id: item,
            count: near_full,
            wear: 0,
        },
    ];
    let recipe = super::Recipe::new(
        u16::MAX - 1,
        vec![],
        vec![super::RecipeSlot::new(item, 8)],
        vec![],
        1,
        MachineType::Furnace,
    );
    let post = super::machine::reserve_outputs(&current, &recipe)
        .expect("split across partial stacks must fit");
    let total: u32 = post.iter().map(|s| s.count as u32).sum();
    assert_eq!(
        total,
        4 * near_full as u32 + 8,
        "conservation: nothing lost"
    );
    assert!(
        post.iter().all(|s| s.count as u32 <= limit),
        "registry ceilings respected"
    );
}

/// Behavior lock: a machine-bound logistics transfer emits its intent AND
/// keeps the item in the source buffer until the batch approves (the intent
/// is only emitted when the re-insert succeeded — never a duplication
/// vector).
#[test]
fn logistics_machine_intent_keeps_item_in_buffer_until_batch() {
    let mut logistics = std::collections::HashMap::new();
    let source = bp(0, 0, 0);
    let mut node = super::LogisticsNode::new_sorter(source, BeltDirection::East);
    node.try_input(BeltItem {
        item_id: ITEM_IRON_INGOT,
        count: 3,
        progress: 0,
    });
    logistics.insert(source, node);
    let mut machines = std::collections::HashMap::new();
    let target = bp(1, 0, 0);
    machines.insert(target, Machine::new(target, MachineType::Furnace));
    let mut belts = std::collections::HashMap::new();
    let mut deltas = Vec::new();
    super::tick_logistics(
        &mut logistics,
        &mut belts,
        &mut machines,
        &std::collections::HashSet::new(),
        &mut deltas,
    );
    let intents = deltas
        .iter()
        .filter(|d| d.delta_type == DeltaType::TransferIntent)
        .count();
    assert_eq!(intents, 1, "one intent for the machine-bound item");
    assert_eq!(
        logistics.get(&source).unwrap().buffer.len(),
        1,
        "the item waits in the buffer until the batch approves"
    );
}
