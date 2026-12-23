// Processing recipes.

use super::machine::MachineType;

/// A recipe input or output slot (bounded: item 0 = unused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeSlot {
    /// Item id (0 = unused slot).
    pub item: u16,
    /// Amount (0 when item == 0).
    pub count: u16,
}

impl RecipeSlot {
    pub const EMPTY: RecipeSlot = RecipeSlot { item: 0, count: 0 };

    pub fn new(item: u16, count: u16) -> Self {
        RecipeSlot { item, count }
    }

    pub fn is_used(&self) -> bool {
        self.item != 0 && self.count > 0
    }
}

/// A machine recipe.
///
/// Bounded 4-input / 4-output lists. Phase 6b extended the original 1->1
/// format to 2/2 (purification: 4 raw ore -> concentrate + gangue in one
/// cycle); F11 expanded it to 4/4 so multi-input chains (solar: glass +
/// silver + copper) fit within the fixed CyclePayload FFI boundary. Recipes
/// with fewer slots leave the trailing slots empty (item 0 = absent).
#[derive(Clone, Debug)]
pub struct Recipe {
    pub id: u16,
    /// Inputs consumed per cycle (up to 4, item 0 = absent). Expanded from
    /// 2 to 4 (F11: solar needs glass + silver + copper) to match the
    /// 4-input/4-output CyclePayload FFI boundary.
    pub inputs: [RecipeSlot; 4],
    /// Outputs produced per cycle (up to 4, item 0 = absent).
    pub outputs: [RecipeSlot; 4],
    /// Cycle duration in ticks (20 TPS = 50ms per tick).
    pub time_ticks: u32,
    /// Required machine type.
    pub machine_type: MachineType,
}

/// Registry of all recipes.
#[derive(Clone)]
pub struct RecipeRegistry {
    recipes: Vec<Recipe>,
}

impl RecipeRegistry {
    pub fn new() -> Self {
        // Phase 6: full registry (content/recipes.rs), aligned with the
        // coal -> rocket progression. Ids are sequential (0 = first) —
        // recipe 0 (iron_ore->iron_ingot) is the reference used by existing
        // tests. Phase 6b appends the purification recipes (2 inputs -> 2
        // outputs) at the end — existing ids 0-35 do not move.
        Self {
            recipes: crate::content::recipes::load_all_recipes(crate::content::item_registry()),
        }
    }

    pub fn get(&self, id: u16) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.id == id)
    }

    pub fn all(&self) -> &[Recipe] {
        &self.recipes
    }
}

impl Default for RecipeRegistry {
    fn default() -> Self {
        Self::new()
    }
}
