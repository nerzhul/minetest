// Belt (conveyor) simulation — phase 3.
//
// Items on belts are Rust data (no Luanti entities): 10 000 belts = structs,
// not 10 000 active objects.
//
// DEVIATIONS FROM THE PLAN (improvements):
// - Backpressure: an item whose target belt is full is PUT BACK on the
//   source belt (the plan lost it silently).
// - Machine->neighbours ejection: the plan only implemented belt->X; the
//   miner->belt->furnace->belt->chest chain requires machines to eject
//   their output to neighbouring belts/nodes.
// - Belt->machine transfers actually insert into the machine's Rust state
//   (source of truth) + a sync delta for the C++ view.

use super::delta::{BeltItem, DeltaPayload, DeltaType, InventoryPayload, SimDelta};
use super::logistics::LogisticsNode;
use super::machine::{stack_limit, ItemStack, Machine};
use super::{BeltDirection, BlockPos};
use crossbeam::queue::SegQueue;
use std::collections::HashMap;

/// belt_mk1 speed: 8 units/tick -> crosses 255 in ~32 ticks (1.6s).
pub const BELT_MK1_SPEED: u8 = 8;

/// Max simultaneous items on a belt.
pub const BELT_CAPACITY: u8 = 4;

/// Maximum progress (an item reaching it has "arrived").
pub const BELT_MAX_PROGRESS: u8 = 255;

impl BeltDirection {
    /// Horizontal index (North=0, East=1, South=2, West=3) — vertical
    /// directions (Up/Down) are normalised to North.
    fn horizontal_index(self) -> u8 {
        match self {
            BeltDirection::North => 0,
            BeltDirection::East => 1,
            BeltDirection::South => 2,
            BeltDirection::West => 3,
            BeltDirection::Up | BeltDirection::Down => 0,
        }
    }

    fn from_horizontal(i: u8) -> BeltDirection {
        match i {
            1 => BeltDirection::East,
            2 => BeltDirection::South,
            3 => BeltDirection::West,
            _ => BeltDirection::North,
        }
    }

    /// Normalises the direction to a horizontal one (facedir 4/5 -> North).
    pub fn normalize_horizontal(self) -> BeltDirection {
        Self::from_horizontal(self.horizontal_index())
    }

    /// Left side relative to the face (horizontal facedir only): looking
    /// North, left is West.
    pub fn left(self) -> BeltDirection {
        Self::from_horizontal((self.horizontal_index() + 3) % 4)
    }

    /// Right side relative to the face.
    pub fn right(self) -> BeltDirection {
        Self::from_horizontal((self.horizontal_index() + 1) % 4)
    }

    /// Opposite face (horizontal) — the back of an oriented node.
    pub fn opposite(self) -> BeltDirection {
        Self::from_horizontal((self.horizontal_index() + 2) % 4)
    }

    /// Position delta in the belt direction.
    pub fn offset(&self) -> [i16; 3] {
        match self {
            BeltDirection::North => [0, 0, -1],
            BeltDirection::East => [1, 0, 0],
            BeltDirection::South => [0, 0, 1],
            BeltDirection::West => [-1, 0, 0],
            BeltDirection::Up => [0, 1, 0],
            BeltDirection::Down => [0, -1, 0],
        }
    }

    /// Direction from the node param2 (CPT2_FACEDIR, 3 low bits).
    pub fn from_param2(param2: u8) -> BeltDirection {
        match param2 & 0x07 {
            0 => BeltDirection::North,
            1 => BeltDirection::East,
            2 => BeltDirection::South,
            3 => BeltDirection::West,
            4 => BeltDirection::Up,
            5 => BeltDirection::Down,
            _ => BeltDirection::North,
        }
    }
}

/// A belt in the simulation.
#[derive(Clone, Debug)]
pub struct Belt {
    pub pos: BlockPos,
    pub direction: BeltDirection,
    /// Items currently on this belt, sorted by descending progress (the
    /// most advanced first).
    pub items: Vec<BeltItem>,
    /// Speed: progress units per tick (255 = crosses in 1 tick).
    pub speed: u8,
    /// Max items on this belt.
    pub capacity: u8,
}

impl Belt {
    pub fn new(pos: BlockPos, direction: BeltDirection, speed: u8) -> Self {
        Self {
            pos,
            direction,
            items: Vec::new(),
            speed,
            capacity: BELT_CAPACITY,
        }
    }

    /// Position of the node this belt points to.
    pub fn target_pos(&self) -> BlockPos {
        let off = self.direction.offset();
        BlockPos {
            x: self.pos.x + off[0],
            y: self.pos.y + off[1],
            z: self.pos.z + off[2],
        }
    }

    /// Advances the items on the belt.
    ///
    /// Returns:
    /// - the visual deltas to produce
    /// - the items that reached the belt end (to transfer)
    pub fn tick(&mut self) -> (Vec<SimDelta>, Vec<BeltItem>) {
        let mut deltas = Vec::new();
        let mut arrived = Vec::new();

        // Advance each item
        for item in &mut self.items {
            item.progress = item.progress.saturating_add(self.speed);
        }

        // Items that reached 255 have arrived: remove them from the belt
        // and return them for transfer.
        let mut i = 0;
        while i < self.items.len() {
            if self.items[i].progress == BELT_MAX_PROGRESS {
                arrived.push(self.items.remove(i));
            } else {
                i += 1;
            }
        }

        // Sort by descending progress (most advanced first)
        self.items.sort_by_key(|b| std::cmp::Reverse(b.progress));

        // Visual delta: inform the C++ there are (still) items on the belt
        // (meta/texture — advanced rendering in phase 4).
        if !self.items.is_empty() || !arrived.is_empty() {
            let first_item_id = self.items.first().map(|i| i.item_id).unwrap_or(0);
            deltas.push(SimDelta::belt_visual_update(
                self.pos,
                self.items.len() as u8,
                first_item_id,
            ));
        }

        (deltas, arrived)
    }

    /// Tries to insert an item at the start of the belt.
    /// Returns true if the item was accepted.
    pub fn try_insert(&mut self, item: BeltItem) -> bool {
        if self.items.len() >= self.capacity as usize {
            return false;
        }
        // Avoid collisions: the last item (least advanced) must have
        // already travelled at least `speed`.
        if let Some(last) = self.items.last() {
            if last.progress < self.speed {
                return false;
            }
        }
        self.items.push(BeltItem {
            item_id: item.item_id,
            count: item.count,
            progress: 0,
        });
        // Re-sort (descending progress)
        self.items.sort_by_key(|b| std::cmp::Reverse(b.progress));
        true
    }
}

// Machine inventory helpers

/// Insertion into a machine's input inventory (merge semantics).
/// Returns the slot used, or None if no room.
///
/// `pub`: used by the logistics transfer resolution (phase 5b).
pub fn insert_into_machine_input(machine: &mut Machine, item_id: u16, count: u16) -> Option<u8> {
    // Empty slot first
    for (idx, slot) in machine.input.iter().enumerate() {
        if slot.is_empty() {
            machine.input[idx] = ItemStack { item_id, count };
            return Some(idx as u8);
        }
    }
    // Merge with an existing stack of the same item
    for (idx, slot) in machine.input.iter().enumerate() {
        if slot.item_id == item_id {
            let total = slot.count as u32 + count as u32;
            // Cap at the item's real registry limit (F03/6b.3), not the old
            // hardcoded 99. An unknown id yields limit 0, so the merge is
            // refused (fail closed) rather than fabricating a ceiling.
            if total <= stack_limit(item_id) {
                machine.input[idx].count = total as u16;
                return Some(idx as u8);
            }
        }
    }
    None
}

/// Removes `count` from the item in machine output slot `slot`.
fn remove_from_machine_output(machine: &mut Machine, slot: usize, count: u16) -> bool {
    let stack = &mut machine.output[slot];
    if stack.count < count {
        return false;
    }
    stack.count -= count;
    if stack.count == 0 {
        *stack = ItemStack::EMPTY;
    }
    true
}

// Ejection of machine outputs to neighbours

/// Fixed neighbour order for ejection.
const EJECT_OFFSETS: [[i16; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 0, 1],
    [0, 0, -1],
    [0, 1, 0],
    [0, -1, 0],
];

/// Ejects machine outputs to neighbouring belts/machines (1 item per
/// machine per tick — backpressure if no target).
///
/// The InventoryTake/InventoryPut deltas synchronise the C++ view (the
/// machine node's metadata).
pub fn eject_machine_outputs(
    machines: &mut HashMap<BlockPos, Machine>,
    belts: &mut HashMap<BlockPos, Belt>,
    delta_queue: &SegQueue<SimDelta>,
) {
    // Pass 1: collect outputs pending ejection (immutable borrow — then
    // eject one by one with sequential borrows).
    let mut pending: Vec<(BlockPos, usize, u16, u16)> = Vec::new();
    for (&pos, machine) in machines.iter() {
        if let Some(out_idx) = machine.output.iter().position(|s| !s.is_empty()) {
            let stack = machine.output[out_idx];
            pending.push((pos, out_idx, stack.item_id, stack.count));
        }
    }

    // Pass 2: ejection.
    for (source_pos, out_idx, item_id, count) in pending {
        for off in EJECT_OFFSETS {
            let target = BlockPos {
                x: source_pos.x.wrapping_add(off[0]),
                y: source_pos.y.wrapping_add(off[1]),
                z: source_pos.z.wrapping_add(off[2]),
            };

            // Belt target?
            if belts.contains_key(&target) {
                let inserted = {
                    let belt = belts.get_mut(&target).unwrap();
                    belt.try_insert(BeltItem {
                        item_id,
                        count,
                        progress: 0,
                    })
                };
                if inserted {
                    if let Some(machine) = machines.get_mut(&source_pos) {
                        if remove_from_machine_output(machine, out_idx, count) {
                            // C++ view: remove from the node "output" list
                            delta_queue.push(SimDelta::inventory_take(
                                source_pos,
                                item_id,
                                count,
                                1,
                                out_idx as u8,
                            ));
                        }
                    }
                }
                // Belt full: try the next neighbour.
                continue;
            }

            // Machine target?
            if machines.contains_key(&target) {
                let slot = {
                    let target_machine = machines.get_mut(&target).unwrap();
                    insert_into_machine_input(target_machine, item_id, count)
                };
                if let Some(slot) = slot {
                    if let Some(machine) = machines.get_mut(&source_pos) {
                        if remove_from_machine_output(machine, out_idx, count) {
                            // C++ view: add to the target node "input" list
                            delta_queue
                                .push(SimDelta::inventory_put(target, item_id, count, 0, slot));
                        }
                    }
                    break;
                }
            }
            // Non-existent or full target: next neighbour.
        }
        // No target: the item stays in the output (backpressure — retried
        // at the next tick).
    }
}

// Belt tick

/// Full belt tick: advances the items, then resolves the transfers of the
/// arrived items (two passes — like the plan).
///
/// `machines`: MUTATED machine state (after tick + ejection) — belt->machine
/// transfers actually insert into it.
pub fn tick_belts(
    belts: &mut HashMap<BlockPos, Belt>,
    machines: &mut HashMap<BlockPos, Machine>,
    logistics: &mut HashMap<BlockPos, LogisticsNode>,
    delta_queue: &SegQueue<SimDelta>,
) {
    // Deterministic order (sorted positions) for fair transfers and
    // reproducible tests.
    let mut belt_positions: Vec<BlockPos> = belts.keys().copied().collect();
    belt_positions.sort_by_key(|p| (p.x, p.y, p.z));

    // Pass 1: advance items, collect arrivals. (item, source belt, target belt)
    let mut pending_transfers: Vec<(BeltItem, BlockPos, BlockPos)> = Vec::new();

    for &pos in &belt_positions {
        if let Some(belt) = belts.get_mut(&pos) {
            let (deltas, arrived) = belt.tick();
            for delta in deltas {
                delta_queue.push(delta);
            }
            let target = belt.target_pos();
            for item in arrived {
                pending_transfers.push((item, pos, target));
            }
        }
    }

    // Pass 2: resolve transfers.
    for (item, source_pos, target_pos) in pending_transfers {
        resolve_transfer(
            belts,
            machines,
            logistics,
            item,
            source_pos,
            target_pos,
            delta_queue,
        );
    }
}

/// Tries to transfer an item to a target node. The target can be: another
/// belt, a logistics node, a machine, a chest (or other).
fn resolve_transfer(
    belts: &mut HashMap<BlockPos, Belt>,
    machines: &mut HashMap<BlockPos, Machine>,
    logistics: &mut HashMap<BlockPos, LogisticsNode>,
    item: BeltItem,
    source_pos: BlockPos,
    target_pos: BlockPos,
    delta_queue: &SegQueue<SimDelta>,
) {
    // Case 1: target is a belt -> try_insert
    if belts.contains_key(&target_pos) {
        let inserted = {
            let target_belt = belts.get_mut(&target_pos).unwrap();
            target_belt.try_insert(item)
        };
        if inserted {
            return; // transferred successfully
        }
        // Target belt full: backpressure — put the item back on the source
        // belt (the plan lost it silently). The source belt just lost the
        // item on arrival: there is room.
        if let Some(source_belt) = belts.get_mut(&source_pos) {
            let _ = source_belt.try_insert(item);
        }
        return;
    }

    // Case 1b (phase 5b): target is a logistics node -> try_input. Buffer
    // full: backpressure to the source belt (upstream chain).
    if logistics.contains_key(&target_pos) {
        let inserted = {
            let target_node = logistics.get_mut(&target_pos).unwrap();
            target_node.try_input(item)
        };
        if inserted {
            return;
        }
        if let Some(source_belt) = belts.get_mut(&source_pos) {
            let _ = source_belt.try_insert(item);
        }
        return;
    }

    // Case 2: target is a machine -> real insertion into the Rust state
    // (source of truth) + sync delta for the C++ view.
    if machines.contains_key(&target_pos) {
        let slot = {
            let target_machine = machines.get_mut(&target_pos).unwrap();
            insert_into_machine_input(target_machine, item.item_id, item.count)
        };
        if let Some(slot) = slot {
            delta_queue.push(SimDelta::inventory_put(
                target_pos,
                item.item_id,
                item.count,
                0,
                slot,
            ));
            return;
        }
        // Machine full: backpressure to the source belt.
        if let Some(source_belt) = belts.get_mut(&source_pos) {
            let _ = source_belt.try_insert(item);
        }
        return;
    }

    // Case 3: target is a chest (or other node with an inventory, outside
    // the simulation) -> generic InventoryPut delta; the C++ checks whether
    // the node has an inventory and where the item lands.
    delta_queue.push(SimDelta {
        delta_type: DeltaType::InventoryPut,
        pos: target_pos,
        payload: DeltaPayload {
            inventory: InventoryPayload {
                item_id: item.item_id,
                count: item.count,
                inventory_type: 1, // output (chest)
                slot: 0,
            },
        },
    });
}
