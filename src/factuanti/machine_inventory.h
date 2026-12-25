#pragma once

// Creation/update of the NodeMetadata of factory nodes (machines, belts,
// chests) placed in the map: description + "input"/"output" inventory lists.
//
// The metadata is the player-facing view of the machine inventories (phase 5
// formspecs); the simulation source of truth remains the Rust core.

#include "irr_v3d.h"

#include <string>

class Map;
class IItemDefManager;

namespace factuanti {

/// Creates (or completes) the metadata of the factory node placed at `pos`.
/// `nodename`: the node name (e.g. "factuanti:furnace_mk1") — used to look
/// up the infos registered from Rust (description, inventory sizes...).
/// Returns false when the node has no registered Factuanti infos.
bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		const IItemDefManager *itemdef);

/// F04 step 10: the ONE generic container-storage point of the map-event
/// path. Creates the idempotent native metadata (input/output lists,
/// description, formspec type) for every placed Factuanti node whose Rust
/// registry marks `has_inventory` — independent of engine groups, so the
/// all-groups-zero chest gets its real 8+8 lists. Called from
/// `Server::onMapEditEvent` and from the delta-driven NODE_CHANGE placement
/// (which suppresses the map-event hooks). No-op for nodes without the
/// inventory signal.
void storeNodeContainerMetadata(Map &map, v3s16 pos,
		const std::string &nodename, const IItemDefManager *itemdef);

} // namespace factuanti