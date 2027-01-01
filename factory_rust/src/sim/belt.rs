// Belt (conveyor) simulation — phase 3.
//
// Items on belts are Rust data (no Luanti entities): 10 000 belts = structs,
// not 10 000 active objects.
//
// F04 step 11 transfer model: an arrived item STAYS on the belt until its
// transfer is approved — Rust-only targets (belt/logistics) remove it on a
// successful insertion, and native-crossing targets (machine/chest/unknown)
// emit a typed `TransferIntent` hint that the drained batch validates against
// the native lists and applies atomically (native postimages + belt Rust
// delta + machine-mirror reconciliation). A rejected native transfer leaves
// the ENTIRE leftover at source: no silent loss, no phantom items, no
// removal/rollback window.

use super::delta::{BeltItem, SimDelta};
use super::logistics::LogisticsNode;
use super::machine::{fuel_heat, stack_limit, ItemStack, Machine, MachineType};
use super::{BeltDirection, BlockPos};
use std::collections::{HashMap, HashSet};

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
    /// - the items that reached the belt end (to transfer). F04 step 11:
    ///   arrived items STAY on the belt (progress 255) until a transfer is
    ///   approved — the Rust-only resolution removes them on a successful
    ///   belt/logistics insertion, and the drained batch removes them through
    ///   the batch Rust delta on a native transfer approval. A rejected
    ///   native transfer therefore leaves the ENTIRE leftover at source
    ///   (backpressure) with no removal/rollback window in between.
    pub fn tick(&mut self) -> (Vec<SimDelta>, Vec<BeltItem>) {
        let mut deltas = Vec::new();
        let mut arrived = Vec::new();

        // Advance each item
        for item in &mut self.items {
            item.progress = item.progress.saturating_add(self.speed);
        }

        // Items that reached 255 have arrived: collect them WITHOUT removing
        // (the resolver / drained batch owns the removal — see above).
        for item in &self.items {
            if item.progress == BELT_MAX_PROGRESS {
                arrived.push(*item);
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

    /// Non-mutating capacity probe (F04 step 11): would `try_insert` accept
    /// this item right now? The ejection resolver uses it to PICK a target
    /// without mutating the belt — the drained batch revalidates natively and
    /// owns the actual insertion.
    pub fn can_insert(&self, item: &BeltItem) -> bool {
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
        let _ = item;
        true
    }

    /// Removes the first item matching (item_id, count) — the resolver's
    /// removal of an arrived item approved for a Rust-only transfer.
    /// Returns false when no matching item is on the belt (the caller then
    /// does NOT insert into the target: never duplicate).
    pub fn remove_item(&mut self, item_id: u16, count: u16) -> bool {
        if let Some(idx) = self
            .items
            .iter()
            .position(|i| i.item_id == item_id && i.count == count)
        {
            self.items.remove(idx);
            true
        } else {
            false
        }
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
/// F04 step 11: the worker no longer mutates machine mirrors for transfers
/// (the drained batch owns the native move + mirror reconciliation), so this
/// insertion rule is consumed by the F12 inserter path and locked by its
/// direct test until then — transitional allow, removed once wired.
#[allow(dead_code)]
pub fn insert_into_machine_input(machine: &mut Machine, item_id: u16, count: u16) -> Option<u8> {
    // Empty slot first
    for (idx, slot) in machine.input.iter().enumerate() {
        if slot.is_empty() {
            machine.input[idx] = ItemStack {
                item_id,
                count,
                wear: 0,
            };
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

/// F04 step 11: non-mutating capacity probe for a machine input — would
/// `insert_into_machine_input` accept this stack right now (empty slot, or a
/// same-item merge within the registry stack limit)? The ejection resolver
/// uses it to PICK a target hint; the drained batch revalidates against the
/// native input list and owns the actual insertion.
pub fn machine_input_can_accept(machine: &Machine, item_id: u16, count: u16) -> bool {
    // Generator fuel slots accept fuels only — the same rule the container
    // insert path enforces (FactorySim::slot_accepts). Without it, ejection
    // dumps non-fuel output (ore, gangue) into a neighbouring generator,
    // where the burn plan skips it: the item vanishes from the source machine
    // and is stranded in the generator (the "output de-pop" bug).
    if machine.machine_type == MachineType::Generator && fuel_heat(item_id) == 0 {
        return false;
    }
    for slot in machine.input.iter() {
        if slot.is_empty() {
            return true;
        }
    }
    for slot in machine.input.iter() {
        if slot.item_id == item_id {
            let total = slot.count as u32 + count as u32;
            if total <= stack_limit(item_id) {
                return true;
            }
        }
    }
    false
}

/// Ejects machine outputs to neighbouring belts/machines (1 item per
/// machine per tick — backpressure if no target).
///
/// F04 step 11: ejection is HINT-ONLY for the native side — the machine
/// output list, the target belt and the target machine input are NOT mutated
/// here. The worker emits a typed `TransferIntent` delta (collected as an
/// `OP_KIND_TRANSFER` drained-batch hint); the batch validates the native
/// source/destination lists, applies the approved move (native postimages +
/// belt insertion through the batch Rust delta) and reconciles the machine
/// mirrors from the actual native readback. A rejected ejection therefore
/// leaves the item in the machine output with the ENTIRE leftover at source
/// — never a phantom belt item, never a silent return.
pub fn eject_machine_outputs(
    machines: &mut HashMap<BlockPos, Machine>,
    belts: &mut HashMap<BlockPos, Belt>,
    deltas: &mut Vec<SimDelta>,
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

            // Belt target? Probe capacity WITHOUT mutating — the approved
            // transfer inserts the item through the batch Rust delta.
            if belts.contains_key(&target) {
                let item = BeltItem {
                    item_id,
                    count,
                    progress: 0,
                };
                let can = belts
                    .get(&target)
                    .is_some_and(|belt| belt.can_insert(&item));
                if can {
                    // Native source: the machine's output list slot. The
                    // batch decrements it and inserts into the belt.
                    deltas.push(SimDelta::transfer_intent(
                        source_pos,
                        target,
                        item_id,
                        count,
                        1, // from: machine "output" list
                        0, // to: belt (Rust-only endpoint — lists ignored)
                        out_idx as i16,
                        -1, // first fitting belt position
                    ));
                    // One intent per stack: emitting one per insertable
                    // neighbour would rely on batch-side dedup alone.
                    break;
                }
                // Belt full: try the next neighbour.
                continue;
            }

            // Machine target? Probe the input mirror WITHOUT mutating — the
            // batch validates the native input list and owns the insertion.
            if machines.contains_key(&target) {
                let can = machines
                    .get(&target)
                    .is_some_and(|m| machine_input_can_accept(m, item_id, count));
                if can {
                    deltas.push(SimDelta::transfer_intent(
                        source_pos,
                        target,
                        item_id,
                        count,
                        1, // from: machine "output" list
                        0, // to: machine "input" list (first fitting slot)
                        out_idx as i16,
                        -1,
                    ));
                    break;
                }
            }
            // Non-existent, full or unknown target: next neighbour.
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
    container_positions: &HashSet<BlockPos>,
    deltas: &mut Vec<SimDelta>,
) {
    // Deterministic order (sorted positions) for fair transfers and
    // reproducible tests.
    let mut belt_positions: Vec<BlockPos> = belts.keys().copied().collect();
    belt_positions.sort_by_key(|p| (p.x, p.y, p.z));

    // Pass 1: advance items, collect arrivals. (item, source belt, target belt)
    let mut pending_transfers: Vec<(BeltItem, BlockPos, BlockPos)> = Vec::new();

    for &pos in &belt_positions {
        if let Some(belt) = belts.get_mut(&pos) {
            let (tick_deltas, arrived) = belt.tick();
            for delta in tick_deltas {
                deltas.push(delta);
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
            container_positions,
            item,
            source_pos,
            target_pos,
            deltas,
        );
    }
}

/// Tries to transfer an item to a target node. The target can be: another
/// belt, a logistics node, a machine, a chest (or other).
///
/// F04 step 11: the arrived item STAYS on the source belt (see `Belt::tick`)
/// until the transfer is approved. Rust-only targets (belt/logistics) remove
/// it from the source on a successful insertion; native-crossing targets
/// (machine/known container) emit a typed `TransferIntent` hint — the drained
/// batch validates the native destination, removes the item from the source
/// belt through the batch Rust delta on approval, and leaves the ENTIRE
/// leftover on the belt on rejection (backpressure, never a silent loss).
#[allow(clippy::too_many_arguments)]
fn resolve_transfer(
    belts: &mut HashMap<BlockPos, Belt>,
    machines: &mut HashMap<BlockPos, Machine>,
    logistics: &mut HashMap<BlockPos, LogisticsNode>,
    container_positions: &HashSet<BlockPos>,
    item: BeltItem,
    source_pos: BlockPos,
    target_pos: BlockPos,
    deltas: &mut Vec<SimDelta>,
) {
    // Case 1: target is a belt -> probe capacity, then remove-from-source +
    // insert (Rust-only transfer; the item never leaves the belt before the
    // insertion is approved).
    if belts.contains_key(&target_pos) {
        let can = belts.get(&target_pos).is_some_and(|b| b.can_insert(&item));
        if can {
            if let Some(source_belt) = belts.get_mut(&source_pos) {
                if source_belt.remove_item(item.item_id, item.count) {
                    if let Some(target_belt) = belts.get_mut(&target_pos) {
                        target_belt.try_insert(item);
                    }
                }
            }
            return;
        }
        // Target belt full: backpressure — the item stays on the source belt
        // (it never left), retried at the next tick.
        return;
    }

    // Case 1b (phase 5b): target is a logistics node -> try_input; on success
    // remove from the source belt. Buffer full: backpressure — the item stays
    // on the source belt (upstream chain).
    if logistics.contains_key(&target_pos) {
        let inserted = {
            let target_node = logistics.get_mut(&target_pos).unwrap();
            target_node.try_input(item)
        };
        if inserted {
            if let Some(source_belt) = belts.get_mut(&source_pos) {
                source_belt.remove_item(item.item_id, item.count);
            }
            return;
        }
        return;
    }

    // Case 2: target is a machine -> typed transfer intent (native input
    // list). The item stays on the source belt until the batch approves; the
    // batch removes it through the belt Rust delta and writes the native
    // input list.
    if machines.contains_key(&target_pos) {
        deltas.push(SimDelta::transfer_intent(
            source_pos,
            target_pos,
            item.item_id,
            item.count,
            0, // from: belt (Rust-only endpoint — lists ignored)
            0, // to: machine "input" list (first fitting slot)
            -1,
            -1,
        ));
        return;
    }

    // Case 3: target is a known container (chest) -> typed transfer intent;
    // the batch validates the native chest list, applies the approved move
    // and reports the actual `moved` (a full chest leaves the ENTIRE leftover
    // on the source belt). Any other unknown target (stone, air, ...): no
    // intent — the item stays on the source belt (backpressure) instead of
    // spamming a refused operation every tick.
    if !container_positions.contains(&target_pos) {
        return;
    }
    deltas.push(SimDelta::transfer_intent(
        source_pos,
        target_pos,
        item.item_id,
        item.count,
        0, // from: belt (Rust-only endpoint — lists ignored)
        1, // to: chest "output" list (first fitting slot)
        -1,
        -1,
    ));
}
