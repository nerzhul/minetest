// Production recipes aligned with the coal -> rocket progression
// (phase 6 — full rewrite of the 3 initial recipes).
//
// NOTE (deviations from the plan):
// - The plan defined a separate `ExtendedMachineType` but its recipes only
//   used `MachineType` — we extend MachineType directly (additive values,
//   stable FFI ABI).
// - The plan's comments attribute some recipes to specific machines
//   (silicon -> electric furnace, uranium -> enricher, oil -> refinery)
//   while its code used Furnace/Assembler — we follow the COMMENTS
//   (intent): those recipes go to the dedicated machines.
// - Phase 6b: the Recipe format moved to bounded 2 inputs / 2 outputs
//   (purification: 4 raw ore -> concentrate + gangue). Existing 1->1
//   recipes keep an empty second slot — ids 0-35 do not move.
// - The electric furnace duplicates the base smelting at 2x speed
//   (balancing table ratios: "1 electric furnace = 1 ingot / 1.5s").

use super::items::ItemRegistry;
use crate::sim::{MachineType, Recipe, RecipeSlot};

/// Incremental registry construction (avoids two closures mutably borrowing
/// `recipes`/`next_id` at the same time).
struct RecipeBuilder<'a> {
    items: &'a ItemRegistry,
    recipes: Vec<Recipe>,
    next_id: u16,
}

impl<'a> RecipeBuilder<'a> {
    /// Resolve a slot (unknown item -> empty slot).
    fn slot(&self, name: &str, count: u16) -> RecipeSlot {
        let id = self.items.name_to_id(name);
        if id == 0 {
            if count > 0 {
                eprintln!("WARNING: recipe with unknown item: {}", name);
            }
            return RecipeSlot::EMPTY;
        }
        RecipeSlot::new(id, count)
    }

    /// Add a 1->1 recipe (unknown input or output: the recipe is SKIPPED,
    /// not the whole list).
    fn add(
        &mut self,
        input: &str,
        input_count: u16,
        output: &str,
        output_count: u16,
        time_ticks: u32,
        machine: MachineType,
    ) {
        let input_slot = self.slot(input, input_count);
        let output_slot = self.slot(output, output_count);
        if !input_slot.is_used() || !output_slot.is_used() {
            eprintln!("WARNING: recipe with unknown item: {} -> {}", input, output);
            return;
        }
        self.recipes.push(Recipe {
            id: self.next_id,
            inputs: [
                input_slot,
                RecipeSlot::EMPTY,
                RecipeSlot::EMPTY,
                RecipeSlot::EMPTY,
            ],
            outputs: [
                output_slot,
                RecipeSlot::EMPTY,
                RecipeSlot::EMPTY,
                RecipeSlot::EMPTY,
            ],
            time_ticks,
            machine_type: machine,
        });
        self.next_id += 1;
    }

    /// Add a multi-input/multi-output recipe (phase 6b): unused slots are
    /// ("", 0). A recipe with no valid input or no valid output is skipped;
    /// individually unknown slots are emptied.
    fn add_multi(
        &mut self,
        inputs: [(&str, u16); 2],
        outputs: [(&str, u16); 2],
        time_ticks: u32,
        machine: MachineType,
    ) {
        let in0 = self.slot(inputs[0].0, inputs[0].1);
        let in1 = self.slot(inputs[1].0, inputs[1].1);
        let out0 = self.slot(outputs[0].0, outputs[0].1);
        let out1 = self.slot(outputs[1].0, outputs[1].1);
        if !in0.is_used() && !in1.is_used() {
            eprintln!("WARNING: multi-recipe with no valid input");
            return;
        }
        if !out0.is_used() && !out1.is_used() {
            eprintln!("WARNING: multi-recipe with no valid output");
            return;
        }
        self.recipes.push(Recipe {
            id: self.next_id,
            inputs: [in0, in1, RecipeSlot::EMPTY, RecipeSlot::EMPTY],
            outputs: [out0, out1, RecipeSlot::EMPTY, RecipeSlot::EMPTY],
            time_ticks,
            machine_type: machine,
        });
        self.next_id += 1;
    }

    /// Add a 3-input recipe (F11: solar = glass + silver + copper). Unused
    /// slots are ("", 0). Skipped when no valid input or no valid output;
    /// individually unknown slots are emptied.
    fn add_multi3(
        &mut self,
        inputs: [(&str, u16); 3],
        outputs: [(&str, u16); 2],
        time_ticks: u32,
        machine: MachineType,
    ) {
        let in0 = self.slot(inputs[0].0, inputs[0].1);
        let in1 = self.slot(inputs[1].0, inputs[1].1);
        let in2 = self.slot(inputs[2].0, inputs[2].1);
        let out0 = self.slot(outputs[0].0, outputs[0].1);
        let out1 = self.slot(outputs[1].0, outputs[1].1);
        if !in0.is_used() && !in1.is_used() && !in2.is_used() {
            eprintln!("WARNING: multi-recipe with no valid input");
            return;
        }
        if !out0.is_used() && !out1.is_used() {
            eprintln!("WARNING: multi-recipe with no valid output");
            return;
        }
        self.recipes.push(Recipe {
            id: self.next_id,
            inputs: [in0, in1, in2, RecipeSlot::EMPTY],
            outputs: [out0, out1, RecipeSlot::EMPTY, RecipeSlot::EMPTY],
            time_ticks,
            machine_type: machine,
        });
        self.next_id += 1;
    }
}

pub fn load_all_recipes(items: &ItemRegistry) -> Vec<Recipe> {
    let mut b = RecipeBuilder {
        items,
        recipes: Vec::new(),
        next_id: 0,
    };

    // Tier 1: basic metallurgy (coal furnace)

    // Ores -> ingots
    b.add(
        "factuanti:iron_ore",
        1,
        "factuanti:iron_ingot",
        1,
        60,
        MachineType::Furnace,
    );
    b.add(
        "factuanti:copper_ore",
        1,
        "factuanti:copper_ingot",
        1,
        60,
        MachineType::Furnace,
    );
    b.add(
        "factuanti:silver_ore",
        1,
        "factuanti:silver_ingot",
        1,
        80,
        MachineType::Furnace,
    );
    b.add(
        "factuanti:gold_ore",
        1,
        "factuanti:gold_ingot",
        1,
        80,
        MachineType::Furnace,
    );

    // Iron + coal -> steel (F11: coal is a real separate input, not a
    // comment-only intention). 2 inputs -> 1 output.
    b.add_multi(
        [("factuanti:iron_ingot", 2), ("factuanti:coal", 1)],
        [("factuanti:steel_ingot", 1), ("", 0)],
        120,
        MachineType::Furnace,
    );

    // Ingots -> plates
    b.add(
        "factuanti:iron_ingot",
        1,
        "factuanti:iron_plate",
        1,
        40,
        MachineType::Furnace,
    );
    b.add(
        "factuanti:copper_ingot",
        1,
        "factuanti:copper_plate",
        1,
        40,
        MachineType::Furnace,
    );

    // Tier 1: basic assembly
    b.add(
        "factuanti:iron_plate",
        2,
        "factuanti:gear",
        1,
        60,
        MachineType::Assembler,
    );
    b.add(
        "factuanti:copper_plate",
        1,
        "factuanti:wire",
        2,
        30,
        MachineType::Assembler,
    );

    // Tier 1: electric furnace — smelting 2x faster
    // (ratio: "1 electric furnace = 1 ingot / 1.5s" vs 3s on the coal furnace)
    b.add(
        "factuanti:iron_ore",
        1,
        "factuanti:iron_ingot",
        1,
        30,
        MachineType::ElectricFurnace,
    );
    b.add(
        "factuanti:copper_ore",
        1,
        "factuanti:copper_ingot",
        1,
        30,
        MachineType::ElectricFurnace,
    );
    b.add(
        "factuanti:silver_ore",
        1,
        "factuanti:silver_ingot",
        1,
        40,
        MachineType::ElectricFurnace,
    );
    b.add(
        "factuanti:gold_ore",
        1,
        "factuanti:gold_ingot",
        1,
        40,
        MachineType::ElectricFurnace,
    );
    b.add_multi(
        [("factuanti:iron_ingot", 2), ("factuanti:coal", 1)],
        [("factuanti:steel_ingot", 1), ("", 0)],
        60,
        MachineType::ElectricFurnace,
    );
    b.add(
        "factuanti:iron_ingot",
        1,
        "factuanti:iron_plate",
        1,
        20,
        MachineType::ElectricFurnace,
    );
    b.add(
        "factuanti:copper_ingot",
        1,
        "factuanti:copper_plate",
        1,
        20,
        MachineType::ElectricFurnace,
    );

    // Tier 2: limestone -> concrete chain
    // Limestone -> lime (furnace)
    b.add(
        "factuanti:limestone",
        1,
        "factuanti:lime",
        1,
        40,
        MachineType::Furnace,
    );
    // Lime -> cement (the mixer consumes water via fluids — the recipe
    // below represents the "solid" part only)
    b.add(
        "factuanti:lime",
        2,
        "factuanti:cement",
        1,
        60,
        MachineType::Mixer,
    );
    // Concrete, stone aggregate (F11): cement + stone -> concrete. Water is
    // consumed through the fluid network (F21); the recipe represents the
    // solid part only. This REPLACES the old aggregate-less cement->concrete
    // recipe (the guide forbids leaving it as a bypass). The gangue-aggregate
    // variant is registered below; the two are alternatives selected by their
    // actual aggregate input.
    b.add_multi(
        [("factuanti:cement", 1), ("factuanti:stone", 2)],
        [("factuanti:concrete", 2), ("", 0)],
        80,
        MachineType::Mixer,
    );

    // Tier 2: silica -> electronics chain
    // Silica -> glass (furnace)
    b.add(
        "factuanti:silica",
        2,
        "factuanti:glass",
        1,
        60,
        MachineType::Furnace,
    );
    // Silica -> silicon (electric furnace, high temperature)
    b.add(
        "factuanti:silica",
        4,
        "factuanti:silicon",
        1,
        120,
        MachineType::ElectricFurnace,
    );
    // Silicon -> wafer
    b.add(
        "factuanti:silicon",
        1,
        "factuanti:wafer",
        2,
        100,
        MachineType::Assembler,
    );
    // Wafer + copper plate -> circuit board (F11: copper_plate is a real
    // separate input).
    b.add_multi(
        [("factuanti:wafer", 1), ("factuanti:copper_plate", 2)],
        [("factuanti:circuit_board", 1), ("", 0)],
        80,
        MachineType::Assembler,
    );
    // Copper wire -> electric motor
    b.add(
        "factuanti:wire",
        4,
        "factuanti:electric_motor",
        1,
        120,
        MachineType::Assembler,
    );

    // Tier 2: solar panel (F11: glass + silver + copper as real separate
    // inputs — the 3-input recipe via add_multi3, within the 4-slot FFI).
    b.add_multi3(
        [
            ("factuanti:glass", 2),
            ("factuanti:silver_ingot", 1),
            ("factuanti:copper_plate", 2),
        ],
        [("factuanti:solar_panel", 1), ("", 0)],
        200,
        MachineType::Assembler,
    );

    // Tier 3: gold and advanced electronics
    b.add(
        "factuanti:gold_ingot",
        1,
        "factuanti:gold_wire",
        2,
        40,
        MachineType::Assembler,
    );
    // Wafer + circuit board -> processor (F11: circuit_board is a real
    // separate input).
    b.add_multi(
        [("factuanti:wafer", 2), ("factuanti:circuit_board", 1)],
        [("factuanti:processor", 1), ("", 0)],
        150,
        MachineType::Assembler,
    );
    // Processor + gold wire -> advanced circuit (F11: gold_wire is a real
    // separate input).
    b.add_multi(
        [("factuanti:processor", 1), ("factuanti:gold_wire", 2)],
        [("factuanti:advanced_circuit", 1), ("", 0)],
        180,
        MachineType::Assembler,
    );

    // Tier 3: nuclear
    // Uranium ore -> U-235 (enricher)
    b.add(
        "factuanti:uranium_ore",
        10,
        "factuanti:uranium_235",
        1,
        300,
        MachineType::Enricher,
    );
    // U-235 -> fuel rod
    b.add(
        "factuanti:uranium_235",
        1,
        "factuanti:nuclear_fuel",
        1,
        120,
        MachineType::Assembler,
    );

    // Tier 3: oil and rocket fuel (refinery)
    b.add(
        "factuanti:crude_oil_barrel",
        1,
        "factuanti:rocket_fuel_barrel",
        1,
        160,
        MachineType::Refinery,
    );

    // Tier 4: rocket parts (assembly — launch in phase 6c)
    b.add(
        "factuanti:steel_ingot",
        8,
        "factuanti:rocket_structure",
        1,
        300,
        MachineType::Assembler,
    );
    b.add(
        "factuanti:electric_motor",
        4,
        "factuanti:rocket_engine",
        1,
        400,
        MachineType::Assembler,
    );
    b.add(
        "factuanti:steel_ingot",
        4,
        "factuanti:rocket_tank",
        1,
        350,
        MachineType::Assembler,
    );
    b.add(
        "factuanti:processor",
        2,
        "factuanti:rocket_guidance",
        1,
        500,
        MachineType::Assembler,
    );
    b.add(
        "factuanti:iron_plate",
        6,
        "factuanti:rocket_fairing",
        1,
        250,
        MachineType::Assembler,
    );

    // Phase 6b: raw ore purification (purifier_mk1)
    //
    // A batch of 4 raw items -> purified concentrate + crushed gangue.
    // Purity changes the YIELD, not the speed: all four grades last
    // PURIFIER_TIME_TICKS.
    //
    // | grade  | concentrate | gangue |
    // |--------|------------:|-------:|
    // | impure |           1 |      3 |
    // | normal |           2 |      2 |
    // | rich   |           3 |      1 |
    // | pure   |           4 |      0 |
    const PURIFIER_TIME_TICKS: u32 = 60;

    // (resource key, does the raw item name carry "_ore"?, concentrate) —
    // the `*_ore`/`coal`/etc. items are the purified concentrate consumed
    // by the smelting recipes.
    const RESOURCES: [(&str, bool, &str); 8] = [
        ("coal", false, "factuanti:coal"),
        ("iron", true, "factuanti:iron_ore"),
        ("copper", true, "factuanti:copper_ore"),
        ("limestone", false, "factuanti:limestone"),
        ("silica", false, "factuanti:silica"),
        ("silver", true, "factuanti:silver_ore"),
        ("gold", true, "factuanti:gold_ore"),
        ("uranium", true, "factuanti:uranium_ore"),
    ];
    const GRADES: [&str; 4] = ["impure", "normal", "rich", "pure"];

    for &(key, has_ore, concentrate) in RESOURCES.iter() {
        for (grade_idx, grade) in GRADES.iter().enumerate() {
            let concentrate_count = (grade_idx + 1) as u16; // 1..4
            let gangue_count = 4 - concentrate_count; // 3..0

            // Raw item name: factuanti:raw_<resource>[_ore]_<grade>
            let raw_name = if has_ore {
                format!("factuanti:raw_{}_ore_{}", key, grade)
            } else {
                format!("factuanti:raw_{}_{}", key, grade)
            };

            let gangue_slot = if gangue_count > 0 {
                ("factuanti:gangue", gangue_count)
            } else {
                ("", 0)
            };

            b.add_multi(
                [(raw_name.as_str(), 4), ("", 0)],
                [(concentrate, concentrate_count), gangue_slot],
                PURIFIER_TIME_TICKS,
                MachineType::Purifier,
            );
        }
    }

    // Phase 6b: gangue concrete (mixer)
    //
    // Crushed gangue replaces stone as the aggregate:
    // 1 cement + 2 gangue + water -> 2 concrete. Water comes from the fluid
    // network (the recipe represents the solid part only). The old
    // cement->concrete recipe (above) is kept as the alternative.
    b.add_multi(
        [("factuanti:cement", 1), ("factuanti:gangue", 2)],
        [("factuanti:concrete", 2), ("", 0)],
        80,
        MachineType::Mixer,
    );

    // Forest & tools wave: charcoal — the refined wood fuel (furnace).
    // Wood burns at 1 heat (a quarter of purified coal: 4x the items per
    // heat, the same EU per heat); charcoal concentrates it at 2 heat.
    // APPENDED LAST: every machine recipe index above stays put (the e2e
    // scenarios select recipes by their CHG index).
    b.add(
        "factuanti:wood",
        1,
        "factuanti:charcoal",
        1,
        30,
        MachineType::Furnace,
    );

    b.recipes
}
