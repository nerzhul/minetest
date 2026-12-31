#pragma once

// Formspecs factory (phase 5) — génération, soumission, synchronisation
// des inventoires, rafraîchissement des formspecs ouverts.
//
// Mécanisme Luanti standard (aucun Lua requis) :
// - Clic droit (INTERACT_USE) sur un node à formspec → le serveur génère
//   le formspec via la FFI Rust et l'envoie avec SendShowFormspecMessage
//   (TOCLIENT_SHOW_FORMSPEC, formname "factuanti <x> <y> <z>").
// - Drag & drop joueur↔machine : les listes du formspec utilisent la
//   source `nodemeta:<pos>` — le moteur applique NATIVEMENT les
//   changements à la node metadata serveur (TOSERVER_INVENTORY_ACTION),
//   sans hook ni champ de formspec.
// - Textlist/boutons : TOSERVER_INVENTORY_FIELDS avec notre formname →
//   handleFormspecSubmit (sync inventoires metadata→Rust + recette).
// - Rafraîchissement périodique : refreshOpenFormspecs (Server, ~10 Hz)
//   renvoie le formspec uniquement si son contenu a changé.

#include "factory_bridge.h"
#include "irr_v3d.h"
#include "util/string.h" // StringMap

#include <functional>
#include <string>

class ServerEnvironment;
class Map;
class NodeDefManager;
class IItemDefManager;

namespace factuanti {

/// Formname du formspec d'un node : "factuanti <x> <y> <z>".
std::string buildFormspecFormname(v3s16 pos);

/// Parse un formname "factuanti <x> <y> <z>" → true si valide.
bool parseFormspecFormname(const std::string &formname, v3s16 *pos);

// === F02 step 3: read-only session forms ====================================
// The session namespace "factuanti session <kind> <nonce>" is disjoint from the
// node namespace "factuanti <x> <y> <z>": neither parser accepts the other.

/// The form name of a read-only session view: "factuanti session <kind> <nonce>".
std::string buildSessionFormname(const std::string &kind, uint64_t nonce);

/// Parse a session form name → the kind + nonce, or false when the name is not
/// a session form (a node name never parses here, and vice versa).
bool parseSessionFormname(const std::string &formname,
		std::string *kind, uint64_t *nonce);

/// Register/refresh a live read-only session (the nonce is stable across
/// refreshes; the record binds the peer, the kind and the last-shown name).
void trackSessionForm(FactoryBridge *bridge, uint16_t peer_id,
		const std::string &kind, uint64_t nonce, const std::string &last_shown);

/// Prune a session (a valid `quit`, or a disconnect).
void untrackSessionForm(FactoryBridge *bridge, uint16_t peer_id, uint64_t nonce);

/// Validate a session submit: the session must be live AND bound to the
/// submitting peer, the parsed kind and the last-shown name. Returns false for
/// a forged nonce, a wrong kind, another peer's session or a stale name (the
/// caller does nothing). A valid session is READ-ONLY — the caller rejects
/// every mutating field and honours only a valid `quit` (which untracks).
bool validateSessionSubmit(FactoryBridge *bridge, uint16_t peer_id,
		const std::string &formname, const std::string &kind, uint64_t nonce);

/// Génère le formspec du node en `pos` (string vide = pas de formspec).
/// Lit le nom du node depuis la map, interroge la FFI Rust.
std::string getFormspecForNode(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos, const std::string &player);

/// F02 step 6: serialize the submitted fields into "key=value\n" lines.
/// Increment 1f (inventory-rust-authority amendment A1): no native→sim sync
/// anymore — player container actions are routed through the Rust authority
/// at the packet handler, so the sim store is already current here. The
/// Server routes the accepted submit through the canonical drained batch
/// (OP_KIND_FORMSPEC_SUBMIT); this function no longer applies the fields
/// directly (the legacy submit FFI is gone from this path). Returns the
/// serialized fields (empty when the submit cannot be serialized).
std::string handleFormspecSubmit(FactoryBridge *bridge, ServerEnvironment *env,
		v3s16 pos, const StringMap &fields, const std::string &player);

/// Writes (or refreshes) the node meta `formspec` string — the stock
/// right-click formspec mechanism (the vanilla chest pattern): the client
/// opens the meta string on right-click (sneak bypasses). The form is built
/// with the machine owner as the viewer (unowned machines get the ownerless
/// operable view; a non-owner submit stays refused by the Rust access gate
/// in the batch). Gated on the registry has_formspec flag; the write is
/// change-only (an unchanged form never dirties the meta). Empty handle/map
/// or a non-formspec node: silent no-op.
void refreshNodeFormspecMeta(FactoryHandle *handle, Map &map, v3s16 pos,
		const NodeDefManager *nodedef, const IItemDefManager *itemdef);

/// Suivi des formspecs ouverts (pour le rafraîchissement).
/// F02 step 1: stamp the fixed v1 formspec version tag. An existing leading
/// `formspec_version[...]` tag is replaced with `formspec_version[1]`;
/// otherwise the tag is prepended. The rest of the layout stays
/// byte-identical (`box[]` and the current elements are valid in v1).
std::string stampFormspecVersion(const std::string &formspec);

void trackFormspec(FactoryBridge *bridge, uint16_t peer_id, v3s16 pos,
		const std::string &formspec);
void untrackFormspec(FactoryBridge *bridge, uint16_t peer_id, v3s16 pos);

/// Rafraîchit les formspecs ouverts (appelé périodiquement par le
/// Server) : sync inventoires, régénération, renvoi via `resend` si le
/// contenu a changé. `resend` retourne false → entrée purge (joueur
/// parti). Les entrées dont le node n'a plus de formspec sont purgées.
void refreshOpenFormspecs(FactoryBridge *bridge, ServerEnvironment *env,
		const std::function<bool(uint16_t peer_id,
				const std::string &formname,
				const std::string &formspec)> &resend);

} // namespace factuanti