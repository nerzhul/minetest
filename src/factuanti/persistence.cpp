// F08 NativePersistenceAdapter implementation (guide 11a F08 §0.3).
//
// The adapter is the thin C++ side of the Factuanti persistence lifecycle:
// it captures canonical native stores from the engine (map block nodes +
// per-node nodemeta fields/inventory lists under the documented
// `pos(12 bytes LE i32×3) || 0x00 || name` key convention), applies approved
// field-scoped postimages, performs the grouped per-database durable save
// (one map-database transaction per batch) and verifies readback hashes.
// It never makes an independent gameplay decision and never retains a
// parallel authoritative simulation: the Rust PersistenceManager owns the
// save format and the decision engine.

#include "factuanti/persistence.h"

#include "factuanti/factory_bridge.h"
#include "factuanti/factory_persistence.h"
#include "factuanti/machine_inventory.h"
#include "factuanti/formspec_bridge.h"

#include "exceptions.h"
#include "gamedef.h"
#include "inventory.h"
#include "itemdef.h"
#include "log.h"
#include "map.h"
#include "mapblock.h"
#include "mapnode.h"
#include "modifiedstate.h"
#include "nodemetadata.h"
#include "remoteplayer.h"
#include "server/player_sao.h"
#include "serverenvironment.h"
#include "servermap.h"

#include <algorithm>
#include <cstring>

namespace factuanti {

namespace {

/// Little-endian 12-byte block key <-> coordinates (the FFI contract; the
/// engine targets are little-endian — a big-endian host would need byte
/// swaps here and in the Rust codec, which is itself LE-fixed).
void keyToBlock(const uint8_t *key, int32_t &bx, int32_t &by, int32_t &bz)
{
	std::memcpy(&bx, key, 4);
	std::memcpy(&by, key + 4, 4);
	std::memcpy(&bz, key + 8, 4);
}

/// The per-node key/list-name prefix: the node position as 3 × i32 LE
/// followed by a 0x00 separator (§4.4 adapter convention).
void posKeyPrefix(const v3s16 &pos, std::vector<uint8_t> &out)
{
	const int32_t x = pos.X, y = pos.Y, z = pos.Z;
	out.clear();
	out.reserve(13);
	out.insert(out.end(), reinterpret_cast<const uint8_t *>(&x),
			reinterpret_cast<const uint8_t *>(&x) + 4);
	out.insert(out.end(), reinterpret_cast<const uint8_t *>(&y),
			reinterpret_cast<const uint8_t *>(&y) + 4);
	out.insert(out.end(), reinterpret_cast<const uint8_t *>(&z),
			reinterpret_cast<const uint8_t *>(&z) + 4);
	out.push_back(0x00);
}

/// Parse `pos(12) || 0x00 || name` back into position + name. Returns false
/// when the key does not follow the convention.
bool parseMetaKey(const uint8_t *key, uint32_t key_len, v3s16 &pos,
		std::string &name)
{
	if (key_len < 13) {
		name.clear();
		return false;
	}
	int32_t x, y, z;
	std::memcpy(&x, key, 4);
	std::memcpy(&y, key + 4, 4);
	std::memcpy(&z, key + 8, 4);
	if (key[12] != 0x00) {
		name.clear();
		return false;
	}
	pos = v3s16(static_cast<s16>(x), static_cast<s16>(y),
			static_cast<s16>(z));
	name.assign(reinterpret_cast<const char *>(key + 13),
			key_len - 13);
	return true;
}

/// The map block position of a node position (floor division by 16).
v3s16 blockPosOf(const v3s16 &pos)
{
	return v3s16(
			static_cast<s16>(std::floor(pos.X / 16.0)),
			static_cast<s16>(std::floor(pos.Y / 16.0)),
			static_cast<s16>(std::floor(pos.Z / 16.0)));
}

} // anonymous namespace

bool NativePersistenceAdapter::init(FactoryHandle *handle,
		ServerEnvironment *env, const std::string &world_path)
{
	if (!handle || !env || world_path.empty()) {
		return false;
	}
	m_handle = handle;
	m_env = env;
	return factory_persistence_init(handle, world_path.c_str()) != 0;
}

// === Provider: capture a canonical map block store ==========================

uint8_t NativePersistenceAdapter::providerThunk(uint32_t store_class,
		const uint8_t *key, uint32_t key_len,
		FactoryRawMapBlockPod *out_map, FactoryRawPlayerPod *out_player,
		void *user_data)
{
	auto *self = static_cast<NativePersistenceAdapter *>(user_data);
	if (!self) {
		return 0;
	}
	if (store_class == 1) {
		// F07 manual dig: serve the digger's COMPLETE player inventory store
		// (key = the canonical player id, the player name).
		FactoryRawPlayerPod pod;
		if (self->capturePlayer(key, key_len, pod) == 0) {
			return 0;
		}
		*out_player = pod;
		return 1;
	}
	if (store_class != 0) {
		return 0;
	}
	FactoryRawMapBlockPod pod;
	if (self->captureMapBlock(key, key_len, pod) == 0) {
		return 0;
	}
	*out_map = pod;
	return 1;
}

uint8_t NativePersistenceAdapter::captureMapBlock(const uint8_t *key,
		uint32_t key_len, FactoryRawMapBlockPod &out)
{
	if (key_len != 12 || !m_env) {
		return 0;
	}
	int32_t bx, by, bz;
	keyToBlock(key, bx, by, bz);
	const v3s16 base(bx * 16, by * 16, bz * 16);
	ServerMap &map = m_env->getServerMap();

	// Nodes in engine index order: idx = rx + 16*ry + 256*rz. Touched
	// stores are by definition loaded (the machines exist).
	m_nodes.clear();
	m_nodes.reserve(4096);
	for (int rz = 0; rz < 16; ++rz) {
		for (int ry = 0; ry < 16; ++ry) {
			for (int rx = 0; rx < 16; ++rx) {
				const v3s16 p(base.X + rx, base.Y + ry, base.Z + rz);
				const MapNode node = map.getNode(p);
				FactoryRawNodePod pod;
				pod.content_id = node.getContent();
				pod.param1 = node.param1;
				pod.param2 = node.param2;
				pod._pad = 0;
				m_nodes.push_back(pod);
			}
		}
	}

	// Per-node nodemeta: string fields + inventory lists under the
	// `pos(12) || 0x00 || name` convention. Two passes keep the POD
	// pointers stable (the scratch vectors grow during pass 1).
	m_meta_keys.clear();
	m_meta_values.clear();
	m_meta.clear();
	m_list_names.clear();
	m_slots.clear();
	struct ListRange
	{
		uint32_t name_index;
		uint32_t slot_start;
		uint32_t slot_count;
		uint32_t list_size;
	};
	std::vector<ListRange> list_ranges;

	for (int rz = 0; rz < 16; ++rz) {
		for (int ry = 0; ry < 16; ++ry) {
			for (int rx = 0; rx < 16; ++rx) {
				const v3s16 p(base.X + rx, base.Y + ry, base.Z + rz);
				NodeMetadata *meta = map.getNodeMetadata(p);
				if (!meta || meta->empty()) {
					continue;
				}
				std::vector<uint8_t> prefix;
				posKeyPrefix(p, prefix);
				// String fields. Sorted by name: the Rust store's canonical
				// encoding sorts the metadata keys (MapBlockStore::
				// canonical_bytes), so the provider must encode them in the
				// same order — otherwise a batch that ADDS deposit fields
				// (F07 first-use init) predicts a postimage hash the
				// readback can never match and the dig never commits.
				const StringMap &fields = meta->getStrings(nullptr);
				std::vector<const StringMap::value_type *> sorted_fields;
				sorted_fields.reserve(fields.size());
				for (const auto &field : fields)
					sorted_fields.push_back(&field);
				std::sort(sorted_fields.begin(), sorted_fields.end(),
						[](const StringMap::value_type *a,
								const StringMap::value_type *b) {
							return a->first < b->first;
						});
				for (const auto *field : sorted_fields) {
					std::vector<uint8_t> meta_key = prefix;
					meta_key.insert(meta_key.end(),
							field->first.begin(), field->first.end());
					const std::vector<uint8_t> value(field->second.begin(),
							field->second.end());
					m_meta_keys.push_back(std::move(meta_key));
					m_meta_values.push_back(value);
				}
				// Inventory lists (all slots — the block store captures
				// the full list contents).
				Inventory *inv = meta->getInventory();
				if (!inv) {
					continue;
				}
				for (InventoryList *list : inv->getLists()) {
					std::vector<uint8_t> list_key = prefix;
					const std::string &list_name = list->getName();
					list_key.insert(list_key.end(), list_name.begin(),
							list_name.end());
					m_list_names.push_back(std::move(list_key));
					ListRange range;
					range.name_index = m_list_names.size() - 1;
					range.slot_start = m_slots.size();
					range.list_size = list->getSize();
					for (u32 i = 0; i < list->getSize(); ++i) {
						const ItemStack &stack = list->getItem(i);
						uint32_t item_id = 0;
						if (!stack.empty() && !stack.name.empty()) {
							item_id = factory_item_id_from_name(
									stack.name.c_str());
						}
						FactoryRawSlotPod slot;
						slot.slot_index = i;
						slot.item_id = item_id;
						slot.count = stack.count;
						slot._pad = 0;
						m_slots.push_back(slot);
					}
					range.slot_count = m_slots.size() - range.slot_start;
					list_ranges.push_back(range);
				}
			}
		}
	}

	// Pass 2: build the PODs now that every scratch vector is final (the
	// pass-1 PODs referenced storage that push_back may have reallocated).
	m_meta.clear();
	for (size_t i = 0; i < m_meta_keys.size(); ++i) {
		FactoryRawMetaPod pod;
		pod.key = m_meta_keys[i].data();
		pod.key_len = m_meta_keys[i].size();
		pod.value = m_meta_values[i].data();
		pod.value_len = m_meta_values[i].size();
		m_meta.push_back(pod);
	}
	m_lists.clear();
	for (const auto &range : list_ranges) {
		FactoryRawListPod pod;
		pod.name = m_list_names[range.name_index].data();
		pod.name_len = m_list_names[range.name_index].size();
		pod.list_size = range.list_size;
		pod.slot_count = range.slot_count;
		pod.slots = m_slots.data() + range.slot_start;
		m_lists.push_back(pod);
	}

	out.nodes = m_nodes.data();
	out.node_count = m_nodes.size();
	out.metadata = m_meta.data();
	out.metadata_count = m_meta.size();
	out.lists = m_lists.data();
	out.list_count = m_lists.size();
	return 1;
}

// === Provider: capture the player's COMPLETE inventory (F07 manual dig) ======

uint8_t NativePersistenceAdapter::capturePlayer(const uint8_t *key,
		uint32_t key_len, FactoryRawPlayerPod &out)
{
	if (!m_env || !key || key_len == 0 || key_len > 64) {
		return 0;
	}
	const std::string name(reinterpret_cast<const char *>(key), key_len);
	RemotePlayer *player = m_env->getPlayer(name);
	if (!player) {
		return 0;
	}
	PlayerSAO *sao = player->getPlayerSAO();
	if (!sao) {
		return 0;
	}
	Inventory *inv = sao->getInventory();
	if (!inv) {
		return 0;
	}
	// Capture EVERY list and EVERY slot (the preflight needs the COMPLETE
	// inventory, not the touched-only `PlayerStore`). Plain list names
	// ("main"/"hand"); the scratch vectors keep the POD pointers stable.
	m_list_names.clear();
	m_slots.clear();
	struct ListRange
	{
		uint32_t name_index;
		uint32_t slot_start;
		uint32_t slot_count;
		uint32_t list_size;
	};
	std::vector<ListRange> list_ranges;
	for (InventoryList *list : inv->getLists()) {
		const std::string &list_name = list->getName();
		m_list_names.emplace_back(list_name.begin(), list_name.end());
		ListRange range;
		range.name_index = m_list_names.size() - 1;
		range.slot_start = m_slots.size();
		range.list_size = list->getSize();
		for (u32 i = 0; i < list->getSize(); ++i) {
			const ItemStack &stack = list->getItem(i);
			uint32_t item_id = 0;
			if (!stack.empty() && !stack.name.empty()) {
				item_id = factory_item_id_from_name(stack.name.c_str());
			}
			FactoryRawSlotPod slot;
			slot.slot_index = i;
			slot.item_id = item_id;
			slot.count = stack.count;
			slot._pad = 0;
			m_slots.push_back(slot);
		}
		range.slot_count = m_slots.size() - range.slot_start;
		list_ranges.push_back(range);
	}
	// Build the PODs now that every scratch vector is final (the pass-1 slots
	// referenced storage that push_back may have reallocated).
	m_lists.clear();
	for (const auto &range : list_ranges) {
		FactoryRawListPod pod;
		pod.name = m_list_names[range.name_index].data();
		pod.name_len = m_list_names[range.name_index].size();
		pod.list_size = range.list_size;
		pod.slot_count = range.slot_count;
		pod.slots = m_slots.data() + range.slot_start;
		m_lists.push_back(pod);
	}
	out.lists = m_lists.data();
	out.list_count = m_lists.size();
	return 1;
}

// === Applier: apply an approved postimage ====================================

uint8_t NativePersistenceAdapter::applierThunk(uint32_t store_class,
		const uint8_t *key, uint32_t key_len,
		const FactoryRawMapBlockPod *map_block,
		const FactoryRawPlayerPod *player, void *user_data)
{
	auto *ctx = static_cast<ApplyContext *>(user_data);
	if (!ctx || !ctx->env) {
		return 0;
	}
	if (store_class == 1) {
		// F07 manual dig recovery: apply the player's COMPLETE inventory
		// postimage (plain list names, e.g. "main") to the digger's Inventory
		// and collect the player key for the grouped player-database save.
		// Field-scoped: only differing slot values are written.
		if (!player || key_len == 0 || key_len > 64) {
			return 0;
		}
		const std::string name(reinterpret_cast<const char *>(key), key_len);
		RemotePlayer *rp = ctx->env->getPlayer(name);
		if (!rp) {
			return 0;
		}
		PlayerSAO *sao = rp->getPlayerSAO();
		if (!sao) {
			return 0;
		}
		Inventory *inv = sao->getInventory();
		if (!inv) {
			return 0;
		}
		const IItemDefManager *itemdef =
				ctx->env->getGameDef()->getItemDefManager();
		for (uint32_t i = 0; i < player->list_count; ++i) {
			const FactoryRawListPod &list_pod = player->lists[i];
			const std::string list_name(
					reinterpret_cast<const char *>(list_pod.name),
					list_pod.name_len);
			InventoryList *list = inv->getList(list_name);
			if (!list && list_pod.slot_count > 0) {
				list = inv->addList(list_name, list_pod.list_size);
			}
			if (!list) {
				continue;
			}
			for (uint32_t j = 0; j < list_pod.slot_count; ++j) {
				const FactoryRawSlotPod &slot_pod = list_pod.slots[j];
				if (slot_pod.slot_index >= list->getSize()) {
					continue;
				}
				ItemStack desired;
				if (slot_pod.item_id != 0 && slot_pod.count != 0) {
					const char *item_name =
							factory_item_name(slot_pod.item_id);
					if (!item_name) {
						warningstream << "Factuanti: persistence: unknown item id "
								<< slot_pod.item_id << std::endl;
						continue;
					}
					desired = ItemStack(item_name, slot_pod.count, 0, itemdef);
				}
				const ItemStack &live = list->getItem(slot_pod.slot_index);
				if (live.name != desired.name || live.count != desired.count) {
					list->changeItem(slot_pod.slot_index, desired);
				}
			}
		}
		// Collect the player key for the grouped player save (recovery step 2).
		std::vector<uint8_t> key_vec(key, key + key_len);
		if (std::find(ctx->touched_player_keys.begin(),
				ctx->touched_player_keys.end(), key_vec) ==
				ctx->touched_player_keys.end()) {
			ctx->touched_player_keys.push_back(std::move(key_vec));
		}
		return 1;
	}
	if (store_class != 0 || !map_block) {
		return 0;
	}
	ApplyContext &local_ctx = *ctx;
	if (key_len == 12) {
		int32_t bx, by, bz;
		keyToBlock(key, bx, by, bz);
		local_ctx.touched_blocks.push_back(
				v3s16(bx, by, bz));
	}
	ServerMap &map = ctx->env->getServerMap();
	// Nodes: write only where the live node differs (field-scoped).
	int32_t bx = 0, by = 0, bz = 0;
	if (key_len == 12) {
		keyToBlock(key, bx, by, bz);
	}
	const v3s16 base(bx * 16, by * 16, bz * 16);
	bool nodes_changed = false;
	for (uint32_t i = 0; i < map_block->node_count; ++i) {
		const uint32_t rx = i % 16;
		const uint32_t ry = (i / 16) % 16;
		const uint32_t rz = i / 256;
		const v3s16 p(base.X + rx, base.Y + ry, base.Z + rz);
		const MapNode live = map.getNode(p);
		const FactoryRawNodePod &pod = map_block->nodes[i];
		if (live.getContent() != pod.content_id ||
				live.param1 != pod.param1 || live.param2 != pod.param2) {
			map.setNode(p, MapNode(pod.content_id, pod.param1, pod.param2));
			nodes_changed = true;
		}
	}
	if (nodes_changed) {
		// Mark the block dirty so the engine save queue sees the change
		// (the grouped durable save below persists it explicitly).
		if (MapBlock *block = map.getBlockNoCreateNoEx(base)) {
			block->raiseModified(MOD_STATE_WRITE_NEEDED,
					MOD_REASON_SET_NODE);
		}
	}
	// Inventory lists + metadata fields under the pos-prefixed convention.
	const IItemDefManager *itemdef =
			ctx->env->getGameDef()->getItemDefManager();
	for (uint32_t i = 0; i < map_block->list_count; ++i) {
		const FactoryRawListPod &list_pod = map_block->lists[i];
		v3s16 pos;
		std::string list_name;
		if (!parseMetaKey(list_pod.name, list_pod.name_len, pos,
					list_name)) {
			warningstream << "Factuanti: persistence: malformed list key"
					<< std::endl;
			continue;
		}
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (!meta) {
			// The machine was removed natively: the postimage field is
			// skipped (native-wins).
			continue;
		}
		Inventory *inv = meta->getInventory();
		if (!inv) {
			continue;
		}
		InventoryList *list = inv->getList(list_name);
		if (!list && list_pod.slot_count > 0) {
			list = inv->addList(list_name, list_pod.list_size);
		}
		if (!list) {
			continue;
		}
		bool changed = false;
		for (uint32_t j = 0; j < list_pod.slot_count; ++j) {
			const FactoryRawSlotPod &slot_pod = list_pod.slots[j];
			if (slot_pod.slot_index >= list->getSize()) {
				continue;
			}
			ItemStack desired;
			if (slot_pod.item_id != 0 && slot_pod.count != 0) {
				const char *name =
						factory_item_name(slot_pod.item_id);
				if (!name) {
					warningstream
							<< "Factuanti: persistence: unknown item id "
							<< slot_pod.item_id << std::endl;
					continue;
				}
				desired = ItemStack(name, slot_pod.count, 0, itemdef);
			}
			const ItemStack &live = list->getItem(slot_pod.slot_index);
			if (live.name != desired.name || live.count != desired.count) {
				list->changeItem(slot_pod.slot_index, desired);
				changed = true;
			}
		}
		if (changed) {
			MapEditEvent event;
			event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
			event.setPositionModified(pos);
			map.dispatchEvent(event);
		}
	}
	for (uint32_t i = 0; i < map_block->metadata_count; ++i) {
		const FactoryRawMetaPod &meta_pod = map_block->metadata[i];
		v3s16 pos;
		std::string field;
		if (!parseMetaKey(meta_pod.key, meta_pod.key_len, pos, field)) {
			continue;
		}
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (!meta) {
			continue;
		}
		const std::string value(
				reinterpret_cast<const char *>(meta_pod.value),
				meta_pod.value_len);
		if (meta->getString(field) != value) {
			meta->setString(field, value);
			MapEditEvent event;
			event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
			event.setPositionModified(pos);
			map.dispatchEvent(event);
		}
	}
	return 1;
}

bool NativePersistenceAdapter::applyMapBlock(const FactoryRawMapBlockPod &pod,
		ApplyContext &ctx)
{
	(void)pod;
	(void)ctx;
	return true;
}

// === Recovery =================================================================

PersistenceRecovery NativePersistenceAdapter::recover(bool proven_new_world)
{
	if (!m_handle) {
		return PersistenceRecovery::Quarantined;
	}
	FactoryRecoverOutPod out;
	std::memset(&out, 0, sizeof(out));
	const uint32_t st = factory_persistence_recover(m_handle,
			proven_new_world ? 0 : 1, providerThunk, this, &out);
	if (st != 0) {
		// Read-only/cap/internal: the Rust manager holds the state; the
		// Server wiring logs and refuses mutations.
		return PersistenceRecovery::Quarantined;
	}
	m_recover_out = out;
	switch (out.plan) {
	case 0:
		return PersistenceRecovery::Fresh;
	case 1:
		return PersistenceRecovery::Loaded;
	case 2:
		m_has_pending_recovery = true;
		return PersistenceRecovery::Prepared;
	default:
		return PersistenceRecovery::Quarantined;
	}
}

bool NativePersistenceAdapter::completePreparedRecovery()
{
	if (!m_handle || !m_has_pending_recovery) {
		return false;
	}
	const uint32_t rollforward_count = m_recover_out.prepared_store_count;
	const uint32_t verify_count = m_recover_out.verification_store_count;
	const bool roll_forward = m_recover_out.prepared_resolution == 0;

	// 1. Roll forward: write the postimages of the preimage-matching stores
	//    (CommitOnly needs no native write — the apply is already durable).
	ApplyContext ctx;
	ctx.env = m_env;
	if (roll_forward) {
		for (uint32_t i = 0; i < rollforward_count; ++i) {
			const uint32_t applied = factory_prepared_apply(m_handle, i,
					applierThunk, &ctx, nullptr);
			if (applied != 1) {
				errorstream << "Factuanti: persistence: roll-forward apply "
						"failed for store " << i << std::endl;
				return false;
			}
		}
	}

	// 2. The grouped per-database durable save: every touched block is saved
	//    as one map-database group, and (F07 manual dig) every touched player
	//    as one player-database group. An engine save is acknowledged only
	//    after its durable write succeeds.
	if (!ctx.touched_blocks.empty()) {
		if (!saveMapBlocks(ctx.touched_blocks)) {
			errorstream << "Factuanti: persistence: grouped map save failed"
					<< std::endl;
			return false;
		}
	}
	if (!ctx.touched_player_keys.empty()) {
		if (!savePlayers(ctx.touched_player_keys)) {
			errorstream << "Factuanti: persistence: grouped player save failed"
					<< std::endl;
			return false;
		}
	}

	// 3. Readback verification: every touched store must hash to its
	//    recorded postimage before the sole commit append (§6.1). A
	//    mismatch (or an unreadable store) quarantines — never guessed.
	for (uint32_t i = 0; i < verify_count; ++i) {
		uint8_t match = 0;
		const uint32_t st = factory_prepared_verify_store(m_handle, i,
				providerThunk, this, &match);
		if (st != 0 || match != 1) {
			errorstream << "Factuanti: persistence: readback verification "
					"failed for store " << i << " — not committing"
					<< std::endl;
			return false;
		}
	}

	// 4. The sole commit/close: truncate any non-durable tail, append the
	//    committed record and apply the Rust delta.
	const uint32_t st = factory_persistence_finish_prepared(m_handle);
	m_has_pending_recovery = false;
	if (st != 0) {
		errorstream << "Factuanti: persistence: finish_prepared failed ("
				<< st << ")" << std::endl;
		return false;
	}
	return true;
}

// === F04 SimWriteTransaction (guide 11a F04 step 1 / §4) =====================

SimWriteTransaction::SimWriteTransaction(FactoryHandle *handle) : m_handle(handle)
{
	// The caller must already hold the engine EnvAutoLock (lock order:
	// environment first, Rust side second). Opening the Rust write transaction
	// guards every `_locked` mutation FFI to this thread; a nested or
	// cross-thread begin fails closed.
	if (m_handle)
		m_open = factory_write_transaction_begin(m_handle);
}

SimWriteTransaction::~SimWriteTransaction()
{
	// Reverse lock order: close the Rust transaction before the caller releases
	// EnvAutoLock.
	if (m_open && m_handle)
		factory_write_transaction_end(m_handle);
}

// === Batch boundary ===========================================================

bool NativePersistenceAdapter::batchPrepare(
		const std::vector<FactoryBatchOpPod> &hints,
		FactoryBatchPrepareOutPod &out)
{
	if (!m_handle || hints.empty()) {
		return false;
	}
	std::memset(&out, 0, sizeof(out));
	// The caller pre-allocates the buffers; the adapter fills the counts.
	static std::vector<FactoryStoreRefPod> stores_storage;
	static std::vector<FactoryInvWritePod> writes_storage;
	static std::vector<FactoryMetaWritePod> meta_writes_storage;
	static std::vector<FactoryPlayerWritePod> player_writes_storage;
	stores_storage.resize(256);
	writes_storage.resize(2048);
	meta_writes_storage.resize(256);
	player_writes_storage.resize(64);
	out.stores = stores_storage.data();
	out.stores_cap = stores_storage.size();
	out.writes = writes_storage.data();
	out.writes_cap = writes_storage.size();
	out.meta_writes = meta_writes_storage.data();
	out.meta_writes_cap = meta_writes_storage.size();
	out.player_writes = player_writes_storage.data();
	out.player_writes_cap = player_writes_storage.size();
	// F07 first-use init: supply the world seed so the batch derives the
	// deterministic init candidate for a deposit first extracted while
	// Uninitialized. Idempotent (the seed is constant per world); setting it
	// here guarantees it is fresh before every prepare.
	if (m_env) {
		factory_set_world_seed(m_handle, m_env->getServerMap().getSeed());
	}
	const uint32_t st = factory_batch_prepare_locked(m_handle,
			hints.data(), hints.size(), providerThunk, this, &out);
	if (st != 0) {
		return false;
	}
	return out.status == 0;
}

bool NativePersistenceAdapter::batchCommit(uint64_t batch_id)
{
	if (!m_handle) {
		return false;
	}
	return factory_batch_commit_locked(m_handle, batch_id) == 0;
}

bool NativePersistenceAdapter::runDrainedBatch(
		const std::vector<FactoryBatchOpPod> &hints,
		DrainedBatchOutcome *outcome)
{
	if (!m_handle || hints.empty()) {
		return false;
	}

	// F04 guard: the whole drained batch runs inside one write transaction.
	// The caller holds EnvAutoLock; the guard closes on every exit path.
	SimWriteTransaction tx(m_handle);
	if (!tx.isOpen()) {
		errorstream << "Factuanti: persistence: write transaction refused "
				"(nested or cross-thread) — batch skipped" << std::endl;
		return false;
	}

	// 1. Prepare: Rust dry-runs the hints, captures the native pre/postimages
	//    and durably writes the prepared record. A refusal or an FFI error
	//    leaves no durable mutation and nothing to commit. `batchPrepare` fills
	//    `out` (status + the F07 manual-dig decision) even on a refusal, so the
	//    dig handler can surface the decision.
	FactoryBatchPrepareOutPod out;
	if (!batchPrepare(hints, out)) {
		if (outcome) {
			outcome->committed = false;
			outcome->prepare_status = out.status;
			outcome->manual_dig_decision = out.manual_dig_decision;
			outcome->manual_dig_exhausted = out.manual_dig_exhausted;
		}
		return false;
	}
	if (outcome) {
		outcome->committed = false;
		outcome->prepare_status = out.status;
		outcome->manual_dig_decision = out.manual_dig_decision;
		outcome->manual_dig_exhausted = out.manual_dig_exhausted;
	}

	// 2. Commit-time CAS revalidation: every touched store must still match
	//    its recorded preimage. A mismatch (or unreadable store) stops here —
	//    the prepared record is left for the §6.1 recovery decision table.
	const uint32_t cas = factory_batch_verify_preimages_locked(m_handle,
			providerThunk, this);
	if (cas != 0) {
		errorstream << "Factuanti: persistence: CAS revalidation failed ("
				<< cas << ") — batch left prepared, not committed"
				<< std::endl;
		return false;
	}

	// 3. Apply the approved native writes. Amendment A1 retired the
	//    container writes: the batch plans NO native container writes (the
	//    poststate rides the delta sections and the post-commit mirror
	//    rebuild), so `out.writes` stays empty for the current op kinds —
	//    the mechanism remains for ABI stability and future non-container
	//    native stores. The F07 deposit counter metadata and the manual-dig
	//    PLAYER inventory yield are still applied here.
	applyWrites(out.writes, out.write_count);
	applyMetaWrites(out.meta_writes, out.meta_write_count);
	applyPlayerWrites(out.player_writes, out.player_write_count);

	// 4. Grouped durable saves: the touched map blocks (one database) and the
	//    touched players (the player database). The engine saves are
	//    acknowledged only after their durable writes succeed.
	const std::vector<v3s16> blocks = touchedBlocks(out.writes,
			out.write_count, out.meta_writes, out.meta_write_count);
	if (!blocks.empty() && !saveMapBlocks(blocks)) {
		errorstream << "Factuanti: persistence: grouped map save failed — "
				"batch left prepared, not committed" << std::endl;
		return false;
	}
	// F07 manual dig: collect the distinct diggers from the player writes and
	// durably save each player inventory (the yield is part of the batch).
	std::vector<std::vector<uint8_t>> player_keys;
	for (uint32_t i = 0; i < out.player_write_count; ++i) {
		const FactoryPlayerWritePod &pw = out.player_writes[i];
		if (pw.player_key_len == 0 || pw.player_key_len > 64) {
			continue;
		}
		std::vector<uint8_t> key(pw.player_key,
				pw.player_key + pw.player_key_len);
		if (std::find(player_keys.begin(), player_keys.end(), key) ==
				player_keys.end()) {
			player_keys.push_back(std::move(key));
		}
	}
	if (!player_keys.empty() && !savePlayers(player_keys)) {
		errorstream << "Factuanti: persistence: grouped player save failed — "
				"batch left prepared, not committed" << std::endl;
		return false;
	}

	// 5. Readback verification: every touched store (map block or player
	//    inventory) must hash to its recorded postimage before the sole commit
	//    append.
	for (uint32_t i = 0; i < out.store_count; ++i) {
		const FactoryStoreRefPod &ref = out.stores[i];
		const std::vector<uint8_t> key(ref.key, ref.key + ref.key_len);
		std::array<uint8_t, 32> expected;
		std::memcpy(expected.data(), ref.postimage_hash, expected.size());
		if (!verifyStoreHash(ref.store_class, key, expected)) {
			errorstream << "Factuanti: persistence: readback verification "
					"failed for store " << i << " — not committing"
					<< std::endl;
			return false;
		}
	}

	// 6. The sole commit/close: append the committed record and apply the Rust
	//    delta. The caller performs no second append/close.
	const bool committed = batchCommit(out.batch_id);
	// F04 step 11: report the ACTUAL transfer results of the committed batch
	// inside the locked scope (roadmap §6.4) — a pure reporter, never a
	// second generation owner, never a journal record. Every non-applied
	// outcome is EXPLICIT (typed status + actual moved): never a silent
	// return, never a "lost" log. The buffer matches the drained-batch
	// intent cap; a larger true count is never truncated (the FFI reports it
	// and drains nothing).
	if (committed) {
		FactoryTransferResultPod results[256];
		const uint32_t result_cap =
				static_cast<uint32_t>(sizeof(results) / sizeof(results[0]));
		const uint32_t result_count =
				factory_transfer_result_locked(m_handle, results, result_cap);
		if (result_count > 0 && result_count <= result_cap) {
			for (uint32_t i = 0; i < result_count; ++i) {
				if (results[i].status != 0) {
					infostream << "Factuanti: transfer intent "
							<< results[i].intent_id << " status="
							<< results[i].status << " moved="
							<< results[i].moved << std::endl;
				}
			}
		}
		// Inventory-rust-authority Increment 1d (amendment A1): rebuild the
		// transport mirrors of the batch-touched container positions from
		// the Rust-authoritative store — the native lists are transport for
		// the dig drops, the persistence and the batch preimages, never the
		// authority. Runs inside the still-open write transaction (the RAII
		// guard closes on the function return).
		rebuildTouchedContainerMirrors(hints);
	}
	if (outcome) {
		outcome->committed = committed;
	}
	return committed;
}

// === Native apply plan + grouped save ========================================

uint32_t NativePersistenceAdapter::applyWrites(const FactoryInvWritePod *writes,
		uint32_t count)
{
	if (!m_env || !writes) {
		return 0;
	}
	ServerMap &map = m_env->getServerMap();
	const IItemDefManager *itemdef =
			m_env->getGameDef()->getItemDefManager();
	uint32_t applied = 0;
	for (uint32_t i = 0; i < count; ++i) {
		const FactoryInvWritePod &write = writes[i];
		const v3s16 pos(write.x, write.y, write.z);
		std::string list_name(
			reinterpret_cast<const char *>(write.list_name),
				strnlen(reinterpret_cast<const char *>(write.list_name),
						sizeof(write.list_name)));
		if (list_name.empty()) {
			continue;
		}
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (!meta) {
			continue;
		}
		Inventory *inv = meta->getInventory();
		if (!inv) {
			continue;
		}
		InventoryList *list = inv->getList(list_name);
		if (!list || write.slot_index >= list->getSize()) {
			warningstream << "Factuanti: persistence: write targets a missing "
					"list/slot at (" << pos.X << "," << pos.Y << ","
					<< pos.Z << ")" << std::endl;
			continue;
		}
		ItemStack desired;
		if (write.item_id != 0 && write.count != 0) {
			const char *name = factory_item_name(write.item_id);
			if (!name) {
				warningstream << "Factuanti: persistence: unknown item id "
						<< write.item_id << std::endl;
				continue;
			}
			desired = ItemStack(name, write.count, 0, itemdef);
		}
		const ItemStack &live = list->getItem(write.slot_index);
		if (live.name != desired.name || live.count != desired.count) {
			list->changeItem(write.slot_index, desired);
			++applied;
		}
		MapEditEvent event;
		event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
		event.setPositionModified(pos);
		map.dispatchEvent(event);
	}
	return applied;
}

uint32_t NativePersistenceAdapter::applyMetaWrites(const FactoryMetaWritePod *writes,
		uint32_t count)
{
	if (!m_env || !writes) {
		return 0;
	}
	ServerMap &map = m_env->getServerMap();
	uint32_t applied = 0;
	for (uint32_t i = 0; i < count; ++i) {
		const FactoryMetaWritePod &write = writes[i];
		const v3s16 pos(write.x, write.y, write.z);
		std::string key(
			reinterpret_cast<const char *>(write.key),
				strnlen(reinterpret_cast<const char *>(write.key),
						sizeof(write.key)));
		if (key.empty()) {
			continue;
		}
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (!meta) {
			// F07: a freshly generated deposit has NO metadata until the
			// first batch writes the deposit counter — create it (the
			// machine-inventory path does the same). Silently skipping the
			// write here would leave the node uninitialized, fail the
			// readback verification and never commit the dig.
			meta = new NodeMetadata(m_env->getGameDef()->getItemDefManager());
			map.setNodeMetadata(pos, meta);
		}
		// The value is the NUL-terminated field value; value_len bytes are
		// the intended payload (the decimal deposit counter), clamped to the
		// buffer so a corrupt length never reads past it.
		const uint32_t vlen =
			std::min(write.value_len, (uint32_t)sizeof(write.value));
		const std::string value(
			reinterpret_cast<const char *>(write.value), vlen);
		if (meta->getString(key) != value) {
			meta->setString(key, value);
			++applied;
		}
		MapEditEvent event;
		event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
		event.setPositionModified(pos);
		map.dispatchEvent(event);
	}
	return applied;
}

// Test-only fault seam (WP3 2.1 crash-point suite): process-global flag,
// always false in production (only the test harness arms it, and resets it).
bool NativePersistenceAdapter::s_test_fault_map_save_fails = false;

void NativePersistenceAdapter::setTestFaultMapSaveFails(bool value) {
	s_test_fault_map_save_fails = value;
}

bool NativePersistenceAdapter::saveMapBlocks(
		const std::vector<v3s16> &block_positions)
{
	if (s_test_fault_map_save_fails) {
		// WP3 2.1 fault seam: simulate the grouped map-database save failing.
		// runDrainedBatch then aborts the batch before its sole commit.
		return false;
	}
	if (!m_env) {
		return false;
	}
	ServerMap &map = m_env->getServerMap();
	for (const v3s16 &block_pos : block_positions) {
		MapBlock *block = map.getBlockNoCreateNoEx(block_pos);
		if (!block) {
			warningstream << "Factuanti: persistence: block ("
					<< block_pos.X << "," << block_pos.Y << ","
					<< block_pos.Z << ") is not loaded" << std::endl;
			return false;
		}
		if (!map.saveBlock(block)) {
			errorstream << "Factuanti: persistence: durable save failed for ("
					<< block_pos.X << "," << block_pos.Y << ","
					<< block_pos.Z << ")" << std::endl;
			return false;
		}
	}
	return true;
}

bool NativePersistenceAdapter::savePlayers(
		const std::vector<std::vector<uint8_t>> &player_keys)
{
	if (!m_env) {
		return false;
	}
	// F07 manual dig: the grouped player-database save. Each key is a
	// canonical player id (the player name); the engine save is acknowledged
	// only after its durable write succeeds (a failure leaves the batch
	// prepared, never committed).
	for (const auto &key : player_keys) {
		if (key.empty() || key.size() > 64) {
			continue;
		}
		const std::string name(key.begin(), key.end());
		RemotePlayer *player = m_env->getPlayer(name);
		if (!player) {
			warningstream << "Factuanti: persistence: player save targets an "
					"unknown player '" << name << "'" << std::endl;
			return false;
		}
		try {
			m_env->savePlayer(player);
		} catch (const DatabaseException &e) {
			errorstream << "Factuanti: persistence: player save failed for '"
					<< name << "': " << e.what() << std::endl;
			return false;
		}
	}
	return true;
}

uint32_t NativePersistenceAdapter::applyPlayerWrites(
		const FactoryPlayerWritePod *writes, uint32_t count)
{
	if (!m_env || !writes) {
		return 0;
	}
	const IItemDefManager *itemdef =
			m_env->getGameDef()->getItemDefManager();
	uint32_t applied = 0;
	for (uint32_t i = 0; i < count; ++i) {
		const FactoryPlayerWritePod &write = writes[i];
		if (write.player_key_len == 0 || write.player_key_len > 64) {
			continue;
		}
		const std::string name(
				reinterpret_cast<const char *>(write.player_key),
				write.player_key_len);
		RemotePlayer *player = m_env->getPlayer(name);
		if (!player) {
			warningstream << "Factuanti: persistence: player write targets an "
					"unknown player '" << name << "'" << std::endl;
			continue;
		}
		PlayerSAO *sao = player->getPlayerSAO();
		if (!sao) {
			continue;
		}
		Inventory *inv = sao->getInventory();
		if (!inv) {
			continue;
		}
		std::string list_name(
			reinterpret_cast<const char *>(write.list_name),
				strnlen(reinterpret_cast<const char *>(write.list_name),
						sizeof(write.list_name)));
		if (list_name.empty()) {
			continue;
		}
		InventoryList *list = inv->getList(list_name);
		if (!list || write.slot_index >= list->getSize()) {
			warningstream << "Factuanti: persistence: player write targets a "
					"missing list/slot for '" << name << "'" << std::endl;
			continue;
		}
		ItemStack desired;
		if (write.item_id != 0 && write.count != 0) {
			const char *item_name = factory_item_name(write.item_id);
			if (!item_name) {
				warningstream << "Factuanti: persistence: unknown item id "
						<< write.item_id << std::endl;
				continue;
			}
			desired = ItemStack(item_name, write.count, 0, itemdef);
		}
		const ItemStack &live = list->getItem(write.slot_index);
		if (live.name != desired.name || live.count != desired.count) {
			list->changeItem(write.slot_index, desired);
			++applied;
		}
	}
	return applied;
}

void NativePersistenceAdapter::rebuildTouchedContainerMirrors(
		const std::vector<FactoryBatchOpPod> &hints)
{
	if (!m_env || !m_handle)
		return;
	ServerMap &map = m_env->getServerMap();
	const IItemDefManager *itemdef =
			m_env->getGameDef()->getItemDefManager();
	const NodeDefManager *nodedef =
			m_env->getGameDef()->getNodeDefManager();
	// The touched positions: every drained op carries its node position, and
	// a transfer's destination (to_x/to_y/to_z) is a container endpoint too —
	// both ride the same post-commit rebuild (amendment A1: the native
	// lists are rebuilt mirrors; the batch plans no container writes).
	// Rebuilding a position without a Rust store is a silent no-op (the
	// mirror rebuild fails closed on the info query), so the union of op
	// positions is safe for every op kind.
	std::vector<v3s16> positions;
	positions.reserve(hints.size() * 2);
	for (const FactoryBatchOpPod &op : hints) {
		const v3s16 pos(op.x, op.y, op.z);
		if (std::find(positions.begin(), positions.end(), pos) ==
				positions.end())
			positions.push_back(pos);
		if (op.kind == 4 /* OP_KIND_TRANSFER */) {
			const v3s16 dst(op.to_x, op.to_y, op.to_z);
			if (dst != pos &&
					std::find(positions.begin(), positions.end(), dst) ==
							positions.end())
				positions.push_back(dst);
		}
	}
	for (const v3s16 &pos : positions) {
		factuanti::rebuildContainerMirror(m_handle, map, pos, itemdef);
		// Meta-formspec refresh (the stock right-click mechanism): a
		// committed batch may have changed the machine state the node-shared
		// form snapshot shows (progress, state) — the refresh is change-only.
		factuanti::refreshNodeFormspecMeta(m_handle, map, pos, nodedef,
				itemdef);
	}
}

bool NativePersistenceAdapter::verifyStoreHash(uint32_t store_class,
		const std::vector<uint8_t> &key,
		const std::array<uint8_t, 32> &expected_hash)
{
	if (!m_env) {
		return false;
	}
	uint8_t hash[32];
	if (store_class == 0) {
		if (key.size() != 12) {
			return false;
		}
		FactoryRawMapBlockPod pod;
		if (captureMapBlock(key.data(), key.size(), pod) == 0) {
			return false;
		}
		if (factory_canonical_store_hash(0, &pod, nullptr, hash) == 0) {
			return false;
		}
	} else if (store_class == 1) {
		// F07 manual dig: re-capture the player's COMPLETE inventory store and
		// hash it (the readback verification of the digger's postimage).
		FactoryRawPlayerPod pod;
		if (capturePlayer(key.data(), key.size(), pod) == 0) {
			return false;
		}
		if (factory_canonical_store_hash(1, nullptr, &pod, hash) == 0) {
			return false;
		}
	} else {
		return false;
	}
	return std::memcmp(hash, expected_hash.data(), 32) == 0;
}

std::vector<v3s16> NativePersistenceAdapter::touchedBlocks(
		const FactoryInvWritePod *writes, uint32_t write_count,
		const FactoryMetaWritePod *meta_writes, uint32_t meta_write_count) const
{
	std::vector<v3s16> blocks;
	auto add_block = [&blocks](const v3s16 &pos) {
		const v3s16 block = blockPosOf(pos);
		if (std::find(blocks.begin(), blocks.end(), block) ==
				blocks.end()) {
			blocks.push_back(block);
		}
	};
	if (writes) {
		for (uint32_t i = 0; i < write_count; ++i) {
			add_block(v3s16(writes[i].x, writes[i].y, writes[i].z));
		}
	}
	// F07: the deposit counter lives in the deposit node's metadata, which may
	// be in a different block than the drill (the node below can cross a block
	// boundary); those blocks must be durably saved too.
	if (meta_writes) {
		for (uint32_t i = 0; i < meta_write_count; ++i) {
			add_block(
					v3s16(meta_writes[i].x, meta_writes[i].y, meta_writes[i].z));
		}
	}
	return blocks;
}

// === Lifecycle wrappers ======================================================

bool NativePersistenceAdapter::saveSnapshot()
{
	if (!m_handle) {
		return false;
	}
	uint64_t snapshot_id = 0;
	return factory_persistence_save_snapshot(m_handle, &snapshot_id) == 0;
}

int NativePersistenceAdapter::maybeCheckpoint()
{
	if (!m_handle) {
		return -1;
	}
	const uint32_t st = factory_persistence_maybe_checkpoint(m_handle);
	if (st == 0) {
		return 0;
	}
	if (st == 1) {
		return 1;
	}
	return -static_cast<int>(st);
}

bool NativePersistenceAdapter::isReadOnly()
{
	if (!m_handle) {
		return true;
	}
	FactoryPersistenceStatusPod status;
	std::memset(&status, 0, sizeof(status));
	if (factory_persistence_status(m_handle, &status) != 0) {
		return true;
	}
	return status.read_only != 0;
}

uint32_t NativePersistenceAdapter::quarantineReason()
{
	if (!m_handle) {
		return 0;
	}
	FactoryPersistenceStatusPod status;
	std::memset(&status, 0, sizeof(status));
	if (factory_persistence_status(m_handle, &status) != 0) {
		return 0;
	}
	return status.quarantine_reason;
}

} // namespace factuanti