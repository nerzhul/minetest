#pragma once

// Ore deposit registration (phase 6b): mapgen ore definitions, deterministic
// purity grades and lazy deposit metadata.
//
// The deposit metadata (ore_remaining/ore_max/ore_type/ore_purity) cannot be
// written during mapgen — blocks are generated inside MMVManip, away from the
// ServerMap node metadata store. It is initialized lazily instead, the first
// time an ore node is interacted with (miner placed on it, node dug), from a
// deterministic hash of (world seed, position, ore type).

#include "irr_v3d.h"

#include <string>

class IItemDefManager;
class NodeDefManager;
class NodeMetadata;
class OreManager;
class ServerMap;

namespace factuanti {

/// Integer field of node metadata (SimpleMetadata stores strings only).
/// Returns 0 when the key is absent.
s32 metaGetInt(const NodeMetadata &meta, const std::string &key);

/// Writes an integer field to node metadata as a base-10 string.
void metaSetInt(NodeMetadata &meta, const std::string &key, s32 value);

/// True when the node name is a Factuanti ore deposit ("factuanti:ore_*").
bool isOreNodeName(const std::string &name);

/// Deterministic deposit purity (25/50/75/100 %) from the world seed, the
/// node position and the ore type. Two generations of the same world produce
/// the same deposits — the server RNG must never be used here.
u8 computeOrePurity(u64 seed, v3s16 pos, const std::string &ore_name);

/// Ensures the deposit metadata of an ore node. Idempotent: metadata already
/// carrying "ore_type" is kept as-is (the deposit keeps its state).
void ensureOreMetadata(ServerMap &map, v3s16 pos, const std::string &ore_name,
		const IItemDefManager *itemdef);

/// Raw item matching a deposit and its purity, e.g. "factuanti:ore_iron" +
/// 50 -> "factuanti:raw_iron_ore_normal". Empty string when the ore is
/// unknown.
std::string oreNameToRawItemName(const std::string &ore_node_name, u8 purity);

/// Registers the eight Factuanti deposit types with the mapgen OreManager —
/// the C++ equivalent of the Lua register_ore API (no Lua mod is loaded).
/// Uses ORE_SCATTER for every deposit; limestone's horizontal strata would
/// need noise params and are deferred.
///
/// Must be called after node registration and before
/// NodeDefManager::runNodeResolveCallbacks() and
/// EmergeManager::initMapgens() (the ore manager is read-only afterwards).
/// Returns the number of deposits registered.
u32 registerOreDeposits(NodeDefManager *nodedef, OreManager *oremgr);

} // namespace factuanti