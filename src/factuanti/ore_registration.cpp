#include "factuanti/ore_registration.h"

#include "log.h"
#include "mapgen/mg_ore.h"
#include "nodedef.h"
#include "nodemetadata.h"
#include "servermap.h"
#include "util/string.h"

#include <cstdlib>
#include <cstring>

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

namespace {

struct OreDepositDef {
	const char *node_name;
	s16 y_min;
	s16 y_max;
	// OreScatter parameters: a cluster appears with a 1-in-clust_scarcity
	// chance per node and places clust_num_ores nodes in a clust_size^3
	// cube. clust_scarcity is calibrated so cluster density follows the
	// rarity column of the phase 6b plan (common -> extremely rare).
	u32 clust_scarcity;
	s16 clust_num_ores;
	s16 clust_size;
	// Deposit units when freshly generated (plan: coal 5000, iron 3000,
	// gold 800, uranium 500, default 1000).
	u32 initial_amount;
	// Draw weights of the four purity grades (impure/normal/rich/pure),
	// tunable per resource.
	u8 purity_weights[4];
};

const OreDepositDef ORE_DEPOSITS[] = {
	{ "factuanti:ore_coal",      -200,   -5,  384, 12, 12, 5000, { 40, 35, 20,  5 } },
	{ "factuanti:ore_iron",      -300,  -10,  512, 10, 10, 3000, { 35, 40, 20,  5 } },
	{ "factuanti:ore_copper",    -300,  -20,  640,  8,  8, 1000, { 35, 40, 20,  5 } },
	{ "factuanti:ore_limestone", -150,  -30,  512, 16, 16, 1000, { 30, 40, 25,  5 } },
	{ "factuanti:ore_silica",    -200,  -40,  768,  6,  6, 1000, { 30, 40, 25,  5 } },
	{ "factuanti:ore_silver",    -500, -100, 1536,  5,  5, 1000, { 25, 35, 30, 10 } },
	{ "factuanti:ore_gold",      -800, -200, 3072,  4,  4,  800, { 20, 30, 35, 15 } },
	{ "factuanti:ore_uranium",   -1500, -500, 6144,  3,  3,  500, { 15, 30, 35, 20 } },
};

// Raw item base per ore node (the grade suffix is appended by
// oreNameToRawItemName). Matches the item names in
// factory_rust/src/content/items.rs.
struct OreRawItemMap {
	const char *ore_node;
	const char *raw_base;
};

const OreRawItemMap ORE_RAW_ITEMS[] = {
	{ "factuanti:ore_coal",      "factuanti:raw_coal" },
	{ "factuanti:ore_iron",      "factuanti:raw_iron_ore" },
	{ "factuanti:ore_copper",    "factuanti:raw_copper_ore" },
	{ "factuanti:ore_limestone", "factuanti:raw_limestone" },
	{ "factuanti:ore_silica",    "factuanti:raw_silica" },
	{ "factuanti:ore_silver",    "factuanti:raw_silver_ore" },
	{ "factuanti:ore_gold",      "factuanti:raw_gold_ore" },
	{ "factuanti:ore_uranium",   "factuanti:raw_uranium_ore" },
};

const OreDepositDef *findOreDef(const std::string &ore_name)
{
	for (const auto &def : ORE_DEPOSITS) {
		if (ore_name == def.node_name)
			return &def;
	}
	return nullptr;
}

// splitmix64-style finalizer: spreads the low bits of the accumulated hash.
u64 mixFinalize(u64 h)
{
	h ^= h >> 33;
	h *= 0xFF51AFD7ED558CCDULL;
	h ^= h >> 33;
	return h;
}

} // namespace

bool isOreNodeName(const std::string &name)
{
	static const char PREFIX[] = "factuanti:ore_";
	return name.size() > sizeof(PREFIX) - 1 &&
			str_starts_with(name, PREFIX);
}

u8 computeOrePurity(u64 seed, v3s16 pos, const std::string &ore_name)
{
	const OreDepositDef *def = findOreDef(ore_name);
	if (!def)
		return 50;

	// Deterministic draw from (seed, position, ore type) — the same world
	// always produces the same deposit grades.
	u64 h = seed;
	h = (h ^ (u64)(u32)pos.X) * 0x9E3779B97F4A7C15ULL;
	h = (h ^ (u64)(u32)pos.Y) * 0xBF58476D1CE4E5B9ULL;
	h = (h ^ (u64)(u32)pos.Z) * 0x94D049BB133111EBULL;
	h = (h ^ (u64)(def - ORE_DEPOSITS)) * 0xD6E8FEB86659FD93ULL;
	h = mixFinalize(h);

	u32 total = 0;
	for (u8 weight : def->purity_weights)
		total += weight;

	u32 roll = (u32)(h % total);
	u32 accumulated = 0;
	for (int grade = 0; grade < 4; grade++) {
		accumulated += def->purity_weights[grade];
		if (roll < accumulated)
			return (u8)(25 * (grade + 1));
	}
	return 50; // unreachable: weights always sum to more than zero
}

void ensureOreMetadata(ServerMap &map, v3s16 pos, const std::string &ore_name,
		const IItemDefManager *itemdef)
{
	const OreDepositDef *def = findOreDef(ore_name);
	if (!def)
		return;

	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta) {
		meta = new NodeMetadata(itemdef);
		map.setNodeMetadata(pos, meta);
	}
	if (meta->contains("ore_type"))
		return;

	const u8 purity = computeOrePurity(map.getSeed(), pos, ore_name);
	meta->setString("ore_type", ore_name);
	metaSetInt(*meta, "ore_purity", purity);
	metaSetInt(*meta, "ore_max", (s32)def->initial_amount);
	metaSetInt(*meta, "ore_remaining", (s32)def->initial_amount);
}

std::string oreNameToRawItemName(const std::string &ore_node_name, u8 purity)
{
	const char *grade;
	if (purity >= 100)
		grade = "pure";
	else if (purity >= 75)
		grade = "rich";
	else if (purity >= 50)
		grade = "normal";
	else
		grade = "impure";

	for (const auto &entry : ORE_RAW_ITEMS) {
		if (ore_node_name == entry.ore_node)
			return std::string(entry.raw_base) + "_" + grade;
	}
	return std::string();
}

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

	u32 count = 0;
	for (const auto &def : ORE_DEPOSITS) {
		const content_t ore_id = nodedef->getId(def.node_name);
		if (ore_id == CONTENT_IGNORE) {
			warningstream << "Factuanti: ore node '" << def.node_name
					<< "' not found, skipping" << std::endl;
			continue;
		}

		// Same sequence as the Lua register_ore API: create, configure,
		// hand ownership to the manager, then queue the node name
		// resolution (c_ore/c_wherein are resolved by the NodeDefManager
		// once registration is complete).
		Ore *ore = oremgr->create(ORE_SCATTER);
		ore->name = def.node_name;
		ore->clust_scarcity = def.clust_scarcity;
		ore->clust_num_ores = def.clust_num_ores;
		ore->clust_size = def.clust_size;
		ore->y_min = def.y_min;
		ore->y_max = def.y_max;
		ore->flags = 0; // uniform scattering, no noise threshold
		ore->nthresh = 0.0f;

		if (oremgr->add(ore) == OBJDEF_INVALID_HANDLE) {
			errorstream << "Factuanti: failed to add ore '" << def.node_name
					<< "' to the ore manager" << std::endl;
			delete ore;
			continue;
		}

		ore->m_nodenames.push_back(def.node_name);
		ore->m_nodenames.push_back("factuanti:stone");
		ore->m_nnlistsizes.push_back(1);
		nodedef->pendNodeResolve(ore);

		infostream << "Factuanti: registered ore '" << def.node_name
				<< "' (y: " << def.y_min << " to " << def.y_max
				<< ", scarcity: " << def.clust_scarcity << ")" << std::endl;
		count++;
	}

	infostream << "Factuanti: registered " << count << " ore deposits"
			<< std::endl;
	return count;
}

} // namespace factuanti