#pragma once

// Registration de nodes/items depuis le core Rust vers les definition
// managers C++ (NodeDefManager / IWritableItemDefManager).
//
// Les structs POD ci-dessous miroitent factory_rust/src/types.rs
// (#[repr(C)]). L'ordre et le type des champs DOIVENT rester synchronisés
// avec le côté Rust — voir les static_assert de taille dans
// src/test/test_factuanti.cpp.

#include "nodedef.h"
#include "itemdef.h"

#include <cstdint>
#include <string>
#include <unordered_map>

extern "C" {

// ABI POD du drawtype. Les valeurs sont l'ABI interne du bridge :
// elles ne correspondent PAS à l'ordre de l'enum NodeDrawType C++ réel
// (la conversion est faite dans node_registration.cpp).
enum NodeDrawTypePod : std::int32_t {
	NDT_POD_AIRLIKE = 0,
	NDT_POD_LIQUID = 1,
	NDT_POD_FLOWINGLIQUID = 2,
	NDT_POD_GLASSLIKE = 3,
	NDT_POD_GLASSLIKE_FRAMED = 4,
	NDT_POD_ALLFACES = 5,
	NDT_POD_ALLFACES_OPTIONAL = 6,
	NDT_POD_TORCHLIKE = 7,
	NDT_POD_SIGNLIKE = 8,
	NDT_POD_PLANTLIKE = 9,
	NDT_POD_FENCELIKE = 10,
	NDT_POD_RAILLIKE = 11,
	NDT_POD_NODEBOX = 12,
	NDT_POD_NORMAL = 13,
	NDT_POD_FIRELIKE = 14,
	NDT_POD_MESH = 15,
	NDT_POD_PLANTLIKE_ROOTED = 16,
};

struct TileDefPod {
	const char *texture;          // null ou "" = pas de texture
	uint16_t animation_frames;    // 1 = pas d'animation
	float animation_length;       // secondes par frame
};

struct NodeDefPod {
	const char *name;             // requis, ex: "factuanti:miner_mk1"
	const char *description;
	NodeDrawTypePod drawtype;
	TileDefPod tiles[6];          // +Y, -Y, +X, -X, +Z, -Z
	bool is_ground_content;
	bool walkable;
	bool light_propagates;
	uint8_t light_source;
	int16_t group_cracky;
	int16_t group_crumbly;
	int16_t group_factory_machine;
	int16_t group_factory_belt;
	int16_t group_factory_power;
	int16_t group_factory_fluid; // phase 4b : nodes de fluides
	int16_t group_factory_logistics; // phase 5b : trieurs/groupeurs/répartiteurs
	bool has_inventory;
	uint32_t inventory_input_size;
	uint32_t inventory_output_size;
	bool has_formspec;
	// Phase 6 : item rendu au minage — -1 = le node lui-même (item du
	// node), 0 = rien, >0 = item_id du registre de simulation.
	int16_t drop_item_id;
	// Forest & tools wave : groupe dig_immediate du node. 2 = creusable à
	// la main (0.5 s, défaut ContentFeatures) ; 0 = PAS creusable à la main
	// (gisement de minerai : un outil — pickaxe — est requis, le check
	// engine getDigParams tombe sur les group caps de l'outil tenu).
	int16_t dig_immediate;
	// Drop de chance (2e drop) tiré à chaque minage (tronc/feuilles →
	// sarcelle) : item_id du registre de simulation ; -1 ou 0 = aucun.
	int16_t drop_chance_item_id;
	// Pourcentage (0-100) de drop_chance_item_id.
	uint8_t drop_chance_percent;
	// ContentFeatures.diggable — false on the liquids (water is not
	// diggable, base-Luanti semantics).
	bool diggable;
};

struct ItemDefPod {
	const char *name;             // requis, ex: "factuanti:iron_plate"
	const char *description;
	const char *inventory_image;
	uint32_t stack_max;
	uint8_t item_type;            // 0 = craft, 1 = outil, 2 = module
	// Forest & tools wave : capabilities de l'outil (pickaxes).
	// 0 = pas un outil. Leveldiff engine = maxlevel - level du node
	// (0 pour les nodes Factuanti) ; leveldiff > 1 divise le temps de
	// creusage.
	uint8_t tool_maxlevel;
	// Durabilité : excavations avant rupture (usure = 65536 /
	// (uses * 3^leveldiff), formule engine) ; 0 = infinie.
	uint16_t tool_uses;
	// full_punch_interval (secondes).
	float tool_punch_interval;
	// Temps de creusage (secondes) par rating de groupe du node — index =
	// rating (0..=4). Appliqué AUX DEUX group caps "cracky" (minerais,
	// rating 3) et "dig_immediate" (terrain, rating 2).
	float tool_dig_times[5];
};

typedef void (*NodeRegisterCallback)(const NodeDefPod *def);
typedef void (*ItemRegisterCallback)(const ItemDefPod *def);

uint32_t factory_register_nodes(NodeRegisterCallback callback);
uint32_t factory_register_items(ItemRegisterCallback callback);

} // extern "C"

namespace factuanti {

/// Infos Factuanti d'un node (description + inventoires), enregistrées
/// pendant la registration Rust et interrogées par machine_inventory.cpp.
struct NodeFactuantiInfo {
	std::string description;
	bool has_inventory = false;
	uint32_t inventory_input_size = 0;
	uint32_t inventory_output_size = 0;
	bool has_formspec = false;
	// Phase 6 : minage — -1 = le node lui-même, 0 = rien, >0 = item_id.
	int16_t drop_item_id = -1;
	// Forest & tools wave : drop de chance (tronc/feuilles → sarcelle).
	// -1 ou 0 = aucun ; percent = 0-100.
	int16_t drop_chance_item_id = -1;
	uint8_t drop_chance_percent = 0;
};

/// Infos Factuanti d'un node par son nom (nullptr si inconnu).
const NodeFactuantiInfo *getNodeFactuantiInfo(const std::string &name);

/// Enregistre tous les nodes définis en Rust dans le NodeDefManager.
/// Chaque node est aussi enregistré comme item de type ITEM_NODE (comme
/// core.register_node en Lua) — nécessaire pour que les nodes soient
/// placables en inventaire et que NodeDefManager::updateAliases() les
/// conserve. Retourne le nombre de nodes enregistrés.
u32 registerNodesFromRust(NodeDefManager *nodedef,
		IWritableItemDefManager *itemdef);

/// Enregistre tous les items définis en Rust dans le ItemDefManager.
/// Retourne le nombre d'items enregistrés.
u32 registerItemsFromRust(IWritableItemDefManager *itemdef);

/// Enregistre les aliases "mapgen_*" consommés par le mapgen Luanti
/// (mapgen_stone, mapgen_water_source, ...). Doit être appelé avant
/// NodeDefManager::updateAliases(). Phase 6 : migrera vers le contenu Rust.
u32 registerContentAliases(IWritableItemDefManager *itemdef);

} // namespace factuanti