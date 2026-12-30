#include "machine_inventory.h"

#include "factuanti/factory_bridge.h"
#include "factuanti/node_registration.h"
#include "factuanti/persistence.h"
#include "inventory.h"
#include "log.h"
#include "map.h"
#include "nodemetadata.h"

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <vector>

namespace factuanti {

// === The ItemStack <-> slot-POD boundary (inventory-rust-authority 2e) =====
//
// The two converters below are the single representation boundary between
// the engine `ItemStack` and the authoritative Rust slot PODs. Every FFI
// site that crosses the boundary (mirror rebuilds, bootstrap, write-through)
// goes through them — the round-trip (name, count, wear) is proven
// exhaustively over the registry in test_factuanti.cpp.

/// Fill one slot POD from a native stack; false when the item is outside the
/// registry domain (the store cannot represent it — fail closed, never guess).
bool slotPodFromStack(const ItemStack &stack, FactoryContainerSlotPod &pod)
{
	pod = {};
	if (stack.empty())
		return true; // an empty slot is a representable zero
	if (stack.name.empty())
		return false;
	const uint16_t id = factory_item_id_from_name(stack.name.c_str());
	if (id == 0)
		return false;
	pod.item_id = id;
	pod.count = stack.count;
	pod.wear = stack.wear;
	return true;
}

/// Convert one authoritative slot POD into a native stack; false when the
/// pod is unconvertible (out-of-domain fields or a registry-unknown id —
/// the caller leaves the live slot untouched).
bool stackFromSlotPod(const FactoryContainerSlotPod &pod,
		const IItemDefManager *itemdef, ItemStack &out)
{
	out = ItemStack();
	if (pod.item_id == 0 || pod.count == 0)
		return true; // a zero/empty pod is a representable empty slot
	if (pod.item_id > UINT16_MAX || pod.count > UINT16_MAX ||
			pod.wear > UINT16_MAX)
		return false; // field outside the registry domain
	const char *name = factory_item_name((uint16_t) pod.item_id);
	if (!name)
		return false; // registry-unknown id: never guess
	out = ItemStack(name, (u16) pod.count, (u16) pod.wear, itemdef);
	return true;
}

bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		const IItemDefManager *itemdef)
{
	const NodeFactuantiInfo *info = getNodeFactuantiInfo(nodename);
	if (!info) {
		// Unregistered node: cannot happen on the generic path (the Rust
		// registry gate only fires for registered nodes); defensive
		// no-op.
		return false;
	}

	NodeMetadata *meta = map.getNodeMetadata(pos);

	if (!meta) {
		meta = new NodeMetadata(itemdef);
		map.setNodeMetadata(pos, meta);
	}

	// Description (client-side tooltip)
	if (!info->description.empty() && !meta->contains("description"))
		meta->setString("description", info->description);

	// Inventory lists
	if (info->has_inventory) {
		Inventory *inv = meta->getInventory();
		if (inv) {
			if (info->inventory_input_size > 0 && !inv->getList("input"))
				inv->addList("input", info->inventory_input_size);
			if (info->inventory_output_size > 0 && !inv->getList("output"))
				inv->addList("output", info->inventory_output_size);
		}
	}

	if (info->has_formspec)
		meta->setString("formspec_type", "factory_machine");

	return true;
}

void storeNodeContainerMetadata(Map &map, v3s16 pos,
		const std::string &nodename, const IItemDefManager *itemdef)
{
	// F04 step 10: the Rust NodeRegistry is the dispatch authority for
	// container storage. A node gets its idempotent native metadata whenever
	// the registry marks it has_inventory, independent of engine groups —
	// factuanti:chest carries no factory group but has real 8+8 lists.
	const NodeRegInfoPod reginfo =
		factory_node_registration_info(nodename.c_str());
	if (!reginfo.has_inventory)
		return;
	createMachineMetadata(map, pos, nodename, itemdef);
}

bool rebuildContainerMirror(FactoryHandle *handle, Map &map, v3s16 pos,
		const IItemDefManager *itemdef)
{
	if (!handle || !itemdef)
		return false;
	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta)
		return false;
	Inventory *inv = meta->getInventory();
	if (!inv)
		return false;
	FactoryContainerInfoPod info;
	if (!factory_container_info(handle, pos.X, pos.Y, pos.Z, &info))
		return false; // No Rust store at this position: leave native untouched.
	if (info.list_count == 0 || info.list_count > 2)
		return false; // Outside the registry domain: fail closed.

	static const char *const LIST_NAMES[2] = {"input", "output"};
	bool changed = false;
	for (uint32_t li = 0; li < info.list_count; li++) {
		InventoryList *list = inv->getList(LIST_NAMES[li]);
		if (!list)
			continue; // No native list on this side: nothing to rebuild.
		// Prefix semantics: machine lists are fixed 4-slot sim arrays while
		// the registry may size the native list smaller (the coal generator
		// owns a single fuel slot) — read exactly the native size; the
		// store fills min(cap, list_len). A native list LARGER than the
		// authoritative store is outside the domain: fail closed, never
		// resize, never guess.
		const uint32_t native_size = list->getSize();
		if (native_size > info.sizes[li])
			continue;
		const uint32_t want = native_size;
		std::vector<FactoryContainerSlotPod> slots(want);
		const uint32_t n = factory_read_container_locked(handle, pos.X,
				pos.Y, pos.Z, li, slots.data(), want);
		if (n == UINT32_MAX || n != want)
			continue; // Read failure: leave the list untouched.
		for (uint32_t i = 0; i < n; i++) {
			ItemStack desired;
			if (!stackFromSlotPod(slots[i], itemdef, desired)) {
				warningstream << "Factuanti: container mirror: unconvertible "
						"slot (id=" << slots[i].item_id << ", count="
						<< slots[i].count << ", wear=" << slots[i].wear
						<< ") at (" << pos.X << "," << pos.Y << ","
						<< pos.Z << ")" << std::endl;
				continue;
			}
			const ItemStack &live = list->getItem(i);
			if (live.name != desired.name || live.count != desired.count ||
					live.wear != desired.wear) {
				list->changeItem(i, desired);
				changed = true;
			}
		}
	}
	if (changed) {
		MapEditEvent event;
		event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
		event.setPositionModified(pos);
		map.dispatchEvent(event);
	}
	return true;
}

// === Player inventory mirror helpers (Increment 2b) =========================
//
// The native `RemotePlayer::inventory` lists are the transport mirror of the
// Rust-authoritative player store (roadmap amendment A2). The three helpers
// below carry the bootstrap (native → store, once), the rebuild (store →
// native, after every routed action) and the write-through (native → store,
// at the native mutation sites the routing does not cover).

bool bootstrapPlayerStore(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key)
{
	if (!handle || !native_inv || player_key.empty())
		return false;
	if (factory_player_inventory_at(handle, player_key.c_str()))
		return true; // already authoritative — never replaced

	const std::vector<InventoryList *> &lists = native_inv->getLists();
	if (lists.empty())
		return false;

	// Prevalidation: ALL-OR-NOTHING. The store must never exist half-seeded
	// (there is no reset entry), so every list name/size and every slot is
	// validated before the create runs.
	std::vector<FactoryPlayerListSpecPod> specs;
	specs.reserve(lists.size());
	for (const InventoryList *list : lists) {
		const std::string &name = list->getName();
		const u32 size = list->getSize();
		if (name.empty() || name.size() > 15 || size == 0 || size > 65535) {
			warningstream << "Factuanti: player bootstrap: list '" << name
					<< "' of '" << player_key
					<< "' is outside the FFI domain — the player stays "
					"engine-owned" << std::endl;
			return false;
		}
		for (u32 i = 0; i < size; i++) {
			const ItemStack &stack = list->getItem(i);
			if (!stack.empty() && !stack.name.empty() &&
					factory_item_id_from_name(stack.name.c_str()) == 0) {
				warningstream << "Factuanti: player bootstrap: item '"
						<< stack.name << "' of '" << player_key << "' is "
						"unknown to the registry — the player stays "
						"engine-owned" << std::endl;
				return false;
			}
		}
		FactoryPlayerListSpecPod spec = {};
		std::memcpy(spec.name, name.data(), name.size()); // NUL at [size]
		spec.size = size;
		specs.push_back(spec);
	}

	if (!factory_player_inventory_create(handle, player_key.c_str(),
			(uint32_t) specs.size(), specs.data())) {
		warningstream << "Factuanti: player bootstrap: create refused for '"
				<< player_key << "'" << std::endl;
		return false;
	}

	// Seed every list from the native content. The shapes match by
	// construction (the create used the same specs), so a seed refusal here
	// is a divergence — logged, fail closed.
	for (size_t li = 0; li < lists.size(); li++) {
		const InventoryList *list = lists[li];
		const u32 size = list->getSize();
		std::vector<FactoryContainerSlotPod> slots(size);
		for (u32 i = 0; i < size; i++) {
			if (!slotPodFromStack(list->getItem(i), slots[i])) {
				// Unreachable after the prevalidation; fail closed anyway.
				warningstream << "Factuanti: player bootstrap: unrepresentable "
						"slot in '" << list->getName() << "'" << std::endl;
				return false;
			}
		}
		if (!factory_player_inventory_seed(handle, player_key.c_str(),
				list->getName().c_str(), slots.data(), size)) {
			warningstream << "Factuanti: player bootstrap: seed refused for '"
					<< list->getName() << "' of '" << player_key
					<< "' — investigate" << std::endl;
			return false;
		}
	}
	return true;
}

bool rebuildPlayerMirror(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key, const IItemDefManager *itemdef)
{
	if (!handle || !native_inv || !itemdef || player_key.empty())
		return false;
	if (!factory_player_inventory_at(handle, player_key.c_str()))
		return false; // no store — nothing to rebuild

	bool ok = true;
	for (InventoryList *list : native_inv->getLists()) {
		const std::string list_name = list->getName();
		// craftpreview is an engine-derived DISPLAY cache: Server::
		// UpdateCrafting recomputes it from the craft grid on every inventory
		// send (a native mutation outside the store's authority, and moves
		// to/from craftpreview are refused upstream — the store copy is
		// inert). The rebuild must NOT overwrite the engine's fresh preview
		// with a stale store copy, so the list is skipped here.
		if (list_name == "craftpreview")
			continue;
		const u32 native_size = list->getSize();
		std::vector<FactoryContainerSlotPod> slots(native_size);
		// Read with the NATIVE size (the FFI fills min(cap, list_len)).
		const uint32_t n = factory_player_inventory_read_locked(handle,
				player_key.c_str(), list_name.c_str(), slots.data(),
				native_size);
		if (n == UINT32_MAX) {
			// Read refused (no write transaction, unknown player/list):
			// fail closed, leave the list untouched.
			warningstream << "Factuanti: player mirror: list '" << list_name
					<< "' of '" << player_key << "' unreadable (refused)"
					<< std::endl;
			ok = false;
			continue;
		}
		if (n != native_size) {
			// The store list is smaller than the native: shape divergence —
			// fail closed, never resize, never guess.
			warningstream << "Factuanti: player mirror: list '" << list_name
					<< "' of '" << player_key
					<< "' is not rebuildable (shape divergence)" << std::endl;
			ok = false;
			continue;
		}
		for (u32 i = 0; i < n; i++) {
			ItemStack desired;
			if (!stackFromSlotPod(slots[i], itemdef, desired)) {
				warningstream << "Factuanti: player mirror: unconvertible "
						"slot (id=" << slots[i].item_id << ", count="
						<< slots[i].count << ", wear=" << slots[i].wear
						<< ") for '" << player_key << "'" << std::endl;
				continue;
			}
			const ItemStack &live = list->getItem(i);
			if (live.name != desired.name || live.count != desired.count ||
					live.wear != desired.wear) {
				list->changeItem(i, desired);
			}
		}
	}
	return ok;
}

void pushPlayerListsToStore(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key)
{
	if (!handle || !native_inv || player_key.empty())
		return;
	if (!factory_player_inventory_at(handle, player_key.c_str()))
		return; // the bootstrap has not run — nothing to sync

	for (InventoryList *list : native_inv->getLists()) {
		const std::string list_name = list->getName();
		const u32 size = list->getSize();
		if (list_name.empty() || list_name.size() > 15 || size == 0 ||
				size > 65535) {
			// Outside the FFI domain: fail closed, never guess.
			continue;
		}
		// Quarantine registry-unknown items out of the native list FIRST:
		// the store cannot represent them, and leaving them in place would
		// skip the whole list — the store stays stale and the next
		// store→native rebuild would clobber whatever the player picked up
		// meanwhile. Each quarantined item is logged (non-obtainable
		// terrain items, e.g. dirt_with_grass, cannot be held meaningfully
		// anyway).
		for (u32 i = 0; i < size; i++) {
			const ItemStack &stack = list->getItem(i);
			if (!stack.empty() && !stack.name.empty() &&
					factory_item_id_from_name(stack.name.c_str()) == 0) {
				warningstream << "Factuanti: player write-through: quarantined "
						<< stack.count << "x '" << stack.name << "' from list '"
						<< list_name << "' of '" << player_key
						<< "' — unknown to the registry" << std::endl;
				list->changeItem(i, ItemStack());
			}
		}
		std::vector<FactoryContainerSlotPod> slots(size);
		bool representable = true;
		for (u32 i = 0; i < size; i++) {
			if (!slotPodFromStack(list->getItem(i), slots[i])) {
				// Unreachable after the quarantine; fail closed anyway.
				representable = false;
				break;
			}
		}
		if (!representable) {
			warningstream << "Factuanti: player write-through: unrepresentable "
					"slot in '" << list_name << "' of '" << player_key
					<< "' — list skipped" << std::endl;
			continue;
		}
		if (!factory_player_inventory_seed(handle, player_key.c_str(),
				list_name.c_str(), slots.data(), size)) {
			warningstream << "Factuanti: player write-through: seed refused "
					"for '" << list_name << "' of '" << player_key
					<< "' — investigate" << std::endl;
		}
	}
}

bool playerInventoryRepresentable(Inventory *native_inv)
{
	if (!native_inv)
		return false;
	for (const InventoryList *list : native_inv->getLists()) {
		const u32 size = list->getSize();
		for (u32 i = 0; i < size; i++) {
			const ItemStack &stack = list->getItem(i);
			if (stack.empty())
				continue; // an empty slot is representable
			if (stack.name.empty())
				return false; // a named-but-nameless stack: never guessed
			if (factory_item_id_from_name(stack.name.c_str()) == 0)
				return false; // registry-unknown: the store cannot hold it
		}
	}
	return true;
}

// === Rust-decided add adapter for the builtin pickup bridge (Increment 2c) ===

namespace {

/// Copy a list name into a 16-byte POD buffer (NUL-terminated within — the
/// FFI domain). The caller guarantees the size bound (<= 15); the buffer is
/// zero-initialized so the NUL at [size] is free.
void podListName(uint8_t *dst, const std::string &name)
{
	std::memcpy(dst, name.data(), name.size()); // NUL at [size]
}

/// The shared adapter preamble: the store must exist (born from the CURRENT
/// native state when absent — the same lazy bootstrap the routed actions
/// run) and the player must be fully representable; the addressed list must
/// exist natively and sit inside the FFI buffer domain. False = the caller
/// falls back to the engine path.
bool adapterStoreReady(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key, const std::string &listname)
{
	if (!handle || !native_inv || player_key.empty())
		return false;
	if (!factory_player_inventory_at(handle, player_key.c_str())) {
		// First touch: the authority is born from the native state.
		if (!bootstrapPlayerStore(handle, native_inv, player_key))
			return false; // unrepresentable player: stays engine-owned
	}
	if (!playerInventoryRepresentable(native_inv))
		return false; // a registry-unknown item slipped in since the birth
	if (listname.empty() || listname.size() > 15)
		return false; // outside the FFI buffer domain
	return native_inv->getList(listname.c_str()) != nullptr;
}

} // namespace

bool routePlayerAddItem(FactoryHandle *handle, Inventory *native_inv,
		const std::string &player_key, const std::string &listname,
		const ItemStack &item, const IItemDefManager *itemdef,
		ItemStack &leftover_out)
{
	leftover_out = ItemStack();
	if (!adapterStoreReady(handle, native_inv, player_key, listname))
		return false;
	if (item.empty() || item.count == 0 || item.name.empty())
		return false; // nothing to add: the engine path is a trivial no-op
	const uint16_t item_id =
			factory_item_id_from_name(item.name.c_str());
	if (item_id == 0)
		return false; // registry-unknown: the engine decides (vanilla content)
	// An oversized add (count above the registry limit): the engine places
	// the WHOLE stack into an empty slot (ItemStack::addItem's empty branch
	// is uncapped), the store caps at the limit — fall back so the engine
	// keeps deciding (equivalence preserved; the write-through syncs the
	// result into the store).
	const u32 limit = factory_item_stack_max(item_id);
	if (item.count > limit)
		return false;

	SimWriteTransaction tx(handle);
	if (!tx.isOpen())
		return false; // no guard: never mutate without the transaction

	FactoryPlayerActionPod pod = {};
	pod.action = FACTUANTI_PLAYER_ACTION_PUT;
	// to_slot = -1: the merge/first-empty rule (the engine addItem shape —
	// the store's add_to_slots mirrors it: merge phase over matching slots
	// in index order, then the empty-slot phase, capped at the registry
	// limit; within the store's domain the rules coincide — registry items
	// carry no meta, and stack_max-1 tools never merge on either side).
	pod.to_slot = -1;
	pod.item_id = item_id;
	pod.count = item.count;
	pod.wear = item.wear;
	podListName(pod.to_list, listname);

	FactoryPlayerActionResultPod res = {};
	if (!factory_player_inventory_action_locked(handle,
			player_key.c_str(), &pod, &res) ||
			res.status != FACTUANTI_PLAYER_STATUS_APPLIED)
		return false; // refused/invalid (store shape diverged): fall back

	if (res.leftover > 0)
		leftover_out = ItemStack(item.name, (u16) res.leftover,
				item.wear, itemdef);
	rebuildPlayerMirror(handle, native_inv, player_key, itemdef);
	return true;
}

} // namespace factuanti