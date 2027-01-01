// Production recipes aligned with the coal -> rocket progression
// (phase 6 content + F11 wave-1 format).
//
// F11 wave 1: the recipe shape is the vector format of `sim::recipe`
// (vector inputs/outputs + the fixed `FluidRequirement` list + a stable id)
// and content loading FAILS CLOSED: an unknown item name, a zero count, an
// unknown fluid name, a zero fluid amount, a zero cycle time or an invalid
// machine type is an explicit load error — the builder never empties a slot,
// skips a recipe or fabricates a stack limit.
//
// The registration ORDER is the published id order: existing ids stay
// stable (the e2e scenarios and the guide select recipes by id); new recipes
// would append new ids. The 16-chain production table of guide 11b §2 is
// installed exactly (steel takes coal as a real separate input, cement and
// both concrete variants carry the Water 10 fluid requirement, solar takes
// glass + silver + copper, circuit board takes wafer + copper plate,
// processor takes wafer + circuit board, advanced circuit takes processor +
// gold wire). Fluid recipes are content-valid but NOT executable until F21
// (wave 3): `fluid_requirements` nonempty => never a waterless fallback.

use std::borrow::Cow;

use super::items::ItemRegistry;
use crate::sim::fluid::FluidType;
use crate::sim::MachineType;
use crate::sim::{FluidRequirement, Recipe, RecipeLoadError, RecipeSlot};

/// One content recipe declaration (names resolve through the F03 unified
/// registry; ids are assigned sequentially in registration order).
pub(crate) struct RecipeSpec {
    pub(crate) inputs: Vec<(Cow<'static, str>, u16)>,
    pub(crate) outputs: Vec<(Cow<'static, str>, u16)>,
    pub(crate) fluids: Vec<(Cow<'static, str>, u32)>,
    pub(crate) time_ticks: u32,
    pub(crate) machine: MachineType,
}

impl RecipeSpec {
    fn item(
        inputs: Vec<(Cow<'static, str>, u16)>,
        outputs: Vec<(Cow<'static, str>, u16)>,
        time_ticks: u32,
        machine: MachineType,
    ) -> Self {
        Self {
            inputs,
            outputs,
            fluids: Vec::new(),
            time_ticks,
            machine,
        }
    }

    fn with_fluids(mut self, fluids: Vec<(Cow<'static, str>, u32)>) -> Self {
        self.fluids = fluids;
        self
    }
}

/// Resolve an item name through the F03 unified registry (fail closed).
fn resolve_item(items: &ItemRegistry, name: &str) -> Result<u16, RecipeLoadError> {
    let id = items.name_to_id(name);
    if id == 0 {
        return Err(RecipeLoadError {
            message: format!("unknown recipe item: {name}"),
        });
    }
    Ok(id)
}

/// Resolve a fluid requirement name (fail closed; `None` is never valid).
fn resolve_fluid(name: &str) -> Result<FluidType, RecipeLoadError> {
    match name {
        "water" => Ok(FluidType::Water),
        "steam" => Ok(FluidType::Steam),
        _ => Err(RecipeLoadError {
            message: format!("unknown recipe fluid: {name}"),
        }),
    }
}

/// A machine type that can run a recipe (the deposit/power machines cannot).
fn is_recipe_machine(machine: MachineType) -> bool {
    matches!(
        machine,
        MachineType::Furnace
            | MachineType::FurnaceMk2
            | MachineType::ElectricFurnace
            | MachineType::Assembler
            | MachineType::Mixer
            | MachineType::Refinery
            | MachineType::Enricher
            | MachineType::Purifier
    )
}

/// Validate + convert one spec (fail closed on every field).
fn build_spec(items: &ItemRegistry, id: u16, spec: &RecipeSpec) -> Result<Recipe, RecipeLoadError> {
    if spec.inputs.is_empty() {
        return Err(RecipeLoadError {
            message: format!("recipe {id}: no inputs"),
        });
    }
    if spec.outputs.is_empty() {
        return Err(RecipeLoadError {
            message: format!("recipe {id}: no outputs"),
        });
    }
    if spec.time_ticks == 0 {
        return Err(RecipeLoadError {
            message: format!("recipe {id}: zero cycle time"),
        });
    }
    if !is_recipe_machine(spec.machine) {
        return Err(RecipeLoadError {
            message: format!("recipe {id}: invalid machine type"),
        });
    }
    let mut inputs = Vec::with_capacity(spec.inputs.len());
    for (name, count) in spec.inputs.iter() {
        if *count == 0 {
            return Err(RecipeLoadError {
                message: format!("recipe {id}: zero input count for {name}"),
            });
        }
        inputs.push(RecipeSlot::new(resolve_item(items, name)?, *count));
    }
    let mut outputs = Vec::with_capacity(spec.outputs.len());
    for (name, count) in spec.outputs.iter() {
        if *count == 0 {
            return Err(RecipeLoadError {
                message: format!("recipe {id}: zero output count for {name}"),
            });
        }
        outputs.push(RecipeSlot::new(resolve_item(items, name)?, *count));
    }
    let mut fluids = Vec::with_capacity(spec.fluids.len());
    for (name, amount) in spec.fluids.iter() {
        if *amount == 0 {
            return Err(RecipeLoadError {
                message: format!("recipe {id}: zero fluid amount for {name}"),
            });
        }
        fluids.push(FluidRequirement {
            fluid_type: resolve_fluid(name)?,
            amount: *amount,
        });
    }
    Ok(Recipe::new(
        id,
        inputs,
        outputs,
        fluids,
        spec.time_ticks,
        spec.machine,
    ))
}

/// The full recipe table in registration order (the published id order).
#[allow(clippy::vec_init_then_push)]
fn recipe_specs() -> Vec<RecipeSpec> {
    let mut specs = Vec::new();

    // Tier 1: basic metallurgy (coal furnace) — ores -> ingots.
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_ore".into(), 1)],
        vec![("factuanti:iron_ingot".into(), 1)],
        60,
        MachineType::Furnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:copper_ore".into(), 1)],
        vec![("factuanti:copper_ingot".into(), 1)],
        60,
        MachineType::Furnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:silver_ore".into(), 1)],
        vec![("factuanti:silver_ingot".into(), 1)],
        80,
        MachineType::Furnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:gold_ore".into(), 1)],
        vec![("factuanti:gold_ingot".into(), 1)],
        80,
        MachineType::Furnace,
    ));

    // Iron + coal -> steel (F11: coal is a real separate input). Runs on the
    // mk2 furnace: the mk1 is a 1x1 machine and cannot hold two inputs.
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:iron_ingot".into(), 2),
            ("factuanti:coal".into(), 1),
        ],
        vec![("factuanti:steel_ingot".into(), 1)],
        120,
        MachineType::FurnaceMk2,
    ));

    // Ingots -> plates.
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_ingot".into(), 1)],
        vec![("factuanti:iron_plate".into(), 1)],
        40,
        MachineType::Furnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:copper_ingot".into(), 1)],
        vec![("factuanti:copper_plate".into(), 1)],
        40,
        MachineType::Furnace,
    ));

    // Tier 1: basic assembly.
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_plate".into(), 2)],
        vec![("factuanti:gear".into(), 1)],
        60,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:copper_plate".into(), 1)],
        vec![("factuanti:wire".into(), 2)],
        30,
        MachineType::Assembler,
    ));

    // Tier 1: electric furnace — smelting 2x faster.
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_ore".into(), 1)],
        vec![("factuanti:iron_ingot".into(), 1)],
        30,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:copper_ore".into(), 1)],
        vec![("factuanti:copper_ingot".into(), 1)],
        30,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:silver_ore".into(), 1)],
        vec![("factuanti:silver_ingot".into(), 1)],
        40,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:gold_ore".into(), 1)],
        vec![("factuanti:gold_ingot".into(), 1)],
        40,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:iron_ingot".into(), 2),
            ("factuanti:coal".into(), 1),
        ],
        vec![("factuanti:steel_ingot".into(), 1)],
        60,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_ingot".into(), 1)],
        vec![("factuanti:iron_plate".into(), 1)],
        20,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:copper_ingot".into(), 1)],
        vec![("factuanti:copper_plate".into(), 1)],
        20,
        MachineType::ElectricFurnace,
    ));

    // Tier 2: limestone -> concrete chain (11b §2 table).
    specs.push(RecipeSpec::item(
        vec![("factuanti:limestone".into(), 1)],
        vec![("factuanti:lime".into(), 1)],
        40,
        MachineType::Furnace,
    ));
    // Lime -> cement (the mixer consumes water through the fluid network —
    // F21 wave 3; content-valid, never executable waterless in wave 1).
    specs.push(
        RecipeSpec::item(
            vec![("factuanti:lime".into(), 2)],
            vec![("factuanti:cement".into(), 1)],
            60,
            MachineType::Mixer,
        )
        .with_fluids(vec![("water".into(), 10)]),
    );
    // Concrete, stone aggregate: cement + unified stone -> concrete. This
    // REPLACES the old aggregate-less cement->concrete recipe (the guide
    // forbids leaving it as a bypass); the gangue variant is registered
    // below — the two are alternatives selected by their actual aggregate.
    specs.push(
        RecipeSpec::item(
            vec![
                ("factuanti:cement".into(), 1),
                ("factuanti:stone".into(), 2),
            ],
            vec![("factuanti:concrete".into(), 2)],
            80,
            MachineType::Mixer,
        )
        .with_fluids(vec![("water".into(), 10)]),
    );

    // Tier 2: silica -> electronics chain.
    specs.push(RecipeSpec::item(
        vec![("factuanti:silica".into(), 2)],
        vec![("factuanti:glass".into(), 1)],
        60,
        MachineType::Furnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:silica".into(), 4)],
        vec![("factuanti:silicon".into(), 1)],
        120,
        MachineType::ElectricFurnace,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:silicon".into(), 1)],
        vec![("factuanti:wafer".into(), 2)],
        100,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:wafer".into(), 1),
            ("factuanti:copper_plate".into(), 2),
        ],
        vec![("factuanti:circuit_board".into(), 1)],
        80,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:wire".into(), 4)],
        vec![("factuanti:electric_motor".into(), 1)],
        120,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:glass".into(), 2),
            ("factuanti:silver_ingot".into(), 1),
            ("factuanti:copper_plate".into(), 2),
        ],
        vec![("factuanti:solar_panel".into(), 1)],
        200,
        MachineType::Assembler,
    ));

    // Tier 3: gold and advanced electronics.
    specs.push(RecipeSpec::item(
        vec![("factuanti:gold_ingot".into(), 1)],
        vec![("factuanti:gold_wire".into(), 2)],
        40,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:wafer".into(), 2),
            ("factuanti:circuit_board".into(), 1),
        ],
        vec![("factuanti:processor".into(), 1)],
        150,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![
            ("factuanti:processor".into(), 1),
            ("factuanti:gold_wire".into(), 2),
        ],
        vec![("factuanti:advanced_circuit".into(), 1)],
        180,
        MachineType::Assembler,
    ));

    // Tier 3: nuclear.
    specs.push(RecipeSpec::item(
        vec![("factuanti:uranium_ore".into(), 10)],
        vec![("factuanti:uranium_235".into(), 1)],
        300,
        MachineType::Enricher,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:uranium_235".into(), 1)],
        vec![("factuanti:nuclear_fuel".into(), 1)],
        120,
        MachineType::Assembler,
    ));

    // Tier 3: oil and rocket fuel (refinery).
    specs.push(RecipeSpec::item(
        vec![("factuanti:crude_oil_barrel".into(), 1)],
        vec![("factuanti:rocket_fuel_barrel".into(), 1)],
        160,
        MachineType::Refinery,
    ));

    // Tier 4: rocket parts.
    specs.push(RecipeSpec::item(
        vec![("factuanti:steel_ingot".into(), 8)],
        vec![("factuanti:rocket_structure".into(), 1)],
        300,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:electric_motor".into(), 4)],
        vec![("factuanti:rocket_engine".into(), 1)],
        400,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:steel_ingot".into(), 4)],
        vec![("factuanti:rocket_tank".into(), 1)],
        350,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:processor".into(), 2)],
        vec![("factuanti:rocket_guidance".into(), 1)],
        500,
        MachineType::Assembler,
    ));
    specs.push(RecipeSpec::item(
        vec![("factuanti:iron_plate".into(), 6)],
        vec![("factuanti:rocket_fairing".into(), 1)],
        250,
        MachineType::Assembler,
    ));

    // Phase 6b: raw ore purification (purifier_mk1) — a batch of 4 raw items
    // -> purified concentrate + crushed gangue; purity changes the yield, not
    // the speed.
    const PURIFIER_TIME_TICKS: u32 = 60;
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
            // Pure-grade ore is never produced: a 100 % deposit yields its
            // concentrate directly when mined (content/ores.rs raw_item_name),
            // so raw pure ore never reaches the purifier.
            if *grade == "pure" {
                continue;
            }
            let concentrate_count = (grade_idx + 1) as u16; // 1..4
            let gangue_count = 4 - concentrate_count; // 3..0
            let raw_name: String = if has_ore {
                format!("factuanti:raw_{}_ore_{}", key, grade)
            } else {
                format!("factuanti:raw_{}_{}", key, grade)
            };
            // The names are generated: the spec stores owned strings resolved
            // below (the table itself is static content).
            let inputs: Vec<(Cow<'static, str>, u16)> = vec![(raw_name.into(), 4)];
            let mut outputs: Vec<(Cow<'static, str>, u16)> =
                vec![(concentrate.to_string().into(), concentrate_count)];
            if gangue_count > 0 {
                outputs.push(("factuanti:gangue".into(), gangue_count));
            }
            specs.push(RecipeSpec {
                inputs,
                outputs,
                fluids: Vec::new(),
                time_ticks: PURIFIER_TIME_TICKS,
                machine: MachineType::Purifier,
            });
        }
    }

    // Phase 6b: gangue concrete (mixer) — crushed gangue replaces stone as
    // the aggregate (the alternative to the stone-aggregate variant above).
    specs.push(
        RecipeSpec::item(
            vec![
                ("factuanti:cement".into(), 1),
                ("factuanti:gangue".into(), 2),
            ],
            vec![("factuanti:concrete".into(), 2)],
            80,
            MachineType::Mixer,
        )
        .with_fluids(vec![("water".into(), 10)]),
    );

    // Forest & tools wave: charcoal — the refined wood fuel (furnace).
    specs.push(RecipeSpec::item(
        vec![("factuanti:wood".into(), 1)],
        vec![("factuanti:charcoal".into(), 1)],
        30,
        MachineType::Furnace,
    ));

    specs
}

/// Build + validate the full recipe table (fail closed).
pub fn load_all_recipes(items: &ItemRegistry) -> Result<Vec<Recipe>, RecipeLoadError> {
    let specs = recipe_specs();
    let mut recipes = Vec::with_capacity(specs.len());
    for (index, spec) in specs.iter().enumerate() {
        let id = u16::try_from(index).map_err(|_| RecipeLoadError {
            message: "recipe table exceeds the u16 id space".to_string(),
        })?;
        recipes.push(build_spec(items, id, spec)?);
    }
    Ok(recipes)
}

/// Test hook: build a recipe list from explicit specs (fail-closed cases).
#[cfg(test)]
pub fn build_specs_for_test(
    items: &ItemRegistry,
    specs: &[RecipeSpec],
) -> Result<Vec<Recipe>, RecipeLoadError> {
    let mut recipes = Vec::with_capacity(specs.len());
    for (index, spec) in specs.iter().enumerate() {
        recipes.push(build_spec(items, index as u16, spec)?);
    }
    Ok(recipes)
}
