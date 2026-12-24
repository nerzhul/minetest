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
// - Rafraîchissement périodique : refreshOpenFormspecs (Server, ~2 Hz)
//   renvoie le formspec uniquement si son contenu a changé.

#include "factory_bridge.h"
#include "irr_v3d.h"
#include "util/string.h" // StringMap

#include <functional>
#include <string>

class ServerEnvironment;

namespace factuanti {

/// Formname du formspec d'un node : "factuanti <x> <y> <z>".
std::string buildFormspecFormname(v3s16 pos);

/// Parse un formname "factuanti <x> <y> <z>" → true si valide.
bool parseFormspecFormname(const std::string &formname, v3s16 *pos);

/// Génère le formspec du node en `pos` (string vide = pas de formspec).
/// Lit le nom du node depuis la map, interroge la FFI Rust.
std::string getFormspecForNode(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos);

/// Synchronise les inventaires d'une machine depuis la node metadata
/// (listes "input"/"output") vers le core Rust. Retourne false si le node
/// n'est pas une machine (chest/fluides : la metadata est le seul
/// stockage, pas de sync nécessaire).
bool syncMachineInventories(FactoryBridge *bridge,
		ServerEnvironment *env, v3s16 pos);

/// Traite une soumission de formspec factory validée (formname déjà
/// vérifié anti-abuse par le moteur) : sync inventoires + application
/// des champs (sélection de recette).
bool handleFormspecSubmit(FactoryBridge *bridge, ServerEnvironment *env,
		v3s16 pos, const StringMap &fields);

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