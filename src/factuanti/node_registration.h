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
};

struct ItemDefPod {
	const char *name;             // requis, ex: "factuanti:iron_plate"
	const char *description;
	const char *inventory_image;
	uint32_t stack_max;
	uint8_t item_type;            // 0 = craft, 1 = outil, 2 = module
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