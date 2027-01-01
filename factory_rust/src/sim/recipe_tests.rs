// F11 wave-1 tests: recipe format, fail-closed content loading, capacity /
// conservation rules and the cycle-commit outcome order (guide 11b §2).

#![allow(dead_code)]

use std::borrow::Cow;

use super::fluid::FluidType;
use super::machine::{
    inputs_satisfied, reserve_outputs, stack_limit, ItemStack, MachineState, MachineType,
};
use super::persistence::operation_results::{
    OP_STATUS_INVALID, OP_STATUS_REFUSED_NO_FLUID, OP_STATUS_REFUSED_NO_INPUT,
    OP_STATUS_REFUSED_NO_POWER, OP_STATUS_REFUSED_OUTPUT_FULL,
};
use super::power::{PowerNodeType, DEFAULT_PRIORITY, GENERATOR_PRODUCTION_EU};
use super::recipe::{FluidRequirement, RecipeSlot};
use super::{BlockPos, FactorySim};

fn bp(x: i16, y: i16, z: i16) -> BlockPos {
    BlockPos { x, y, z }
}

/// Power a machine through the grid (a generator node at its position) —
/// the grid solver owns `has_power`, a manual flag never sticks.
fn power_at(sim: &mut FactorySim, pos: BlockPos) {
    sim.add_power_node(
        pos,
        PowerNodeType::Generator,
        GENERATOR_PRODUCTION_EU,
        0,
        DEFAULT_PRIORITY,
        0,
    );
}

fn sim_with_threads() -> FactorySim {
    FactorySim::new(4)
}

fn item(name: &str) -> u16 {
    let id = crate::content::item_registry().name_to_id(name);
    assert!(id != 0, "item registered: {name}");
    id
}

const IRON_INGOT: u16 = 20;
const COAL: u16 = 2;
const STEEL: u16 = 26;
const GANGUE: u16 = 260;
const LIME: u16 = 30;
const CEMENT: u16 = 31;
const CONCRETE: u16 = 32;
const STONE: u16 = 3;

/// The registered ids the published table must keep (id stability).
const ID_IRON_FURNACE: u16 = 0;
const ID_STEEL_FURNACE: u16 = 4;
const ID_CONCRETE_STONE: u16 = 18;
const ID_CONCRETE_GANGUE: u16 = 60;
const ID_CHARCOAL: u16 = 61;

fn spec(
    inputs: Vec<(&'static str, u16)>,
    outputs: Vec<(&'static str, u16)>,
    fluids: Vec<(&'static str, u32)>,
    time: u32,
    machine: MachineType,
) -> crate::content::recipes::RecipeSpec {
    crate::content::recipes::RecipeSpec {
        inputs: inputs
            .into_iter()
            .map(|(n, c)| (Cow::Borrowed(n), c))
            .collect(),
        outputs: outputs
            .into_iter()
            .map(|(n, c)| (Cow::Borrowed(n), c))
            .collect(),
        fluids: fluids
            .into_iter()
            .map(|(n, a)| (Cow::Borrowed(n), a))
            .collect(),
        time_ticks: time,
        machine,
    }
}

#[test]
fn content_ids_are_stable_and_the_table_is_complete() {
    let sim = sim_with_threads();
    let recipes = sim.recipes();
    // The reference smelting recipe keeps id 0.
    let iron = recipes.get(ID_IRON_FURNACE).expect("id 0");
    assert_eq!(iron.inputs[0].item, item("factuanti:iron_ore"));
    assert_eq!(iron.outputs[0].item, item("factuanti:iron_ingot"));
    // Steel (mk2 furnace) is id 4 with coal as a real separate input.
    let steel = recipes.get(ID_STEEL_FURNACE).expect("id 4");
    assert_eq!(steel.machine_type, MachineType::FurnaceMk2);
    assert_eq!(
        steel.aggregated_inputs(),
        vec![(item("factuanti:iron_ingot"), 2), (COAL, 1)]
    );
    // Both concrete variants keep their published ids and carry the water
    // requirement; charcoal stays the last appended recipe.
    assert!(recipes.get(ID_CONCRETE_STONE).is_some());
    assert!(recipes.get(ID_CONCRETE_GANGUE).is_some());
    assert!(recipes.get(ID_CHARCOAL).is_some());
    assert!(
        recipes.get(62).is_none(),
        "no recipe past the published table"
    );
}

#[test]
fn content_loading_fails_closed() {
    let items = crate::content::item_registry();
    // Unknown item name.
    let bad = crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:not_athing", 1)],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            60,
            MachineType::Furnace,
        )],
    );
    assert!(bad.is_err(), "unknown item must fail the load");
    // Zero counts (input, output, fluid).
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:iron_ore", 0)],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            60,
            MachineType::Furnace,
        )],
    )
    .is_err());
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:iron_ore", 1)],
            vec![("factuanti:iron_ingot", 0)],
            vec![],
            60,
            MachineType::Furnace,
        )],
    )
    .is_err());
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:lime", 2)],
            vec![("factuanti:cement", 1)],
            vec![("water", 0)],
            60,
            MachineType::Mixer,
        )],
    )
    .is_err());
    // Unknown fluid name and invalid machine type.
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:lime", 2)],
            vec![("factuanti:cement", 1)],
            vec![("lightning", 10)],
            60,
            MachineType::Mixer,
        )],
    )
    .is_err());
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:iron_ore", 1)],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            60,
            MachineType::Miner,
        )],
    )
    .is_err());
    // Empty input / output lists and zero cycle time.
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            60,
            MachineType::Furnace
        )],
    )
    .is_err());
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:iron_ore", 1)],
            vec![],
            vec![],
            60,
            MachineType::Furnace
        )],
    )
    .is_err());
    assert!(crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:iron_ore", 1)],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            0,
            MachineType::Furnace,
        )],
    )
    .is_err());
}

#[test]
fn concrete_variants_are_watered_and_mutually_exclusive() {
    let sim = sim_with_threads();
    let recipes = sim.recipes();
    let water = FluidRequirement {
        fluid_type: FluidType::Water,
        amount: 10,
    };
    let stone_variant = recipes.get(ID_CONCRETE_STONE).expect("stone variant");
    let gangue_variant = recipes.get(ID_CONCRETE_GANGUE).expect("gangue variant");
    for recipe in [stone_variant, gangue_variant] {
        assert_eq!(recipe.fluid_requirements, vec![water]);
        assert_eq!(recipe.outputs, vec![RecipeSlot::new(CONCRETE, 2)]);
        assert_eq!(recipe.aggregated_inputs().len(), 2);
    }
    // The aggregates are distinct: one variant takes stone, the other gangue.
    assert!(stone_variant.aggregated_inputs().contains(&(STONE, 2)));
    assert!(gangue_variant.aggregated_inputs().contains(&(GANGUE, 2)));
    assert!(!stone_variant.aggregated_inputs().contains(&(GANGUE, 2)));
    assert!(!gangue_variant.aggregated_inputs().contains(&(STONE, 2)));
    // No aggregate-less or waterless concrete recipe remains as a bypass.
    let concrete_recipes: Vec<_> = recipes
        .all()
        .iter()
        .filter(|r| r.outputs.iter().any(|o| o.item == CONCRETE))
        .collect();
    assert_eq!(
        concrete_recipes.len(),
        2,
        "exactly the two aggregate variants"
    );
}

#[test]
fn wave1_executability_and_payload_bounds() {
    let sim = sim_with_threads();
    let recipes = sim.recipes();
    // Item-only recipes execute; fluid recipes wait for F21 (never waterless).
    assert!(recipes.get(ID_STEEL_FURNACE).unwrap().executable_wave1());
    assert!(!recipes.get(ID_CONCRETE_STONE).unwrap().executable_wave1());
    assert!(!recipes.get(ID_CONCRETE_GANGUE).unwrap().executable_wave1());
    assert!(
        !recipes.get(17).unwrap().executable_wave1(),
        "cement carries water"
    );
    // The temporary 4x4 payload: a 3-input recipe fits; an oversized one is
    // a typed rejection (None), never a truncation.
    let solar = recipes
        .all()
        .iter()
        .find(|r| {
            r.outputs
                .iter()
                .any(|o| o.item == item("factuanti:solar_panel"))
        })
        .expect("solar");
    assert!(solar.payload_inputs().is_some());
    let items = crate::content::item_registry();
    let oversized = crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![
                ("factuanti:iron_ore", 1),
                ("factuanti:copper_ore", 1),
                ("factuanti:silver_ore", 1),
                ("factuanti:gold_ore", 1),
                ("factuanti:uranium_ore", 1),
            ],
            vec![("factuanti:iron_ingot", 1)],
            vec![],
            60,
            MachineType::Furnace,
        )],
    )
    .expect("5 inputs are content-valid")[0]
        .clone();
    assert!(oversized.payload_inputs().is_none());
}

#[test]
fn capacity_aggregates_repeated_ids_and_refuses_without_truncation() {
    let sim = sim_with_threads();
    let recipes = sim.recipes();
    let steel = recipes.get(ID_STEEL_FURNACE).unwrap();
    let empty = [ItemStack::EMPTY; 4];
    // Empty output: the full count fits.
    let post = reserve_outputs(&empty, steel).expect("empty output fits");
    assert_eq!(post[0].item_id, STEEL);
    assert_eq!(post[0].count, 1);
    // A slot at the ceiling: refusal (never truncate, never destroy).
    let full = [ItemStack {
        item_id: STEEL,
        count: stack_limit(STEEL) as u16,
        wear: 0,
    }; 4];
    assert!(reserve_outputs(&full, steel).is_err());
    // The doubled-gangue recipe aggregates 4.
    let items = crate::content::item_registry();
    let doubled = crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:gangue", 4)],
            vec![("factuanti:gangue", 2), ("factuanti:gangue", 2)],
            vec![],
            10,
            MachineType::Furnace,
        )],
    )
    .expect("valid")[0]
        .clone();
    // Count-aware split: the aggregated output spreads across partial stacks
    // (the add_to_slots merge-then-fill rule shared by every inventory path).
    // 4 slots at ceiling-3 offer 12 room: the 4 fits (3 + 1), nothing lost.
    let nearly = [ItemStack {
        item_id: GANGUE,
        count: (stack_limit(GANGUE) - 3) as u16,
        wear: 0,
    }; 4];
    let post = reserve_outputs(&nearly, &doubled).expect("split across partial stacks fits");
    let gangue_total: u32 = post
        .iter()
        .filter(|s| s.item_id == GANGUE)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(
        gangue_total,
        4 * (stack_limit(GANGUE) - 3) + 4,
        "conservation: nothing truncated nor destroyed"
    );
    assert!(
        post.iter().all(|s| s.count as u32 <= stack_limit(GANGUE)),
        "registry ceilings respected"
    );
    // Refusal when the TOTAL room is insufficient (never truncate).
    let mut no_room = [ItemStack {
        item_id: GANGUE,
        count: stack_limit(GANGUE) as u16,
        wear: 0,
    }; 4];
    no_room[3] = ItemStack {
        item_id: GANGUE,
        count: (stack_limit(GANGUE) - 2) as u16,
        wear: 0,
    };
    assert!(
        reserve_outputs(&no_room, &doubled).is_err(),
        "total room 2 < 4: refuse, never truncate"
    );
    // Repeated output ids aggregate into ONE demand (3 gangue from the
    // purifier recipe): an empty slot takes the whole count at once.
    let purifier = recipes.get(36).expect("purifier impure");
    let post = reserve_outputs(&empty, purifier).expect("aggregated gangue fits");
    let gangue_total: u32 = post
        .iter()
        .filter(|s| s.item_id == GANGUE)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(gangue_total, 3);
    // Repeated outputs in a synthetic recipe aggregate the same way.
    let post = reserve_outputs(&empty, &doubled).expect("aggregated 4 fits");
    let gangue_total: u32 = post
        .iter()
        .filter(|s| s.item_id == GANGUE)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(gangue_total, 4);
    assert!(
        post.iter().filter(|s| s.item_id == GANGUE).count() <= 1,
        "aggregated demand lands in one stack"
    );
}

#[test]
fn input_checks_aggregate_repeated_ids() {
    let items = crate::content::item_registry();
    let lime = item("factuanti:lime");
    let recipe = crate::content::recipes::build_specs_for_test(
        items,
        &[spec(
            vec![("factuanti:lime", 1), ("factuanti:lime", 1)],
            vec![("factuanti:cement", 1)],
            vec![],
            10,
            MachineType::Mixer,
        )],
    )
    .expect("valid")[0]
        .clone();
    assert_eq!(recipe.aggregated_inputs(), vec![(lime, 2)]);
    // Two separate slots with one unit each satisfy the aggregated demand.
    let split = [
        ItemStack {
            item_id: lime,
            count: 1,
            wear: 0,
        },
        ItemStack {
            item_id: lime,
            count: 1,
            wear: 0,
        },
        ItemStack::EMPTY,
        ItemStack::EMPTY,
    ];
    assert!(inputs_satisfied(&split, &recipe));
    // One unit in a single slot does not.
    let short = [
        ItemStack {
            item_id: lime,
            count: 1,
            wear: 0,
        },
        ItemStack::EMPTY,
        ItemStack::EMPTY,
        ItemStack::EMPTY,
    ];
    assert!(!inputs_satisfied(&short, &recipe));
}

#[test]
fn outcome_order_no_input_beats_power_and_holds_reset_progress() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::FurnaceMk2);
    sim.set_machine_recipe(p, ID_STEEL_FURNACE);
    // No inputs AND no power: NoInput wins and resets progress to 0.
    let m = sim.machines.get_mut(&p).unwrap();
    m.progress = 30;
    sim.tick_blocking();
    let m = sim.get_machine(p).unwrap();
    assert_eq!(m.state, MachineState::NoInput);
    assert_eq!(m.progress, 0, "NoInput resets progress to 0");
    // Missing inputs again after a powered tick: still NoInput, progress 0.
    power_at(&mut sim, p);
    let m = sim.machines.get_mut(&p).unwrap();
    m.progress = 10;
    sim.tick_blocking();
    let m = sim.get_machine(p).unwrap();
    assert_eq!(m.state, MachineState::NoInput);
    assert_eq!(m.progress, 0);
}

#[test]
fn outcome_order_no_power_holds_progress() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Furnace);
    sim.set_machine_recipe(p, ID_IRON_FURNACE);
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: item("factuanti:iron_ore"),
            count: 4,
            wear: 0
        },
        0
    ));
    power_at(&mut sim, p);
    sim.tick_blocking();
    let m = sim.get_machine(p).unwrap();
    assert_eq!(m.progress, 1);
    // Power lost between ticks: the cycle holds its progress (NoPower).
    sim.remove_power_node(p);
    sim.tick_blocking();
    let m = sim.get_machine(p).unwrap();
    assert_eq!(m.state, MachineState::NoPower);
    assert_eq!(m.progress, 1, "NoPower holds the current progress");
    // The dry-run at commit refuses NoPower too.
    let dry = sim.dry_run_cycle(p);
    assert_eq!(dry.status, OP_STATUS_REFUSED_NO_POWER);
    assert!(dry.poststate.is_none());
}

#[test]
fn ready_holds_no_fluid_and_output_full_at_time_ticks() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    // Fluid hold: the watered concrete recipe holds at its cycle length in
    // the same NoInput state (the reason lives in the cycle-decision status).
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::Mixer);
    sim.set_machine_recipe(p, ID_CONCRETE_STONE);
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: CEMENT,
            count: 1,
            wear: 0
        },
        0
    ));
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: STONE,
            count: 2,
            wear: 0
        },
        1
    ));
    power_at(&mut sim, p);
    for _ in 0..80 {
        sim.tick_blocking();
    }
    let m = sim.get_machine(p).unwrap();
    assert_eq!(m.state, MachineState::NoInput);
    assert_eq!(
        m.progress, 80,
        "the fluid hold keeps progress at time_ticks"
    );
    assert!(!m.cycle_pending);
    let dry = sim.dry_run_cycle(p);
    assert_eq!(dry.status, OP_STATUS_REFUSED_NO_FLUID);
    // OutputFull: the furnace holds at its cycle length with full outputs.
    let q = bp(4, 0, 0);
    sim.add_machine(q, MachineType::Furnace);
    sim.set_machine_recipe(q, ID_IRON_FURNACE);
    assert!(sim.machine_put_input(
        q,
        ItemStack {
            item_id: item("factuanti:iron_ore"),
            count: 4,
            wear: 0
        },
        0
    ));
    let limit = stack_limit(item("factuanti:iron_ingot"));
    for slot in 0..4 {
        sim.debug_set_output_slot(
            q,
            slot,
            ItemStack {
                item_id: item("factuanti:iron_ingot"),
                count: limit as u16,
                wear: 0,
            },
        );
    }
    power_at(&mut sim, q);
    for _ in 0..60 {
        sim.tick_blocking();
    }
    let m = sim.get_machine(q).unwrap();
    assert_eq!(m.state, MachineState::OutputFull);
    assert_eq!(m.progress, 60, "OutputFull holds exactly at time_ticks");
    assert!(!m.cycle_pending);
    let dry = sim.dry_run_cycle(q);
    assert_eq!(dry.status, OP_STATUS_REFUSED_OUTPUT_FULL);
}

#[test]
fn applied_cycle_conserves_items_exactly_once() {
    let mut sim = sim_with_threads();
    sim.unlock_all_progression();
    let p = bp(0, 0, 0);
    sim.add_machine(p, MachineType::FurnaceMk2);
    sim.set_machine_recipe(p, ID_STEEL_FURNACE);
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: IRON_INGOT,
            count: 2,
            wear: 0
        },
        0
    ));
    assert!(sim.machine_put_input(
        p,
        ItemStack {
            item_id: COAL,
            count: 1,
            wear: 0
        },
        1
    ));
    power_at(&mut sim, p);
    // The synchronous path applies the validated poststate at the commit.
    for _ in 0..120 {
        sim.tick_blocking();
    }
    let m = sim.get_machine(p).unwrap();
    let iron: u32 = m
        .input
        .iter()
        .filter(|s| s.item_id == IRON_INGOT)
        .map(|s| s.count as u32)
        .sum();
    let coal: u32 = m
        .input
        .iter()
        .filter(|s| s.item_id == COAL)
        .map(|s| s.count as u32)
        .sum();
    let steel: u32 = m
        .output
        .iter()
        .filter(|s| s.item_id == STEEL)
        .map(|s| s.count as u32)
        .sum();
    assert_eq!(iron, 0, "inputs consumed exactly once");
    assert_eq!(coal, 0, "inputs consumed exactly once");
    assert_eq!(steel, 1, "outputs produced exactly once");
    // The dry-run on an empty machine refuses NoInput (nothing fabricated).
    let q = bp(8, 0, 0);
    sim.add_machine(q, MachineType::FurnaceMk2);
    sim.set_machine_recipe(q, ID_STEEL_FURNACE);
    let dry = sim.dry_run_cycle(q);
    assert_eq!(dry.status, OP_STATUS_REFUSED_NO_INPUT);
    assert!(dry.poststate.is_none());
    // A miner position is not a recipe operation: invalid, never a silent skip.
    let miner = bp(12, 0, 0);
    sim.add_machine(miner, MachineType::Miner);
    assert_eq!(sim.dry_run_cycle(miner).status, OP_STATUS_INVALID);
}
