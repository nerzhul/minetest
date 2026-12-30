// Player inventories — the Rust-authoritative store for player-side content
// (inventory-rust-authority Increment 2, roadmap amendment A2).
//
// The engine's `RemotePlayer::inventory` (native `Inventory`) becomes the
// TRANSPORT MIRROR: `SendInventory` serializes from it, the SAO/Lua surface
// reads and writes it through the adapter FFI, and this store decides the
// content. The slot rules are SHARED with the containers (the single source
// of truth in `container.rs`), so player and container inventories enforce
// identical stack limits, the same-wear merge rule and fail-closed behavior.
//
// Persistence home: the `PLAYER_INVENTORIES` section of `factuanti.db` (Q3
// default — the simulation store; Q4 approved the sequential sub-steps).
// Player identity is the canonical player key (the player NAME — the same
// scheme the guidance/ownership FFI keys on).
//
// No data migration exists or is planned (development-stage worlds start
// fresh). The 2b load-path hook seeds a player's store from the native
// inventory ONCE (bootstrap: `factory_player_inventory_create` refuses to
// overwrite an existing store, so the authority is never replaced after the
// first touch).

use super::container::{
    add_to_slots, fit_into_slot, put_into_slots, room_for_slots, take_from_slots,
};
use super::machine::ItemStack;

/// One named inventory list of a player. The engine list names: `main`
/// (32 slots), `craft` (9), `craftpreview` (1), `craftresult` (1) — plus the
/// modder-created detached lists (dynamic names and sizes, loaded by
/// `ServerEnvironment::loadPlayerFromStorage`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PlayerList {
    pub name: String,
    pub slots: Vec<ItemStack>,
}

impl PlayerList {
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

/// A player's authoritative inventory (amendment A2).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PlayerInventory {
    pub lists: Vec<PlayerList>,
}

impl PlayerInventory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Idempotent list creation (mirrors `Container::ensure_list`): an
    /// existing list keeps its size, a missing list is created with `size`
    /// empty slots. The bootstrap seed and the 2b load hook share this rule.
    pub fn ensure_list(&mut self, name: &str, size: usize) {
        if self.get_list_mut(name).is_none() {
            self.lists.push(PlayerList::new(name, size));
        }
    }

    pub fn get_list(&self, name: &str) -> Option<&PlayerList> {
        self.lists.iter().find(|l| l.name == name)
    }

    pub fn get_list_mut(&mut self, name: &str) -> Option<&mut PlayerList> {
        self.lists.iter_mut().find(|l| l.name == name)
    }

    /// True when every slot of every list is empty.
    pub fn is_empty(&self) -> bool {
        self.lists.iter().all(PlayerList::is_empty)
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

/// A player action against the authoritative inventory (Increment 2b). The
/// lists are addressed BY NAME (the engine's dynamic list names — `main`,
/// `craft`, `craftpreview`, `craftresult`, detached lists); a slot of -1 is
/// the merge/first-empty rule, >= 0 is exact (out-of-range refuses, never
/// clamps).
///
/// - `TAKE`: extract from `from_list`/`from_slot` (exact slot required) —
///   the caller re-inserts the extracted stack elsewhere (a container take
///   under one transaction) or drops it (the native drop destroys the stack
///   unless the item-level `on_drop` spawns an entity).
/// - `PUT`: insert the external source stack (`item_id`/`count`/`wear`) into
///   `to_list` (exact slot, or -1 = merge/first-empty). `from_list` must be
///   empty — the source is external (a container store or the native side
///   during the bootstrap window).
/// - `MOVE`: `from_list`/`from_slot` → `to_list` within the SAME player —
///   atomic (only what fits at the destination leaves the source). The exact
///   destination mirrors the ENGINE's move rules (Increment 2b): when nothing
///   fits at the exact destination slot (incompatible stack, or a full
///   compatible stack — the `itemFits` rest equals the source), the two FULL
///   stacks are EXCHANGED (the engine's swap: `restitem.count == src.count`
///   → `moveItem`'s forced `changeItem` exchange; the request `count` is
///   ignored — a swap always moves the full source stack). A `to_slot` of -1
///   is the merge/first-empty rule (the shift-click `moveSomewhere`
///   distribution — never a swap, matching the engine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInventoryAction {
    pub action: u32,
    pub from_list: String,
    pub from_slot: i32,
    pub to_list: String,
    pub to_slot: i32,
    /// PUT: the external source stack identity.
    pub item_id: u32,
    pub count: u32,
    pub wear: u32,
}

impl PlayerInventoryAction {
    pub const TAKE: u32 = 0;
    pub const PUT: u32 = 1;
    pub const MOVE: u32 = 2;
    pub const CLEAR: u32 = 3;
}

/// The outcome of a player action (the FFI maps it to
/// `FactoryPlayerActionResultPod`). `moved` is the ACTUAL moved count (never
/// the request); `leftover` is the PUT amount that did not fit; `moved_item_id`
/// /`moved_wear` identify what left the source (TAKE/MOVE); `swapped` is set
/// when a MOVE executed the engine's exact-slot swap rule (nothing fit at the
/// destination — the FULL stacks were exchanged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlayerActionResult {
    pub status: u32,
    pub moved: u32,
    pub moved_item_id: u32,
    pub moved_wear: u32,
    pub leftover: u32,
    /// 1 when the MOVE swapped the two exact slots (the engine's swap rule),
    /// 0 otherwise. `moved` then carries the FULL source stack count.
    pub swapped: u32,
}

impl PlayerActionResult {
    /// Applied (may carry a partial `moved` — the capacity rule).
    pub const APPLIED: u32 = 0;
    /// The addressed player/list/slot does not exist.
    pub const REFUSED: u32 = 1;
    /// The action itself is malformed (unknown code, zero/oversized count,
    /// registry-unknown PUT item, incompatible addressing).
    pub const INVALID: u32 = 2;
}

/// Apply one validated player action over the store (the `FactorySim` method
/// owns the validation and the generation discipline; this function owns the
/// addressing outcomes — REFUSED for absent lists/slots, APPLIED with the
/// ACTUAL moved count). The slot rules are the shared container functions
/// (single source of truth: stack limits, same-wear merges, fail-closed).
pub fn apply_player_store_action(
    inventory: &mut PlayerInventory,
    action: &PlayerInventoryAction,
    count: u16,
) -> PlayerActionResult {
    let mut result = PlayerActionResult::default();
    match action.action {
        PlayerInventoryAction::TAKE => {
            let Some(list) = inventory.get_list(&action.from_list) else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            if action.from_slot < 0 || action.from_slot as usize >= list.len() {
                result.status = PlayerActionResult::REFUSED;
                return result;
            }
            let removed = if let Some(src) = inventory.get_list_mut(&action.from_list) {
                take_from_slots(&mut src.slots, action.from_slot as usize, count)
            } else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            result.moved = removed.count as u32;
            result.moved_item_id = removed.item_id as u32;
            result.moved_wear = removed.wear as u32;
            result.status = PlayerActionResult::APPLIED;
        }
        PlayerInventoryAction::PUT => {
            let Some(list) = inventory.get_list(&action.to_list) else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            if action.to_slot >= 0 && action.to_slot as usize >= list.len() {
                result.status = PlayerActionResult::REFUSED;
                return result;
            }
            let stack = ItemStack {
                item_id: action.item_id as u16,
                count,
                wear: action.wear as u16,
            };
            let placed = if let Some(dst) = inventory.get_list_mut(&action.to_list) {
                if action.to_slot >= 0 {
                    put_into_slots(&mut dst.slots, action.to_slot as usize, stack)
                } else {
                    let leftover = add_to_slots(&mut dst.slots, stack);
                    count - leftover.count
                }
            } else {
                // Unreachable after the address check above; fail closed.
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            result.moved = placed as u32;
            result.moved_item_id = action.item_id;
            result.moved_wear = action.wear;
            result.leftover = (count - placed) as u32;
            result.status = PlayerActionResult::APPLIED;
        }
        PlayerInventoryAction::MOVE => {
            // Address BOTH sides before any mutation (atomicity).
            let Some(from) = inventory.get_list(&action.from_list) else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            if action.from_slot < 0 || action.from_slot as usize >= from.len() {
                result.status = PlayerActionResult::REFUSED;
                return result;
            }
            let Some(to) = inventory.get_list(&action.to_list) else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            if action.to_slot >= 0 && action.to_slot as usize >= to.len() {
                result.status = PlayerActionResult::REFUSED;
                return result;
            }
            if action.from_list == action.to_list && action.from_slot == action.to_slot {
                // The engine's same-slot no-op: never a mutation.
                result.status = PlayerActionResult::APPLIED;
                return result;
            }
            // Source read (no mutation yet — the probe decides move vs swap).
            let src_slot = from
                .get(action.from_slot as usize)
                .unwrap_or(ItemStack::EMPTY);
            if src_slot.is_empty() {
                // Empty source: a no-op success, never a mutation.
                result.status = PlayerActionResult::APPLIED;
                return result;
            }
            let want = count.min(src_slot.count);
            let src_clamped = ItemStack {
                item_id: src_slot.item_id,
                count: want,
                wear: src_slot.wear,
            };

            if action.to_slot >= 0 {
                let dst_slot = to.get(action.to_slot as usize).unwrap_or(ItemStack::EMPTY);
                let fits = fit_into_slot(dst_slot, src_clamped);
                if fits == 0 {
                    // === SWAP (the engine's exact-slot rule) =================
                    // Nothing fits (incompatible, or a full compatible stack —
                    // the `itemFits` rest equals the source): the two FULL
                    // stacks are exchanged (the engine re-reads the FULL source
                    // stack and force-exchanges via `changeItem`; the request
                    // count is ignored).
                    {
                        let Some(dst) = inventory.get_list_mut(&action.to_list) else {
                            result.status = PlayerActionResult::REFUSED;
                            return result;
                        };
                        dst.set(action.to_slot as usize, src_slot);
                    }
                    {
                        let Some(src) = inventory.get_list_mut(&action.from_list) else {
                            result.status = PlayerActionResult::REFUSED;
                            return result;
                        };
                        src.set(action.from_slot as usize, dst_slot);
                    }
                    result.moved = src_slot.count as u32;
                    result.moved_item_id = src_slot.item_id as u32;
                    result.moved_wear = src_slot.wear as u32;
                    result.swapped = 1;
                    result.status = PlayerActionResult::APPLIED;
                    return result;
                }
                let move_count = want.min(fits);
                let removed = if let Some(src) = inventory.get_list_mut(&action.from_list) {
                    take_from_slots(&mut src.slots, action.from_slot as usize, move_count)
                } else {
                    result.status = PlayerActionResult::REFUSED;
                    return result;
                };
                let placed = if let Some(dst) = inventory.get_list_mut(&action.to_list) {
                    put_into_slots(&mut dst.slots, action.to_slot as usize, removed)
                } else {
                    result.status = PlayerActionResult::REFUSED;
                    return result;
                };
                if placed < move_count {
                    // Probe/placement divergence (cannot happen under the
                    // shared rule): the shortfall goes back to the source.
                    if let Some(src) = inventory.get_list_mut(&action.from_list) {
                        put_into_slots(
                            &mut src.slots,
                            action.from_slot as usize,
                            ItemStack {
                                item_id: src_slot.item_id,
                                count: move_count - placed,
                                wear: src_slot.wear,
                            },
                        );
                    }
                }
                result.moved = placed as u32;
                result.moved_item_id = src_slot.item_id as u32;
                result.moved_wear = src_slot.wear as u32;
                result.status = PlayerActionResult::APPLIED;
            } else {
                // to_slot -1: merge/first-empty (the moveSomewhere
                // distribution — never a swap, matching the engine).
                let removed = if let Some(src) = inventory.get_list_mut(&action.from_list) {
                    take_from_slots(&mut src.slots, action.from_slot as usize, want)
                } else {
                    result.status = PlayerActionResult::REFUSED;
                    return result;
                };
                if removed.is_empty() {
                    result.status = PlayerActionResult::APPLIED;
                    return result;
                }
                let (item_id, wear, taken) = (removed.item_id, removed.wear, removed.count);
                let placed = if let Some(dst) = inventory.get_list_mut(&action.to_list) {
                    let leftover = add_to_slots(&mut dst.slots, removed);
                    taken - leftover.count
                } else {
                    result.status = PlayerActionResult::REFUSED;
                    return result;
                };
                if placed < taken {
                    // Atomicity: the remainder goes back to the exact source
                    // slot (identical item+wear — the merge rule accepts it).
                    if let Some(src) = inventory.get_list_mut(&action.from_list) {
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
                result.status = PlayerActionResult::APPLIED;
            }
        }
        PlayerInventoryAction::CLEAR => {
            // Increment 3b-iv: empty the whole `from_list` (the /clearinv
            // admin command) — every slot back to EMPTY. `moved` carries the
            // TOTAL count cleared, so the generation bumps only when
            // something was actually removed (an already-empty list is a
            // no-op success, never a mutation).
            let Some(list) = inventory.get_list_mut(&action.from_list) else {
                result.status = PlayerActionResult::REFUSED;
                return result;
            };
            let mut cleared = 0u32;
            for slot in list.slots.iter_mut() {
                if !slot.is_empty() {
                    cleared += slot.count as u32;
                    *slot = ItemStack::EMPTY;
                }
            }
            result.moved = cleared;
            result.status = PlayerActionResult::APPLIED;
        }
        _ => {
            result.status = PlayerActionResult::INVALID;
        }
    }
    result
}

// === Player craft (Increment 2b-iii, amendment A2) ==========================
//
// The Rust-authoritative shapeless craft matcher + apply over the player
// store's "craft" grid. The engine's craft path (ICraftAction::apply) keeps
// its callback ORDERING in C++ (item_CraftPredict before the consume,
// item_OnCraft with the pre-consumption grid snapshot after, the actionstream
// log) — but the MATCH, the CONSUMPTION and the craftresult ADD are decided
// here (the single source of truth), mirroring the engine's
// CraftDefinitionShapeless::check + craftDecrementInput + itemFits exactly.

/// Craft status codes (mirrored by the FFI POD `FactoryPlayerCraftResultPod`).
pub mod craft_status {
    /// predict: the grid matched a recipe (the output identity is returned).
    pub const MATCHED: u32 = 1;
    /// predict: no recipe matched (the grid is empty or uncraftable).
    pub const NO_MATCH: u32 = 2;
    /// apply: one craft executed (the grid consumed, the result added).
    pub const APPLIED: u32 = 3;
    /// apply: the re-match found nothing (the grid changed after predict).
    pub const REFUSED_NO_MATCH: u32 = 4;
    /// apply: craftresult[0] cannot take the output FULLY (the engine's
    /// `itemFits` requires the whole stack — a partial room refuses).
    pub const REFUSED_RESULT_FULL: u32 = 5;
    /// predict/apply: the player has no store, or a required list is missing.
    pub const REFUSED_NO_INVENTORY: u32 = 6;
}

/// The outcome of a craft predict/apply (the FFI maps it to
/// `FactoryPlayerCraftResultPod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CraftOutcome {
    pub status: u32,
    /// apply: 1 when this iteration crafted, else 0.
    pub crafted: u32,
    pub output_item_id: u32,
    /// The per-craft output count.
    pub output_count: u32,
    /// Always 0 — a fresh craft never carries wear.
    pub output_wear: u32,
    /// Always 0 — the Factuanti craft registry defines NO replacement items
    /// (the engine's replacement mechanism — buckets etc. — has nothing to
    /// carry; `craft_registration.cpp` passes empty `CraftReplacements`).
    pub replacement_count: u32,
}

/// The item ids of the FILLED "craft" grid slots — the matcher input. One
/// entry per filled slot (the engine's per-slot shapeless rule: the stack
/// COUNT is irrelevant to the match). The store occupancy invariant
/// (`item_id != 0 ⟺ count != 0`) makes this equivalent to the engine's
/// `!name.empty()` filter.
fn craft_grid_ids(inventory: &PlayerInventory) -> Vec<u16> {
    let mut ids = Vec::new();
    if let Some(grid) = inventory.get_list("craft") {
        for slot in &grid.slots {
            if slot.item_id != 0 && slot.count != 0 {
                ids.push(slot.item_id);
            }
        }
    }
    ids
}

/// predict: match the grid against the approved shapeless set (READ-ONLY —
/// no mutation, no generation bump). The output identity is returned for the
/// C++ `item_CraftPredict` callback; the fit check lives in [`craft_apply`].
pub fn craft_predict(inventory: &PlayerInventory) -> CraftOutcome {
    let mut out = CraftOutcome::default();
    if inventory.get_list("craft").is_none() {
        out.status = craft_status::REFUSED_NO_INVENTORY;
        return out;
    }
    let ids = craft_grid_ids(inventory);
    match crate::content::crafts::match_shapeless(&ids) {
        Some(m) => {
            out.status = craft_status::MATCHED;
            out.output_item_id = m.output_id as u32;
            out.output_count = m.output_count as u32;
        }
        None => {
            out.status = craft_status::NO_MATCH;
        }
    }
    out
}

/// apply: ONE craft iteration — re-match (the engine re-runs the matcher at
/// consume time, so a `item_CraftPredict` callback that mutated the grid is
/// reflected), fit-check craftresult[0] for a FULL placement, consume one
/// item from each filled grid slot, add the output to craftresult[0]. Mutates
/// the store (the caller bumps the generation).
pub fn craft_apply(inventory: &mut PlayerInventory) -> CraftOutcome {
    let mut out = CraftOutcome::default();
    if inventory.get_list("craft").is_none() || inventory.get_list("craftresult").is_none() {
        out.status = craft_status::REFUSED_NO_INVENTORY;
        return out;
    }
    let ids = craft_grid_ids(inventory);
    let Some(m) = crate::content::crafts::match_shapeless(&ids) else {
        out.status = craft_status::REFUSED_NO_MATCH;
        return out;
    };
    let output = ItemStack {
        item_id: m.output_id,
        count: m.output_count,
        wear: 0,
    };
    // The result slot must take the output FULLY (the engine's
    // `list_craftresult->itemFits(0, crafted)` gates the loop: an empty slot
    // accepts anything, a compatible slot needs room for the WHOLE stack, an
    // incompatible slot refuses).
    let fits = {
        let result = inventory
            .get_list("craftresult")
            .expect("craftresult checked above");
        let slot0 = result.get(0).unwrap_or(ItemStack::EMPTY);
        slot0.is_empty() || fit_into_slot(slot0, output) >= output.count
    };
    if !fits {
        out.status = craft_status::REFUSED_RESULT_FULL;
        return out;
    }
    // Consume one from each filled grid slot (the engine's
    // `craftDecrementInput`: `remove(1)` per non-empty stack; the wear of a
    // partially-consumed tool stack is preserved). A slot reaching zero is
    // cleared to the store's empty invariant.
    if let Some(grid) = inventory.get_list_mut("craft") {
        for slot in grid.slots.iter_mut() {
            if slot.count != 0 {
                slot.count = slot.count.saturating_sub(1);
                if slot.count == 0 {
                    *slot = ItemStack::EMPTY;
                }
            }
        }
    }
    // Add the output to craftresult[0] (the exact-slot merge — the engine's
    // `addItem(0, crafted)` after the fit gate passed).
    if let Some(result) = inventory.get_list_mut("craftresult") {
        put_into_slots(&mut result.slots, 0, output);
    }
    out.status = craft_status::APPLIED;
    out.crafted = 1;
    out.output_item_id = m.output_id as u32;
    out.output_count = m.output_count as u32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::BlockPos;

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

    /// The engine's standard player shape (player.cpp: main 32, craft 9,
    /// craftpreview 1, craftresult 1).
    fn standard_player() -> PlayerInventory {
        let mut inv = PlayerInventory::new();
        inv.ensure_list("main", 32);
        inv.ensure_list("craft", 9);
        inv.ensure_list("craftpreview", 1);
        inv.ensure_list("craftresult", 1);
        inv
    }

    #[test]
    fn ensure_list_is_idempotent_and_keeps_size() {
        let mut inv = standard_player();
        assert_eq!(inv.get_list("main").unwrap().len(), 32);
        inv.get_list_mut("main").unwrap().set(0, stack(COAL, 5, 0));
        // A second ensure (the bootstrap seed re-running) keeps the list —
        // sizes and content survive.
        inv.ensure_list("main", 32);
        assert_eq!(inv.get_list("main").unwrap().len(), 32);
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 5, 0))
        );
        inv.ensure_list("hand", 1);
        assert_eq!(inv.get_list("hand").unwrap().len(), 1);
        assert_eq!(inv.lists.len(), 5);
    }

    #[test]
    fn add_take_put_share_the_container_rules() {
        let mut inv = standard_player();
        // Merge-then-fill into main.
        let leftover = inv.add_item("main", stack(COAL, 5, 0));
        assert_eq!(leftover, ItemStack::EMPTY);
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 5, 0))
        );
        // A different wear never cross-merges.
        inv.add_item("main", stack(COAL, 10, 300));
        assert_eq!(
            inv.get_list("main").unwrap().get(1),
            Some(stack(COAL, 10, 300))
        );
        // Unknown items refuse (fail closed).
        let refused = inv.add_item("main", stack(UNKNOWN, 5, 0));
        assert_eq!(refused.count, 5);
        // Take from an exact slot.
        let taken = inv.take_item("main", 0, 4);
        assert_eq!(taken, stack(COAL, 4, 0));
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 1, 0))
        );
        // Absent slot/list yield the empty stack.
        assert_eq!(inv.take_item("main", 99, 1), ItemStack::EMPTY);
        assert_eq!(inv.take_item("nope", 0, 1), ItemStack::EMPTY);
        // Exact-slot placement: empty slot accepts, incompatible refuses.
        assert_eq!(inv.put_into("craft", 0, stack(COAL, 3, 0)), 3);
        assert_eq!(inv.put_into("craft", 0, stack(COAL, 1, 300)), 0);
        // Room for.
        assert!(inv.room_for("main", stack(COAL, 1, 0)) > 0);
        assert_eq!(inv.room_for("main", stack(UNKNOWN, 1, 0)), 0);
    }

    #[test]
    fn is_empty_tracks_content() {
        let mut inv = PlayerInventory::new();
        inv.ensure_list("main", 4);
        assert!(inv.is_empty());
        inv.add_item("main", stack(COAL, 1, 0));
        assert!(!inv.is_empty());
    }

    // === The FactorySim-level action rules ================================

    /// One player action (list names addressed directly).
    #[allow(clippy::too_many_arguments)]
    fn action(
        kind: u32,
        from_list: &str,
        from_slot: i32,
        to_list: &str,
        to_slot: i32,
        item_id: u32,
        count: u32,
        wear: u32,
    ) -> PlayerInventoryAction {
        PlayerInventoryAction {
            action: kind,
            from_list: from_list.to_string(),
            from_slot,
            to_list: to_list.to_string(),
            to_slot,
            item_id,
            count,
            wear,
        }
    }

    #[test]
    fn player_action_validation_fails_closed() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8)]));
        // Unknown player: REFUSED.
        let r = sim.apply_player_action(
            "bob",
            &action(PlayerInventoryAction::TAKE, "main", 0, "", -1, 0, 1, 0),
        );
        assert_eq!(r.status, PlayerActionResult::REFUSED);
        // Zero count: INVALID.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::TAKE, "main", 0, "", -1, 0, 0, 0),
        );
        assert_eq!(r.status, PlayerActionResult::INVALID);
        // TAKE without an exact source slot: INVALID.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::TAKE, "main", -1, "", -1, 0, 1, 0),
        );
        assert_eq!(r.status, PlayerActionResult::INVALID);
        // PUT with a non-empty from_list: INVALID (the source is external).
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "main",
                0,
                "main",
                0,
                COAL as u32,
                1,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::INVALID);
        // PUT of a registry-unknown item: INVALID.
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "main",
                0,
                UNKNOWN as u32,
                1,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::INVALID);
        // Absent list: REFUSED.
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "nope",
                0,
                COAL as u32,
                1,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::REFUSED);
    }

    #[test]
    fn player_action_move_is_atomic_and_bumps_generation() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8), ("craft", 9)]));
        // Seed main slot 0 with 10 coal through the public apply API (a PUT
        // into the exact slot).
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "main",
                0,
                COAL as u32,
                10,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 10);
        let g = sim.current_generation();
        // MOVE main[0] -> craft[0], 4 items.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 0, "craft", 0, 0, 4, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 4);
        assert_eq!(r.moved_item_id, COAL as u32);
        assert!(sim.current_generation() > g, "a real mutation bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 6, 0))
        );
        assert_eq!(
            inv.get_list("craft").unwrap().get(0),
            Some(stack(COAL, 4, 0))
        );
        // An empty source MOVE is a no-op success — no bump.
        let g2 = sim.current_generation();
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 7, "craft", 1, 0, 3, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(sim.current_generation(), g2);
    }

    #[test]
    fn player_action_clear_empties_the_list() {
        // Increment 3b-iv: CLEAR empties an entire list (the /clearinv
        // admin command). It carries no stack — count/wear/to_* are
        // irrelevant; only from_list is addressed.
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        // Seed two slots (coal x10 in slot 0, coal x5 in slot 1).
        for (slot, count) in [(0, 10u32), (1, 5)] {
            let r = sim.apply_player_action(
                key,
                &action(
                    PlayerInventoryAction::PUT,
                    "",
                    -1,
                    "main",
                    slot,
                    COAL as u32,
                    count,
                    0,
                ),
            );
            assert_eq!(r.status, PlayerActionResult::APPLIED);
        }
        let g = sim.current_generation();
        // CLEAR main: both slots emptied, moved = the total cleared (15).
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::CLEAR, "main", -1, "", -1, 0, 0, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 15, "the total count cleared is reported");
        assert!(sim.current_generation() > g, "a real clear bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert!(inv.get_list("main").unwrap().is_empty(), "main emptied");
        // An already-empty list: a no-op success, no bump.
        let g2 = sim.current_generation();
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::CLEAR, "main", -1, "", -1, 0, 0, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(sim.current_generation(), g2, "an empty clear does not bump");
        // An absent list: REFUSED.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::CLEAR, "nope", -1, "", -1, 0, 0, 0),
        );
        assert_eq!(r.status, PlayerActionResult::REFUSED);
        // An empty from_list: INVALID (the count/wear bypass still requires
        // a list address).
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::CLEAR, "", -1, "", -1, 0, 0, 0),
        );
        assert_eq!(r.status, PlayerActionResult::INVALID);
    }

    #[test]
    fn player_action_put_reports_leftover_and_take_extracts() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 2)]));
        // PUT 3 coal (merge/first-empty, to_slot -1): the 2-slot main absorbs
        // all 3 (coal limit 999) — no leftover.
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "main",
                -1,
                COAL as u32,
                3,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 3);
        assert_eq!(r.leftover, 0);
        // TAKE extracts the actual count.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::TAKE, "main", 0, "", -1, 0, 2, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 2);
        assert_eq!(r.moved_item_id, COAL as u32);
        // An out-of-range exact slot: REFUSED.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::TAKE, "main", 99, "", -1, 0, 1, 0),
        );
        assert_eq!(r.status, PlayerActionResult::REFUSED);
        // BlockPos import sanity (the module shares the sim namespace).
        let _ = BlockPos { x: 0, y: 0, z: 0 };
    }

    // === The engine's exact-slot move rules (Increment 2b) ==================

    const WOOD: u16 = 5;

    fn put(sim: &mut crate::sim::FactorySim, key: &str, slot: i32, item: u16, count: u16) {
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "main",
                slot,
                item as u32,
                count as u32,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, count as u32);
    }

    #[test]
    fn player_move_swaps_full_stacks_when_nothing_fits() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8)]));
        put(&mut sim, key, 0, COAL, 10);
        put(&mut sim, key, 1, WOOD, 5);
        // The client requests 4 coal onto the wood slot (count < the full
        // stack). The engine rule: nothing fits → the FULL stacks exchange
        // (the request count is ignored — the swap moves the whole source).
        let g = sim.current_generation();
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 0, "main", 1, 0, 4, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 10);
        assert_eq!(r.swapped, 1);
        assert_eq!(r.moved_item_id, COAL as u32);
        assert!(sim.current_generation() > g, "a swap bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(1),
            Some(stack(COAL, 10, 0))
        );
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(WOOD, 5, 0))
        );
    }

    #[test]
    fn player_move_swaps_when_dest_compat_but_full() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8)]));
        put(&mut sim, key, 0, COAL, 999); // the registry limit: full
        put(&mut sim, key, 1, COAL, 5);
        // Same item+wear but the destination is full → nothing fits → the
        // engine swaps (the `itemFits` rest equals the source).
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 1, "main", 0, 0, 5, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 5);
        assert_eq!(r.swapped, 1);
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 5, 0))
        );
        assert_eq!(
            inv.get_list("main").unwrap().get(1),
            Some(stack(COAL, 999, 0))
        );
    }

    #[test]
    fn player_move_partial_fit_never_swaps() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8)]));
        put(&mut sim, key, 0, COAL, 995); // room 4
        put(&mut sim, key, 1, COAL, 10);
        // 10 requested onto a slot with room 4: move 4, the rest stays —
        // the partial fit is a move, never a swap.
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 1, "main", 0, 0, 10, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 4);
        assert_eq!(r.swapped, 0);
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 999, 0))
        );
        assert_eq!(
            inv.get_list("main").unwrap().get(1),
            Some(stack(COAL, 6, 0))
        );
    }

    #[test]
    fn player_move_same_slot_is_a_noop() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8)]));
        put(&mut sim, key, 0, COAL, 10);
        let g = sim.current_generation();
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 0, "main", 0, 0, 4, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(r.swapped, 0);
        assert_eq!(sim.current_generation(), g, "a no-op never bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 10, 0))
        );
    }

    #[test]
    fn player_move_somewhere_never_swaps() {
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 8), ("craft", 1)]));
        put(&mut sim, key, 0, COAL, 10);
        // A 1-slot craft list: the incompatible wood slot leaves NO room —
        // the merge/first-empty rule (to_slot -1) has nowhere to go and the
        // engine never swaps for a moveSomewhere: the stack stays put.
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::PUT,
                "",
                -1,
                "craft",
                0,
                WOOD as u32,
                5,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        let r = sim.apply_player_action(
            key,
            &action(
                PlayerInventoryAction::MOVE,
                "main",
                0,
                "craft",
                -1,
                0,
                10,
                0,
            ),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        assert_eq!(r.moved, 0);
        assert_eq!(r.swapped, 0);
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 10, 0))
        );
        // A compatible destination absorbs the stack (the merge rule).
        let r = sim.apply_player_action(
            key,
            &action(PlayerInventoryAction::MOVE, "main", 0, "main", -1, 0, 10, 0),
        );
        assert_eq!(r.status, PlayerActionResult::APPLIED);
        // Same-list merge: the source slot itself absorbs (no net change).
        let inv = sim.get_player_inventory(key).unwrap();
        assert_eq!(
            inv.get_list("main").unwrap().get(0),
            Some(stack(COAL, 10, 0))
        );
    }

    // === Player craft (Increment 2b-iii) ====================================

    fn reg_id(name: &str) -> u16 {
        crate::content::item_registry().name_to_id(name)
    }

    #[test]
    fn craft_predict_matches_and_apply_consumes() {
        let wood = reg_id("factuanti:wood");
        let pickaxe = reg_id("factuanti:pickaxe_wood");
        assert_ne!(wood, 0);
        assert_ne!(pickaxe, 0);

        let mut inv = standard_player();
        // THREE filled wood slots → the wooden pickaxe (wood×3 = three
        // per-slot entries). The engine matches PER SLOT — a slot's stack
        // count is irrelevant to the match (one filled slot = one entry).
        inv.get_list_mut("craft").unwrap().set(0, stack(wood, 1, 0));
        inv.get_list_mut("craft").unwrap().set(1, stack(wood, 2, 0));
        inv.get_list_mut("craft").unwrap().set(2, stack(wood, 3, 0));

        // predict: read-only, MATCHED with the output identity.
        let p = craft_predict(&inv);
        assert_eq!(p.status, craft_status::MATCHED);
        assert_eq!(p.output_item_id, pickaxe as u32);
        assert_eq!(p.output_count, 1);
        // A single slot holding wood×3 is ONE entry → no match (per-slot).
        let mut one_slot = standard_player();
        one_slot
            .get_list_mut("craft")
            .unwrap()
            .set(0, stack(wood, 3, 0));
        assert_eq!(craft_predict(&one_slot).status, craft_status::NO_MATCH);

        // apply: consumes one from each filled slot, adds the output.
        let a = craft_apply(&mut inv);
        assert_eq!(a.status, craft_status::APPLIED);
        assert_eq!(a.crafted, 1);
        assert_eq!(a.output_item_id, pickaxe as u32);
        assert_eq!(a.replacement_count, 0);
        // wood×1→EMPTY, wood×2→wood×1, wood×3→wood×2 (one removed each).
        assert_eq!(
            inv.get_list("craft").unwrap().get(0),
            Some(ItemStack::EMPTY)
        );
        assert_eq!(
            inv.get_list("craft").unwrap().get(1),
            Some(stack(wood, 1, 0))
        );
        assert_eq!(
            inv.get_list("craft").unwrap().get(2),
            Some(stack(wood, 2, 0))
        );
        assert_eq!(
            inv.get_list("craftresult").unwrap().get(0),
            Some(stack(pickaxe, 1, 0))
        );
    }

    #[test]
    fn craft_apply_refuses_when_result_full() {
        let wood = reg_id("factuanti:wood");
        let pickaxe = reg_id("factuanti:pickaxe_wood");
        let mut inv = standard_player();
        // craftresult[0] already holds a pickaxe (stack_max 1 → full).
        inv.get_list_mut("craftresult")
            .unwrap()
            .set(0, stack(pickaxe, 1, 0));
        // Three filled wood slots (the wood×3 recipe).
        inv.get_list_mut("craft").unwrap().set(0, stack(wood, 1, 0));
        inv.get_list_mut("craft").unwrap().set(1, stack(wood, 1, 0));
        inv.get_list_mut("craft").unwrap().set(2, stack(wood, 1, 0));

        let a = craft_apply(&mut inv);
        assert_eq!(a.status, craft_status::REFUSED_RESULT_FULL);
        assert_eq!(a.crafted, 0);
        // The fit gate precedes the consume: the grid is untouched.
        assert_eq!(
            inv.get_list("craft").unwrap().get(0),
            Some(stack(wood, 1, 0))
        );
        assert_eq!(
            inv.get_list("craftresult").unwrap().get(0),
            Some(stack(pickaxe, 1, 0))
        );
    }

    #[test]
    fn craft_apply_merges_into_a_partial_result_stack() {
        // A multi-output craft (gear ×2 from iron_plate ×1) merges into a
        // craftresult slot that already holds the same item with room.
        let plate = reg_id("factuanti:iron_plate");
        let gear = reg_id("factuanti:gear");
        assert_ne!(plate, 0);
        assert_ne!(gear, 0);
        let mut inv = standard_player();
        inv.get_list_mut("craftresult")
            .unwrap()
            .set(0, stack(gear, 1, 0));
        inv.get_list_mut("craft")
            .unwrap()
            .set(0, stack(plate, 1, 0));

        let a = craft_apply(&mut inv);
        assert_eq!(a.status, craft_status::APPLIED);
        assert_eq!(a.output_count, 2);
        // 1 + 2 merged (gear stack_max ≥ 2) → 3.
        assert_eq!(
            inv.get_list("craftresult").unwrap().get(0),
            Some(stack(gear, 3, 0))
        );
    }

    #[test]
    fn craft_predict_no_match_on_empty_or_uncraftable_grid() {
        let wood = reg_id("factuanti:wood");
        let mut inv = standard_player();
        // Empty grid → NO_MATCH.
        assert_eq!(craft_predict(&inv).status, craft_status::NO_MATCH);
        // A single wood (no 1-wood recipe) → NO_MATCH.
        inv.get_list_mut("craft").unwrap().set(0, stack(wood, 1, 0));
        assert_eq!(craft_predict(&inv).status, craft_status::NO_MATCH);
        // apply on an uncraftable grid → REFUSED_NO_MATCH (grid untouched).
        assert_eq!(craft_apply(&mut inv).status, craft_status::REFUSED_NO_MATCH);
        assert_eq!(
            inv.get_list("craft").unwrap().get(0),
            Some(stack(wood, 1, 0))
        );
    }

    #[test]
    fn craft_apply_bumps_generation_only_when_crafted() {
        let wood = reg_id("factuanti:wood");
        let mut sim = crate::sim::FactorySim::new(1);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("craft", 9), ("craftresult", 1)]));
        // Seed three filled wood slots through the public action API (the
        // wood×3 recipe matches PER SLOT): one exact-slot PUT per slot.
        for slot in 0..3i32 {
            let r = sim.apply_player_action(
                key,
                &action(
                    PlayerInventoryAction::PUT,
                    "",
                    -1,
                    "craft",
                    slot,
                    wood as u32,
                    1,
                    0,
                ),
            );
            assert_eq!(r.status, PlayerActionResult::APPLIED);
        }
        // predict: read-only, no bump.
        let g = sim.current_generation();
        assert_eq!(sim.player_craft_predict(key).status, craft_status::MATCHED);
        assert_eq!(sim.current_generation(), g);
        // apply: crafted → bump.
        assert_eq!(sim.player_craft_apply(key).status, craft_status::APPLIED);
        assert!(sim.current_generation() > g);
        // No store → REFUSED_NO_INVENTORY (both predict and apply).
        assert_eq!(
            sim.player_craft_predict("nobody").status,
            craft_status::REFUSED_NO_INVENTORY
        );
        assert_eq!(
            sim.player_craft_apply("nobody").status,
            craft_status::REFUSED_NO_INVENTORY
        );
    }
}
