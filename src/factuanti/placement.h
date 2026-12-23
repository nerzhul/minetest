// Factuanti — native node placement (F01).
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Factuanti nodes are registered from Rust as C++ ITEM_NODE entries and have
// no Lua on_place callback. The stock INTERACT_PLACE path only calls the Lua
// ScriptApiItem::item_OnPlace, so a predicted placement is reverted and the
// item is never consumed. This module provides the native fallback: it mirrors
// the engine placement rules (core.item_place_node / Game::nodePlacement),
// places via Map::addNodeWithEvent so the MEET_ADDNODE simulation hooks fire,
// and consumes exactly one wielded item on success.
#pragma once

#include "irr_v3d.h"

#include <string>

class Map;
struct PointedThing;
struct ItemStack;
class NodeDefManager;
class IItemDefManager;
class PlayerSAO;
class ScriptApiItem;

namespace factuanti {

/// Why a native placement was rejected (pure decision, no side effects).
enum class PlaceReject {
	None,         ///< Placement is allowed
	Unloaded,     ///< The under/above position is not loaded
	NotBuildable, ///< Neither above nor under is buildable_to
	Protected,    ///< The target position is protected
};

/// Pure: resolve the placement target and validate the buildable_to rules.
/// Mirrors core.item_place_node — place into `under` when it is buildable_to
/// (e.g. snow / replaceable nodes), otherwise into `above` when that is
/// buildable_to. Returns false and sets `reject` when the placement is not
/// allowed; `place_to` is then unspecified.
bool resolvePlaceTarget(bool under_buildable, bool above_buildable,
		const v3s16 &under, const v3s16 &above, v3s16 &place_to,
		PlaceReject &reject);

/// Pure: param2 for the node being placed, from its paramtype2 and geometry.
/// Mirrors the client prediction formula (Game::nodePlacement) so the server
/// placement matches the client prediction:
///  - wallmounted / colorwallmounted: wall direction from (under - above)
///  - facedir / colorfacedir / 4dir / color4dir: cardinal direction from
///    (under - player_node_pos); belts and logistics consume param2 & 0x07
///  - anything else: 0
/// `param_type_2` is the ContentFeatures param_type_2 value (CPT2_* enum).
u8 placementParam2(u8 param_type_2, const v3s16 &under, const v3s16 &above,
		const v3s16 &player_node_pos);

/// Result of a native placement attempt.
struct PlacementOutcome {
	bool attempted = false;           ///< This was a Factuanti node placement
	bool success = false;             ///< Node placed and one item consumed
	v3s16 place_to;                   ///< Where the node was placed (success)
	u8 placed_param2 = 0;             ///< param2 actually written
	bool prediction_matches = false;  ///< Readback equals the client prediction
	PlaceReject reject = PlaceReject::None;
};

/// Native INTERACT_PLACE fallback for Factuanti nodes that have no Lua
/// on_place. Validates the pointed position, target replaceability, protection
/// and the wielded node item; places via addNodeWithEvent (so the simulation
/// hooks fire) and consumes exactly one wielded item on success. On rejection
/// the wielded item is left untouched. Does NOT fix client prediction — the
/// caller does that from `prediction_matches` (honest prediction from
/// readback). `script` is used for the protection check and may be null.
PlacementOutcome tryNativeNodePlacement(Map &map,
		const NodeDefManager &nodedef, const IItemDefManager &itemdef,
		PlayerSAO *playersao, const std::string &player_name,
		ScriptApiItem *script, const PointedThing &pointed,
		ItemStack &wielded);

} // namespace factuanti