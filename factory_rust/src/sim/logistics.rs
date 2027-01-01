// Advanced logistics nodes — phase 5b: sorters, mergers, splitters.
//
// MODEL (documented deviations from the plan):
// - param2 (CPT2_FACEDIR) = FRONT face (main output). Sorter/splitter
//   outputs: [front, left, right]; merger: [front].
// - Items ENTER from any side (belt pointing at the node, resolved by
//   belt.rs) — permissive model: the plan limited inputs to the back, which
//   made belt->sorter chains fragile.
// - Rate limiting by `speed` for ALL THREE types (the plan did not limit
//   the sorter — emptying the whole buffer at once saturates targets and
//   backpressure).
// - Splitter Priority mode: the node assigns the high-priority output; the
//   resolution tries the outputs in priority order if the target is full
//   (the plan's code always sent to the first one).
// - No starvation at the merger: shared FIFO buffer — items interleave
//   naturally by arrival (the plan's input round-robin makes no sense with
//   a single buffer).

use super::belt::{machine_input_can_accept, Belt};
use super::delta::{BeltItem, SimDelta};
use super::machine::Machine;
use super::{BeltDirection, BlockPos};
use std::collections::{HashMap, HashSet};

/// Logistics node type.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogisticsType {
    Sorter = 0,
    Merger = 1,
    Splitter = 2,
}

/// Sorter filtering mode.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SorterMode {
    /// Lets all items through (no filtering).
    PassAll = 0,
    /// Blocks the listed items, lets the others through.
    BlockList = 1,
    /// Lets only the listed items through.
    AllowList = 2,
    /// Sort by type: each item goes to the mapped output.
    SortByType = 3,
}

/// Splitter distribution mode.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SplitterMode {
    /// Fair round-robin distribution.
    RoundRobin = 0,
    /// Fills the high-priority output first, overflows to the others.
    Priority = 1,
}

/// Sorter configuration.
#[derive(Clone, Debug)]
pub struct SorterConfig {
    /// Filtered item IDs (depending on the mode).
    pub allowed_items: Vec<u16>,
    pub mode: SorterMode,
    /// item_id -> output index mapping (SortByType mode).
    pub output_mapping: HashMap<u16, u8>,
}

/// Splitter configuration.
#[derive(Clone, Debug)]
pub struct SplitterConfig {
    /// Number of outputs (1-3: front, left, right).
    pub output_count: u8,
    /// Priority of each output (0 = high, 255 = low). Indices beyond
    /// output_count are ignored.
    pub priorities: [u8; 4],
    pub mode: SplitterMode,
}

/// Max pending items in the buffer (upstream backpressure beyond).
pub const LOGISTICS_MAX_BUFFER: usize = 8;

/// A logistics node in the simulation.
#[derive(Clone, Debug)]
pub struct LogisticsNode {
    pub pos: BlockPos,
    pub logistics_type: LogisticsType,

    /// Input direction (back of the node — informational: items enter from
    /// any side in our permissive model).
    #[allow(dead_code)]
    pub input_direction: BeltDirection,

    /// Output directions. Sorter/splitter: [front, left, right]; merger:
    /// [front].
    pub output_directions: Vec<BeltDirection>,

    /// Internal buffer of items pending processing.
    pub buffer: Vec<BeltItem>,

    /// Type-specific configuration.
    pub sorter_config: Option<SorterConfig>,
    pub splitter_config: Option<SplitterConfig>,

    /// Round-robin counter for splitters.
    pub rr_counter: u8,

    /// Processing speed (items/tick).
    pub speed: u8,
}

impl LogisticsNode {
    /// Sorter: `front` = front face (from param2, normalised horizontal).
    pub fn new_sorter(pos: BlockPos, front: BeltDirection) -> Self {
        let front = front.normalize_horizontal();
        Self {
            pos,
            logistics_type: LogisticsType::Sorter,
            input_direction: front.opposite(),
            output_directions: vec![front, front.left(), front.right()],
            buffer: Vec::new(),
            sorter_config: Some(SorterConfig {
                allowed_items: Vec::new(),
                mode: SorterMode::PassAll,
                output_mapping: HashMap::new(),
            }),
            splitter_config: None,
            rr_counter: 0,
            speed: 8,
        }
    }

    /// Merger: a single output (front), inputs by adjacency.
    pub fn new_merger(pos: BlockPos, front: BeltDirection) -> Self {
        let front = front.normalize_horizontal();
        Self {
            pos,
            logistics_type: LogisticsType::Merger,
            input_direction: front.opposite(),
            output_directions: vec![front],
            buffer: Vec::new(),
            sorter_config: None,
            splitter_config: None,
            rr_counter: 0,
            speed: 8,
        }
    }

    /// Splitter: outputs [front, left, right].
    pub fn new_splitter(pos: BlockPos, front: BeltDirection) -> Self {
        let front = front.normalize_horizontal();
        let outputs = vec![front, front.left(), front.right()];
        let output_count = outputs.len() as u8;
        Self {
            pos,
            logistics_type: LogisticsType::Splitter,
            input_direction: front.opposite(),
            output_directions: outputs,
            buffer: Vec::new(),
            sorter_config: None,
            splitter_config: Some(SplitterConfig {
                output_count,
                priorities: [128, 128, 128, 128],
                mode: SplitterMode::RoundRobin,
            }),
            rr_counter: 0,
            speed: 8,
        }
    }

    /// Processes the buffer items and produces transfers (item, output
    /// index) — limited to `speed` items per tick.
    pub fn process(&mut self) -> Vec<(BeltItem, u8)> {
        let mut transfers = Vec::new();
        let max_transfer = self.speed as usize;

        match self.logistics_type {
            LogisticsType::Sorter => self.process_sorter(&mut transfers, max_transfer),
            LogisticsType::Merger => self.process_merger(&mut transfers, max_transfer),
            LogisticsType::Splitter => self.process_splitter(&mut transfers, max_transfer),
        }

        transfers
    }

    fn process_sorter(&mut self, transfers: &mut Vec<(BeltItem, u8)>, max_transfer: usize) {
        let config = match &self.sorter_config {
            Some(c) => c.clone(),
            None => return,
        };

        // Scan the buffer WITHOUT stopping at blocked items (no head
        // blocking: filtered items stay in the buffer, the following ones
        // pass).
        let mut processed = 0usize;
        let mut kept: Vec<BeltItem> = Vec::with_capacity(self.buffer.len());

        for item in self.buffer.drain(..) {
            let passes = match config.mode {
                SorterMode::PassAll => true,
                SorterMode::BlockList => !config.allowed_items.contains(&item.item_id),
                SorterMode::AllowList => config.allowed_items.contains(&item.item_id),
                SorterMode::SortByType => true, // all pass, to the right output
            };

            if passes && processed < max_transfer {
                let output_idx = if config.mode == SorterMode::SortByType {
                    config
                        .output_mapping
                        .get(&item.item_id)
                        .copied()
                        .unwrap_or(0)
                } else {
                    0
                };
                transfers.push((item, output_idx));
                processed += 1;
            } else {
                // Blocked (filter) or rate limit reached: stays in buffer.
                kept.push(item);
            }
        }

        self.buffer = kept;
    }

    fn process_merger(&mut self, transfers: &mut Vec<(BeltItem, u8)>, max_transfer: usize) {
        // All items to the single output (index 0), FIFO — the shared
        // buffer naturally interleaves the inputs (no starvation).
        let drain_count = self.buffer.len().min(max_transfer);
        let drained: Vec<BeltItem> = self.buffer.drain(..drain_count).collect();
        for item in drained {
            transfers.push((item, 0));
        }
    }

    fn process_splitter(&mut self, transfers: &mut Vec<(BeltItem, u8)>, max_transfer: usize) {
        let config = match &self.splitter_config {
            Some(c) => c.clone(),
            None => return,
        };
        if config.output_count == 0 {
            return;
        }

        let drain_count = self.buffer.len().min(max_transfer);
        let drained: Vec<BeltItem> = self.buffer.drain(..drain_count).collect();

        match config.mode {
            SplitterMode::RoundRobin => {
                for item in drained {
                    let output_idx = self.rr_counter % config.output_count;
                    self.rr_counter = self.rr_counter.wrapping_add(1);
                    transfers.push((item, output_idx));
                }
            }
            SplitterMode::Priority => {
                // All items prefer the high-priority output; the resolution
                // (tick_logistics) overflows to the next ones in priority
                // order if the target is full.
                let mut outputs: Vec<(u8, u8)> = (0..config.output_count)
                    .map(|i| (i, config.priorities[i as usize]))
                    .collect();
                outputs.sort_by_key(|(_, prio)| *prio);
                let preferred = outputs[0].0;
                for item in drained {
                    transfers.push((item, preferred));
                }
            }
        }
    }

    /// Adds an item to the input buffer.
    pub fn try_input(&mut self, item: BeltItem) -> bool {
        if self.buffer.len() >= LOGISTICS_MAX_BUFFER {
            return false;
        }
        self.buffer.push(item);
        true
    }

    /// Configures a sorter's filter (also resets the sort mapping — the
    /// configuration is applied in one block).
    pub fn set_sorter_filter(&mut self, mode: SorterMode, items: Vec<u16>) {
        if let Some(config) = &mut self.sorter_config {
            config.mode = mode;
            config.allowed_items = items;
            config.output_mapping.clear();
        }
    }

    /// Configures a sorter's sort mapping (item -> output index).
    pub fn set_sorter_mapping(&mut self, item_id: u16, output_idx: u8) {
        if let Some(config) = &mut self.sorter_config {
            config.output_mapping.insert(item_id, output_idx);
        }
    }

    /// Configures a splitter's priorities.
    pub fn set_splitter_priorities(&mut self, priorities: [u8; 4], mode: SplitterMode) {
        if let Some(config) = &mut self.splitter_config {
            config.priorities = priorities;
            config.mode = mode;
        }
    }
}

/// Manager of the logistics nodes.
#[derive(Clone, Debug, Default)]
pub struct LogisticsManager {
    nodes: HashMap<BlockPos, LogisticsNode>,
}

impl LogisticsManager {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
        }
    }

    pub fn add_node(&mut self, node: LogisticsNode) {
        self.nodes.insert(node.pos, node);
    }

    pub fn remove_node(&mut self, pos: BlockPos) -> Option<LogisticsNode> {
        self.nodes.remove(&pos)
    }

    /// Iterate all logistics nodes (F08 section 2 capture).
    pub fn nodes(&self) -> impl Iterator<Item = &LogisticsNode> {
        self.nodes.values()
    }

    pub fn get_node(&self, pos: BlockPos) -> Option<&LogisticsNode> {
        self.nodes.get(&pos)
    }

    pub fn get_node_mut(&mut self, pos: BlockPos) -> Option<&mut LogisticsNode> {
        self.nodes.get_mut(&pos)
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Snapshot for the tick task (same pattern as machines/belts).
    pub fn snapshot(&self) -> HashMap<BlockPos, LogisticsNode> {
        self.nodes.clone()
    }
}

// Tick and transfer resolution (phase 5b)

/// Ticks the logistics nodes: processes the buffers then resolves the
/// transfers to belts/logistics nodes/machines/targets.
///
/// Called AFTER tick_belts (the belts have injected their arrivals into the
/// logistics buffers) — same convention as the machines->belts order.
pub fn tick_logistics(
    logistics: &mut HashMap<BlockPos, LogisticsNode>,
    belts: &mut HashMap<BlockPos, Belt>,
    machines: &mut HashMap<BlockPos, Machine>,
    container_positions: &HashSet<BlockPos>,
    deltas: &mut Vec<SimDelta>,
) {
    // Deterministic order (sorted positions) — reproducible transfers.
    let mut positions: Vec<BlockPos> = logistics.keys().copied().collect();
    positions.sort_by_key(|p| (p.x, p.y, p.z));

    // Pass 1: process -> (source node, item, preferred output index).
    let mut pending: Vec<(BlockPos, BeltItem, u8)> = Vec::new();
    for &pos in &positions {
        if let Some(node) = logistics.get_mut(&pos) {
            for (item, output_idx) in node.process() {
                pending.push((pos, item, output_idx));
            }
        }
    }

    // Pass 2: resolution.
    for (source_pos, item, preferred_idx) in pending {
        resolve_logistics_transfer(
            logistics,
            belts,
            machines,
            container_positions,
            source_pos,
            item,
            preferred_idx,
            deltas,
        );
    }
}

/// Resolves the transfer of an item from a logistics node to its outputs,
/// in order: preferred output, then the others (priority or natural order).
/// If all outputs are blocked: the item returns to the node's buffer
/// (backpressure — upstream chain blocked by ricochet).
#[allow(clippy::too_many_arguments)]
fn resolve_logistics_transfer(
    logistics: &mut HashMap<BlockPos, LogisticsNode>,
    belts: &mut HashMap<BlockPos, Belt>,
    machines: &mut HashMap<BlockPos, Machine>,
    container_positions: &HashSet<BlockPos>,
    source_pos: BlockPos,
    item: BeltItem,
    preferred_idx: u8,
    deltas: &mut Vec<SimDelta>,
) {
    // Node data copied first (sequential borrows).
    let Some(node) = logistics.get(&source_pos) else {
        return; // node removed in the meantime
    };
    let output_dirs: Vec<BeltDirection> = node.output_directions.clone();
    if output_dirs.is_empty() {
        return;
    }
    let output_count = output_dirs.len().min(4) as u8;

    // Try order: preferred output first, then the others by priority mode
    // or natural order.
    let mut try_order: Vec<u8> = vec![preferred_idx.min(output_count - 1)];
    let mut fallbacks: Vec<u8> = Vec::new();
    if let Some(cfg) = &node.splitter_config {
        if cfg.mode == SplitterMode::Priority {
            let mut outputs: Vec<(u8, u8)> = (0..cfg.output_count.min(output_count))
                .map(|i| (i, cfg.priorities[i as usize]))
                .collect();
            outputs.sort_by_key(|(_, prio)| *prio);
            for (idx, _) in outputs {
                fallbacks.push(idx);
            }
        }
    }
    if fallbacks.is_empty() {
        fallbacks = (0..output_count).collect();
    }
    for idx in fallbacks {
        if !try_order.contains(&idx) {
            try_order.push(idx);
        }
    }

    for &idx in &try_order {
        let dir = match output_dirs.get(idx as usize) {
            Some(d) => *d,
            None => continue,
        };
        let off = dir.offset();
        let target = BlockPos {
            x: source_pos.x.wrapping_add(off[0]),
            y: source_pos.y.wrapping_add(off[1]),
            z: source_pos.z.wrapping_add(off[2]),
        };

        // Target: logistics node -> try_input
        if logistics.contains_key(&target) {
            let inserted = {
                let target_node = logistics.get_mut(&target).unwrap();
                target_node.try_input(item)
            };
            if inserted {
                return;
            }
            continue; // buffer full -> next output
        }

        // Target: belt -> try_insert
        if belts.contains_key(&target) {
            let inserted = {
                let target_belt = belts.get_mut(&target).unwrap();
                target_belt.try_insert(item)
            };
            if inserted {
                return;
            }
            continue; // belt full -> next output
        }

        // Target: machine -> typed transfer intent (F04 step 11): the item
        // goes back to the node buffer (backpressure — it waits there until
        // the drained batch approves the native move and removes it through
        // the batch Rust delta). The batch validates the native input list
        // and owns the insertion; never a direct mirror mutation.
        if machines.contains_key(&target) {
            let can = machines
                .get(&target)
                .is_some_and(|m| machine_input_can_accept(m, item.item_id, item.count));
            if can {
                // Re-insert FIRST: the intent is emitted only when the item
                // is actually back in the buffer (the batch removes it from
                // there on approval). Emitting the intent while the re-insert
                // failed would let an approved batch create the item from
                // nothing — a duplication vector. On saturation no intent is
                // emitted; the drained item is lost (documented, tracked for
                // the single-writer rewrite) but never duplicated.
                let reinserted = logistics
                    .get_mut(&source_pos)
                    .is_some_and(|node| node.try_input(item));
                if reinserted {
                    deltas.push(SimDelta::transfer_intent(
                        source_pos,
                        target,
                        item.item_id,
                        item.count,
                        0, // from: logistics buffer (Rust-only — lists ignored)
                        0, // to: machine "input" list (first fitting slot)
                        -1,
                        -1,
                    ));
                }
                return;
            }
            continue; // machine full -> next output
        }

        // Target: known container (chest) -> typed transfer intent (F04
        // step 11): same buffer-wait backpressure as the machine case; the
        // batch validates the native chest list, applies the approved move
        // and reports the actual `moved`. Same rule: intent only when the
        // re-insert succeeded. An unknown target (stone, air, ...) is a
        // blocked output: try the next one instead of spamming a refused
        // operation every tick.
        if !container_positions.contains(&target) {
            continue;
        }
        let reinserted = logistics
            .get_mut(&source_pos)
            .is_some_and(|node| node.try_input(item));
        if reinserted {
            deltas.push(SimDelta::transfer_intent(
                source_pos,
                target,
                item.item_id,
                item.count,
                0, // from: logistics buffer (Rust-only — lists ignored)
                1, // to: chest "output" list (first fitting slot)
                -1,
                -1,
            ));
        }
        return;
    }

    // All outputs blocked: backpressure — the item returns to the node's
    // buffer. If the buffer is itself full (double saturation, rare case):
    // the item is lost (documented).
    if let Some(node) = logistics.get_mut(&source_pos) {
        let _ = node.try_input(item);
    }
}
