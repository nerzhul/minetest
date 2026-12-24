#include "factuanti/ore_registration.h"

#include "log.h"
#include "mapgen/mg_ore.h"
#include "nodedef.h"
#include "nodemetadata.h"
#include "servermap.h"
#include "util/string.h"

#include <cstdlib>
#include <string>

namespace factuanti {

s32 metaGetInt(const NodeMetadata &meta, const std::string &key)
{
	const std::string value = meta.getString(key);
	if (value.empty())
		return 0;
	return (s32)strtol(value.c_str(), nullptr, 10);
}

void metaSetInt(NodeMetadata &meta, const std::string &key, s32 value)
{
	meta.setString(key, itos(value));
}

// Thin adapters over the Rust ore content authority (content/ores.rs). The
// deposit tables, the deterministic purity hash, the raw-item mapping and the
// manual-dig plan all live in Rust; C++ only forwards and copies the results.

bool isOreNodeName(const std::string &name)
{
	// F07 step 1: the single fail-closed OreIdentity resolver is the deposit-
	// name authority; the legacy prefix check is retired here.
	return factory_is_ore_identity(name.c_str());
}

u8 computeOrePurity(u64 seed, v3s16 pos, const std::string &ore_name)
{
	return factory_compute_ore_purity(seed, pos.X, pos.Y, pos.Z,
			ore_name.c_str());
}

std::string oreNameToRawItemName(const std::string &ore_node_name, u8 purity)
{
	const char *raw = factory_ore_raw_item_name(ore_node_name.c_str(), purity);
	return raw ? std::string(raw) : std::string();
}

void ensureOreMetadata(ServerMap &map, v3s16 pos, const std::string &ore_name,
		const IItemDefManager *itemdef)
{
	// The initial amount is 0 for an unknown ore (Rust fails closed), so this
	// also guards against initializing a non-deposit node.
	const u32 initial = factory_ore_initial_amount(ore_name.c_str());
	if (initial == 0)
		return;

	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta) {
		meta = new NodeMetadata(itemdef);
		map.setNodeMetadata(pos, meta);
	}
	if (meta->contains("ore_type"))
		return; // idempotent: the deposit keeps its state

	const u8 purity = factory_compute_ore_purity(map.getSeed(), pos.X, pos.Y,
			pos.Z, ore_name.c_str());
	meta->setString("ore_type", ore_name);
	metaSetInt(*meta, "ore_purity", purity);
	metaSetInt(*meta, "ore_max", (s32)initial);
	metaSetInt(*meta, "ore_remaining", (s32)initial);
}

// === OreManager registration (Rust owns the deposit content) ================

namespace {

// Targets for the registration callback (set during registerOreDeposits). The
// C callback carries no context, so the nodedef/manager and the success count
// are passed through file-scope state for the duration of the synchronous call
// (same pattern as craft_registration.cpp).
NodeDefManager *g_ore_nodedef = nullptr;
OreManager *g_ore_mgr = nullptr;
u32 g_ore_registered = 0;

void oreRegisterCallback(const OreDepositPod *pod)
{
	if (!g_ore_nodedef || !g_ore_mgr || !pod || !pod->node_name)
		return;

	const std::string node_name = pod->node_name;
	const content_t ore_id = g_ore_nodedef->getId(node_name);
	if (ore_id == CONTENT_IGNORE) {
		warningstream << "Factuanti: ore node '" << node_name
				<< "' not found, skipping" << std::endl;
		return;
	}

	// Same sequence as the Lua register_ore API: create, configure, hand
	// ownership to the manager, then queue the node name resolution (c_ore /
	// c_wherein are resolved by the NodeDefManager once registration is
	// complete).
	Ore *ore = g_ore_mgr->create(ORE_SCATTER);
	ore->name = node_name;
	ore->clust_scarcity = pod->clust_scarcity;
	ore->clust_num_ores = pod->clust_num_ores;
	ore->clust_size = pod->clust_size;
	ore->y_min = pod->y_min;
	ore->y_max = pod->y_max;
	ore->flags = 0; // uniform scattering, no noise threshold
	ore->nthresh = 0.0f;

	if (g_ore_mgr->add(ore) == OBJDEF_INVALID_HANDLE) {
		errorstream << "Factuanti: failed to add ore '" << node_name
				<< "' to the ore manager" << std::endl;
		delete ore;
		return;
	}

	ore->m_nodenames.push_back(node_name);
	ore->m_nodenames.push_back("factuanti:stone");
	ore->m_nnlistsizes.push_back(1);
	g_ore_nodedef->pendNodeResolve(ore);
	g_ore_registered++;

	infostream << "Factuanti: registered ore '" << node_name << "' (y: "
			<< pod->y_min << " to " << pod->y_max << ", scarcity: "
			<< pod->clust_scarcity << ")" << std::endl;
}

} // namespace

u32 registerOreDeposits(NodeDefManager *nodedef, OreManager *oremgr)
{
	if (!nodedef || !oremgr)
		return 0;

	// Deposits are placed inside stone (the factuanti terrain node).
	const content_t stone_id = nodedef->getId("factuanti:stone");
	if (stone_id == CONTENT_IGNORE) {
		errorstream << "Factuanti: cannot register ore deposits — "
				"factuanti:stone is not registered" << std::endl;
		return 0;
	}

	g_ore_nodedef = nodedef;
	g_ore_mgr = oremgr;
	g_ore_registered = 0;
	factory_register_ore_deposits(oreRegisterCallback);
	g_ore_nodedef = nullptr;
	g_ore_mgr = nullptr;

	infostream << "Factuanti: registered " << g_ore_registered
			<< " ore deposits" << std::endl;
	return g_ore_registered;
}

} // namespace factuanti