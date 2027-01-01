// Factory simulation core.
//
// Architecture (plan, principle #1): an asynchronous tick via rayon.
//   - request_tick(): snapshot of the machines, task launched on the pool.
//   - The task ticks the machines in parallel per chunk, pushes deltas into
//     the queue and drops the mutated machines into a "result box" (with a
//     generation number).
//   - poll_deltas() (main thread): drains the delta queue AND applies the
//     completed tick results — with a generation guard: if a machine was
//     added/removed/modified during the async tick, the results are dropped
//     (no overwrite of newer state).
//
// DEVIATION FROM THE PLAN: the plan ticked snapshots without mutation
// (progress never persisted -> no cycle ever completed). Here
// `Machine::tick(&mut self)` actually mutates, and the result box returns
// the mutated state to the main thread. This is required by the phase 2 and
// 3 exit criteria.

pub mod belt;
// Container content store (inventory-rust-authority Increment 1, amendment
// A1). Staged ahead of its consumer: the container FFI family (increment
// 1c) lands the read/lifecycle/apply entries that consume this surface. The
// allow is removed once 1c consumes it (lib.rs world_storage precedent).
#[allow(dead_code)]
pub mod container;
pub mod delta;
pub mod fluid;
pub mod guidance;
pub mod logistics;
mod machine;
// Player inventory store (inventory-rust-authority Increment 2, amendment
// A2). Staged ahead of its consumer: the 2b routing + the load-path hook
// consume the action/seed/read surface through the FFI family. The allow is
// removed once the surface is consumed (container/world_storage precedent).
#[allow(dead_code)]
pub mod player_inventory;
pub mod power;
pub mod quests;
mod recipe;
// F08 persistence foundation (step 1): bounded LE codecs, SHA-256 and the
// §4.2 common record framing. Staged ahead of the snapshot/journal codecs.
pub mod persistence;

pub use belt::*;
pub use container::*;
pub use delta::*;
pub use fluid::*;
pub use logistics::*;
pub use machine::*;
pub use player_inventory::*;
pub use power::*;
pub use recipe::*;

use crate::content;
use crossbeam::queue::SegQueue;
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// F04 step 1: RAII guard that resets `tick_in_progress` when the worker
/// closure leaves scope — including on a panic (under `panic = "unwind"`).
/// Without it a panicked worker leaves the flag set, and every later tick is
/// blocked by the `request_tick` entry check and the poll wait loop.
struct TickGuard(Arc<AtomicBool>);

impl TickGuard {
    fn new(flag: Arc<AtomicBool>) -> Self {
        TickGuard(flag)
    }
}

impl Drop for TickGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Solar brightness factor (0.0-1.0) from the Luanti time of day
/// (0.0-1.0: 0=midnight, 0.25=dawn, 0.5=noon, 0.75=sunset) — phase 6.
/// Night = 0, zenith = 1, smooth sinusoidal curve.
pub fn daylight_factor(time_of_day: f32) -> f32 {
    let angle = (time_of_day - 0.25) * 2.0 * std::f32::consts::PI;
    angle.sin().max(0.0)
}

/// F05/B1: the energy-burn PLAN for `heat_needed` heat units — the
/// `(slot, item_id, count)` stacks a fueled machine would consume, in slot
/// order, up to the heat budget. Pure computation (no mutation): the caller
/// either consumes it (the paced burner model) or emits
/// it as a drained-batch hint (the authoritative native decrement). A
/// non-fuel stack is skipped; the budget is never overspent.
fn energy_burn_plan(machine: &Machine, heat_needed: u32) -> Vec<(usize, u16, u16)> {
    let mut plan: Vec<(usize, u16, u16)> = Vec::new();
    let mut need = heat_needed;
    for (slot, stack) in machine.input.iter().enumerate() {
        if need == 0 {
            break;
        }
        let per_item = fuel_heat(stack.item_id);
        if per_item == 0 || stack.count == 0 {
            continue;
        }
        // How many units of this stack fit the remaining heat budget? A
        // partial heat budget still burns one whole unit (fuel items are
        // indivisible) — the grid absorbs the surplus EU.
        let by_heat = need.div_ceil(per_item);
        let count = by_heat.min(stack.count as u32) as u16;
        if count == 0 {
            continue;
        }
        plan.push((slot, stack.item_id, count));
        need = need.saturating_sub(per_item * count as u32);
    }
    plan
}

/// EU produced per unit of fuel heat consumed. Purified coal (4 heat) yields
/// GENERATOR_PRODUCTION_EU per tick; raw coal yields proportionally to its
/// purity via fuel_heat. Balance default.
pub const EU_PER_FUEL_HEAT: u32 = GENERATOR_PRODUCTION_EU / BOIL_FUEL_HEAT;

/// Joules one fuel unit of heat carries for the generator's paced burn.
/// 5x `EU_PER_FUEL_HEAT` (rebalance 2026-12-31): at the old 25 J/heat a
/// purified coal held 100 J, so one purification batch (1500 EU) ate 15
/// coal and generators ran dry mid-batch — fuel was too weak against
/// machine demand. At 125 J/heat (purified coal 500 J) a batch costs ~3
/// coal, and the generator's joules-per-heat now matches the boiler ->
/// turbine chain (1 heat -> 125 EU via steam), keeping both power paths
/// aligned. Burn density only: `EU_PER_FUEL_HEAT` stays the grid's heat
/// quantum (production granularity), so demand rounding is unchanged.
pub const FUEL_JOULES_PER_HEAT: u32 = EU_PER_FUEL_HEAT * 5;

/// Joule value of one fuel unit for the generator's paced burn (the boiler
/// keeps the heat unit). Per-item overrides where the heat-equivalent would
/// misprice the material — wood burns at 75 J (0.6x the heat-equivalent),
/// the cheap-but-frantic early fuel (game design 2026-12-30, x5 on
/// 2026-12-31).
pub fn fuel_joules(item_id: u16) -> u32 {
    match item_id {
        ITEM_WOOD => 75,
        _ => fuel_heat(item_id) * FUEL_JOULES_PER_HEAT,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BlockPos {
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ChunkPos {
    pub cx: i16,
    pub cz: i16,
}

impl BlockPos {
    pub fn chunk_pos(&self) -> ChunkPos {
        ChunkPos {
            cx: self.x.div_euclid(16),
            cz: self.z.div_euclid(16),
        }
    }
}

/// Results of a completed tick, waiting to be applied by the main thread
/// (poll_deltas).
struct TickResults {
    /// Generation of the tick: if the current generation moved since
    /// (add/remove/put_input/...), the results are stale.
    generation: u64,
    machines: Vec<(BlockPos, Machine)>,
    belts: Vec<(BlockPos, Belt)>,
    logistics: Vec<(BlockPos, LogisticsNode)>,
    /// F04 step 4: the worker's deltas travel INSIDE the results (tick-local
    /// collector — workers never push the public queue). `apply_results`
    /// publishes them together with the snapshots when the generation
    /// matches, and drops them together when stale: a stale delta can never
    /// reach native state after its snapshot was rejected.
    deltas: Vec<SimDelta>,
}

use quests::{QuestBook, QuestEvent, QuestPullSources, QuestState};

pub struct FactorySim {
    /// `pub(crate)`: the F08 batch boundary reads machine durable fields
    /// when building the poststate delta.
    pub(crate) machines: HashMap<BlockPos, Machine>,
    machines_by_chunk: HashMap<ChunkPos, Vec<BlockPos>>,
    pub(crate) belts: HashMap<BlockPos, Belt>,
    belts_by_chunk: HashMap<ChunkPos, Vec<BlockPos>>,
    /// Rust-authoritative container content store (inventory-rust-authority
    /// plan, amendment A1): the non-machine `has_inventory` nodes
    /// (`factuanti:chest` and friends). The native `NodeMetadata` inventories
    /// of these nodes are transport mirrors rebuilt from this store — never a
    /// second authority. Machines keep their inventories in `Machine`.
    pub(crate) containers: HashMap<BlockPos, Container>,
    /// Rust-authoritative player inventories (inventory-rust-authority
    /// Increment 2, amendment A2): the engine's `RemotePlayer::inventory` is
    /// the transport mirror; this store (keyed by the canonical player name)
    /// decides the content and survives the restart in `factuanti.db`.
    pub(crate) player_inventories: HashMap<String, PlayerInventory>,
    /// Power grid manager (phase 4).
    power_grid: PowerGridManager,
    /// Fluid network manager (phase 4b).
    fluid_grid: FluidGridManager,
    /// Logistics node manager (phase 5b: sorters, mergers, splitters).
    pub(crate) logistics: LogisticsManager,
    /// `pub(crate)`: the F08 FFI tests resolve recipe ids through it.
    /// `Arc`: the worker tick clones this handle every tick — the registry
    /// itself (Vecs + maps) is shared, never deep-copied per tick.
    pub(crate) recipes: Arc<RecipeRegistry>,
    #[allow(dead_code)]
    content: content::ItemRegistry,

    delta_queue: Arc<SegQueue<SimDelta>>,
    results: Arc<Mutex<Option<TickResults>>>,
    tick_in_progress: Arc<AtomicBool>,

    thread_pool: ThreadPool,

    /// Incremented on every external mutation (add/remove/put/take/recipe).
    /// Acts as a staleness guard for async tick results.
    current_generation: u64,

    // Phase 6: dynamic energy + progression
    /// Time of day (0.0-1.0, FFI factory_set_time_of_day) — solar cycle.
    time_of_day: f32,

    /// Positions of dynamic generators (solar) — production recomputed
    /// every tick from the day/night cycle.
    dynamic_generators: HashSet<BlockPos>,

    /// Positions of coal generators (F05/6.4) — production driven by fuel
    /// (coal in the input inventory) in update_coal_generators, not by the
    /// day/night cycle. Their power node starts at zero: no free power.
    coal_generators: HashSet<BlockPos>,
    /// Per-generator burn accumulator (EU produced since the last fuel
    /// unit was consumed) — the paced-consumption buffer of the burner
    /// capacity model. Runtime state only (not persisted).
    gen_burn_acc: std::collections::HashMap<BlockPos, u32>,

    /// Positions of boilers (coal burning — tick_boilers).
    boiler_positions: HashSet<BlockPos>,

    // Progression milestones (phase 6)
    completed_milestones: HashSet<u8>,
    /// Mini quest/feat engine + phase guidance (guidance plan G0/Q0).
    pub(crate) quests: QuestBook,
    /// Players that joined this world (guidance fallback attribution).
    joined_players: HashSet<String>,
    /// Production high-water at the last `credit_production` call.
    last_credited_produced: HashMap<u16, u64>,
    /// Quest completions waiting for the bridge to drain (chat delivery).
    pending_quest_completions: Vec<(String, u16)>,
    /// Refusal-feedback dedup (T0.1): the refusal reasons already delivered
    /// to each player this session. In-memory only (never persisted): it
    /// bounds delivery to one chat message per reason per player per session
    /// and is reset on `guidance_join` (a fresh connection session). No
    /// player-leave hook exists, so the set is also server-run scoped.
    refusal_told: HashMap<String, HashSet<u8>>,
    total_produced: HashMap<u16, u64>,
    total_eu_produced: u64,
    discovered_ores: HashSet<u16>,
    built_machines: HashSet<String>,

    /// The durable completed/replay high-water `next_intent_id` (roadmap
    /// §6.4, F08 §4.3 section 7): written in every committed batch and in
    /// every snapshot, never decreasing. Session-scoped intent ALLOCATION
    /// high-waters are separate and rebuilt after restart.
    next_intent_id: u64,

    /// The session-scoped intent ALLOCATION high-water (roadmap §6.4): the
    /// next monotonic u64 id the drained batch may issue. In-memory only —
    /// rebuilt after restart from the recovered durable `next_intent_id`
    /// (an allocated-but-never-prepared id may be reused only as a fresh
    /// post-restart intent). Never decreases; checked overflow refuses
    /// issuance read-only.
    intent_alloc_high_water: u64,
}

impl FactorySim {
    pub fn new(num_threads: usize) -> Self {
        let thread_pool = ThreadPoolBuilder::new()
            .num_threads(num_threads)
            .build()
            .expect("Failed to create Rayon thread pool");

        FactorySim {
            machines: HashMap::new(),
            machines_by_chunk: HashMap::new(),
            belts: HashMap::new(),
            belts_by_chunk: HashMap::new(),
            containers: HashMap::new(),
            player_inventories: HashMap::new(),
            power_grid: PowerGridManager::new(),
            fluid_grid: FluidGridManager::new(),
            logistics: LogisticsManager::new(),
            recipes: Arc::new(RecipeRegistry::new()),
            content: content::ItemRegistry::load(),
            delta_queue: Arc::new(SegQueue::new()),
            results: Arc::new(Mutex::new(None)),
            tick_in_progress: Arc::new(AtomicBool::new(false)),
            thread_pool,
            current_generation: 0,
            time_of_day: 0.5, // noon by default (sun at zenith)
            dynamic_generators: HashSet::new(),
            coal_generators: HashSet::new(),
            gen_burn_acc: std::collections::HashMap::new(),
            boiler_positions: HashSet::new(),
            completed_milestones: HashSet::new(),
            quests: QuestBook::new(),
            joined_players: HashSet::new(),
            last_credited_produced: HashMap::new(),
            pending_quest_completions: Vec::new(),
            refusal_told: HashMap::new(),
            total_produced: HashMap::new(),
            total_eu_produced: 0,
            discovered_ores: HashSet::new(),
            built_machines: HashSet::new(),
            next_intent_id: 0,
            intent_alloc_high_water: 0,
        }
    }

    // Machine management (main thread only)

    pub fn add_machine(&mut self, pos: BlockPos, machine_type: MachineType) {
        let machine = Machine::new(pos, machine_type);

        // Power grid coupling (phase 4): each machine is a power node at
        // its position — generator (production) or consumer (demand =
        // power_draw). Without this node, the machine belongs to no network
        // and would be unpowered.
        let power_node = if machine_type == MachineType::Generator {
            // F05/6.4: the coal generator is a dynamic power node whose
            // production starts at ZERO and is driven by fuel (coal in the
            // input inventory) in update_coal_generators — no free power.
            self.coal_generators.insert(pos);
            let mut node = PowerNode::new_dynamic_generator(pos, GENERATOR_PRODUCTION_EU);
            node.production = 0;
            node
        } else {
            PowerNode::new_consumer(pos, machine.power_draw)
        };
        self.power_grid.add_node(power_node);

        self.machines.insert(pos, machine);
        self.machines_by_chunk
            .entry(pos.chunk_pos())
            .or_default()
            .push(pos);
        self.bump_generation();
    }

    pub fn remove_machine(&mut self, pos: BlockPos) {
        if self.machines.remove(&pos).is_some() {
            self.power_grid.remove_node(pos);
            self.coal_generators.remove(&pos);
            if let Some(chunk) = self.machines_by_chunk.get_mut(&pos.chunk_pos()) {
                chunk.retain(|&p| p != pos);
                if chunk.is_empty() {
                    self.machines_by_chunk.remove(&pos.chunk_pos());
                }
            }
            self.bump_generation();
        }
    }

    // Container management (main thread only) — the Rust-authoritative
    // content store for the non-machine `has_inventory` nodes (amendment A1).
    // The FFI lifecycle entries (Increment 1c) own the placement/removal
    // discipline; snapshot restore inserts directly. Staged: the container
    // FFI family (1c) consumes these entries — remove the allows then.

    /// True when a container exists at `pos`.
    #[allow(dead_code)] // Increment 1c FFI lifecycle
    pub fn container_at(&self, pos: BlockPos) -> bool {
        self.containers.contains_key(&pos)
    }

    /// Immutable access to the authoritative container content.
    #[allow(dead_code)] // Increment 1c FFI read
    pub fn get_container(&self, pos: BlockPos) -> Option<&Container> {
        self.containers.get(&pos)
    }

    /// Mutable access. Callers that mutate through it own the generation
    /// discipline (`bump_generation` on a real divergence — the 1c apply
    /// entries mirror the `seed_machine_inventories` no-op-bump rule).
    #[allow(dead_code)] // Increment 1c FFI apply
    pub fn get_container_mut(&mut self, pos: BlockPos) -> Option<&mut Container> {
        self.containers.get_mut(&pos)
    }

    /// Create the container for a placed node: the lists are created
    /// idempotently with their registry sizes (`(name, size)` pairs, in the
    /// native `input`/`output` convention). False when a container already
    /// exists at `pos` — placement is once per node; a stale container of a
    /// removed node is cleaned through `remove_container`. Also false when a
    /// MACHINE owns the position (machine lists live in `Machine` — the
    /// container store never double-owns a position).
    #[allow(dead_code)] // Increment 1c FFI lifecycle
    pub fn create_container(&mut self, pos: BlockPos, lists: &[(&str, usize)]) -> bool {
        if self.containers.contains_key(&pos) || self.machines.contains_key(&pos) {
            return false;
        }
        let mut container = Container::new();
        for (name, size) in lists {
            container.ensure_list(name, *size);
        }
        self.containers.insert(pos, container);
        self.bump_generation();
        true
    }

    /// Remove the container (node dug or replaced). False when absent.
    #[allow(dead_code)] // Increment 1c FFI lifecycle
    pub fn remove_container(&mut self, pos: BlockPos) -> bool {
        let removed = self.containers.remove(&pos).is_some();
        if removed {
            self.bump_generation();
        }
        removed
    }

    /// Player action against the authoritative container content (roadmap
    /// amendment A1, Increment 1f): ONE call validates and applies against
    /// the store that owns the position — the machine `[ItemStack; 4]`
    /// arrays or the container lists. The native stores are transport
    /// mirrors; this is the sole content authority.
    ///
    /// Validation is fail-closed: a malformed action (unknown code, zero or
    /// oversized count/wear, registry-unknown PUT item, incompatible
    /// addressing) is INVALID and mutates nothing; an absent store/list/slot
    /// is REFUSED. The content rules are the slot functions in container.rs
    /// (single source, shared with the machine arrays). A real mutation
    /// bumps the generation; a no-op (empty-source take) does not.
    /// Per-slot insertion rule for container lists (game design
    /// 2026-12-30): the generator's fuel slot accepts fuels only — a
    /// non-fuel item inserted there would sit unreachable (the burn plan
    /// skips it), so the insert is refused instead. Generic hook: further
    /// per-slot rules plug in here. Every other list stays open (stock
    /// container semantics).
    fn slot_accepts(&self, pos: BlockPos, list: i32, item_id: u32) -> bool {
        if list != 0 {
            return true; // output list: no restriction
        }
        match self.machines.get(&pos) {
            Some(m) if m.machine_type == MachineType::Generator => fuel_heat(item_id as u16) != 0,
            _ => true,
        }
    }

    pub fn apply_container_action(
        &mut self,
        pos: BlockPos,
        action: &ContainerAction,
    ) -> ContainerActionResult {
        let mut result = ContainerActionResult::default();
        let list_ok = |l: i32| (0..=1).contains(&l);
        if action.count == 0
            || action.count > u16::MAX as u32
            || action.wear > u16::MAX as u32
            || !matches!(
                action.action,
                ContainerAction::TAKE | ContainerAction::PUT | ContainerAction::MOVE
            )
        {
            result.status = ContainerActionResult::INVALID;
            return result;
        }
        match action.action {
            ContainerAction::TAKE => {
                if !list_ok(action.from_list) || action.from_slot < 0 {
                    result.status = ContainerActionResult::INVALID;
                    return result;
                }
            }
            ContainerAction::PUT => {
                let item_known = u16::try_from(action.item_id)
                    .map(|id| stack_limit(id) > 0)
                    .unwrap_or(false);
                if action.from_list != -1
                    || !list_ok(action.to_list)
                    || action.to_slot < -1
                    || !item_known
                    || !self.slot_accepts(pos, action.to_list, action.item_id)
                {
                    result.status = ContainerActionResult::INVALID;
                    return result;
                }
            }
            ContainerAction::MOVE => {
                if !list_ok(action.from_list)
                    || action.from_slot < 0
                    || !self.slot_accepts(pos, action.to_list, action.item_id)
                    || !list_ok(action.to_list)
                    || action.to_slot < -1
                {
                    result.status = ContainerActionResult::INVALID;
                    return result;
                }
            }
            _ => {
                result.status = ContainerActionResult::INVALID;
                return result;
            }
        }
        let count = action.count as u16;
        let mutated = if let Some(machine) = self.machines.get_mut(&pos) {
            let r = apply_machine_action(machine, action, count);
            result = r;
            r.moved > 0
        } else if let Some(container) = self.containers.get_mut(&pos) {
            let r = apply_container_store_action(container, action, count);
            result = r;
            r.moved > 0
        } else {
            result.status = ContainerActionResult::REFUSED;
            false
        };
        if mutated {
            self.bump_generation();
        }
        result
    }

    // Player inventory lifecycle (Increment 2, amendment A2) — the
    // Rust-authoritative store keyed by the canonical player name. The 2b
    // load-path hook creates the store (bootstrap: seed from the native
    // inventory once); routed actions apply against it; the native mirror
    // (`RemotePlayer::inventory`) is rebuilt by the C++ adapter, never the
    // decider.

    /// True when a player inventory store exists for `player_key`.
    pub fn player_inventory_at(&self, player_key: &str) -> bool {
        self.player_inventories.contains_key(player_key)
    }

    /// Immutable access to the authoritative player inventory.
    pub fn get_player_inventory(&self, player_key: &str) -> Option<&PlayerInventory> {
        self.player_inventories.get(player_key)
    }

    /// Create the authoritative inventory for a player (bootstrap / 2b load
    /// hook): the lists are created with their engine shapes (`(name, size)`
    /// pairs — `main` 32, `craft` 9, `craftpreview` 1, `craftresult` 1 plus
    /// any detached lists). False when a store already exists — the
    /// authority is never replaced after the first touch.
    pub fn create_player_inventory(&mut self, player_key: &str, lists: &[(&str, usize)]) -> bool {
        if self.player_inventories.contains_key(player_key) {
            return false;
        }
        let mut inventory = PlayerInventory::new();
        for (name, size) in lists {
            inventory.ensure_list(name, *size);
        }
        self.player_inventories
            .insert(player_key.to_string(), inventory);
        self.bump_generation();
        true
    }

    /// Seed one list's slots — the bootstrap: the C++ adapter pushes the
    /// native contents ONCE (before any authority touch). Overwrites the
    /// given slots of an existing list; false when the store or list is
    /// absent or the shape mismatches (fail closed, never resize).
    pub fn seed_player_inventory(
        &mut self,
        player_key: &str,
        list_name: &str,
        slots: &[ItemStack],
    ) -> bool {
        let Some(inventory) = self.player_inventories.get_mut(player_key) else {
            return false;
        };
        let Some(list) = inventory.get_list_mut(list_name) else {
            return false;
        };
        if slots.len() != list.len() {
            return false;
        }
        list.slots.copy_from_slice(slots);
        self.bump_generation();
        true
    }

    /// Player action against the authoritative player inventory (roadmap
    /// amendment A2, Increment 2b): ONE call validates and applies against
    /// the player's store.
    ///
    /// Validation is fail-closed: a malformed action (unknown code, zero or
    /// oversized count/wear, registry-unknown PUT item, incompatible
    /// addressing) is INVALID and mutates nothing; an absent store/list/slot
    /// is REFUSED. The content rules are the shared slot functions
    /// (container.rs — the same limits/wear rules as containers). A real
    /// mutation bumps the generation; a no-op (empty-source take) does not.
    pub fn apply_player_action(
        &mut self,
        player_key: &str,
        action: &PlayerInventoryAction,
    ) -> PlayerActionResult {
        let mut result = PlayerActionResult::default();
        if action.action == PlayerInventoryAction::CLEAR {
            // Increment 3b-iv: CLEAR carries no stack (it empties a whole
            // list) — only the list address matters; count/wear/to_* are
            // irrelevant, so the stack-field validation below is bypassed
            // (an already-empty list stays a valid no-op).
            if action.from_list.is_empty() {
                result.status = PlayerActionResult::INVALID;
                return result;
            }
        } else if action.count == 0
            || action.count > u16::MAX as u32
            || action.wear > u16::MAX as u32
            || !matches!(
                action.action,
                PlayerInventoryAction::TAKE
                    | PlayerInventoryAction::PUT
                    | PlayerInventoryAction::MOVE
            )
        {
            result.status = PlayerActionResult::INVALID;
            return result;
        }
        match action.action {
            PlayerInventoryAction::TAKE => {
                if action.from_list.is_empty() || action.from_slot < 0 {
                    result.status = PlayerActionResult::INVALID;
                    return result;
                }
            }
            PlayerInventoryAction::PUT => {
                let item_known = u16::try_from(action.item_id)
                    .map(|id| stack_limit(id) > 0)
                    .unwrap_or(false);
                if !action.from_list.is_empty()
                    || action.to_list.is_empty()
                    || action.to_slot < -1
                    || !item_known
                {
                    result.status = PlayerActionResult::INVALID;
                    return result;
                }
            }
            PlayerInventoryAction::MOVE => {
                if action.from_list.is_empty()
                    || action.from_slot < 0
                    || action.to_list.is_empty()
                    || action.to_slot < -1
                {
                    result.status = PlayerActionResult::INVALID;
                    return result;
                }
            }
            PlayerInventoryAction::CLEAR => {
                // Validated above (from_list non-empty); no stack fields.
            }
            _ => {
                result.status = PlayerActionResult::INVALID;
                return result;
            }
        }
        let Some(inventory) = self.player_inventories.get_mut(player_key) else {
            result.status = PlayerActionResult::REFUSED;
            return result;
        };
        let r = apply_player_store_action(inventory, action, action.count as u16);
        let mutated = r.moved > 0;
        result = r;
        if mutated {
            self.bump_generation();
        }
        result
    }

    pub fn set_machine_recipe(&mut self, pos: BlockPos, recipe_id: u16) -> bool {
        let Some(machine_type) = self.machines.get(&pos).map(|m| m.machine_type) else {
            return false;
        };
        let compatible = self
            .recipes
            .get(recipe_id)
            .map(|r| r.machine_type == machine_type)
            .unwrap_or(false);
        if !compatible {
            return false;
        }
        // F10 rule U2: a recipe is selectable only when every item input
        // and output is unlocked at the current ceiling. The formspec list
        // stays index-stable (locked entries are marked in the view), so
        // every typed submit revalidates here — this is the single mutation
        // chokepoint for recipe selection.
        if !self.is_recipe_unlocked(recipe_id) {
            return false;
        }
        let machine = self.machines.get_mut(&pos).expect("machine checked");
        machine.recipe_id = recipe_id;
        machine.progress = 0;
        // A recipe change abandons any cycle waiting for the batch commit:
        // the pending hint referenced the previous recipe.
        machine.cycle_pending = false;
        machine.cycle_pending_ticks = 0;
        self.bump_generation();
        true
    }

    /// predict: match the player's craft grid against the approved shapeless
    /// set (READ-ONLY). No store → `REFUSED_NO_INVENTORY`.
    pub fn player_craft_predict(&self, player_key: &str) -> CraftOutcome {
        match self.player_inventories.get(player_key) {
            Some(inventory) => craft_predict(inventory),
            None => CraftOutcome {
                status: craft_status::REFUSED_NO_INVENTORY,
                ..Default::default()
            },
        }
    }

    /// apply: ONE craft iteration over the player's store (re-match + the
    /// craftresult[0] full-fit gate + consume + add). Bumps the generation
    /// when a craft executed. No store → `REFUSED_NO_INVENTORY`.
    pub fn player_craft_apply(&mut self, player_key: &str) -> CraftOutcome {
        let Some(inventory) = self.player_inventories.get_mut(player_key) else {
            return CraftOutcome {
                status: craft_status::REFUSED_NO_INVENTORY,
                ..Default::default()
            };
        };
        let out = craft_apply(inventory);
        if out.crafted > 0 {
            self.bump_generation();
        }
        out
    }

    /// Adds an item to a machine's input inventory.
    /// Merge semantics: same item -> added (capped); slot occupied by a
    /// different item -> refused.
    pub fn machine_put_input(&mut self, pos: BlockPos, item: ItemStack, slot: u8) -> bool {
        let Some(machine) = self.machines.get_mut(&pos) else {
            return false;
        };
        let idx = slot as usize;
        if idx >= machine.input.len() || item.is_empty() {
            return false;
        }
        let existing = machine.input[idx];
        // Phase 6b.3 / F03: cap at the item registry's real stack limit (not
        // the old hardcoded 99), consistent with the output side. A limit of 0
        // means the id is absent from the registry (a content bug): reject the
        // insertion rather than fabricating a ceiling or storing a 0-count
        // stack.
        let limit = stack_limit(item.item_id);
        if limit == 0 {
            return false;
        }
        if existing.is_empty() {
            let mut stack = item;
            stack.count = (stack.count as u32).min(limit) as u16;
            machine.input[idx] = stack;
        } else if existing.item_id == item.item_id {
            let total = existing.count as u32 + item.count as u32;
            machine.input[idx].count = total.min(limit) as u16;
        } else {
            return false;
        }
        self.bump_generation();
        true
    }

    /// Test-only (phase 6b.3): set a machine output slot directly. Reaching
    /// a nearly-full stack (registry ceiling 999) through production would
    /// take thousands of cycles, which is impractical in tests.
    #[cfg(test)]
    pub fn debug_set_output_slot(&mut self, pos: BlockPos, slot: usize, item: ItemStack) {
        if let Some(machine) = self.machines.get_mut(&pos) {
            if slot < machine.output.len() {
                machine.output[slot] = item;
            }
            self.bump_generation();
        }
    }

    /// Removes up to `count` items from the first non-empty output slot.
    /// Returns the stack actually removed (EMPTY if nothing).
    ///
    /// F04 step 12: test-only observation of the output mirror — the
    /// per-machine `take_output` FFI is deleted (direct mirror mutations
    /// outside the drained batch were a second game-rules path); the batch
    /// owns production and the commit reconciles the mirrors.
    #[cfg(test)]
    pub fn machine_take_output(&mut self, pos: BlockPos, count: u16) -> ItemStack {
        let Some(machine) = self.machines.get_mut(&pos) else {
            return ItemStack::EMPTY;
        };
        let mut taken = ItemStack::EMPTY;
        let mut remaining = count;
        for slot in machine.output.iter_mut() {
            if remaining == 0 {
                break;
            }
            if slot.is_empty() {
                continue;
            }
            let take = slot.count.min(remaining);
            if taken.is_empty() {
                taken.item_id = slot.item_id;
            }
            taken.count += take;
            slot.count -= take;
            remaining -= take;
            if slot.count == 0 {
                *slot = ItemStack::EMPTY;
            }
        }
        if !taken.is_empty() {
            self.bump_generation();
        }
        taken
    }

    /// F04 step 12: test-only observer — the per-machine `count` FFI is
    /// deleted with the family (machine existence is observed through the
    /// recipe FFI in the C++ lifecycle test).
    #[cfg(test)]
    pub fn machine_count(&self) -> usize {
        self.machines.len()
    }

    /// Phase 6b: sets a drill's target (deposit under the machine).
    /// Called by the C++ when a drill is placed (the node below is a
    /// factuanti:ore_*): the raw item variant matching the deposit purity,
    /// the remaining units, the purity. `ore_item_id` 0 = no deposit
    /// (drill stopped). Returns false if the machine does not exist or is
    /// not a miner.
    pub fn set_miner_target(
        &mut self,
        pos: BlockPos,
        ore_item_id: u16,
        ore_remaining: u32,
        ore_purity: u8,
    ) -> bool {
        let Some(machine) = self.machines.get_mut(&pos) else {
            return false;
        };
        if machine.machine_type != MachineType::Miner {
            return false;
        }
        machine.miner_target_item = ore_item_id;
        machine.miner_ore_remaining = ore_remaining;
        machine.miner_ore_purity = ore_purity;
        self.bump_generation();
        true
    }

    // Belt management (main thread only)

    /// Adds a belt to the simulation (node placed).
    pub fn add_belt(&mut self, pos: BlockPos, direction: BeltDirection, speed: u8) {
        self.belts.insert(pos, Belt::new(pos, direction, speed));
        self.belts_by_chunk
            .entry(pos.chunk_pos())
            .or_default()
            .push(pos);
        self.bump_generation();
    }

    /// Removes a belt from the simulation. Returns the removed belt.
    pub fn remove_belt(&mut self, pos: BlockPos) -> Option<Belt> {
        let belt = self.belts.remove(&pos);
        if belt.is_some() {
            if let Some(chunk) = self.belts_by_chunk.get_mut(&pos.chunk_pos()) {
                chunk.retain(|&p| p != pos);
                if chunk.is_empty() {
                    self.belts_by_chunk.remove(&pos.chunk_pos());
                }
            }
            self.bump_generation();
        }
        belt
    }

    pub fn belt_count(&self) -> usize {
        self.belts.len()
    }

    /// Places an item directly on a belt (tests/benchmarks — deliberately
    /// bypasses the try_insert rules).
    pub fn belt_push_item(&mut self, pos: BlockPos, item: BeltItem) -> bool {
        match self.belts.get_mut(&pos) {
            Some(belt) => {
                belt.items.push(item);
                true
            }
            None => false,
        }
    }

    /// Total items across all belts (tests).
    #[cfg(test)]
    pub fn belt_item_total(&self) -> usize {
        self.belts.values().map(|b| b.items.len()).sum()
    }

    // Power grid management (phase 4)

    /// Adds a power node (pole, battery, dynamic generator). Machines and
    /// coal generators are coupled automatically by add/remove_machine —
    /// this method serves conductors, batteries and player-placed
    /// generators (phase 6).
    ///
    /// DEVIATION FROM THE PLAN: a `capacity` parameter was added — the plan
    /// did not expose capacity, making Storage unusable.
    pub fn add_power_node(
        &mut self,
        pos: BlockPos,
        node_type: PowerNodeType,
        production: u32,
        demand: u32,
        priority: u8,
        capacity: u32,
    ) {
        let node = match node_type {
            PowerNodeType::Pole => PowerNode::new_pole(pos),
            PowerNodeType::Generator => PowerNode::new_generator(pos, production),
            PowerNodeType::Consumer => PowerNode::new_consumer(pos, demand),
            PowerNodeType::Storage => PowerNode::new_storage(pos, capacity),
            PowerNodeType::DynamicGenerator => {
                // Solar (phase 6): production recomputed every tick from
                // the day/night cycle.
                self.dynamic_generators.insert(pos);
                PowerNode::new_dynamic_generator(pos, production)
            }
        };
        let _ = priority; // default priority (128) — UI phase 5+
        self.power_grid.add_node(node);
        // F04 step 9 audit: power/fluid node registration is a mutation that
        // can race an in-flight tick (whose `has_power` snapshot is frozen
        // from the grid) — bump the generation so the stale tick is dropped
        // and re-run against the new grid, exactly like machine/belt
        // registration. One Rust generation owner per mutation.
        self.bump_generation();
    }

    /// Removes a power node. Returns true if it existed.
    pub fn remove_power_node(&mut self, pos: BlockPos) -> bool {
        self.dynamic_generators.remove(&pos);
        let removed = self.power_grid.remove_node(pos).is_some();
        if removed {
            self.trace_power_node_removal(pos, "remove_power_node");
            // F04 step 9 audit: see add_power_node — invalidate the stale tick.
            self.bump_generation();
        }
        removed
    }

    pub fn power_node_count(&self) -> usize {
        self.power_grid.node_count()
    }

    pub fn power_network_count(&self) -> usize {
        self.power_grid.network_count()
    }

    /// Sync every machine's grid consumer demand with its processing intent
    /// (game design 2026-12-30): a machine draws `power_draw` ONLY while it
    /// actually wants to run — recipe selected + inputs satisfied (recipe
    /// machines), or a deposit target set (miner). Generators and boilers are
    /// not consumers (boilers burn fuel directly; generators produce).
    ///
    /// The consumer demand used to be static (set at placement, summed by
    /// `recompute` with no state gate), so EVERY placed machine was a
    /// permanent grid load — a generator kept burning fuel for idle machines
    /// that did no work. Idle machines now draw nothing. Called before the
    /// coal generators read the deficit; `recompute_totals` refreshes the
    /// network totals the burn plan sees.
    fn sync_machine_power_demands(&mut self) {
        for (pos, machine) in self.machines.iter() {
            // Self-heal: re-couple a machine whose power node went missing.
            // A stray node removal would otherwise orphan the machine off
            // the grid for good (2026-12-31 live repro: generators dropped
            // off mid-run and never came back without a break+replace).
            if self.power_grid.get_node(*pos).is_none() {
                if machine.machine_type == MachineType::Generator {
                    self.coal_generators.insert(*pos);
                    let mut node = PowerNode::new_dynamic_generator(*pos, GENERATOR_PRODUCTION_EU);
                    node.production = 0;
                    self.power_grid.add_node(node);
                } else {
                    self.power_grid
                        .add_node(PowerNode::new_consumer(*pos, machine.power_draw));
                }
            }
            // A machine holding a completed cycle (cycle_pending) is done
            // until the batch commits it — it must not keep drawing power.
            let wants_power = match machine.machine_type {
                MachineType::Generator | MachineType::Boiler => false,
                MachineType::Miner => machine.miner_target_item != 0 && !machine.cycle_pending,
                _ => {
                    machine.recipe_id != u16::MAX
                        && !machine.cycle_pending
                        && self
                            .recipes
                            .get(machine.recipe_id)
                            .is_some_and(|recipe| machine::inputs_satisfied(&machine.input, recipe))
                }
            };
            let demand = if wants_power { machine.power_draw } else { 0 };
            if let Some(node) = self.power_grid.get_node_mut(*pos) {
                node.demand = demand;
            }
        }
        self.power_grid.recompute_totals();
    }

    /// Debug trace (`FACTUANTI_TRACE=1`): name the caller that removes a
    /// power node while a machine still lives at that position — the orphan
    /// signature seen in the 2026-12-31 live repro.
    fn trace_power_node_removal(&self, pos: BlockPos, via: &str) {
        use std::sync::OnceLock;
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !*ENABLED.get_or_init(|| std::env::var_os("FACTUANTI_TRACE").is_some()) {
            return;
        }
        if self.machines.contains_key(&pos) {
            eprintln!(
                "FACTUANTI-TRACE power-node REMOVED via {via} at ({},{},{}) \
                 while a machine still lives there (orphan signature)",
                pos.x, pos.y, pos.z
            );
        }
    }

    /// Power grid: ticks the batteries + updates each machine's powered
    /// state. Called in request_tick() BEFORE the snapshot (has_power is
    /// frozen into it).
    fn update_machine_power(&mut self) {
        self.power_grid.tick();
        for (pos, machine) in self.machines.iter_mut() {
            machine.has_power = self.power_grid.is_machine_powered(*pos, DEFAULT_PRIORITY);
        }
    }

    /// Debug trace (`FACTUANTI_TRACE=1`): once per server tick, log the live
    /// state of every generator and purifier — state, progress against the
    /// recipe, powered flag, fuel and production — so a machine that stops
    /// advancing can be diagnosed straight from the server log (which hold
    /// it is in, whether power arrives, how fast fuel burns) without opening
    /// its formspec. Off by default; the env lookup is cached.
    fn trace_burn_machines_if_enabled(&self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::OnceLock;
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !*ENABLED.get_or_init(|| std::env::var_os("FACTUANTI_TRACE").is_some()) {
            return;
        }
        static TICK: AtomicU64 = AtomicU64::new(0);
        let tick = TICK.fetch_add(1, Ordering::Relaxed);
        for (pos, m) in self.machines.iter() {
            if !matches!(
                m.machine_type,
                MachineType::Generator | MachineType::Purifier
            ) {
                continue;
            }
            let fuel: u32 = m.input.iter().map(|s| s.count as u32).sum();
            let slot_summary = |slots: &[ItemStack; 4]| -> String {
                slots
                    .iter()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("{}x{}", s.count, s.item_id))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let in_summary = slot_summary(&m.input);
            let out_summary = slot_summary(&m.output);
            let production = self
                .power_grid
                .get_node(*pos)
                .map(|n| n.production)
                .unwrap_or(0);
            let recipe_ticks = self
                .recipes
                .get(m.recipe_id)
                .map(|r| r.time_ticks)
                .unwrap_or(0);
            // Grid context: which network the machine is on and what that
            // network can deliver — this is what decides has_power.
            let net = self.power_grid.get_network(*pos);
            let (net_id, net_demand, net_prod, sat, members) = match net {
                Some(n) => (
                    n.id,
                    n.total_demand,
                    n.total_production,
                    n.satisfaction,
                    n.members.len(),
                ),
                None => (0, 0, 0, 0.0f32, 0),
            };
            eprintln!(
                "FACTUANTI-TRACE tick={tick} pos=({},{},{}) type={:?} state={:?} \
                 progress={}/{} has_power={} fuel={} in=[{}] out=[{}] production={} power_draw={} \
                 recipe={} cycle_pending={} net={} demand={} prod={} sat={:.2} \
                 members={}",
                pos.x,
                pos.y,
                pos.z,
                m.machine_type,
                m.state,
                m.progress,
                recipe_ticks,
                m.has_power,
                fuel,
                in_summary,
                out_summary,
                production,
                m.power_draw,
                m.recipe_id,
                m.cycle_pending,
                net_id,
                net_demand,
                net_prod,
                sat,
                members
            );
        }
    }

    // Fluid management (phase 4b)

    /// Adds a fluid node (pipe, pump, tank, boiler, turbine). Per-type
    /// parameters follow the phase 4b plan.
    ///
    /// Phase 6: the boiler is also tracked in boiler_positions (coal
    /// burning); the turbine gets a power grid generator node at its
    /// position (its EU are injected every tick).
    pub fn add_fluid_node(&mut self, pos: BlockPos, node_type: FluidNodeType) {
        let node = match node_type {
            FluidNodeType::Pipe => FluidNode::new_pipe(pos),
            FluidNodeType::Pump => FluidNode::new_pump(pos, PUMP_RATE),
            FluidNodeType::Tank => FluidNode::new_tank(pos, TANK_CAPACITY),
            FluidNodeType::Boiler => {
                self.boiler_positions.insert(pos);
                FluidNode::new_boiler(pos)
            }
            FluidNodeType::Turbine => {
                // Power grid generator node at the turbine position —
                // production updated every tick (EU).
                self.power_grid.add_node(PowerNode::new_generator(pos, 0));
                FluidNode::new_turbine(pos)
            }
            // Refinery: pipe placeholder — TODO phase 6b+ (content)
            FluidNodeType::Refinery => FluidNode::new_pipe(pos),
        };
        self.fluid_grid.add_node(node);
        // F04 step 9 audit: fluid node registration is a mutation that can
        // race an in-flight tick — bump the generation (one Rust generation
        // owner per mutation), exactly like machine/belt registration.
        self.bump_generation();
    }

    /// Removes a fluid node. Returns true if it existed.
    pub fn remove_fluid_node(&mut self, pos: BlockPos) -> bool {
        self.boiler_positions.remove(&pos);
        let removed = self.fluid_grid.remove_node(pos);
        if let Some(node) = &removed {
            if node.node_type == FluidNodeType::Turbine {
                // Also remove the power grid generator node
                self.power_grid.remove_node(pos);
            }
        }
        if removed.is_some() {
            // F04 step 9 audit: see add_fluid_node — invalidate the stale tick.
            self.bump_generation();
        }
        removed.is_some()
    }

    /// Adds several fluid nodes at once (a single network rebuild — usage:
    /// benchmarks).
    pub fn add_fluid_nodes(&mut self, nodes: impl IntoIterator<Item = FluidNode>) {
        self.fluid_grid.add_nodes(nodes);
    }

    pub fn fluid_node_count(&self) -> usize {
        self.fluid_grid.node_count()
    }

    pub fn fluid_network_count(&self) -> usize {
        self.fluid_grid.network_count()
    }

    // Logistics node management (phase 5b)

    /// Adds a logistics node (sorter, merger or splitter).
    /// `param2`: the node facedir — the FRONT face (main output).
    pub fn add_logistics(&mut self, pos: BlockPos, logistics_type: LogisticsType, param2: u8) {
        let front = BeltDirection::from_param2(param2);
        let node = match logistics_type {
            LogisticsType::Sorter => LogisticsNode::new_sorter(pos, front),
            LogisticsType::Merger => LogisticsNode::new_merger(pos, front),
            LogisticsType::Splitter => LogisticsNode::new_splitter(pos, front),
        };
        self.logistics.add_node(node);
        self.bump_generation();
    }

    /// Removes a logistics node. Returns true if it existed.
    pub fn remove_logistics(&mut self, pos: BlockPos) -> bool {
        let removed = self.logistics.remove_node(pos).is_some();
        if removed {
            self.bump_generation();
        }
        removed
    }

    pub fn logistics_count(&self) -> usize {
        self.logistics.node_count()
    }

    /// Logistics node at a position (UI/config — phase 5b).
    pub fn get_logistics(&self, pos: BlockPos) -> Option<&LogisticsNode> {
        self.logistics.get_node(pos)
    }

    pub fn get_logistics_mut(&mut self, pos: BlockPos) -> Option<&mut LogisticsNode> {
        self.logistics.get_node_mut(pos)
    }

    /// Phase 4b: ticks the fluids — SYNCHRONOUS (main thread, before the
    /// machine snapshot): light O(n), no snapshot / result box needed for
    /// fluids in phase 4b.
    ///
    /// F04 step 12: the fluid deltas are COLLECTED and returned (not pushed
    /// to the public queue) — `request_tick` routes them through the
    /// TickResults generation-gated boundary, so a stale fluid tick never
    /// publishes (no push outside the generation gate).
    ///
    /// Turbine EU are injected into the power grid (generator node at each
    /// turbine position).
    fn tick_fluids(&mut self) -> Vec<SimDelta> {
        let mut deltas: Vec<SimDelta> = Vec::new();

        // Phase 6: boiler coal burning — needs the machines (the boiler's
        // coal inventory, also registered as a machine).
        self.tick_boilers(&mut deltas);

        // Fluid tick (pumps, turbines, equalisation) — EU PER turbine.
        let turbine_eu = self.fluid_grid.tick(&mut deltas);

        // Phase 6: inject turbine EU into the power grid (generator node at
        // each turbine position — registered by add_fluid_node). Network
        // recomputation happens at the next power tick (update_machine_power,
        // called after).
        let mut total_eu = 0u32;
        for (pos, eu) in &turbine_eu {
            self.power_grid.set_node_production(*pos, *eu);
            total_eu += *eu;
        }
        if total_eu > 0 {
            // ProducePower milestone (phase 6)
            self.total_eu_produced += total_eu as u64;
            deltas.push(SimDelta::turbine_power_output(
                BlockPos { x: 0, y: 0, z: 0 }, // global position, not specific
                total_eu,
            ));
        }
        deltas
    }

    /// Phase 6: boiler combustion. Phase 6b: fuel table (fuel_heat) —
    /// purified coal AND raw variants are accepted, with a yield
    /// proportional to purity (1 purified coal = 4 heat units = 1 boil;
    /// 4 impure raw coal = the same boil).
    ///
    /// The boiler is also registered as a MACHINE (groups factory_machine +
    /// factory_fluid) — its input inventory holds the fuel (sync
    /// metadata->Rust via the submit/refresh forms, phase 5). Boil: +1
    /// temperature/tick with fuel, conversion min(volume, 100) at 100,
    /// BOIL_FUEL_HEAT heat units consumed per boil.
    ///
    /// F04 step 12: the boiler fluid deltas are COLLECTED into `deltas`
    /// (routed through the TickResults generation-gated boundary).
    fn tick_boilers(&mut self, deltas: &mut Vec<SimDelta>) {
        if self.boiler_positions.is_empty() {
            return;
        }
        let positions: Vec<BlockPos> = self.boiler_positions.iter().copied().collect();

        for pos in positions {
            // Heat available in the boiler machine (phase 6b fuel table).
            let heat: u32 = self
                .machines
                .get(&pos)
                .map(|m| {
                    m.input
                        .iter()
                        .map(|s| fuel_heat(s.item_id) * s.count as u32)
                        .sum()
                })
                .unwrap_or(0);

            let Some(node) = self.fluid_grid.get_node_mut(pos) else {
                continue;
            };
            if node.node_type != FluidNodeType::Boiler {
                continue;
            }

            // The fire keeps converting while fuel and volume last — ANY
            // fluid type boils (the increment-0 spike caught the Water-only
            // condition stalling the boiler after the first boil). The boil
            // hint publishes on the PUBLIC delta queue (see below), so it
            // never depends on the tick window surviving the generation
            // gate.
            if node.volume > 0 && heat > 0 {
                node.temperature = node.temperature.saturating_add(1);
                if node.temperature >= BOIL_TEMPERATURE {
                    // Boil: min(volume, 100) converted to steam,
                    // BOIL_FUEL_HEAT heat units consumed.
                    let steam = node.volume.min(100);
                    node.volume -= steam;
                    node.fluid_type = FluidType::Steam;
                    node.temperature = 0;
                    node.volume += steam; // simplification: steam stays at the node

                    // The fire keeps converting while fuel and volume last.
                    // The burn PLAN is computed read-only (which stacks cover
                    // BOIL_FUEL_HEAT) and published as hints; the sim store is
                    // NOT decremented here — the drained batch owns the
                    // authoritative fuel decrement (it seeds its overlay from
                    // this store and decrements per hint, then the commit
                    // reconciles the mirror to the native poststate).
                    // Decrementing here too double-spent the coal (boil +
                    // batch), exactly the generator's former bug.
                    //
                    // The hint rides the PUBLIC delta queue, NOT the
                    // generation-gated tick results: the boil's state changes
                    // (the fluid conversion) are applied unconditionally and
                    // the gate never rolls them back, so the hint must publish
                    // with them. A gated hint is dropped whenever any external
                    // mutation (the 2 Hz formspec sync, a committed batch)
                    // lands during the tick window — and a lost hint freezes
                    // the native fuel accounting forever (increment-0 spike:
                    // coal_left frozen at its loaded value while the boils
                    // happened). The hint stays advisory: the drained batch
                    // validates native-wins + CAS-revalidates, and the commit
                    // reconciles the mirror to the native poststate (idempotent
                    // — never a second blind decrement).
                    let plan = match self.machines.get(&pos) {
                        Some(machine) => energy_burn_plan(machine, BOIL_FUEL_HEAT),
                        None => Vec::new(),
                    };
                    for &(slot, item, count) in &plan {
                        self.delta_queue
                            .push(SimDelta::energy_burn(pos, slot as i16, item, count));
                    }

                    deltas.push(SimDelta::fluid_state_change(
                        pos,
                        FluidType::Steam as u8,
                        node.fill_percent(),
                    ));
                }
            } else if heat == 0 && node.temperature > 0 {
                // Without fuel: cool down
                node.temperature = 0;
            }

            // Boiler emptied of its steam: ready for the next water
            if node.volume == 0 && node.fluid_type != FluidType::None {
                node.fluid_type = FluidType::Water;
            }
        }
    }

    /// Phase 6: dynamic generator (solar) production from the day/night
    /// cycle. Called in request_tick BEFORE the power tick.
    fn update_dynamic_generators(&mut self) {
        if self.dynamic_generators.is_empty() {
            return;
        }
        let factor = daylight_factor(self.time_of_day);
        let positions: Vec<BlockPos> = self.dynamic_generators.iter().copied().collect();
        for pos in positions {
            if let Some(node) = self.power_grid.get_node_mut(pos) {
                if node.is_dynamic {
                    node.production = (node.base_production as f32 * factor) as u32;
                }
            }
        }
    }

    /// F05/6.4: coal-generator production driven by fuel. Runs on the main
    /// thread before the power tick (same threading model as the solar
    /// update_dynamic_generators). The generator's power node starts at zero;
    /// each tick it computes the energy-burn PLAN for one boil-equivalent of
    /// heat (fuel_heat table, like the boiler), applies it to the mirror as a
    /// PROJECTION and produces EU proportional to the heat actually planned.
    /// Unfueled -> zero production and zero EU counted: no free-power bypass,
    /// and the ProducePower milestone only advances on actual generation.
    ///
    /// F05/B1: the burn is ALSO emitted as a typed `EnergyBurn` hint per
    /// consumed stack (returned, NOT pushed outside the generation gate —
    /// `request_tick` routes it through the TickResults boundary like the
    /// fluid deltas). The drained batch owns the authoritative native fuel
    /// decrement (native-wins, field-scoped, CAS-revalidated, journaled
    /// once); the mirror projection alone would be rolled back by the ~2 Hz
    /// native→mirror sync (the infinite-fuel bug). Per-tick: exactly one hint
    /// set per generator per tick, and the batch runs once per server step,
    /// so the burn can never out-run the batch (a stale/purged hint is
    /// re-projected next tick; native-wins rejects a burn whose source no
    /// longer holds the stack).
    fn update_coal_generators(&mut self) -> Vec<SimDelta> {
        let mut deltas: Vec<SimDelta> = Vec::new();
        if self.coal_generators.is_empty() {
            return deltas;
        }
        // Sorted order: the deficit split between several generators of one
        // network must not depend on HashSet iteration order (same world +
        // same inputs must produce the same journal). Each generator sees the
        // already-updated production of the lower positions, so the lower
        // positions cover the deficit first and the split is stable across
        // ticks.
        let mut positions: Vec<BlockPos> = self.coal_generators.iter().copied().collect();
        positions.sort_by_key(|p| (p.x, p.y, p.z));
        for pos in positions {
            // Burner capacity model (game design 2026-12-30): while fuel sits
            // in the slot the burner provides its capacity — the min of the
            // network deficit (demand beyond what the OTHER producers of that
            // network cover) and the generator cap — every tick. The fuel
            // itself is consumed at the paced rate: one whole unit once the
            // accumulator reaches the unit's joule value (heat x
            // EU_PER_FUEL_HEAT), so consumption is gradual and visible
            // instead of a stack vanishing at once. No fuel -> no production
            // and the fuel stays. (Computed before the machine borrow.)
            let deficit_eu = self
                .power_deficit_heat(pos)
                .saturating_mul(EU_PER_FUEL_HEAT);
            let cap = deficit_eu.min(GENERATOR_PRODUCTION_EU);
            let mut production = 0u32;
            if let Some(machine) = self.machines.get_mut(&pos) {
                let has_fuel = machine
                    .input
                    .iter()
                    .any(|s| s.item_id != 0 && s.count != 0 && fuel_heat(s.item_id) != 0);
                if cap == 0 || !has_fuel {
                    if !has_fuel {
                        self.gen_burn_acc.insert(pos, 0);
                    }
                } else {
                    production = cap;
                    let mut acc = self.gen_burn_acc.get(&pos).copied().unwrap_or(0) + cap;
                    // Compute the burn PLAN (read-only): which slots and how
                    // many whole units the accumulator covers (slot order). The
                    // sim store is NOT decremented here — the drained batch owns
                    // the authoritative fuel decrement (it seeds its overlay from
                    // this store, decrements per hint, and the commit reconciles
                    // the mirror). Decrementing here too double-spent the fuel:
                    // the projection took n and the batch re-took n from the
                    // already-decremented store, burning ~2x the paced rate.
                    let mut burned: Vec<(usize, u16, u16)> = Vec::new();
                    for (slot, stack) in machine.input.iter().enumerate() {
                        if acc == 0 {
                            break;
                        }
                        let heat = fuel_heat(stack.item_id);
                        if heat == 0 || stack.count == 0 {
                            continue;
                        }
                        let unit_eu = fuel_joules(stack.item_id);
                        let id = stack.item_id;
                        let mut remaining = stack.count;
                        let mut n = 0u16;
                        while acc >= unit_eu && remaining > 0 && n < u16::MAX {
                            acc -= unit_eu;
                            remaining -= 1;
                            n += 1;
                        }
                        if n > 0 {
                            burned.push((slot, id, n));
                        }
                    }
                    for &(slot, item, count) in &burned {
                        deltas.push(SimDelta::energy_burn(pos, slot as i16, item, count));
                    }
                    self.gen_burn_acc.insert(pos, acc);
                }
            }
            self.total_eu_produced += production as u64;
            if let Some(node) = self.power_grid.get_node_mut(pos) {
                node.production = production;
            }
        }
        deltas
    }

    /// Heat-equivalent of the power-network deficit at `pos`: the network
    /// demand not covered by the OTHER producers of that network (this
    /// generator's own previous production is excluded — it is being
    /// recomputed). A generator with no deficit (satisfied grid, or no
    /// network at all) burns nothing.
    fn power_deficit_heat(&self, pos: BlockPos) -> u32 {
        let net = match self.power_grid.get_network(pos) {
            Some(n) => n,
            None => return 0,
        };
        let mut covered = 0u32;
        for &member in &net.members {
            if member == pos {
                continue;
            }
            if let Some(node) = self.power_grid.get_node(member) {
                covered = covered.saturating_add(node.production);
            }
        }
        let deficit = net.total_demand.saturating_sub(covered);
        // Ceil division: a partial EU deficit still burns one heat unit.
        deficit.div_ceil(EU_PER_FUEL_HEAT)
    }

    /// Time of day (0.0-1.0) — FFI factory_set_time_of_day (called by the
    /// C++ every step, from Environment::getTimeOfDayF).
    pub fn set_time_of_day(&mut self, time_of_day: f32) {
        self.time_of_day = time_of_day;
    }

    /// DiscoverOre milestone: an ore was mined (drop collected — phase 6,
    /// engine-side mining).
    pub fn note_ore_mined(&mut self, ore_item_id: u16) {
        self.discovered_ores.insert(ore_item_id);
    }

    /// F10 step 5: account `count` produced units of `item_id` — called by
    /// `factory_batch_commit_locked` for the committed recipe cycles of a
    /// durable batch (production accounting rides the ACTUAL batch results,
    /// never the hints). Feeds the ProduceItem milestone counters.
    pub fn note_item_produced(&mut self, item_id: u16, count: u64) {
        *self.total_produced.entry(item_id).or_insert(0) += count;
    }

    /// F07 manual-dig exhaustion (`factory_clear_miners_targeting_locked`):
    /// clear the target of every drill standing over `deposit_pos` (a drill at
    /// `deposit_pos + Y` targets the deposit below it). An exhausted deposit
    /// (initialized zero counter) stops all attached drills: their derived
    /// mirror target is cleared so they neither extract nor keep cycling on a
    /// dead deposit. Derived state only — the native counter stays the storage
    /// of record, so conservation holds regardless of this cleanup.
    pub fn clear_miners_targeting_deposit(&mut self, deposit_pos: BlockPos) {
        let miner_pos = BlockPos {
            x: deposit_pos.x,
            y: deposit_pos.y + 1,
            z: deposit_pos.z,
        };
        if let Some(machine) = self.machines.get_mut(&miner_pos) {
            if machine.machine_type == MachineType::Miner {
                machine.miner_target_item = 0;
                machine.miner_ore_remaining = 0;
            }
        }
    }

    /// BuildMachine milestone: a factory node was placed.
    pub fn note_node_built(&mut self, node_name: &str) {
        self.built_machines.insert(node_name.to_owned());
    }

    /// Phase 6: checks reached milestones and RETURNS the MilestoneReached
    /// deltas (broadcast in chat by the C++). Called in poll_deltas after
    /// production counting.
    ///
    /// F04 step 12: the milestone deltas are RETURNED (not pushed to the
    /// public queue) — poll_deltas appends them straight to its buffer, so
    /// no delta is pushed outside the generation-gated boundary. (They are
    /// one-shot chat messages, drained within the same poll call.)
    fn check_milestones(&mut self) -> Vec<SimDelta> {
        use crate::content::progression::{load_milestones, MilestoneCondition};

        let mut deltas: Vec<SimDelta> = Vec::new();
        for milestone in load_milestones() {
            if self.completed_milestones.contains(&milestone.id) {
                continue;
            }

            let reached = match milestone.condition {
                MilestoneCondition::DiscoverOre(ore_id) => self.discovered_ores.contains(&ore_id),
                MilestoneCondition::ProduceItem(item_id, count) => {
                    self.total_produced.get(&item_id).copied().unwrap_or(0) >= count as u64
                }
                MilestoneCondition::ProducePower(eu) => self.total_eu_produced >= eu,
                MilestoneCondition::BuildMachine(name) => self.built_machines.contains(name),
                // F10 functional sinks: inert until F18 (committed reactor EU)
                // and F19 (committed rocket launch) report actual results, so
                // ceiling 4 stays unreachable in F10. No placeholder nodes.
                MilestoneCondition::ReactorPower | MilestoneCondition::RocketLaunched => false,
            };

            if reached {
                self.completed_milestones.insert(milestone.id);
                deltas.push(SimDelta::milestone_reached(
                    milestone.id,
                    milestone.unlock.message.as_ptr(),
                ));
            }
        }
        deltas
    }

    // === F10 progression queries (rule-engine interface) ====================
    //
    // Thin wrappers over the content::progression rule engine bound to this
    // sim's completed-milestone state. These are the Rust side the C++ adapter
    // calls to refuse locked content (ENFORCED: the placement/craft/recipe
    // gates query them before any mutation — no C++ unlock parser or table).

    /// The current progression ceiling: the maximum `unlocks_up_to_tier` over
    /// completed milestones (0 if none). Rule M1 makes this order-independent.
    /// Consumed by the read-only tech-tree view and the enforcement gates.
    pub fn tech_ceiling(&self) -> u8 {
        crate::content::progression::tech_ceiling(&self.completed_milestones)
    }

    /// Whether a specific milestone has been completed. Drives the read-only
    /// tech-tree view (F10 step 7, via `build_tech_tree_formspec`).
    pub fn is_milestone_completed(&self, milestone_id: u8) -> bool {
        self.completed_milestones.contains(&milestone_id)
    }

    /// Test-only: complete a milestone directly, without gameplay events (the
    /// real path is check_milestones). Used by the Catch2 recipe-gate tests
    /// through `factory_test_complete_milestone` to raise the ceiling.
    pub fn test_complete_milestone(&mut self, milestone_id: u8) -> bool {
        if !crate::content::progression::load_milestones()
            .iter()
            .any(|m| m.id == milestone_id)
        {
            return false;
        }
        self.completed_milestones.insert(milestone_id);
        true
    }

    // === Guidance / quests (guidance plan G0/Q0) ==========================
    //
    // The quest book and the phase guidance view. Events are PUSHED by the
    // C++ bridge at the three core chokepoints (node placement F01/F03, node
    // dig F07, production F04) plus inventory/hand snapshots; the sim pull
    // counters (produced items, built machines, milestones) feed the sync.
    // Completions and guidance changes are RETURNED to the caller (the bridge
    // queues the chat/HUD/formspec delivery through the pending-queue pattern,
    // like milestone messages) — no delta-ABI surface is added.

    /// Push a bridge event and sync: returns the feat ids newly completed.
    pub fn quest_event(&mut self, player: &str, event: &QuestEvent) -> Vec<u16> {
        self.quests.push_event(player, event);
        let sources = QuestPullSources {
            produced: &self.total_produced,
            built_machines: &self.built_machines,
            completed_milestones: &self.completed_milestones,
        };
        let newly = self.quests.sync(player, &sources);
        for id in &newly {
            self.pending_quest_completions
                .push((player.to_string(), *id));
        }
        newly
    }

    /// Register a player in the quest book (join).
    pub fn guidance_join(&mut self, player: &str) {
        self.quest_join_player(player);
        // T0.1: a (re)join starts a fresh feedback session — clear any
        // refusal reasons already delivered so the player is told again at
        // most once per reason in the new session.
        self.refusal_told.remove(player);
    }

    /// T0.1 refusal feedback: the static chat text for `reason` when this
    /// player has not been told it yet this session (marking it told), else
    /// `None`. Bounds delivery to one message per reason per player per
    /// session (no spam). An unknown reason fails closed to `None`.
    pub fn refusal_feedback(&mut self, player: &str, reason: u8) -> Option<&'static [u8]> {
        let text = guidance::refusal_text_cstr(reason);
        if text.is_empty() {
            return None; // unknown reason: fail closed
        }
        let told = self.refusal_told.entry(player.to_string()).or_default();
        if !told.insert(reason) {
            return None; // already delivered this session
        }
        Some(text)
    }

    /// The guidance view of a player (phase + objective progress).
    pub fn guidance_view(&self, player: &str) -> guidance::GuidanceView {
        let phase = guidance::phase_of(&self.completed_milestones);
        let completed = self.quests.completed(player);
        guidance::guidance_view(phase, &completed, &self.completed_milestones)
    }

    /// The quest book (held-item cross-check, tests).
    pub fn quest_book(&self) -> Option<&QuestBook> {
        Some(&self.quests)
    }

    /// The completed feat ids of a player (stable sorted order, recap list).
    pub fn quest_book_completed(&self, player: &str) -> Vec<u16> {
        self.quests.completed(player)
    }

    /// The feat table (titles for the guide-form recap list).
    pub fn quest_defs(&self) -> &[crate::content::quests::QuestDef] {
        self.quests.defs()
    }

    // === Machine ownership + access (guidance plan §6-ter) =================

    /// Set the machine owner (the placing player; empty = unowned).
    pub fn set_machine_owner(&mut self, pos: BlockPos, owner: &str) -> bool {
        let Some(m) = self.machines.get_mut(&pos) else {
            return false;
        };
        // A redundant set is a no-op: the bridge retries pending owner
        // assignments every poll, and bumping on those would chronically
        // invalidate in-flight ticks.
        if m.owner == owner {
            return true;
        }
        m.owner = owner.to_string();
        self.bump_generation();
        true
    }

    /// Set the machine access level for others (owner-set).
    pub fn set_machine_access(&mut self, pos: BlockPos, access: machine::MachineAccess) -> bool {
        let Some(m) = self.machines.get_mut(&pos) else {
            return false;
        };
        if m.access == access {
            return true;
        }
        m.access = access;
        self.bump_generation();
        true
    }

    /// The machine owner (empty string = unowned / unknown).
    pub fn machine_owner(&self, pos: BlockPos) -> String {
        self.machines
            .get(&pos)
            .map(|m| m.owner.clone())
            .unwrap_or_default()
    }

    /// Whether `player` may OPERATE the machine at `pos` (owner or All).
    pub fn machine_access_allows_modify(&self, pos: BlockPos, player: &str) -> bool {
        let Some(m) = self.machines.get(&pos) else {
            return false;
        };
        match m.access {
            machine::MachineAccess::All => true,
            machine::MachineAccess::Read => false,
            machine::MachineAccess::Private => m.owner == player && !player.is_empty(),
        }
    }

    /// Whether `player` may SEE the formspec of the machine at `pos`.
    pub fn machine_access_allows_view(&self, pos: BlockPos, player: &str) -> bool {
        let Some(m) = self.machines.get(&pos) else {
            return true;
        };
        match m.access {
            machine::MachineAccess::All => true,
            machine::MachineAccess::Read => true,
            machine::MachineAccess::Private => m.owner == player && !player.is_empty(),
        }
    }

    // === Production credit (guidance plan §6-ter attribution) ==============

    /// Credit the production that happened since the last call: diff the
    /// produced counters, attribute each diff item to the owner of a powered
    /// machine that can produce it (deterministic heuristic; first match
    /// wins), fall back to every joined player for unowned/unknown. Returns
    /// the number of completions queued for the bridge to drain.
    pub fn credit_production(&mut self) -> u32 {
        let mut diff: Vec<(u16, u64)> = self
            .total_produced
            .iter()
            .filter(|(id, total)| **total > *self.last_credited_produced.get(*id).unwrap_or(&0))
            .map(|(id, total)| {
                (
                    *id,
                    total - self.last_credited_produced.get(id).unwrap_or(&0),
                )
            })
            .collect();
        // Deterministic delivery order: HashMap iteration order must never
        // leak into quest completion ordering.
        diff.sort_by_key(|(id, _)| *id);
        self.last_credited_produced = self.total_produced.clone();
        let mut queued = 0;
        for (item, _count) in diff {
            // Attribute to the owner of a powered machine whose recipe outputs
            // the item; unowned/unknown falls back to every joined player.
            let mut owners: Vec<String> = Vec::new();
            for machine in self.machines.values() {
                if !machine.has_power {
                    continue;
                }
                let produces = machine.recipe_id != u16::MAX
                    && self
                        .recipes
                        .get(machine.recipe_id)
                        .map(|r| r.outputs.iter().any(|o| o.item == item))
                        .unwrap_or(false);
                if produces && !machine.owner.is_empty() {
                    owners.push(machine.owner.clone());
                }
            }
            owners.sort();
            owners.dedup();
            let mut targets: Vec<String> = if owners.is_empty() {
                self.joined_players.iter().cloned().collect()
            } else {
                owners
            };
            targets.sort();
            for player in targets {
                let sources = QuestPullSources {
                    produced: &self.total_produced,
                    built_machines: &self.built_machines,
                    completed_milestones: &self.completed_milestones,
                };
                for id in self.quests.sync(&player, &sources) {
                    self.pending_quest_completions.push((player.clone(), id));
                    queued += 1;
                }
            }
        }
        queued
    }

    /// Drain the queued quest completions (bridge chat delivery).
    pub fn quest_drain_completions(&mut self) -> Vec<(String, u16)> {
        std::mem::take(&mut self.pending_quest_completions)
    }

    /// Register a joined player (guidance fallback attribution).
    pub fn quest_join_player(&mut self, player: &str) {
        self.joined_players.insert(player.to_string());
        self.quests.join(player);
    }

    /// Rule U1: is this item unlocked at the current ceiling? (tier 0 items and
    /// `tier <= ceiling` are unlocked; unknown ids fail closed.)
    pub fn is_item_unlocked(&self, item_id: u16) -> bool {
        crate::content::progression::item_unlocked(item_id, self.tech_ceiling())
    }

    /// Rule U2 (item part): is this recipe unlocked at the current ceiling?
    /// Every used item input/output must be unlocked; fluid requirements are
    /// the F11 fluid network's concern.
    pub fn is_recipe_unlocked(&self, recipe_id: u16) -> bool {
        let Some(recipe) = self.recipes.get(recipe_id) else {
            return false;
        };
        let ceiling = self.tech_ceiling();
        let ids: Vec<u16> = recipe
            .inputs
            .iter()
            .chain(recipe.outputs.iter())
            .filter(|s| s.is_used())
            .map(|s| s.item)
            .collect();
        crate::content::progression::recipe_items_unlocked(&ids, ceiling)
    }

    // UI accessors (phase 5: formspecs)

    /// Machine at a position.
    pub fn get_machine(&self, pos: BlockPos) -> Option<&Machine> {
        self.machines.get(&pos)
    }

    /// Recipe registry (to list the available recipes).
    pub fn recipes(&self) -> &RecipeRegistry {
        &self.recipes
    }

    /// Production of the power node at this position (generator UI).
    pub fn power_production_at(&self, pos: BlockPos) -> u32 {
        self.power_grid
            .get_node(pos)
            .map(|n| n.production)
            .unwrap_or(0)
    }

    /// The coal generator's burn accumulator at `pos`: the EU accumulated
    /// toward consuming the next fuel unit (the paced-burn remainder, always
    /// below the unit's joule value). The generator formspec's burn-progress
    /// bar reads it — the bar fills as the accumulator climbs toward the next
    /// unit and re-arms each time a unit burns (game design 2026-12-30).
    pub fn gen_burn_accumulator(&self, pos: BlockPos) -> u32 {
        self.gen_burn_acc.get(&pos).copied().unwrap_or(0)
    }

    /// Total EU produced so far — the ProducePower milestone counter (F05).
    /// The milestone check reads the field directly; this accessor exists for
    /// the tests and the C++ generator UI, so it is not called within the lib
    /// build (hence the targeted allow).
    #[allow(dead_code)]
    pub fn total_eu_produced(&self) -> u64 {
        self.total_eu_produced
    }

    /// State of a fluid node: (type, volume, capacity) — phase 5 UI.
    pub fn fluid_state_at(&self, pos: BlockPos) -> Option<(FluidType, u32, u32)> {
        self.fluid_grid
            .get_node(pos)
            .map(|n| (n.fluid_type, n.volume, n.capacity))
    }

    /// Writes the given stacks into a machine's authoritative inventories
    /// (slots beyond the provided slice are emptied). Returns false if the
    /// machine does not exist.
    ///
    /// Consumers: the test-only seed FFI entry (the C++ tests seed machine
    /// state for the batch runs) and the sim tests. The production
    /// native→sim sync direction is retired (inventory-rust-authority
    /// amendment A1): container content is decided by the Rust store —
    /// routed player actions and drained batches — and the native lists are
    /// transport mirrors rebuilt from it.
    ///
    /// Generation rule: a real divergence bumps; a no-op write does not
    /// (the former ~2 Hz refresh rationale — the bump rule itself survives
    /// with the seed consumers).
    pub fn seed_machine_inventories(
        &mut self,
        pos: BlockPos,
        input: &[ItemStack],
        output: &[ItemStack],
    ) -> bool {
        let Some(machine) = self.machines.get_mut(&pos) else {
            return false;
        };
        // The ~2 Hz formspec refresh syncs every open machine UNCONDITIONALLY
        // — bumping on every sync would invalidate the in-flight worker tick
        // ~2x per second per open formspec and chronically drop its results
        // (the steam-spike stall: the gated boil hints never reached the
        // batch). The sync is a native→mirror reconciliation: when the mirror
        // already carries the native state the reconciliation is a no-op —
        // skip the bump (nothing mutated, no tick needs invalidating). A real
        // divergence (the player moved items natively, a fuel projection ahead
        // of the native store) still bumps: the worker snapshot was frozen
        // against the old mirror.
        let mut changed = false;
        for (i, slot) in machine.input.iter_mut().enumerate() {
            let native = input.get(i).copied().unwrap_or(ItemStack::EMPTY);
            if *slot != native {
                *slot = native;
                changed = true;
            }
        }
        for (i, slot) in machine.output.iter_mut().enumerate() {
            let native = output.get(i).copied().unwrap_or(ItemStack::EMPTY);
            if *slot != native {
                *slot = native;
                changed = true;
            }
        }
        if changed {
            self.bump_generation();
        }
        true
    }

    /// Applies a recipe selection by index (0-based) in the list of recipes
    /// compatible with the machine type (textlist UI).
    /// Returns false if the machine/index is invalid.
    pub fn apply_recipe_index(&mut self, pos: BlockPos, index: usize) -> bool {
        let machine_type = match self.machines.get(&pos) {
            Some(machine) => machine.machine_type,
            None => return false,
        };
        let available: Vec<u16> = self
            .recipes
            .all()
            .iter()
            .filter(|r| r.machine_type == machine_type)
            .map(|r| r.id)
            .collect();
        match available.get(index) {
            Some(&recipe_id) => self.set_machine_recipe(pos, recipe_id),
            None => false,
        }
    }

    // === F08 persistence wiring (section capture/restore) ====================
    //
    // The snapshot sections (§4.3) are the canonical wire form of the
    // Rust-owned simulation state. `capture_persistence_sections` maps the
    // live state into them; `restore_persistence_sections` applies them back
    // after restart. Ordering contract (guide 11a F08 §5 step 8): recovery
    // runs BEFORE new mutations, and the engine re-adds placed nodes through
    // its own load path — restore merges into that state and native node
    // configuration wins (only Rust-owned fields are applied).

    /// The current generation (F04): incremented on every external mutation;
    /// the batch boundary stamps it into the journal records.
    pub fn current_generation(&self) -> u64 {
        self.current_generation
    }

    /// Advance the durable high-water (monotonic: never decreases).
    pub fn note_intents_completed(&mut self, highest: u64) {
        self.next_intent_id = self.next_intent_id.max(highest);
        // The allocation high-water can never fall behind the completed
        // high-water: an id below it is a replay (status 6), never issuable.
        self.intent_alloc_high_water = self.intent_alloc_high_water.max(highest);
    }

    /// The durable completed/replay high-water (roadmap §6.4).
    pub fn completed_intent_high_water(&self) -> u64 {
        self.next_intent_id
    }

    /// The session-scoped intent ALLOCATION high-water (roadmap §6.4): the
    /// next id the batch may issue. An explicit intent id at/above it is
    /// invalid (never issued).
    pub fn intent_alloc_high_water(&self) -> u64 {
        self.intent_alloc_high_water.max(self.next_intent_id)
    }

    /// Allocate one monotonic transfer intent id from the session ALLOCATION
    /// high-water (roadmap §6.4, guide 11a F04 §4). Called by the drained-batch
    /// prepare under the Rust lock. The allocation high-water is session-scoped
    /// (never persisted); after a restart it rebuilds from the recovered
    /// durable `next_intent_id`. Checked overflow refuses issuance (None) —
    /// the caller fails the batch read-only, never wrapping around.
    pub fn allocate_intent_id(&mut self) -> Option<u64> {
        // The allocation high-water never trails the completed high-water.
        self.intent_alloc_high_water = self.intent_alloc_high_water.max(self.next_intent_id);
        let id = self.intent_alloc_high_water;
        self.intent_alloc_high_water = self.intent_alloc_high_water.checked_add(1)?;
        Some(id)
    }

    /// Capture the Rust-owned sections (§4.3) of the live state. Sections 1–5
    /// and 7 carry live state; section 6 (statistics) is captured empty until
    /// F17 lands the statistics state — the format is exercised now so the
    /// snapshot layout is final.
    pub fn capture_persistence_sections(
        &self,
    ) -> Result<Vec<persistence::snapshot_payload::SectionData>, persistence::PersistenceError>
    {
        use persistence::sections::{
            BeltItemRecord, BeltRecord, BeltsLogisticsSection, ContainerListRecord,
            ContainerRecord, ContainersSection, FluidRecord, FluidSection, LogisticsRecord,
            MachineRecord, MachinesSection, NextIntentIdSection, PlayerInventoriesSection,
            PlayerInventoryRecord, PlayerListRecord, PowerRecord, PowerSection, ProgressionSection,
            SlotRecord, StatisticsSection, PLAYER_INVENTORIES_SECTION_VERSION,
        };
        use persistence::snapshot_payload::{
            SectionData, SECTION_BELTS_LOGISTICS, SECTION_CONTAINERS, SECTION_FLUID,
            SECTION_MACHINE_OWNERS, SECTION_MACHINE_PROGRESS, SECTION_NEXT_INTENT_ID,
            SECTION_PLAYER_INVENTORIES, SECTION_POWER, SECTION_PROGRESSION, SECTION_QUESTS,
            SECTION_STATISTICS,
        };

        let mut sections = Vec::new();

        // Section 1: machines (durable fields; transient power state is
        // recomputed by the solver and never persisted).
        let machines: Vec<MachineRecord> = self
            .machines
            .values()
            .map(|m| MachineRecord {
                x: m.pos.x,
                y: m.pos.y,
                z: m.pos.z,
                machine_type: m.machine_type as u32,
                state: m.state as u32,
                progress: m.progress,
                recipe_id: m.recipe_id,
                input: m.input.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
                output: m.output.map(|s| SlotRecord {
                    item_id: s.item_id,
                    count: s.count,
                    wear: s.wear,
                }),
                miner_target_item: m.miner_target_item,
                miner_ore_remaining: m.miner_ore_remaining,
                miner_ore_purity: m.miner_ore_purity,
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_MACHINE_PROGRESS,
            version: persistence::sections::MACHINES_SECTION_VERSION,
            bytes: MachinesSection { machines }.canonical_bytes()?,
        });

        // Section 10: container content — the Rust-authoritative store for
        // the non-machine `has_inventory` nodes (inventory-rust-authority
        // amendment A1). The native NodeMetadata inventories of these nodes
        // are transport mirrors rebuilt from this section, never a second
        // authority.
        let containers: Vec<ContainerRecord> = self
            .containers
            .iter()
            .map(|(pos, container)| ContainerRecord {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                lists: container
                    .lists
                    .iter()
                    .map(|list| ContainerListRecord {
                        name: list.name.clone(),
                        slots: list
                            .slots
                            .iter()
                            .map(|s| SlotRecord {
                                item_id: s.item_id,
                                count: s.count,
                                wear: s.wear,
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_CONTAINERS,
            version: persistence::sections::CONTAINERS_SECTION_VERSION,
            bytes: ContainersSection { containers }.canonical_bytes()?,
        });

        // Section 11: player inventories — the Rust-authoritative player
        // content (inventory-rust-authority amendment A2). The engine's
        // RemotePlayer::inventory is the transport mirror; this section is
        // what survives the restart.
        let player_records: Vec<PlayerInventoryRecord> = self
            .player_inventories
            .iter()
            .map(|(key, inventory)| PlayerInventoryRecord {
                player_key: key.clone(),
                lists: inventory
                    .lists
                    .iter()
                    .map(|list| PlayerListRecord {
                        name: list.name.clone(),
                        slots: list
                            .slots
                            .iter()
                            .map(|s| SlotRecord {
                                item_id: s.item_id,
                                count: s.count,
                                wear: s.wear,
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_PLAYER_INVENTORIES,
            version: PLAYER_INVENTORIES_SECTION_VERSION,
            bytes: PlayerInventoriesSection {
                players: player_records,
            }
            .canonical_bytes()?,
        });

        // Section 2: belts + physical logistics in-transit state (native
        // configuration stays native).
        let belt_items = |items: &[BeltItem]| -> Vec<BeltItemRecord> {
            items
                .iter()
                .map(|i| BeltItemRecord {
                    item_id: i.item_id,
                    count: i.count,
                    progress: i.progress,
                })
                .collect()
        };
        let belts: Vec<BeltRecord> = self
            .belts
            .values()
            .map(|b| BeltRecord {
                x: b.pos.x,
                y: b.pos.y,
                z: b.pos.z,
                direction: b.direction as u8,
                items: belt_items(&b.items),
                speed: b.speed,
                capacity: b.capacity,
            })
            .collect();
        let logistics: Vec<LogisticsRecord> = self
            .logistics
            .nodes()
            .map(|n| LogisticsRecord {
                x: n.pos.x,
                y: n.pos.y,
                z: n.pos.z,
                logistics_type: n.logistics_type as u8,
                buffer: belt_items(&n.buffer),
                rr_counter: n.rr_counter,
                speed: n.speed,
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_BELTS_LOGISTICS,
            version: persistence::sections::BELTS_LOGISTICS_SECTION_VERSION,
            bytes: BeltsLogisticsSection { belts, logistics }.canonical_bytes()?,
        });

        // Section 3: power charge (battery state only; connectivity and
        // production are derived/configuration and rebuilt).
        let power_nodes: Vec<PowerRecord> = self
            .power_grid
            .nodes()
            .map(|n| PowerRecord {
                x: n.pos.x,
                y: n.pos.y,
                z: n.pos.z,
                node_type: n.node_type as u8,
                charge: n.charge,
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_POWER,
            version: persistence::sections::POWER_SECTION_VERSION,
            bytes: PowerSection { nodes: power_nodes }.canonical_bytes()?,
        });

        // Section 4: fluid contents (type/volume/temperature only).
        let fluid_nodes: Vec<FluidRecord> = self
            .fluid_grid
            .nodes()
            .map(|n| FluidRecord {
                x: n.pos.x,
                y: n.pos.y,
                z: n.pos.z,
                fluid_type: n.fluid_type as u8,
                volume: n.volume,
                temperature: n.temperature,
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_FLUID,
            version: persistence::sections::FLUID_SECTION_VERSION,
            bytes: FluidSection { nodes: fluid_nodes }.canonical_bytes()?,
        });

        // Section 5: progression (milestones + counters; the unlock ceiling
        // is derived, never stored).
        let progression = ProgressionSection {
            completed_milestones: self.completed_milestones.iter().copied().collect(),
            discovered_ores: self.discovered_ores.iter().copied().collect(),
            built_machines: self.built_machines.iter().cloned().collect(),
            total_produced: self.total_produced.iter().map(|(&k, &v)| (k, v)).collect(),
            total_eu_produced: self.total_eu_produced,
        };
        sections.push(SectionData {
            section_id: SECTION_PROGRESSION,
            version: persistence::sections::PROGRESSION_SECTION_VERSION,
            bytes: progression.canonical_bytes()?,
        });

        // Section 8: per-player quest/feat state (guidance plan §6-bis).
        let quest_records: Vec<persistence::sections::QuestRecord> = self
            .quests
            .players()
            .map(|(name, state)| persistence::sections::QuestRecord {
                player: name.to_string(),
                held: state.held,
                pushed: state
                    .pushed
                    .iter()
                    .map(|(&id, &value)| (id, value))
                    .collect(),
                completed: state.completed.iter().copied().collect(),
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_QUESTS,
            version: persistence::sections::QUESTS_SECTION_VERSION,
            bytes: persistence::sections::QuestsSection {
                quests: quest_records,
            }
            .canonical_bytes()?,
        });

        // Section 9: machine ownership + access (guidance plan §6-ter).
        let owner_records: Vec<persistence::sections::MachineOwnerRecord> = self
            .machines
            .values()
            .filter(|m| !m.owner.is_empty() || m.access != Default::default())
            .map(|m| persistence::sections::MachineOwnerRecord {
                x: m.pos.x,
                y: m.pos.y,
                z: m.pos.z,
                owner: m.owner.clone(),
                access: m.access as u8,
            })
            .collect();
        sections.push(SectionData {
            section_id: SECTION_MACHINE_OWNERS,
            version: persistence::sections::MACHINE_OWNERS_SECTION_VERSION,
            bytes: persistence::sections::MachineOwnersSection {
                machines: owner_records,
            }
            .canonical_bytes()?,
        });

        // Section 6: statistics — empty until F17 lands the statistics state.
        sections.push(SectionData {
            section_id: SECTION_STATISTICS,
            version: persistence::sections::STATISTICS_SECTION_VERSION,
            bytes: StatisticsSection::default().canonical_bytes()?,
        });

        // Section 7: the durable intent high-water.
        sections.push(SectionData {
            section_id: SECTION_NEXT_INTENT_ID,
            version: persistence::sections::NEXT_INTENT_SECTION_VERSION,
            bytes: NextIntentIdSection {
                next_intent_id: self.next_intent_id,
            }
            .canonical_bytes()?,
        });

        Ok(sections)
    }

    /// Apply restored sections after restart (guide 11a F08 §5 step 8). Merge
    /// semantics: records overwrite the Rust-owned fields of live nodes and
    /// create machines/belts that the engine load path has not (yet) added;
    /// logistics/power/fluid records for nodes that are not live are skipped
    /// (their configuration is native and arrives through the engine load
    /// path — restore never fabricates configuration). An unknown section id
    /// is a format violation (fail closed), never a silent skip.
    pub fn restore_persistence_sections(
        &mut self,
        sections: &[persistence::snapshot_payload::SectionData],
    ) -> Result<PersistenceRestoreReport, persistence::PersistenceError> {
        use persistence::sections::{
            BeltsLogisticsSection, ContainersSection, FluidSection, MachinesSection,
            NextIntentIdSection, PlayerInventoriesSection, PowerSection, ProgressionSection,
            StatisticsSection,
        };
        use persistence::snapshot_payload::{
            SECTION_BELTS_LOGISTICS, SECTION_CONTAINERS, SECTION_FLUID, SECTION_MACHINE_OWNERS,
            SECTION_MACHINE_PROGRESS, SECTION_NEXT_INTENT_ID, SECTION_PLAYER_INVENTORIES,
            SECTION_POWER, SECTION_PROGRESSION, SECTION_QUESTS, SECTION_STATISTICS,
        };

        let mut report = PersistenceRestoreReport::default();
        for section in sections {
            match section.section_id {
                SECTION_MACHINE_PROGRESS => {
                    let machines = MachinesSection::from_canonical_bytes(&section.bytes)?;
                    for record in machines.machines {
                        let (Some(machine_type), Some(state)) = (
                            machine_type_from_u32(record.machine_type),
                            machine_state_from_u32(record.state),
                        ) else {
                            // Fail closed on unknown discriminants.
                            report.machines_skipped += 1;
                            continue;
                        };
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        let input: [ItemStack; 4] = record.input.map(|slot| ItemStack {
                            item_id: slot.item_id,
                            count: slot.count,
                            wear: slot.wear,
                        });
                        let output: [ItemStack; 4] = record.output.map(|slot| ItemStack {
                            item_id: slot.item_id,
                            count: slot.count,
                            wear: slot.wear,
                        });
                        if let Some(machine) = self.machines.get_mut(&pos) {
                            machine.state = state;
                            machine.progress = record.progress;
                            machine.recipe_id = record.recipe_id;
                            machine.input = input;
                            machine.output = output;
                            machine.miner_target_item = record.miner_target_item;
                            machine.miner_ore_remaining = record.miner_ore_remaining;
                            machine.miner_ore_purity = record.miner_ore_purity;
                            // A restored record is a committed state: it never
                            // carries a pending (uncommitted) cycle.
                            machine.cycle_pending = false;
                            machine.cycle_pending_ticks = 0;
                            report.machines_applied += 1;
                        } else {
                            let mut machine = Machine::new(pos, machine_type);
                            machine.state = state;
                            machine.progress = record.progress;
                            machine.recipe_id = record.recipe_id;
                            machine.input = input;
                            machine.output = output;
                            machine.miner_target_item = record.miner_target_item;
                            machine.miner_ore_remaining = record.miner_ore_remaining;
                            machine.miner_ore_purity = record.miner_ore_purity;
                            self.insert_restored_machine(machine);
                            report.machines_created += 1;
                        }
                    }
                    self.rebuild_chunk_indexes();
                }
                SECTION_CONTAINERS => {
                    let containers = ContainersSection::from_canonical_bytes(&section.bytes)?;
                    for record in containers.containers {
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        let mut container = Container::new();
                        for list_record in record.lists {
                            let mut slots = Vec::with_capacity(list_record.slots.len());
                            for s in list_record.slots {
                                slots.push(ItemStack {
                                    item_id: s.item_id,
                                    count: s.count,
                                    wear: s.wear,
                                });
                            }
                            container.lists.push(ContainerList {
                                name: list_record.name,
                                slots,
                            });
                        }
                        // Complete poststate: idempotent overwrite, never
                        // duplication (the §4.6 delta rule).
                        self.containers.insert(pos, container);
                        report.containers_applied += 1;
                    }
                }
                SECTION_PLAYER_INVENTORIES => {
                    let player_inventories =
                        PlayerInventoriesSection::from_canonical_bytes(&section.bytes)?;
                    for record in player_inventories.players {
                        let mut inventory = PlayerInventory::new();
                        for list_record in record.lists {
                            let mut slots = Vec::with_capacity(list_record.slots.len());
                            for s in list_record.slots {
                                slots.push(ItemStack {
                                    item_id: s.item_id,
                                    count: s.count,
                                    wear: s.wear,
                                });
                            }
                            inventory.lists.push(PlayerList {
                                name: list_record.name,
                                slots,
                            });
                        }
                        // Complete poststate: idempotent overwrite, never
                        // duplication (the §4.6 delta rule).
                        self.player_inventories.insert(record.player_key, inventory);
                        report.player_inventories_applied += 1;
                    }
                }
                SECTION_BELTS_LOGISTICS => {
                    let belts_logistics =
                        BeltsLogisticsSection::from_canonical_bytes(&section.bytes)?;
                    for record in belts_logistics.belts {
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        let Some(direction) = belt_direction_from_u8(record.direction) else {
                            continue;
                        };
                        let items: Vec<BeltItem> = record
                            .items
                            .iter()
                            .map(|i| BeltItem {
                                item_id: i.item_id,
                                count: i.count,
                                progress: i.progress,
                            })
                            .collect();
                        if let Some(belt) = self.belts.get_mut(&pos) {
                            belt.direction = direction;
                            belt.items = items;
                            belt.speed = record.speed;
                            belt.capacity = record.capacity;
                            report.belts_applied += 1;
                        } else {
                            let mut belt = Belt::new(pos, direction, record.speed);
                            belt.items = items;
                            belt.capacity = record.capacity;
                            self.belts.insert(pos, belt);
                            report.belts_created += 1;
                        }
                    }
                    for record in belts_logistics.logistics {
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        if let Some(node) = self.logistics.get_node_mut(pos) {
                            node.buffer = record
                                .buffer
                                .iter()
                                .map(|i| BeltItem {
                                    item_id: i.item_id,
                                    count: i.count,
                                    progress: i.progress,
                                })
                                .collect();
                            node.rr_counter = record.rr_counter;
                            node.speed = record.speed;
                            report.logistics_applied += 1;
                        } else {
                            // Configuration (output directions, sorter/
                            // splitter config) is native; never fabricated.
                            report.logistics_skipped += 1;
                        }
                    }
                    self.rebuild_chunk_indexes();
                }
                SECTION_POWER => {
                    let power = PowerSection::from_canonical_bytes(&section.bytes)?;
                    for record in power.nodes {
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        if let Some(node) = self.power_grid.get_node_mut(pos) {
                            // Native capacity is authoritative: clamp.
                            node.charge = record.charge.min(node.capacity);
                            report.power_applied += 1;
                        } else {
                            report.power_skipped += 1;
                        }
                    }
                }
                SECTION_FLUID => {
                    let fluid = FluidSection::from_canonical_bytes(&section.bytes)?;
                    for record in fluid.nodes {
                        let pos = BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        };
                        let Some(fluid_type) = fluid_type_from_u8(record.fluid_type) else {
                            report.fluid_skipped += 1;
                            continue;
                        };
                        if let Some(node) = self.fluid_grid.get_node_mut(pos) {
                            node.volume = record.volume.min(node.capacity);
                            node.temperature = record.temperature;
                            node.fluid_type = fluid_type;
                            report.fluid_applied += 1;
                        } else {
                            report.fluid_skipped += 1;
                        }
                    }
                }
                SECTION_PROGRESSION => {
                    let progression = ProgressionSection::from_canonical_bytes(&section.bytes)?;
                    self.completed_milestones =
                        progression.completed_milestones.into_iter().collect();
                    self.discovered_ores = progression.discovered_ores.into_iter().collect();
                    self.built_machines = progression.built_machines.into_iter().collect();
                    self.total_produced = progression
                        .total_produced
                        .into_iter()
                        .collect::<HashMap<u16, u64>>();
                    self.total_eu_produced = progression.total_eu_produced;
                    report.progression_applied = true;
                }
                SECTION_MACHINE_OWNERS => {
                    let owners = persistence::sections::MachineOwnersSection::from_canonical_bytes(
                        &section.bytes,
                    )?;
                    for record in owners.machines {
                        let access =
                            machine::MachineAccess::from_u8(record.access).unwrap_or_default();
                        if let Some(machine) = self.machines.get_mut(&BlockPos {
                            x: record.x,
                            y: record.y,
                            z: record.z,
                        }) {
                            machine.owner = record.owner;
                            machine.access = access;
                        }
                    }
                }
                SECTION_QUESTS => {
                    let quests =
                        persistence::sections::QuestsSection::from_canonical_bytes(&section.bytes)?;
                    for record in quests.quests {
                        let mut state = QuestState {
                            held: record.held,
                            pushed: record.pushed.into_iter().collect::<HashMap<u16, u32>>(),
                            completed: record.completed.into_iter().collect(),
                        };
                        let _ = &mut state;
                        self.quests.insert_state(&record.player, state);
                    }
                    report.quests_applied = true;
                }
                SECTION_STATISTICS => {
                    // F17 owns the live statistics state; the section is
                    // decoded and validated now so the format is final.
                    let _statistics = StatisticsSection::from_canonical_bytes(&section.bytes)?;
                    report.statistics_validated = true;
                }
                SECTION_NEXT_INTENT_ID => {
                    let section_data = NextIntentIdSection::from_canonical_bytes(&section.bytes)?;
                    self.next_intent_id = self.next_intent_id.max(section_data.next_intent_id);
                    report.next_intent_id = self.next_intent_id;
                }
                _ => {
                    // Reserved ids emit no payloads in v1; an unknown id in a
                    // snapshot is a format violation (fail closed).
                    return Err(persistence::PersistenceError::BadHeader);
                }
            }
        }
        // Invalidate any in-flight async tick results (a restore is an
        // external mutation like any other).
        if report.machines_applied
            + report.machines_created
            + report.belts_applied
            + report.belts_created
            + report.logistics_applied
            + report.progression_applied as usize
            > 0
        {
            self.bump_generation();
        }
        Ok(report)
    }

    /// Insert a machine created during restore with the same power-grid
    /// coupling as `add_machine` (the block-load path may not have run for
    /// it yet).
    fn insert_restored_machine(&mut self, machine: Machine) {
        let pos = machine.pos;
        if machine.machine_type == MachineType::Generator {
            // F05/6.4: the coal generator's power node starts at zero and is
            // fuel-driven (update_coal_generators).
            self.coal_generators.insert(pos);
            let mut node = PowerNode::new_dynamic_generator(pos, GENERATOR_PRODUCTION_EU);
            node.production = 0;
            self.power_grid.add_node(node);
        } else {
            self.power_grid
                .add_node(PowerNode::new_consumer(pos, machine.power_draw));
        }
        self.machines.insert(pos, machine);
    }

    // === F04/F08 drained-batch substrate: RecipeCycleOperation dry run =====
    //
    // `dry_run_cycle` revalidates a cycle-completion hint against the current
    // machine state WITHOUT mutating: it mirrors `tick_process`'s validation
    // (distinct input slots, count-aware output reservation against the real
    // registry stack limits) and returns the validated poststate plus the
    // native inventory writes it implies. The batch boundary (guide 11a §0.3)
    // prepares this plan durably before any native apply; expected refusals
    // (NoInput/OutputFull) are part of the computed poststate, never native
    // success claims. Miner extraction is NOT part of this operation (F07
    // owns the native deposit counter semantics).

    /// Dry-run one recipe-cycle completion at `pos` (no mutation).
    pub fn dry_run_cycle(&self, pos: BlockPos) -> CycleDryRun {
        use crate::sim::persistence::operation_results::{
            OP_STATUS_APPLIED, OP_STATUS_INVALID, OP_STATUS_REFUSED_NO_FLUID,
            OP_STATUS_REFUSED_NO_INPUT, OP_STATUS_REFUSED_NO_POWER, OP_STATUS_REFUSED_OUTPUT_FULL,
        };

        let Some(machine) = self.machines.get(&pos) else {
            return CycleDryRun {
                status: OP_STATUS_INVALID,
                poststate: None,
            };
        };
        // Miner cycles go through F07's native deposit semantics, not this
        // operation.
        if machine.machine_type == MachineType::Miner {
            return CycleDryRun {
                status: OP_STATUS_INVALID,
                poststate: None,
            };
        }
        if machine.recipe_id == u16::MAX {
            return CycleDryRun {
                status: OP_STATUS_REFUSED_NO_INPUT,
                poststate: None,
            };
        }
        let recipe = match self.recipes.get(machine.recipe_id) {
            Some(r) => r,
            None => {
                return CycleDryRun {
                    status: OP_STATUS_REFUSED_NO_INPUT,
                    poststate: None,
                }
            }
        };

        // F11 cycle-commit contract, deterministic outcome order: stale /
        // invalid first, then NoInput (reset progress to 0), NoPower (hold),
        // NoFluid (hold at time_ticks), OutputFull (hold at time_ticks).
        // Everything is revalidated against the machine's current state
        // BEFORE anything is consumed: an expected refusal consumes nothing
        // and creates nothing.
        if !machine::inputs_satisfied(&machine.input, recipe) {
            return CycleDryRun {
                status: OP_STATUS_REFUSED_NO_INPUT,
                poststate: None,
            };
        }
        if !machine.has_power && machine.power_draw > 0 {
            return CycleDryRun {
                status: OP_STATUS_REFUSED_NO_POWER,
                poststate: None,
            };
        }
        // Wave-1 executability: a fluid recipe is content-valid but NOT
        // executable (never a waterless fallback) — hold at time_ticks.
        if !recipe.executable_wave1() {
            return CycleDryRun {
                status: OP_STATUS_REFUSED_NO_FLUID,
                poststate: None,
            };
        }
        // The temporary 4x4 adapter payload: an oversized recipe is a typed
        // rejection, never a truncation.
        if recipe.payload_inputs().is_none() || recipe.payload_outputs().is_none() {
            return CycleDryRun {
                status: OP_STATUS_INVALID,
                poststate: None,
            };
        }
        // Outputs: reserve room for ALL outputs (aggregated, count-aware,
        // registry ceilings) BEFORE consuming the inputs.
        let post_output = match machine::reserve_outputs(&machine.output, recipe) {
            Ok(post) => post,
            Err(()) => {
                return CycleDryRun {
                    status: OP_STATUS_REFUSED_OUTPUT_FULL,
                    poststate: None,
                };
            }
        };

        // The cycle completes: consume the exact aggregated inputs (slot
        // order, saturating) and produce every output in the poststate.
        let mut post_input = machine.input;
        for &(item, count) in recipe.aggregated_inputs() {
            let mut remaining = count;
            for stack in post_input.iter_mut() {
                if remaining == 0 {
                    break;
                }
                if stack.item_id == item {
                    let take = (stack.count as u32).min(remaining);
                    stack.count -= take as u16;
                    remaining -= take;
                    if stack.count == 0 {
                        *stack = ItemStack::EMPTY;
                    }
                }
            }
        }

        let input_slots =
            std::array::from_fn(|i| (i as u32, post_input[i].item_id, post_input[i].count));
        let output_slots =
            std::array::from_fn(|i| (i as u32, post_output[i].item_id, post_output[i].count));
        CycleDryRun {
            status: OP_STATUS_APPLIED,
            poststate: Some(CyclePoststate {
                input: post_input,
                output: post_output,
                state: MachineState::Running,
                progress: 0,
                input_slots,
                output_slots,
            }),
        }
    }

    /// F07: dry-run one drill extraction against the NATIVE deposit state
    /// (the finite-counter storage of record). Pure rule: it mutates neither
    /// the native stores nor the simulation — the drained batch applies the
    /// returned poststate under `SimWriteTransaction` and commits only the
    /// actual durable result.
    ///
    /// `deposit_ore_name` is the canonical base ore node below the drill (the
    /// caller resolves it from the native `ore_type` metadata). `native`
    /// carries the four deposit metadata fields (each `None` = absent),
    /// classified through the single `deposit_amount_from_metadata` authority.
    ///
    /// Scope (WP4 conservation core): an `Initialized` deposit is decremented
    /// by `DRILL_YIELD_UNITS` with a count-aware full-output reservation; an
    /// `Uninitialized` or `Invalid` native state is refused fail-closed (no
    /// fabrication, no clamp). The first-use atomic initialization, the
    /// node→stone transition and the explicit clear-all are documented
    /// fast-follows (guide 11a F07; the node transition needs an engine
    /// content id Rust does not own).
    ///
    /// Conservation: a successful extraction decrements the native counter by
    /// exactly the yield and produces exactly the yield raw items. The batch
    /// processes two miners on one deposit sequentially against a shared
    /// poststate, so the counter is never spent twice.
    pub fn dry_run_miner_extract(
        &self,
        miner_pos: BlockPos,
        deposit_ore_name: &str,
        native: &NativeDepositState,
    ) -> MinerExtractDryRun {
        use crate::content::ores::{
            deposit_amount_from_metadata, parse_ore_identity, DepositAmount, DRILL_YIELD_UNITS,
        };
        use crate::sim::persistence::operation_results::{
            OP_STATUS_APPLIED, OP_STATUS_INVALID, OP_STATUS_REFUSED_NO_INPUT,
            OP_STATUS_REFUSED_OUTPUT_FULL,
        };

        let refuse = |status| MinerExtractDryRun {
            status,
            poststate: None,
        };

        // The machine must exist, be a drill, and have a deposit target.
        let Some(machine) = self.machines.get(&miner_pos) else {
            return refuse(OP_STATUS_INVALID);
        };
        if machine.machine_type != MachineType::Miner {
            return refuse(OP_STATUS_INVALID);
        }
        if machine.miner_target_item == 0 {
            // No deposit target: the drill is stopped, nothing is extracted.
            return refuse(OP_STATUS_REFUSED_NO_INPUT);
        }

        // The deposit node must resolve to a known identity (fail closed).
        let Some(identity) = parse_ore_identity(deposit_ore_name) else {
            return refuse(OP_STATUS_INVALID);
        };

        // Classify the native counter state through the single authority.
        let amount = deposit_amount_from_metadata(
            native.ore_type.as_deref(),
            native.ore_purity.as_deref(),
            native.ore_max.as_deref(),
            native.ore_remaining.as_deref(),
        );
        let (purity, max, remaining) = match amount {
            DepositAmount::Initialized {
                purity,
                max,
                remaining,
            } => {
                if remaining == 0 {
                    // Initialized zero: exhausted, refuse without mutation.
                    return refuse(OP_STATUS_REFUSED_NO_INPUT);
                }
                (purity, max, remaining)
            }
            // First-use initialization is a fast-follow; an uninitialized or
            // corrupt deposit is refused fail-closed (never fabricated).
            DepositAmount::Uninitialized | DepositAmount::Invalid => {
                return refuse(OP_STATUS_INVALID)
            }
        };

        // Reserve the output room for the yield BEFORE any decrement (the
        // conservation pitfall: a full output must neither destroy the deposit
        // nor truncate). Count-aware, distinct slots, registry stack limits.
        let yield_units = DRILL_YIELD_UNITS;
        let limit = stack_limit(machine.miner_target_item);
        if limit == 0 {
            // Unknown target item: fail closed on a content bug.
            return refuse(OP_STATUS_INVALID);
        }
        if (remaining as u64) < u64::from(yield_units) {
            // The counter cannot cover the yield: refuse without mutating.
            return refuse(OP_STATUS_REFUSED_NO_INPUT);
        }
        let mut post_output = machine.output;
        let mut placed = false;
        for stack in post_output.iter_mut() {
            if stack.item_id == machine.miner_target_item
                && (stack.count as u64) + u64::from(yield_units) <= u64::from(limit)
            {
                stack.count = stack.count.saturating_add(yield_units as u16);
                placed = true;
                break;
            }
        }
        if !placed && u64::from(yield_units) <= u64::from(limit) {
            if let Some(slot) = post_output.iter().position(|s| s.is_empty()) {
                post_output[slot] = ItemStack {
                    item_id: machine.miner_target_item,
                    count: yield_units as u16,
                    wear: 0,
                };
                placed = true;
            }
        }
        if !placed {
            // Output full: hold the deposit (no decrement), exactly F04's
            // OutputFull treatment.
            return refuse(OP_STATUS_REFUSED_OUTPUT_FULL);
        }

        let new_remaining = remaining - yield_units;
        let output_slots =
            std::array::from_fn(|i| (i as u32, post_output[i].item_id, post_output[i].count));
        MinerExtractDryRun {
            status: OP_STATUS_APPLIED,
            poststate: Some(MinerExtractPoststate {
                output: post_output,
                output_slots,
                deposit_remaining: new_remaining,
                deposit_exhausted: new_remaining == 0,
                deposit_ore_type: identity.canonical_base_node.to_string(),
                deposit_purity: purity,
                deposit_max: max,
            }),
        }
    }

    /// F07: dry-run one manual dig against the NATIVE deposit state and the
    /// player's COMPLETE inventory. Pure rule: it mutates neither the native
    /// stores nor the simulation nor the player inventory — the drained batch
    /// applies the returned poststate under `SimWriteTransaction` and commits
    /// only the actual durable result.
    ///
    /// `ore_name` is the dug deposit node name (the C++ reads it from the node
    /// being dug); `native` carries the four deposit metadata fields (each
    /// `None` = absent); `inventory` is the digger's complete player inventory
    /// snapshot; `world_seed` is `None` until the adapter supplies it (an
    /// Uninitialized deposit then fails closed rather than deriving a candidate
    /// from a wrong seed).
    ///
    /// Decision rules (guide 11a F07 step 9):
    /// - classify the deposit through the single `deposit_amount_from_metadata`
    ///   authority (Initialized / Uninitialized / corrupt);
    /// - an Uninitialized deposit derives its attempt-local
    ///   `DepositInitCandidate` (first-use init, `remaining = max`); a corrupt
    ///   one is refused (never completed/clamped);
    /// - only an initialized ZERO counter is `RefusedEmpty` (Uninitialized is
    ///   not empty);
    /// - the fixed 1-base-unit yield (`MANUAL_DIG_UNITS`, the drill
    ///   `OreYield`) is preflighted against the COMPLETE inventory with the F03
    ///   stack limits: a leftover refuses the whole dig
    ///   (`RefusedInventoryFull`) before any mutation.
    pub fn dry_run_manual_dig(
        &self,
        deposit_pos: BlockPos,
        ore_name: &str,
        native: &NativeDepositState,
        inventory: &persistence::native_store::PlayerStore,
        world_seed: Option<u64>,
    ) -> ManualDigDryRun {
        use crate::content::ores::{
            deposit_amount_from_metadata, deposit_init_candidate, parse_ore_identity,
            plan_manual_dig, raw_item_name, DepositAmount, OreDigDecision, MANUAL_DIG_UNITS,
        };
        use crate::sim::persistence::operation_results::{
            OP_STATUS_APPLIED, OP_STATUS_INVALID, OP_STATUS_REFUSED_NO_INPUT,
            OP_STATUS_REFUSED_OUTPUT_FULL,
        };

        // F07 manual-dig decisions (the out-pod `manual_dig_decision` field):
        // 0 = none/corrupt, 1 = Extract, 2 = RefusedInventoryFull,
        // 3 = RefusedEmpty.
        let refuse = |status: u32, decision: u32| ManualDigDryRun {
            status,
            decision,
            poststate: None,
        };

        // The dug node must resolve to a known deposit identity (fail closed).
        let Some(identity) = parse_ore_identity(ore_name) else {
            return refuse(OP_STATUS_INVALID, 0);
        };
        let deposit_ore = identity.canonical_base_node;

        // Classify the native counter through the single authority.
        let amount = deposit_amount_from_metadata(
            native.ore_type.as_deref(),
            native.ore_purity.as_deref(),
            native.ore_max.as_deref(),
            native.ore_remaining.as_deref(),
        );
        let (purity, max, remaining, first_use) = match amount {
            DepositAmount::Initialized {
                purity,
                max,
                remaining,
            } => {
                // Revalidate identity: the native `ore_type` must be THIS
                // deposit (a mismatch is corrupt, never silently repaired).
                if native.ore_type.as_deref() != Some(deposit_ore) {
                    return refuse(OP_STATUS_INVALID, 0);
                }
                if remaining == 0 {
                    // Initialized zero: exhausted, refuse without mutation.
                    return refuse(OP_STATUS_REFUSED_NO_INPUT, 3);
                }
                (purity, max, remaining, false)
            }
            DepositAmount::Uninitialized => {
                // First-use init: derive the attempt-local candidate. Fail
                // closed when the seed is not yet supplied.
                let Some(seed) = world_seed else {
                    return refuse(OP_STATUS_INVALID, 0);
                };
                let Some(candidate) = deposit_init_candidate(
                    seed,
                    deposit_pos.x,
                    deposit_pos.y,
                    deposit_pos.z,
                    deposit_ore,
                ) else {
                    return refuse(OP_STATUS_INVALID, 0);
                };
                (candidate.purity, candidate.max, candidate.max, true)
            }
            // Corrupt/partial metadata: quarantine path; never completed,
            // clamped or treated as empty/uninitialized.
            DepositAmount::Invalid => return refuse(OP_STATUS_INVALID, 0),
        };

        // Resolve the raw grade drop item. Every canonical deposit has a raw
        // mapping (validated by `parse_ore_identity`), so this is defensive;
        // a gap is a content bug and fails closed.
        let Some(drop_name) = raw_item_name(deposit_ore, purity) else {
            return refuse(OP_STATUS_INVALID, 0);
        };
        let drop_item = content::item_registry().name_to_id(&drop_name);
        if drop_item == 0 {
            return refuse(OP_STATUS_INVALID, 0);
        }

        // Preflight the FULL 1-unit yield against the COMPLETE inventory (the
        // pure conservation rule): a leftover refuses the whole dig before any
        // mutation — never drop a leftover, never decrement first.
        let units = MANUAL_DIG_UNITS.unsigned_abs();
        let inventory_fits = simulate_manual_dig_yield(inventory, drop_item, units);

        // The decision, the new counter and the exhaustion flag come from the
        // SINGLE manual-dig plan authority (`plan_manual_dig`), keeping the dig
        // decision consistent with the conservative extraction rule: an
        // initialized-zero counter is the only empty, and the full yield must
        // fit or the dig is refused before any mutation.
        let plan = plan_manual_dig(remaining as i32, purity, deposit_ore, inventory_fits);
        match plan.decision {
            OreDigDecision::Extract => {
                // The yield fits: compute the postimage slot writes (the same
                // conservation rule, now returning the placement).
                let player_writes = match manual_dig_yield_writes(inventory, drop_item, units) {
                    Some(w) => w,
                    None => return refuse(OP_STATUS_REFUSED_OUTPUT_FULL, 2),
                };
                ManualDigDryRun {
                    status: OP_STATUS_APPLIED,
                    decision: 1,
                    poststate: Some(ManualDigPoststate {
                        player_writes,
                        deposit_ore_type: deposit_ore.to_string(),
                        deposit_purity: purity,
                        deposit_max: max,
                        deposit_remaining: plan.new_remaining.max(0) as u32,
                        first_use,
                        exhausts: plan.exhausts,
                        discover_base_item: identity.base_resource_item,
                    }),
                }
            }
            OreDigDecision::RefuseInventoryFull => refuse(OP_STATUS_REFUSED_OUTPUT_FULL, 2),
            OreDigDecision::RefusedEmpty => refuse(OP_STATUS_REFUSED_NO_INPUT, 3),
            // NotAnOre is unreachable (ore_name validated by parse_ore_identity
            // above); fail closed regardless.
            OreDigDecision::NotAnOre => refuse(OP_STATUS_INVALID, 0),
        }
    }

    /// Rebuild the chunk indexes from the live maps (restore may insert
    /// entries the incremental index paths never saw; duplicates would
    /// corrupt tick iteration).
    fn rebuild_chunk_indexes(&mut self) {
        self.machines_by_chunk.clear();
        for pos in self.machines.keys() {
            self.machines_by_chunk
                .entry(pos.chunk_pos())
                .or_default()
                .push(*pos);
        }
        self.belts_by_chunk.clear();
        for pos in self.belts.keys() {
            self.belts_by_chunk
                .entry(pos.chunk_pos())
                .or_default()
                .push(*pos);
        }
    }

    // Asynchronous tick

    /// Requests an asynchronous tick. Returns false if a tick is already in
    /// progress (the server skips this step) or there is nothing to simulate.
    /// F04 step 4: bump the generation and purge every older undrained
    /// queue entry — stale deltas must never reach native state after an
    /// external mutation. Every generation-changing path funnels here so
    /// there is exactly one purge point.
    fn bump_generation(&mut self) {
        self.current_generation = self.current_generation.wrapping_add(1);
        // Purge: entries queued before the bump describe pre-mutation state.
        while self.delta_queue.pop().is_some() {}
    }

    pub fn request_tick(&mut self, _dtime: f32) -> bool {
        if self.tick_in_progress.load(Ordering::Acquire) {
            return false;
        }
        if self.machines.is_empty()
            && self.belts.is_empty()
            && self.power_grid.node_count() == 0
            && self.fluid_grid.node_count() == 0
            && self.logistics.node_count() == 0
        {
            return false; // nothing to simulate
        }

        // Drain the single-slot results box before the updates + snapshot
        // below. poll_deltas applies a step behind request_tick, so a result
        // published by the previous worker would otherwise still be sitting in
        // the box when the worker spawned below publishes over it — dropping
        // that tick and making machines advance at half rate. Applying here
        // also keeps the snapshot (and every update reading self.machines) on
        // the latest committed state instead of one tick stale.
        self.apply_results();

        // Phase 6: fluids first — boiler coal burning + turbine EU injected
        // into the power grid BEFORE the power tick (the networks recompute
        // with these productions). F04 step 12: the fluid deltas are
        // collected and routed through the TickResults generation-gated
        // boundary (passed to the worker below) — never pushed to the public
        // queue directly.
        let fluid_deltas = self.tick_fluids();

        // Phase 6: dynamic generators (solar x day/night cycle).
        self.update_dynamic_generators();

        // Machine power demand follows the processing intent (idle machines
        // draw nothing) — synced BEFORE the coal generators read the deficit,
        // so fuel burns only for machines actually working.
        self.sync_machine_power_demands();

        // F05/6.4: fuel-driven coal generators — production starts at zero
        // and EU is counted only when actually produced (no free-power
        // bypass). Runs before the power tick so the grid sees the output.
        // F05/B1: the energy-burn hints are collected and routed through the
        // SAME generation-gated TickResults boundary as the fluid deltas —
        // never pushed to the public queue directly (a stale tick drops the
        // hints together with its snapshots).
        let fuel_deltas = self.update_coal_generators();

        // Phase 4: power grid — batteries + machine powered state (before
        // the snapshot: has_power is frozen into it).
        self.update_machine_power();

        // Debug trace (FACTUANTI_TRACE=1): per-tick live state of the burn
        // machines, for diagnosing a stuck machine from the server log.
        self.trace_burn_machines_if_enabled();

        // Snapshots for the task (the main thread keeps the reference state)
        let snapshot: HashMap<BlockPos, Machine> = self.machines.clone();
        let mut belt_snapshot: HashMap<BlockPos, Belt> = self.belts.clone();
        let mut logi_snapshot: HashMap<BlockPos, LogisticsNode> = self.logistics.snapshot();
        // Known container (chest) positions: transfer intents are emitted
        // only towards them, never towards unknown nodes (refused-op spam).
        let container_positions: std::collections::HashSet<BlockPos> =
            self.containers.keys().copied().collect();
        let chunk_positions: Vec<(ChunkPos, Vec<BlockPos>)> = self
            .machines_by_chunk
            .iter()
            .map(|(chunk, positions)| (*chunk, positions.clone()))
            .collect();
        let recipes = self.recipes.clone();
        let results = self.results.clone();
        let in_progress = self.tick_in_progress.clone();
        let generation = self.current_generation;

        in_progress.store(true, Ordering::Release);

        self.thread_pool.spawn(move || {
            // F04 step 1: reset tick_in_progress on every exit path, panic
            // included — a panicked worker must not wedge the flag forever.
            let _tick_guard = TickGuard::new(in_progress.clone());
            // F04 step 1: contain a worker panic — the results simply never
            // publish (the main thread drops absent/stale results), and the
            // panic never crosses the thread boundary uncontrolled.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // F04 step 4: the tick-local delta collector — workers never
                // push the public queue; their deltas travel inside the
                // results and publish (or drop) together with the snapshots.
                // Each parallel chunk task owns its deltas; the merge below
                // concatenates them in task order (deterministic per tick).

                // 1. Tick the machines in parallel per chunk
                let updated: Vec<(BlockPos, Machine, Vec<SimDelta>)> = chunk_positions
                    .par_iter()
                    .flat_map(|(_chunk, positions)| {
                        let mut out = Vec::with_capacity(positions.len());
                        for &pos in positions {
                            if let Some(machine) = snapshot.get(&pos) {
                                let mut machine = machine.clone();
                                let deltas = machine.tick(&recipes);
                                out.push((pos, machine, deltas));
                            }
                        }
                        out
                    })
                    .collect();

                // 2. Rebuild mutable machine state (for ejection and
                // belt->machine transfers) + merge the tick-local deltas.
                let mut worker_deltas: Vec<SimDelta> = Vec::new();
                let mut machine_state: HashMap<BlockPos, Machine> =
                    HashMap::with_capacity(updated.len());
                for (pos, machine, deltas) in updated {
                    worker_deltas.extend(deltas);
                    machine_state.insert(pos, machine);
                }

                // 3. Eject machine outputs to neighbouring belts/machines
                belt::eject_machine_outputs(
                    &mut machine_state,
                    &mut belt_snapshot,
                    &mut worker_deltas,
                );

                // 4. Tick the belts (sequential, two passes: progression then
                // transfer resolution — arrivals may target logistics nodes,
                // phase 5b).
                belt::tick_belts(
                    &mut belt_snapshot,
                    &mut machine_state,
                    &mut logi_snapshot,
                    &container_positions,
                    &mut worker_deltas,
                );

                // 5. (Phase 5b) Tick the logistics nodes (sequential, two
                // passes: buffer processing then transfer resolution).
                logistics::tick_logistics(
                    &mut logi_snapshot,
                    &mut belt_snapshot,
                    &mut machine_state,
                    &container_positions,
                    &mut worker_deltas,
                );

                (machine_state, belt_snapshot, logi_snapshot, worker_deltas)
            }));

            // 6. Drop the results for the main thread (only on success: a
            // contained panic publishes nothing).
            if let Ok((machine_state, belt_snapshot, logi_snapshot, worker_deltas)) = outcome {
                // F04 step 12: the main-thread fluid deltas (collected by
                // tick_fluids) ride the SAME generation-gated TickResults
                // boundary as the worker deltas — a stale fluid tick is
                // dropped together with the stale results, never published
                // outside the generation gate. F05/B1: the coal-generator
                // energy-burn hints ride the same boundary.
                let mut worker_deltas = worker_deltas;
                worker_deltas.extend(fluid_deltas);
                worker_deltas.extend(fuel_deltas);
                if let Ok(mut box_) = results.lock() {
                    *box_ = Some(TickResults {
                        generation,
                        machines: machine_state.into_iter().collect(),
                        belts: belt_snapshot.into_iter().collect(),
                        logistics: logi_snapshot.into_iter().collect(),
                        deltas: worker_deltas,
                    });
                }
            }
            in_progress.store(false, Ordering::Release);
        });

        true
    }

    /// Drains the delta queue into the provided buffer (fills the first
    /// entries) and applies the completed tick results (generation guard).
    /// Returns the number of deltas drained.
    pub fn poll_deltas(&mut self, buffer: &mut [SimDelta]) -> usize {
        let mut count = 0;
        while count < buffer.len() {
            match self.delta_queue.pop() {
                Some(delta) => {
                    // F10 step 5: the production accounting MOVED to the
                    // committed-batch path (PendingBatch.produced_items ->
                    // note_item_produced inside factory_batch_commit_locked).
                    // A CycleComplete delta is a HINT (the worker marks the
                    // machine pending; the drained batch owns the actual
                    // consumption/production) — counting it here would count
                    // planned output, including cycles the batch later
                    // refuses.
                    buffer[count] = delta;
                    count += 1;
                }
                None => break,
            }
        }
        self.apply_results();
        // F04 step 12: drain the worker deltas (pushed to the queue by
        // apply_results — generation-gated) into the buffer.
        while count < buffer.len() {
            match self.delta_queue.pop() {
                Some(delta) => {
                    buffer[count] = delta;
                    count += 1;
                }
                None => break,
            }
        }
        // Phase 6 / F04 step 12: progression milestones — the MilestoneReached
        // deltas are RETURNED by check_milestones and appended straight to the
        // buffer (no queue push outside the generation-gated boundary). The
        // rare buffer-full overflow goes back to the queue for the next poll
        // (a milestone is a one-shot chat fact, never a conservation item).
        for delta in self.check_milestones() {
            if count < buffer.len() {
                buffer[count] = delta;
                count += 1;
            } else {
                self.delta_queue.push(delta);
            }
        }
        count
    }

    /// Applies the mutated machine state from the last completed tick.
    fn apply_results(&mut self) {
        let completed = {
            let mut box_ = match self.results.lock() {
                Ok(b) => b,
                Err(_) => return, // poison: ignore the results
            };
            box_.take()
        };

        if let Some(results) = completed {
            if results.generation == self.current_generation {
                for (pos, machine) in results.machines {
                    // Only re-apply to machines still present (a remove
                    // during the tick increments the generation, but this
                    // safety net costs nothing).
                    if self.machines.contains_key(&pos) {
                        self.machines.insert(pos, machine);
                    }
                }
                for (pos, belt) in results.belts {
                    if self.belts.contains_key(&pos) {
                        self.belts.insert(pos, belt);
                    }
                }
                for (pos, node) in results.logistics {
                    if self.logistics.get_node(pos).is_some() {
                        self.logistics.add_node(node);
                    }
                }
                // F04 step 4: the worker deltas publish together with the
                // snapshots — same generation gate, same fate when stale.
                for delta in results.deltas {
                    self.delta_queue.push(delta);
                }
            }
            // Else: stale results (mutation during the tick) — snapshots and
            // deltas drop together.
        }
    }

    /// Synchronous tick (tests and benchmarks): requests a tick, waits for
    /// it to finish, then applies the results. The produced deltas are
    /// drained via poll_deltas by the caller if interested.
    pub fn tick_blocking(&mut self) {
        let _ = self.request_tick(0.05);
        let mut spins = 0u32;
        while self.tick_in_progress.load(Ordering::Acquire) {
            std::thread::yield_now();
            spins += 1;
            if spins > 10_000_000 {
                break; // anti-hang safety net
            }
        }
        self.apply_results();
        // F04 hint-only worker: the synchronous path has no drained-batch
        // commit, so apply any cycle-completion poststates directly here (the
        // production async path applies them through `factory_batch_commit_locked`).
        self.apply_ready_cycles();
    }

    /// Test and Tier-2 scenario support (F10): mark every milestone
    /// completed so the progression ceiling reaches its maximum (rule M1).
    /// The machine/formspec/FFI mechanics tests exercise unlocked content;
    /// the gates themselves are covered by the progression tests, which keep
    /// the ceiling-0 baseline. The live path stays `check_milestones` (the
    /// actual counters) — this helper only seeds the completed set.
    /// `dead_code` is allowed for the lib target: the helper is consumed by
    /// the in-crate test modules only (the private `sim` module hides it
    /// from the crate boundary).
    #[allow(dead_code)]
    pub fn unlock_all_progression(&mut self) {
        for milestone in crate::content::progression::load_milestones() {
            self.completed_milestones.insert(milestone.id);
        }
    }

    /// Apply the validated poststate of every machine whose recipe cycle is
    /// pending (F04 hint-only worker). Used by the synchronous test path and as
    /// the reference for what the drained-batch commit applies through the Rust
    /// delta. A pending cycle that no longer validates (e.g. its output filled
    /// in the interim) is discarded — nothing was consumed or produced — so the
    /// machine re-evaluates on the next tick instead of stalling.
    pub fn apply_ready_cycles(&mut self) {
        use crate::sim::persistence::operation_results::OP_STATUS_APPLIED;
        let ready: Vec<BlockPos> = self
            .machines
            .iter()
            .filter(|(_, m)| m.cycle_pending)
            .map(|(p, _)| *p)
            .collect();
        for pos in ready {
            // Miners extract against the sim's mirror counter (the synchronous
            // path has no native deposit): the same committed poststate as the
            // production batch — the yield lands in the output, the mirror
            // counter decrements, the cycle is consumed (progress 0). A refused
            // extraction (no target, exhausted, output full) discards the cycle
            // without mutating, like the recipe-machine refusal below.
            if self
                .machines
                .get(&pos)
                .is_some_and(|m| m.machine_type == MachineType::Miner)
            {
                let Some(machine) = self.machines.get_mut(&pos) else {
                    continue;
                };
                let yield_units = crate::content::ores::DRILL_YIELD_UNITS;
                let limit = stack_limit(machine.miner_target_item);
                if machine.miner_target_item != 0
                    && limit != 0
                    && machine.miner_ore_remaining >= yield_units
                {
                    // Same placement rule as dry_run_miner_extract: an existing
                    // stack with room, else an empty slot — never a truncation.
                    let mut placed = false;
                    for stack in machine.output.iter_mut() {
                        if stack.item_id == machine.miner_target_item
                            && (stack.count as u64) + u64::from(yield_units) <= u64::from(limit)
                        {
                            stack.count = stack.count.saturating_add(yield_units as u16);
                            placed = true;
                            break;
                        }
                    }
                    if !placed && yield_units <= limit {
                        if let Some(slot) = machine.output.iter().position(|s| s.is_empty()) {
                            machine.output[slot] = ItemStack {
                                item_id: machine.miner_target_item,
                                count: yield_units as u16,
                                wear: 0,
                            };
                            placed = true;
                        }
                    }
                    if placed {
                        machine.miner_ore_remaining -= yield_units;
                    }
                }
                machine.cycle_pending = false;
                machine.cycle_pending_ticks = 0;
                machine.progress = 0;
                continue;
            }
            let dry = self.dry_run_cycle(pos);
            let Some(machine) = self.machines.get_mut(&pos) else {
                continue;
            };
            match dry.poststate {
                Some(post) if dry.status == OP_STATUS_APPLIED => {
                    machine.input = post.input;
                    machine.output = post.output;
                    machine.state = post.state;
                    machine.progress = post.progress;
                    machine.cycle_pending = false;
                    machine.cycle_pending_ticks = 0;
                }
                _ => {
                    // Not applied: discard the pending cycle (no mutation was
                    // made) and let the machine re-evaluate next tick.
                    machine.cycle_pending = false;
                    machine.cycle_pending_ticks = 0;
                    machine.progress = 0;
                }
            }
        }
    }
}

/// The validated poststate of one machine cycle (F08 §4.6 operation
/// result payload). `input_slots`/`output_slots` carry the full poststate
/// slot values `(slot_index, item_id, count)` for the native apply plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CyclePoststate {
    pub input: [ItemStack; 4],
    pub output: [ItemStack; 4],
    pub state: MachineState,
    pub progress: u32,
    pub input_slots: [(u32, u16, u16); 4],
    pub output_slots: [(u32, u16, u16); 4],
}

/// The result of one `RecipeCycleOperation` dry run: the status
/// (`OP_STATUS_*`) plus the poststate when applied.
#[derive(Debug, Clone)]
pub struct CycleDryRun {
    pub status: u32,
    pub poststate: Option<CyclePoststate>,
}

/// The native finite-counter state of one deposit, captured from its node
/// metadata (F07). Each field is `None` when the metadata key is absent. The
/// extraction rule classifies it through the single
/// `deposit_amount_from_metadata` authority — native metadata is the storage
/// of record, Rust owns the rules and only derived views.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeDepositState {
    pub ore_type: Option<String>,
    pub ore_purity: Option<String>,
    pub ore_max: Option<String>,
    pub ore_remaining: Option<String>,
}

/// The validated poststate of one drill extraction (F07 §4.6 operation
/// result payload). `output_slots` carries the full poststate slot values for
/// the native apply plan; the deposit fields carry the native counter
/// poststate for the metadata write. The batch applies this under
/// `SimWriteTransaction` and commits only the actual durable result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinerExtractPoststate {
    /// The drill output inventory after adding the yield.
    pub output: [ItemStack; 4],
    pub output_slots: [(u32, u16, u16); 4],
    /// The native `ore_remaining` after the extraction.
    pub deposit_remaining: u32,
    /// True when the counter reaches zero (exhausted). The node→stone
    /// transition and the explicit clear-all are fast-follows; the drill
    /// stops at a zero counter regardless (the batch mirrors the new
    /// remaining back into the machine's derived hint).
    pub deposit_exhausted: bool,
    /// The canonical base ore node (the metadata `ore_type` value).
    pub deposit_ore_type: String,
    /// The deposit purity (informational; re-written with the counter).
    pub deposit_purity: u8,
    /// The deposit capacity (informational; re-written with the counter).
    pub deposit_max: u32,
}

/// The result of one miner-extraction dry run: the status (`OP_STATUS_*`)
/// plus the poststate when applied.
#[derive(Debug, Clone)]
pub struct MinerExtractDryRun {
    pub status: u32,
    pub poststate: Option<MinerExtractPoststate>,
}

/// The validated poststate of one manual dig (F07 §4.6 operation result
/// payload). `player_writes` carries the full postimage slot values for the
/// player "main" list (the yield placement); the deposit fields carry the
/// native counter poststate for the metadata write. The batch applies this
/// under `SimWriteTransaction` and commits only the actual durable result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualDigPoststate {
    /// `(slot_index, item_id, count)` full-slot postimage values for the
    /// player "main" list — the 1-unit yield placement (mirrors the engine
    /// `InventoryList::addItem` placement under the F03 stack limits).
    pub player_writes: Vec<(u32, u16, u32)>,
    /// The canonical base ore node (the metadata `ore_type` value).
    pub deposit_ore_type: String,
    /// The deposit purity (25/50/75/100).
    pub deposit_purity: u8,
    /// The deposit capacity.
    pub deposit_max: u32,
    /// The native `ore_remaining` after the dig (`max - 1` on first use, else
    /// `remaining - 1`).
    pub deposit_remaining: u32,
    /// True when this dig is the deposit's first extraction (first-use init:
    /// the postimage writes all four metadata fields).
    pub first_use: bool,
    /// True when the dig reaches an initialized zero counter (exhausted).
    pub exhausts: bool,
    /// The DiscoverOre canonical BASE resource item id.
    pub discover_base_item: u16,
}

/// The result of one manual-dig dry run: the status (`OP_STATUS_*`), the F07
/// manual-dig decision (0 = none/corrupt, 1 = Extract, 2 =
/// RefusedInventoryFull, 3 = RefusedEmpty) and the poststate when applied.
#[derive(Debug, Clone)]
pub struct ManualDigDryRun {
    pub status: u32,
    pub decision: u32,
    pub poststate: Option<ManualDigPoststate>,
}

/// F07 manual dig: does the player's COMPLETE inventory accept the whole
/// `units` yield of `drop_item`? Pure conservation rule — it mutates nothing
/// and returns `true` only when every unit fits (never split/truncate/drop a
/// leftover). Delegates to [`manual_dig_yield_writes`].
pub fn simulate_manual_dig_yield(
    inventory: &persistence::native_store::PlayerStore,
    drop_item: u16,
    units: u32,
) -> bool {
    manual_dig_yield_writes(inventory, drop_item, units).is_some()
}

/// F07 manual dig: the postimage slot writes that adding `units` of
/// `drop_item` to the player's "main" list produces (full slot values), or
/// `None` when the whole yield does not fit. Mirrors the engine
/// `InventoryList::addItem` placement — first merge into existing stacks of
/// the same item that have room (F03 registry stack limits), then empty slots
/// — so the batch postimage matches what the engine would store. A `units`
/// of 0 yields no writes (`Some(empty)`); an unknown item fails closed
/// (`None`).
pub fn manual_dig_yield_writes(
    inventory: &persistence::native_store::PlayerStore,
    drop_item: u16,
    units: u32,
) -> Option<Vec<(u32, u16, u32)>> {
    if units == 0 {
        return Some(Vec::new());
    }
    let limit = stack_limit(drop_item);
    if limit == 0 {
        // Unknown item: fail closed (never fabricate a ceiling).
        return None;
    }
    let limit = u64::from(limit);
    let main = inventory.touched_lists.iter().find(|l| l.name == b"main")?;
    // Work on a copy of the main list's slots as (slot_index, item_id, count).
    let mut slots: Vec<(u32, u16, u64)> = main
        .touched_slots
        .iter()
        .map(|s| (s.slot_index, s.item_id as u16, u64::from(s.count)))
        .collect();
    let mut remaining = u64::from(units);
    // Pass 1: merge into existing stacks of the same item that have room.
    for slot in slots.iter_mut() {
        if remaining == 0 {
            break;
        }
        let (_, item, count) = *slot;
        if item == drop_item && count > 0 && count < limit {
            let free = limit - count;
            if free >= remaining {
                slot.2 = count + remaining;
                remaining = 0;
            } else {
                slot.2 = limit;
                remaining -= free;
            }
        }
    }
    // Pass 2: empty slots.
    if remaining > 0 {
        for slot in slots.iter_mut() {
            if remaining == 0 {
                break;
            }
            let (idx, item, count) = *slot;
            if item == 0 || count == 0 {
                let can = limit.min(remaining);
                *slot = (idx, drop_item, can);
                remaining -= can;
            }
        }
    }
    if remaining > 0 {
        // The whole yield does not fit: RefusedInventoryFull.
        return None;
    }
    // Emit the changed slots as (slot_index, item_id, count) writes.
    let mut writes = Vec::new();
    for (orig, post) in main.touched_slots.iter().zip(slots.iter()) {
        let (_pi, pid, pc) = *post;
        if orig.item_id as u16 != pid || u64::from(orig.count) != pc {
            writes.push((orig.slot_index, pid, pc as u32));
        }
    }
    Some(writes)
}

/// What a restore applied (bounded counters; the adapter logs them).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PersistenceRestoreReport {
    pub machines_applied: usize,
    pub machines_created: usize,
    pub machines_skipped: usize,
    pub containers_applied: usize,
    pub player_inventories_applied: usize,
    pub belts_applied: usize,
    pub belts_created: usize,
    pub logistics_applied: usize,
    pub logistics_skipped: usize,
    pub power_applied: usize,
    pub power_skipped: usize,
    pub fluid_applied: usize,
    pub fluid_skipped: usize,
    pub progression_applied: bool,
    pub quests_applied: bool,
    pub statistics_validated: bool,
    pub next_intent_id: u64,
}

// Fail-closed discriminant converters: restore never fabricates state for an
// unknown discriminant (the record is skipped and counted).

fn machine_type_from_u32(v: u32) -> Option<MachineType> {
    match v {
        0 => Some(MachineType::Miner),
        1 => Some(MachineType::Furnace),
        2 => Some(MachineType::Assembler),
        3 => Some(MachineType::Generator),
        4 => Some(MachineType::ElectricFurnace),
        5 => Some(MachineType::Mixer),
        6 => Some(MachineType::Refinery),
        7 => Some(MachineType::Enricher),
        8 => Some(MachineType::Boiler),
        9 => Some(MachineType::Purifier),
        10 => Some(MachineType::FurnaceMk2),
        _ => None,
    }
}

fn machine_state_from_u32(v: u32) -> Option<MachineState> {
    match v {
        0 => Some(MachineState::Idle),
        1 => Some(MachineState::Running),
        2 => Some(MachineState::NoInput),
        3 => Some(MachineState::OutputFull),
        4 => Some(MachineState::NoPower),
        _ => None,
    }
}

fn belt_direction_from_u8(v: u8) -> Option<BeltDirection> {
    match v {
        0 => Some(BeltDirection::North),
        1 => Some(BeltDirection::East),
        2 => Some(BeltDirection::South),
        3 => Some(BeltDirection::West),
        4 => Some(BeltDirection::Up),
        5 => Some(BeltDirection::Down),
        _ => None,
    }
}

fn fluid_type_from_u8(v: u8) -> Option<FluidType> {
    match v {
        0 => Some(FluidType::None),
        1 => Some(FluidType::Water),
        2 => Some(FluidType::Steam),
        3 => Some(FluidType::CrudeOil),
        4 => Some(FluidType::Fuel),
        _ => None,
    }
}

#[cfg(test)]
mod guidance_tests;
#[cfg(test)]
mod recipe_tests;
#[cfg(test)]
mod tests;
