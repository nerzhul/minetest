// Factory simulation machines.
//
// NOTE (deviation from the plan): the original plan ticked unmutated
// snapshots ("acceptable to validate the delta pipeline"), which prevented
// any persistent progress — cycles never completed. Here `tick(&mut self)`
// actually mutates the machine and returns the deltas to publish.
// Persistence of the mutated state across async ticks is handled by
// FactorySim (result box + generation, see sim/mod.rs).

use super::delta::SimDelta;
use super::recipe::RecipeRegistry;
use super::BlockPos;

/// Machine type. Determines the tick behaviour.
///
/// Values >= 4 are additive (phase 6) — the FFI ABI (u8) stays stable for
/// existing types.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MachineType {
    Miner = 0,
    Furnace = 1,
    Assembler = 2,
    Generator = 3,
    // Phase 6 (additive)
    ElectricFurnace = 4, // same logic as the furnace, recipes 2x faster
    Mixer = 5,           // mixer (cement, concrete) — stub, recipes to wire
    Refinery = 6,        // refinery (oil, silicon) — stub
    Enricher = 7,        // uranium enricher — stub
    Boiler = 8,          // boiler: heating driven by tick_fluids (coal burning)
    // Phase 6b (additive)
    Purifier = 9, // purifier: raw ore -> concentrate + gangue
}

/// Current machine state.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MachineState {
    Idle = 0,
    Running = 1,
    NoInput = 2,
    OutputFull = 3,
    NoPower = 4,
}

/// A stack of items in a machine inventory.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    /// Item id (index in the Rust item registry). 0 = empty.
    pub item_id: u16,
    /// Amount.
    pub count: u16,
}

impl ItemStack {
    pub const EMPTY: ItemStack = ItemStack {
        item_id: 0,
        count: 0,
    };

    pub fn is_empty(&self) -> bool {
        self.item_id == 0 || self.count == 0
    }
}

/// A machine in the simulation.
#[derive(Clone, Debug)]
pub struct Machine {
    pub pos: BlockPos,
    pub machine_type: MachineType,
    pub state: MachineState,

    /// Progress of the current cycle (in ticks).
    pub progress: u32,

    /// F04 hint-only worker: true when this machine completed a recipe cycle
    /// and is awaiting the drained-batch commit. While set, `tick_process`
    /// neither advances nor re-hints; the batch commit (or `apply_ready_cycles`
    /// in the synchronous test path) applies the validated poststate and clears
    /// the flag. The worker never consumes inputs or produces outputs itself —
    /// the batch owns the authoritative native+Rust mutation (guide 11a §0.3).
    pub cycle_pending: bool,

    /// Selected recipe id. u16::MAX = none.
    pub recipe_id: u16,

    /// Input inventory (max 4 slots).
    pub input: [ItemStack; 4],

    /// Output inventory (max 4 slots).
    pub output: [ItemStack; 4],

    /// Power draw per tick (0 when not connected to the grid).
    pub power_draw: u32,

    /// Is the machine powered? (updated by the power grid solver)
    pub has_power: bool,

    // Phase 6b: miner (drill) target.
    //
    // Set by the C++ when the drill is placed over a deposit (FFI
    // factory_set_miner_target: the node below is a factuanti:ore_*).
    // item 0 = no target (drill stopped). `ore_remaining` is decremented
    // each mining cycle; at 0 the deposit is exhausted (the C++ replaced
    // the node with stone).
    /// Raw item produced per cycle (Rust registry), 0 = no target.
    pub miner_target_item: u16,
    /// Ore units left in the target deposit.
    pub miner_ore_remaining: u32,
    /// Target deposit purity (25/50/75/100 — informational).
    pub miner_ore_purity: u8,
}

/// Per-item stack ceiling from the item registry (phase 6b.3 / F03). The
/// registry is the single source of truth: raw and concentrate items allow up
/// to 999, so the old hardcoded `MAX_STACK_SIZE = 99` fallback truncated
/// legitimate outputs and capped inputs at an arbitrary value.
///
/// Returns `0` for an id absent from the registry. `0` is never a valid limit
/// (valid limits are `1..=65535`), so every caller treats it as "reject" and
/// must never fabricate a ceiling (F03 §5). Machine output/input paths reach
/// this only for ids the content did not register, which are content bugs to
/// fail closed on rather than silently cap.
pub fn stack_limit(item_id: u16) -> u32 {
    crate::content::item_registry()
        .get(item_id)
        .map(|i| i.stack_max)
        .unwrap_or(0)
}

/// Ore mining cycle: 60 ticks (3 seconds at 20 TPS).
pub const MINER_CYCLE_TICKS: u32 = 60;

/// Purified coal id (boiler fuel — phase 6). Phase 6b extends the fuel
/// table to the raw variants (fuel_heat below): raw coal stays acceptable
/// with a yield proportional to its purity.
pub const ITEM_COAL: u16 = 2;

// Forest & tools wave: wood and charcoal (content/items.rs registry).
pub const ITEM_WOOD: u16 = 5;
pub const ITEM_CHARCOAL: u16 = 9;

// Phase 6b: fuel table (boiler).
//
// Heat units (purified coal equivalent = 4) produced per item unit. A boil
// consumes BOIL_FUEL_HEAT units. Impure raw coal is worth 1/4 of purified
// coal — the yield is proportional to the purity of the deposit it came
// from.
pub const ITEM_RAW_COAL_IMPURE: u16 = 200;
pub const ITEM_RAW_COAL_NORMAL: u16 = 201;
pub const ITEM_RAW_COAL_RICH: u16 = 202;
pub const ITEM_RAW_COAL_PURE: u16 = 203;

/// Heat units per fuel item (0 = not a fuel).
pub fn fuel_heat(item_id: u16) -> u32 {
    match item_id {
        ITEM_COAL => 4,            // purified coal (concentrate)
        ITEM_RAW_COAL_PURE => 4,   // raw coal 100 %
        ITEM_RAW_COAL_RICH => 3,   // raw coal 75 %
        ITEM_RAW_COAL_NORMAL => 2, // raw coal 50 %
        ITEM_RAW_COAL_IMPURE => 1, // raw coal 25 %
        // Forest & tools wave: wood burns at 1 heat — a quarter of purified
        // coal, so a fueled machine consumes 4x the wood items per heat for
        // the SAME EU output (EU_PER_FUEL_HEAT is unchanged); charcoal is
        // the refined wood fuel at 2 heat.
        ITEM_WOOD => 1,
        ITEM_CHARCOAL => 2,
        _ => 0,
    }
}

/// Heat consumed by one boiler boil (1 purified-coal equivalent).
pub const BOIL_FUEL_HEAT: u32 = 4;

impl Machine {
    pub fn new(pos: BlockPos, machine_type: MachineType) -> Self {
        // Power draw per type (EU/tick) — phase 4, extended in phase 6
        // (ratios from the plan's balancing table).
        let power_draw = match machine_type {
            MachineType::Miner => 30,
            MachineType::Furnace => 50,
            MachineType::Assembler => 40,
            // Generators produce, they do not draw.
            MachineType::Generator => 0,
            MachineType::ElectricFurnace => 20,
            MachineType::Mixer => 15,
            MachineType::Refinery => 25,
            MachineType::Enricher => 30,
            // The boiler runs on steam/coal — no EU drawn.
            MachineType::Boiler => 0,
            // Phase 6b: purifier (crushing + washing of raw ore).
            MachineType::Purifier => 25,
        };

        Machine {
            pos,
            machine_type,
            state: MachineState::Idle,
            progress: 0,
            cycle_pending: false,
            recipe_id: u16::MAX,
            input: [ItemStack::EMPTY; 4],
            output: [ItemStack::EMPTY; 4],
            power_draw,
            // Powering is decided by the power grid each tick
            // (FactorySim::update_machine_power) — a machine without a
            // power node (or in deficit) is unpowered.
            has_power: false,
            // Phase 6b: no ore target until the C++ places a drill over a
            // deposit (factory_set_miner_target).
            miner_target_item: 0,
            miner_ore_remaining: 0,
            miner_ore_purity: 0,
        }
    }

    /// Advances the machine by one tick.
    ///
    /// Actually mutates the machine (progress, inventories) and returns the
    /// deltas to publish on the C++ side.
    pub fn tick(&mut self, recipes: &RecipeRegistry) -> Vec<SimDelta> {
        let mut deltas = Vec::new();

        // No power = no production (phase 4: power grid). Machines with
        // power_draw == 0 (generators) are exempt.
        if !self.has_power && self.power_draw > 0 {
            self.set_state(MachineState::NoPower, &mut deltas);
            return deltas;
        }

        match self.machine_type {
            // All recipe machines share the transformation logic (input ->
            // output, recipe timing): furnace, electric furnace (recipes 2x
            // faster), assembler, mixer, refinery, enricher, purifier
            // (phase 6b).
            MachineType::Furnace
            | MachineType::ElectricFurnace
            | MachineType::Assembler
            | MachineType::Mixer
            | MachineType::Refinery
            | MachineType::Enricher
            | MachineType::Purifier => self.tick_process(recipes, &mut deltas),
            MachineType::Miner => self.tick_miner(recipes, &mut deltas),
            // Generator: static production via the power grid (no tick)
            // Boiler: heating driven by tick_fluids (coal burning)
            MachineType::Generator | MachineType::Boiler => {}
        }

        deltas
    }

    /// State transition with delta (no-op if already in that state).
    fn set_state(&mut self, new_state: MachineState, deltas: &mut Vec<SimDelta>) {
        if self.state != new_state {
            self.state = new_state;
            deltas.push(SimDelta::machine_state(self.pos, new_state));
        }
    }

    /// First output slot that can hold `needed` of `item` — an existing
    /// non-full stack of the same item, or an empty slot — else None.
    ///
    /// Count-aware (phase 6b.3): reserves room for the FULL output amount
    /// against the item's real registry ceiling, so a nearly-full stack
    /// never truncates production.
    fn find_output_slot(&self, item: u16, needed: u16) -> Option<usize> {
        let limit = stack_limit(item);
        for (i, stack) in self.output.iter().enumerate() {
            if stack.item_id == item && (stack.count as u32) + (needed as u32) <= limit {
                return Some(i);
            }
        }
        if (needed as u32) <= limit {
            return self.output.iter().position(|s| s.is_empty());
        }
        None
    }

    fn tick_process(&mut self, recipes: &RecipeRegistry, deltas: &mut Vec<SimDelta>) {
        // F04 hint-only worker: a completed cycle waits for the drained-batch
        // commit. While pending, do not advance, re-check, or re-hint — the
        // batch owns the authoritative consumption/production (guide 11a §0.3).
        if self.cycle_pending {
            return;
        }

        // Check a recipe is selected
        if self.recipe_id == u16::MAX {
            // Without a recipe: NoInput if there is something to process,
            // otherwise Idle
            if self.input.iter().any(|s| !s.is_empty()) {
                self.set_state(MachineState::NoInput, deltas);
            } else {
                self.set_state(MachineState::Idle, deltas);
            }
            return;
        }

        let recipe = match recipes.get(self.recipe_id) {
            Some(r) => r,
            None => {
                self.set_state(MachineState::NoInput, deltas);
                return;
            }
        };

        // Check the inputs (phase 6b: up to 2): each input must find a
        // DISTINCT slot holding the required amount. This is the run heuristic
        // only; the batch commit revalidates and owns the actual consumption.
        let mut used_slots = [false; 4];
        for inp in recipe.inputs.iter() {
            if !inp.is_used() {
                continue;
            }
            let mut found = None;
            for (i, s) in self.input.iter().enumerate() {
                if used_slots[i] {
                    continue;
                }
                if s.item_id == inp.item && s.count >= inp.count {
                    found = Some(i);
                    break;
                }
            }
            match found {
                Some(i) => {
                    used_slots[i] = true;
                }
                None => {
                    self.set_state(MachineState::NoInput, deltas);
                    return;
                }
            }
        }

        // Reserve room for ALL outputs BEFORE consuming the input (the
        // known phase 6b pitfall: a full output must neither destroy
        // material nor desynchronise the C++ view). Phase 6b.3: simulate
        // placing every output (count-aware, distinct slots) so a
        // multi-output recipe (concentrate + gangue) never loses or
        // truncates an output when slots are scarce.
        let mut reserved = self.output;
        for out in recipe.outputs.iter() {
            if !out.is_used() {
                continue;
            }
            let limit = stack_limit(out.item);
            let mut placed = false;
            for stack in reserved.iter_mut() {
                if stack.item_id == out.item && (stack.count as u32) + (out.count as u32) <= limit {
                    stack.count += out.count;
                    placed = true;
                    break;
                }
            }
            if !placed && (out.count as u32) <= limit {
                if let Some(slot) = reserved.iter_mut().position(|s| s.is_empty()) {
                    reserved[slot] = ItemStack {
                        item_id: out.item,
                        count: out.count,
                    };
                    placed = true;
                }
            }
            if !placed {
                self.set_state(MachineState::OutputFull, deltas);
                return;
            }
        }

        // The machine can run
        self.set_state(MachineState::Running, deltas);

        // Advance progress (real mutation)
        self.progress += 1;
        deltas.push(SimDelta::machine_progress(self.pos, self.progress));

        // Cycle finished? F04 hint-only: hold progress at the cycle length and
        // mark the machine pending; the drained batch revalidates and applies
        // the consumption/production poststate atomically. The worker never
        // mutates the inventories itself — that is the batch's authoritative
        // native+Rust mutation (guide 11a §0.3, F04 step 3).
        if self.progress >= recipe.time_ticks {
            self.progress = recipe.time_ticks;
            self.cycle_pending = true;
            let inputs = std::array::from_fn(|i| (recipe.inputs[i].item, recipe.inputs[i].count));
            let outputs =
                std::array::from_fn(|i| (recipe.outputs[i].item, recipe.outputs[i].count));
            deltas.push(SimDelta::cycle_complete(self.pos, inputs, outputs));
        }
    }

    fn tick_miner(&mut self, _recipes: &RecipeRegistry, deltas: &mut Vec<SimDelta>) {
        // Phase 6b: the drill extracts the raw ore of the target deposit
        // (set by the C++ via factory_set_miner_target — the node below
        // the drill). Without a target: stopped.

        // F07 hint-only worker: a completed mining cycle waits for the
        // drained-batch commit. While pending, do not advance, re-check or
        // re-hint — the batch owns the authoritative native deposit decrement
        // + output (native-wins); the worker never mutates the deposit.
        if self.cycle_pending {
            return;
        }

        // No deposit under the drill?
        if self.miner_target_item == 0 {
            self.set_state(MachineState::NoInput, deltas);
            return;
        }

        // Deposit exhausted (the batch mirrored the native counter back to
        // zero)?
        if self.miner_ore_remaining == 0 {
            self.set_state(MachineState::NoInput, deltas);
            return;
        }

        // Output room for the 1 raw item this cycle produces?
        if self.find_output_slot(self.miner_target_item, 1).is_none() {
            self.set_state(MachineState::OutputFull, deltas);
            return;
        }

        self.set_state(MachineState::Running, deltas);

        self.progress += 1;
        deltas.push(SimDelta::machine_progress(self.pos, self.progress));

        // Mining cycle finished: F07 hint-only — hold progress at the cycle
        // length, mark the cycle pending and emit the extraction hint. The
        // drained batch (runDrainedBatch -> OP_KIND_MINER_EXTRACT) owns the
        // authoritative native deposit decrement + output and mirrors the new
        // native counter back into this derived hint. The worker never
        // decrements the mirror nor produces (that dual authority was the F07
        // duplication bug).
        if self.progress >= MINER_CYCLE_TICKS {
            self.progress = MINER_CYCLE_TICKS;
            self.cycle_pending = true;
            deltas.push(SimDelta::cycle_complete(
                self.pos,
                [(0, 0); 4],                                           // no input
                [(self.miner_target_item, 1), (0, 0), (0, 0), (0, 0)], // hint: 1 raw
            ));
        }
    }
}
