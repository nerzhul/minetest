#pragma once

// Creation/update of the NodeMetadata of factory nodes (machines, belts,
// chests) placed in the map: description + "input"/"output" inventory lists.
//
// The metadata is the player-facing view of the machine inventories (phase 5
// formspecs); the simulation source of truth remains the Rust core.

#include "irr_v3d.h"

#include <string>

struct FactoryContainerSlotPod;
struct ItemStack;

class Map;
class IItemDefManager;
class Inventory;
struct FactoryHandle;

namespace factuanti {

/// Fill one slot POD from a native stack; false when the item is outside the
/// registry domain (the store cannot represent it — fail closed, never guess).
/// An empty stack is a representable zero (true, pod zeroed).
bool slotPodFromStack(const ItemStack &stack, FactoryContainerSlotPod &pod);

/// Convert one authoritative slot POD into a native stack. A zero/empty pod
/// converts to an empty stack. False when the pod is unconvertible (fields
/// outside the registry domain, or an item id the registry does not know) —
/// the caller leaves the live slot untouched (fail closed, never guess).
/// This is the single ItemStack <-> slot-POD boundary shared by the mirror
/// rebuilds (inventory-rust-authority plan, Increment 2e).
bool stackFromSlotPod(const FactoryContainerSlotPod &pod,
		const IItemDefManager *itemdef, ItemStack &out);

/// Creates (or completes) the metadata of the factory node placed at `pos`.
/// `nodename`: the node name (e.g. "factuanti:furnace_mk1") — used to look
/// up the infos registered from Rust (description, inventory sizes...).
/// Returns false when the node has no registered Factuanti infos.
bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		const IItemDefManager *itemdef);

/// F04 step 10: the ONE generic container-storage point of the map-event
/// path. Creates the idempotent native metadata (input/output lists,
/// description, formspec type) for every placed Factuanti node whose Rust
/// registry marks `has_inventory` — independent of engine groups, so the
/// all-groups-zero chest gets its real 8+8 lists. Called from
/// `Server::onMapEditEvent` and from the delta-driven NODE_CHANGE placement
/// (which suppresses the map-event hooks). No-op for nodes without the
/// inventory signal.
void storeNodeContainerMetadata(Map &map, v3s16 pos,
		const std::string &nodename, const IItemDefManager *itemdef);

/// Rebuild the transport mirror of a container node from the Rust-
/// authoritative store (inventory-rust-authority plan, Increment 1d /
/// roadmap amendment A1). Idempotent: reads the authoritative slots through
/// the container FFI and clears then refills the native "input"/"output"
/// lists. Requires the active `SimWriteTransaction` (the read entry is
/// `_locked`). A position without a Rust store is left untouched (returns
/// false); a native list whose size diverges from the store fails closed
/// (never resized, never guessed). The native lists are transport for the
/// dig drops, the persistence and the batch preimages — never the authority.
bool rebuildContainerMirror(FactoryHandle *handle, Map &map, v3s16 pos,
		const IItemDefManager *itemdef);

// === Player inventory mirror helpers (inventory-rust-authority Increment 2b,
// roadmap amendment A2) =====================================================
//
// The Rust player store is the SOLE authority for player inventory content;
// the native `RemotePlayer::inventory` is the transport mirror. These helpers
// carry the bootstrap (native → store, once), the mirror rebuild (store →
// native, after every routed action) and the write-through (native → store,
// at the native mutation sites the routing does not cover).

/// Bootstrap: create the player's authoritative store from the CURRENT native
/// inventory (when absent) and seed every list. All-or-nothing: every list
/// name/size and every slot is validated (FFI buffer domain, registry-known
/// items) BEFORE the create — a player holding registry-unknown items stays
/// engine-owned (false, no store is created; the authority is never born
/// half-seeded — there is no reset entry). True when the store already exists
/// (idempotent — the authority is never replaced after the first touch).
bool bootstrapPlayerStore(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key);

/// Rebuild the player's transport mirror from the Rust-authoritative store —
/// every list that exists on both sides. Requires the active
/// `SimWriteTransaction` (the read entry is `_locked`). Idempotent: only
/// diverging slots are written (`changeItem` dirties on real change only).
/// A list whose store shape diverges from the native (the store list is
/// smaller) fails closed (skipped, logged) — never resized, never guessed.
bool rebuildPlayerMirror(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key, const IItemDefManager *itemdef);

/// Write-through (native → store): push every list of the native player
/// inventory into the authoritative store. The hook at the native mutation
/// sites the routing does not cover (tool wear, node placement, batch
/// yields, non-routed or fallback packet applies) — the store never goes
/// stale behind a native write. No-op when the player has no store (the
/// bootstrap has not run — there is nothing to sync). A list holding
/// registry-unknown items is skipped (logged, fail closed — the store cannot
/// represent them).
void pushPlayerListsToStore(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key);

/// True when EVERY item of the native player inventory is representable in
/// the Rust store (registry-known). False when any slot holds a registry-
/// unknown item — the store then cannot be kept in sync (the write-through
/// skips such a list), so a routed read would trust a stale slot. The
/// player-side routing consults this before trusting the store: an
/// unrepresentable player fails safe (native fallback for player↔player and
/// drops, refusal for the player↔container moves — a native fallback there
/// would make native a second decider on the container surface).
bool playerInventoryRepresentable(Inventory *native_inv);

// === Rust-decided add adapter for the builtin pickup bridge (Increment 2c) ===
//
// Q7 (adapter approach): the builtin item pickup (`core.add_item_to_player`)
// routes the player's main-list adds through the Rust store — the STORE
// decides the mutation (the shared slot rules, single source of truth) and
// the mirror is rebuilt from it. Fallback contract: FALSE means the caller
// must run the engine path (native mutation + the write-through sync) — no
// store after the bootstrap attempt, unrepresentable player, registry-unknown
// item, oversized stack, list outside the FFI domain, or no write transaction
// (fail closed: never mutate without the guard). The engine env lock must be
// held ambiently (the Lua call site runs under it — the transaction contract
// is environment first, simulation second).

/// The builtin pickup bridge: the store applies the add with the merge/
/// first-empty rule (to_slot = -1) and `leftover_out` carries the leftover
/// stack (empty when everything fit — the engine's addItem contract).
bool routePlayerAddItem(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key, const std::string &listname,
		const ItemStack &item, const IItemDefManager *itemdef,
		ItemStack &leftover_out);

} // namespace factuanti