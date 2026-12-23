#pragma once

// Création/mise à jour de la NodeMetadata des nodes factory (machines,
// belts, chests) posés dans la map : description + listes d'inventaire
// "input"/"output".
//
// La metadata est la vue joueur des inventaires de machine (formspecs en
// phase 5) ; la source de vérité de la simulation reste le core Rust.

#include "irr_v3d.h"

#include <string>

class Map;
class IItemDefManager;

namespace factuanti {

/// Crée (ou complète) la metadata du node factory posé en `pos`.
/// `nodename` : nom du node (ex. "factuanti:furnace_mk1") — sert à
/// retrouver les infos enregistrées depuis Rust (description, tailles
/// d'inventaire...).
/// Retourne false si le node n'a pas d'infos Factuanti enregistrées.
bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		IItemDefManager *itemdef);

} // namespace factuanti