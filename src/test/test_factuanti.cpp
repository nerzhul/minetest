// Factuanti — tests du bridge C++ vers le core de simulation Rust.
// SPDX-License-Identifier: LGPL-2.1-or-later

#include "catch.h"

#ifdef BUILD_FACTUANTI_RUST

#include "factuanti/factory_bridge.h"
#include "inventorymanager.h"
#include "factuanti/formspec_bridge.h"
#include "factuanti/machine_inventory.h"
#include "factuanti/node_registration.h"
#include "factuanti/ore_registration.h"
#include "factuanti/placement.h"
#include "factuanti/craft_registration.h"
#include "dummygamedef.h"
#include "inventory.h"
#include "itemdef.h"
#include "map.h"
#include "mapgen/mg_ore.h"
#include "mapsector.h"
#include "nodedef.h"
#include "nodemetadata.h"

#include <cstddef>
#include <fstream>
#include <memory>
#include <sstream>
#include <string>
#include <utility>
#include <vector>

// === Vérifications d'ABI (POD Rust ↔ C++) =================================
// Les tailles/offsets ci-dessous ont été mesurés côté Rust
// (#[repr(C)]) — voir factory_rust/src/sim/*.rs. Un changement d'ABI
// casse ces assertions : c'est voulu (détection immédiate).
// Les types POD sont au scope global (bloc extern "C" du header).

static_assert(sizeof(StateChangePayloadPod) == 4,
		"ABI: StateChangePayloadPod");
static_assert(sizeof(ProgressPayloadPod) == 4,
		"ABI: ProgressPayloadPod");
static_assert(sizeof(CyclePayloadPod) == 32,
		"ABI: CyclePayloadPod (F11: 4 inputs + 4 outputs)");
static_assert(sizeof(NodeChangePayloadPod) == 8,
		"ABI: NodeChangePayloadPod");
static_assert(sizeof(InventoryPayloadPod) == 6,
		"ABI: InventoryPayloadPod (avec padding)");
static_assert(sizeof(BeltVisualPayloadPod) == 4,
		"ABI: BeltVisualPayloadPod");
static_assert(sizeof(FluidStatePayloadPod) == 2,
		"ABI: FluidStatePayloadPod");
static_assert(sizeof(TurbinePowerPayloadPod) == 4,
		"ABI: TurbinePowerPayloadPod");
static_assert(sizeof(MilestonePayloadPod) == 16,
		"ABI: MilestonePayloadPod (u8 + padding + pointeur, align 8)");
static_assert(sizeof(DeltaPayloadPod) == 32,
		"ABI: DeltaPayloadPod (union, align 8 — widened by CyclePayload 4/4)");
// F05/B1: the energy-burn hint payload (8 bytes — fits the union; the Rust
// mirror sim::delta::EnergyBurnPayload is #[repr(C)] u16+u16+i16+u16).
static_assert(sizeof(EnergyBurnPayloadPod) == 8, "ABI: EnergyBurnPayloadPod");
static_assert(offsetof(EnergyBurnPayloadPod, slot) == 4,
		"ABI: EnergyBurnPayloadPod::slot offset");
static_assert(sizeof(BlockPosPod) == 6, "ABI: BlockPosPod");
static_assert(sizeof(SimDeltaPod) == 48, "ABI: SimDeltaPod");
static_assert(offsetof(SimDeltaPod, payload) == 16,
		"ABI: SimDeltaPod::payload offset");
static_assert(sizeof(SimItemStackPod) == 6, "ABI: SimItemStackPod");

// Container content FFI (inventory-rust-authority Increment 1c): the PODs
// ABI-mirror factory_rust/src/types.rs — the Rust `container_pod_layout`
// test pins the same sizes on the Rust side.
static_assert(sizeof(FactoryContainerSlotPod) == 12,
		"ABI: FactoryContainerSlotPod");
static_assert(sizeof(FactoryContainerInfoPod) == 12,
		"ABI: FactoryContainerInfoPod");
static_assert(sizeof(FactoryContainerListSpecPod) == 8,
		"ABI: FactoryContainerListSpecPod");
static_assert(sizeof(FactoryContainerActionPod) == 32,
		"ABI: FactoryContainerActionPod");
static_assert(sizeof(FactoryContainerActionResultPod) == 20,
		"ABI: FactoryContainerActionResultPod");

// Player inventory FFI (inventory-rust-authority Increment 2a): the PODs
// ABI-mirror factory_rust/src/types.rs — the Rust `player_pod_layout` test
// pins the same sizes.
static_assert(sizeof(FactoryPlayerActionPod) == 56,
		"ABI: FactoryPlayerActionPod");
static_assert(sizeof(FactoryPlayerActionResultPod) == 24,
		"ABI: FactoryPlayerActionResultPod");
static_assert(sizeof(FactoryPlayerListSpecPod) == 20,
		"ABI: FactoryPlayerListSpecPod");
static_assert(sizeof(FactoryPlayerCraftResultPod) == 24,
		"ABI: FactoryPlayerCraftResultPod");

// NodeDefPod (phase 1 + groupes factory_fluid/logistics phases 4b/5b +
// forest & tools wave dig_immediate/drop_chance + water wave liquid
// fields + sounds wave sound_* specs) : 304 octets (les champs i16
// absorbent le padding), group_factory_fluid à l'offset 134,
// group_factory_logistics à l'offset 136, drop_item_id à l'offset 150
// (phase 6), dig_immediate 152, drop_chance_item_id 154,
// drop_chance_percent 156, diggable 157, tiles_special 160 (water wave),
// liquid_alternative_flowing 192, liquid_alternative_source 200,
// liquid_type 208, liquid_move_physics 209, liquid_viscosity 210,
// liquid_renewable 211, liquid_range 212, post_effect_color 216
// (mesuré côté Rust #[repr(C)] — dig_pod_layout), sunlight_propagates
// 220 (water lighting wave), sound_dig 224, sound_dug 240,
// sound_footstep 256, sound_place 272, sound_place_failed 288
// (sounds wave).
static_assert(sizeof(SoundSpecPod) == 16, "ABI: SoundSpecPod");
static_assert(alignof(SoundSpecPod) == 8, "ABI: SoundSpecPod align");
static_assert(sizeof(NodeDefPod) == 304, "ABI: NodeDefPod");
static_assert(offsetof(NodeDefPod, diggable) == 157,
		"ABI: NodeDefPod::diggable offset");
static_assert(offsetof(NodeDefPod, group_factory_fluid) == 134,
		"ABI: NodeDefPod::group_factory_fluid offset");
static_assert(offsetof(NodeDefPod, group_factory_logistics) == 136,
		"ABI: NodeDefPod::group_factory_logistics offset");
static_assert(offsetof(NodeDefPod, drop_item_id) == 150,
		"ABI: NodeDefPod::drop_item_id offset (phase 6)");
static_assert(offsetof(NodeDefPod, dig_immediate) == 152,
		"ABI: NodeDefPod::dig_immediate offset (forest & tools)");
static_assert(offsetof(NodeDefPod, drop_chance_item_id) == 154,
		"ABI: NodeDefPod::drop_chance_item_id offset (forest & tools)");
static_assert(offsetof(NodeDefPod, drop_chance_percent) == 156,
		"ABI: NodeDefPod::drop_chance_percent offset (forest & tools)");
// Water wave: the liquid fields appended after `diggable`.
static_assert(offsetof(NodeDefPod, tiles_special) == 160,
		"ABI: NodeDefPod::tiles_special offset (water wave)");
static_assert(offsetof(NodeDefPod, liquid_alternative_flowing) == 192,
		"ABI: NodeDefPod::liquid_alternative_flowing offset");
static_assert(offsetof(NodeDefPod, liquid_alternative_source) == 200,
		"ABI: NodeDefPod::liquid_alternative_source offset");
static_assert(offsetof(NodeDefPod, liquid_type) == 208,
		"ABI: NodeDefPod::liquid_type offset");
static_assert(offsetof(NodeDefPod, liquid_move_physics) == 209,
		"ABI: NodeDefPod::liquid_move_physics offset");
static_assert(offsetof(NodeDefPod, liquid_viscosity) == 210,
		"ABI: NodeDefPod::liquid_viscosity offset");
static_assert(offsetof(NodeDefPod, liquid_renewable) == 211,
		"ABI: NodeDefPod::liquid_renewable offset");
static_assert(offsetof(NodeDefPod, liquid_range) == 212,
		"ABI: NodeDefPod::liquid_range offset");
static_assert(offsetof(NodeDefPod, post_effect_color) == 216,
		"ABI: NodeDefPod::post_effect_color offset");
static_assert(offsetof(NodeDefPod, sunlight_propagates) == 220,
		"ABI: NodeDefPod::sunlight_propagates offset (water lighting wave)");
// Sounds wave: the sound specs appended after `sunlight_propagates`.
static_assert(offsetof(NodeDefPod, sound_dig) == 224,
		"ABI: NodeDefPod::sound_dig offset (sounds wave)");
static_assert(offsetof(NodeDefPod, sound_dug) == 240,
		"ABI: NodeDefPod::sound_dug offset (sounds wave)");
static_assert(offsetof(NodeDefPod, sound_footstep) == 256,
		"ABI: NodeDefPod::sound_footstep offset (sounds wave)");
static_assert(offsetof(NodeDefPod, sound_place) == 272,
		"ABI: NodeDefPod::sound_place offset (sounds wave)");
static_assert(offsetof(NodeDefPod, sound_place_failed) == 288,
		"ABI: NodeDefPod::sound_place_failed offset (sounds wave)");

// ItemDefPod (forest & tools wave : tool_maxlevel/tool_uses/
// tool_punch_interval/tool_dig_times après item_type) : 56 octets.
static_assert(sizeof(ItemDefPod) == 56, "ABI: ItemDefPod");
static_assert(offsetof(ItemDefPod, item_type) == 28,
		"ABI: ItemDefPod::item_type offset");
static_assert(offsetof(ItemDefPod, tool_maxlevel) == 29,
		"ABI: ItemDefPod::tool_maxlevel offset");
static_assert(offsetof(ItemDefPod, tool_uses) == 30,
		"ABI: ItemDefPod::tool_uses offset");
static_assert(offsetof(ItemDefPod, tool_punch_interval) == 32,
		"ABI: ItemDefPod::tool_punch_interval offset");
static_assert(offsetof(ItemDefPod, tool_dig_times) == 36,
		"ABI: ItemDefPod::tool_dig_times offset");

// Ore PODs (F07): the C++ mirrors in ore_registration.h must match the Rust
// #[repr(C)] layout (guarded by pod_layout_matches_cpp_abi on the Rust side).
static_assert(sizeof(OreDepositPod) == 32, "ABI: OreDepositPod");
static_assert(alignof(OreDepositPod) == 8, "ABI: OreDepositPod align");
static_assert(sizeof(OreDigPlanPod) == 12, "ABI: OreDigPlanPod");
static_assert(alignof(OreDigPlanPod) == 4, "ABI: OreDigPlanPod align");

// NodeRegInfoPod (F01 step 6 / F05): the C++ mirror in factory_bridge.h must
// match the Rust #[repr(C)] layout (guarded by node_reg_info_pod_layout on
// the Rust side).
static_assert(sizeof(NodeRegInfoPod) == 16, "ABI: NodeRegInfoPod");
static_assert(alignof(NodeRegInfoPod) == 4, "ABI: NodeRegInfoPod align");

// Craft PODs (F06/6.5): the C++ mirrors in craft_registration.h must match the
// Rust #[repr(C)] layout (guarded by craft_pod_layout on the Rust side).
static_assert(sizeof(CraftInputPod) == 16, "ABI: CraftInputPod");
static_assert(alignof(CraftInputPod) == 8, "ABI: CraftInputPod align");
static_assert(offsetof(CraftInputPod, name) == 0, "ABI: CraftInputPod::name");
static_assert(offsetof(CraftInputPod, count) == 8, "ABI: CraftInputPod::count");
static_assert(sizeof(CraftDefPod) == 24, "ABI: CraftDefPod");
static_assert(alignof(CraftDefPod) == 8, "ABI: CraftDefPod align");
static_assert(offsetof(CraftDefPod, output) == 0, "ABI: CraftDefPod::output");
static_assert(offsetof(CraftDefPod, inputs) == 8, "ABI: CraftDefPod::inputs");
static_assert(offsetof(CraftDefPod, output_count) == 16,
		"ABI: CraftDefPod::output_count");
static_assert(offsetof(CraftDefPod, input_count) == 18,
		"ABI: CraftDefPod::input_count");

// === Bridge : cycle de vie et mapping ======================================

TEST_CASE("Factuanti: le bridge initialise le core Rust", "[factuanti]")
{
	factuanti::FactoryBridge bridge;

	REQUIRE(bridge.isInitialized());
	CHECK(bridge.getRustVersion() == "factory_core 0.2.0");
}

TEST_CASE("Factuanti: le bridge se détruit proprement", "[factuanti]")
{
	// Le destructeur doit appeler factory_destroy() sans crasher :
	// simple sortie de portée.
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
}

TEST_CASE("Factuanti: lifecycle des machines via le bridge", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	// M0 (ceiling 1) so recipe 0 passes the F10 U2 selection gate.
	factory_test_complete_milestone(bridge.getHandle(), 0);

	// F04 step 12 : le compteur de machines (FFI) est supprimé avec la
	// famille per-machine — l'existence d'une machine s'observe via la FFI
	// recette : une machine posée accepte sa recette, une machine retirée
	// non (machine inconnue → false).
	const v3s16 pos(10, 5, -20);
	CHECK(!bridge.setMachineRecipe(pos, 0)); // absente avant la pose

	bridge.onMachinePlaced(pos, MTP_FURNACE);
	CHECK(bridge.setMachineRecipe(pos, 0)); // présente après la pose

	bridge.onMachineRemoved(pos);
	CHECK(!bridge.setMachineRecipe(pos, 0)); // absente après le retrait

	// Remove inconnu : no-op côté Rust (no crash, no machine created)
	bridge.onMachineRemoved(v3s16(999, 999, 999));
	CHECK(!bridge.setMachineRecipe(v3s16(999, 999, 999), 0));
}

TEST_CASE("Factuanti: mapping item_id <-> nom", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());

	// Registre complet phase 6 : coal=2, iron_ore=10, iron_ingot=20,
	// iron_plate=22, gear=24 (ids épars, le 1 est inutilisé).
	CHECK(bridge.itemIdToName(2) == "factuanti:coal");
	CHECK(bridge.itemIdToName(10) == "factuanti:iron_ore");
	CHECK(bridge.itemIdToName(20) == "factuanti:iron_ingot");
	CHECK(bridge.itemIdToName(22) == "factuanti:iron_plate");
	CHECK(bridge.itemIdToName(24) == "factuanti:gear");
	CHECK(bridge.itemIdToName(0).empty());
	CHECK(bridge.itemIdToName(1).empty()); // id inutilisé
	CHECK(bridge.itemIdToName(999).empty());

	// Phase 6b: sparse high ids must round-trip — the id space reaches 260
	// (raw ore 200-259, gangue 260), so iterating only the entry count
	// would truncate them.
	CHECK(bridge.itemIdToName(90) == "factuanti:crude_oil_barrel");
	CHECK(bridge.itemIdToName(91) == "factuanti:rocket_fuel_barrel");
	CHECK(bridge.itemIdToName(100) == "factuanti:rocket_structure");
	CHECK(bridge.itemIdToName(104) == "factuanti:rocket_fairing");
	CHECK(bridge.itemIdToName(201) == "factuanti:raw_coal_normal");
	CHECK(bridge.itemIdToName(259) == "factuanti:raw_uranium_ore_pure");
	CHECK(bridge.itemIdToName(260) == "factuanti:gangue");

	CHECK(bridge.itemNameToId("factuanti:iron_ore") == 10);
	CHECK(bridge.itemNameToId("factuanti:gear") == 24);
	CHECK(bridge.itemNameToId("factuanti:coal") == 2);
	CHECK(bridge.itemNameToId("inconnu:item") == 0);
	CHECK(bridge.itemNameToId("factuanti:crude_oil_barrel") == 90);
	CHECK(bridge.itemNameToId("factuanti:rocket_structure") == 100);
	CHECK(bridge.itemNameToId("factuanti:raw_coal_normal") == 201);
	CHECK(bridge.itemNameToId("factuanti:raw_uranium_ore_pure") == 259);
	CHECK(bridge.itemNameToId("factuanti:gangue") == 260);
}

TEST_CASE("Factuanti: machineTypeFromNodeName", "[factuanti]")
{
	CHECK(factuanti::machineTypeFromNodeName("factuanti:miner_mk1") == MTP_MINER);
	CHECK(factuanti::machineTypeFromNodeName("factuanti:furnace_mk1") == MTP_FURNACE);
	CHECK(factuanti::machineTypeFromNodeName("factuanti:assembler_mk1") == MTP_ASSEMBLER);
	CHECK(factuanti::machineTypeFromNodeName("factuanti:generator_coal") == MTP_GENERATOR);
	CHECK(factuanti::machineTypeFromNodeName("factuanti:purifier_mk1") == MTP_PURIFIER);
	CHECK(factuanti::machineTypeFromNodeName("factuanti:chest") == 255);
}

// === F01 native placement: pure decision helpers ============================
// The side-effecting adapter (addNodeWithEvent + item consumption) needs the
// F09 stock-client harness; these pure helpers carry the placement rules that
// the adapter mirrors from core.item_place_node / Game::nodePlacement.

TEST_CASE("Factuanti: placement — param2 facedir/wallmounted (F01)", "[factuanti]")
{
	// Belts are CPT2_FACEDIR: cardinal direction from player to node,
	// computed as (under - player) — the client prediction formula, so the
	// server placement matches what the client predicted.
	const v3s16 under(0, 0, 0);
	const v3s16 above(0, 1, 0);
	// Player south (+Z): dir = (0,0,-5), |Z| dominant negative -> 2.
	CHECK(factuanti::placementParam2(CPT2_FACEDIR, under, above,
			v3s16(0, 0, 5)) == 2);
	// Player north (-Z): dir.Z positive -> 0.
	CHECK(factuanti::placementParam2(CPT2_FACEDIR, under, above,
			v3s16(0, 0, -5)) == 0);
	// Player west (-X): dir.X positive -> 1.
	CHECK(factuanti::placementParam2(CPT2_FACEDIR, under, above,
			v3s16(-5, 0, 0)) == 1);
	// Player east (+X): dir.X negative -> 3.
	CHECK(factuanti::placementParam2(CPT2_FACEDIR, under, above,
			v3s16(5, 0, 0)) == 3);
	// A node without param2 semantics always places with param2 0.
	CHECK(factuanti::placementParam2(CPT2_NONE, under, above,
			v3s16(0, 0, 5)) == 0);
	// Wallmounted: dir = under - above = (0,-1,0), |Y| dominant negative
	// -> 1.
	CHECK(factuanti::placementParam2(CPT2_WALLMOUNTED, under, above,
			v3s16(0, 0, 0)) == 1);
}

TEST_CASE("Factuanti: placement — buildable_to target resolution (F01)", "[factuanti]")
{
	const v3s16 under(1, 2, 3);
	const v3s16 above(1, 3, 3);
	v3s16 place_to;
	factuanti::PlaceReject reject;

	// Under buildable (replaceable, e.g. snow) -> place into under.
	CHECK(factuanti::resolvePlaceTarget(true, true, under, above,
			place_to, reject));
	CHECK(place_to == under);
	CHECK(reject == factuanti::PlaceReject::None);

	// Only above buildable -> place into above.
	CHECK(factuanti::resolvePlaceTarget(false, true, under, above,
			place_to, reject));
	CHECK(place_to == above);
	CHECK(reject == factuanti::PlaceReject::None);

	// Neither buildable -> rejection, no placement.
	CHECK(!factuanti::resolvePlaceTarget(false, false, under, above,
			place_to, reject));
	CHECK(reject == factuanti::PlaceReject::NotBuildable);
}

// === F06/6.5 player crafts: the Rust core emits validated craft definitions ==
// The full CraftDefManager + getCraftResult path needs the F09 stock-client
// harness (an IGameDef); this test verifies the Rust content, validation and
// the multi-input POD ABI at the FFI boundary.

struct CraftTestEntry {
	std::string output;
	uint16_t output_count;
	std::vector<std::pair<std::string, uint16_t>> inputs;
};

static std::vector<CraftTestEntry> g_craft_test_entries;

extern "C" void factuanti_test_craft_callback(const CraftDefPod *pod)
{
	if (!pod || !pod->output || !pod->inputs || pod->input_count == 0)
		return;
	// Copy the strings: the POD pointers are only valid during the call.
	CraftTestEntry entry;
	entry.output = pod->output;
	entry.output_count = pod->output_count;
	for (uint16_t i = 0; i < pod->input_count; i++) {
		const CraftInputPod &in = pod->inputs[i];
		if (!in.name)
			return;
		entry.inputs.emplace_back(in.name, in.count);
	}
	g_craft_test_entries.emplace_back(std::move(entry));
}

TEST_CASE("Factuanti: FFI — player crafts (F06/6.5)", "[factuanti]")
{
	g_craft_test_entries.clear();

	const uint32_t count = factory_register_crafts(factuanti_test_craft_callback);
	// Rust validation passed before emission, so every craft is registered.
	CHECK(count == g_craft_test_entries.size());
	// Pinned count: any craft-table addition must update this deliberately.
	CHECK(count == 28);

	for (const auto &e : g_craft_test_entries) {
		CHECK(e.output_count >= 1);
		CHECK(!e.inputs.empty());
		uint32_t slots = 0;
		for (const auto &[name, cnt] : e.inputs) {
			CHECK(!name.empty());
			CHECK(cnt >= 1);
			slots += cnt;
		}
		// Every craft fits the 3×3 player grid (total per-slot entries).
		CHECK(slots >= 1);
		CHECK(slots <= 9);
	}

	auto find = [&](const std::string &name) -> const CraftTestEntry * {
		for (const auto &e : g_craft_test_entries)
			if (e.output == name)
				return &e;
		return nullptr;
	};

	// The Tier-1 bootstrap is unchanged: a single stone input within the grid.
	for (const char *name : {"factuanti:furnace_mk1", "factuanti:chest",
	         "factuanti:generator_coal", "factuanti:purifier_mk1"}) {
		const auto *e = find(name);
		REQUIRE(e != nullptr);
		CHECK(e->inputs.size() == 1);
		CHECK(e->inputs[0].first == "factuanti:stone");
		CHECK(e->inputs[0].second >= 1);
		CHECK(e->inputs[0].second <= 9);
		CHECK(e->output_count == 1);
	}

	// The cycle-breaking first assembler is multi-input and must NOT require
	// electronics (circuit board / processor are assembler machine outputs).
	const auto *assembler = find("factuanti:assembler_mk1");
	REQUIRE(assembler != nullptr);
	CHECK(assembler->inputs.size() >= 2);
	for (const auto &[name, cnt] : assembler->inputs) {
		CHECK(name != "factuanti:circuit_board");
		CHECK(name != "factuanti:processor");
	}

	// A representative spread of progression machines + components is craftable.
	for (const char *name : {"factuanti:miner_mk1", "factuanti:boiler",
	         "factuanti:pump", "factuanti:pipe", "factuanti:steam_turbine",
	         "factuanti:electric_furnace", "factuanti:mixer",
	         "factuanti:refinery", "factuanti:enricher", "factuanti:battery",
 	         "factuanti:wind_turbine", "factuanti:gear", "factuanti:wire"}) {
		CHECK(find(name) != nullptr);
	}
}

// === F02 generic command transport: dispatch a /factuanti_* command via FFI ===
// The full chat -> handleChat -> showFormspec path needs the F09 stock-client
// harness; this test verifies the Rust dispatch + the response ABI at the FFI
// boundary (the same layer the C++ transport consumes).

struct CommandTestResult {
	std::string chat;
	std::string formspec;
	std::string formname;
	bool chat_set = false;
	bool formspec_set = false;
};

static void factuanti_test_command_callback(void *user_data, const char *chat,
		const char *formspec, const char *formname)
{
	auto *r = static_cast<CommandTestResult *>(user_data);
	if (chat) {
		r->chat = chat;
		r->chat_set = true;
	}
	if (formspec) {
		r->formspec = formspec;
		r->formspec_set = true;
	}
	if (formname)
		r->formname = formname;
}

TEST_CASE("Factuanti: FFI — generic command transport (F02)", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	// /factuanti_tech: a read-only tech-tree formspec, no chat line.
	CommandTestResult tech;
	CHECK(factory_dispatch_command(handle, "factuanti_tech", "", 1, &tech,
			factuanti_test_command_callback));
	CHECK(tech.formspec_set);
	CHECK(!tech.chat_set);
	CHECK(tech.formspec.find("Progression") != std::string::npos);
	CHECK(tech.formspec.find("Coal Discovery") != std::string::npos);
	CHECK(tech.formspec.find("Moon Shot") != std::string::npos);
	CHECK(tech.formname == "factuanti tech");
	// Read-only view: no mutating controls a client could submit.
	CHECK(tech.formspec.find("button[") == std::string::npos);
	CHECK(tech.formspec.find("list[") == std::string::npos);

	// An unregistered command returns a typed chat error and no formspec.
	CommandTestResult unknown;
	CHECK(factory_dispatch_command(handle, "factuanti_nope", "", 1, &unknown,
			factuanti_test_command_callback));
	CHECK(unknown.chat_set);
	CHECK(unknown.chat.find("Unknown Factuanti command") != std::string::npos);
	CHECK(!unknown.formspec_set);

	// A null callback is refused without touching the simulation.
	CHECK(!factory_dispatch_command(handle, "factuanti_tech", "", 1, nullptr,
			nullptr));

	factory_destroy(handle);
}

// === FFI simulation : cycle complet sans environnement ======================

TEST_CASE("Factuanti: FFI — cycle furnace complet via FFI brute", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 0, y = 0, z = 0;
	CHECK(factory_add_machine(handle, x, y, z, MTP_FURNACE));
	// Phase 4 : la machine a besoin d'énergie — générateur à sa position
	// (remplace le node Consumer自动 créé par add_machine).
	CHECK(factory_add_power_node(handle, x, y, z, 1 /*Generator*/,
			100, 0, 128, 0));
	// M0 (ceiling 1) so recipe 0 passes the F10 U2 selection gate.
	factory_test_complete_milestone(handle, 0);
	CHECK(factory_set_recipe(handle, x, y, z, 0)); // iron_ore → iron_ingot
	// F04 step 12 : le put_input per-machine est supprimé — le seed de
	// l'inventaire passe par la sync native→miroir (la voie légitime ; le
	// batch possède désormais tout mouvement d'items).
	{
		SimItemStackPod in_buf[1] = {{10, 99, 0}}; // iron_ore ×99 au slot 0
		SimItemStackPod out_buf[1] = {{0, 0, 0}};  // sortie vide (n_out=0)
		CHECK(factory_seed_machine_inventories_test_only(handle, x, y, z, in_buf, 1,
				out_buf, 0));
	}

	// Recette invalide pour ce type de machine (recette 7 = gear,
	// Assembler — la phase 6 a renuméroté les recettes)
	CHECK(!factory_set_recipe(handle, x, y, z, 7));

	// 60 ticks synchrones → exactement 1 cycle
	std::unique_ptr<SimDeltaPod[]> buffer =
			std::make_unique<SimDeltaPod[]>(256);
	int cycles = 0;
	bool saw_running_state = false;
	for (int i = 0; i < 60; i++) {
		factory_tick_blocking(handle);
		const uint32_t n = factory_poll_deltas(handle, buffer.get(), 256);
		for (uint32_t j = 0; j < n; j++) {
			if (buffer[j].delta_type == DTP_MACHINE_STATE_CHANGE &&
					buffer[j].payload.state_change.new_state == MSP_RUNNING)
				saw_running_state = true;
			if (buffer[j].delta_type == DTP_CYCLE_COMPLETE) {
				cycles++;
				const auto &c = buffer[j].payload.cycle;
				// Phase 6b: 2 inputs / 2 outputs — recipe 0 uses slot 0.
				CHECK(c.input_item_0 == 10); // iron_ore (registre phase 6)
				CHECK(c.input_count_0 == 1);
				CHECK(c.input_item_1 == 0);
				CHECK(c.output_item_0 == 20); // iron_ingot
				CHECK(c.output_count_0 == 1);
				CHECK(c.output_item_1 == 0);
				CHECK(buffer[j].pos.x == x);
				CHECK(buffer[j].pos.y == y);
				CHECK(buffer[j].pos.z == z);
			}
		}
	}
	CHECK(cycles == 1);
	CHECK(saw_running_state);

	// F04 step 12 : la sortie produite est prouvée par le payload du cycle
	// ci-dessus (output_item_0 == 20) — le take_output per-machine (mutation
	// directe du miroir hors batch) est supprimé.

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — miner sur gisement", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 5, y = 0, z = 5;
	CHECK(factory_add_machine(handle, x, y, z, MTP_MINER));
	// Phase 4 : alimentation (générateur à la position du miner)
	CHECK(factory_add_power_node(handle, x, y, z, 1 /*Generator*/,
			100, 0, 128, 0));
	// Phase 6b : la foreuse cible un gisement (item brut + unités +
	// pureté). Sans cible, la foreuse ne produit rien.
	CHECK(factory_set_miner_target(handle, x, y, z, 10, 1000, 50));

	// Three mining cycles (60 ticks each). The hint-only drill (F07) emits a
	// cycle-complete hint per cycle but NEVER produces synchronously: the
	// drained batch owns the authoritative native deposit decrement + output
	// (those production paths are covered end-to-end by the Rust FFI batch
	// tests).
	std::unique_ptr<SimDeltaPod[]> buffer =
			std::make_unique<SimDeltaPod[]>(512);
	int cycles = 0;
	for (int i = 0; i < 180; i++) {
		factory_tick_blocking(handle);
		const uint32_t n = factory_poll_deltas(handle, buffer.get(), 512);
		for (uint32_t j = 0; j < n; j++) {
			if (buffer[j].delta_type == DTP_CYCLE_COMPLETE) {
				cycles++;
				const auto &c = buffer[j].payload.cycle;
				CHECK(c.input_item_0 == 0); // pas d'entrée
				CHECK(c.output_item_0 == 10); // item brut de la cible
				CHECK(c.output_count_0 == 1);
				CHECK(c.output_item_1 == 0);
			}
		}
	}
	CHECK(cycles == 3);

	// Hint-only contract: the hints are emitted (above); authoritative
	// production belongs to the drained batch (covered end-to-end by the Rust
	// FFI batch tests). F04 step 12: the per-machine take_output FFI is
	// deleted — the synchronous output stays empty (no direct mirror read).

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — foreuse sans gisement et épuisement",
		"[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 0, y = 0, z = 0;
	CHECK(factory_add_machine(handle, x, y, z, MTP_MINER));
	CHECK(factory_add_power_node(handle, x, y, z, 1 /*Generator*/,
			100, 0, 128, 0));

	// Sans gisement (cible 0) : aucun produit.
	std::unique_ptr<SimDeltaPod[]> buffer =
			std::make_unique<SimDeltaPod[]>(512);
	for (int i = 0; i < 120; i++) {
		factory_tick_blocking(handle);
		factory_poll_deltas(handle, buffer.get(), 512);
	}
	// F04 step 12 : le take_output per-machine est supprimé — l'absence de
	// production sans gisement est couverte par les tests FFI batch Rust.

	// Cible épuisée (0 unité restante) : la foreuse s'arrête aussi.
	CHECK(factory_set_miner_target(handle, x, y, z, 10, 0, 50));
	for (int i = 0; i < 120; i++) {
		factory_tick_blocking(handle);
		factory_poll_deltas(handle, buffer.get(), 512);
	}

	// factory_set_miner_target refuse une machine qui n'est pas un miner.
	CHECK(factory_add_machine(handle, 50, 0, 50, MTP_FURNACE));
	CHECK(!factory_set_miner_target(handle, 50, 0, 50, 10, 100, 50));

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — purificateur (concentré + gangue)",
		"[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 0, y = 0, z = 0;
	CHECK(factory_add_machine(handle, x, y, z, MTP_PURIFIER));
	CHECK(factory_add_power_node(handle, x, y, z, 1 /*Generator*/,
			100, 0, 128, 0));
	// M0 (ceiling 1): gangue is tier 1, the F10 U2 gate needs it.
	factory_test_complete_milestone(handle, 0);
	// Recette 36 : 4 charbon brut impur → 1 charbon + 3 gangue.
	CHECK(factory_set_recipe(handle, x, y, z, 36));
	// F04 step 12 : le put_input per-machine est supprimé — le seed passe
	// par la sync native→miroir.
	{
		SimItemStackPod in_buf[1] = {{200, 4, 0}}; // raw coal impure ×4
		SimItemStackPod out_buf[1] = {{0, 0, 0}};
		CHECK(factory_seed_machine_inventories_test_only(handle, x, y, z, in_buf, 1,
				out_buf, 0));
	}

	std::unique_ptr<SimDeltaPod[]> buffer =
			std::make_unique<SimDeltaPod[]>(256);
	int cycles = 0;
	for (int i = 0; i < 60; i++) {
		factory_tick_blocking(handle);
		const uint32_t n = factory_poll_deltas(handle, buffer.get(), 256);
		for (uint32_t j = 0; j < n; j++) {
			if (buffer[j].delta_type == DTP_CYCLE_COMPLETE) {
				cycles++;
				const auto &c = buffer[j].payload.cycle;
				CHECK(c.input_item_0 == 200); // raw coal impure
				CHECK(c.input_count_0 == 4);
				CHECK(c.output_item_0 == 2);  // coal (concentré)
				CHECK(c.output_count_0 == 1);
				CHECK(c.output_item_1 == 260); // gangue
				CHECK(c.output_count_1 == 3);
			}
		}
	}
	CHECK(cycles == 1);

	// F04 step 12 : les deux sorties sont prouvées par le payload du cycle
	// ci-dessus — le take_output per-machine (mutation directe hors batch)
	// est supprimé.

	factory_destroy(handle);
}

// === Registration (phase 1) =================================================

TEST_CASE("Factuanti: registration nodes/items depuis Rust", "[factuanti]")
{
	IWritableItemDefManager *itemdef = createItemDefManager();
	NodeDefManager *nodedef = createNodeDefManager();
	REQUIRE(itemdef);
	REQUIRE(nodedef);

	const u32 nodes = factuanti::registerNodesFromRust(nodedef, itemdef);
	const u32 items = factuanti::registerItemsFromRust(itemdef);
	const u32 aliases = factuanti::registerContentAliases(itemdef);

	// Pinned count: any node-table addition must update this deliberately
	// (45 since the T6 furnace_mk2).
	CHECK(nodes == 45);
	// Items: the current PLAIN registry (the forest & tools wave added
	// wood/charcoal/pickaxes without updating this count — 71 -> 76). The
	// water nodes change nothing here: nodes are auto-registered ITEM_NODE,
	// not PLAIN-registry items.
	CHECK(items == 76);
	// Aliases: 6 original mapgen + lava_source + cobble (WP3) + the 7 tree
	// aliases of the forest & tools wave (mapgen_tree/leaves/apple/
	// jungletree/jungleleaves/pine_tree/pine_needles) — the old count (8)
	// was never updated.
	CHECK(aliases == 15);

	// Les nodes Rust sont identifiables par nom
	CHECK(nodedef->getId("factuanti:miner_mk1") != CONTENT_IGNORE);
	CHECK(nodedef->getId("factuanti:belt_mk1") != CONTENT_IGNORE);
	CHECK(nodedef->getId("factuanti:stone") != CONTENT_IGNORE);

	// Les items Rust sont enregistrés
	CHECK(itemdef->isKnown("factuanti:iron_ore"));
	CHECK(itemdef->isKnown("factuanti:gear"));
	// Chaque node est aussi un item de type ITEM_NODE
	CHECK(itemdef->isKnown("factuanti:stone"));
	CHECK(itemdef->get("factuanti:stone").type == ITEM_NODE);

	// Les aliases mapgen résolvent après updateAliases
	nodedef->updateAliases(itemdef);
	CHECK(nodedef->getId("mapgen_stone") == nodedef->getId("factuanti:stone"));
	CHECK(nodedef->getId("mapgen_water_source") ==
			nodedef->getId("factuanti:water_source"));
	CHECK(nodedef->getId("mapgen_dirt_with_grass") ==
			nodedef->getId("factuanti:dirt_with_grass"));

	delete itemdef;
	delete nodedef;
}

TEST_CASE("Factuanti: les sons de matériau sont câblés sur les nodes",
		"[factuanti]")
{
	IWritableItemDefManager *itemdef = createItemDefManager();
	NodeDefManager *nodedef = createNodeDefManager();
	REQUIRE(nodedef);
	factuanti::registerNodesFromRust(nodedef, itemdef);

	// Tronc d'arbre : famille bois (son de sciage + casse + pas)
	const ContentFeatures &trunk =
			nodedef->get(nodedef->getId("factuanti:tree_trunk"));
	CHECK(trunk.sound_dig.name == "factuanti_dig_wood");
	CHECK(trunk.sound_dug.name == "factuanti_dug_wood");
	CHECK(trunk.sound_footstep.name == "factuanti_step_wood");
	// Le dig est tronqué (il se répète à chaque cycle de punch)
	CHECK(trunk.sound_dig.gain > 0.5f);
	CHECK(trunk.sound_dig.gain < 0.6f);

	// Machine : métal industriel
	const ContentFeatures &miner =
			nodedef->get(nodedef->getId("factuanti:miner_mk1"));
	CHECK(miner.sound_dig.name == "factuanti_dig_machine");
	CHECK(miner.sound_dug.name == "factuanti_dug_machine");
	CHECK(miner.sound_footstep.name == "factuanti_step_metal");

	// Minerais : son de pioche sur la roche (métal)
	const ContentFeatures &iron =
			nodedef->get(nodedef->getId("factuanti:ore_iron"));
	CHECK(iron.sound_dig.name == "factuanti_dig_metal");
	CHECK(iron.sound_dug.name == "factuanti_dug_metal");

	// Node absent de la table : le défaut engine est conservé
	// (sound_dig = "__group" → default_dig_<groupe>, silencieux ici)
	const ContentFeatures &lava =
			nodedef->get(nodedef->getId("factuanti:lava_source"));
	CHECK(lava.sound_dig.name == "__group");
	CHECK(!lava.sound_dug.exists());

	// Le son de placement est porté par l'ItemDefinition de l'item node
	// (c'est l'item TENU que game.cpp lit pour le son de pose)
	const ItemDefinition &stone_item = itemdef->get("factuanti:stone");
	CHECK(stone_item.sound_place.name == "factuanti_place_stone");
	CHECK(stone_item.sound_place_failed.name == "factuanti_place_failed");
	const ItemDefinition &trunk_item = itemdef->get("factuanti:tree_trunk");
	CHECK(trunk_item.sound_place.name == "factuanti_place_wood");

	delete itemdef;
	delete nodedef;
}

TEST_CASE("Factuanti: les groupes factory sont présents sur les nodes",
		"[factuanti]")
{
	IWritableItemDefManager *itemdef = createItemDefManager();
	NodeDefManager *nodedef = createNodeDefManager();
	REQUIRE(nodedef);
	factuanti::registerNodesFromRust(nodedef, itemdef);

	const ContentFeatures &miner =
			nodedef->get(nodedef->getId("factuanti:miner_mk1"));
	CHECK(itemgroup_get(miner.groups, "factory_machine") == 1);
	CHECK(itemgroup_get(miner.groups, "cracky") == 3);
	CHECK(miner.param_type_2 == CPT2_NONE);

	const ContentFeatures &belt =
			nodedef->get(nodedef->getId("factuanti:belt_mk1"));
	CHECK(itemgroup_get(belt.groups, "factory_belt") == 1);
	CHECK(belt.param_type_2 == CPT2_FACEDIR);
	CHECK(belt.drawtype == NDT_NODEBOX);
	// Le belt doit avoir une nodebox plate visible (dalle 16x3x16)
	CHECK(belt.node_box.type == NODEBOX_FIXED);
	REQUIRE(belt.node_box.fixed.size() == 1);
	CHECK(belt.node_box.fixed[0].MaxEdge.Y <= 16.0f);

	// Phase 4b : les nodes de fluides portent le groupe factory_fluid
	const ContentFeatures &pipe =
			nodedef->get(nodedef->getId("factuanti:pipe"));
	CHECK(itemgroup_get(pipe.groups, "factory_fluid") == 1);
	const ContentFeatures &boiler =
			nodedef->get(nodedef->getId("factuanti:boiler"));
	CHECK(itemgroup_get(boiler.groups, "factory_fluid") == 1);
	CHECK(nodedef->getId("factuanti:steam_turbine") != CONTENT_IGNORE);

	// Phase 5b : les nodes logistiques portent le groupe factory_logistics
	for (const char *name : {"factuanti:sorter", "factuanti:merger",
			"factuanti:splitter"}) {
		const content_t id = nodedef->getId(name);
		REQUIRE(id != CONTENT_IGNORE);
		const ContentFeatures &f = nodedef->get(id);
		CHECK(itemgroup_get(f.groups, "factory_logistics") == 1);
	}

	// Phase 6 : gisements (is_ground_content), machines étendues, énergie
	for (const char *name : {"factuanti:ore_coal", "factuanti:ore_copper",
			"factuanti:ore_limestone", "factuanti:ore_silica",
			"factuanti:ore_silver", "factuanti:ore_gold",
			"factuanti:ore_uranium"}) {
		const content_t id = nodedef->getId(name);
		REQUIRE(id != CONTENT_IGNORE);
		CHECK(nodedef->get(id).is_ground_content);
	}
	for (const char *name : {"factuanti:electric_furnace",
			"factuanti:mixer", "factuanti:refinery", "factuanti:enricher"}) {
		const content_t id = nodedef->getId(name);
		REQUIRE(id != CONTENT_IGNORE);
		CHECK(itemgroup_get(nodedef->get(id).groups, "factory_machine") == 1);
	}
	for (const char *name : {"factuanti:solar_panel",
			"factuanti:wind_turbine", "factuanti:battery"}) {
		const content_t id = nodedef->getId(name);
		REQUIRE(id != CONTENT_IGNORE);
		CHECK(itemgroup_get(nodedef->get(id).groups, "factory_power") == 1);
	}

	delete itemdef;
	delete nodedef;
}

TEST_CASE("Factuanti: water wave — water nodes are real liquids "
		"(simulation + swim physics + underwater tint)", "[factuanti]")
{
	IWritableItemDefManager *itemdef = createItemDefManager();
	NodeDefManager *nodedef = createNodeDefManager();
	REQUIRE(itemdef);
	REQUIRE(nodedef);
	factuanti::registerNodesFromRust(nodedef, itemdef);

	// Finalize exactly as Server::init does after the registration:
	// updateAliases then resolveCrossrefs (the liquid alternatives are
	// NAMES in the pod and resolve to content ids here).
	nodedef->updateAliases(itemdef);
	nodedef->resolveCrossrefs();

	const content_t src_id = nodedef->getId("factuanti:water_source");
	const content_t flow_id = nodedef->getId("factuanti:water_flowing");
	const content_t rsrc_id = nodedef->getId("factuanti:river_water_source");
	const content_t rflow_id = nodedef->getId("factuanti:river_water_flowing");
	REQUIRE(src_id != CONTENT_IGNORE);
	REQUIRE(flow_id != CONTENT_IGNORE);
	REQUIRE(rsrc_id != CONTENT_IGNORE);
	REQUIRE(rflow_id != CONTENT_IGNORE);

	// The lake source: a real LIQUID_SOURCE wired to the lake flowing form,
	// swim physics, Luanti water values (viscosity 1, renewable, engine
	// range) and the Luanti underwater tint.
	const ContentFeatures &src = nodedef->get(src_id);
	CHECK(src.drawtype == NDT_LIQUID);
	CHECK(src.liquid_type == LIQUID_SOURCE);
	CHECK(src.liquid_move_physics);
	CHECK(src.liquid_alternative_flowing_id == flow_id);
	CHECK(src.liquid_alternative_source_id == src_id);
	CHECK(src.liquid_viscosity == 1);
	CHECK(src.liquid_renewable);
	CHECK(src.liquid_range == LIQUID_LEVEL_MAX + 1);
	CHECK(src.post_effect_color.getAlpha() == 103);
	CHECK(src.post_effect_color.getRed() == 30);
	CHECK(src.post_effect_color.getGreen() == 60);
	CHECK(src.post_effect_color.getBlue() == 90);
	// Still not diggable: the flow simulation never reopens the dig path.
	CHECK(!src.diggable);
	// Water lighting wave: the liquid holds light (paramtype = "light", the
	// minetest_game convention) and propagates it both ways — sunlight
	// descends through the column (sunlight_propagates) so the underwater
	// view is lit, and the column lights its neighbours (light_propagates).
	CHECK(src.param_type == CPT_LIGHT);
	CHECK(src.sunlight_propagates);
	CHECK(src.light_propagates);
	// The mining ray passes through water (pointable=POINTABLE_NOT) and
	// blocks can be placed INTO it (buildable_to=true) — the liquid
	// convention; without it the ray hits the water first and underwater
	// digs are refused.
	CHECK(src.pointable == PointabilityType::POINTABLE_NOT);
	CHECK(src.buildable_to);

	// The lake flowing form: the liquid-mesh drawtype + param2 level, the
	// symmetric alternatives, the special tiles (top visible from below).
	const ContentFeatures &flow = nodedef->get(flow_id);
	CHECK(flow.drawtype == NDT_FLOWINGLIQUID);
	CHECK(flow.liquid_type == LIQUID_FLOWING);
	CHECK(flow.param_type_2 == CPT2_FLOWINGLIQUID);
	CHECK(flow.liquid_move_physics);
	CHECK(flow.liquid_alternative_flowing_id == flow_id);
	CHECK(flow.liquid_alternative_source_id == src_id);
	CHECK(flow.liquid_viscosity == 1);
	CHECK(flow.liquid_renewable);
	CHECK(flow.liquid_range == LIQUID_LEVEL_MAX + 1);
	CHECK(!flow.diggable);
	CHECK(flow.param_type == CPT_LIGHT);
	CHECK(flow.sunlight_propagates);
	CHECK(flow.light_propagates);
	CHECK(flow.pointable == PointabilityType::POINTABLE_NOT);
	CHECK(flow.buildable_to);
	CHECK(std::string(flow.tiledef_special[0].name) == "factuanti_water.png");
	CHECK(flow.tiledef_special[0].backface_culling == false);
	CHECK(std::string(flow.tiledef_special[1].name) == "factuanti_water.png");
	CHECK(flow.tiledef_special[1].backface_culling == true);

	// The river species: its OWN flowing node (the renewal rule reads the
	// flowing node's renewable flag — a shared flowing node would
	// regenerate river sources and leak the lake species), NOT renewable
	// and range 2 (Luanti river semantics: never floods the banks).
	const ContentFeatures &rsrc = nodedef->get(rsrc_id);
	CHECK(rsrc.liquid_type == LIQUID_SOURCE);
	CHECK(rsrc.liquid_alternative_flowing_id == rflow_id);
	CHECK(rsrc.liquid_alternative_source_id == rsrc_id);
	CHECK(!rsrc.liquid_renewable);
	CHECK(rsrc.liquid_range == 2);
	CHECK(rsrc.post_effect_color.getGreen() == 76);
	CHECK(rsrc.param_type == CPT_LIGHT);
	CHECK(rsrc.sunlight_propagates);
	const ContentFeatures &rflow = nodedef->get(rflow_id);
	CHECK(rflow.drawtype == NDT_FLOWINGLIQUID);
	CHECK(rflow.liquid_type == LIQUID_FLOWING);
	CHECK(rflow.param_type_2 == CPT2_FLOWINGLIQUID);
	CHECK(rflow.liquid_alternative_flowing_id == rflow_id);
	CHECK(rflow.liquid_alternative_source_id == rsrc_id);
	CHECK(!rflow.liquid_renewable);
	CHECK(rflow.liquid_range == 2);
	CHECK(rflow.param_type == CPT_LIGHT);
	CHECK(rflow.sunlight_propagates);
	CHECK(std::string(rflow.tiledef_special[0].name) == "factuanti_river_water.png");

	// A non-liquid node stays LIQUID_NONE with no tint (the pod defaults)
	// and does NOT hold light (only the liquids carry paramtype = "light").
	const ContentFeatures &stone = nodedef->get(nodedef->getId("factuanti:stone"));
	CHECK(stone.liquid_type == LIQUID_NONE);
	CHECK(!stone.liquid_move_physics);
	CHECK(stone.post_effect_color.getAlpha() == 0);
	CHECK(stone.param_type != CPT_LIGHT);
	// Non-liquids stay pointable and not buildable-to (the defaults).
	CHECK(stone.pointable == PointabilityType::POINTABLE);
	CHECK(!stone.buildable_to);

	delete itemdef;
	delete nodedef;
}

TEST_CASE("Factuanti: lifecycle des belts via le bridge", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());

	CHECK(bridge.getBeltCount() == 0);

	const v3s16 pos(3, 7, -11);
	bridge.onBeltPlaced(pos, 1, 8); // direction East, speed belt_mk1
	CHECK(bridge.getBeltCount() == 1);

	bridge.onBeltRemoved(pos);
	CHECK(bridge.getBeltCount() == 0);

	// Remove inconnu : no-op côté Rust
	bridge.onBeltRemoved(v3s16(999, 999, 999));
	CHECK(bridge.getBeltCount() == 0);
}

TEST_CASE("Factuanti: lifecycle du power grid via le bridge", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());

	CHECK(bridge.getPowerNodeCount() == 0);
	CHECK(bridge.getPowerNetworkCount() == 0);

	// 3 poteaux adjacents → un réseau
	const v3s16 p0(0, 0, 0), p1(1, 0, 0), p2(2, 0, 0);
	bridge.onPowerNodePlaced(p0, 0, 0, 0, 128, 0);
	bridge.onPowerNodePlaced(p1, 0, 0, 0, 128, 0);
	bridge.onPowerNodePlaced(p2, 0, 0, 0, 128, 0);
	CHECK(bridge.getPowerNodeCount() == 3);
	CHECK(bridge.getPowerNetworkCount() == 1);

	// Suppression du poteau du milieu → le réseau se scinde
	bridge.onPowerNodeRemoved(p1);
	CHECK(bridge.getPowerNodeCount() == 2);
	CHECK(bridge.getPowerNetworkCount() == 2);

	// Machine : add_machine couple automatiquement un node électrique
	const v3s16 machine_pos(50, 0, 0);
	bridge.onMachinePlaced(machine_pos, MTP_FURNACE);
	CHECK(bridge.getPowerNodeCount() == 3); // 2 poteaux + machine
	CHECK(bridge.getPowerNetworkCount() == 3);
	bridge.onMachineRemoved(machine_pos);
	CHECK(bridge.getPowerNodeCount() == 2);
}

TEST_CASE("Factuanti: lifecycle des fluides via le bridge", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());

	CHECK(bridge.getFluidNodeCount() == 0);
	CHECK(bridge.getFluidNetworkCount() == 0);

	// Pompe + tuyaux adjacents → un réseau
	const v3s16 pump(0, 0, 0), pipe1(1, 0, 0), pipe2(2, 0, 0);
	bridge.onFluidNodePlaced(pump, 1);  // Pump
	bridge.onFluidNodePlaced(pipe1, 0); // Pipe
	bridge.onFluidNodePlaced(pipe2, 0); // Pipe
	CHECK(bridge.getFluidNodeCount() == 3);
	CHECK(bridge.getFluidNetworkCount() == 1);

	bridge.onFluidNodeRemoved(pipe2);
	CHECK(bridge.getFluidNodeCount() == 2);
	CHECK(bridge.getFluidNetworkCount() == 1);

	// Remove inconnu : no-op côté Rust
	bridge.onFluidNodeRemoved(v3s16(999, 999, 999));
	CHECK(bridge.getFluidNodeCount() == 2);
}

TEST_CASE("Factuanti: formname factory (build/parse)", "[factuanti]")
{
	const v3s16 pos(10, -5, 32000);
	const std::string name = factuanti::buildFormspecFormname(pos);
	CHECK(name == "factuanti 10 -5 32000");

	v3s16 parsed;
	CHECK(factuanti::parseFormspecFormname(name, &parsed));
	CHECK(parsed == pos);

	// Formnames invalides
	CHECK(!factuanti::parseFormspecFormname("autrechose 1 2 3", &parsed));
	CHECK(!factuanti::parseFormspecFormname("factuanti 1 2", &parsed));
	CHECK(!factuanti::parseFormspecFormname("factuanti 1 2 3 4", &parsed));
	CHECK(!factuanti::parseFormspecFormname("", &parsed));
	CHECK(!factuanti::parseFormspecFormname("factuanti a b c", &parsed));
}

TEST_CASE("Factuanti: FFI — power et fluides via FFI brute", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	// Power : add/remove/network count
	CHECK(factory_add_power_node(handle, 0, 0, 0, 0, 0, 0, 128, 0));
	CHECK(factory_power_node_count(handle) == 1);
	CHECK(factory_power_network_count(handle) == 1);
	CHECK(!factory_add_power_node(handle, 0, 0, 0, 9, 0, 0, 128, 0)); // type invalide
	CHECK(factory_remove_power_node(handle, 0, 0, 0));
	CHECK(factory_power_node_count(handle) == 0);
	CHECK(!factory_remove_power_node(handle, 0, 0, 0));

	// Fluides : add/remove/network count
	CHECK(factory_add_fluid_node(handle, 0, 0, 0, 1)); // Pump
	CHECK(factory_add_fluid_node(handle, 1, 0, 0, 0)); // Pipe
	CHECK(factory_fluid_node_count(handle) == 2);
	CHECK(factory_fluid_network_count(handle) == 1);
	CHECK(!factory_add_fluid_node(handle, 0, 0, 0, 9)); // type invalide
	CHECK(factory_remove_fluid_node(handle, 1, 0, 0));
	CHECK(factory_fluid_node_count(handle) == 1);

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — formspecs via FFI brute", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	// Node sans formspec → null ; node inconnu → null
	CHECK(factory_get_node_formspec(handle, 0, 0, 0, "factuanti:stone") == nullptr);
	CHECK(factory_get_node_formspec(handle, 0, 0, 0, "factuanti:inconnu") == nullptr);
	CHECK(factory_get_node_formspec(handle, 0, 0, 0, "factuanti:belt_mk1") == nullptr);

	// Machine furnace alimentée avec recette → formspec complet
	const int16_t x = 5, y = 2, z = -7;
	CHECK(factory_add_machine(handle, x, y, z, MTP_FURNACE));
	CHECK(factory_add_power_node(handle, x, y, z, 1, 100, 0, 128, 0));
	// M0 (ceiling 1) so recipe 0 passes the F10 U2 selection gate.
	factory_test_complete_milestone(handle, 0);
	CHECK(factory_set_recipe(handle, x, y, z, 0));

	const char *fs_raw = factory_get_node_formspec(handle, x, y, z,
			"factuanti:furnace_mk1");
	REQUIRE(fs_raw != nullptr);
	const std::string formspec(fs_raw); // copie immédiate (buffer thread-local)
	CHECK(formspec.find("Furnace MK1 (5,2,-7)") != std::string::npos);
	CHECK(formspec.find("State:") != std::string::npos);
	CHECK(formspec.find("Progress:") != std::string::npos);
	CHECK(formspec.find("list[nodemeta:5,2,-7;input;") != std::string::npos);
	CHECK(formspec.find("list[nodemeta:5,2,-7;output;") != std::string::npos);
	CHECK(formspec.find("textlist[") != std::string::npos);
	CHECK(formspec.find("button[0,6.0;8,0.8;set_recipe;") != std::string::npos);
	CHECK(formspec.find("list[current_player;main;") != std::string::npos);
	// Lignes de recette au format rate/minute (les recettes verrouillées
	// sont masquées ; le nom dépend du plafond de progression — le format
	// est l'invariant stable ici).
	CHECK(formspec.find("/min)") != std::string::npos);
	CHECK(formspec.find("[locked]") == std::string::npos);

	// Chest → formspec conteneur (pas de machine ni de fluide)
	const char *chest_raw = factory_get_node_formspec(handle, 9, 0, 9,
			"factuanti:chest");
	REQUIRE(chest_raw != nullptr);
	const std::string chest_fs(chest_raw);
	CHECK(chest_fs.find("Factory Chest") != std::string::npos);
	CHECK(chest_fs.find("list[nodemeta:9,0,9;input;") != std::string::npos);
	CHECK(chest_fs.find("list[nodemeta:9,0,9;output;") != std::string::npos);

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — nodes logistiques via FFI brute", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	// Lifecycle : add/remove/count
	CHECK(factory_add_logistics(handle, 0, 0, 0, 0, 1)); // Sorter, face Est
	CHECK(factory_logistics_count(handle) == 1);
	CHECK(!factory_add_logistics(handle, 0, 0, 0, 9, 0)); // type invalide
	CHECK(factory_remove_logistics(handle, 0, 0, 0));
	CHECK(factory_logistics_count(handle) == 0);
	CHECK(!factory_remove_logistics(handle, 0, 0, 0)); // déjà retiré

	// Configuration trieur : filtre AllowList + mapping
	CHECK(factory_add_logistics(handle, 5, 0, 5, 0, 0)); // Sorter
	const uint16_t filter_ids[2] = {10, 2}; // minerai, charbon
	CHECK(factory_set_sorter_filter(handle, 5, 0, 5, 2 /*AllowList*/,
			filter_ids, 2));
	CHECK(factory_set_sorter_mapping(handle, 5, 0, 5, 1, 0));
	CHECK(!factory_set_sorter_filter(handle, 99, 99, 99, 2, filter_ids, 2));

	// Configuration répartiteur : mode + priorités
	CHECK(factory_add_logistics(handle, 9, 0, 9, 2, 1)); // Splitter
	const uint8_t prios[4] = {0, 64, 128, 128};
	CHECK(factory_set_splitter_config(handle, 9, 0, 9, 1 /*Priority*/, prios));
	CHECK(!factory_set_splitter_config(handle, 9, 0, 9, 9, prios));

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — formspecs de configuration logistique",
		"[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	// Trieur : formspec de configuration (mode + filtres + mapping)
	CHECK(factory_add_logistics(handle, 0, 0, 0, 0, 1)); // Sorter
	const char *raw = factory_get_node_formspec(handle, 0, 0, 0,
			"factuanti:sorter");
	REQUIRE(raw != nullptr);
	const std::string fs(raw);
	CHECK(fs.find("Item Sorter") != std::string::npos);
	CHECK(fs.find("dropdown[0,0.8;4,0.5;sorter_mode;") != std::string::npos);
	CHECK(fs.find("filter0") != std::string::npos);
	CHECK(fs.find("sort_out2") != std::string::npos);
	CHECK(fs.find("button[0,6.0;8,0.8;apply_config;") != std::string::npos);

	// Soumission : AllowList avec minerai (index 2 = item_id 1)
	CHECK(factory_handle_formspec_submit(handle, 0, 0, 0,
			"sorter_mode=3\nfilter0=2\nfilter1=6\n"));

	// Répartiteur : formspec de configuration (mode + priorités)
	CHECK(factory_add_logistics(handle, 7, 0, 7, 2, 0)); // Splitter
	const char *raw2 = factory_get_node_formspec(handle, 7, 0, 7,
			"factuanti:splitter");
	REQUIRE(raw2 != nullptr);
	const std::string fs2(raw2);
	CHECK(fs2.find("Belt Splitter") != std::string::npos);
	CHECK(fs2.find("splitter_mode") != std::string::npos);
	CHECK(fs2.find("prio2") != std::string::npos);

	// Merger : pas de formspec (has_formspec=false)
	CHECK(factory_add_logistics(handle, 3, 0, 3, 1, 0));
	CHECK(factory_get_node_formspec(handle, 3, 0, 3, "factuanti:merger") ==
			nullptr);

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — soumission config trieur appliquée",
		"[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 0, y = 0, z = 0;
	CHECK(factory_add_logistics(handle, x, y, z, 0, 0)); // Sorter, avant Nord

	// Configuration via formspec submit: SortByType (mode 4) with two sort
	// mappings. Selections resolve to real item ids through the registry
	// sorted order (F03 §4), not the former dense "id = n-1" assumption.
	// This checks the submit applies without error — item routing itself is
	// covered by the Rust logistics tests (no pure-FFI belt item injection).
	CHECK(factory_handle_formspec_submit(handle, x, y, z,
			"sorter_mode=4\nsort_out0=2\nsort_out2=6\n"));

	// Le tri doit router : minerai → Nord (0,0,-1), charbon → Est (1,0,0)
	// (avant=Nord → out0=Nord, out2=Est). On injecte les items via le
	// chemin belt : belt amont pointant vers le trieur.
	// (Pas de FFI belt_push — on teste le routage via le benchmark-style :
	// add un belt n'existe pas en FFI pure sans position d'item ; on
	// vérifie plutôt que la config a été appliquée sans erreur — le
	// routage est couvert par les tests Rust.)
	CHECK(factory_remove_logistics(handle, x, y, z));

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — jalons de progression (phase 6)", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	std::unique_ptr<SimDeltaPod[]> buffer =
			std::make_unique<SimDeltaPod[]>(64);

	// Jalon BuildMachine : node construit → MilestoneReached (id 1,
	// Steam Power — condition BuildMachine("factuanti:steam_turbine"))
	factory_note_node_built(handle, "factuanti:steam_turbine");
	uint32_t n = factory_poll_deltas(handle, buffer.get(), 64);
	bool milestone_1 = false;
	std::string milestone_msg;
	for (uint32_t i = 0; i < n; i++) {
		if (buffer[i].delta_type == DTP_MILESTONE_REACHED) {
			const auto &mp = buffer[i].payload.milestone;
			if (mp.milestone_id == 1 && mp.message) {
				milestone_1 = true;
				milestone_msg = mp.message;
			}
		}
	}
	CHECK(milestone_1);
	CHECK(milestone_msg.find("Steam power online") != std::string::npos);

	// Pas de spam : un second poll ne redéclenche pas le jalon
	n = factory_poll_deltas(handle, buffer.get(), 64);
	for (uint32_t i = 0; i < n; i++)
		CHECK(buffer[i].delta_type != DTP_MILESTONE_REACHED);

	// Jalon DiscoverOre : minerai miné (charbon = id 2)
	factory_note_ore_mined(handle, 2);
	n = factory_poll_deltas(handle, buffer.get(), 64);
	bool milestone_0 = false;
	for (uint32_t i = 0; i < n; i++) {
		if (buffer[i].delta_type == DTP_MILESTONE_REACHED &&
				buffer[i].payload.milestone.milestone_id == 0)
			milestone_0 = true;
	}
	CHECK(milestone_0);

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — soumission formspec + sync inventoires", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	const int16_t x = 0, y = 0, z = 0;
	CHECK(factory_add_machine(handle, x, y, z, MTP_FURNACE));
	CHECK(factory_add_power_node(handle, x, y, z, 1, 100, 0, 128, 0));

	// Sync des inventoires depuis la "vue C++" : 10 minerai dans l'input
	SimItemStackPod input[2] = {{10, 10, 0}, {0, 0, 0}}; // 10 minerai (item_id 10)
	SimItemStackPod output[2] = {{0, 0, 0}, {0, 0, 0}};
	CHECK(factory_seed_machine_inventories_test_only(handle, x, y, z, input, 2, output, 2));

	// M0 (ceiling 1) so the submitted recipe passes the F10 U2 gate.
	factory_test_complete_milestone(handle, 0);
	// Soumission textlist : "CHG:1" (idx 1-based) → recette index 0
	// (ore → ingot) pour la furnace.
	CHECK(factory_handle_formspec_submit(handle, x, y, z, "recipe_list=CHG:1\n"));
	// Index hors liste des recettes furnace (seulement 0 et 1) → refus
	CHECK(!factory_handle_formspec_submit(handle, x, y, z, "recipe_list=CHG:99\n"));
	// Champ sans rapport → pas d'application (false), pas de crash
	CHECK(!factory_handle_formspec_submit(handle, x, y, z, "quit=true\n"));

	// 60 ticks → le cycle consomme le minerai sync et produit un lingot.
	// F04 step 12 : la production est prouvée par le payload du cycle — le
	// take_output per-machine (mutation directe du miroir hors batch) est
	// supprimé.
	{
		std::unique_ptr<SimDeltaPod[]> buffer =
				std::make_unique<SimDeltaPod[]>(256);
		bool produced_ingot = false;
		for (int i = 0; i < 60; i++) {
			factory_tick_blocking(handle);
			const uint32_t n = factory_poll_deltas(handle, buffer.get(), 256);
			for (uint32_t j = 0; j < n; j++)
				if (buffer[j].delta_type == DTP_CYCLE_COMPLETE &&
						buffer[j].payload.cycle.output_item_0 == 20)
					produced_ingot = true;
		}
		CHECK(produced_ingot);
	}

	// Sync vide → inventoires vidés côté Rust (la sync native→miroir est
	// prouvée par son retour ; la lecture du miroir via take_output est
	// supprimée — F04 step 12).
	SimItemStackPod empty[1] = {{0, 0, 0}};
	CHECK(factory_seed_machine_inventories_test_only(handle, x, y, z, empty, 1, empty, 1));

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — belts via FFI brute", "[factuanti]")
{
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	CHECK(factory_add_belt(handle, 0, 0, 0, 1, 8));
	CHECK(factory_belt_count(handle) == 1);
	CHECK(factory_remove_belt(handle, 0, 0, 0));
	CHECK(factory_belt_count(handle) == 0);
	CHECK(!factory_remove_belt(handle, 0, 0, 0)); // déjà retiré

	factory_destroy(handle);
}

// === Benchmark (critère de sortie phase 2) =================================
// Tagué [benchmark] : exclu des runs "[factuanti]" par défaut.
// Lancer explicitement : ./factuantiserver --run-tests "[benchmark]"

TEST_CASE("Factuanti: benchmark 1000 machines < 50ms par tick", "[benchmark]")
{
	// 1000 furnaces alimentées, 100 ticks synchrones.
	// Critère du plan : moins de 50ms par tick.
	const double seconds_per_tick =
			factory_benchmark_machines(1000, 100);
	INFO("benchmark: " + std::to_string(seconds_per_tick * 1000.0) +
			" ms/tick pour 1000 machines");
	CHECK(seconds_per_tick > 0.0);
	CHECK(seconds_per_tick < 0.05);
}

TEST_CASE("Factuanti: benchmark 10000 belts actifs < 50ms par tick",
		"[benchmark]")
{
	// 10000 belts en anneau avec des items qui circulent, 100 ticks.
	// Critère du plan : TPS stable (budget 50ms/tick à 20 TPS).
	const double seconds_per_tick =
			factory_benchmark_belts(10000, 100);
	INFO("benchmark: " + std::to_string(seconds_per_tick * 1000.0) +
			" ms/tick pour 10000 belts actifs");
	CHECK(seconds_per_tick > 0.0);
	CHECK(seconds_per_tick < 0.05);
}

TEST_CASE("Factuanti: benchmark 1000 nodes électriques, reconstruction < 10ms",
		"[benchmark]")
{
	// Critère de sortie phase 4 : reconstruction BFS < 10ms pour 1000 nodes.
	const double ms = factory_benchmark_power(1000);
	INFO("benchmark: " + std::to_string(ms) + " ms pour reconstruire 1000 reseaux");
	CHECK(ms > 0.0);
	CHECK(ms < 10.0);
}

TEST_CASE("Factuanti: benchmark 1000 nodes de fluides < 10ms par tick",
		"[benchmark]")
{
	// Critère de sortie phase 4b : tick < 10ms pour 1000 nodes de fluides.
	const double seconds_per_tick = factory_benchmark_fluids(1000, 100);
	INFO("benchmark: " + std::to_string(seconds_per_tick * 1000.0) +
			" ms/tick pour 1000 nodes de fluides");
	CHECK(seconds_per_tick > 0.0);
	CHECK(seconds_per_tick < 0.01);
}

TEST_CASE("Factuanti: benchmark 1000 nodes logistiques < 5ms par tick",
		"[benchmark]")
{
	// Critère de sortie phase 5b : tick < 5ms pour 1000 nodes logistiques
	// actifs (buffers remplis).
	const double seconds_per_tick = factory_benchmark_logistics(1000, 100);
	INFO("benchmark: " + std::to_string(seconds_per_tick * 1000.0) +
			" ms/tick pour 1000 nodes logistiques actifs");
	CHECK(seconds_per_tick > 0.0);
	CHECK(seconds_per_tick < 0.005);
}

// === Phase 6b : gisements de ressources =====================================

TEST_CASE("Factuanti: pureté déterministe des gisements", "[factuanti]")
{
	const v3s16 pos(100, -50, 200);
	// Same seed/position/ore -> same purity (deterministic generation).
	const u8 p1 = factuanti::computeOrePurity(12345, pos, "factuanti:ore_iron");
	const u8 p2 = factuanti::computeOrePurity(12345, pos, "factuanti:ore_iron");
	CHECK(p1 == p2);
	const bool valid_grade = p1 == 25 || p1 == 50 || p1 == 75 || p1 == 100;
	CHECK(valid_grade);

	// The hash must not be constant: at least one neighbouring position
	// draws a different grade.
	bool any_different = false;
	for (int x = 0; x < 64 && !any_different; x++) {
		if (factuanti::computeOrePurity(12345, v3s16(x, -50, 200),
				"factuanti:ore_iron") != p1)
			any_different = true;
	}
	CHECK(any_different);

	// Unknown ore falls back to the normal grade.
	CHECK(factuanti::computeOrePurity(1, pos, "factuanti:ore_unknown") == 50);
}

TEST_CASE("Factuanti: item brut selon la pureté du gisement", "[factuanti]")
{
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_iron", 50) ==
			"factuanti:raw_iron_ore_normal");
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_iron", 100) ==
			"factuanti:iron_ore");
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_iron", 75) ==
			"factuanti:raw_iron_ore_rich");
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_coal", 25) ==
			"factuanti:raw_coal_impure");
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_uranium", 75) ==
			"factuanti:raw_uranium_ore_rich");
	CHECK(factuanti::oreNameToRawItemName("factuanti:ore_unknown", 50).empty());

	CHECK(factuanti::isOreNodeName("factuanti:ore_iron"));
	CHECK(!factuanti::isOreNodeName("factuanti:stone"));
	CHECK(!factuanti::isOreNodeName("factuanti:ore_"));
}

// F07/6b.2 — conservative manual digging planner through the Rust FFI bridge.
// The decision rules themselves are unit-tested in Rust (content/ores.rs);
// this verifies the C++<->Rust boundary returns the correct plan and raw item
// names. decision codes: 0 = NotAnOre, 1 = Extract, 2 = RefuseInventoryFull,
// 3 = RefusedEmpty (see OreDigPlanPod in ore_registration.h).
TEST_CASE("Factuanti: FFI — conservative manual digging plan (F07/6b.2)",
		"[factuanti]")
{
	// The unit count is owned by the Rust content authority.
	CHECK(factory_ore_manual_dig_units() == 1);

	// A non-deposit node never uses the conservative path.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(100, 50,
				"factuanti:stone", true);
		CHECK(plan.decision == 0); // NotAnOre
	}

	// An initialized-zero counter is exhausted: refuse, mutate nothing.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(0, 50,
				"factuanti:ore_coal", true);
		CHECK(plan.decision == 3); // RefusedEmpty
		CHECK(plan.exhausts == false);
	}

	// The full yield does not fit: refuse before any mutation.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(100, 50,
				"factuanti:ore_coal", false);
		CHECK(plan.decision == 2); // RefuseInventoryFull
		CHECK(plan.new_remaining == 0); // untouched
		CHECK(plan.exhausts == false);
	}

	// Partial extraction: one unit withdrawn, node kept.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(100, 75,
				"factuanti:ore_iron", true);
		CHECK(plan.decision == 1); // Extract
		CHECK(plan.new_remaining == 99);
		CHECK(plan.exhausts == false);
	}

	// Exhaustion: the last unit withdraws and the node becomes stone.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(1, 100,
				"factuanti:ore_uranium", true);
		CHECK(plan.decision == 1); // Extract
		CHECK(plan.new_remaining == 0);
		CHECK(plan.exhausts == true);
	}

	// A deposit without a raw mapping is refused rather than guessed.
	{
		const OreDigPlanPod plan = factory_plan_manual_dig(10, 50,
				"factuanti:ore_future", true);
		CHECK(plan.decision == 3); // RefusedEmpty
	}

	// The raw item name (separate FFI string query) maps every grade.
	{
		auto raw = [](const char *ore, uint8_t purity) {
			const char *s = factory_ore_raw_item_name(ore, purity);
			return s ? std::string(s) : std::string();
		};
		CHECK(raw("factuanti:ore_coal", 25) == "factuanti:raw_coal_impure");
		CHECK(raw("factuanti:ore_coal", 50) == "factuanti:raw_coal_normal");
		CHECK(raw("factuanti:ore_coal", 75) == "factuanti:raw_coal_rich");
		CHECK(raw("factuanti:ore_coal", 100) == "factuanti:coal");
		CHECK(raw("factuanti:ore_future", 50).empty());
	}
}

TEST_CASE("Factuanti: registerOreDeposits (mapgen C++)", "[factuanti]")
{
	IWritableItemDefManager *itemdef = createItemDefManager();
	NodeDefManager *nodedef = createNodeDefManager();
	REQUIRE(itemdef);
	REQUIRE(nodedef);

	factuanti::registerNodesFromRust(nodedef, itemdef);
	nodedef->updateAliases(itemdef);
	nodedef->setNodeRegistrationStatus(true);

	// OreManager(nullptr) is enough: registerOreDeposits resolves node
	// names through the passed nodedef, not through the manager's ndef.
	OreManager oremgr(nullptr);
	const u32 count = factuanti::registerOreDeposits(nodedef, &oremgr);
	CHECK(count == 8);
	CHECK(oremgr.getNumObjects() == 8);

	// The coal deposit resolves to its node and is placed inside stone.
	Ore *ore = static_cast<Ore *>(oremgr.getRaw(0));
	REQUIRE(ore != nullptr);
	CHECK(ore->c_ore == nodedef->getId("factuanti:ore_coal"));
	REQUIRE(ore->c_wherein.size() == 1);
	CHECK(ore->c_wherein[0] == nodedef->getId("factuanti:stone"));
	CHECK(ore->y_min == -200);
	CHECK(ore->y_max == -5);

	// The uranium deposit is the deepest and rarest.
	Ore *uranium = static_cast<Ore *>(oremgr.getRaw(7));
	REQUIRE(uranium != nullptr);
	CHECK(uranium->c_ore == nodedef->getId("factuanti:ore_uranium"));
	CHECK(uranium->y_min == -1500);
	CHECK(uranium->clust_scarcity > ore->clust_scarcity);

	delete itemdef;
	delete nodedef;
}

// === F08 persistence FFI (snapshot/journal lifecycle, batch substrate) =====
//
// Includes required by the persistence tests below.
#include "factuanti/factory_persistence.h"

#include <cmath>
#include <cstring>
#include <filesystem>
#include <string>
#include <unistd.h>

//
// The ABI mirrors of factory_persistence.h are pinned below; the tests drive
// the guarded FFI boundaries directly (no engine in these cases — the
// engine-backed adapter paths ride the F09 stock-client harness).

static_assert(sizeof(FactoryRawNodePod) == 8, "ABI: FactoryRawNodePod");
static_assert(sizeof(FactoryRawMetaPod) == 32, "ABI: FactoryRawMetaPod");
static_assert(sizeof(FactoryRawSlotPod) == 16, "ABI: FactoryRawSlotPod");
static_assert(sizeof(FactoryRawListPod) == 32, "ABI: FactoryRawListPod");
static_assert(sizeof(FactoryRawMapBlockPod) == 48,
		"ABI: FactoryRawMapBlockPod");
static_assert(sizeof(FactoryRawPlayerPod) == 16, "ABI: FactoryRawPlayerPod");
// F04 step 11: the transfer fields (intent id u64 at the 8-aligned tail)
// grew the op POD from 116 to 144 bytes.
// F02 step 6: the formspec-submit fields buffer (256 bytes + length) grew
// the op POD from 144 to 408 bytes.
static_assert(sizeof(FactoryBatchOpPod) == 408, "ABI: FactoryBatchOpPod");
static_assert(alignof(FactoryBatchOpPod) == 8, "ABI: FactoryBatchOpPod align");
static_assert(sizeof(FactoryTransferResultPod) == 16,
		"ABI: FactoryTransferResultPod");
static_assert(alignof(FactoryTransferResultPod) == 8,
		"ABI: FactoryTransferResultPod align");
	static_assert(sizeof(FactoryInvWritePod) == 36, "ABI: FactoryInvWritePod");
 	static_assert(sizeof(FactoryMetaWritePod) == 64, "ABI: FactoryMetaWritePod");
	static_assert(sizeof(FactoryPlayerWritePod) == 100, "ABI: FactoryPlayerWritePod");
	static_assert(sizeof(FactoryStoreRefPod) == 104, "ABI: FactoryStoreRefPod");
	static_assert(sizeof(FactoryBatchPrepareOutPod) == 128,
		"ABI: FactoryBatchPrepareOutPod");
static_assert(sizeof(FactoryRecoverOutPod) == 88, "ABI: FactoryRecoverOutPod");
static_assert(sizeof(FactoryPersistenceStatusPod) == 40,
		"ABI: FactoryPersistenceStatusPod");

namespace {

/// A unique temporary world directory per test, removed on scope exit.
struct TempWorld {
	std::string path;

	explicit TempWorld(const std::string &tag)
	{
		path = "/tmp/factuanti_f08_test_" + tag + "_" +
				std::to_string(::getpid());
		std::filesystem::remove_all(path);
		std::filesystem::create_directories(path);
	}

	~TempWorld() { std::filesystem::remove_all(path); }

	TempWorld(const TempWorld &) = delete;
	TempWorld &operator=(const TempWorld &) = delete;
};

/// The synthetic native store for the batch test: the machine's block store
/// with an input list holding one iron ore (the recipe-0 pre-state). The
/// buffers are static so the out POD's pointers stay valid for the whole
/// synchronous FFI call (the provider contract).
struct SyntheticStore {
	std::vector<uint8_t> block_key;
	std::vector<uint8_t> input_key;
	std::vector<uint8_t> output_key;
	std::vector<FactoryRawSlotPod> input_slots;
	FactoryRawSlotPod empty_output_slot;
	FactoryRawListPod lists[2];
	FactoryRawMapBlockPod block_pod;

	void setup(const v3s16 &machine_pos)
	{
		// The map block store key: 12 bytes = 3 × i32 LE block coords.
		const int32_t bx = static_cast<int32_t>(
				std::floor(machine_pos.X / 16.0));
		const int32_t by = static_cast<int32_t>(
				std::floor(machine_pos.Y / 16.0));
		const int32_t bz = static_cast<int32_t>(
				std::floor(machine_pos.Z / 16.0));
		uint8_t key[12];
		std::memcpy(key, &bx, 4);
		std::memcpy(key + 4, &by, 4);
		std::memcpy(key + 8, &bz, 4);

		auto prefixed = [](const uint8_t *key12, const char *name) {
			std::vector<uint8_t> out(key12, key12 + 12);
			out.push_back(0x00);
			out.insert(out.end(), name, name + std::strlen(name));
			return out;
		};
		block_key.assign(key, key + 12);
		input_key = prefixed(key, "input");
		output_key = prefixed(key, "output");

		// One occupied input slot: (0, iron_ore=10, 1).
		input_slots.clear();
		input_slots.push_back(FactoryRawSlotPod{0, 10, 1, 0});
		empty_output_slot = FactoryRawSlotPod{0, 0, 0, 0};

		lists[0] = FactoryRawListPod{input_key.data(),
				static_cast<uint32_t>(input_key.size()), 4, 1,
				input_slots.data()};
		lists[1] = FactoryRawListPod{output_key.data(),
				static_cast<uint32_t>(output_key.size()), 4, 0, nullptr};
		block_pod = FactoryRawMapBlockPod{nullptr, 0, nullptr, 0, lists, 2};
	}

	/// The provider callback: serves only the synthetic block store.
	static uint8_t provide(uint32_t store_class, const uint8_t *key,
			uint32_t key_len, FactoryRawMapBlockPod *out_map,
			FactoryRawPlayerPod *out_player, void *user_data)
	{
		auto *self = static_cast<SyntheticStore *>(user_data);
		if (!self || store_class != 0 || !key) {
			return 0;
		}
		if (key_len != self->block_key.size() ||
				std::memcmp(self->block_key.data(), key, key_len) != 0) {
			// Only the synthetic block store exists.
			return 0;
		}
		*out_map = self->block_pod;
		return 1;
	}
};

} // namespace

TEST_CASE("Factuanti: FFI — persistence fresh + snapshot round-trip (F08)",
		"[factuanti]")
{
	TempWorld world("snapshot");
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);

	CHECK(factory_persistence_init(handle, world.path.c_str()) != 0);

	// Fresh recovery on the empty world.
	FactoryRecoverOutPod rec;
	std::memset(&rec, 0, sizeof(rec));
	CHECK(factory_persistence_recover(handle, 0, nullptr, nullptr,
			&rec) == 0);
	CHECK(rec.plan == 0); // fresh

	// Seed a furnace with recipe 0 (iron_ore → iron_ingot) + one input.
	// F04 step 12 : le put_input per-machine est supprimé — le seed passe
	// par la sync native→miroir.
	const int16_t X = 3, Y = 64, Z = -5;
	CHECK(factory_add_machine(handle, X, Y, Z, MTP_FURNACE));
	// M0 (ceiling 1) so recipe 0 passes the F10 U2 selection gate.
	factory_test_complete_milestone(handle, 0);
	CHECK(factory_set_recipe(handle, X, Y, Z, 0));
	{
		SimItemStackPod in_buf[1] = {{10, 1, 0}}; // iron_ore ×1
		SimItemStackPod out_buf[1] = {{0, 0, 0}};
		CHECK(factory_seed_machine_inventories_test_only(handle, X, Y, Z, in_buf, 1,
				out_buf, 0));
	}

	// Save a snapshot.
	uint64_t snapshot_id = 0;
	CHECK(factory_persistence_save_snapshot(handle, &snapshot_id) == 0);
	CHECK(snapshot_id == 1);
	CHECK(std::filesystem::exists(	world.path + "/factuanti.db"));

	factory_destroy(handle);

	// Restart: a fresh handle over the same world loads the snapshot.
	FactoryHandle *handle2 = factory_init();
	REQUIRE(handle2 != nullptr);
	CHECK(factory_persistence_init(handle2, world.path.c_str()) != 0);
	FactoryRecoverOutPod rec2;
	std::memset(&rec2, 0, sizeof(rec2));
	CHECK(factory_persistence_recover(handle2, 1, nullptr, nullptr,
			&rec2) == 0);
	CHECK(rec2.plan == 1); // loaded
	CHECK(rec2.machines_created == 1);

	factory_destroy(handle2);
}

TEST_CASE("Factuanti: FFI — legacy world quarantines read-only (F08)",
		"[factuanti]")
{
	TempWorld world("legacy");
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);
	CHECK(factory_persistence_init(handle, world.path.c_str()) != 0);

	// An existing world without Rust files quarantines (§6.1).
	FactoryRecoverOutPod rec;
	std::memset(&rec, 0, sizeof(rec));
	CHECK(factory_persistence_recover(handle, 1, nullptr, nullptr,
			&rec) == 0);
	CHECK(rec.plan == 3);
	CHECK(rec.quarantine_reason == 8); // LegacyWorldNoRustState

	// Every mutator refuses explicitly.
	uint64_t snapshot_id = 0;
	CHECK(factory_persistence_save_snapshot(handle, &snapshot_id) == 3);

	FactoryPersistenceStatusPod status;
	std::memset(&status, 0, sizeof(status));
	CHECK(factory_persistence_status(handle, &status) == 0);
	CHECK(status.read_only == 1);

	// No files were created by the quarantined recovery.
	CHECK(!std::filesystem::exists(	world.path + "/factuanti.db"));
	CHECK(!std::filesystem::exists(world.path +
			"/factuanti_journal.log"));

	factory_destroy(handle);
}

TEST_CASE("Factuanti: FFI — batch prepare/commit (F08/F04 substrate)",
		"[factuanti]")
{
	TempWorld world("batch");
	FactoryHandle *handle = factory_init();
	REQUIRE(handle != nullptr);
	CHECK(factory_persistence_init(handle, world.path.c_str()) != 0);

	FactoryRecoverOutPod rec;
	std::memset(&rec, 0, sizeof(rec));
	CHECK(factory_persistence_recover(handle, 0, nullptr, nullptr,
			&rec) == 0);
	CHECK(rec.plan == 0);

	// Seed the furnace + recipe + input (recipe 0: 1 iron_ore → 1 ingot).
	// F04 step 12 : le put_input per-machine est supprimé — le seed passe
	// par la sync native→miroir.
	const int16_t X = 3, Y = 64, Z = -5;
	CHECK(factory_add_machine(handle, X, Y, Z, MTP_FURNACE));
	// The furnace draws grid power (phase 4): generator at its position,
	// else the cycle dry-run refuses NoPower (same pattern as the cycle test).
	CHECK(factory_add_power_node(handle, X, Y, Z, 1 /*Generator*/, 100, 0, 128, 0));
	// M0 (ceiling 1) so recipe 0 passes the F10 U2 selection gate.
	factory_test_complete_milestone(handle, 0);
	CHECK(factory_set_recipe(handle, X, Y, Z, 0));
	{
		SimItemStackPod in_buf[1] = {{10, 1, 0}}; // iron_ore ×1
		SimItemStackPod out_buf[1] = {{0, 0, 0}};
		CHECK(factory_seed_machine_inventories_test_only(handle, X, Y, Z, in_buf, 1,
				out_buf, 0));
	}

	// The synthetic native pre-state of the machine's block store.
	SyntheticStore store;
	store.setup(v3s16(X, Y, Z));

	// The provider answers its own block key (isolation check).
	{
		const int32_t bx = static_cast<int32_t>(std::floor(X / 16.0));
		const int32_t by = static_cast<int32_t>(std::floor(Y / 16.0));
		const int32_t bz = static_cast<int32_t>(std::floor(Z / 16.0));
		uint8_t key[12];
		std::memcpy(key, &bx, 4);
		std::memcpy(key + 4, &by, 4);
		std::memcpy(key + 8, &bz, 4);
		FactoryRawMapBlockPod probe_out;
		FactoryRawPlayerPod probe_player;
		std::memset(&probe_out, 0, sizeof(probe_out));
		std::memset(&probe_player, 0, sizeof(probe_player));
		const uint8_t ok = SyntheticStore::provide(0, key, 12, &probe_out,
				&probe_player, &store);
		CHECK(ok == 1);
		CHECK(probe_out.list_count == 2);
	}

	// Prepare the drained batch: one cycle-complete hint. The batch runs
	// inside one F04 write transaction (prepare -> commit); the guard is
	// opened on this thread.
	CHECK(factory_write_transaction_begin(handle));

	FactoryBatchOpPod op;
	std::memset(&op, 0, sizeof(op));
	op.kind = 1; // OP_KIND_CYCLE_COMPLETE
	op.x = X;
	op.y = Y;
	op.z = Z;

	std::vector<FactoryStoreRefPod> stores(8);
	std::vector<FactoryInvWritePod> writes(64);
	FactoryBatchPrepareOutPod out;
	std::memset(&out, 0, sizeof(out));
	out.stores = stores.data();
	out.stores_cap = static_cast<uint32_t>(stores.size());
	out.writes = writes.data();
	out.writes_cap = static_cast<uint32_t>(writes.size());

	CHECK(factory_batch_prepare_locked(handle, &op, 1,
			SyntheticStore::provide, &store, &out) == 0);
	CHECK(out.status == 0);
	CHECK(out.store_count == 1);
	CHECK(out.write_count == 8); // 4 input + 4 output slot writes

	// The apply plan carries the validated poststate: the output write
	// produces one ingot.
	bool saw_output = false;
	for (uint32_t i = 0; i < out.write_count; ++i) {
		const std::string name(
				reinterpret_cast<const char *>(writes[i].list_name),
				strnlen(reinterpret_cast<const char *>(
						writes[i].list_name),
						sizeof(writes[i].list_name)));
		if (name == "output" && writes[i].item_id == 20 &&
				writes[i].count == 1) {
			saw_output = true;
		}
	}
	CHECK(saw_output);

	// The prepared record is durable before the commit (§5 step 4).
	CHECK(std::filesystem::exists(
			world.path + "/factuanti_journal.log"));

	// Commit-time CAS revalidation: the synthetic store is untouched, so every
	// recorded preimage still matches.
	CHECK(factory_batch_verify_preimages_locked(handle,
			SyntheticStore::provide, &store) == 0);

	// Commit (sole close path): the simulation applies the batch delta.
	CHECK(factory_batch_commit_locked(handle, out.batch_id) == 0);

	// F04 step 12 : la production est prouvée par le write plan ci-dessus
	// (output item 20 ×1) — le take_output per-machine (lecture directe du
	// miroir) est supprimé ; la réconciliation du miroir au commit est couverte
	// par les tests FFI batch Rust.

	// Close the write transaction (reverse lock order).
	CHECK(factory_write_transaction_end(handle));

	factory_destroy(handle);
}

// F02: the inventory-edit veto POD mirrors the Rust #[repr(C)] layout.
static_assert(sizeof(FactoryInventoryVetoPod) == 36,
		"ABI: FactoryInventoryVetoPod");
static_assert(alignof(FactoryInventoryVetoPod) == 4,
		"ABI: FactoryInventoryVetoPod align");

TEST_CASE("Factuanti: F02 — stampFormspecVersion (v1 tag)", "[factuanti]")
{
	// Prepend when no tag is present.
	CHECK(factuanti::stampFormspecVersion("size[8,9]") ==
			"formspec_version[1]size[8,9]");
	// An existing leading tag is replaced (any version).
	CHECK(factuanti::stampFormspecVersion("formspec_version[3]size[8,9]") ==
			"formspec_version[1]size[8,9]");
	// Idempotent reapplication.
	const std::string stamped =
			factuanti::stampFormspecVersion("size[8,9]");
	CHECK(factuanti::stampFormspecVersion(stamped) == stamped);
	// A box[] body stays byte-identical apart from the tag (v1 validity).
	const std::string body = "box[0,0;1,1;#333]";
	CHECK(factuanti::stampFormspecVersion(body) ==
			"formspec_version[1]" + body);
	// Empty input stays empty.
	CHECK(factuanti::stampFormspecVersion("").empty());
}

TEST_CASE("Factuanti: F02 — inventory-edit veto (pre-apply, F02 step 5)",
		"[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	FactoryHandle *handle = bridge.getHandle();
	REQUIRE(handle != nullptr);

	// A machine at (0, 0, 0): its nodemeta lists are the Factuanti surface.
	const v3s16 machine_pos(0, 0, 0);
	REQUIRE(factory_add_machine(handle, machine_pos.X, machine_pos.Y,
			machine_pos.Z, MTP_FURNACE));

	// Destination write into "output": DENIED (players never write output).
	{
		IMoveAction action;
		action.from_inv.setPlayer("p");
		action.from_list = "main";
		action.to_inv.setNodeMeta(machine_pos);
		action.to_list = "output";
		action.count = 1;
		CHECK(!factuanti::vetoInventoryAction(&bridge, &action));
	}
	// Destination write into "input": allowed (engine merge semantics).
	{
		IMoveAction action;
		action.from_inv.setPlayer("p");
		action.from_list = "main";
		action.to_inv.setNodeMeta(machine_pos);
		action.to_list = "input";
		action.count = 1;
		CHECK(factuanti::vetoInventoryAction(&bridge, &action));
	}
	// Source take from "output": allowed.
	{
		IMoveAction action;
		action.from_inv.setNodeMeta(machine_pos);
		action.from_list = "output";
		action.to_inv.setPlayer("p");
		action.to_list = "main";
		action.count = 1;
		CHECK(factuanti::vetoInventoryAction(&bridge, &action));
	}
	// A position that is not a Factuanti machine: allowed (engine-owned).
	{
		IMoveAction action;
		action.from_inv.setPlayer("p");
		action.from_list = "main";
		action.to_inv.setNodeMeta(v3s16(42, 7, -3));
		action.to_list = "output";
		action.count = 1;
		CHECK(factuanti::vetoInventoryAction(&bridge, &action));
	}
	// An action without any NODEMETA location: allowed (no Factuanti
	// surface — player-to-player moves never reach Rust).
	{
		IMoveAction action;
		action.from_inv.setPlayer("a");
		action.from_list = "main";
		action.to_inv.setPlayer("b");
		action.to_list = "main";
		action.count = 1;
		CHECK(factuanti::vetoInventoryAction(&bridge, &action));
	}
	// A drop from a machine output list: allowed (taking out).
	{
		IDropAction action;
		action.from_inv.setNodeMeta(machine_pos);
		action.from_list = "output";
		action.count = 1;
		CHECK(factuanti::vetoInventoryAction(&bridge, &action));
	}
}

// === F04 step 10: generic container metadata (chest conservation fix) =======

namespace {

/// Minimal in-memory Map with on-demand blank-block creation — the unit-test
/// environment has no engine ServerMap. Same pattern as benchmark_map.cpp:
/// sectors are keyed by block coordinates (floor(p/16)), blocks by the
/// block-space Y, exactly like Map::setNode/getNodeMetadata resolve them.
class TestMap : public Map {
public:
	explicit TestMap(IGameDef *gamedef) : Map(gamedef) {}

	MapBlock *createBlockAt(v3s16 p)
	{
		const v3s16 blockpos = getNodeBlockPos(p);
		const v2s16 p2d(blockpos.X, blockpos.Z);
		MapSector *sector = getSectorNoGenerate(p2d);
		if (!sector) {
			sector = new MapSector(this, p2d, m_gamedef);
			m_sectors[p2d] = sector;
		}
		MapBlock *block = sector->getBlockNoCreateNoEx(blockpos.Y);
		if (block)
			return block;
		return sector->createBlankBlock(blockpos.Y);
	}
};

/// Reads a repository source file resolved from this test file's
/// compile-time location (__FILE__ is the absolute path of
/// .../src/test/test_factuanti.cpp; the repo root is two levels up).
/// Returns an empty string when the file cannot be located/read.
std::string readRepoSource(const std::string &relative_path)
{
	const std::string here(__FILE__);
	static const std::string marker = "/src/test/test_factuanti.cpp";
	const size_t cut = here.rfind(marker);
	if (cut == std::string::npos)
		return std::string();
	std::ifstream in(here.substr(0, cut) + relative_path);
	if (!in.is_open())
		return std::string();
	std::ostringstream ss;
	ss << in.rdbuf();
	return ss.str();
}

int countOccurrences(const std::string &haystack, const std::string &needle)
{
	int n = 0;
	size_t pos = 0;
	while ((pos = haystack.find(needle, pos)) != std::string::npos) {
		++n;
		pos += needle.size();
	}
	return n;
}

} // namespace

TEST_CASE("Factuanti: F04 step 10 — chest gets real 8+8 lists through the "
		"generic container storage path", "[factuanti]")
{
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);

	// The regression case: factuanti:chest carries NO factory group (the
	// old group branches in onMapEditEvent could never see it) ...
	const content_t chest_id = nodedef->getId("factuanti:chest");
	REQUIRE(chest_id != CONTENT_IGNORE);
	const ContentFeatures &chest_features = nodedef->get(chest_id);
	CHECK(itemgroup_get(chest_features.groups, "factory_machine") == 0);
	CHECK(itemgroup_get(chest_features.groups, "factory_belt") == 0);
	CHECK(itemgroup_get(chest_features.groups, "factory_power") == 0);
	CHECK(itemgroup_get(chest_features.groups, "factory_fluid") == 0);
	CHECK(itemgroup_get(chest_features.groups, "factory_logistics") == 0);

	// ... but the Rust registry marks it has_inventory: the generic gate
	// fires exactly where the group branches could not.
	const NodeRegInfoPod reginfo =
			factory_node_registration_info("factuanti:chest");
	CHECK(reginfo.has_inventory);

	TestMap map(&gamedef);
	const v3s16 pos(9, 3, 9);
	map.createBlockAt(pos);
	map.setNode(pos, MapNode(chest_id));

	factuanti::storeNodeContainerMetadata(map, pos, "factuanti:chest",
			itemdef);

	NodeMetadata *meta = map.getNodeMetadata(pos);
	REQUIRE(meta != nullptr);
	// The server-formspec marker rides the chest meta (createMachineMetadata
	// writes it for every has_formspec node).
	CHECK(meta->getString("formspec_type") == "factory_machine");
	Inventory *inv = meta->getInventory();
	REQUIRE(inv != nullptr);
	InventoryList *input = inv->getList("input");
	InventoryList *output = inv->getList("output");
	REQUIRE(input != nullptr);
	REQUIRE(output != nullptr);
	CHECK(input->getSize() == 8);
	CHECK(output->getSize() == 8);

	// Idempotent: a second storage call does not duplicate the lists.
	factuanti::storeNodeContainerMetadata(map, pos, "factuanti:chest",
			itemdef);
	CHECK(inv->getList("input")->getSize() == 8);
	CHECK(inv->getList("output")->getSize() == 8);
	CHECK(inv->getLists().size() == 2);

	// A non-inventory node gets no metadata through the generic path.
	const v3s16 stone_pos(25, 3, 25);
	map.createBlockAt(stone_pos);
	map.setNode(stone_pos,
			MapNode(nodedef->getId("factuanti:stone")));
	factuanti::storeNodeContainerMetadata(map, stone_pos,
			"factuanti:stone", itemdef);
	CHECK(map.getNodeMetadata(stone_pos) == nullptr);
}

TEST_CASE("Factuanti: meta-formspec write — the stock right-click mechanism",
		"[factuanti]")
{
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);

	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	FactoryHandle *handle = bridge.getHandle();

	TestMap map(&gamedef);

	// A machine node: the refresh writes the stamped Rust form into the
	// node meta — the client's stock right-click path opens it (the vanilla
	// chest mechanism).
	const v3s16 furn_pos(5, 3, 5);
	map.createBlockAt(furn_pos);
	map.setNode(furn_pos, MapNode(nodedef->getId("factuanti:furnace_mk1")));
	factuanti::storeNodeContainerMetadata(map, furn_pos,
			"factuanti:furnace_mk1", itemdef);
	CHECK(factory_add_machine(handle, furn_pos.X, furn_pos.Y, furn_pos.Z,
			MTP_FURNACE));
	factuanti::refreshNodeFormspecMeta(handle, map, furn_pos, nodedef,
			itemdef);
	NodeMetadata *meta = map.getNodeMetadata(furn_pos);
	REQUIRE(meta != nullptr);
	const std::string fs = meta->getString("formspec");
	CHECK(fs.compare(0, 19, "formspec_version[1]") == 0);
	CHECK(fs.find("list[nodemeta:") != std::string::npos);

	// A chest (container form, no machine record) gets its form too.
	const v3s16 chest_pos(7, 3, 7);
	map.createBlockAt(chest_pos);
	map.setNode(chest_pos, MapNode(nodedef->getId("factuanti:chest")));
	factuanti::storeNodeContainerMetadata(map, chest_pos, "factuanti:chest",
			itemdef);
	factuanti::refreshNodeFormspecMeta(handle, map, chest_pos, nodedef,
			itemdef);
	meta = map.getNodeMetadata(chest_pos);
	REQUIRE(meta != nullptr);
	CHECK(!meta->getString("formspec").empty());

	// A non-formspec node gets neither meta nor form.
	const v3s16 stone_pos(9, 3, 9);
	map.createBlockAt(stone_pos);
	map.setNode(stone_pos, MapNode(nodedef->getId("factuanti:stone")));
	factuanti::storeNodeContainerMetadata(map, stone_pos,
			"factuanti:stone", itemdef);
	factuanti::refreshNodeFormspecMeta(handle, map, stone_pos, nodedef,
			itemdef);
	CHECK(map.getNodeMetadata(stone_pos) == nullptr);
}

TEST_CASE("Factuanti: container mirror rebuild + chest lifecycle "
		"(Increment 1d, amendment A1)", "[factuanti]")
{
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);

	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	FactoryHandle *handle = bridge.getHandle();

	const v3s16 pos(9, 3, 9);
	TestMap map(&gamedef);
	map.createBlockAt(pos);
	map.setNode(pos, MapNode(nodedef->getId("factuanti:chest")));

	// The native mirror lists exist through the generic storage path.
	factuanti::storeNodeContainerMetadata(map, pos, "factuanti:chest",
			itemdef);
	NodeMetadata *meta = map.getNodeMetadata(pos);
	REQUIRE(meta != nullptr);
	Inventory *inv = meta->getInventory();
	REQUIRE(inv != nullptr);
	InventoryList *input = inv->getList("input");
	REQUIRE(input != nullptr);

	// Placement lifecycle: the Rust store is created (chest 8+8).
	bridge.onContainerNodePlaced(pos, "factuanti:chest");
	CHECK(bridge.containerAt(pos));
	FactoryContainerInfoPod info;
	CHECK(factory_container_info(handle, pos.X, pos.Y, pos.Z, &info));
	CHECK(info.list_count == 2);
	CHECK(info.sizes[0] == 8);
	CHECK(info.sizes[1] == 8);
	// Placement is once: a second create refuses (never double-stored).
	bridge.onContainerNodePlaced(pos, "factuanti:chest");
	CHECK(bridge.containerAt(pos));

	// Seed through the authority under the write transaction.
	CHECK(factory_write_transaction_begin(handle));
	FactoryContainerActionPod put;
	put.action = FACTUANTI_CONTAINER_ACTION_PUT;
	put.from_list = -1;
	put.from_slot = -1;
	put.to_list = 0;
	put.to_slot = 0;
	put.item_id = 2; // factuanti:coal (registry id)
	put.count = 5;
	put.wear = 0;
	FactoryContainerActionResultPod res;
	CHECK(bridge.applyContainerPlayerActionLocked(pos, "tester", put, res));
	CHECK(res.status == FACTUANTI_CONTAINER_STATUS_APPLIED);
	CHECK(res.moved == 5);
	CHECK(factory_write_transaction_end(handle));

	// The native mirror is untouched until a rebuild runs.
	CHECK(input->getItem(0).empty());

	// Rebuild: the native list carries the authoritative content. The read
	// entry is `_locked` — the rebuild runs inside the write transaction
	// (the production hooks: the post-commit batch rebuild and the 1f
	// player-action routing).
	CHECK(factory_write_transaction_begin(handle));
	REQUIRE(factuanti::rebuildContainerMirror(handle, map, pos, itemdef));
	CHECK(input->getItem(0).name == "factuanti:coal");
	CHECK(input->getItem(0).count == 5);

	// Idempotent: a second rebuild changes nothing.
	REQUIRE(factuanti::rebuildContainerMirror(handle, map, pos, itemdef));
	CHECK(input->getItem(0).count == 5);
	CHECK(factory_write_transaction_end(handle));

	// Guard discipline: without the write transaction the read entry fails
	// closed — the rebuild leaves the native lists untouched. A native-only
	// edit survives the refused rebuild and heals on the next committed one.
	input->changeItem(0, ItemStack());
	factuanti::rebuildContainerMirror(handle, map, pos, itemdef); // no tx
	CHECK(input->getItem(0).empty());
	CHECK(factory_write_transaction_begin(handle));
	REQUIRE(factuanti::rebuildContainerMirror(handle, map, pos, itemdef));
	CHECK(input->getItem(0).count == 5);
	CHECK(factory_write_transaction_end(handle));

	// Removal lifecycle: the store is gone; a rebuild without a store
	// fails closed and leaves the native lists untouched (transport,
	// never guessed).
	bridge.onContainerNodeRemoved(pos);
	CHECK(!bridge.containerAt(pos));
	CHECK(!factuanti::rebuildContainerMirror(handle, map, pos, itemdef));
}

TEST_CASE("Factuanti: player mirror helpers — bootstrap/rebuild/write-through "
		"(Increment 2b, amendment A2)", "[factuanti]")
{
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);
	factuanti::registerItemsFromRust(itemdef);

	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	FactoryHandle *handle = bridge.getHandle();

	// The native player inventory (the engine shape: main + craft).
	Inventory inv(itemdef);
	inv.addList("main", 4);
	inv.addList("craft", 2);
	InventoryList *main = inv.getList("main");
	REQUIRE(main != nullptr);
	// Native content: 3 coal in main[0] — the bootstrap seeds from here.
	main->changeItem(0, ItemStack("factuanti:coal", 3, 0, itemdef));

	// No store yet: the write-through is a no-op (nothing to sync).
	factuanti::pushPlayerListsToStore(handle, &inv, "alice");
	CHECK(!factory_player_inventory_at(handle, "alice"));

	// Bootstrap: the store is born from the CURRENT native state
	// (native == store at birth).
	REQUIRE(factuanti::bootstrapPlayerStore(handle, &inv, "alice"));
	CHECK(factory_player_inventory_at(handle, "alice"));
	// Idempotent: a second bootstrap never replaces the authority.
	CHECK(factuanti::bootstrapPlayerStore(handle, &inv, "alice"));

	// The store carries the seeded content (read under the transaction).
	CHECK(factory_write_transaction_begin(handle));
	std::vector<FactoryContainerSlotPod> slots(4);
	uint32_t n = factory_player_inventory_read_locked(handle, "alice",
			"main", slots.data(), 4);
	CHECK(n == 4);
	CHECK(slots[0].item_id == 2); // factuanti:coal (registry id)
	CHECK(slots[0].count == 3);
	CHECK(slots[1].item_id == 0); // the untouched slots stay empty
	CHECK(factory_write_transaction_end(handle));

	// Rebuild: the mirror is restored from the store (idempotent).
	CHECK(factory_write_transaction_begin(handle));
	REQUIRE(factuanti::rebuildPlayerMirror(handle, &inv, "alice", itemdef));
	CHECK(main->getItem(0).name == "factuanti:coal");
	CHECK(main->getItem(0).count == 3);
	CHECK(factory_write_transaction_end(handle));

	// Write-through: a native mutation (the Lua pickup path) reaches the
	// store — the authority never goes stale behind a native write.
	main->changeItem(1, ItemStack("factuanti:coal", 7, 0, itemdef));
	factuanti::pushPlayerListsToStore(handle, &inv, "alice");
	CHECK(factory_write_transaction_begin(handle));
	std::vector<FactoryContainerSlotPod> pushed(4);
	n = factory_player_inventory_read_locked(handle, "alice", "main",
			pushed.data(), 4);
	CHECK(n == 4);
	CHECK(pushed[0].count == 3);
	CHECK(pushed[1].item_id == 2);
	CHECK(pushed[1].count == 7);
	CHECK(factory_write_transaction_end(handle));

	// Guard discipline: without the write transaction the read entry fails
	// closed — the rebuild leaves the native lists untouched. A native-only
	// edit survives the refused rebuild and heals on the next allowed one.
	main->changeItem(0, ItemStack());
	factuanti::rebuildPlayerMirror(handle, &inv, "alice", itemdef); // no tx
	CHECK(main->getItem(0).empty());
	CHECK(factory_write_transaction_begin(handle));
	REQUIRE(factuanti::rebuildPlayerMirror(handle, &inv, "alice", itemdef));
	CHECK(main->getItem(0).count == 3); // healed from the store
	CHECK(factory_write_transaction_end(handle));

	// A list name outside the FFI buffer domain refuses the bootstrap
	// (fail closed — the player stays engine-owned, no half-born store).
	Inventory long_names(itemdef);
	long_names.addList("main", 2);
	long_names.addList("averylonglistname", 2); // > 15 chars
	CHECK(!factuanti::bootstrapPlayerStore(handle, &long_names, "bob"));
	CHECK(!factory_player_inventory_at(handle, "bob"));
}

TEST_CASE("Factuanti: Increment 2e — ItemStack <-> slot POD round-trips "
		"exhaustively over the registry", "[factuanti]")
{
	// Row: the representation boundary (engine ItemStack <-> authoritative
	// slot POD) is lossless over the WHOLE registry — every occupied id
	// round-trips name/count/wear through the production converters, the
	// derived stack limit is always in domain, and every fail-closed path
	// (registry-unknown name, out-of-domain POD fields, sparse-space gap id)
	// refuses instead of guessing.
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);
	factuanti::registerItemsFromRust(itemdef);

	// The id space is sparse (raw-ore variants and gangue live at high ids):
	// iterate the SPACE, not the entry count (which would truncate).
	const u32 id_space = factory_item_id_space();
	REQUIRE(id_space > 0);

	// Corner (count, wear) pairs: pristine, mid, and the u16 maxima on both
	// fields (the engine stack carries count/wear as u16; the POD fields are
	// u32 — every in-domain value must survive the boundary). TOOL stacks
	// are an exception the ENGINE makes: the ItemStack constructor clamps a
	// tool's count to 1 (inventory.cpp:38-39), so tools round-trip at
	// count=1 with every wear value (wear is never clamped).
	static const std::pair<u16, u16> plain_corners[] = {
			{1, 0}, {99, 12345}, {65535, 65535}};
	static const std::pair<u16, u16> tool_corners[] = {
			{1, 0}, {1, 12345}, {1, 65535}};

	u32 round_tripped = 0;
	u32 gaps = 0;
	uint16_t gap_id = 0;
	for (u32 id = 0; id < id_space; ++id) {
		const char *name = factory_item_name(static_cast<uint16_t>(id));
		if (!name || !name[0]) {
			// Gap id: 0 is the reserved empty sentinel; any other gap
			// exercises the fail-closed unknown-id path below.
			if (id != 0) {
				++gaps;
				if (!gap_id)
					gap_id = static_cast<uint16_t>(id);
			}
			continue;
		}
		const std::string item_name(name);
		const uint16_t uid = static_cast<uint16_t>(id);

		// The stack limit is derived from the registry, never fabricated
		// (F03): every real entry carries a limit in 1..=65535.
		const u32 stack_max = factory_item_stack_max(uid);
		CHECK((stack_max >= 1u && stack_max <= 65535u));

		const bool is_tool =
				itemdef->get(item_name).type == ITEM_TOOL;
		const std::pair<u16, u16> *corners =
				is_tool ? tool_corners : plain_corners;
		const size_t corner_count = is_tool ?
				sizeof(tool_corners) / sizeof(tool_corners[0]) :
				sizeof(plain_corners) / sizeof(plain_corners[0]);
		for (size_t ci = 0; ci < corner_count; ++ci) {
			const std::pair<u16, u16> &corner = corners[ci];
			// native -> POD: id, count and wear land in the domain fields.
			ItemStack original(item_name, corner.first, corner.second,
					itemdef);
			FactoryContainerSlotPod pod = {};
			REQUIRE(factuanti::slotPodFromStack(original, pod));
			CHECK(pod.item_id == uid);
			CHECK(pod.count == corner.first);
			CHECK(pod.wear == corner.second);
			// POD -> native: the same stack comes back, unchanged.
			ItemStack restored;
			REQUIRE(factuanti::stackFromSlotPod(pod, itemdef, restored));
			CHECK(restored.name == item_name);
			CHECK(restored.count == corner.first);
			CHECK(restored.wear == corner.second);
		}
		++round_tripped;
	}

	// A meaningful registry round-tripped, and the sparse space has gaps —
	// proving the iteration reached the fail-closed unknown-id path.
	CHECK(round_tripped > 0);
	CHECK(gaps > 0);
	CHECK(gap_id != 0);

	// The empty stack round-trips as the representable zero pod.
	ItemStack empty_stack;
	FactoryContainerSlotPod empty_pod = {};
	REQUIRE(factuanti::slotPodFromStack(empty_stack, empty_pod));
	CHECK(empty_pod.item_id == 0);
	CHECK(empty_pod.count == 0);
	CHECK(empty_pod.wear == 0);
	ItemStack from_empty;
	REQUIRE(factuanti::stackFromSlotPod(empty_pod, itemdef, from_empty));
	CHECK(from_empty.empty());

	// A pod with a nonzero id but zero count is an empty slot (the store
	// occupancy rule: item_id != 0 && count != 0).
	FactoryContainerSlotPod zero_count = {};
	zero_count.item_id = 2; // factuanti:coal
	zero_count.count = 0;
	zero_count.wear = 5;
	ItemStack from_zero_count;
	REQUIRE(factuanti::stackFromSlotPod(zero_count, itemdef,
			from_zero_count));
	CHECK(from_zero_count.empty());

	// Fail closed — a registry-unknown native stack never enters the POD.
	ItemStack unknown("factuanti:definitely_not_registered", 1, 0,
			itemdef);
	FactoryContainerSlotPod unknown_pod = {};
	CHECK(!factuanti::slotPodFromStack(unknown, unknown_pod));

	// Fail closed — out-of-domain POD fields and unknown ids never become a
	// native stack (the caller leaves the live slot untouched).
	ItemStack bad;
	FactoryContainerSlotPod bad_id = {};
	bad_id.item_id = 65536; // past the u16 registry domain
	bad_id.count = 1;
	CHECK(!factuanti::stackFromSlotPod(bad_id, itemdef, bad));
	FactoryContainerSlotPod bad_count = {};
	bad_count.item_id = 2;
	bad_count.count = 65536;
	CHECK(!factuanti::stackFromSlotPod(bad_count, itemdef, bad));
	FactoryContainerSlotPod bad_wear = {};
	bad_wear.item_id = 2;
	bad_wear.count = 1;
	bad_wear.wear = 65536;
	CHECK(!factuanti::stackFromSlotPod(bad_wear, itemdef, bad));
	FactoryContainerSlotPod gap_pod = {};
	gap_pod.item_id = gap_id; // a sparse-space gap: registry-unknown
	gap_pod.count = 1;
	CHECK(!factuanti::stackFromSlotPod(gap_pod, itemdef, bad));
}

TEST_CASE("Factuanti: Increment 2c — Rust-decided add adapter for the "
		"builtin pickup bridge (Q7)", "[factuanti]")
{
	// Row: the builtin pickup bridge (core.add_item_to_player) routes the
	// player main-list adds through the Rust store (Q7 adapter): the STORE
	// decides the mutation (the shared slot rules) and the mirror is rebuilt
	// from it. Every fallback (no store after the bootstrap attempt,
	// unrepresentable player, registry-unknown item, oversized add) leaves
	// the native state untouched for the engine path.
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);
	factuanti::registerItemsFromRust(itemdef);

	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());
	FactoryHandle *handle = bridge.getHandle();

	// --- add: the store decides (merge/first-empty) -----------------
	// No store yet: the first add boots the authority from the native state.
	Inventory inv(itemdef);
	inv.addList("main", 4);
	InventoryList *main = inv.getList("main");
	REQUIRE(main != nullptr);
	main->changeItem(0, ItemStack("factuanti:coal", 3, 0, itemdef));

	ItemStack leftover;
	REQUIRE(factuanti::routePlayerAddItem(handle, &inv, "alice", "main",
			ItemStack("factuanti:coal", 5, 0, itemdef), itemdef,
			leftover));
	CHECK(leftover.empty()); // everything fit (3 + 5 <= 999)
	CHECK(main->getItem(0).name == "factuanti:coal");
	CHECK(main->getItem(0).count == 8); // the mirror carries the merge
	// A new item goes to the first empty slot.
	REQUIRE(factuanti::routePlayerAddItem(handle, &inv, "alice", "main",
			ItemStack("factuanti:wood", 2, 0, itemdef), itemdef,
			leftover));
	CHECK(leftover.empty());
	CHECK(main->getItem(1).name == "factuanti:wood");
	CHECK(main->getItem(1).count == 2);
	// The store carries the same content.
	CHECK(factory_write_transaction_begin(handle));
	std::vector<FactoryContainerSlotPod> slots(4);
	uint32_t n = factory_player_inventory_read_locked(handle, "alice",
			"main", slots.data(), 4);
	CHECK(n == 4);
	CHECK(slots[0].item_id == 2); // factuanti:coal
	CHECK(slots[0].count == 8);
	CHECK(slots[1].item_id == 5); // factuanti:wood
	CHECK(slots[1].count == 2);
	CHECK(factory_write_transaction_end(handle));

	// Partial add: the input is NOT oversized (within the registry limit)
	// but the list cannot hold it all — the leftover is the shortfall, and
	// the ENGINE produces the same placement and leftover (the merge rule
	// coincides: room = limit - count).
	Inventory small_inv(itemdef);
	small_inv.addList("main", 1);
	InventoryList *small_main = small_inv.getList("main");
	small_main->changeItem(0, ItemStack("factuanti:coal", 900, 0, itemdef));
	ItemStack leftover3;
	REQUIRE(factuanti::routePlayerAddItem(handle, &small_inv, "bob", "main",
			ItemStack("factuanti:coal", 200, 0, itemdef), itemdef,
			leftover3));
	CHECK(leftover3.name == "factuanti:coal");
	CHECK(leftover3.count == 101); // 999 - 900 = 99 room; 200 - 99 = 101
	CHECK(small_main->getItem(0).count == 999);
	Inventory equiv(itemdef);
	equiv.addList("main", 1);
	equiv.getList("main")->changeItem(0,
			ItemStack("factuanti:coal", 900, 0, itemdef));
	ItemStack engine_leftover = equiv.getList("main")->addItem(
			ItemStack("factuanti:coal", 200, 0, itemdef));
	CHECK(engine_leftover.count == leftover3.count);
	CHECK(equiv.getList("main")->getItem(0).count ==
			small_main->getItem(0).count);

	// An OVERSIZED add (count above the registry limit): the engine places
	// the whole stack into an empty slot (uncapped), the store caps at the
	// limit — the adapter falls back so the engine keeps deciding.
	Inventory oversized_inv(itemdef);
	oversized_inv.addList("main", 1);
	ItemStack leftover4;
	CHECK(!factuanti::routePlayerAddItem(handle, &oversized_inv, "frank",
			"main", ItemStack("factuanti:coal", 65535, 0, itemdef),
			itemdef, leftover4));
	CHECK(oversized_inv.getList("main")->getItem(0).empty());

	// --- guards: an unrepresentable player never gets a store --------------
	Inventory eve_inv(itemdef);
	eve_inv.addList("main", 2);
	eve_inv.getList("main")->changeItem(0,
			ItemStack("default:dirt", 1, 0, itemdef));
	ItemStack leftover6;
	CHECK(!factuanti::routePlayerAddItem(handle, &eve_inv, "eve", "main",
			ItemStack("factuanti:coal", 1, 0, itemdef), itemdef,
			leftover6));
	CHECK(!factory_player_inventory_at(handle, "eve"));
	CHECK(eve_inv.getList("main")->getItem(0).name == "default:dirt");
}

TEST_CASE("Factuanti: F04 step 10 — delta-driven NODE_CHANGE placement "
		"cannot bypass generic storage", "[factuanti]")
{
	DummyGameDef gamedef;
	NodeDefManager *nodedef = gamedef.getWritableNodeDefManager();
	IWritableItemDefManager *itemdef = gamedef.getWritableItemDefManager();
	factuanti::registerNodesFromRust(nodedef, itemdef);

	TestMap map(&gamedef);

	// The delta path suppresses the Factuanti map-event hooks, so it must
	// run the generic container storage explicitly: a NODE_CHANGE-placed
	// chest gets the same real 8+8 lists as a player-placed one.
	const v3s16 pos(4, 8, -4);
	map.createBlockAt(pos);
	factuanti::applyNodeChangeDelta(map, &gamedef, pos,
			"factuanti:chest");

	CHECK(map.getNode(pos).getContent() == nodedef->getId("factuanti:chest"));
	NodeMetadata *meta = map.getNodeMetadata(pos);
	REQUIRE(meta != nullptr);
	Inventory *inv = meta->getInventory();
	REQUIRE(inv != nullptr);
	REQUIRE(inv->getList("input") != nullptr);
	REQUIRE(inv->getList("output") != nullptr);
	CHECK(inv->getList("input")->getSize() == 8);
	CHECK(inv->getList("output")->getSize() == 8);

	// An unknown node name is rejected without any mutation.
	const v3s16 bad_pos(5, 8, -4);
	map.createBlockAt(bad_pos);
	factuanti::applyNodeChangeDelta(map, &gamedef, bad_pos,
			"factuanti:nope");
	CHECK(map.getNode(bad_pos).getContent() == CONTENT_IGNORE);
	CHECK(map.getNodeMetadata(bad_pos) == nullptr);

	// A non-inventory Factuanti node placed via delta gets no metadata.
	const v3s16 stone_pos(6, 8, -4);
	map.createBlockAt(stone_pos);
	factuanti::applyNodeChangeDelta(map, &gamedef, stone_pos,
			"factuanti:stone");
	CHECK(map.getNode(stone_pos).getContent() ==
			nodedef->getId("factuanti:stone"));
	CHECK(map.getNodeMetadata(stone_pos) == nullptr);
}

TEST_CASE("Factuanti: F04 step 10 — exactly one generic storage call in the "
		"map-event path", "[factuanti]")
{
	// Structural proof: the map-event path has ONE generic container
	// storage call (the superseded per-group createMachineMetadata calls
	// are gone), and the delta-driven placement path invokes the same
	// helper explicitly.
	const std::string server_cpp = readRepoSource("/src/server.cpp");
	REQUIRE(!server_cpp.empty());
	CHECK(countOccurrences(server_cpp, "storeNodeContainerMetadata(") == 1);
	CHECK(countOccurrences(server_cpp, "createMachineMetadata(") == 0);

	const std::string bridge_cpp =
			readRepoSource("/src/factuanti/factory_bridge.cpp");
	REQUIRE(!bridge_cpp.empty());
	// The delta path (applyNodeChangeDelta) runs the storage explicitly.
	CHECK(countOccurrences(bridge_cpp, "storeNodeContainerMetadata(") >= 1);
}

TEST_CASE("Factuanti: F04 step 11 — C++ item-move rules deleted, transfer "
		"hints ride the drained batch", "[factuanti]")
{
	// Structural proof (F04 step 12 scope): the C++ `applyInventory` game
	// rules and their "lost"/"mismatch" logs are GONE; every native-crossing
	// item move rides a typed DTP_TRANSFER_INTENT hint into the drained
	// batch (OP_KIND_TRANSFER), and the commit reports the ACTUAL results.
	const std::string bridge_cpp =
			readRepoSource("/src/factuanti/factory_bridge.cpp");
	REQUIRE(!bridge_cpp.empty());
	// The function definition/call is gone (comments may still reference the
	// old path by name); the item-move "PUT partial"/"slot mismatch" log
	// literals are gone. (The dig-drop "lost" log belongs to the placement
	// path — increment 4.1 moves non-ore dig drops inside the typed
	// boundary.)
	CHECK(countOccurrences(bridge_cpp, "applyInventory(") == 0);
	CHECK(countOccurrences(bridge_cpp, "inventory PUT partial") == 0);
	CHECK(countOccurrences(bridge_cpp, "slot mismatch") == 0);
	CHECK(countOccurrences(bridge_cpp, "DTP_TRANSFER_INTENT") >= 1);
	CHECK(countOccurrences(bridge_cpp, "m_pending_transfers.push_back(") == 1);

	const std::string bridge_h =
			readRepoSource("/src/factuanti/factory_bridge.h");
	REQUIRE(!bridge_h.empty());
	CHECK(countOccurrences(bridge_h, "DTP_TRANSFER_INTENT = 11") == 1);
	CHECK(countOccurrences(bridge_h, "drainTransferIntents") >= 1);

	const std::string server_cpp = readRepoSource("/src/server.cpp");
	REQUIRE(!server_cpp.empty());
	CHECK(countOccurrences(server_cpp, "drainTransferIntents()") == 1);
	CHECK(countOccurrences(server_cpp, "OP_KIND_TRANSFER") >= 1);

	const std::string persistence_cpp =
			readRepoSource("/src/factuanti/persistence.cpp");
	REQUIRE(!persistence_cpp.empty());
	CHECK(countOccurrences(persistence_cpp,
			"factory_transfer_result_locked(") == 1);
}

TEST_CASE("Factuanti: F04 step 12 — per-machine FFI family deleted, the "
		"drained batch owns machine inventory", "[factuanti]")
{
	// Structural proof (F04 step 12 + inventory-rust-authority A1): the
	// per-machine inventory FFI family (factory_machine_put_input /
	// take_output / count) and its dead bridge wrappers are DELETED — direct
	// mirror mutations outside the drained batch were a second game-rules
	// path. Machine inventory moves ride OP_KIND_TRANSFER and the commit
	// reconciles the mirrors. The native→sim sync family
	// (factory_sync_machine_inventories[_locked]) is retired with the 1f
	// routing — the Rust store is the sole authority; the test-only seed
	// entry (factory_seed_machine_inventories_test_only) replaces it for
	// test seeding.
	const std::string bridge_h =
			readRepoSource("/src/factuanti/factory_bridge.h");
	REQUIRE(!bridge_h.empty());
	CHECK(countOccurrences(bridge_h, "factory_machine_put_input(") == 0);
	CHECK(countOccurrences(bridge_h, "factory_machine_take_output(") == 0);
	CHECK(countOccurrences(bridge_h, "factory_machine_count(") == 0);
	CHECK(countOccurrences(bridge_h, "machinePutInput(") == 0);
	CHECK(countOccurrences(bridge_h, "machineTakeOutput(") == 0);
	CHECK(countOccurrences(bridge_h, "getMachineCount(") == 0);
	// The native→sim sync family is gone; the test-only seed entry is the
	// declared replacement.
	CHECK(countOccurrences(bridge_h, "factory_sync_machine_inventories") == 0);
	CHECK(countOccurrences(
			bridge_h, "factory_seed_machine_inventories_test_only(") == 1);

	const std::string bridge_cpp =
			readRepoSource("/src/factuanti/factory_bridge.cpp");
	REQUIRE(!bridge_cpp.empty());
	CHECK(countOccurrences(bridge_cpp, "FactoryBridge::machinePutInput") == 0);
	CHECK(countOccurrences(
			bridge_cpp, "FactoryBridge::machineTakeOutput") == 0);
	CHECK(countOccurrences(bridge_cpp, "FactoryBridge::getMachineCount") == 0);

	// The Rust FFI family is gone too.
	const std::string ffi_rs = readRepoSource("/factory_rust/src/ffi.rs");
	REQUIRE(!ffi_rs.empty());
	CHECK(countOccurrences(ffi_rs, "fn factory_machine_put_input") == 0);
	CHECK(countOccurrences(ffi_rs, "fn factory_machine_take_output") == 0);
	CHECK(countOccurrences(ffi_rs, "fn factory_machine_count") == 0);
	// The native→sim sync family is retired (amendment A1); the test-only
	// seed entry exists in the FFI as its replacement.
	CHECK(countOccurrences(ffi_rs, "fn factory_sync_machine_inventories") == 0);
	CHECK(countOccurrences(
			ffi_rs, "fn factory_seed_machine_inventories_test_only") == 1);

	// The drained-batch adapter calls the canonical `_locked` names (the
	// F04 guard discipline: every guard-held mutation is `_locked`).
	const std::string persistence_cpp =
			readRepoSource("/src/factuanti/persistence.cpp");
	REQUIRE(!persistence_cpp.empty());
	CHECK(countOccurrences(
			persistence_cpp, "factory_batch_prepare_locked(") >= 1);
	CHECK(countOccurrences(
			persistence_cpp, "factory_batch_commit_locked(") >= 1);
	CHECK(countOccurrences(persistence_cpp,
			"factory_batch_verify_preimages_locked(") >= 1);
}

TEST_CASE("Factuanti: Increment 3c — the Lua inventory surface is removed "
		"(amendment A3)", "[factuanti]")
{
	// Structural proof: no Lua entry point can read or write inventory
	// content anymore — the InvRef bindings and module registration, the
	// object/nodemeta inventory readers, the ItemStack mutators and the
	// player/detached gating + notification dispatch are gone (the Rust
	// store is the sole decider; the builtin pickup bridge routes through
	// the Rust adapter). The nodemeta dispatch and the ItemStack readers
	// (plus the drop-ack `clear`) survive by design.

	const std::string scripting =
			readRepoSource("/src/script/scripting_server.cpp");
	REQUIRE(!scripting.empty());
	CHECK(countOccurrences(scripting, "InvRef::Register") == 0);
	CHECK(countOccurrences(scripting, "ModApiInventory::Initialize") == 0);

	const std::string l_object =
			readRepoSource("/src/script/lua_api/l_object.cpp");
	REQUIRE(!l_object.empty());
	CHECK(countOccurrences(
			l_object, "luamethod(ObjectRef, get_inventory)") == 0);
	CHECK(countOccurrences(
			l_object, "luamethod(ObjectRef, get_wielded_item)") == 0);
	CHECK(countOccurrences(
			l_object, "luamethod(ObjectRef, set_wielded_item)") == 0);
	CHECK(countOccurrences(
			l_object, "luamethod(ObjectRef, get_wield_list)") == 0);
	CHECK(countOccurrences(
			l_object, "luamethod(ObjectRef, get_wield_index)") == 0);

	const std::string l_nodemeta =
			readRepoSource("/src/script/lua_api/l_nodemeta.cpp");
	REQUIRE(!l_nodemeta.empty());
	CHECK(countOccurrences(
			l_nodemeta, "luamethod(NodeMetaRef, get_inventory)") == 0);

	const std::string l_item =
			readRepoSource("/src/script/lua_api/l_item.cpp");
	REQUIRE(!l_item.empty());
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, add_item)") == 0);
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, take_item)") == 0);
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, set_count)") == 0);
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, set_wear)") == 0);
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, add_wear)") == 0);
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, replace)") == 0);
	// The drop-ack protocol survives: the builtin item drop clears the
	// stack copy and the C++ side reads the count back.
	CHECK(countOccurrences(l_item, "luamethod(LuaItemStack, clear)") == 1);

	const std::string s_player =
			readRepoSource("/src/script/cpp_api/s_player.cpp");
	REQUIRE(!s_player.empty());
	CHECK(countOccurrences(s_player, "player_inventory_") == 0);

	const std::string inv_mgr = readRepoSource("/src/inventorymanager.cpp");
	REQUIRE(!inv_mgr.empty());
	CHECK(countOccurrences(inv_mgr, "detached_inventory_") == 0);
	CHECK(countOccurrences(inv_mgr, "player_inventory_") == 0);
	// The nodemeta dispatch survives (engine-generic container callbacks).
	CHECK(countOccurrences(inv_mgr, "nodemeta_inventory_") >= 1);
}

TEST_CASE("Factuanti: F02 step 6 — accepted submits route through the drained "
		"batch (OP_KIND_FORMSPEC_SUBMIT)", "[factuanti]")
{
	// Structural proof: the formspec submit no longer applies fields through
	// the legacy direct FFI; the Server serializes the fields and routes the
	// accepted submit through the canonical drained batch (the batch validates
	// the fields + applies the recipe/config poststate inside its locked
	// scope). The Rust FFI batch tests cover the parse/validate/apply logic.
	const std::string formspec_cpp =
			readRepoSource("/src/factuanti/formspec_bridge.cpp");
	REQUIRE(!formspec_cpp.empty());
	// The legacy direct submit is gone from the formspec path.
	CHECK(countOccurrences(formspec_cpp, "submitFormspecFields(") == 0);
	CHECK(countOccurrences(formspec_cpp, "OP_KIND_FORMSPEC_SUBMIT") >= 1);

	const std::string packet_cpp =
			readRepoSource("/src/network/serverpackethandler.cpp");
	REQUIRE(!packet_cpp.empty());
	// The Server routes the submit through the drained batch.
	CHECK(countOccurrences(packet_cpp, "OP_KIND_FORMSPEC_SUBMIT") >= 1);
	CHECK(countOccurrences(packet_cpp, "runDrainedBatch(") >= 1);
	CHECK(countOccurrences(packet_cpp, "handleFormspecSubmit(") >= 1);
}

TEST_CASE("Factuanti: F02 step 3 — read-only session forms validate "
		"owner/kind/nonce and reject mutating fields", "[factuanti]")
{
	factuanti::FactoryBridge bridge;
	REQUIRE(bridge.isInitialized());

	const uint16_t peer = 7;
	const uint64_t nonce = 42;
	const std::string kind = "tech";
	const std::string formname =
			factuanti::buildSessionFormname(kind, nonce);
	CHECK(formname == "factuanti session tech 42");

	// The session namespace round-trips.
	std::string parsed_kind;
	uint64_t parsed_nonce = 0;
	REQUIRE(factuanti::parseSessionFormname(formname, &parsed_kind,
			&parsed_nonce));
	CHECK(parsed_kind == kind);
	CHECK(parsed_nonce == nonce);

	// Node and session namespaces cannot be swapped.
	{
		v3s16 pos;
		// A node name never parses as a session ("session" is not an integer).
		CHECK(!factuanti::parseSessionFormname("factuanti 1 2 3",
				&parsed_kind, &parsed_nonce));
		// A session name never parses as a node.
		CHECK(!factuanti::parseFormspecFormname(formname, &pos));
		// Extra tokens are refused.
		CHECK(!factuanti::parseSessionFormname(
				"factuanti session tech 42 extra", &parsed_kind,
				&parsed_nonce));
	}

	// Track the session (the view is shown to `peer`).
	factuanti::trackSessionForm(&bridge, peer, kind, nonce, formname);
	CHECK(bridge.sessionForms().size() == 1);

	// A valid session validates (owner + kind + last-shown + read-only).
	CHECK(factuanti::validateSessionSubmit(&bridge, peer, formname, kind,
			nonce));

	// A forged nonce (no live session) fails.
	CHECK(!factuanti::validateSessionSubmit(&bridge, peer,
			"factuanti session tech 999", kind, 999));
	// Another peer's session fails (owner binding).
	CHECK(!factuanti::validateSessionSubmit(&bridge, peer + 1, formname, kind,
			nonce));
	// A wrong kind fails.
	CHECK(!factuanti::validateSessionSubmit(&bridge, peer, formname, "scan",
			nonce));
	// A stale last-shown name fails.
	CHECK(!factuanti::validateSessionSubmit(&bridge, peer,
			"factuanti session tech 41", kind, nonce));

	// A valid quit untracks; the session is gone (a second quit is a no-op).
	factuanti::untrackSessionForm(&bridge, peer, nonce);
	CHECK(bridge.sessionForms().empty());
	CHECK(!factuanti::validateSessionSubmit(&bridge, peer, formname, kind,
			nonce));
	factuanti::untrackSessionForm(&bridge, peer, nonce); // no-op
	CHECK(bridge.sessionForms().empty());

	// A forged quit (another peer) cannot untrack a live session.
	factuanti::trackSessionForm(&bridge, peer, kind, nonce, formname);
	factuanti::untrackSessionForm(&bridge, peer + 1, nonce);
	CHECK(bridge.sessionForms().size() == 1);

	// The session nonce is monotonic + unique among live sessions.
	factuanti::FactoryBridge bridge2;
	const uint64_t n1 = bridge2.nextSessionNonce();
	const uint64_t n2 = bridge2.nextSessionNonce();
	CHECK(n1 != n2);
	CHECK(n2 > n1);
}

#endif // BUILD_FACTUANTI_RUST