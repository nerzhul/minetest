// F08 NativePersistenceAdapter (guide 11a F08 §0.3): the thin C++ side of
// the Factuanti persistence lifecycle. Owns nothing authoritative — the Rust
// PersistenceManager owns the save format; this adapter captures canonical
// native stores from the engine, applies approved field-scoped postimages,
// performs the grouped per-database durable save and verifies readback
// hashes. It never makes an independent gameplay decision and never retains
// a parallel authoritative simulation.

#pragma once

#include "factuanti/factory_persistence.h"

#include <array>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

#include "irr_v3d.h"

struct FactoryHandle;
class ServerEnvironment;

namespace factuanti {

/// The recovery outcome handed to the Server wiring (§6.1).
enum class PersistenceRecovery {
	/// Proven legitimate new world: fresh Rust-owned state.
	Fresh,
	/// Committed state loaded and applied to the simulation.
	Loaded,
	/// An unresolved prepared batch must be completed through
	/// `completePreparedRecovery()` (native apply + grouped save +
	/// readback + sole commit append).
	Prepared,
	/// Read-only quarantine: mutations are refused, native data stays
	/// intact for inspection/repair. The reason is in `status()`.
	Quarantined,
};

/// F04 `SimWriteTransaction` (guide 11a F04 step 1 / §4): the locked write
/// scope a drained batch runs in. Opens the Rust write transaction on
/// construction — the caller MUST already hold the engine `EnvAutoLock` (lock
/// order: environment first, Rust side second) — and closes it on destruction
/// (reverse order). Non-copyable. While open, every `_locked` mutation FFI is
/// guarded to this thread and fails fast otherwise.
class SimWriteTransaction {
public:
	explicit SimWriteTransaction(FactoryHandle *handle);
	~SimWriteTransaction();

	SimWriteTransaction(const SimWriteTransaction &) = delete;
	SimWriteTransaction &operator=(const SimWriteTransaction &) = delete;

	/// True when the transaction opened successfully (the caller may proceed
	/// with the drained batch). False means the guard is not held (a nested or
	/// cross-thread begin, or an invalid handle) and mutations must not run.
	bool isOpen() const { return m_open; }

private:
	FactoryHandle *m_handle = nullptr;
	bool m_open = false;
};

/// The result of a drained batch run (F07): whether it committed plus the
/// F07 manual-dig decision when the batch carried an `OP_KIND_MANUAL_DIG` op.
/// Filled by `runDrainedBatch` when the caller passes an out pointer (the C++
/// dig handler reads `manual_dig_decision` for the refusal chat + prediction
/// fixup).
struct DrainedBatchOutcome {
	/// True when the batch committed (the full durable cycle completed).
	bool committed = false;
	/// The prepare out-pod status (0 ok, 1 refused, 2 read-only, 3 cap,
	/// 4 invalid, 5 not initialized, 6 internal). Meaningful when prepare ran.
	uint32_t prepare_status = 0;
	/// F07 manual dig: the decision of the batch's OP_KIND_MANUAL_DIG op.
	/// 0 = none/not applicable (or a corrupt deposit), 1 = Extract,
	/// 2 = RefusedInventoryFull, 3 = RefusedEmpty.
	uint32_t manual_dig_decision = 0;
	/// 1 when the manual dig exhausted the deposit (initialized zero counter).
	uint32_t manual_dig_exhausted = 0;
};

class NativePersistenceAdapter {
public:
	NativePersistenceAdapter() = default;
	~NativePersistenceAdapter() = default;
	NativePersistenceAdapter(const NativePersistenceAdapter &) = delete;
	NativePersistenceAdapter &operator=(const NativePersistenceAdapter &) = delete;

	/// Attach to a bridge handle + engine environment and bind the Rust
	/// persistence manager to `world_path` (F08 §5 step 1).
	bool init(FactoryHandle *handle, ServerEnvironment *env,
			const std::string &world_path);

	/// Startup recovery (BEFORE any new mutation): runs the §6.1 decision
	/// engine with the live native-store provider. The Loaded path is
	/// applied to the simulation inside the FFI call.
	PersistenceRecovery recover(bool proven_new_world);

	/// Complete a Prepared recovery: apply the roll-forward postimages
	/// through the engine applier, grouped durable save per database,
	/// readback hash verification, then the sole commit append + Rust delta
	/// application. For CommitOnly resolutions only verification + commit
	/// run. Returns false when any step fails (the world stays read-only
	/// via the Rust manager's own guards).
	bool completePreparedRecovery();

	/// Save a snapshot of the current committed Rust state (admin/shutdown
	/// path). Returns false on failure (previous good state intact).
	bool saveSnapshot();

	/// Maybe run the 60 s / 8 MiB checkpoint (call periodically from the
	/// step loop). Returns 1 when a checkpoint ran, 0 when deferred,
	/// negative on error/read-only.
	int maybeCheckpoint();

	/// Whether the world is in read-only recovery mode (§5 step 9).
	bool isReadOnly();

	/// The quarantine reason (0 when not quarantined; log-friendly).
	uint32_t quarantineReason();

	/// Batch boundary (F04/F08 §0.3): prepare a drained batch from hints
	/// collected OUTSIDE the locks. Returns false on FFI-level errors; the
	/// batch result is `out.status` (0 ok, 1 refused, 2 read-only, 3 cap,
	/// 4 invalid, 5 not initialized, 6 internal).
	bool batchPrepare(const std::vector<FactoryBatchOpPod> &hints,
			FactoryBatchPrepareOutPod &out);

	/// Commit a prepared batch after the native apply is durable and every
	/// touched store's readback verified. Returns false on failure.
	bool batchCommit(uint64_t batch_id);

	/// Run one drained batch through the full durable cycle (F04 §0.3 /
	/// roadmap §6.3): open the `SimWriteTransaction`, prepare, CAS-revalidate
	/// the touched preimages, apply the native writes (machine inventories,
	/// F07 deposit metadata and F07 manual-dig PLAYER inventories), grouped
	/// durable save (map blocks + touched players), readback verification, then
	/// the sole commit. Returns true only when the batch committed. The caller
	/// MUST hold the engine `EnvAutoLock`.
	///
	/// On a prepare refusal / CAS mismatch / save or readback failure the batch
	/// is NOT committed: the prepared record (when it exists) is left for the
	/// §6.1 recovery decision table (roll-forward or read-only quarantine).
	/// When `outcome` is non-null it is filled with the commit result and the
	/// F07 manual-dig decision (even on a refusal).
	bool runDrainedBatch(const std::vector<FactoryBatchOpPod> &hints,
			DrainedBatchOutcome *outcome = nullptr);

	/// Apply a prepare result's native apply plan (nodemeta inventory
	/// writes). Returns the number of writes applied. Must run with the
	/// environment locked.
	uint32_t applyWrites(const FactoryInvWritePod *writes,
			uint32_t count);

	/// Apply a prepare result's native node-metadata writes (F07: the deposit
	/// `ore_remaining` counter). Sets each nodemeta field to its exact value.
	/// Returns the number of writes applied. Must run with the environment
	/// locked.
	uint32_t applyMetaWrites(const FactoryMetaWritePod *writes,
			uint32_t count);

	/// Apply a prepare result's native PLAYER inventory writes (F07 manual
	/// dig: the 1-unit yield placed in the digger's "main" list). Sets each
	/// player stack to its exact value (the native-wins apply pattern shared
	/// with `applyWrites`). Returns the number of writes applied. Must run with
	/// the environment locked.
	uint32_t applyPlayerWrites(const FactoryPlayerWritePod *writes,
			uint32_t count);

	/// Rebuild the transport mirrors of the batch-touched container positions
	/// from the Rust-authoritative store (inventory-rust-authority Increment
	/// 1d / roadmap amendment A1). Runs INSIDE the still-open write
	/// transaction (the container read entries are `_locked`) with the
	/// environment locked; positions without a Rust store are left untouched.
	void rebuildTouchedContainerMirrors(
			const std::vector<FactoryBatchOpPod> &hints);

	/// Grouped durable save of the touched map blocks (one database; the
	/// engine save is acknowledged only after its durable write succeeds).
	/// Returns false when any block failed.
	bool saveMapBlocks(const std::vector<v3s16> &block_positions);

	/// Test-only fault seam (WP3 2.1 crash-point suite): when set, the
	/// grouped map save fails and `runDrainedBatch` aborts the batch before
	/// its sole commit — the prepared record is left for the §6.1 recovery
	/// decision table. Never set in production; tests MUST reset it after
	/// use (it is process-global).
	static void setTestFaultMapSaveFails(bool value);

	/// Grouped durable save of the touched players (the player database; F07
	/// manual dig). Each key is a canonical player id (the player name). The
	/// engine save is acknowledged only after its durable write succeeds.
	/// Returns false when any player failed.
	bool savePlayers(const std::vector<std::vector<uint8_t>> &player_keys);

	/// Readback verification of one touched store: capture the live canonical
	/// bytes (map block or player store, by `store_class`), hash them (§4.4)
	/// and compare against the expected postimage hash. Returns true when they
	/// match.
	bool verifyStoreHash(uint32_t store_class, const std::vector<uint8_t> &key,
			const std::array<uint8_t, 32> &expected_hash);

	/// The distinct map block positions touched by a write plan (inventory
	/// writes plus F07 deposit metadata writes).
	std::vector<v3s16> touchedBlocks(const FactoryInvWritePod *writes,
			uint32_t write_count, const FactoryMetaWritePod *meta_writes,
			uint32_t meta_write_count) const;

private:
	/// Test-only fault seam flag (WP3 2.1); always false in production.
	static bool s_test_fault_map_save_fails;

	// The provider thunk (static → member scratch): serves the live native
	// store for a (class, key) probe. `user_data` carries the adapter.
	static uint8_t providerThunk(uint32_t store_class, const uint8_t *key,
			uint32_t key_len, FactoryRawMapBlockPod *out_map,
			FactoryRawPlayerPod *out_player, void *user_data);

	// Capture a map block store (key = 12 bytes = 3 × i32 LE block coords)
	// into the member scratch; returns 1 when the block is loaded.
	uint8_t captureMapBlock(const uint8_t *key, uint32_t key_len,
			FactoryRawMapBlockPod &out);

	// Capture the player's COMPLETE inventory (F07 manual dig; key = the
	// canonical player id, the player name) into the member scratch; returns 1
	// when the player is online with an inventory. Every list and every slot
	// is captured (the preflight needs the full inventory, not the touched-only
	// `PlayerStore`).
	uint8_t capturePlayer(const uint8_t *key, uint32_t key_len,
			FactoryRawPlayerPod &out);

	// The applier context: collects the touched block positions while the
	// postimages are applied.
	struct ApplyContext {
		ServerEnvironment *env = nullptr;
		std::vector<v3s16> touched_blocks;
		// F07 manual dig: the canonical player store keys (player names) whose
		// inventory postimages were applied, for the grouped player-database
		// save during recovery roll-forward.
		std::vector<std::vector<uint8_t>> touched_player_keys;
	};

	// The applier thunk: applies a decoded postimage's raw fields to the
	// engine (field-scoped: only differing values are written).
	static uint8_t applierThunk(uint32_t store_class, const uint8_t *key,
			uint32_t key_len, const FactoryRawMapBlockPod *map_block,
			const FactoryRawPlayerPod *player, void *user_data);

	// Apply one map block postimage; returns false on failure.
	bool applyMapBlock(const FactoryRawMapBlockPod &pod,
			ApplyContext &ctx);

	FactoryHandle *m_handle = nullptr;
	ServerEnvironment *m_env = nullptr;

	// Member scratch for the provider/applier PODs: the out POD's pointers
	// must remain valid until the calling FFI function returns.
	mutable std::vector<FactoryRawNodePod> m_nodes;
	mutable std::vector<FactoryRawMetaPod> m_meta;
	mutable std::vector<FactoryRawSlotPod> m_slots;
	mutable std::vector<FactoryRawListPod> m_lists;
	mutable std::vector<std::vector<uint8_t>> m_meta_keys;
	mutable std::vector<std::vector<uint8_t>> m_meta_values;
	mutable std::vector<std::vector<uint8_t>> m_list_names;

	// The pending Prepared recovery (from `recover()`), completed by
	// `completePreparedRecovery()`.
	FactoryRecoverOutPod m_recover_out;
	bool m_has_pending_recovery = false;
};

} // namespace factuanti