// F08 persistence FFI declarations (guide 11a F08 §4.6/§5, §0.3 drained
// batch boundary). The POD structs mirror the Rust `#[repr(C)]` types in
// `factory_rust/src/types.rs` byte-for-byte — keep the two in sync.
//
// Store key conventions (adapter-level contract):
// - map block store key: 12 bytes = 3 × i32 LE block coordinates;
// - per-node nodemeta entries inside a block store use the key/list-name
//   convention `pos(12 bytes LE i32×3) || 0x00 || field-or-list name`.
//
// Callback contract: the provider/applier callbacks run inside the locked
// FFI scope and must not re-enter the FFI. Buffers the out PODs point to
// must remain valid until the calling FFI function returns (use member
// scratch, not stack locals).

#pragma once

#include <cstdint>

extern "C" {

// === Raw store capture PODs (§4.4) ==========================================

struct FactoryRawNodePod {
	uint32_t content_id;
	uint8_t param1;
	uint8_t param2;
	uint8_t _pad;
};

struct FactoryRawMetaPod {
	const uint8_t *key;
	uint32_t key_len;
	const uint8_t *value;
	uint32_t value_len;
};

struct FactoryRawSlotPod {
	uint32_t slot_index;
	uint32_t item_id;
	uint32_t count;
	uint32_t _pad;
};

struct FactoryRawListPod {
	const uint8_t *name;
	uint32_t name_len;
	uint32_t list_size;
	uint32_t slot_count;
	const FactoryRawSlotPod *slots;
};

struct FactoryRawMapBlockPod {
	const FactoryRawNodePod *nodes;
	uint32_t node_count;
	const FactoryRawMetaPod *metadata;
	uint32_t metadata_count;
	const FactoryRawListPod *lists;
	uint32_t list_count;
};

struct FactoryRawPlayerPod {
	const FactoryRawListPod *lists;
	uint32_t list_count;
};

/// The store provider callback: fill `out_map` (class 0) or `out_player`
/// (class 1) with the raw engine fields of the store. Returns 1 when the
/// store is readable, 0 when unreadable/absent.
typedef uint8_t (*FactoryStoreProviderFn)(uint32_t store_class,
		const uint8_t *key, uint32_t key_len,
		FactoryRawMapBlockPod *out_map,
		FactoryRawPlayerPod *out_player,
		void *user_data);

/// The store applier callback: Rust decoded the store's canonical postimage
/// and hands the raw engine fields; apply them to the engine. Returns 1
/// applied, 0 failed.
typedef uint8_t (*FactoryStoreApplierFn)(uint32_t store_class,
		const uint8_t *key, uint32_t key_len,
		const FactoryRawMapBlockPod *map_block,
		const FactoryRawPlayerPod *player,
		void *user_data);

// === Batch boundary PODs (§0.3/§4.6) ========================================

/// One drained-batch hint (collected OUTSIDE the locks). kind 1 =
/// RecipeCycleOperation, 2 = ManualDigOperation (F07), 3 =
/// MinerExtractOperation (F07), 4 = OP_KIND_TRANSFER (F04 step 11), 5 =
/// OP_KIND_FORMSPEC_SUBMIT (F02 step 6). The `player_key`/`ore_name` fields
/// carry the ManualDig operation's digger identity and dug deposit node name
/// (zero for every other kind). The transfer fields carry the `TransferIntent`
/// contract (roadmap §6.4) for OP_KIND_TRANSFER hints; the `fields` buffer
/// carries the serialized formspec fields for OP_KIND_FORMSPEC_SUBMIT.
struct FactoryBatchOpPod {
	uint32_t kind;
	int16_t x;
	int16_t y;
	int16_t z;
	uint16_t _pad;
	// F07 manual dig: the canonical player store key length (the player name,
	// UTF-8); 0 for every other kind. A key of 0 (or longer than the buffer)
	// fails the dig closed.
	uint32_t player_key_len;
	// F07 manual dig: the canonical player store key (the player name).
	uint8_t player_key[64];
	// F07 manual dig: the dug ore deposit node name length; 0 otherwise.
	uint32_t ore_name_len;
	// F07 manual dig: the dug ore deposit node name (e.g.
	// "factuanti:ore_iron"); Rust validates it through the single OreIdentity
	// authority (fail closed on an unknown/truncated name).
	uint8_t ore_name[32];
	// F04 step 11 transfer fields (OP_KIND_TRANSFER only; zero for the other
	// kinds). The SOURCE endpoint is x/y/z, the destination to_x/to_y/to_z.
	// Mirrors the Rust `TransferIntent` payload (roadmap §6.4).
	int16_t from_slot; ///< -1 = first fitting slot, >= 0 = exact slot.
	int16_t to_slot;   ///< -1 = first fitting slot, >= 0 = exact slot.
	uint16_t item_id;  ///< The moved stack's item.
	uint16_t count;    ///< The requested count — the ACTUAL moved is reported
	                  /// by factory_transfer_result_locked.
	uint8_t from_list; ///< 0 = "input", 1 = "output" (native list selector).
	uint8_t to_list;   ///< 0 = "input", 1 = "output" (native list selector).
	uint16_t _pad2;    ///< Alignment padding (must be 0).
	int16_t to_x;      ///< Destination endpoint position.
	int16_t to_y;
	int16_t to_z;
	uint16_t _pad3;    ///< Alignment padding (must be 0).
	uint64_t intent_id; ///< UINT64_MAX = the batch allocates the monotonic
	                    /// id; an explicit id is validated against the
	                    /// allocation/completed high-waters.
	// F02 step 6 submit fields (OP_KIND_FORMSPEC_SUBMIT only; zero for the
	// other kinds). `fields` carries the serialized "key=value\n" formspec
	// fields of the accepted submit; x/y/z the node position. Rust strictly
	// parses the KNOWN fields and returns the complete poststate or a
	// refusal; a refused submit produces no journal record and no generation
	// bump. An oversized submit (fields_len beyond the buffer) fails closed.
	uint32_t fields_len;
	uint8_t fields[256];
};

/// F04 step 11 (roadmap §6.4): one ACTUAL transfer result of the committed
/// batch, reported by `factory_transfer_result_locked` inside the commit's
/// locked scope. `status`: 0 applied, 1 source changed, 2 dest limited/full,
/// 3 metadata skip, 4 invalid, 5 stale generation, 6 duplicate/replay.
/// `moved` is the actual absorbed count — the remainder stayed at source.
/// Mirror of the Rust `FactoryTransferResultPod` (types.rs) — keep in sync.
struct FactoryTransferResultPod {
	uint64_t intent_id; ///< The issued intent id.
	uint32_t status;    ///< The per-intent outcome (see above).
	uint32_t moved;     ///< The ACTUAL moved count.
};

/// One native PLAYER inventory write of the approved poststate (F07 manual
/// dig): the full slot value for (list, slot) of the player identified by
/// `player_key`. Mirror of the Rust `FactoryPlayerWritePod` (types.rs) — keep
/// in sync. `list_name` is NUL-terminated ("main"); the C++ sets the player
/// stack to exactly this value (the native-wins apply pattern shared with
/// `FactoryInvWritePod`).
struct FactoryPlayerWritePod {
	// The canonical player store key length (the player name).
	uint32_t player_key_len;
	// The canonical player store key (the player name, UTF-8).
	uint8_t player_key[64];
	// NUL-terminated destination list name ("main").
	uint8_t list_name[16];
	uint32_t slot_index;
	uint32_t item_id;
	uint32_t count;
	uint32_t _pad;
};

/// One native inventory write of the approved poststate (full slot value).
struct FactoryInvWritePod {
	int16_t x;
	int16_t y;
	int16_t z;
	int16_t _pad;
	uint8_t list_name[16]; // NUL-terminated ("input"/"output")
	uint32_t slot_index;
	uint32_t item_id;
	uint32_t count;
};

/// One native node-metadata field write of the approved poststate (F07): set
/// the nodemeta field `key` at (x, y, z) to the NUL-terminated `value`.
/// Mirror of the Rust `FactoryMetaWritePod` (types.rs) — keep in sync.
struct FactoryMetaWritePod {
	int16_t x;
	int16_t y;
	int16_t z;
	int16_t _pad;
	uint8_t key[16];    // NUL-terminated field name ("ore_remaining")
	uint8_t value[32];  // NUL-terminated value (decimal counter or ore_type)
	uint32_t value_len; // value byte length excluding the NUL
	uint32_t _pad2;
};

/// One touched native store of a prepared batch (readback verification). Map
/// block keys are 12 bytes (3 × i32 LE block coordinates); player keys are the
/// canonical player id (the player name, up to 64 bytes — the buffer must hold
/// a full player name so the readback verification can re-capture the player
/// store).
struct FactoryStoreRefPod {
	uint32_t store_class;
	uint8_t key[64];
	uint32_t key_len;
	uint8_t postimage_hash[32];
};

/// The prepare result: caller-owned `stores`/`writes` buffers with
/// capacities; Rust fills at most the capacity and reports true counts.
struct FactoryBatchPrepareOutPod {
	// 0 ok, 1 refused, 2 read-only, 3 cap exceeded, 4 invalid,
	// 5 not initialized, 6 internal.
	uint32_t status;
	uint64_t batch_id;
	uint8_t prepared_hash[32];
	uint32_t store_count;
	uint32_t write_count;
	FactoryStoreRefPod *stores;
	uint32_t stores_cap;
	FactoryInvWritePod *writes;
	uint32_t writes_cap;
	// F07: native node-metadata writes of the approved poststate (the deposit
	// ore_remaining counter). Caller-owned buffer of meta_writes_cap entries.
	FactoryMetaWritePod *meta_writes;
	uint32_t meta_write_count;
	uint32_t meta_writes_cap;
	// F07 manual dig: native PLAYER inventory writes of the approved
	// poststate (the 1-unit yield placed in the digger's "main" list).
	// Caller-owned buffer of player_writes_cap entries.
	FactoryPlayerWritePod *player_writes;
	uint32_t player_write_count;
	uint32_t player_writes_cap;
	// F07 manual dig: the decision of the batch's OP_KIND_MANUAL_DIG op.
	// 0 = no manual dig / not applicable (or a corrupt deposit), 1 = Extract,
	// 2 = RefusedInventoryFull, 3 = RefusedEmpty. The C++ dig handler uses
	// this for the refusal chat + prediction fixup.
	uint32_t manual_dig_decision;
	// 1 when the manual dig exhausted the deposit (initialized zero counter).
	uint32_t manual_dig_exhausted;
};

// === Recovery/status PODs (§6.1) ============================================

/// The recovery result (scalars only; the Loaded path is applied to the
/// simulation inside the call).
struct FactoryRecoverOutPod {
	// 0 fresh, 1 loaded, 2 prepared, 3 quarantined.
	uint32_t plan;
	uint32_t quarantine_reason;
	// 0 roll-forward, 1 commit-only (plan == 2).
	uint32_t prepared_resolution;
	uint32_t prepared_store_count;
	uint32_t verification_store_count;
	uint64_t journal_valid_bytes;
	uint64_t next_intent_id;
	uint64_t committed_through_batch;
	uint32_t machines_applied;
	uint32_t machines_created;
	uint32_t belts_applied;
	uint32_t belts_created;
	uint32_t logistics_applied;
	uint32_t power_applied;
	uint32_t fluid_applied;
	uint8_t progression_applied;
	uint8_t _pad[7];
};

struct FactoryPersistenceStatusPod {
	uint8_t read_only;
	uint32_t quarantine_reason;
	uint64_t retention_bytes;
	uint64_t next_intent_id;
	uint64_t committed_through_batch;
	uint8_t initialized;
	uint8_t _pad[3];
};

// === Functions ===============================================================

/// Attach a persistence manager to a world path (F08 §5 step 1).
bool factory_persistence_init(void *handle, const char *world_path);

/// Startup recovery. origin: 0 = proven-new world, 1 = existing/unknown.
/// Returns 0 ok, 1 invalid, 2 internal, 3 read-only, 4 cap, 5 not init.
uint32_t factory_persistence_recover(void *handle, uint32_t origin,
		FactoryStoreProviderFn provider, void *provider_user_data,
		FactoryRecoverOutPod *out);

/// Apply one roll-forward store's postimage (recovery plan 2). Rust writes
/// the expected postimage hash (32 bytes) to `out_postimage_hash` for
/// readback verification. Returns 1 applied, 0 failed.
uint32_t factory_prepared_apply(void *handle, uint32_t store_index,
		FactoryStoreApplierFn applier, void *user_data,
		uint8_t *out_postimage_hash);

/// Verify one touched store of the prepared batch against its recorded
/// postimage hash (provider captures the live store). *out_match receives 1
/// on match. Returns 0 ok, 1 invalid, 2 internal, 5 not init.
uint32_t factory_prepared_verify_store(void *handle, uint32_t store_index,
		FactoryStoreProviderFn provider, void *provider_user_data,
		uint8_t *out_match);

/// Complete the recovery-resolved prepared batch (sole commit/close path).
uint32_t factory_persistence_finish_prepared(void *handle);

/// Save a snapshot; writes the snapshot ID. Returns 0 ok / 3 read-only /
/// 5 not init.
uint32_t factory_persistence_save_snapshot(void *handle, uint64_t *out_id);

/// Maybe run the 60 s / 8 MiB checkpoint. Returns 1 ran, 0 deferred,
/// 3 read-only.
uint32_t factory_persistence_maybe_checkpoint(void *handle);

/// The persistence status. Returns 0 ok, 1 invalid, 5 not init.
uint32_t factory_persistence_status(void *handle,
		FactoryPersistenceStatusPod *out);

/// Canonicalize a raw store capture into its domain-separated §4.4 hash
/// (readback verification). Returns 1 on success, 0 invalid.
uint8_t factory_canonical_store_hash(uint32_t store_class,
		const FactoryRawMapBlockPod *map_block,
		const FactoryRawPlayerPod *player, uint8_t *out_hash);

/// Prepare a drained batch (§0.3). Returns 0 ok (see out->status for the
/// batch result), 1 invalid args, 2 internal, 7 no active write transaction
/// (F04 guard discipline — fail fast).
uint32_t factory_batch_prepare_locked(void *handle,
		const FactoryBatchOpPod *ops, uint32_t op_count,
		FactoryStoreProviderFn provider, void *provider_user_data,
		FactoryBatchPrepareOutPod *out);

/// F07 first-use init: supply the world seed so the drained batch derives the
/// deterministic init candidate (grade + capacity) for a deposit first
/// extracted while still Uninitialized. Runtime-only (never persisted);
/// idempotent — the adapter calls it before each prepare. Until it is called,
/// an Uninitialized deposit fails closed (refused) rather than initializing
/// from a wrong seed.
void factory_set_world_seed(void *handle, uint64_t seed);

/// Commit a prepared batch (sole commit/close path). Returns 0 ok,
/// 1 invalid, 2 internal, 3 read-only, 5 not initialized, 7 no active write
/// transaction (F04 guard discipline — fail fast).
uint32_t factory_batch_commit_locked(void *handle, uint64_t batch_id);

/// F04 step 11 (roadmap §6.4): drain the ACTUAL transfer results of the last
/// durable commit inside the commit's locked scope. Returns the number of
/// results filled; when the true count exceeds `cap`, nothing is drained and
/// the true count is returned (never truncated). A pure reporter — it never
/// mutates the simulation, never bumps a generation, never writes a journal
/// record. Returns 0 without a write transaction or an invalid handle.
uint32_t factory_transfer_result_locked(void *handle,
		FactoryTransferResultPod *out, uint32_t cap);

/// F04 SimWriteTransaction guard discipline: the locked write scope a drained
/// batch runs in. The adapter opens it AFTER holding the engine EnvAutoLock
/// (lock order: environment first, Rust side second) and closes it BEFORE
/// releasing EnvAutoLock (reverse order). At most one transaction is active per
/// handle; a nested or cross-thread begin fails. Every `_locked` mutation FFI
/// fails fast (status 7) unless the calling thread owns the active transaction.
/// Returns true on success.
bool factory_write_transaction_begin(void *handle);
bool factory_write_transaction_end(void *handle);

/// Commit-time native CAS revalidation (F04 §5 step 7): after `prepared` and
/// BEFORE the native apply, re-probe every touched store and compare its live
/// canonical hash against the recorded preimage hash. Returns 0 when every
/// preimage still matches, 7 (PERSIST_STATUS_CAS_MISMATCH) on the first
/// divergent/unreadable store — the caller must then STOP (no apply, no
/// commit), leaving the record prepared so recovery enters read-only. Also
/// returns 1 invalid, 2 internal, 3 read-only, 5 not initialized, 7 no active
/// write transaction.
uint32_t factory_batch_verify_preimages_locked(void *handle,
		FactoryStoreProviderFn provider, void *provider_user_data);

} // extern "C"