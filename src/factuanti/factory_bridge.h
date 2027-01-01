#pragma once

// Bridge C++ vers le core de simulation Rust (phase 2 : machines).
//
// Les structs POD miroitent factory_rust/src/sim/{delta,machine}.rs
// (#[repr(C)]). Ordre et types des champs DOIVENT rester synchronisés —
// voir les static_assert de taille dans src/test/test_factuanti.cpp.

#include "irr_v3d.h"

#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

// Déclarations FFI — phase 2, écrites à la main (cbindgen plus tard).
extern "C" {

// F02 step 5: the typed inventory-edit veto query (mirrors the Rust
// #[repr(C)] FactoryInventoryVetoPod — 36 bytes, pinned by the C++ ABI
// static_asserts in src/test/test_factuanti.cpp).
struct FactoryInventoryVetoPod {
	int16_t x;
	int16_t y;
	int16_t z;
	int16_t _pad;
	uint8_t list_name[16]; // NUL-terminated
	uint32_t role;         // 0 = source (take), 1 = destination (put)
	uint16_t item_id;
	uint16_t count;
	uint32_t _pad2;
};

/// The typed Rust veto for one NODEMETA list of a client inventory action
/// (F02 step 5). Returns 1 allow, 0 deny (fail-closed).
uint8_t factory_inventory_edit_veto_locked(void *handle,
		const FactoryInventoryVetoPod *pod);


struct FactoryHandle;

// --- Phase 0 : cycle de vie ---
FactoryHandle *factory_init();
void factory_destroy(FactoryHandle *handle);
const char *factory_version_string();

// --- Phase 2 : simulation ---

/// Type de machine (miroir de sim::machine::MachineType).
/// Les valeurs >= 4 sont additives (phase 6).
enum MachineTypePod : std::int32_t {
	MTP_MINER = 0,
	MTP_FURNACE = 1,
	MTP_ASSEMBLER = 2,
	MTP_GENERATOR = 3,
	MTP_ELECTRIC_FURNACE = 4,
	MTP_MIXER = 5,
	MTP_REFINERY = 6,
	MTP_ENRICHIER = 7,
	MTP_BOILER = 8,
	MTP_PURIFIER = 9, // phase 6b: raw ore -> concentrate + gangue
};

/// État d'une machine (miroir de sim::machine::MachineState).
enum MachineStatePod : std::int32_t {
	MSP_IDLE = 0,
	MSP_RUNNING = 1,
	MSP_NOINPUT = 2,
	MSP_OUTPUTFULL = 3,
	MSP_NOPOWER = 4,
};

/// Type de delta (miroir de sim::delta::DeltaType).
enum DeltaTypePod : std::int32_t {
	DTP_MACHINE_STATE_CHANGE = 0,
	DTP_MACHINE_PROGRESS = 1,
	DTP_CYCLE_COMPLETE = 2,
	DTP_NODE_CHANGE = 3,
	DTP_INVENTORY_PUT = 4,
	DTP_INVENTORY_TAKE = 5,
	DTP_BELT_VISUAL_UPDATE = 6,
	DTP_FLUID_STATE_CHANGE = 7,
	DTP_TURBINE_POWER_OUTPUT = 8,
	DTP_MILESTONE_REACHED = 9,
	// RESERVED (roadmap §6.7): MinerExtractRequest — never assigned to
	// another delta type; F07 drill extraction rides the drained-batch hint
	// channel instead.
	DTP_MINER_EXTRACT_RESERVED = 10,
	// F04 step 11 (roadmap §6.7 reserved slot 11): a typed transfer intent —
	// hint-only; the adapter collects it as an OP_KIND_TRANSFER drained-batch
	// op and never applies the move natively.
	DTP_TRANSFER_INTENT = 11,
	// F05/B1 (roadmap §6.7: next unassigned slot 12): a coal-generator fuel
	// burn — hint-only; the adapter collects it as an OP_KIND_ENERGY_BURN
	// drained-batch op (the batch owns the authoritative native fuel
	// decrement). The worker never mutates the native store.
	DTP_ENERGY_BURN = 12,
};

/// F04 step 11: the typed transfer intent payload (roadmap §6.4). One
/// logical move of `count` items of `item_id` from the source endpoint to the
/// destination endpoint. `from_list`/`to_list` select the native list
/// (0 = "input", 1 = "output"); slots use -1 = first fitting slot and >= 0 =
/// exact slot. For Rust-only endpoints (belt items, logistics buffers) the
/// list/slot fields are ignored. `intent_id` UINT64_MAX = the drained batch
/// allocates the monotonic id. Mirror of the Rust `TransferIntentPayload`
/// (layout locked by the static_asserts in test_factuanti.cpp).
struct TransferIntentPayloadPod {
	uint64_t intent_id;
	int16_t from_x;
	int16_t from_y;
	int16_t from_z;
	int16_t to_x;
	int16_t to_y;
	int16_t to_z;
	uint16_t item_id;
	uint16_t count;
	uint8_t from_list;
	uint8_t to_list;
	int16_t from_slot;
	int16_t to_slot;
	uint16_t _pad;
};

// F05/B1: the typed energy-burn hint payload. One logical burn of `count`
// items of `item_id` from the generator's native "input" `slot` (>= 0).
// Hint-only: the drained batch validates the native slot against its
// preimage (native-wins) and owns the authoritative decrement + journal
// record. Mirror of the Rust `EnergyBurnPayload` (layout locked by the
// static_asserts in test_factuanti.cpp).
struct EnergyBurnPayloadPod {
	uint16_t item_id;
	uint16_t count;
	int16_t slot;
	uint16_t _pad;
};

// F05/B1: a collected coal-generator energy-burn hint (delta → drained batch).
// `pos` is the generator; the burn names the native "input" source slot, item
// and count. The Server drains these into `runDrainedBatch` as
// OP_KIND_ENERGY_BURN ops. Not a wire POD — an adapter-internal collection
// record.
struct EnergyBurnHint {
	v3s16 pos;
	int16_t slot;
	uint16_t item_id;
	uint16_t count;
};

struct BlockPosPod {
	int16_t x;
	int16_t y;
	int16_t z;
};

// Payloads (miroir de sim::delta.rs). NOTE C++ : seul le champ actif selon
// delta_type doit être lu — lire un autre champ de l'union est de l'UB.

struct StateChangePayloadPod {
	MachineStatePod new_state;
};

struct ProgressPayloadPod {
	uint32_t new_progress;
};

struct CyclePayloadPod {
	// Phase 6b: bounded inputs/outputs (mirror of sim::delta::CyclePayload)
	// — purification produces concentrate and gangue in the same cycle.
	// F11: expanded to 4 inputs / 4 outputs so multi-input chains (solar:
	// glass + silver + copper) fit. item/count 0 = unused slot. Field order
	// MUST match the Rust CyclePayload (ABI).
	uint16_t input_item_0;
	uint16_t input_count_0;
	uint16_t input_item_1;
	uint16_t input_count_1;
	uint16_t input_item_2;
	uint16_t input_count_2;
	uint16_t input_item_3;
	uint16_t input_count_3;
	uint16_t output_item_0;
	uint16_t output_count_0;
	uint16_t output_item_1;
	uint16_t output_count_1;
	uint16_t output_item_2;
	uint16_t output_count_2;
	uint16_t output_item_3;
	uint16_t output_count_3;
};

struct NodeChangePayloadPod {
	// Valide pendant l'appel FFI seulement — le C++ doit copier.
	const char *new_node_name;
};

struct InventoryPayloadPod {
	uint16_t item_id;
	uint16_t count;
	uint8_t inventory_type; // 0 = input, 1 = output
	uint8_t slot;
};

struct BeltVisualPayloadPod {
	uint8_t item_count;   // 0-4
	uint16_t first_item_id; // pour la texture (phase 4)
};

// --- Phase 4b : fluides ---

struct FluidStatePayloadPod {
	uint8_t fluid_type;   // 0=None, 1=Water, 2=Steam, 3=CrudeOil, 4=Fuel
	uint8_t fill_percent; // 0-100
};

struct TurbinePowerPayloadPod {
	uint32_t eu_produced;
};

// Phase 6 : jalon de progression atteint.
struct MilestonePayloadPod {
	uint8_t milestone_id;
	// Valide pendant l'appel FFI seulement — le C++ DOIT copier.
	const char *message;
};

union DeltaPayloadPod {
	StateChangePayloadPod state_change;
	ProgressPayloadPod progress;
	CyclePayloadPod cycle;
	NodeChangePayloadPod node_change;
	InventoryPayloadPod inventory;
	BeltVisualPayloadPod belt_visual;
	FluidStatePayloadPod fluid_state;
	TurbinePowerPayloadPod turbine_power;
	MilestonePayloadPod milestone;
	// F04 step 11: the typed transfer intent (32 bytes — fits the union).
	TransferIntentPayloadPod transfer;
	// F05/B1: the typed energy-burn hint (8 bytes — fits the union).
	EnergyBurnPayloadPod energy_burn;
};

struct SimDeltaPod {
	DeltaTypePod delta_type;
	BlockPosPod pos;
	DeltaPayloadPod payload;
};

/// Stack d'items (miroir de sim::machine::ItemStack).
/// ABI: keep in lockstep with the Rust `ItemStack` (repr(C)) — the wear
/// field landed with the inventory-rust-authority increment 1 (Q6).
struct SimItemStackPod {
	uint16_t item_id;
	uint16_t count;
	uint16_t wear;
};

// === Container content FFI (inventory-rust-authority Increment 1c) ==========
//
// The Rust store is the SOLE authority for container content (roadmap
// amendment A1). Every struct below ABI-mirrors its Rust counterpart in
// `factory_rust/src/types.rs` — the static_asserts in test_factuanti.cpp
// pin the sizes; keep both sides in lockstep.

// Container action codes (FactoryContainerActionPod::action).
constexpr uint32_t FACTUANTI_CONTAINER_ACTION_TAKE = 0;
// Player-side source → container (the C++ supplies the source stack).
constexpr uint32_t FACTUANTI_CONTAINER_ACTION_PUT = 1;
// Container list → container list.
constexpr uint32_t FACTUANTI_CONTAINER_ACTION_MOVE = 2;

// Container apply result statuses (FactoryContainerActionResultPod::status).
// APPLIED may carry a partial `moved` (the capacity rule); REFUSED means the
// addressed container/list/slot does not exist; INVALID means the action is
// malformed (never guessed).
constexpr uint32_t FACTUANTI_CONTAINER_STATUS_APPLIED = 0;
constexpr uint32_t FACTUANTI_CONTAINER_STATUS_REFUSED = 1;
constexpr uint32_t FACTUANTI_CONTAINER_STATUS_INVALID = 2;

/// One authoritative container slot as read from the Rust store. The mirror
/// rebuild maps `item_id` to the native item name through `factory_item_name`.
struct FactoryContainerSlotPod {
	uint32_t item_id;
	uint32_t count;
	uint32_t wear;
};

/// Container list layout in STORE order: list count and sizes, index
/// 0 = "input", 1 = "output" (the native convention — the same selector the
/// batch transfer fields use). A machine reads as its fixed sim-side lists
/// (4/4); the caller reads with the NATIVE list size.
struct FactoryContainerInfoPod {
	uint32_t list_count;
	uint32_t sizes[2];
};

/// One list spec of the container-create entry: `list_index` (0 = "input",
/// 1 = "output") and its `size` in slots (1..=65535; 0 refuses).
struct FactoryContainerListSpecPod {
	uint32_t list_index;
	uint32_t size;
};

/// A player action against a Rust-authoritative container (Increment 1f).
/// Transfer-field contract (mirrors `FactoryBatchOpPod`): `from_list` /
/// `to_list` select the container lists (0 = "input", 1 = "output");
/// `from_slot` / `to_slot` are -1 = first fitting/empty (merge rule),
/// >= 0 = exact (out-of-range refuses, never clamps). `from_list == -1`
/// marks a player-side source (PUT): `item_id`/`count`/`wear` then carry the
/// source stack (the player store stays native until Increment 2).
struct FactoryContainerActionPod {
	uint32_t action;
	int32_t from_list;
	int32_t from_slot;
	int32_t to_list;
	int32_t to_slot;
	uint32_t item_id;
	uint32_t count;
	uint32_t wear;
};

/// The result of a container action apply. `moved` is the ACTUAL moved count
/// (never the request); `leftover` is the PUT amount that did not fit (the
/// caller returns it to the player's native store); `moved_item_id` /
/// `moved_wear` identify what left the container (TAKE/MOVE).
struct FactoryContainerActionResultPod {
	uint32_t status;
	uint32_t moved;
	uint32_t moved_item_id;
	uint32_t moved_wear;
	uint32_t leftover;
};

// === Player inventory FFI (inventory-rust-authority Increment 2a) ==========
//
// The Rust store is the SOLE authority for player inventory content (roadmap
// amendment A2): the engine's `RemotePlayer::inventory` is the transport
// mirror. Every struct below ABI-mirrors its Rust counterpart in
// `factory_rust/src/types.rs` — the static_asserts in test_factuanti.cpp and
// the Rust `player_pod_layout` test pin the sizes; keep both in lockstep.

// Player action codes (FactoryPlayerActionPod::action).
constexpr uint32_t FACTUANTI_PLAYER_ACTION_TAKE = 0;
// Extract from the player list (the caller re-inserts the stack elsewhere —
// a container take under one transaction — or drops it).
constexpr uint32_t FACTUANTI_PLAYER_ACTION_PUT = 1;
// Insert the external source stack into the player list.
constexpr uint32_t FACTUANTI_PLAYER_ACTION_MOVE = 2;
// Move within the player's lists (atomic).

// Player apply result statuses (FactoryPlayerActionResultPod::status).
// APPLIED may carry a partial `moved` (the capacity rule); REFUSED means the
// addressed player/list/slot does not exist; INVALID means the action itself
// is malformed (unknown code, zero/oversized count, registry-unknown PUT
// item, incompatible addressing).
constexpr uint32_t FACTUANTI_PLAYER_STATUS_APPLIED = 0;
constexpr uint32_t FACTUANTI_PLAYER_STATUS_REFUSED = 1;
constexpr uint32_t FACTUANTI_PLAYER_STATUS_INVALID = 2;

/// One player action against the authoritative player inventory (Increment
/// 2b). The lists are addressed BY NAME (NUL-terminated, the engine's
/// dynamic list names — `main`, `craft`, `craftpreview`, `craftresult`,
/// detached lists); a buffer that is not NUL-terminated within its 16 bytes
/// fails closed (INVALID). A slot of -1 is the merge/first-empty rule, >= 0
/// is exact (out-of-range refuses, never clamps).
struct FactoryPlayerActionPod {
	uint32_t action;
	uint8_t from_list[16];
	int32_t from_slot;
	uint8_t to_list[16];
	int32_t to_slot;
	uint32_t item_id; // PUT: the external source stack identity.
	uint32_t count;
	uint32_t wear;
};

/// The result of a player action apply. `moved` is the ACTUAL moved count;
/// `leftover` is the PUT amount that did not fit; `moved_item_id` /
/// `moved_wear` identify what left the source (TAKE/MOVE); `swapped` is 1
/// when the MOVE executed the engine's exact-slot swap rule (the FULL stacks
/// were exchanged — `moved` then carries the full source stack count), 0
/// otherwise (Increment 2b).
struct FactoryPlayerActionResultPod {
	uint32_t status;
	uint32_t moved;
	uint32_t moved_item_id;
	uint32_t moved_wear;
	uint32_t leftover;
	uint32_t swapped;
};

/// One list spec of the player-inventory create bootstrap: the list `name`
/// (NUL-terminated, 16 bytes) and its `size` in slots (1..=65535; 0 refuses —
/// a player inventory without lists is not an inventory).
struct FactoryPlayerListSpecPod {
	uint8_t name[16];
	uint32_t size;
};

// Player craft result statuses (FactoryPlayerCraftResultPod::status). These
// mirror the Rust-side `craft_status` exactly (the FFI passes them through,
// pinned by the `player_pod_layout` cross-check). MATCHED / NO_MATCH are the
// predict (read-only) outcomes; APPLIED / REFUSED_* are the apply (one craft
// iteration) outcomes.
constexpr uint32_t FACTUANTI_CRAFT_STATUS_MATCHED = 1;
constexpr uint32_t FACTUANTI_CRAFT_STATUS_NO_MATCH = 2;
constexpr uint32_t FACTUANTI_CRAFT_STATUS_APPLIED = 3;
constexpr uint32_t FACTUANTI_CRAFT_STATUS_REFUSED_NO_MATCH = 4;
constexpr uint32_t FACTUANTI_CRAFT_STATUS_REFUSED_RESULT_FULL = 5;
constexpr uint32_t FACTUANTI_CRAFT_STATUS_REFUSED_NO_INVENTORY = 6;

/// The result of a player craft predict/apply (Increment 2b-iii).
/// `output_item_id`/`output_count` are the matched recipe's output identity
/// (`output_wear` is always 0 — a fresh craft); `crafted` is 1 when an apply
/// iteration executed; `replacement_count` is always 0 (the Factuanti craft
/// registry defines no replacement items — `craft_registration.cpp` passes
/// empty `CraftReplacements`).
struct FactoryPlayerCraftResultPod {
	uint32_t status;
	uint32_t crafted;
	uint32_t output_item_id;
	uint32_t output_count;
	uint32_t output_wear;
	uint32_t replacement_count;
};

bool factory_request_tick(FactoryHandle *handle, float dtime);
uint32_t factory_poll_deltas(FactoryHandle *handle, SimDeltaPod *buffer,
		uint32_t capacity);
bool factory_add_machine(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t machine_type);
void factory_remove_machine(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
bool factory_set_recipe(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint16_t recipe_id);
// Test-only (same pattern as factory_seed_machine_inventories_test_only):
// completes a milestone directly so Catch2 tests can raise the progression
// ceiling. No production caller — milestones are earned through gameplay.
bool factory_test_complete_milestone(FactoryHandle *handle,
		uint8_t milestone_id);
void factory_tick_blocking(FactoryHandle *handle);
double factory_benchmark_machines(uint32_t count, uint32_t ticks);

// --- Phase 3 : belts ---
bool factory_add_belt(FactoryHandle *handle, int16_t x, int16_t y, int16_t z,
		uint8_t direction, uint8_t speed);
bool factory_remove_belt(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
uint32_t factory_belt_count(FactoryHandle *handle);
double factory_benchmark_belts(uint32_t count, uint32_t ticks);

// --- Phase 4 : réseau électrique ---
// node_type : 0=Pole, 1=Generator, 2=Consumer, 3=Storage,
// 4=DynamicGenerator (solaire — production recalculée chaque tick, phase 6).
// Les machines/générateurs sont couplés au power grid par Rust
// (factory_add_machine) — factory_add_power_node sert aux poteaux,
// batteries et panneaux solaires posés par le joueur.
bool factory_add_power_node(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t node_type, uint32_t production, uint32_t demand,
		uint8_t priority, uint32_t capacity);
bool factory_remove_power_node(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
uint32_t factory_power_network_count(FactoryHandle *handle);
uint32_t factory_power_node_count(FactoryHandle *handle);
double factory_benchmark_power(uint32_t count);

// --- Phase 4b : fluides ---
// node_type : 0=Pipe, 1=Pump, 2=Tank, 3=Boiler, 4=Turbine, 5=Refinery.
bool factory_add_fluid_node(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t node_type);
bool factory_remove_fluid_node(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
uint32_t factory_fluid_network_count(FactoryHandle *handle);
uint32_t factory_fluid_node_count(FactoryHandle *handle);
double factory_benchmark_fluids(uint32_t count, uint32_t ticks);

// --- Phase 5 : formspecs UI ---
// Génère le formspec du node (x,y,z). Retourne null si le node n'a pas
// de formspec. La string retournée est valide jusqu'au prochain appel de
// cette fonction sur le même thread — le C++ DOIT la copier immédiatement.
const char *factory_get_node_formspec(FactoryHandle *handle, int16_t x,
		int16_t y, int16_t z, const char *node_name);
// Traite une soumission de formspec : `fields` = lignes "key=value"
// séparées par '\n' (le C++ sérialise le StringMap du packet).
bool factory_handle_formspec_submit(FactoryHandle *handle, int16_t x,
		int16_t y, int16_t z, const char *fields);
// Test-only seed entry (Increment 1e Stage A — inventory-rust-authority
// amendment A1): replaces the retired native→sim sync family. The sync
// direction is dead — the Rust store is the sole authority for container
// content and the native lists are transport mirrors rebuilt from it. This
// writes the given slots (SimItemStackPod buffers, ABI identical to the Rust
// ItemStack) DIRECTLY into the sim-authoritative machine inventories;
// production code never calls it. A null/zero-length buffer is an EMPTY
// slice (never a rejection — the empty-side rule of the retired family: the
// coal generator owns the "input" list only).
bool factory_seed_machine_inventories_test_only(FactoryHandle *handle,
		int16_t x, int16_t y, int16_t z, const SimItemStackPod *input,
		uint32_t n_in, const SimItemStackPod *output, uint32_t n_out);

// --- Container content FFI (inventory-rust-authority Increment 1c) ----------
//
// The Rust store is the SOLE authority for container content (roadmap
// amendment A1): machine input/output lists and the non-machine
// `has_inventory` nodes (`factuanti:chest`). Lifecycle entries mirror the
// machine lifecycle guards (non-locked, like `factory_add_machine`); the
// read and the player-action apply require the active SimWriteTransaction
// (fail fast otherwise).

// Container list layout at (x,y,z) (non-locked read; a machine reads as its
// fixed sim-side lists 4/4). False on an invalid handle or no store.
bool factory_container_info(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, FactoryContainerInfoPod *out_info);
// Create the authoritative container for a placed non-machine container node
// (chest lifecycle; a machine position refuses — never double-stored).
// `specs`: registry sizes in the native convention (index 0/1, unique,
// sizes 1..=65535, at least one list). Non-locked (placement lifecycle).
bool factory_container_create(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint32_t n_lists,
		const FactoryContainerListSpecPod *specs);
// Remove the authoritative container (node dug or replaced). False when
// absent. Non-locked (lifecycle).
bool factory_container_remove(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
// True when an authoritative container (non-machine store) exists at (x,y,z).
bool factory_container_at(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
// Read one list of the authoritative store at (x,y,z) into `out_slots`
// (list_index 0 = "input", 1 = "output"; machine arrays or container lists).
// Fills min(cap, list_len) slots and returns the filled count — read with
// the NATIVE list size. u32::MAX: failure (null handle, no write
// transaction, unknown position, list index outside 0/1). Requires the
// active SimWriteTransaction.
uint32_t factory_read_container_locked(FactoryHandle *handle, int16_t x,
		int16_t y, int16_t z, uint32_t list_index,
		FactoryContainerSlotPod *out_slots, uint32_t cap);
// Player action against the authoritative container content (Increment 1f):
// ONE guarded call validates and applies. False on guard/handle/lock
// failure; true means the action EXECUTED and `out_result` carries the
// outcome. `player_key` is reserved for the ownership gating the 1f routing
// folds in. Requires the active SimWriteTransaction (the caller holds the
// engine EnvAutoLock first — persistence.h lock order).
bool factory_apply_container_player_action_locked(FactoryHandle *handle,
		const char *player_key, int16_t x, int16_t y, int16_t z,
		const FactoryContainerActionPod *action,
		FactoryContainerActionResultPod *out_result);

// --- Player inventory FFI (inventory-rust-authority Increment 2a) ----------
//
// The Rust store is the SOLE authority for player inventory content (roadmap
// amendment A2): the engine's `RemotePlayer::inventory` is the transport
// mirror. Lifecycle/bootstrap entries are non-locked (mirroring the machine
// and container lifecycle guards); the read and the action apply require the
// active SimWriteTransaction (fail fast otherwise).

// True when a player inventory store exists for `player_key` (NUL-terminated
// canonical key — the player name, the same scheme the guidance/ownership
// FFI keys on). Non-locked (lifecycle query).
bool factory_player_inventory_at(FactoryHandle *handle,
		const char *player_key);
// Create the authoritative inventory for a player (bootstrap / 2b load hook):
// the lists are created with their engine shapes. False when a store already
// exists — the authority is never replaced after the first touch — or on any
// invalid input (empty key, zero or >64 lists, name buffer not
// NUL-terminated or empty, size outside 1..=65535, duplicate name).
// Non-locked (placement-lifecycle discipline).
bool factory_player_inventory_create(FactoryHandle *handle,
		const char *player_key, uint32_t n_lists,
		const FactoryPlayerListSpecPod *specs);
// Seed one list's slots — the bootstrap: the C++ adapter pushes the native
// contents ONCE (before any authority touch). False when the store or list is
// absent or the count mismatches the list shape (fail closed, never resize).
// Slot fields outside 0..=65535 refuse the whole seed (fail closed).
// Non-locked (bootstrap discipline).
bool factory_player_inventory_seed(FactoryHandle *handle,
		const char *player_key, const char *list_name,
		const FactoryContainerSlotPod *slots, uint32_t n_slots);
// Read one list of the authoritative player inventory into `out_slots` (the
// mirror rebuild source). Fills min(cap, list_len) slots and returns the
// filled count — read with the NATIVE list size. UINT32_MAX: failure (null
// handle, no write transaction, unknown player, absent list, malformed
// key/name). Requires the active SimWriteTransaction.
uint32_t factory_player_inventory_read_locked(FactoryHandle *handle,
		const char *player_key, const char *list_name,
		FactoryContainerSlotPod *out_slots, uint32_t cap);
// Player action against the authoritative player inventory (Increment 2b):
// ONE guarded call validates and applies — the sim method owns the rules.
// False on guard/handle/lock failure; true means the action EXECUTED and
// `out_result` carries the outcome. Requires the active SimWriteTransaction
// (the caller holds the engine EnvAutoLock first — persistence.h lock order).
bool factory_player_inventory_action_locked(FactoryHandle *handle,
		const char *player_key, const FactoryPlayerActionPod *action,
		FactoryPlayerActionResultPod *out_result);

// Player craft predict/apply (Increment 2b-iii): the Rust matcher owns the
// shapeless match, the consume and the craftresult add. Predict is READ-ONLY
// (the output identity feeds item_CraftPredict); apply is ONE craft iteration
// (re-match + the craftresult[0] full-fit gate + consume + add, generation
// bump when crafted). Both require the active SimWriteTransaction (the caller
// holds the engine EnvAutoLock first — persistence.h lock order). False on
// guard/handle/lock failure; true means the call ran and `out_result` carries
// the outcome.
bool factory_player_craft_predict_locked(FactoryHandle *handle,
		const char *player_key, FactoryPlayerCraftResultPod *out_result);
bool factory_player_craft_apply_locked(FactoryHandle *handle,
		const char *player_key, FactoryPlayerCraftResultPod *out_result);

// --- Guidance plan G1 : guide form build + submit decision (Rust-owned) ----
// The guide form is gameplay UI content: Rust builds the string and decides
// what a submit means; C++ only carries out the engine primitive.
const char *factory_build_guide_formspec(FactoryHandle *handle,
		const char *player);
uint8_t factory_machine_exists(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
// 0 = ignore (quit / unknown), 1 = close the window ("Got it!").
uint8_t factory_guide_form_submit(FactoryHandle *handle, const char *player,
		const char *fields);
const char *factory_phase_name(uint8_t phase);

// --- Guidance plan §6-ter : machine ownership + quest credits --------------
// Push a gameplay event (kind: 0 dig, 1 place, 2 craft, 3 inventory, 4 hand);
// returns the number of feats newly completed (drained via the pod FFI).
uint32_t factory_quest_event(FactoryHandle *handle, const char *player,
		uint8_t kind, uint16_t id, const char *name, uint32_t count);
bool factory_machine_set_owner(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, const char *player);
bool factory_machine_set_access(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t access);
// Thread-local arena (T0.0 bounded ownership): the returned string is valid
// until the next call of this function on this thread; copy before the next
// call. Empty = unowned. Never freed per call.
const char *factory_machine_owner(FactoryHandle *handle, int16_t x,
		int16_t y, int16_t z);
// Access-aware formspec for an acting player (null = hidden by `Private`).
const char *factory_get_node_formspec_for(FactoryHandle *handle, int16_t x,
		int16_t y, int16_t z, const char *node_name, const char *player);
// Credits production since the last call (owner attribution); returns the
// number of feat completions queued for factory_quest_drain_completions.
uint32_t factory_credit_production(FactoryHandle *handle);
struct QuestCompletionPod {
	uint32_t count;
	const char *const *players;
	const uint16_t *ids;
	const char *const *titles;
};
// Thread-local arena (T0.0 bounded ownership): the pod and its contents are
// valid until the next call of this function on this thread; copy before the
// next call. Rare call (completions are event-driven). Never freed per call.
const QuestCompletionPod *factory_quest_drain_completions(
		FactoryHandle *handle);

// --- Guidance plan G1 : guidance state + guide form ------------------------
struct GuidanceStatePod {
	uint8_t phase;
	uint32_t obj_done;
	uint32_t obj_total;
};
GuidanceStatePod factory_guidance_join(FactoryHandle *handle,
		const char *player);
GuidanceStatePod factory_guidance_state(FactoryHandle *handle,
		const char *player);
struct ObjectiveListPod {
	uint32_t count;
	const char *const *texts;
	const uint8_t *done;
};
// Thread-local arena (T0.0 bounded ownership): the pod and its contents are
// valid until the next call of this function on this thread; copy before the
// next call. Never freed per call.
const ObjectiveListPod *factory_guidance_objective_list(FactoryHandle *handle,
		const char *player);
struct QuestListPod {
	uint32_t count;
	const uint16_t *ids;
	const char *const *titles;
};
// Thread-local arena (T0.0 bounded ownership): the pod and its contents are
// valid until the next call of this function on this thread; copy before the
// next call. Rare call (recap path). Never freed per call.
const QuestListPod *factory_quest_completed_list(FactoryHandle *handle,
		const char *player);

// --- T0.1 : refusal feedback (Rust-owned text + once-per-session dedup) -----
// Reason codes passed to factory_refusal_feedback (mirror the Rust
// REFUSAL_* constants in sim/guidance.rs).
#define FACTUANTI_REFUSAL_PICKAXE_REQUIRED 0
#define FACTUANTI_REFUSAL_LOCKED 1
#define FACTUANTI_REFUSAL_INVENTORY_VETO 2
// The static chat text for a refusal reason, or null when the reason is
// unknown or already delivered to this player this session (Rust dedups; the
// bridge only presents the line). The pointer is a static NUL-terminated
// string (process lifetime): copy before use, never free. Null handle fails
// closed to null.
const char *factory_refusal_feedback(FactoryHandle *handle, const char *player,
		uint8_t reason);

// --- Phase 5c : generic command transport (F02) ---
// Callback delivering a command response; each string is null when absent.
// The callback copies the strings before returning (they are owned by the
// synchronous dispatch call).
typedef void (*CommandResponseCallback)(void *user_data, const char *chat,
		const char *formspec, const char *formname);
// Dispatches a /factuanti_* command to its Rust feature handler. The caller
// enforces the feature-declared privilege first. Returns false on a
// null/invalid handle, null command or null callback.
bool factory_dispatch_command(FactoryHandle *handle, const char *command,
		const char *args, uint32_t peer_id, void *user_data,
		CommandResponseCallback callback);
// F02 step 4: copies the privilege a command requires into `out`
// (NUL-terminated) and returns its length (0 = an every-player or unknown
// command — no gate). The caller enforces it with Server::checkPriv() BEFORE
// dispatching, so a priv-gated command rejects a lacking peer before any
// mutation.
uint32_t factory_command_required_priv(const char *command, char *out,
		uint32_t cap);

// --- Increment 3a : mutation-capable command transport ---
// Callback delivering a MUTATING command response: the base fields plus the
// mutation report (`inventory_mutated`, `affected_player` — null when none).
// The callback copies the strings before returning.
// Increment 3b-i adds the two-phase /give report: `awaiting_target_bootstrap`
// (1 when the handler parsed a target whose store is not bootstrapped yet —
// the transport resolves + bootstraps that player and re-dispatches) and
// `affected_player_chat` (a line to send to `affected_player`'s peer, the
// /give receiver notification; null when none).
typedef void (*CommandResponseMutCallback)(void *user_data, const char *chat,
		const char *formspec, const char *formname, uint8_t inventory_mutated,
		const char *affected_player, uint8_t awaiting_target_bootstrap,
		const char *affected_player_chat);
// Dispatches a MUTATING command (e.g. /giveme) to its Rust feature handler
// under the active SimWriteTransaction (the caller holds the engine EnvAutoLock
// first — persistence.h lock order). The caller enforces the declared privilege
// + bootstraps the player's store BEFORE this call, then rebuilds the affected
// mirror + re-sends the inventory from the mutation report. Returns false on a
// null/invalid handle, a missing transaction, or bad arguments.
bool factory_dispatch_command_mut_locked(FactoryHandle *handle,
		const char *command, const char *args, const char *player_key,
		uint32_t peer_id, uint32_t wield_index, void *user_data,
		CommandResponseMutCallback callback);
// True when `command` is a registered command (the dispatcher matches a parsed
// chat command against the registry; unregistered commands fall through to the
// builtin Lua chat hook).
bool factory_command_is_registered(const char *command);
// True when `command`'s handler mutates the sim (the transport dispatches a
// mutating command under a transaction + rebuilds the affected mirror after).
bool factory_command_mutates(const char *command);

// --- Phase 5b : nodes logistiques (trieurs, groupeurs, répartiteurs) ---
// logistics_type : 0=Sorter, 1=Merger, 2=Splitter. param2 : facedir du
// node (face AVANT = sortie principale ; trieur/répartiteur : sorties
// [avant, gauche, droite]).
bool factory_add_logistics(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t logistics_type, uint8_t param2);
bool factory_remove_logistics(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z);
uint32_t factory_logistics_count(FactoryHandle *handle);
// mode : 0=PassAll, 1=BlockList, 2=AllowList, 3=SortByType.
bool factory_set_sorter_filter(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t mode, const uint16_t *item_ids, uint8_t item_count);
bool factory_set_sorter_mapping(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint16_t item_id, uint8_t output_idx);
// mode : 0=RoundRobin, 1=Priority ; priorities : 4 octets (0 = haute).
bool factory_set_splitter_config(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint8_t mode, const uint8_t *priorities);
double factory_benchmark_logistics(uint32_t count, uint32_t ticks);

// --- Phase 6 : contenu ---
// (factory_add_power_node est déclaré plus haut — node_type 4 =
//  DynamicGenerator, solaire.)
// Heure du jour (0.0-1.0) — appelée à chaque step avant request_tick.
void factory_set_time_of_day(FactoryHandle *handle, float time_of_day);
// Jalon DiscoverOre : un minerai a été miné.
void factory_note_ore_mined(FactoryHandle *handle, uint16_t ore_item_id);
// Jalon BuildMachine : un node factory a été posé.
void factory_note_node_built(FactoryHandle *handle, const char *node_name);
// F10 règle U3 : le node peut-il être posé sous le plafond de progression
// courant ? 1 = oui (placeable + unlock_tier <= ceiling), 0 = verrouillé.
// Un node inconnu du registre Factuanti appartient au moteur (1).
uint8_t factory_node_unlocked_locked(FactoryHandle *handle,
		const char *node_name);
// F10 règle U1 : l'item est-il déverrouillé sous le plafond courant ?
// 1 = déverrouillé (ou inconnu du registre Factuanti = moteur), 0 = verrouillé.
uint8_t factory_item_unlocked_locked(FactoryHandle *handle,
		const char *item_name);

// --- Phase 6b : gisements de ressources ---
// Définit la cible d'une foreuse (gisement sous la machine). ore_item_id 0
// = pas de gisement (la foreuse s'arrête). Retourne false si la machine
// n'existe pas ou n'est pas un miner.
bool factory_set_miner_target(FactoryHandle *handle, int16_t x, int16_t y,
		int16_t z, uint16_t ore_item_id, uint32_t ore_remaining,
		uint8_t ore_purity);

// Registre d'items (mapping item_id ↔ nom).
const char *factory_item_name(uint16_t item_id);
uint32_t factory_item_count();
/// Registry id of the item `name` (0 when unknown) — the F08 adapter capture
/// path maps engine stack names back to registry ids.
uint16_t factory_item_id_from_name(const char *name);
// Taille de l'espace d'ids (id max + 1) : les ids sont épars (bruts 200-259,
// gangue 260), donc factory_item_count() tronquerait les ids élevés.
uint32_t factory_item_id_space();
/// Stack limit for an item id — the single derived source for adapter caches
/// (F03). Returns 0 for an unknown/gap id (0 is never a valid limit).
uint32_t factory_item_stack_max(uint16_t item_id);

// F01 : classification exacte d'un node par son nom complet — le NodeRegistry
// Rust est l'autorité unique. Retourne le MachineType (0-9) ou 255 pour un
// node non-machine / inconnu. Remplace le matching par sous-chaîne C++.
uint8_t factory_node_machine_type(const char *name);

// F01: placeability of a node by exact name (Rust NodeRegistry). Returns
// false for an unknown or non-placeable node. Consumed by the native
// placement adapter (INTERACT_PLACE fallback) to scope the path to Factuanti
// nodes and leave other items to the Lua path.
bool factory_node_placeable(const char *name);

/// Logical registration info for a node (F01 step 6 / F05). Mirrors
/// factory_rust/src/types.rs `NodeRegInfoPod`. Role fields use 255 as the
/// "none" sentinel (matching factory_node_machine_type); the map-event
/// adapter forwards these instead of deriving power/fluid/logistics types
/// from name substrings or hardcoding the belt-speed / power content values.
struct NodeRegInfoPod {
	uint8_t machine_type;       ///< MachineType value, or 255.
	bool is_belt;               ///< True for a belt node (param2 = direction).
	uint8_t belt_speed;         ///< Belt transport speed (content value).
	uint8_t power_type;         ///< PowerNodeType value, or 255.
	uint32_t power_production;  ///< Base power production (EU/tick).
	uint32_t power_capacity;    ///< Storage capacity (EU).
	uint8_t fluid_type;         ///< FluidNodeType value, or 255.
	uint8_t logistics_type;     ///< LogisticsType value, or 255.
	///< True when the node owns native inventory lists (F04 step 10). The
	/// map-event adapter gates its ONE generic container-metadata storage
	/// call on this signal, independent of engine groups — factuanti:chest
	/// carries no factory group but must still get its real 8+8 lists.
	bool has_inventory;
};

/// Full logical registration info for a node by exact name (F01 step 6 /
/// F05) — the single source the map-event adapter consumes. An unregistered
/// name returns all roles 255 / values 0.
NodeRegInfoPod factory_node_registration_info(const char *name);

} // extern "C"

class ServerEnvironment;
class PlayerSAO;
class Map;
class IGameDef;
class InventoryManager;

struct InventoryAction;
struct ICraftAction;

namespace factuanti {

class NativePersistenceAdapter;

/// Détermine le type de machine (MTP_*) à partir du nom du node.
/// Retourne 255 si le nom ne correspond à aucune machine connue.
uint8_t machineTypeFromNodeName(const std::string &name);

/// F04 step 10: applies one DTP_NODE_CHANGE delta — the typed actual-event
/// path for delta-driven placement. Sets the node, raises the block
/// modified, runs the ONE generic container-metadata storage helper (the
/// map-event hooks are suppressed while deltas apply, so this path must
/// invoke the storage explicitly — a NODE_CHANGE-placed chest gets the same
/// real lists as a player-placed one), then dispatches MEET_ADDNODE.
void applyNodeChangeDelta(Map &map, IGameDef *gamedef, v3s16 pos,
		const std::string &name);

/// La réponse d'une commande Factuanti dispatchée (transport F02) : une ligne
/// de chat et/ou un formspec en lecture seule. Chaînes vides = absentes.
struct CommandResult {
	std::string chat;
	std::string formspec;
	std::string formname;
	// Increment 3a: the mutation report for a MUTATING command. `inventory_
	// mutated` tells the caller the handler changed the player's store — it
	// rebuilds that player's mirror + re-sends the inventory for
	// `affected_player` (the canonical player key; empty when none).
	bool inventory_mutated = false;
	std::string affected_player;
	// Increment 3b-i: the two-phase /give report. `awaiting_target_bootstrap`
	// tells the caller the handler parsed a target whose store is not
	// bootstrapped yet — resolve that player (online check), bootstrap their
	// store from native, then re-dispatch. `affected_player_chat` is a line
	// to send to `affected_player`'s peer (the /give receiver notification;
	// empty when none).
	bool awaiting_target_bootstrap = false;
	std::string affected_player_chat;
};

class FactoryBridge;

/// F02 step 5: the typed Rust veto for one inventory action. Collects every
/// NODEMETA list of the action and asks Rust; a single denial rejects the
/// whole action (fail-closed without a bridge on the Factuanti surface).
/// Actions without any NODEMETA location are always allowed. Returns true
/// when the action may apply.
bool vetoInventoryAction(const FactoryBridge *bridge,
		const InventoryAction *action);

/// F10 rule U2: the typed craft veto for one player craft-grid craft. The
/// engine matches the grid through getCraftingResult — the same function
/// ICraftAction::apply uses, so there is no second matcher — and Rust
/// decides the unlocks of every grid input and of the result. Items unknown
/// to the Factuanti registry are engine-owned (allowed). Returns false when
/// the craft is locked or the Factuanti surface fails closed.
bool vetoCraftAction(const FactoryBridge *bridge, InventoryManager *mgr,
		IGameDef *gamedef, const ICraftAction &action);

class FactoryBridge {
public:
	FactoryBridge();
	~FactoryBridge();

	// Non-copyable
	FactoryBridge(const FactoryBridge &) = delete;
	FactoryBridge &operator=(const FactoryBridge &) = delete;

	bool isInitialized() const { return m_handle != nullptr; }

	/// The Rust simulation handle (F08 persistence adapter + batch boundary).
	FactoryHandle *getHandle() const { return m_handle; }

	std::string getRustVersion() const;

	/// Demande un tick asynchrone à la simulation Rust. Non bloquant :
	/// retourne immédiatement (false si un tick est déjà en cours).
	void requestTick(float dtime);

	/// Drainne les deltas Rust et les applique sur la map/inventaires C++.
	/// Doit être appelé avec l'environnement verrouillé (EnvAutoLock).
	void pollAndApplyDeltas(ServerEnvironment *env);

	/// F04 drained-batch live path: the recipe-machine positions whose cycle
	/// completed during the last `pollAndApplyDeltas`, collected as hints (the
	/// hint-only worker no longer mirrors the cycle itself). The Server drains
	/// these and runs them through the persistence adapter's `runDrainedBatch`
	/// (one durable adapter transaction per drained batch).
	std::vector<v3s16> drainCyclePositions();

	/// F07 drained-batch live path: the drill positions whose mining cycle
	/// completed during the last `pollAndApplyDeltas`, collected as extraction
	/// hints. The Server drains these into `runDrainedBatch` as
	/// `OP_KIND_MINER_EXTRACT` ops — the batch owns the authoritative native
	/// deposit decrement + output (native-wins); the hint-only worker never
	/// mutates the deposit.
	std::vector<v3s16> drainMinerPositions();

	/// F04 step 11 drained-batch live path: the typed transfer intents
	/// collected during the last `pollAndApplyDeltas`. The Server drains these
	/// into `runDrainedBatch` as `OP_KIND_TRANSFER` ops — the batch owns the
	/// native validation (source/dest lists against their preimages), the
	/// approved move (field-scoped postimages) and the ACTUAL per-intent
	/// result (reported by `factory_transfer_result_locked`). The C++ adapter
	/// NEVER applies an item move natively (the old `applyInventory` game
	/// rules are gone).
	std::vector<TransferIntentPayloadPod> drainTransferIntents();

	/// F05/B1 drained-batch live path: the coal-generator energy-burn hints
	/// collected during the last `pollAndApplyDeltas`. The Server drains these
	/// into `runDrainedBatch` as `OP_KIND_ENERGY_BURN` ops — the batch owns the
	/// authoritative native fuel decrement (field-scoped, CAS-revalidated,
	/// journaled once; native-wins). The C++ adapter NEVER applies the burn
	/// natively; the hint-only worker projection alone would be rolled back by
	/// the ~2 Hz native→mirror sync (the infinite-fuel bug).
	std::vector<EnergyBurnHint> drainEnergyBurns();

	/// Machine posée (hook onMapEditEvent MEET_ADDNODE).
	void onMachinePlaced(v3s16 pos, uint8_t machine_type);

	/// Machine retirée (hook onMapEditEvent MEET_REMOVENODE).
	void onMachineRemoved(v3s16 pos);

	/// (Re)cible la foreuse posée en `pos` : lit le node en dessous, initialise
	/// la meta du gisement si besoin et transmet la variante brute + la
	/// pureté au core Rust. Appelez après onMachinePlaced pour un miner.
	/// Doit être appelé avec l'environnement verrouillé.
	void updateMinerTarget(ServerEnvironment *env, v3s16 pos);

	/// Node de gisement retiré (hook onMapEditEvent MEET_REMOVENODE) : si une
	/// foreuse est posée au-dessus, sa cible est effacée (elle s'arrête).
	/// Doit être appelé avec l'environnement verrouillé.
	void onOreRemoved(ServerEnvironment *env, v3s16 ore_pos);

	/// Belt posé (hook onMapEditEvent MEET_ADDNODE). `direction` : param2
	/// du node (CPT2_FACEDIR). `speed` : vitesse belt (belt_mk1 = 8).
	void onBeltPlaced(v3s16 pos, uint8_t direction, uint8_t speed);

	/// Belt retiré (hook onMapEditEvent MEET_REMOVENODE).
	void onBeltRemoved(v3s16 pos);

	/// Poteau/batterie/panneau solaire posé (hook onMapEditEvent —
	/// groupe factory_power, hors machines/générateurs couplés par Rust
	/// via add_machine).
	/// `node_type` : 0=Pole, 1=Generator, 3=Storage, 4=DynamicGenerator.
	void onPowerNodePlaced(v3s16 pos, uint8_t node_type, uint32_t production,
			uint32_t demand, uint8_t priority, uint32_t capacity);

	/// Node électrique retiré (hook onMapEditEvent MEET_REMOVENODE).
	void onPowerNodeRemoved(v3s16 pos);

	/// Node de fluide posé (hook onMapEditEvent — groupe factory_fluid).
	/// `node_type` : 0=Pipe, 1=Pump, 2=Tank, 3=Boiler, 4=Turbine, 5=Refinery.
	void onFluidNodePlaced(v3s16 pos, uint8_t node_type);

	/// Node de fluide retiré (hook onMapEditEvent MEET_REMOVENODE).
	void onFluidNodeRemoved(v3s16 pos);

	/// Node logistique posé (hook onMapEditEvent — groupe factory_logistics).
	/// `logistics_type` : 0=Sorter, 1=Merger, 2=Splitter. `param2` : facedir.
	void onLogisticsPlaced(v3s16 pos, uint8_t logistics_type, uint8_t param2);

	/// Node logistique retiré (hook onMapEditEvent MEET_REMOVENODE).
	void onLogisticsRemoved(v3s16 pos);

	/// true pendant l'application de deltas — les hooks onMapEditEvent
	/// doivent l'ignorer pour éviter la ré-entrance.
	bool isApplyingDeltas() const { return m_applying_deltas; }

	uint32_t getBeltCount() const;

	uint32_t getPowerNetworkCount() const;

	uint32_t getPowerNodeCount() const;

	uint32_t getFluidNetworkCount() const;

	uint32_t getFluidNodeCount() const;

	uint32_t getLogisticsCount() const;

	// === Phase 6 : contenu ==================================================

	/// Heure du jour (0.0-1.0) — appelée à chaque step avant requestTick.
	void setTimeOfDay(float time_of_day);

	/// Jalon DiscoverOre : un minerai a été miné (drop collecté).
	void noteOreMined(uint16_t ore_item_id);

	/// Jalon BuildMachine : un node factory a été posé.
	void noteNodeBuilt(const std::string &node_name);

	/// F10 rule U3: may the named node be placed under the current
	/// progression ceiling? The Rust rule engine decides (registry
	/// placeability + unlock_tier <= ceiling); C++ only applies the answer.
	/// Nodes unknown to the Factuanti registry are engine-owned (true).
	bool nodeUnlocked(const std::string &name) const;

	/// F10 rule U1: is the named item unlocked under the current ceiling?
	/// Items unknown to the Factuanti registry are engine-owned (true) —
	/// the veto never gates non-Factuanti content.
	bool itemUnlocked(const std::string &name) const;

	/// Messages de jalons en attente de diffusion (remplis pendant
	/// pollAndApplyDeltas, vidés par le Server qui les diffuse en chat).
	std::vector<std::string> drainMilestoneMessages();

	// === Guidance plan §6-ter : ownership + quest credits =================

	/// One queued quest completion (player + feat id + title).
	struct QuestCompletion {
		std::string player;
		uint16_t quest_id;
		std::string title;
	};
	/// The placing player becomes the machine owner (retried until the Rust
	/// machine record exists).
	void notifyMachinePlacedBy(v3s16 pos, const std::string &player);
	/// A node dig (F07 chokepoint): feeds the quest counters.
	void notifyDig(const std::string &player, const std::string &node_name);
	/// A crafted result taken out of the craft grid (craft chokepoint).
	void notifyCraft(const std::string &player, const std::string &item,
			uint32_t count);
	/// The wielded stack changed (hand swap).
	void notifyHandSwap(const std::string &player, uint16_t item_id);
	/// An inventory snapshot (held-count objectives).
	void notifyInventorySnapshot(const std::string &player,
			const std::string &item, uint32_t count);
	/// A durable batch commit: credit production to machine owners.
	void notifyProductionCommit();
	/// Drain the queued quest completions (Server chat delivery).
	std::vector<QuestCompletion> drainQuestCompletions();
	/// Register a joined player in the Rust quest book / guidance.
	void notifyPlayerJoin(const std::string &player);
	/// The guidance view of a player (phase + objective progress).
	struct GuidanceView {
		uint8_t phase;
		uint32_t obj_done;
		uint32_t obj_total;
	};
	GuidanceView getGuidance(const std::string &player) const;
	/// The join/refresh guide formspec of a player (native labels + buttons).
	std::string buildGuideFormspec(const std::string &player) const;
	/// The human-readable name of a phase index (HUD + guide form).
	std::string phaseName(uint8_t phase) const;
	/// The guide-form submit decision (Rust-owned): 0 ignore, 1 close.
	uint8_t guideFormSubmit(const std::string &player,
			const std::string &fields) const;
	/// The current phase's objectives with done flags (HUD tracker).
	std::vector<std::pair<std::string, bool>> guidanceObjectives(
			const std::string &player) const;
	/// T0.1 refusal feedback: the chat text to send for a refusal reason, or
	/// the empty string when the reason is unknown or already delivered to
	/// this player this session (Rust-owned dedup; empty = send nothing).
	std::string refusalFeedback(const std::string &player,
			uint8_t reason) const;

	// === Phase 5 : formspecs UI ============================================

	/// Génère le formspec du node (FFI factory_get_node_formspec).
	/// string vide = pas de formspec pour ce node.
	std::string getNodeFormspec(v3s16 pos, const std::string &node_name) const;

	/// Access-aware variant for an acting player (§6-ter): empty string when
	/// `Private` hides it from this player.
	std::string getNodeFormspecFor(v3s16 pos, const std::string &node_name,
			const std::string &player) const;

	/// Soumet des champs de formspec (lignes "key=value\n").
	bool submitFormspecFields(v3s16 pos, const std::string &fields) const;

	// === Container content FFI (inventory-rust-authority Increment 1c) ======

	/// Container list layout at `pos` (non-locked read).
	bool containerInfo(v3s16 pos, FactoryContainerInfoPod &out) const;
	/// Create the authoritative container of a placed container node
	/// (chest lifecycle; a machine position refuses).
	bool containerCreate(v3s16 pos, const FactoryContainerListSpecPod *specs,
			uint32_t n_lists) const;
	/// Remove the authoritative container (the node was dug or replaced).
	bool containerRemove(v3s16 pos) const;
	/// True when an authoritative container exists at `pos`.
	bool containerAt(v3s16 pos) const;
	/// Read one list of the authoritative store (requires the active write
	/// transaction). Returns the filled slot count or UINT32_MAX on failure.
	uint32_t readContainerLocked(v3s16 pos, uint32_t list_index,
			FactoryContainerSlotPod *out_slots, uint32_t cap) const;
	/// Player action against the authoritative container content (requires
	/// the active write transaction; the caller holds the EnvAutoLock first).
	/// `player_key` is reserved for the ownership gating the 1f routing
	/// folds in.
	bool applyContainerPlayerActionLocked(v3s16 pos, const char *player_key,
			const FactoryContainerActionPod &action,
			FactoryContainerActionResultPod &out) const;

	// === Player inventory FFI (inventory-rust-authority Increment 2a) =======

	/// True when a player inventory store exists (canonical key = player
	/// name). Non-locked (lifecycle query).
	bool playerInventoryAt(const std::string &player_key) const;
	/// Create the authoritative inventory for a player (bootstrap / 2b load
	/// hook): the lists are created with their engine shapes. False when a
	/// store already exists — the authority is never replaced after the first
	/// touch. Non-locked.
	bool playerInventoryCreate(const std::string &player_key,
			const FactoryPlayerListSpecPod *specs, uint32_t n_lists) const;
	/// Seed one list's slots — the bootstrap: push the native contents ONCE.
	/// False when the store or list is absent or the shape mismatches.
	/// Non-locked.
	bool playerInventorySeed(const std::string &player_key,
			const std::string &list_name,
			const FactoryContainerSlotPod *slots, uint32_t n_slots) const;
	/// Read one list of the authoritative player inventory (the mirror
	/// rebuild source; requires the active write transaction). Returns the
	/// filled slot count or UINT32_MAX on failure.
	uint32_t readPlayerInventoryLocked(const std::string &player_key,
			const std::string &list_name, FactoryContainerSlotPod *out_slots,
			uint32_t cap) const;
	/// Player action against the authoritative player inventory (Increment
	/// 2b; requires the active write transaction; the caller holds the
	/// EnvAutoLock first).
	bool applyPlayerInventoryActionLocked(const std::string &player_key,
			const FactoryPlayerActionPod &action,
			FactoryPlayerActionResultPod &out) const;
	/// Player craft predict/apply (Increment 2b-iii; require the active write
	/// transaction; the caller holds the EnvAutoLock first). Predict is
	/// READ-ONLY (the shapeless match output identity); apply is ONE craft
	/// iteration (re-match + the craftresult[0] full-fit gate + consume +
	/// add). False on guard/handle/lock failure.
	bool craftPredictLocked(const std::string &player_key,
			FactoryPlayerCraftResultPod &out) const;
	bool craftApplyLocked(const std::string &player_key,
			FactoryPlayerCraftResultPod &out) const;

	// === Container node lifecycle (inventory-rust-authority Increment 1d) ===

	/// Create the Rust-authoritative content store of a placed non-machine
	/// `has_inventory` node (the chest lifecycle; machines keep their
	/// inventories in the sim `Machine` arrays). The list sizes come from the
	/// node registration infos (the same source `createMachineMetadata`
	/// reads); a machine position, a node without an inventory, or an
	/// existing container refuses (never double-stored). Non-locked
	/// (placement lifecycle).
	void onContainerNodePlaced(v3s16 pos, const std::string &nodename);
	/// Remove the authoritative container store (the node was dug or
	/// replaced). Positions without a store are silently ignored (the same
	/// discipline as the other removal hooks). Non-locked (lifecycle).
	void onContainerNodeRemoved(v3s16 pos);

	// === Phase 5c : transport de commandes générique (F02) =================

	/// Dispatche une commande `/factuanti_*` vers son handler de feature Rust
	/// et collecte la réponse (chat / formspec en lecture seule) dans `out`.
	/// Retourne false si le bridge n'est pas initialisé ou si Rust refuse le
	/// dispatch. L'appelant applique la réponse via les paquets stock
	/// (chat / TOCLIENT_SHOW_FORMSPEC) ; la vue est en lecture seule.
	bool dispatchCommand(const std::string &command,
			const std::string &args, uint32_t peer_id,
			CommandResult &out) const;

	/// F02 step 4: the privilege a command requires ("" = an every-player or
	/// unknown command — no gate). The caller enforces it with
	/// Server::checkPriv() BEFORE dispatchCommand, so a priv-gated command
	/// rejects a lacking peer before any mutation.
	std::string commandRequiredPriv(const std::string &command) const;

	/// Increment 3a: dispatch a MUTATING command under the active
	/// SimWriteTransaction (the caller holds the engine EnvAutoLock first and
	/// bootstraps the player's store before this call). `out` carries the
	/// response + the mutation report (inventory_mutated / affected_player).
	/// Returns false on a null handle, a missing transaction or bad arguments.
	bool dispatchCommandMut(const std::string &command,
			const std::string &args, const std::string &player_key,
			uint32_t peer_id, uint32_t wield_index, CommandResult &out) const;
	/// True when `command` is a registered command (the dispatcher matches a
	/// parsed chat command against the registry).
	bool commandIsRegistered(const std::string &command) const;
	/// True when `command`'s handler mutates the sim (the caller dispatches it
	/// under a transaction + rebuilds the affected mirror afterwards).
	bool commandMutates(const std::string &command) const;

	/// Un formspec factory ouvert (suivi pour le rafraîchissement périodique).
	struct OpenFormspec {
		uint16_t peer_id; // session_t
		v3s16 pos;
		std::string last_formspec;
	};

	/// F02 step 3: a read-only session form (a feature view — tech tree,
	/// scanner, stats, logistics, weather — shown through the stock
	/// TOCLIENT_SHOW_FORMSPEC). The session record binds the server-generated
	/// nonce to the owning peer, the view kind and the last-shown form name;
	/// the form is READ-ONLY (every mutating field is rejected at submit). The
	/// nonce is stable across refreshes and the record is pruned on disconnect.
	struct SessionForm {
		uint16_t peer_id;        // session_t — the owning peer
		std::string kind;        // the view kind ("tech", "scan", ...)
		uint64_t nonce;          // server-generated, unique among live sessions
		std::string last_shown;  // the last-shown form name (validation)
		bool read_only;          // session forms are always read-only
	};

	/// Liste mutable des formspecs ouverts — gérée par les fonctions
	/// formspec_bridge (track/untrack/refresh).
	std::vector<OpenFormspec> &openFormspecs() { return m_open_formspecs; }
	const std::vector<OpenFormspec> &openFormspecs() const { return m_open_formspecs; }

	/// F02 step 3: the live read-only session forms (géré par formspec_bridge).
	std::vector<SessionForm> &sessionForms() { return m_session_forms; }
	const std::vector<SessionForm> &sessionForms() const { return m_session_forms; }

	/// F02 step 3: allocate a fresh session nonce (monotonic, unique among
	/// live sessions — the peer/kind/last-shown binding is the security
	/// boundary, the nonce only disambiguates concurrent sessions).
	uint64_t nextSessionNonce();

	// --- API machines (phase 5 : formspecs) ---
	// F04 step 12: the per-machine inventory mutators (machinePutInput /
	// machineTakeOutput) and the machine counter are DELETED — direct mirror
	// mutations outside the drained batch were a second game-rules path.
	// Machine inventory moves ride the batch (OP_KIND_TRANSFER) and the
	// commit reconciles the mirrors.
	bool setMachineRecipe(v3s16 pos, uint16_t recipe_id);

	// --- Mapping items ---
	/// Nom C++ d'un item Rust par son ID ("" si inconnu).
	std::string itemIdToName(uint16_t item_id) const;
	/// ID Rust d'un item C++ par son nom (0 si inconnu).
	uint16_t itemNameToId(const std::string &name) const;

	/// Benchmark standalone : durée moyenne par tick (secondes), -1.0 en
	/// cas d'erreur. Usage : outils de dev uniquement.
	static double benchmarkMachines(uint32_t count, uint32_t ticks);

	static double benchmarkBelts(uint32_t count, uint32_t ticks);

	static double benchmarkPower(uint32_t count);

	static double benchmarkFluids(uint32_t count, uint32_t ticks);

private:
	FactoryHandle *m_handle = nullptr;

	// Arène fixe pour les deltas (resize impossible : SimDelta n'a pas de
	// Default). Rust remplit les `capacity` premières entrées.
	std::unique_ptr<SimDeltaPod[]> m_delta_buffer;
	uint32_t m_delta_buffer_capacity = 4096;

	bool m_applying_deltas = false;

	std::unordered_map<uint16_t, std::string> m_item_id_to_name;
	std::unordered_map<std::string, uint16_t> m_item_name_to_id;

	/// Formspecs factory ouverts (phase 5) — gérés par formspec_bridge.
	std::vector<OpenFormspec> m_open_formspecs;

	/// F02 step 3: live read-only session forms — gérés par formspec_bridge.
	std::vector<SessionForm> m_session_forms;
	/// F02 step 3: the monotonic session-nonce allocator (unique among live
	/// sessions; never reused while a session lives).
	uint64_t m_session_nonce_counter = 0;

	/// Messages de jalons en attente (phase 6) — diffusés en chat par le
	/// Server après pollAndApplyDeltas.
	std::vector<std::string> m_pending_milestone_messages;

	/// Pending machine-owner assignments (pos + player), retried each poll
	/// until the Rust machine record exists.
	std::vector<std::pair<v3s16, std::string>> m_pending_machine_owners;
	void drainPendingMachineOwners();

	/// F04 drained-batch live path: recipe-machine cycle positions collected
	/// during pollAndApplyDeltas, drained by the Server into runDrainedBatch.
	std::vector<v3s16> m_pending_cycle_positions;

	/// F07 drained-batch live path: drill positions whose mining cycle
	/// completed, collected during pollAndApplyDeltas, drained by the Server
	/// into runDrainedBatch as OP_KIND_MINER_EXTRACT ops.
	std::vector<v3s16> m_pending_miner_positions;

	/// F04 step 11: typed transfer intents collected during
	/// pollAndApplyDeltas, drained by the Server into runDrainedBatch as
	/// OP_KIND_TRANSFER ops. Capped so a stuck frontier (an item waiting for
	/// batch approval re-emits its intent every tick) can never grow without
	/// bound: the oldest hints are dropped — the item stays at source and is
	/// re-hinted by the next tick.
	static const size_t MAX_PENDING_TRANSFERS = 4096;
	std::vector<TransferIntentPayloadPod> m_pending_transfers;

	/// F05/B1: coal-generator energy-burn hints collected during
	/// pollAndApplyDeltas, drained by the Server into runDrainedBatch as
	/// OP_KIND_ENERGY_BURN ops. Capped like the transfer hints: a generator that
	/// keeps re-projecting a burn the batch has not committed yet can never
	/// grow without bound — the oldest hints are dropped and re-projected by
	/// the next tick (the native store is the authority, never the hint).
	static const size_t MAX_PENDING_ENERGY_BURNS = 4096;
	std::vector<EnergyBurnHint> m_pending_energy_burns;

	void buildItemMaps();
	void applyDelta(const SimDeltaPod &delta, ServerEnvironment *env);
};

/// Result of the engine-side default dig for a Factuanti node. The caller
/// (Server::handleCommand_Interact) uses it to decide whether to send a
/// refusal chat and inventory sync; node prediction is fixed up from the
/// actual readback (a kept ore node is not air, so a wrong prediction is
/// reverted honestly).
enum class FactuantiDigResult {
	NotFactuanti,        ///< Not a Factuanti node; engine default dig applies.
	Dug,                 ///< Non-ore node removed and its drop given.
	OreExtracted,        ///< Ore: one unit extracted; node kept or stone when exhausted.
	RefusedInventoryFull,///< Ore: the full yield does not fit; nothing mutated.
	RefusedEmpty,        ///< Ore: counter at initialized zero; nothing mutated.
	RefusedNotDiggable,  ///< Forest & tools wave: the node is not diggable
		///< with the wielded tool (an ore deposit requires a pickaxe);
		///< nothing mutated, the node is kept.
};

/// Minage défaut côté moteur pour un node Factuanti (phase 6) : les nodes
/// enregistrés depuis Rust n'ont pas de callback Lua on_dig — sans ceci,
/// les miner un node ne retirait rien.
///
/// Ore deposits route through the locked drained batch (F07): Rust is the
/// single authority for the dig decision (full-inventory preflight, first-use
/// init, depletion and discovery) and the engine keeps inventory storage — the
/// batch applies the player yield + deposit counter postimages atomically under
/// the batch CAS. One manual dig withdraws exactly one deposit unit
/// (MANUAL_DIG_UNITS) and yields one raw item of the deposit's purity grade;
/// the node is KEPT on every outcome (the node→stone transition is a separate
/// increment), so the caller's prediction fixup reverts a predicted removal.
/// When the player inventory cannot accept the full yield the dig is refused
/// before any mutation (RefusedInventoryFull) so the caller can send a chat
/// notice; a leftover is never dropped and the counter is never decremented
/// first. `persistence` runs the batch; when null (or the batch fails closed)
/// the dig is refused without mutation.
///
/// Non-ore Factuanti nodes keep the remove-and-drop behaviour (drop_item_id:
/// -1 = the node itself, >0 = a simulation item, 0 = nothing) plus the
/// forest & tools wave chance drop (drop_chance_item_id/percent, e.g. the
/// tree sapling) and the tool wear of the wielded pickaxe (the engine
/// DigParams formula applied through ItemStack::addWear — a broken tool is
/// removed).
///
/// Forest & tools wave: the engine dig rules gate Factuanti nodes
/// natively — getDigParams decides diggability from the node groups (the
/// ore deposits carry dig_immediate = 0) and the wielded tool's group caps;
/// a dig that is not diggable with the tool NOR the bare hand is refused
/// (RefusedNotDiggable) before any mutation. This makes the ore gate
/// authoritative for the native path in every mode (the multiplayer
/// anti-cheat path already refuses such digs before the call).
///
/// Retourne NotFactuanti si le node n'est pas un node Factuanti (comportement
/// inchangé — nada à faire). Doit être appelé avec l'environnement verrouillé.
FactuantiDigResult digFactuantiNode(ServerEnvironment *env, PlayerSAO *digger,
		v3s16 pos, FactoryBridge *bridge,
		NativePersistenceAdapter *persistence);

} // namespace factuanti