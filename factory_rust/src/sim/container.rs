// Factory simulation containers — the Rust-authoritative content store for
// non-machine `has_inventory` nodes (`factuanti:chest` and any future
// registry-marked container).
//
// Inventory-rust-authority plan, Increment 1 / roadmap amendment A1: the
// simulation store is the SOLE authority for container content. Machines
// keep their inventories in `Machine.input/output` (sim/machine.rs); this
// module owns the other container nodes. The native `NodeMetadata`
// inventories of these nodes are transport mirrors rebuilt from this store
// after every committed batch — never a second authority.
//
// No data migration exists or is planned (development-stage worlds start
// fresh): the store begins empty and containers are created when the node is
// placed (FFI lifecycle, Increment 1c).

use super::machine::{stack_limit, ItemStack, Machine};

/// The native list-name convention (the same names `machine_inventory.cpp`
/// creates): index 0 = "input", 1 = "output". The FFI list selectors and the
/// `ContainerAction` list fields address the lists through this mapping.
pub const CONTAINER_LIST_NAMES: [&str; 2] = ["input", "output"];

// === Slot-array rules (the single source of truth) ===========================
//
// Every container-content rule lives here, over plain slot arrays: the
// `Container` lists AND the machine `[ItemStack; 4]` arrays share ONE
// implementation — no duplicated game rules (the plan's whole point).

/// Merge-then-fill placement into a slot array (the engine
/// `InventoryList::addItem` rule): merge into existing stacks of the same
/// item AND wear up to the registry stack limit, then fill empty slots.
/// Returns the leftover that did not fit — never silently dropped (F03 §5).
/// An id absent from the registry (`stack_limit == 0`) refuses the whole
/// stack. A fully absorbed stack returns `ItemStack::EMPTY` (never
/// `{item_id: X, count: 0}`).
pub fn add_to_slots(slots: &mut [ItemStack], mut stack: ItemStack) -> ItemStack {
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let limit = stack_limit(stack.item_id);
    if limit == 0 {
        // Registry-unknown item: refuse, never fabricate a ceiling.
        return stack;
    }
    let limit = limit.min(u16::MAX as u32);
    // Merge phase: same item AND same wear (tools never cross-merge with a
    // different damage state; stack_max governs the ceiling, so tools with
    // stack_max 1 never merge).
    for slot in slots.iter_mut() {
        if stack.count == 0 {
            break;
        }
        if slot.item_id == stack.item_id && slot.wear == stack.wear && slot.count > 0 {
            let room = limit.saturating_sub(slot.count as u32);
            let moved = room.min(stack.count as u32) as u16;
            slot.count = slot.count.saturating_add(moved);
            stack.count -= moved;
        }
    }
    // Fill phase: empty slots, capped at the registry limit.
    for slot in slots.iter_mut() {
        if stack.count == 0 {
            break;
        }
        if slot.is_empty() {
            let put = limit.min(stack.count as u32) as u16;
            *slot = ItemStack {
                item_id: stack.item_id,
                count: put,
                wear: stack.wear,
            };
            stack.count -= put;
        }
    }
    if stack.count == 0 {
        ItemStack::EMPTY
    } else {
        stack
    }
}

/// How many items of `stack` would fit into the exact slot WITHOUT mutating
/// — the placement rule of [`put_into_slots`] (0 = incompatible or full; a
/// registry-unknown item never fits). The player MOVE action's swap probe
/// shares this rule (single source of truth: the native `itemFits`
/// equivalence, the engine's own primitive).
pub fn fit_into_slot(slot: ItemStack, stack: ItemStack) -> u16 {
    if stack.is_empty() {
        return 0;
    }
    let limit = stack_limit(stack.item_id);
    if limit == 0 {
        return 0;
    }
    let limit = limit.min(u16::MAX as u32);
    if slot.is_empty() {
        return limit.min(stack.count as u32) as u16;
    }
    if slot.item_id == stack.item_id && slot.wear == stack.wear {
        let room = limit.saturating_sub(slot.count as u32);
        return room.min(stack.count as u32) as u16;
    }
    0
}

/// Targeted placement into an exact slot: the slot must be empty or hold the
/// SAME item AND wear (merge up to the registry limit); anything else refuses
/// (the native drag & drop compatibility rule). Returns how many items were
/// placed — the caller sees the shortfall (count - returned). An out-of-range
/// index or a registry-unknown item returns 0 (fail closed, never guessed).
/// The fit decision is [`fit_into_slot`] — the same rule the swap probe uses.
pub fn put_into_slots(slots: &mut [ItemStack], index: usize, stack: ItemStack) -> u16 {
    let Some(slot) = slots.get_mut(index) else {
        return 0;
    };
    let placed = fit_into_slot(*slot, stack);
    if placed == 0 {
        return 0;
    }
    if slot.is_empty() {
        *slot = ItemStack {
            item_id: stack.item_id,
            count: placed,
            wear: stack.wear,
        };
    } else {
        slot.count = slot.count.saturating_add(placed);
    }
    placed
}

/// Exact-slot take: returns what was actually removed (the caller sees the
/// shortfall). An out-of-range index yields the empty stack.
pub fn take_from_slots(slots: &mut [ItemStack], index: usize, count: u16) -> ItemStack {
    let Some(slot) = slots.get_mut(index) else {
        return ItemStack::EMPTY;
    };
    let take = count.min(slot.count);
    if take == 0 {
        return ItemStack::EMPTY;
    }
    let removed = ItemStack {
        item_id: slot.item_id,
        count: take,
        wear: slot.wear,
    };
    slot.count -= take;
    if slot.count == 0 {
        *slot = ItemStack::EMPTY;
    }
    removed
}

/// Room for `stack` in a slot array without mutating (0 = no room): the merge
/// phase plus the empty-slot phase, capped by the registry limit.
pub fn room_for_slots(slots: &[ItemStack], stack: ItemStack) -> u32 {
    if stack.is_empty() {
        return 0;
    }
    let limit = stack_limit(stack.item_id);
    if limit == 0 {
        return 0;
    }
    let limit = limit.min(u16::MAX as u32);
    let mut room = 0u32;
    for slot in slots {
        if room >= stack.count as u32 {
            break;
        }
        if slot.item_id == stack.item_id && slot.wear == stack.wear && slot.count > 0 {
            room += limit.saturating_sub(slot.count as u32);
        } else if slot.is_empty() {
            room += limit;
        }
    }
    room.min(stack.count as u32)
}

/// One player action against the authoritative container content (roadmap
/// amendment A1, Increment 1f). The transfer-field contract mirrors
/// `FactoryBatchOpPod` (types.rs): list indices 0 = "input", 1 = "output"
/// (mapped through [`CONTAINER_LIST_NAMES`]); slot -1 = first fitting/empty
/// (merge rule), >= 0 = exact (out-of-range refuses, never clamps).
///
/// - `TAKE`: container slot → player (the player store stays native until
///   Increment 2; the C++ applies `moved` on the native side). The source
///   slot must be exact.
/// - `PUT`: player → container. The source is the player side (`from_list`
///   -1); `item_id`/`count`/`wear` carry the source stack. `to_slot` -1 =
///   merge/first-empty, >= 0 exact.
/// - `MOVE`: container → container. Atomic: only what fits at the
///   destination leaves the source (any remainder goes back).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerAction {
    pub action: u32,
    pub from_list: i32,
    pub from_slot: i32,
    pub to_list: i32,
    pub to_slot: i32,
    pub item_id: u32,
    pub count: u32,
    pub wear: u32,
}

impl ContainerAction {
    pub const TAKE: u32 = 0;
    pub const PUT: u32 = 1;
    pub const MOVE: u32 = 2;
}

/// The outcome of a container action. `moved` is the ACTUAL moved count
/// (never the request); `leftover` is the PUT amount that did not fit (the
/// C++ returns it to the player's native store); `moved_item_id`/
/// `moved_wear` identify what left the container (TAKE/MOVE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContainerActionResult {
    pub status: u32,
    pub moved: u32,
    pub moved_item_id: u32,
    pub moved_wear: u32,
    pub leftover: u32,
}

impl ContainerActionResult {
    /// Applied (may carry a partial `moved` — the capacity rule).
    pub const APPLIED: u32 = 0;
    /// The addressed container/list/slot does not exist.
    pub const REFUSED: u32 = 1;
    /// The action itself is malformed (unknown code, zero/oversized count,
    /// registry-unknown PUT item, incompatible addressing).
    pub const INVALID: u32 = 2;
}

/// One named inventory list of a container. The list names follow the native
/// convention (`input`/`output`, the same names `machine_inventory.cpp`
/// creates), so the batch transfer list selector (0 = input, 1 = output)
/// covers containers like it covers machines.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ContainerList {
    pub name: String,
    pub slots: Vec<ItemStack>,
}

impl ContainerList {
    /// A list of `size` empty slots.
    pub fn new(name: &str, size: usize) -> Self {
        Self {
            name: name.to_string(),
            slots: vec![ItemStack::EMPTY; size],
        }
    }

    /// The slot at `index`, or `None` when out of range.
    pub fn get(&self, index: usize) -> Option<ItemStack> {
        self.slots.get(index).copied()
    }

    /// Write a slot; false when the index is out of range.
    pub fn set(&mut self, index: usize, stack: ItemStack) -> bool {
        match self.slots.get_mut(index) {
            Some(slot) => {
                *slot = stack;
                true
            }
            None => false,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// True when every slot is empty.
    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(ItemStack::is_empty)
    }
}

/// A container node's authoritative inventory (amendment A1).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Container {
    pub lists: Vec<ContainerList>,
}

impl Container {
    pub fn new() -> Self {
        Self::default()
    }

    /// Idempotent list creation, mirroring the native `createMachineMetadata`
    /// sizing rule: an existing list keeps its size, a missing list is created
    /// with `size` empty slots.
    pub fn ensure_list(&mut self, name: &str, size: usize) {
        if self.get_list_mut(name).is_none() {
            self.lists.push(ContainerList::new(name, size));
        }
    }

    pub fn get_list(&self, name: &str) -> Option<&ContainerList> {
        self.lists.iter().find(|l| l.name == name)
    }

    pub fn get_list_mut(&mut self, name: &str) -> Option<&mut ContainerList> {
        self.lists.iter_mut().find(|l| l.name == name)
    }

    /// True when every slot of every list is empty (the placement and the
    /// exhaustion check share this rule).
    pub fn is_empty(&self) -> bool {
        self.lists.iter().all(ContainerList::is_empty)
    }

    /// Add `stack` to `list`: the merge-then-fill rule of [`add_to_slots`]
    /// (the single source of truth). An absent list refuses the whole stack.
    pub fn add_item(&mut self, list_name: &str, stack: ItemStack) -> ItemStack {
        let Some(list) = self.get_list_mut(list_name) else {
            return stack;
        };
        add_to_slots(&mut list.slots, stack)
    }

    /// Take up to `count` items from a slot — the rule of [`take_from_slots`].
    /// Taking from an absent slot or list yields the empty stack.
    pub fn take_item(&mut self, list_name: &str, slot_index: usize, count: u16) -> ItemStack {
        let Some(list) = self.get_list_mut(list_name) else {
            return ItemStack::EMPTY;
        };
        take_from_slots(&mut list.slots, slot_index, count)
    }

    /// Targeted placement into an exact slot — the rule of [`put_into_slots`].
    /// Returns how many items were placed (the caller sees the shortfall).
    pub fn put_into(&mut self, list_name: &str, slot_index: usize, stack: ItemStack) -> u16 {
        let Some(list) = self.get_list_mut(list_name) else {
            return 0;
        };
        put_into_slots(&mut list.slots, slot_index, stack)
    }

    /// Room for `stack` in `list` without mutating — the rule of
    /// [`room_for_slots`].
    pub fn room_for(&self, list_name: &str, stack: ItemStack) -> u32 {
        let Some(list) = self.get_list(list_name) else {
            return 0;
        };
        room_for_slots(&list.slots, stack)
    }
}

// === Player-action application (Increment 1f authority) =====================
//
// The two store shapes under roadmap amendment A1: the machine's fixed
// `[ItemStack; 4]` arrays and the container's named lists. Both apply the
// ONE rule set above; the addressing (which list, which slot) resolves here.
// Callers validate the action structure first (`FactorySim::
// apply_container_action`); these helpers own the addressing outcomes
// (REFUSED for absent lists/slots, APPLIED with the ACTUAL moved count).

/// The container list at canonical index 0/1 (the [`CONTAINER_LIST_NAMES`]
/// mapping); `None` outside the domain.
pub fn container_list_at(container: &Container, index: i32) -> Option<&ContainerList> {
    match index {
        0 => container.get_list(CONTAINER_LIST_NAMES[0]),
        1 => container.get_list(CONTAINER_LIST_NAMES[1]),
        _ => None,
    }
}

/// Mutable twin of [`container_list_at`].
pub fn container_list_at_mut(container: &mut Container, index: i32) -> Option<&mut ContainerList> {
    match index {
        0 => container.get_list_mut(CONTAINER_LIST_NAMES[0]),
        1 => container.get_list_mut(CONTAINER_LIST_NAMES[1]),
        _ => None,
    }
}

/// The machine list at index 0/1 (0 = input, 1 = output) as a mutable slice.
fn machine_list(machine: &mut Machine, index: i32) -> &mut [ItemStack] {
    if index == 0 {
        &mut machine.input
    } else {
        &mut machine.output
    }
}

/// Apply one structurally-validated action over a machine's fixed lists.
/// Out-of-range slots refuse (REFUSED — never clamped); an empty-source TAKE
/// is a no-op success (APPLIED, moved 0). A MOVE is atomic: only what fits at
/// the destination leaves the source (any remainder goes back to the exact
/// source slot, which holds the identical item+wear).
pub fn apply_machine_action(
    machine: &mut Machine,
    action: &ContainerAction,
    count: u16,
) -> ContainerActionResult {
    let mut result = ContainerActionResult::default();
    match action.action {
        ContainerAction::TAKE => {
            if action.from_slot < 0 || action.from_slot as usize >= 4 {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let removed = {
                let src = machine_list(machine, action.from_list);
                take_from_slots(src, action.from_slot as usize, count)
            };
            result.moved = removed.count as u32;
            result.moved_item_id = removed.item_id as u32;
            result.moved_wear = removed.wear as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        ContainerAction::PUT => {
            if action.to_slot >= 0 && action.to_slot as usize >= 4 {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let stack = ItemStack {
                item_id: action.item_id as u16,
                count,
                wear: action.wear as u16,
            };
            let placed = if action.to_slot >= 0 {
                let dst = machine_list(machine, action.to_list);
                put_into_slots(dst, action.to_slot as usize, stack)
            } else {
                let dst = machine_list(machine, action.to_list);
                let leftover = add_to_slots(dst, stack);
                count - leftover.count
            };
            result.moved = placed as u32;
            result.moved_item_id = action.item_id;
            result.moved_wear = action.wear;
            result.leftover = (count - placed) as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        ContainerAction::MOVE => {
            if action.from_slot < 0 || action.from_slot as usize >= 4 {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            if action.to_slot >= 0 && action.to_slot as usize >= 4 {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let removed = {
                let src = machine_list(machine, action.from_list);
                take_from_slots(src, action.from_slot as usize, count)
            };
            if removed.is_empty() {
                result.status = ContainerActionResult::APPLIED;
                return result;
            }
            let (item_id, wear, taken) = (removed.item_id, removed.wear, removed.count);
            let placed = if action.to_slot >= 0 {
                let dst = machine_list(machine, action.to_list);
                put_into_slots(dst, action.to_slot as usize, removed)
            } else {
                let dst = machine_list(machine, action.to_list);
                let leftover = add_to_slots(dst, removed);
                taken - leftover.count
            };
            if placed < taken {
                // Atomicity: the remainder goes back to the exact source slot
                // (identical item+wear — the merge rule accepts it).
                let src = machine_list(machine, action.from_list);
                put_into_slots(
                    src,
                    action.from_slot as usize,
                    ItemStack {
                        item_id,
                        count: taken - placed,
                        wear,
                    },
                );
            }
            result.moved = placed as u32;
            result.moved_item_id = item_id as u32;
            result.moved_wear = wear as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        _ => {
            result.status = ContainerActionResult::INVALID;
        }
    }
    result
}

/// Apply one structurally-validated action over a container's named lists.
/// An absent list or an out-of-range slot refuses (REFUSED — never clamped);
/// an empty-source TAKE is a no-op success. A MOVE is atomic (remainder back,
/// destination addressed BEFORE any mutation).
pub fn apply_container_store_action(
    container: &mut Container,
    action: &ContainerAction,
    count: u16,
) -> ContainerActionResult {
    let mut result = ContainerActionResult::default();
    match action.action {
        ContainerAction::TAKE => {
            let Some(list) = container_list_at(container, action.from_list) else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if action.from_slot < 0 || action.from_slot as usize >= list.len() {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let removed = if let Some(src) = container_list_at_mut(container, action.from_list) {
                take_from_slots(&mut src.slots, action.from_slot as usize, count)
            } else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            result.moved = removed.count as u32;
            result.moved_item_id = removed.item_id as u32;
            result.moved_wear = removed.wear as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        ContainerAction::PUT => {
            let Some(list) = container_list_at(container, action.to_list) else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if action.to_slot >= 0 && action.to_slot as usize >= list.len() {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let stack = ItemStack {
                item_id: action.item_id as u16,
                count,
                wear: action.wear as u16,
            };
            let placed = if let Some(dst) = container_list_at_mut(container, action.to_list) {
                if action.to_slot >= 0 {
                    put_into_slots(&mut dst.slots, action.to_slot as usize, stack)
                } else {
                    let leftover = add_to_slots(&mut dst.slots, stack);
                    count - leftover.count
                }
            } else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            result.moved = placed as u32;
            result.moved_item_id = action.item_id;
            result.moved_wear = action.wear;
            result.leftover = (count - placed) as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        ContainerAction::MOVE => {
            // Address BOTH sides before any mutation (atomicity).
            let Some(from) = container_list_at(container, action.from_list) else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if action.from_slot < 0 || action.from_slot as usize >= from.len() {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let Some(to) = container_list_at(container, action.to_list) else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if action.to_slot >= 0 && action.to_slot as usize >= to.len() {
                result.status = ContainerActionResult::REFUSED;
                return result;
            }
            let removed = if let Some(src) = container_list_at_mut(container, action.from_list) {
                take_from_slots(&mut src.slots, action.from_slot as usize, count)
            } else {
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if removed.is_empty() {
                result.status = ContainerActionResult::APPLIED;
                return result;
            }
            let (item_id, wear, taken) = (removed.item_id, removed.wear, removed.count);
            let placed = if let Some(dst) = container_list_at_mut(container, action.to_list) {
                if action.to_slot >= 0 {
                    put_into_slots(&mut dst.slots, action.to_slot as usize, removed)
                } else {
                    let leftover = add_to_slots(&mut dst.slots, removed);
                    taken - leftover.count
                }
            } else {
                // Unreachable after the address checks above; fail closed.
                result.status = ContainerActionResult::REFUSED;
                return result;
            };
            if placed < taken {
                // Atomicity: the remainder goes back to the exact source slot
                // (identical item+wear — the merge rule accepts it). The list
                // was addressed above; a None here is impossible, and the
                // path fails closed by leaving the remainder unplaced (it
                // cannot happen: the source list exists by construction).
                if let Some(src) = container_list_at_mut(container, action.from_list) {
                    put_into_slots(
                        &mut src.slots,
                        action.from_slot as usize,
                        ItemStack {
                            item_id,
                            count: taken - placed,
                            wear,
                        },
                    );
                }
            }
            result.moved = placed as u32;
            result.moved_item_id = item_id as u32;
            result.moved_wear = wear as u32;
            result.status = ContainerActionResult::APPLIED;
        }
        _ => {
            result.status = ContainerActionResult::INVALID;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // factuanti:coal is registry id 2 with stack_max 999 (content/items.rs);
    // an unknown id exercises the fail-closed refusal.
    const COAL: u16 = 2;
    const UNKNOWN: u16 = 60000;

    fn stack(item_id: u16, count: u16, wear: u16) -> ItemStack {
        ItemStack {
            item_id,
            count,
            wear,
        }
    }

    fn chest() -> Container {
        let mut c = Container::new();
        c.ensure_list("input", 8);
        c.ensure_list("output", 8);
        c
    }

    #[test]
    fn ensure_list_is_idempotent_and_keeps_size() {
        let mut c = chest();
        assert_eq!(c.get_list("input").unwrap().len(), 8);
        c.get_list_mut("input").unwrap().set(0, stack(COAL, 5, 0));
        // A second ensure (e.g. a re-placed node's mirror sync) keeps the
        // existing list — sizes and content survive.
        c.ensure_list("input", 8);
        assert_eq!(c.get_list("input").unwrap().len(), 8);
        assert_eq!(c.get_list("input").unwrap().get(0), Some(stack(COAL, 5, 0)));
        c.ensure_list("craft", 4);
        assert_eq!(c.get_list("craft").unwrap().len(), 4);
        assert_eq!(c.lists.len(), 3);
    }

    #[test]
    fn add_item_fills_then_overflows() {
        let mut c = chest();
        // 5 coal into empty slots.
        let leftover = c.add_item("input", stack(COAL, 5, 0));
        assert_eq!(leftover, ItemStack::EMPTY);
        assert_eq!(c.get_list("input").unwrap().get(0), Some(stack(COAL, 5, 0)));
        // Filling beyond the 8-slot capacity returns the leftover.
        let mut c2 = chest();
        let leftover = c2.add_item("input", stack(COAL, 2000, 0));
        // 8 slots × 999 limit = 7992 stored, 2000 fits entirely.
        assert_eq!(leftover, ItemStack::EMPTY);
        // A stack larger than the whole list overflows deterministically.
        let mut c3 = chest();
        let leftover = c3.add_item("input", stack(COAL, 8 * 999 + 7, 0));
        assert_eq!(leftover.count, 7);
    }

    #[test]
    fn add_item_merges_same_item_and_wear_up_to_limit() {
        let mut c = chest();
        c.add_item("input", stack(COAL, 100, 0));
        let leftover = c.add_item("input", stack(COAL, 50, 0));
        assert_eq!(leftover, ItemStack::EMPTY);
        // Merged into slot 0 (100 + 50 ≤ 999), slot 1 untouched.
        assert_eq!(
            c.get_list("input").unwrap().get(0),
            Some(stack(COAL, 150, 0))
        );
        assert_eq!(c.get_list("input").unwrap().get(1), Some(ItemStack::EMPTY));
        // A different wear never cross-merges (tools stay distinct).
        c.add_item("input", stack(COAL, 10, 300));
        assert_eq!(
            c.get_list("input").unwrap().get(1),
            Some(stack(COAL, 10, 300))
        );
    }

    #[test]
    fn add_item_refuses_unknown_item() {
        let mut c = chest();
        let leftover = c.add_item("input", stack(UNKNOWN, 5, 0));
        assert_eq!(leftover.count, 5);
        assert!(c.get_list("input").unwrap().is_empty());
    }

    #[test]
    fn add_item_absent_list_refuses() {
        let mut c = chest();
        let leftover = c.add_item("nope", stack(COAL, 5, 0));
        assert_eq!(leftover.count, 5);
    }

    #[test]
    fn take_item_returns_actual_and_clears_empty() {
        let mut c = chest();
        c.add_item("input", stack(COAL, 10, 0));
        let taken = c.take_item("input", 0, 4);
        assert_eq!(taken, stack(COAL, 4, 0));
        assert_eq!(c.get_list("input").unwrap().get(0), Some(stack(COAL, 6, 0)));
        // Over-take is capped at what the slot holds.
        let taken = c.take_item("input", 0, 100);
        assert_eq!(taken, stack(COAL, 6, 0));
        assert_eq!(c.get_list("input").unwrap().get(0), Some(ItemStack::EMPTY));
        // Absent slot/list yield the empty stack.
        assert_eq!(c.take_item("input", 99, 1), ItemStack::EMPTY);
        assert_eq!(c.take_item("nope", 0, 1), ItemStack::EMPTY);
    }

    #[test]
    fn room_for_matches_add_capacity() {
        let mut c = chest();
        c.add_item("input", stack(COAL, 995, 0));
        // Slot 0 holds 995/999 → 4 merge room + 7 empty slots × 999.
        assert_eq!(c.room_for("input", stack(COAL, 10, 0)), 10);
        // A different wear only has empty-slot room (7 × 999, capped by ask).
        assert_eq!(c.room_for("input", stack(COAL, 5000, 300)), 5000);
        // Unknown item: no room.
        assert_eq!(c.room_for("input", stack(UNKNOWN, 5, 0)), 0);
    }

    #[test]
    fn is_empty_tracks_content() {
        let c = chest();
        assert!(c.is_empty());
        let mut c = chest();
        c.add_item("input", stack(COAL, 1, 0));
        assert!(!c.is_empty());
    }

    #[test]
    fn put_into_exact_slot_rules() {
        let mut c = chest();
        // Empty slot: fills up to the registry limit.
        assert_eq!(c.put_into("input", 0, stack(COAL, 5, 0)), 5);
        assert_eq!(c.get_list("input").unwrap().get(0), Some(stack(COAL, 5, 0)));
        // Same item AND wear merges up to the limit.
        assert_eq!(c.put_into("input", 0, stack(COAL, 10, 0)), 10);
        assert_eq!(
            c.get_list("input").unwrap().get(0),
            Some(stack(COAL, 15, 0))
        );
        // A different wear never merges into the exact slot.
        assert_eq!(c.put_into("input", 0, stack(COAL, 1, 300)), 0);
        // Out-of-range slot refuses.
        assert_eq!(c.put_into("input", 99, stack(COAL, 1, 0)), 0);
        // Unknown item refuses (fail closed).
        assert_eq!(c.put_into("input", 1, stack(UNKNOWN, 1, 0)), 0);
        // Absent list refuses.
        assert_eq!(c.put_into("nope", 0, stack(COAL, 1, 0)), 0);
        // Empty stack is a no-op.
        assert_eq!(c.put_into("input", 1, ItemStack::EMPTY), 0);
    }

    #[test]
    fn fit_into_slot_mirrors_the_placement_rule() {
        // The pure probe and the mutating placement share ONE rule (the
        // player MOVE swap probe reads it without mutating).
        assert_eq!(fit_into_slot(ItemStack::EMPTY, stack(COAL, 5, 0)), 5);
        assert_eq!(fit_into_slot(stack(COAL, 995, 0), stack(COAL, 10, 0)), 4);
        // Different wear: nothing fits.
        assert_eq!(fit_into_slot(stack(COAL, 5, 0), stack(COAL, 5, 300)), 0);
        // Different item: nothing fits.
        assert_eq!(fit_into_slot(stack(COAL, 5, 0), stack(UNKNOWN, 5, 0)), 0);
        // Full compatible slot: nothing fits.
        assert_eq!(fit_into_slot(stack(COAL, 999, 0), stack(COAL, 1, 0)), 0);
        // Unknown item / empty stack: never fits.
        assert_eq!(fit_into_slot(ItemStack::EMPTY, stack(UNKNOWN, 1, 0)), 0);
        assert_eq!(fit_into_slot(ItemStack::EMPTY, ItemStack::EMPTY), 0);
        // Agreement with the mutating rule on a live list.
        let mut c = chest();
        c.add_item("input", stack(COAL, 995, 0));
        let slot = c.get_list("input").unwrap().get(0).unwrap();
        let probe = fit_into_slot(slot, stack(COAL, 10, 0));
        let placed = c.put_into("input", 0, stack(COAL, 10, 0));
        assert_eq!(probe, placed);
        assert_eq!(probe, 4);
    }

    // === Player-action application (Increment 1f rules) =====================

    use crate::sim::{BlockPos, FactorySim, MachineType};

    #[test]
    fn apply_machine_action_take_and_noop() {
        let mut machine = Machine::new(BlockPos { x: 3, y: 4, z: 5 }, MachineType::Furnace);
        machine.input[0] = stack(COAL, 10, 0);
        let take = |slot: i32, count: u32| ContainerAction {
            action: ContainerAction::TAKE,
            from_list: 0,
            from_slot: slot,
            to_list: -1,
            to_slot: -1,
            item_id: 0,
            count,
            wear: 0,
        };
        let r = apply_machine_action(&mut machine, &take(0, 4), 4);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 4);
        assert_eq!(r.moved_item_id, COAL as u32);
        assert_eq!(machine.input[0].count, 6);
        // Empty source slot: a no-op success, never a mutation.
        let r = apply_machine_action(&mut machine, &take(1, 4), 4);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        // Out-of-range slot refuses (never clamped).
        let r = apply_machine_action(&mut machine, &take(4, 1), 1);
        assert_eq!(r.status, ContainerActionResult::REFUSED);
    }

    #[test]
    fn apply_machine_action_put_partial_and_leftover() {
        let mut machine = Machine::new(BlockPos { x: 0, y: 0, z: 0 }, MachineType::Furnace);
        let put = |to_slot: i32, count: u32| ContainerAction {
            action: ContainerAction::PUT,
            from_list: -1,
            from_slot: -1,
            to_list: 0,
            to_slot,
            item_id: COAL as u32,
            count,
            wear: 0,
        };
        // Exact empty slot: fills it.
        let r = apply_machine_action(&mut machine, &put(1, 3), 3);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 3);
        assert_eq!(r.leftover, 0);
        assert_eq!(machine.input[1], stack(COAL, 3, 0));
        // Merge into the same item+wear exact slot.
        let r = apply_machine_action(&mut machine, &put(1, 2), 2);
        assert_eq!(r.moved, 2);
        assert_eq!(machine.input[1], stack(COAL, 5, 0));
        // Incompatible exact slot (different wear): refuses the stack.
        let worn = ContainerAction {
            wear: 300,
            ..put(1, 2)
        };
        let r = apply_machine_action(&mut machine, &worn, 2);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(r.leftover, 2);
        assert_eq!(machine.input[1], stack(COAL, 5, 0));
        // Out-of-range slot refuses.
        let r = apply_machine_action(&mut machine, &put(4, 1), 1);
        assert_eq!(r.status, ContainerActionResult::REFUSED);
    }

    #[test]
    fn apply_machine_action_move_is_atomic() {
        let mut machine = Machine::new(BlockPos { x: 0, y: 0, z: 0 }, MachineType::Furnace);
        machine.input[0] = stack(COAL, 10, 0);
        machine.output[0] = stack(COAL, 995, 0); // limit 999 → room 4
        let move_act = |from_slot: i32, to_list: i32, to_slot: i32, count: u32| ContainerAction {
            action: ContainerAction::MOVE,
            from_list: 0,
            from_slot,
            to_list,
            to_slot,
            item_id: 0,
            count,
            wear: 0,
        };
        // Partial fit: 4 move, 6 go back (the source net-loses exactly 4).
        let r = apply_machine_action(&mut machine, &move_act(0, 1, 0, 10), 10);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 4);
        assert_eq!(machine.input[0], stack(COAL, 6, 0));
        assert_eq!(machine.output[0], stack(COAL, 999, 0));
        // Full move to an empty slot.
        machine.input[0] = stack(COAL, 5, 0);
        let r = apply_machine_action(&mut machine, &move_act(0, 1, 1, 5), 5);
        assert_eq!(r.moved, 5);
        assert_eq!(machine.input[0], ItemStack::EMPTY);
        assert_eq!(machine.output[1], stack(COAL, 5, 0));
        // Incompatible destination: nothing moves (atomic).
        machine.input[0] = stack(COAL, 5, 0);
        machine.output[2] = stack(COAL, 999, 300); // different wear
        let r = apply_machine_action(&mut machine, &move_act(0, 1, 2, 5), 5);
        assert_eq!(r.moved, 0);
        assert_eq!(machine.input[0], stack(COAL, 5, 0));
        assert_eq!(machine.output[2], stack(COAL, 999, 300));
    }

    #[test]
    fn apply_container_store_action_rules() {
        let mut c = chest();
        let put = ContainerAction {
            action: ContainerAction::PUT,
            from_list: -1,
            from_slot: -1,
            to_list: 0,
            to_slot: 2,
            item_id: COAL as u32,
            count: 7,
            wear: 0,
        };
        let r = apply_container_store_action(&mut c, &put, 7);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 7);
        assert_eq!(c.get_list("input").unwrap().get(2), Some(stack(COAL, 7, 0)));
        // Absent list index refuses.
        let absent = ContainerAction { to_list: 5, ..put };
        let r = apply_container_store_action(&mut c, &absent, 1);
        assert_eq!(r.status, ContainerActionResult::REFUSED);
        // Out-of-range slot refuses (list len 8).
        let oor = ContainerAction { to_slot: 8, ..put };
        let r = apply_container_store_action(&mut c, &oor, 1);
        assert_eq!(r.status, ContainerActionResult::REFUSED);
        // MOVE with an absent destination list: REFUSED before any mutation.
        let mut one = Container::new();
        one.ensure_list("input", 4);
        one.ensure_list("output", 4);
        one.get_list_mut("input").unwrap().set(0, stack(COAL, 5, 0));
        // The destination is addressed before any mutation: an absent list
        // refuses with the source intact.
        let mv_absent_dest = ContainerAction {
            action: ContainerAction::MOVE,
            from_list: 0,
            from_slot: 0,
            to_list: 1,
            to_slot: 0,
            item_id: 0,
            count: 5,
            wear: 0,
        };
        let mut no_dest = Container::new();
        no_dest.ensure_list("input", 4);
        no_dest
            .get_list_mut("input")
            .unwrap()
            .set(0, stack(COAL, 5, 0));
        let r = apply_container_store_action(&mut no_dest, &mv_absent_dest, 5);
        assert_eq!(r.status, ContainerActionResult::REFUSED);
        assert_eq!(
            no_dest.get_list("input").unwrap().get(0),
            Some(stack(COAL, 5, 0)),
            "source intact — the destination is addressed before any mutation"
        );
        // MOVE with an empty source: no-op success.
        let mv = mv_absent_dest; // to_list 1 exists on `one` now.
        let mv_empty = ContainerAction { from_slot: 3, ..mv };
        let r = apply_container_store_action(&mut one, &mv_empty, 5);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        // A full move between the container's lists.
        let r = apply_container_store_action(&mut one, &mv, 5);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 5);
        assert_eq!(
            one.get_list("input").unwrap().get(0),
            Some(ItemStack::EMPTY)
        );
        assert_eq!(
            one.get_list("output").unwrap().get(0),
            Some(stack(COAL, 5, 0))
        );
    }

    #[test]
    fn sim_apply_container_action_resolves_stores() {
        let mut sim = FactorySim::new(1);
        let chest_pos = BlockPos { x: 1, y: 2, z: 3 };
        let machine_pos = BlockPos { x: 9, y: 9, z: 9 };
        let put = ContainerAction {
            action: ContainerAction::PUT,
            from_list: -1,
            from_slot: -1,
            to_list: 0,
            to_slot: 0,
            item_id: COAL as u32,
            count: 1,
            wear: 0,
        };
        // Unknown position: REFUSED.
        let r = sim.apply_container_action(
            BlockPos {
                x: 50,
                y: 50,
                z: 50,
            },
            &put,
        );
        assert_eq!(r.status, ContainerActionResult::REFUSED);
        // Container store.
        assert!(sim.create_container(chest_pos, &[("input", 8), ("output", 8)]));
        let g = sim.current_generation();
        let r = sim.apply_container_action(chest_pos, &put);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 1);
        assert!(sim.current_generation() > g, "a real mutation bumps");
        // Machine store: create refuses a machine position (never doubled).
        sim.add_machine(machine_pos, MachineType::Furnace);
        assert!(!sim.create_container(machine_pos, &[("input", 4)]));
        let r = sim.apply_container_action(machine_pos, &put);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        // Malformed actions: INVALID, never guessed.
        let bad_count = ContainerAction { count: 0, ..put };
        assert_eq!(
            sim.apply_container_action(chest_pos, &bad_count).status,
            ContainerActionResult::INVALID
        );
        let unknown_item = ContainerAction {
            item_id: 60000,
            ..put
        };
        assert_eq!(
            sim.apply_container_action(chest_pos, &unknown_item).status,
            ContainerActionResult::INVALID
        );
        let bad_code = ContainerAction { action: 7, ..put };
        assert_eq!(
            sim.apply_container_action(chest_pos, &bad_code).status,
            ContainerActionResult::INVALID
        );
        let put_wrong_source = ContainerAction {
            from_list: 0,
            ..put
        };
        assert_eq!(
            sim.apply_container_action(chest_pos, &put_wrong_source)
                .status,
            ContainerActionResult::INVALID
        );
        // A no-op does not bump the generation.
        let g2 = sim.current_generation();
        let empty_take = ContainerAction {
            action: ContainerAction::TAKE,
            from_list: 0,
            from_slot: 7,
            to_list: -1,
            to_slot: -1,
            item_id: 0,
            count: 1,
            wear: 0,
        };
        let r = sim.apply_container_action(chest_pos, &empty_take);
        assert_eq!(r.status, ContainerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(sim.current_generation(), g2);
    }
}
