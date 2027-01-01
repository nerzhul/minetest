// Processing recipes (F11 wave 1).
//
// The recipe shape is the F11 wave-1 format: vector item inputs/outputs with
// a stable `u16` id (never derived from the Vec position), a fixed
// `FluidRequirement` list and a positive cycle time. Content loading fails
// closed (see `content/recipes.rs`): unknown names, zero counts, duplicate
// ids and invalid machine/type combinations are explicit load errors — there
// is no empty-slot fallback, no unknown-id stack limit and no clamping
// anywhere in this module.
//
// Wave-1 executability: item-only recipes execute; a recipe with a nonempty
// `fluid_requirements` list is content-valid but NOT executable until F21's
// wave-3 fluid slice (never a waterless fallback).
//
// The native machine/chest lists are engine storage; the drained batch
// revalidates every cycle against the ACTUAL native lists (aggregating
// repeated item ids and simulating all outputs together). The 4-input /
// 4-output `CyclePayload` FFI boundary is a temporary adapter payload: a
// recipe with more entries than the payload can represent is rejected with a
// typed error, never truncated (see `Recipe::payload_inputs`/`payload_outputs`).

use std::collections::HashMap;

use super::fluid::FluidType;
use super::machine::MachineType;

/// A recipe input or output slot (item id + amount).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeSlot {
    /// Item id (0 = unused slot; never produced by content loading).
    pub item: u16,
    /// Amount (> 0 when the slot is used).
    pub count: u16,
}

impl RecipeSlot {
    pub fn new(item: u16, count: u16) -> Self {
        RecipeSlot { item, count }
    }

    pub fn is_used(&self) -> bool {
        self.item != 0 && self.count > 0
    }
}

/// One typed fluid requirement of a recipe (F11 fixed format).
///
/// `fluid_type` is never `None` inside a requirement (validated at load);
/// `amount` is F21 discrete fluid units and must be positive. Fluids are
/// never inserted into `inputs`/`outputs` and item stacks never represent
/// water, steam, crude oil or fuel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidRequirement {
    pub fluid_type: FluidType,
    pub amount: u32,
}

/// A machine recipe (F11 wave-1 vector format).
#[derive(Clone, Debug)]
pub struct Recipe {
    /// Stable recipe id — never derived from the registry Vec position.
    pub id: u16,
    /// Item inputs consumed per cycle (vector; no semantic slot limit).
    pub inputs: Vec<RecipeSlot>,
    /// Item outputs produced per cycle (vector; no semantic slot limit).
    pub outputs: Vec<RecipeSlot>,
    /// Typed fluid requirements (empty for wave-1 executable recipes).
    pub fluid_requirements: Vec<FluidRequirement>,
    /// Cycle duration in ticks (> 0; 20 TPS = 50ms per tick).
    pub time_ticks: u32,
    /// Required machine type.
    pub machine_type: MachineType,
    /// Per-id input aggregate, precomputed at construction (the capacity and
    /// conservation rules run on these every tick — never re-aggregate).
    aggregated_inputs: Vec<(u16, u32)>,
    /// Per-id output aggregate, precomputed at construction.
    aggregated_outputs: Vec<(u16, u32)>,
}

/// The temporary bounded adapter payload limit (4 item inputs / 4 outputs).
pub const PAYLOAD_SLOTS: usize = 4;

/// A content-load failure (fail-closed: the load never degrades).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeLoadError {
    pub message: String,
}

impl Recipe {
    /// Construct a recipe with its per-id aggregates precomputed from the
    /// slots (the single construction path — aggregates can never drift
    /// from the slot lists).
    pub fn new(
        id: u16,
        inputs: Vec<RecipeSlot>,
        outputs: Vec<RecipeSlot>,
        fluid_requirements: Vec<FluidRequirement>,
        time_ticks: u32,
        machine_type: MachineType,
    ) -> Self {
        let aggregated_inputs = aggregate_slots(&inputs);
        let aggregated_outputs = aggregate_slots(&outputs);
        Self {
            id,
            inputs,
            outputs,
            fluid_requirements,
            time_ticks,
            machine_type,
            aggregated_inputs,
            aggregated_outputs,
        }
    }

    /// Wave-1 executability: item-only recipes execute; fluid recipes wait
    /// for F21 (wave 3) and never run waterless.
    pub fn executable_wave1(&self) -> bool {
        self.fluid_requirements.is_empty()
    }

    /// Aggregate the item inputs per id (repeated ids combine): the capacity
    /// and conservation rule works on aggregated demands, never on positional
    /// slots. Precomputed at construction — no per-call allocation.
    pub fn aggregated_inputs(&self) -> &[(u16, u32)] {
        &self.aggregated_inputs
    }

    /// Aggregate the item outputs per id, mirroring aggregated_inputs.
    pub fn aggregated_outputs(&self) -> &[(u16, u32)] {
        &self.aggregated_outputs
    }

    /// The bounded 4-entry payload view of the inputs (None = the recipe
    /// exceeds the temporary payload: a typed rejection, never a truncation).
    pub fn payload_inputs(&self) -> Option<[(u16, u16); PAYLOAD_SLOTS]> {
        payload_view(&self.inputs)
    }

    /// The bounded 4-entry payload view of the outputs (None = oversized).
    pub fn payload_outputs(&self) -> Option<[(u16, u16); PAYLOAD_SLOTS]> {
        payload_view(&self.outputs)
    }
}

fn aggregate_slots(slots: &[RecipeSlot]) -> Vec<(u16, u32)> {
    let mut out: Vec<(u16, u32)> = Vec::new();
    for slot in slots.iter().filter(|s| s.is_used()) {
        match out.iter_mut().find(|(id, _)| *id == slot.item) {
            Some(entry) => entry.1 += slot.count as u32,
            None => out.push((slot.item, slot.count as u32)),
        }
    }
    out
}

fn payload_view(slots: &[RecipeSlot]) -> Option<[(u16, u16); PAYLOAD_SLOTS]> {
    let used: Vec<(u16, u16)> = slots
        .iter()
        .filter(|s| s.is_used())
        .map(|s| (s.item, s.count))
        .collect();
    if used.len() > PAYLOAD_SLOTS {
        return None;
    }
    let mut view = [(0u16, 0u16); PAYLOAD_SLOTS];
    for (i, entry) in used.into_iter().enumerate() {
        view[i] = entry;
    }
    Some(view)
}

/// Registry of all recipes (stable ids, fail-closed at construction).
#[derive(Clone)]
pub struct RecipeRegistry {
    /// The recipes in registration order (the published id order).
    recipes: Vec<Recipe>,
    by_id: HashMap<u16, usize>,
    /// Purifier auto-detection index: input item -> recipe id, for the
    /// single-input purification recipes (first registered wins, mirroring
    /// the linear scan this index replaces).
    purifier_by_input: HashMap<u16, u16>,
}

impl RecipeRegistry {
    /// Fail-closed construction: a content-load or validation error panics
    /// with the explicit reason (the server refuses to start on broken
    /// content instead of running a degraded registry).
    pub fn new() -> Self {
        Self::try_new()
            .unwrap_or_else(|e| panic!("factuanti recipe content failed closed: {}", e.message))
    }

    /// The validating construction: `Err` carries the explicit load error.
    pub fn try_new() -> Result<Self, RecipeLoadError> {
        let recipes = crate::content::recipes::load_all_recipes(crate::content::item_registry())?;
        let mut by_id = HashMap::new();
        for (index, recipe) in recipes.iter().enumerate() {
            if by_id.contains_key(&recipe.id) {
                return Err(RecipeLoadError {
                    message: format!("duplicate recipe id {}", recipe.id),
                });
            }
            by_id.insert(recipe.id, index);
        }
        let mut purifier_by_input = HashMap::new();
        for recipe in &recipes {
            if recipe.machine_type == MachineType::Purifier
                && recipe.inputs.len() == 1
                && recipe.inputs[0].is_used()
            {
                purifier_by_input
                    .entry(recipe.inputs[0].item)
                    .or_insert(recipe.id);
            }
        }
        Ok(Self {
            recipes,
            by_id,
            purifier_by_input,
        })
    }

    pub fn get(&self, id: u16) -> Option<&Recipe> {
        self.by_id.get(&id).map(|&i| &self.recipes[i])
    }

    /// The purifier recipe auto-detected for a raw input item (single-input
    /// purification recipes only). `None` for items the purifier does not
    /// refine — the machine blocks instead of guessing.
    pub fn purifier_recipe_for(&self, item: u16) -> Option<&Recipe> {
        self.purifier_by_input
            .get(&item)
            .and_then(|&id| self.get(id))
    }

    /// The recipes in registration order (ids ascending by construction).
    pub fn all(&self) -> &[Recipe] {
        &self.recipes
    }
}

impl Default for RecipeRegistry {
    fn default() -> Self {
        Self::new()
    }
}
