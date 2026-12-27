#include "formspec_bridge.h"

#include "remoteplayer.h"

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

// === F02 step 3: read-only session form namespace ===========================
//
// A read-only feature view (tech tree, scanner, stats, logistics, weather) is
// shown under the form name "factuanti session <kind> <nonce>" with a
// server-generated nonce unique among live sessions. The session record binds
// the nonce to the owning peer, the kind and the last-shown name; every submit
// is validated against that binding and EVERY mutating field is rejected (the
// view is read-only) — only a valid `quit` untracks. Node names
// ("factuanti <x> <y> <z>") and session names cannot be swapped: the node
// parser rejects the "session" token (not an integer) and the session parser
// requires the literal "factuanti session " prefix.

std::string buildSessionFormname(const std::string &kind, uint64_t nonce)
{
	return "factuanti session " + kind + " " + std::to_string(nonce);
}

bool parseSessionFormname(const std::string &formname,
		std::string *kind, uint64_t *nonce)
{
	static const std::string PREFIX = "factuanti session ";
	if (formname.size() < PREFIX.size() ||
			formname.compare(0, PREFIX.size(), PREFIX) != 0)
		return false;

	std::istringstream is(formname.substr(PREFIX.size()));
	std::string k;
	unsigned long long n = 0;
	char extra = 0;
	if (!(is >> k >> n))
		return false;
	if (is >> extra) // extra tokens after kind + nonce
		return false;
	if (k.empty() || k.find(' ') != std::string::npos)
		return false;

	if (kind)
		*kind = k;
	if (nonce)
		*nonce = (uint64_t) n;
	return true;
}

void trackSessionForm(FactoryBridge *bridge, uint16_t peer_id,
		const std::string &kind, uint64_t nonce, const std::string &last_shown)
{
	if (!bridge)
		return;
	auto &entries = bridge->sessionForms();
	// Replace the existing entry (peer, nonce) if present — the nonce is
	// stable across refreshes.
	for (auto &e : entries) {
		if (e.peer_id == peer_id && e.nonce == nonce) {
			e.kind = kind;
			e.last_shown = last_shown;
			e.read_only = true;
			return;
		}
	}
	entries.push_back({peer_id, kind, nonce, last_shown, true});
}

void untrackSessionForm(FactoryBridge *bridge, uint16_t peer_id, uint64_t nonce)
{
	if (!bridge)
		return;
	auto &entries = bridge->sessionForms();
	for (size_t i = 0; i < entries.size(); i++) {
		if (entries[i].peer_id == peer_id && entries[i].nonce == nonce) {
			entries[i] = entries.back();
			entries.pop_back();
			return;
		}
	}
}

bool validateSessionSubmit(FactoryBridge *bridge, uint16_t peer_id,
		const std::string &formname, const std::string &kind, uint64_t nonce)
{
	if (!bridge)
		return false;
	// The session must be live AND bound to the submitting peer, the parsed
	// kind and the last-shown name. A forged nonce, a wrong kind, another
	// peer's session or a stale name all fail closed (the caller does nothing).
	auto &entries = bridge->sessionForms();
	for (const auto &e : entries) {
		if (e.nonce != nonce)
			continue;
		return e.peer_id == peer_id && e.kind == kind &&
				e.last_shown == formname && e.read_only;
	}
	return false;
}

std::string getFormspecForNode(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos, const std::string &player)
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

	// Access-aware (guidance plan §6-ter): the acting player gates what the
	// machine formspec shows (Private hides, Read is labels-only).
	return bridge->getNodeFormspecFor(pos, features.name, player);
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

std::string handleFormspecSubmit(FactoryBridge *bridge, ServerEnvironment *env,
		v3s16 pos, const StringMap &fields, const std::string &player)
{
	if (!bridge || !env)
		return std::string();

	// Sync d'abord : les drag & drop du joueur ont déjà été appliqués à la
	// node metadata par le moteur (TOSERVER_INVENTORY_ACTION, natif).
	syncMachineInventories(bridge, env, pos);

	// F02 step 6 : sérialise les champs en lignes "key=value\n" pour l'op
	// batch. Le Server route le submit accepté through le batch drainé
	// canonique (OP_KIND_FORMSPEC_SUBMIT) — la FFI de submit direct legacy
	// n'est plus appelée ici (supprimée au step 7). Un submit refusé
	// (clé inconnue / valeur malformée / recette incompatible) ne mute rien.
	std::string serialized;
	serialized.reserve(256);
	// Guidance plan §6-ter: the reserved actor line lets the Rust submit
	// parser enforce the machine access level for this player.
	if (!player.empty()) {
		serialized += "player=";
		serialized += player;
		serialized += '\n';
	}
	for (const auto &pair : fields) {
		serialized += pair.first;
		serialized += '=';
		serialized += pair.second;
		serialized += '\n';
	}
	return serialized;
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
		RemotePlayer *rp = env->getPlayer(e.peer_id);
		const std::string player = rp ? rp->getName() : std::string();
		std::string formspec =
				getFormspecForNode(bridge, env, e.pos, player);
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