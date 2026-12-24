#pragma once

// Ore deposit registration (phase 6b / F07): mapgen ore definitions, lazy
// deposit metadata and the native-storage adapters.
//
// Rust (factory_rust/src/content/ores.rs) is the single authority for the
// deposit content and rules: the definitions, the deterministic purity draw,
// the raw-item mapping and the conservative manual-dig plan. C++ keeps only
// the thin native-storage adapters below — registering the definitions with the
// stock OreManager, reading/writing the node metadata counter and applying the
// Rust-computed plans. The deposit metadata (ore_remaining/ore_max/ore_type/
// ore_purity) cannot be written during mapgen (blocks are generated inside
// MMVManip, away from the ServerMap node metadata store), so it is initialized
// lazily the first time an ore node is interacted with.

#include "irr_v3d.h"

#include <cstdint>
#include <string>

class IItemDefManager;
class NodeDefManager;
class NodeMetadata;
class OreManager;
class ServerMap;

// --- Rust ore FFI (F07): static content queries, no simulation handle -------
// Mirrors factory_rust/src/types.rs and the factory_ore_* / factory_register_
// ore_deposits entry points in ffi.rs. Hand-written declarations (cbindgen
// later), kept in sync with the Rust #[repr(C)] layout — see the static_assert
// size checks in src/test/test_factuanti.cpp.
extern "C" {

/// Ore deposit definition emitted from the Rust core. Mirrors
/// factory_rust/src/types.rs `OreDepositPod`.
struct OreDepositPod {
	const char *node_name;        ///< Exact node name (e.g. "factuanti:ore_coal").
	int16_t y_min;                ///< Minimum generation Y (inclusive).
	int16_t y_max;                ///< Maximum generation Y (inclusive).
	uint32_t clust_scarcity;      ///< OreScatter cluster scarcity.
	int16_t clust_num_ores;       ///< OreScatter nodes per cluster.
	int16_t clust_size;           ///< OreScatter cluster edge length.
	uint32_t initial_amount;      ///< Deposit units when freshly generated.
	uint8_t purity_weights[4];    ///< Draw weights (impure/normal/rich/pure).
};

/// Result of planning a conservative manual dig. Mirrors
/// factory_rust/src/types.rs `OreDigPlanPod`. `decision`: 0 = NotAnOre,
/// 1 = Extract, 2 = RefuseInventoryFull, 3 = RefusedEmpty. The raw drop item
/// name is fetched separately via factory_ore_raw_item_name (string lifetime),
/// so this POD stays pure scalar data.
struct OreDigPlanPod {
	uint8_t decision;
	int32_t new_remaining;
	bool exhausts;
};

typedef void (*OreDepositRegisterCallback)(const OreDepositPod *def);

/// Calls the callback for each ore deposit defined in Rust. Returns the number
/// emitted. The C++ OreManager registration adapter consumes these.
uint32_t factory_register_ore_deposits(OreDepositRegisterCallback callback);

/// Deterministic deposit purity (25/50/75/100) from seed, position and ore
/// name. Unknown ore returns the normal grade (50).
uint8_t factory_compute_ore_purity(uint64_t seed, int16_t x, int16_t y,
		int16_t z, const char *name);

/// Raw item name for a deposit + purity (null-terminated, null if unknown).
/// Valid until the next call of this function on the same thread.
const char *factory_ore_raw_item_name(const char *name, uint8_t purity);

/// Plan a conservative manual dig (F07/6b.2). See OreDigPlanPod.
OreDigPlanPod factory_plan_manual_dig(int32_t remaining, uint8_t purity,
		const char *name, bool inventory_fits);

/// Deposit units when freshly generated (0 for an unknown ore).
uint32_t factory_ore_initial_amount(const char *name);

/// Deposit units withdrawn by a single manual dig (tunable content constant).
int32_t factory_ore_manual_dig_units();

/// True when the node name is a Factuanti ore deposit.
/// Legacy prefix check ("factuanti:ore_*"); superseded by
/// factory_is_ore_identity for callers that need the fail-closed exact
/// resolution. Retained only for the conservative manual-dig guard.
bool factory_is_ore_node_name(const char *name);

/// F07 step 1: the single ore-deposit identity resolver. True only when
/// `name` resolves to a known canonical base deposit (or an approved F16
/// visual stage once those land); unknown names fail closed. This replaces the
/// prefix check at every "is this a deposit node" call site.
bool factory_is_ore_identity(const char *name);

/// F07 step 2: classify the native deposit-counter state from the four raw
/// metadata fields (each null = key absent). Returns 0 = Uninitialized,
/// 1 = Initialized, 2 = Invalid (corrupt). The native-storage adapter uses
/// this to decide atomic first-use initialization vs storage-of-record vs
/// quarantine.
int32_t factory_deposit_amount_state(const char *ore_type,
		const char *ore_purity, const char *ore_max,
		const char *ore_remaining);

/// F07 step 2: the depletion tier of a native deposit from the four raw
/// metadata fields (each null = key absent). Returns -1 when there is no
/// authoritative tier (uninitialized or corrupt), else 0 = Stone, 1 = Low,
/// 2 = Medium, 3 = Full. Never invents a tier for an absent/corrupt counter.
int32_t factory_deposit_depletion(const char *ore_type,
		const char *ore_purity, const char *ore_max,
		const char *ore_remaining);

} // extern "C"

namespace factuanti {

/// Integer field of node metadata (SimpleMetadata stores strings only).
/// Returns 0 when the key is absent.
s32 metaGetInt(const NodeMetadata &meta, const std::string &key);

/// Writes an integer field to node metadata as a base-10 string.
void metaSetInt(NodeMetadata &meta, const std::string &key, s32 value);

/// True when the node name resolves to a known Factuanti ore deposit. Thin
/// adapter over the single Rust OreIdentity authority (fail-closed exact
/// resolution; the legacy prefix check is retired).
bool isOreNodeName(const std::string &name);

/// Deterministic deposit purity (25/50/75/100 %) from the world seed, the
/// node position and the ore type. Two generations of the same world produce
/// the same deposits — the server RNG must never be used here. Thin adapter
/// over the Rust purity authority.
u8 computeOrePurity(u64 seed, v3s16 pos, const std::string &ore_name);

/// Ensures the deposit metadata of an ore node. Idempotent: metadata already
/// carrying "ore_type" is kept as-is (the deposit keeps its state). Purity and
/// the initial amount come from the Rust content authority.
void ensureOreMetadata(ServerMap &map, v3s16 pos, const std::string &ore_name,
		const IItemDefManager *itemdef);

/// Raw item matching a deposit and its purity, e.g. "factuanti:ore_iron" +
/// 50 -> "factuanti:raw_iron_ore_normal". Empty string when the ore is
/// unknown. Thin adapter over the Rust raw-item authority.
std::string oreNameToRawItemName(const std::string &ore_node_name, u8 purity);

/// Registers the eight Factuanti deposit types with the mapgen OreManager —
/// the C++ equivalent of the Lua register_ore API (no Lua mod is loaded). The
/// deposit definitions come from the Rust content authority; C++ only builds
/// the stock Ore objects. Uses ORE_SCATTER for every deposit; limestone's
/// horizontal strata would need noise params and are deferred.
///
/// Must be called after node registration and before
/// NodeDefManager::runNodeResolveCallbacks() and
/// EmergeManager::initMapgens() (the ore manager is read-only afterwards).
/// Returns the number of deposits registered.
u32 registerOreDeposits(NodeDefManager *nodedef, OreManager *oremgr);

} // namespace factuanti