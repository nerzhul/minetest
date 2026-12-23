// Factuanti — native node placement (F01).
// SPDX-License-Identifier: LGPL-2.1-or-later

#include "placement.h"

#include "constants.h"
#include "factuanti/factory_bridge.h"
#include "inventory.h"
#include "itemdef.h"
#include "map.h"
#include "mapnode.h"
#include "nodedef.h"
#include "script/cpp_api/s_item.h"
#include "server/player_sao.h"
#include "util/numeric.h"
#include "util/pointedthing.h"

#include <algorithm>
#include <cmath>

namespace factuanti {

bool resolvePlaceTarget(bool under_buildable, bool above_buildable,
		const v3s16 &under, const v3s16 &above, v3s16 &place_to,
		PlaceReject &reject)
{
	// Mirror core.item_place_node: place into `under` when it is
	// buildable_to (replaceable nodes such as snow), otherwise require
	// `above` to be buildable_to.
	if (under_buildable) {
		place_to = under;
		reject = PlaceReject::None;
		return true;
	}
	if (above_buildable) {
		place_to = above;
		reject = PlaceReject::None;
		return true;
	}
	reject = PlaceReject::NotBuildable;
	return false;
}

u8 placementParam2(u8 param_type_2, const v3s16 &under, const v3s16 &above,
		const v3s16 &player_node_pos)
{
	// Wallmounted: the hit face direction (under - above). Mirrors the
	// client formula; wallmounted_rotate_vertical is not used by current
	// content.
	if (param_type_2 == CPT2_WALLMOUNTED ||
			param_type_2 == CPT2_COLORED_WALLMOUNTED) {
		const v3s16 dir = under - above;
		if (std::abs(dir.Y) > std::max(std::abs(dir.X), std::abs(dir.Z))) {
			return dir.Y < 0 ? 1 : 0;
		} else if (std::abs(dir.X) > std::abs(dir.Z)) {
			return dir.X < 0 ? 3 : 2;
		}
		return dir.Z < 0 ? 5 : 4;
	}
	// Facedir / 4dir: cardinal direction from the player to the node. The
	// client predicts with (under - player); using the same formula here
	// keeps the server placement consistent with the client prediction.
	// Belts and logistics consume param2 & 0x07.
	if (param_type_2 == CPT2_FACEDIR || param_type_2 == CPT2_COLORED_FACEDIR ||
			param_type_2 == CPT2_4DIR || param_type_2 == CPT2_COLORED_4DIR) {
		const v3s16 dir = under - player_node_pos;
		if (std::abs(dir.X) > std::abs(dir.Z)) {
			return dir.X < 0 ? 3 : 1;
		}
		return dir.Z < 0 ? 2 : 0;
	}
	return 0;
}

PlacementOutcome tryNativeNodePlacement(Map &map,
		const NodeDefManager &nodedef, const IItemDefManager &itemdef,
		PlayerSAO *playersao, const std::string &player_name,
		ScriptApiItem *script, const PointedThing &pointed,
		ItemStack &wielded)
{
	PlacementOutcome out;

	// Only node items aimed at a node.
	if (pointed.type != POINTEDTHING_NODE)
		return out;

	const ItemDefinition &item_def = wielded.getDefinition(&itemdef);
	if (item_def.type != ITEM_NODE)
		return out;

	// Scope to Factuanti placeable nodes via the Rust NodeRegistry. This
	// keeps the fallback bounded to our content and leaves other games and
	// items to the Lua on_place path.
	const std::string node_name = item_def.name;
	if (!factory_node_placeable(node_name.c_str()))
		return out;

	out.attempted = true;

	const v3s16 under = pointed.node_undersurface;
	const v3s16 above = pointed.node_abovesurface;

	// Both positions must be loaded.
	bool under_ok = false;
	bool above_ok = false;
	const MapNode n_under = map.getNode(under, &under_ok);
	const MapNode n_above = map.getNode(above, &above_ok);
	if (!under_ok || !above_ok) {
		out.reject = PlaceReject::Unloaded;
		return out;
	}

	// Target replaceability (buildable_to), mirroring core.item_place_node.
	const ContentFeatures &cf_under = nodedef.get(n_under);
	const ContentFeatures &cf_above = nodedef.get(n_above);
	v3s16 place_to;
	PlaceReject reject = PlaceReject::None;
	if (!resolvePlaceTarget(cf_under.buildable_to, cf_above.buildable_to,
			under, above, place_to, reject)) {
		out.reject = reject;
		return out;
	}

	// Protection — mirrors core.is_protected in core.item_place_node.
	if (script && script->isProtected(place_to, player_name)) {
		out.reject = PlaceReject::Protected;
		return out;
	}

	// param2 from the placed node's paramtype2 (client prediction formula).
	const content_t place_id = nodedef.getId(node_name);
	if (place_id == CONTENT_IGNORE) {
		// The registry knows this node, so this should not happen; refuse
		// safely rather than place an unknown node.
		out.reject = PlaceReject::NotBuildable;
		return out;
	}
	const ContentFeatures &cf_new = nodedef.get(place_id);
	const v3s16 player_node_pos =
			floatToInt(playersao->getLastGoodPosition(), BS);
	const u8 param2 = placementParam2(cf_new.param_type_2, under, above,
			player_node_pos);

	// Place via addNodeWithEvent so the MEET_ADDNODE simulation hooks fire
	// (machine / belt / power / fluid / logistics registration).
	const MapNode new_node(place_id, 0, param2);
	if (!map.addNodeWithEvent(place_to, new_node)) {
		// The engine could not place (e.g. the block unloaded mid-flight).
		// Do not consume the item.
		out.reject = PlaceReject::Unloaded;
		return out;
	}

	// Read back the actual node and compare with the client prediction so
	// the caller can fix up honestly (a mismatch means revert).
	const MapNode actual = map.getNode(place_to);
	out.place_to = place_to;
	out.placed_param2 = param2;
	out.success = true;
	out.prediction_matches = (actual.getContent() == place_id) &&
			(actual.getParam2() == param2);

	// Consume exactly one item; the caller writes it back and syncs the
	// inventory.
	wielded.takeItem(1);

	return out;
}

} // namespace factuanti