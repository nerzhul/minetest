#include "formspec_bridge.h"

#include "gamedef.h"
#include "inventory.h"
#include "log.h"
#include "map.h"
#include "nodedef.h"
#include "nodemetadata.h"
#include "serverenvironment.h"
#include "servermap.h"
#include "util/string.h"

#include <sstream>

namespace factuanti {

std::string buildFormspecFormname(v3s16 pos)
{
	return "factuanti " + itos(pos.X) + " " + itos(pos.Y) + " " + itos(pos.Z);
}

bool parseFormspecFormname(const std::string &formname, v3s16 *pos)
{
	static const std::string PREFIX = "factuanti ";
	if (formname.size() < PREFIX.size() ||
			formname.compare(0, PREFIX.size(), PREFIX) != 0)
		return false;

	std::istringstream is(formname.substr(PREFIX.size()));
	int x = 0, y = 0, z = 0;
	char extra = 0;
	if (!(is >> x >> y >> z))
		return false;
	if (is >> extra) // données en trop après les 3 entiers
		return false;

	pos->X = x;
	pos->Y = y;
	pos->Z = z;
	return true;
}

std::string getFormspecForNode(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos)
{
	if (!bridge || !env || !bridge->isInitialized())
		return "";

	ServerMap &map = env->getServerMap();
	bool is_valid = false;
	MapNode node = map.getNode(pos, &is_valid);
	if (!is_valid)
		return ""; // bloc non chargé

	const NodeDefManager *ndef = env->getGameDef()->getNodeDefManager();
	const ContentFeatures &features = ndef->get(node);
	if (features.name.empty())
		return "";

	return bridge->getNodeFormspec(pos, features.name);
}

static void packInventoryList(InventoryList *list,
		const FactoryBridge &bridge, std::vector<SimItemStackPod> &out)
{
	out.clear();
	if (!list)
		return;
	const u32 size = list->getSize();
	out.resize(size);
	for (u32 i = 0; i < size; i++) {
		const ItemStack &stack = list->getItem(i);
		if (stack.empty()) {
			out[i].item_id = 0;
			out[i].count = 0;
		} else {
			out[i].item_id = bridge.itemNameToId(stack.name);
			out[i].count = stack.count;
		}
	}
}

bool syncMachineInventories(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos)
{
	if (!bridge || !env || !bridge->isInitialized())
		return false;

	ServerMap &map = env->getServerMap();
	// Le node existe (formspec ouvert / machine posée) — le bloc est chargé.
	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta)
		return false;

	Inventory *inv = meta->getInventory();
	if (!inv)
		return false;

	std::vector<SimItemStackPod> in_buf, out_buf;
	packInventoryList(inv->getList("input"), *bridge, in_buf);
	packInventoryList(inv->getList("output"), *bridge, out_buf);

	return bridge->syncMachineInventories(pos,
			in_buf.empty() ? nullptr : in_buf.data(), in_buf.size(),
			out_buf.empty() ? nullptr : out_buf.data(), out_buf.size());
}

bool handleFormspecSubmit(FactoryBridge *bridge, ServerEnvironment *env,
		v3s16 pos, const StringMap &fields)
{
	if (!bridge || !env)
		return false;

	// Sync d'abord : les drag & drop du joueur ont déjà été appliqués à la
	// node metadata par le moteur (TOSERVER_INVENTORY_ACTION, natif).
	syncMachineInventories(bridge, env, pos);

	// Sérialise les champs en lignes "key=value\n" pour la FFI Rust.
	std::string serialized;
	serialized.reserve(256);
	for (const auto &pair : fields) {
		serialized += pair.first;
		serialized += '=';
		serialized += pair.second;
		serialized += '\n';
	}

	return bridge->submitFormspecFields(pos, serialized);
}

void trackFormspec(FactoryBridge *bridge, uint16_t peer_id, v3s16 pos,
		const std::string &formspec)
{
	if (!bridge)
		return;
	auto &entries = bridge->openFormspecs();
	// Remplace l'entrée existante (pair, pos) si présente
	for (auto &e : entries) {
		if (e.peer_id == peer_id && e.pos == pos) {
			e.last_formspec = formspec;
			return;
		}
	}
	entries.push_back({peer_id, pos, formspec});
}

void untrackFormspec(FactoryBridge *bridge, uint16_t peer_id, v3s16 pos)
{
	if (!bridge)
		return;
	auto &entries = bridge->openFormspecs();
	for (size_t i = 0; i < entries.size(); i++) {
		if (entries[i].peer_id == peer_id && entries[i].pos == pos) {
			entries[i] = entries.back();
			entries.pop_back();
			return;
		}
	}
}

std::string stampFormspecVersion(const std::string &formspec)
{
	if (formspec.empty()) {
		return formspec;
	}
	// A leading version tag is replaced; otherwise the tag is prepended.
	static const std::string prefix = "formspec_version[";
	if (formspec.compare(0, prefix.size(), prefix) == 0) {
		const size_t close = formspec.find(']', prefix.size());
		if (close != std::string::npos) {
			return "formspec_version[1]" + formspec.substr(close + 1);
		}
	}
	return "formspec_version[1]" + formspec;
}

void refreshOpenFormspecs(FactoryBridge *bridge, ServerEnvironment *env,
		const std::function<bool(uint16_t, const std::string &,
				const std::string &)> &resend)
{
	if (!bridge || !env)
		return;

	auto &entries = bridge->openFormspecs();
	for (size_t i = 0; i < entries.size(); ) {
		FactoryBridge::OpenFormspec &e = entries[i];

		// Sync metadata → Rust (le joueur a pu déplacer des items depuis
		// la dernière soumission), puis régénération du formspec.
		syncMachineInventories(bridge, env, e.pos);
		std::string formspec = getFormspecForNode(bridge, env, e.pos);
		// F02 step 1: every emitted Factuanti form carries the fixed v1
		// tag (stamped here and at the interact send site).
		formspec = stampFormspecVersion(formspec);

		bool prune = false;
		if (formspec.empty()) {
			// Node retiré (ou sans formspec) : purge
			prune = true;
		} else if (formspec != e.last_formspec) {
			const std::string formname = buildFormspecFormname(e.pos);
			if (!resend(e.peer_id, formname, formspec)) {
				prune = true; // joueur parti
			} else {
				e.last_formspec = formspec;
			}
		}

		if (prune) {
			entries[i] = entries.back();
			entries.pop_back();
			// Pas d'++i : l'élément permuté en position i sera traité.
		} else {
			++i;
		}
	}
}

} // namespace factuanti