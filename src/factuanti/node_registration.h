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

// Liquid type POD ABI. The values mirror the engine LiquidType enum order
// (LIQUID_NONE=0, LIQUID_FLOWING=1, LIQUID_SOURCE=2); the conversion stays
// explicit in node_registration.cpp (like the drawtype ABI). Keys the
// engine liquid simulation (servermap.cpp transformLiquidsLocal +
// reflowscan.cpp, run every `liquid_update` second).
enum LiquidTypePod : std::uint8_t {
	LTP_POD_NONE = 0,
	LTP_POD_FLOWING = 1,
	LTP_POD_SOURCE = 2,
};

struct TileDefPod {
	const char *texture;          // null ou "" = pas de texture
	uint16_t animation_frames;    // 1 = pas d'animation
	float animation_length;       // secondes par frame
};

// Sound playback spec (sounds wave) — miroit du SoundSpec engine
// (src/sound_spec.h) : name = basename du media sans extension (null/"" =
// non défini — le défaut engine s'applique), gain/pitch scalent la lecture.
// Le bridge C++ copie la name pendant le callback et sérialise
// name/gain/pitch/fade vers le client avec les defs node/item. Miroir
// #[repr(C)] de factory_rust/src/types.rs SoundSpecPod — 16 octets.
struct SoundSpecPod {
	const char *name;
	float gain;
	float pitch;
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
	// Water wave: the engine liquid simulation fields (mirror of the Rust
	// NodeDefPod tail — same order, locked by the static_asserts in
	// src/test/test_factuanti.cpp). liquid_type keys the spread/decay tick;
	// the alternatives are resolved to content ids by
	// NodeDefManager::resolveCrossrefs() after registration (Server::init
	// runs it right after the registration).
	// Special tiles for flowing liquids: [top, side] — the liquid mesh
	// consumes CF_SPECIAL_COUNT slots 0-1 (the top face is drawn without
	// backface culling so the water surface is visible from below: the
	// underwater view). Null/empty = unset; only flowing liquids use these.
	TileDefPod tiles_special[2];
	// Name of the flowing alternative (null/"" = unset).
	const char *liquid_alternative_flowing;
	// Name of the source alternative (null/"" = unset). The source<->flowing
	// pair must be wired both ways or the spread/renewal rules misbehave
	// (the renewal rule reads the FLOWING node's liquid_renewable flag).
	const char *liquid_alternative_source;
	// LiquidTypePod ABI (see above).
	LiquidTypePod liquid_type;
	// ContentFeatures.liquid_move_physics — swim physics inside the node
	// (client localplayer.cpp in_liquid). True for every liquid.
	bool liquid_move_physics;
	// ContentFeatures.liquid_viscosity (0 = engine default; Luanti water
	// uses 1 — near-instant propagation).
	std::uint8_t liquid_viscosity;
	// ContentFeatures.liquid_renewable — a new source is created between two
	// existing ones (infinite water).
	bool liquid_renewable;
	// ContentFeatures.liquid_range (0 = engine default LIQUID_LEVEL_MAX+1;
	// Luanti river water uses 2 so rivers never flood the banks).
	std::uint8_t liquid_range;
	// Underwater post-effect tint (ClientMap::renderPostFx: a full-screen
	// rectangle drawn while the camera is inside the node): packed ARGB8
	// (a<<24 | r<<16 | g<<8 | b); 0 = disabled. Luanti water:
	// {a=103, r=30, g=60, b=90} = 0x671E3C5A.
	std::uint32_t post_effect_color;
	// ContentFeatures.sunlight_propagates — sunlight descends through the
	// node (mapgen propagateSunlight). True for the liquids so the
	// underwater view is lit instead of black under the tint.
	bool sunlight_propagates;
	// Sounds wave : palette sonore du node (assignée par matériau côté Rust
	// — voir factory_rust/src/nodes.rs assign_sounds et
	// games/factuanti/SOUNDS.md). Nom null/"" = non défini (défaut
	// engine). Mappés sur ContentFeatures.sound_dig/sound_dug/
	// sound_footstep et sur l'ItemDefinition de l'item node
	// (sound_place/sound_place_failed).
	SoundSpecPod sound_dig;
	SoundSpecPod sound_dug;
	SoundSpecPod sound_footstep;
	SoundSpecPod sound_place;
	SoundSpecPod sound_place_failed;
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