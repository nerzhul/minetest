// Factory simulation machines.
//
// NOTE (deviation from the plan): the original plan ticked unmutated
// snapshots ("acceptable to validate the delta pipeline"), which prevented
// any persistent progress — cycles never completed. Here `tick(&mut self)`
// actually mutates the machine and returns the deltas to publish.
// Persistence of the mutated state across async ticks is handled by
// FactorySim (result box + generation, see sim/mod.rs).

use super::delta::SimDelta;
use super::recipe::{Recipe, RecipeRegistry};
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
    // Additive (ABI-stable): mk2 furnace, 2 input slots (steel chain).
    FurnaceMk2 = 10,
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

/// A stack of items in a container inventory (machine input/output lists,
/// chest lists). ABI: mirrors the C++ `SimItemStackPod` — any field change
/// here must land together with the C++ POD and its `static_assert`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemStack {
    /// Item id (index in the Rust item registry). 0 = empty.
    pub item_id: u16,
    /// Amount.
    pub count: u16,
    /// Tool wear (engine semantics: 0 = pristine; 0 for non-tool items).
    /// Carried through container round-trips so a worn tool keeps its
    /// damage in the Rust-authoritative store (inventory-rust-authority
    /// plan, Q6 default).
    pub wear: u16,
}

impl ItemStack {
    pub const EMPTY: ItemStack = ItemStack {
        item_id: 0,
        count: 0,
        wear: 0,
    };

    pub fn is_empty(&self) -> bool {
        self.item_id == 0 || self.count == 0
    }
}

/// Access level for OTHERS on a machine (the owner sets it from the machine
/// formspec; no per-player ACL list). `All` (modify) is the default and keeps
/// the pre-ownership behaviour; `Read` shows the formspec but refuses
/// operating submits; `Private` shows nothing to non-owners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MachineAccess {
    #[default]
    All = 0,
    Read = 1,
    Private = 2,
}

impl MachineAccess {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::All),
            1 => Some(Self::Read),
            2 => Some(Self::Private),
            _ => None,
        }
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

    /// Ticks elapsed since the cycle became pending (watchdog counter,
    /// transient — never persisted).
    pub cycle_pending_ticks: u32,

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
    /// The placing player (guidance plan §6-ter); empty = unowned.
    pub owner: String,
    /// Access level for others (owner-set; default `All`).
    pub access: MachineAccess,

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

/// Max ticks a completed cycle may wait for the drained-batch commit before
/// the hold is released (lost hint, failed commit). The batch runs once per
/// server step, so 40 ticks (2 s at 20 TPS) is a generous upper bound; on
/// release the machine re-evaluates and re-hints instead of stalling.
pub const CYCLE_PENDING_TIMEOUT_TICKS: u32 = 40;

/// F11 capacity rule, inputs: every aggregated required item (repeated ids
/// combined) must be present in the input list in the required total. The
/// drained batch revalidates the consumption against the ACTUAL native lists
/// at commit; this is the run heuristic and the dry-run check.
pub fn inputs_satisfied(input: &[ItemStack; 4], recipe: &crate::sim::Recipe) -> bool {
    for &(item, count) in recipe.aggregated_inputs() {
        let available: u32 = input
            .iter()
            .filter(|s| s.item_id == item)
            .map(|s| s.count as u32)
            .sum();
        if available < count {
            return false;
        }
    }
    true
}

/// The purifier's recipe is DETECTED from its input, never selected (game
/// design): exactly one distinct item that has a single-input purification
/// recipe. `None` for an empty input, two ore types mixed, or an item the
/// purifier does not refine (pure ore, non-ore) — the purifier blocks on it
/// instead of guessing.
fn detect_purifier_recipe<'r>(
    input: &[ItemStack; 4],
    recipes: &'r RecipeRegistry,
) -> Option<&'r Recipe> {
    // Exactly one distinct non-empty item (fixed array, no per-tick alloc).
    let mut distinct: [u16; 4] = [0; 4];
    let mut count = 0usize;
    for slot in input {
        if !slot.is_empty() && !distinct[..count].contains(&slot.item_id) {
            distinct[count] = slot.item_id;
            count += 1;
        }
    }
    if count != 1 {
        return None;
    }
    recipes.purifier_recipe_for(distinct[0])
}

/// F11 capacity rule, outputs: simulate placing EVERY aggregated output
/// together (repeated ids combined) against the real registry ceilings —
/// count-aware, distinct slots. `Err` means the complete output does not fit:
/// the caller holds (OutputFull), never truncates nor destroys material.
pub fn reserve_outputs(
    current: &[ItemStack; 4],
    recipe: &crate::sim::Recipe,
) -> Result<[ItemStack; 4], ()> {
    let mut post = *current;
    // Reuses the single slot-rule source of truth (container::add_to_slots):
    // merge into existing stacks up to the registry ceiling, then fill empty
    // slots, splitting across slots when no single stack holds the whole
    // output. Any leftover means the complete output does not fit: the
    // caller holds (OutputFull), never truncates nor destroys material.
    for &(item, count) in recipe.aggregated_outputs() {
        if stack_limit(item) == 0 {
            return Err(());
        }
        let mut remaining = count;
        while remaining > 0 {
            let chunk = remaining.min(u16::MAX as u32) as u16;
            let leftover = super::container::add_to_slots(
                &mut post,
                ItemStack {
                    item_id: item,
                    count: chunk,
                    wear: 0,
                },
            );
            if !leftover.is_empty() {
                return Err(());
            }
            remaining -= chunk as u32;
        }
    }
    Ok(post)
}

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
            MachineType::FurnaceMk2 => 50,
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
            cycle_pending_ticks: 0,
            recipe_id: u16::MAX,
            input: [ItemStack::EMPTY; 4],
            output: [ItemStack::EMPTY; 4],
            power_draw,
            // Powering is decided by the power grid each tick
            // (FactorySim::update_machine_power) — a machine without a
            // power node (or in deficit) is unpowered.
            has_power: false,
            owner: String::new(),
            access: MachineAccess::All,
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

        // The miner keeps its F07 power gate: deposit extraction stops with
        // the network (the F11 outcome order — NoInput beats NoPower — is a
        // recipe-cycle rule and lives in tick_process).
        if self.machine_type == MachineType::Miner && !self.has_power && self.power_draw > 0 {
            self.set_state(MachineState::NoPower, &mut deltas);
            return deltas;
        }

        match self.machine_type {
            // All recipe machines share the transformation logic (input ->
            // output, recipe timing): furnace, electric furnace (recipes 2x
            // faster), assembler, mixer, refinery, enricher, purifier
            // (phase 6b). The F11 outcome order (missing items > no power >
            // no fluid > full output) lives in tick_process / ready_evaluate;
            // the machine STATE folds every missing-input reason into
            // NoInput — the reason lives in the cycle-decision status.
            MachineType::Furnace
            | MachineType::FurnaceMk2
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
    /// never truncates production. An id absent from the registry has no
    /// limit (0 = reject): the capacity rule never fabricates a ceiling.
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

    /// Hint-only hold with a watchdog: while a completed cycle waits for the
    /// drained-batch commit the machine neither advances nor re-hints. If no
    /// commit lands within CYCLE_PENDING_TIMEOUT_TICKS ticks (lost hint,
    /// failed commit), the hold is released so the machine re-evaluates
    /// instead of stalling forever. Returns true while still holding.
    fn pending_hold(&mut self, deltas: &mut Vec<SimDelta>) -> bool {
        if !self.cycle_pending {
            return false;
        }
        self.cycle_pending_ticks = self.cycle_pending_ticks.saturating_add(1);
        if self.cycle_pending_ticks < CYCLE_PENDING_TIMEOUT_TICKS {
            return true;
        }
        self.cycle_pending = false;
        self.cycle_pending_ticks = 0;
        if self.progress != 0 {
            self.progress = 0;
            deltas.push(SimDelta::machine_progress(self.pos, 0));
        }
        false
    }

    fn tick_process(&mut self, recipes: &RecipeRegistry, deltas: &mut Vec<SimDelta>) {
        // F04 hint-only worker: a completed cycle waits for the drained-batch
        // commit. While pending, do not advance, re-check, or re-hint — the
        // batch owns the authoritative consumption/production (guide 11a §0.3).
        if self.pending_hold(deltas) {
            return;
        }

        // The purifier auto-detects its recipe from the input ore (game design:
        // no manual recipe selection); it runs on a separate path so every
        // other machine's selected-recipe flow stays untouched.
        if self.machine_type == MachineType::Purifier {
            return self.tick_purifier(recipes, deltas);
        }

        // Recipe selection: none selected keeps the idle-style states (the
        // power hold still applies); an unknown id fails closed (NoInput,
        // progress reset — an unresolvable recipe never runs).
        if self.recipe_id == u16::MAX {
            if self.input.iter().any(|s| !s.is_empty()) {
                return self.reset_no_input(deltas);
            }
            if !self.has_power && self.power_draw > 0 {
                self.set_state(MachineState::NoPower, deltas);
            } else {
                self.set_state(MachineState::Idle, deltas);
            }
            return;
        }
        let Some(recipe) = recipes.get(self.recipe_id) else {
            return self.reset_no_input(deltas);
        };

        // F11 cycle-commit contract, outcome order: NoInput (reset progress
        // to 0) beats every hold. Inputs are checked aggregated (repeated
        // item ids combine); the drained batch revalidates against the ACTUAL
        // native lists at commit.
        if !inputs_satisfied(&self.input, recipe) {
            return self.reset_no_input(deltas);
        }
        self.advance_cycle(recipe, deltas);
    }

    /// Purifier tick: the recipe is DETECTED from the input, never selected
    /// (game design). A single coherent raw-ore input that has a purification
    /// recipe runs it; an empty input idles; anything else — two ore types
    /// mixed, or an item the purifier does not refine (pure ore, non-ore) —
    /// BLOCKS: progress resets and the machine holds NoInput rather than
    /// guessing at a recipe.
    fn tick_purifier(&mut self, recipes: &RecipeRegistry, deltas: &mut Vec<SimDelta>) {
        let Some(recipe) = detect_purifier_recipe(&self.input, recipes) else {
            if self.input.iter().any(|s| !s.is_empty()) {
                // Incoherent input: block (reset progress, hold NoInput).
                return self.reset_no_input(deltas);
            }
            if !self.has_power && self.power_draw > 0 {
                self.set_state(MachineState::NoPower, deltas);
            } else {
                self.set_state(MachineState::Idle, deltas);
            }
            return;
        };
        // Record the detected recipe: the drained-batch commit revalidates
        // cycles through dry_run_cycle, which resolves the recipe from
        // recipe_id. The assignment is automatic (never player-chosen) and
        // re-runs on every coherent input, so a switch of ore type follows.
        self.recipe_id = recipe.id;
        if !inputs_satisfied(&self.input, recipe) {
            // Coherent ore but below the batch size — wait for more.
            return self.reset_no_input(deltas);
        }
        self.advance_cycle(recipe, deltas);
    }

    /// Shared progression for every recipe machine: the NoPower hold, then
    /// advance one tick (or re-evaluate a cycle held at time_ticks).
    fn advance_cycle(&mut self, recipe: &Recipe, deltas: &mut Vec<SimDelta>) {
        // NoPower holds the current progress (nothing consumed, no state
        // fabrication beyond the hold itself).
        if !self.has_power && self.power_draw > 0 {
            self.set_state(MachineState::NoPower, deltas);
            return;
        }

        // Advance one tick toward the cycle, or re-evaluate an existing hold.
        // A held machine (progress already at time_ticks) never advances:
        // holds keep the progress exactly at time_ticks with no silent
        // clamp-back (mirror desync) and no delta spam.
        if self.progress < recipe.time_ticks {
            self.set_state(MachineState::Running, deltas);
            self.progress += 1;
            deltas.push(SimDelta::machine_progress(self.pos, self.progress));
            if self.progress < recipe.time_ticks {
                return;
            }
        }
        self.ready_evaluate(recipe, deltas);
    }

    /// The ready-commit evaluation (the worker never consumes or produces;
    /// the drained batch owns the authoritative mutation). Outcome order at
    /// ready: fluid executability, payload bound, output capacity — each hold
    /// keeps the progress exactly at time_ticks; only a passing evaluation
    /// hints the cycle.
    fn ready_evaluate(&mut self, recipe: &Recipe, deltas: &mut Vec<SimDelta>) {
        self.progress = recipe.time_ticks;

        // Wave-1 executability: a fluid recipe is content-valid but NOT
        // executable (never a waterless fallback). The machine holds at its
        // cycle length in the same NoInput state — a missing fluid IS a
        // missing input; the reason lives in the cycle-decision status
        // (OP_STATUS_REFUSED_NO_FLUID), not in the machine state.
        if !recipe.executable_wave1() {
            self.set_state(MachineState::NoInput, deltas);
            return;
        }

        // The temporary 4x4 adapter payload: an oversized recipe is a typed
        // rejection, never a truncation (content bug — fail closed).
        let (Some(inputs), Some(outputs)) = (recipe.payload_inputs(), recipe.payload_outputs())
        else {
            return self.reset_no_input(deltas);
        };

        // Output capacity: reserve room for ALL outputs (aggregated,
        // count-aware, registry ceilings) before anything is consumed. A
        // full output holds at time_ticks; it never destroys material nor
        // truncates production.
        if reserve_outputs(&self.output, recipe).is_err() {
            self.set_state(MachineState::OutputFull, deltas);
            return;
        }

        self.cycle_pending = true;
        self.cycle_pending_ticks = 0;
        deltas.push(SimDelta::cycle_complete(self.pos, inputs, outputs));
    }

    /// The NoInput outcome: reset progress to 0 (the F11 contract) and hold
    /// the state; nothing is consumed or produced.
    fn reset_no_input(&mut self, deltas: &mut Vec<SimDelta>) {
        if self.progress != 0 {
            self.progress = 0;
            deltas.push(SimDelta::machine_progress(self.pos, 0));
        }
        self.set_state(MachineState::NoInput, deltas);
    }

    fn tick_miner(&mut self, _recipes: &RecipeRegistry, deltas: &mut Vec<SimDelta>) {
        // Phase 6b: the drill extracts the raw ore of the target deposit
        // (set by the C++ via factory_set_miner_target — the node below
        // the drill). Without a target: stopped.

        // F07 hint-only worker: a completed mining cycle waits for the
        // drained-batch commit. While pending, do not advance, re-check or
        // re-hint — the batch owns the authoritative native deposit decrement
        // + output (native-wins); the worker never mutates the deposit.
        if self.pending_hold(deltas) {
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
            self.cycle_pending_ticks = 0;
            deltas.push(SimDelta::cycle_complete(
                self.pos,
                [(0, 0); 4],                                           // no input
                [(self.miner_target_item, 1), (0, 0), (0, 0), (0, 0)], // hint: 1 raw
            ));
        }
    }
}
