#include "node_registration.h"

#include "nodedef.h"
#include "itemdef.h"
#include "log.h"
#include "tileanimation.h"

#include <algorithm>
#include <cstring>

namespace factuanti {

// --- Conversion drawtype POD → enum C++ réel -------------------------------
//
// L'enum POD (ABI du bridge) n'a pas le même ordre que NodeDrawType :
// la correspondance est explicite.

static NodeDrawType convertDrawType(NodeDrawTypePod pod)
{
	switch (pod) {
	case NDT_POD_AIRLIKE:           return NDT_AIRLIKE;
	case NDT_POD_LIQUID:            return NDT_LIQUID;
	case NDT_POD_FLOWINGLIQUID:     return NDT_FLOWINGLIQUID;
	case NDT_POD_GLASSLIKE:         return NDT_GLASSLIKE;
	case NDT_POD_GLASSLIKE_FRAMED:  return NDT_GLASSLIKE_FRAMED;
	case NDT_POD_ALLFACES:          return NDT_ALLFACES;
	case NDT_POD_ALLFACES_OPTIONAL: return NDT_ALLFACES_OPTIONAL;
	case NDT_POD_TORCHLIKE:         return NDT_TORCHLIKE;
	case NDT_POD_SIGNLIKE:          return NDT_SIGNLIKE;
	case NDT_POD_PLANTLIKE:         return NDT_PLANTLIKE;
	case NDT_POD_FENCELIKE:         return NDT_FENCELIKE;
	case NDT_POD_RAILLIKE:          return NDT_RAILLIKE;
	case NDT_POD_NODEBOX:           return NDT_NODEBOX;
	case NDT_POD_NORMAL:            return NDT_NORMAL;
	case NDT_POD_FIRELIKE:          return NDT_FIRELIKE;
	case NDT_POD_MESH:              return NDT_MESH;
	case NDT_POD_PLANTLIKE_ROOTED:  return NDT_PLANTLIKE_ROOTED;
	default:                        return NDT_NORMAL;
	}
}

// --- Conversion of the liquid type POD to the C++ engine enum ---------------

static LiquidType convertLiquidType(LiquidTypePod pod)
{
	switch (pod) {
	case LTP_POD_NONE:    return LIQUID_NONE;
	case LTP_POD_FLOWING: return LIQUID_FLOWING;
	case LTP_POD_SOURCE:  return LIQUID_SOURCE;
	default:              return LIQUID_NONE;
	}
}

// --- Conversion TileDefPod → TileDef ----------------------------------------

static void convertTileDef(const TileDefPod &pod, TileDef &out)
{
	if (pod.texture && pod.texture[0] != '\0')
		out.name = pod.texture;

	if (pod.animation_frames > 1) {
		out.animation.type = TileAnimationType::TAT_VERTICAL_FRAMES;
		out.animation.vertical_frames.aspect_w = 1;
		out.animation.vertical_frames.aspect_h = pod.animation_frames;
		out.animation.vertical_frames.length = pod.animation_length;
	}
}

// --- Conversion SoundSpecPod → SoundSpec engine ----------------------------
//
// Nom null/"" = non défini : on retourne un SoundSpec vide et l'appelant
// conserve le défaut ContentFeatures (sound_dig = "__group" →
// default_dig_<groupe>, les autres sont vides). Pitch 0 (invalide pour
// OpenAL) retombe sur 1.0.

static SoundSpec convertSoundSpec(const SoundSpecPod &pod)
{
	if (!pod.name || pod.name[0] == '\0')
		return SoundSpec();
	return SoundSpec(pod.name, pod.gain, false, 0.0f,
			pod.pitch > 0.0f ? pod.pitch : 1.0f, 0.0f);
}

// --- Callbacks appelés par le Rust pour chaque définition --------------------

static NodeDefManager *g_nodedef_target = nullptr;
static IWritableItemDefManager *g_nodeitem_target = nullptr;
static u32 g_nodes_registered = 0;

// Infos Factuanti par nom de node (description, inventoires...) —
// interrogées par machine_inventory.cpp à la pose des nodes.
static std::unordered_map<std::string, NodeFactuantiInfo> g_node_info;

const NodeFactuantiInfo *getNodeFactuantiInfo(const std::string &name)
{
	auto it = g_node_info.find(name);
	if (it == g_node_info.end())
		return nullptr;
	return &it->second;
}

extern "C" void nodeRegisterCallback(const NodeDefPod *pod)
{
	if (!g_nodedef_target || !pod || !pod->name) {
		errorstream << "Factuanti: invalid node pod received" << std::endl;
		return;
	}

	ContentFeatures f;
	f.name = pod->name;

	// NOTE: ContentFeatures n'a pas de champ description — la description
	// des nodes est portée par la NodeMetadata (créée à la pose du node,
	// voir machine_inventory.cpp en phase 2).

	f.drawtype = convertDrawType(pod->drawtype);

	for (int i = 0; i < 6; i++)
		convertTileDef(pod->tiles[i], f.tiledef[i]);
	// Water wave: the flowing-liquid special tiles ([top, side] — the
	// liquid mesh consumes CF_SPECIAL_COUNT slots 0-1; the top face is
	// forced below so the water surface is visible from below).
	for (int i = 0; i < 2; i++)
		convertTileDef(pod->tiles_special[i], f.tiledef_special[i]);

	f.is_ground_content = pod->is_ground_content;
	f.walkable = pod->walkable;
	f.light_propagates = pod->light_propagates;
	f.light_source = pod->light_source;

	// Forest & tools wave: the bare-hand dig gate. The ContentFeatures
	// constructor defaults every node to dig_immediate = 2 (hand-diggable);
	// the ore deposits carry 0 from Rust — getDigParams then falls through
	// to the wielded tool's group caps, so a pickaxe is required to mine
	// them (the engine "not diggable with tool" check).
	f.groups["dig_immediate"] = pod->dig_immediate;
	// The liquids carry diggable = false: the native "not diggable at all"
	// switch (base-Luanti semantics — water is not diggable, hand nor tool;
	// digging a liquid source used to hang the stock client).
	f.diggable = pod->diggable;

	// Water wave: the engine liquid simulation. liquid_type keys the
	// spread/decay tick (servermap.cpp transformLiquidsLocal +
	// reflowscan.cpp, every `liquid_update` second); the alternatives are
	// resolved to content ids by NodeDefManager::resolveCrossrefs(), which
	// Server::init runs right after the registration.
	f.liquid_type = convertLiquidType(pod->liquid_type);
	f.liquid_move_physics = pod->liquid_move_physics;
	if (pod->liquid_alternative_flowing && pod->liquid_alternative_flowing[0])
		f.liquid_alternative_flowing = pod->liquid_alternative_flowing;
	if (pod->liquid_alternative_source && pod->liquid_alternative_source[0])
		f.liquid_alternative_source = pod->liquid_alternative_source;
	f.liquid_viscosity = pod->liquid_viscosity;
	f.liquid_renewable = pod->liquid_renewable;
	// 0 = "engine default": LIQUID_LEVEL_MAX+1 (the ContentFeatures ctor).
	f.liquid_range = pod->liquid_range ? pod->liquid_range : LIQUID_LEVEL_MAX + 1;
	// The underwater tint (ClientMap::renderPostFx): 0 keeps the node
	// untinted (every non-liquid node).
	if (pod->post_effect_color != 0)
		f.post_effect_color = video::SColor(pod->post_effect_color);
	f.sunlight_propagates = pod->sunlight_propagates;

	// Sounds wave : palette sonore du node (games/factuanti/sounds/).
	// sound_dig garde le défaut ContentFeatures ("__group" →
	// default_dig_<groupe>) quand le pod ne fournit pas de nom.
	SoundSpec snd_dig = convertSoundSpec(pod->sound_dig);
	if (snd_dig.exists())
		f.sound_dig = snd_dig;
	f.sound_dug = convertSoundSpec(pod->sound_dug);
	f.sound_footstep = convertSoundSpec(pod->sound_footstep);

	// Liquids carry light (paramtype = "light", the minetest_game
	// convention): the liquid mesh borrows the light of the node above when
	// the liquid holds none (content_mapblock.cpp getLiquidNeighborhood),
	// which lights the surface but leaves the submerged column black —
	// holding light + propagating sunlight (pod) lets the sun reach the
	// underwater view instead.
	//
	// pointable = false lets the mining ray pass through water (without it
	// the ray hits the water node first and the dig is refused — "cannot
	// dig underwater"); buildable_to = true lets blocks be placed INTO the
	// water (underwater tunnels, building on the surface). Both are the
	// universal liquid convention (minetest_game registers every liquid
	// with pointable=false + buildable_to=true + diggable=false).
	if (f.liquid_type != LIQUID_NONE) {
		f.param_type = CPT_LIGHT;
		f.pointable = PointabilityType::POINTABLE_NOT;
		f.buildable_to = true;
	}

	// Flowing liquids carry their level in param2 (the engine convention:
	// paramtype2 = "flowingliquid"), and their top special tile is drawn
	// without backface culling so the water surface is visible from below
	// (the underwater view — base-game flowingliquid convention).
	if (f.liquid_type == LIQUID_FLOWING) {
		f.param_type_2 = CPT2_FLOWINGLIQUID;
		f.tiledef_special[0].backface_culling = false;
	}

	// Groupes
	if (pod->group_cracky != 0)
		f.groups["cracky"] = pod->group_cracky;
	if (pod->group_crumbly != 0)
		f.groups["crumbly"] = pod->group_crumbly;
	if (pod->group_factory_machine != 0)
		f.groups["factory_machine"] = pod->group_factory_machine;
	if (pod->group_factory_belt != 0)
		f.groups["factory_belt"] = pod->group_factory_belt;
	if (pod->group_factory_power != 0)
		f.groups["factory_power"] = pod->group_factory_power;
	if (pod->group_factory_fluid != 0)
		f.groups["factory_fluid"] = pod->group_factory_fluid;
	if (pod->group_factory_logistics != 0)
		f.groups["factory_logistics"] = pod->group_factory_logistics;

	// Param2 : pour les belts, la direction est stockée dans param2
	// (nécessaire pour la phase 3).
	if (pod->group_factory_belt != 0)
		f.param_type_2 = CPT2_FACEDIR;

	// Les nodes nodebox par défaut (NODEBOX_REGULAR) dessinent un cube
	// plein ; on leur donne une dalle plate pour que les belts soient
	// visibles comme des convoyeurs (phase 1-3 : placeholder).
	if (f.drawtype == NDT_NODEBOX && f.node_box.type == NODEBOX_REGULAR) {
		f.node_box.type = NODEBOX_FIXED;
		aabb3f box{{0.0f, 0.0f, 0.0f}};
		box.MinEdge = v3f(0.0f, 0.0f, 0.0f);
		box.MaxEdge = v3f(16.0f, 3.0f, 16.0f);
		f.node_box.fixed.push_back(box);
	}

	content_t id = g_nodedef_target->set(f.name, std::move(f));
	if (id == CONTENT_IGNORE) {
		errorstream << "Factuanti: failed to register node '"
				<< pod->name << "'" << std::endl;
	} else {
		g_nodes_registered++;
		infostream << "Factuanti: registered node '" << pod->name
				<< "' (id=" << id << ")" << std::endl;

		// Mémoriser les infos Factuanti du node (pour la metadata à la
		// pose + le skip des items node-backed).
		// NOTE : clé = pod->name — f.name est MOVED-FR (std::move(f)
		// dans set()) et vaudrait "" ici.
		NodeFactuantiInfo &info = g_node_info[pod->name];
		info.description = pod->description ? pod->description : "";
		info.has_inventory = pod->has_inventory;
		info.inventory_input_size = pod->inventory_input_size;
		info.inventory_output_size = pod->inventory_output_size;
		info.has_formspec = pod->has_formspec;
		info.drop_item_id = pod->drop_item_id;
		info.drop_chance_item_id = pod->drop_chance_item_id;
		info.drop_chance_percent = pod->drop_chance_percent;

		// Chaque node est aussi un item (comme core.register_node en Lua) :
		// type ITEM_NODE, sans inventory_image (le client rend le node
		// lui-même en aperçu 3D), avec prédiction de placement côté client.
		if (g_nodeitem_target) {
			ItemDefinition itemdef;
			itemdef.type = ITEM_NODE;
			itemdef.name = pod->name;
			if (pod->description)
				itemdef.description = pod->description;
			itemdef.stack_max = 99;
			itemdef.node_placement_prediction = pod->name;
			// Sounds wave : le son de placement est lu sur l'ItemDefinition
			// de l'item TENU (game.cpp selected_def.sound_place) — c'est
			// l'item node, donc on le porte ici. Sérialisé vers le client
			// par ItemDefinition::serialize (sound_place/sound_place_failed).
			SoundSpec snd_place = convertSoundSpec(pod->sound_place);
			if (snd_place.exists())
				itemdef.sound_place = snd_place;
			SoundSpec snd_place_failed =
					convertSoundSpec(pod->sound_place_failed);
			if (snd_place_failed.exists())
				itemdef.sound_place_failed = snd_place_failed;
			g_nodeitem_target->registerItem(itemdef);
		}
	}
}

u32 registerNodesFromRust(NodeDefManager *nodedef,
		IWritableItemDefManager *itemdef)
{
	if (!nodedef)
		return 0;

	g_nodedef_target = nodedef;
	g_nodeitem_target = itemdef;
	g_nodes_registered = 0;

	u32 count = factory_register_nodes(nodeRegisterCallback);

	infostream << "Factuanti: " << g_nodes_registered << "/" << count
			<< " nodes registered from Rust" << std::endl;

	g_nodedef_target = nullptr;
	g_nodeitem_target = nullptr;
	return g_nodes_registered;
}

// --- Items -------------------------------------------------------------------

static IWritableItemDefManager *g_itemdef_target = nullptr;
static u32 g_items_registered = 0;

extern "C" void itemRegisterCallback(const ItemDefPod *pod)
{
	if (!g_itemdef_target || !pod || !pod->name) {
		errorstream << "Factuanti: invalid item pod received" << std::endl;
		return;
	}

	// F03 step 3: get_item_definitions emits PLAIN items only — node-backed
	// items are registered as ITEM_NODE through the node path, so the two
	// registration sets are disjoint by construction and no skip is needed.

	ItemDefinition def;
	def.name = pod->name;
	if (pod->description)
		def.description = pod->description;
	if (pod->inventory_image)
		def.inventory_image = pod->inventory_image;
	def.stack_max = std::min<uint32_t>(pod->stack_max, 0xFFFF);
	// 0 = item normal (craft), 1 = outil, 2 = module (→ craft)
	def.type = (pod->item_type == 1) ? ITEM_TOOL : ITEM_CRAFT;

	// Forest & tools wave: the pickaxes carry the engine tool capabilities
	// — group caps for "cracky" (the ore deposits, rating 3) and
	// "dig_immediate" (the terrain nodes, rating 2 — the cap shortens the
	// 0.5 s hand dig too), with the tier maxlevel and the durability (uses;
	// the engine wear formula applies it per dig). The ItemDefinition owns
	// the heap-allocated capabilities (deleted by its destructor;
	// registerItem copies them).
	if (pod->tool_maxlevel > 0) {
		ToolGroupCap cap;
		cap.maxlevel = pod->tool_maxlevel;
		cap.uses = pod->tool_uses;
		for (int rating = 1; rating <= 4; rating++) {
			const float t = pod->tool_dig_times[rating];
			if (t > 0.0f)
				cap.times.emplace_back(rating, t);
		}
		if (!cap.times.empty()) {
			ToolGCMap groupcaps;
			groupcaps["cracky"] = cap;
			groupcaps["dig_immediate"] = cap;
			def.tool_capabilities = new ToolCapabilities(
					pod->tool_punch_interval, /*max_drop_level=*/3,
					groupcaps);
		}
	}

	g_itemdef_target->registerItem(def);
	g_items_registered++;

	infostream << "Factuanti: registered item '" << pod->name << "'"
			<< std::endl;
}

u32 registerItemsFromRust(IWritableItemDefManager *itemdef)
{
	if (!itemdef)
		return 0;

	g_itemdef_target = itemdef;
	g_items_registered = 0;

	u32 count = factory_register_items(itemRegisterCallback);

	infostream << "Factuanti: " << g_items_registered << "/" << count
			<< " items registered from Rust" << std::endl;

	g_itemdef_target = nullptr;
	return g_items_registered;
}

// --- Aliases mapgen ----------------------------------------------------------

u32 registerContentAliases(IWritableItemDefManager *itemdef)
{
	if (!itemdef)
		return 0;

	// Alias consommés par le mapgen Luanti (équivalent upstream de
	// games/minetest_game/mods/default/mapgen.lua). Le mapgen courant
	// (flat) n'utilise que stone + water ; on couvre aussi les alias de
	// base (Mapgen), de la rivière et des grottes/donjons v6 (lava_source,
	// cobble) pour les mapgens terrain.
	//
	// Forest & tools wave: the TREE aliases the v6 treegen resolves
	// (make_tree / make_jungletree / make_pine_tree — without them the v6
	// world logs "Treegen: Mapgen alias 'mapgen_tree' is invalid!" and
	// grows no trees). Phase 1: a single species — every forested biome
	// shares the same Factuanti trunk/leaves pair (diverse biomes via
	// mgv7/BiomeManager are the phase-2 decision). mapgen_apple (the v6
	// apple-tree fruit node) is an extra leaves node: no fruit node in
	// phase 1.
	static const struct {
		const char *alias;
		const char *target;
	} aliases[] = {
		{"mapgen_stone",             "factuanti:stone"},
		{"mapgen_water_source",      "factuanti:water_source"},
		{"mapgen_river_water_source", "factuanti:river_water_source"},
		{"mapgen_dirt",              "factuanti:dirt"},
		{"mapgen_dirt_with_grass",   "factuanti:dirt_with_grass"},
		{"mapgen_sand",              "factuanti:sand"},
		{"mapgen_lava_source",       "factuanti:lava_source"},
		{"mapgen_cobble",            "factuanti:cobble"},
		{"mapgen_tree",              "factuanti:tree_trunk"},
		{"mapgen_leaves",            "factuanti:tree_leaves"},
		{"mapgen_apple",             "factuanti:tree_leaves"},
		{"mapgen_jungletree",        "factuanti:tree_trunk"},
		{"mapgen_jungleleaves",      "factuanti:tree_leaves"},
		{"mapgen_pine_tree",         "factuanti:tree_trunk"},
		{"mapgen_pine_needles",      "factuanti:tree_leaves"},
	};

	u32 count = 0;
	for (const auto &a : aliases) {
		itemdef->registerAlias(a.alias, a.target);
		count++;
	}

	infostream << "Factuanti: registered " << count
			<< " mapgen aliases" << std::endl;
	return count;
}

} // namespace factuanti