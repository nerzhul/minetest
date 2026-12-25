# WP2 — F04 batch hardening + F02 session forms: REMAINING scope

**Feature:** F04 remainders + F02 remainders — the P0 foundation work package.
**Status:** 9 of 11 increments LANDED 2026-12-25 (uncommitted working tree at the
time of this rewrite; see the commit that lands them). The detailed specs of the
landed increments are intentionally REMOVED from this file — the record lives in
the git history and the roadmap §3.3 "Landed — do not redo". Only the REMAINING
scope is kept here.

## Landed (do not redo — record in git history + roadmap §3.3)

- **1.1 / F04 step 10** — generic chest/container metadata: `NodeRegInfoPod.has_inventory`
  signal, ONE generic `storeNodeContainerMetadata` storage point (the 4 superseded
  group-branch `createMachineMetadata` calls deleted), delta-driven `applyNodeChangeDelta`
  invokes the same helper. The all-groups-zero chest now gets real 8+8 lists.
- **1.2 / F04 step 11** — transfer rules → Rust batch: `OP_KIND_TRANSFER` +
  `TransferIntent` delta (reserved slot 11), memoized-probe dry-run with an evolving
  overlay, first-fit/exact placement, intent-id allocation + status 0–6 rules,
  `factory_transfer_result_locked` reporter, machine-mirror reconciliation from the
  native poststate. C++ `applyInventory` game rules + "lost"/"mismatch" logs DELETED.
- **2.1 / F04 step 12** — per-machine FFI family (`put_input`/`take_output`/`count`) +
  dead bridge wrappers DELETED; `factory_sync_machine_inventories_locked` added; fluid +
  milestone delta pushes folded into the generation-gated `TickResults` boundary.
- **2.2 / F02 step 6** — accepted-submit batch: `OP_KIND_FORMSPEC_SUBMIT`, strict field
  parsing, recipe → machine-record delta, logistics config applied in the commit's locked
  scope; `Server` routes accepted submits through the drained batch.
- **3.1 / F02 step 3** — read-only session forms: session registry (nonce/peer/kind/
  last-shown), `factuanti session <kind> <nonce>` namespace (disjoint from node names),
  dispatch validation + mutating-field rejection; `/factuanti_tech` stamped v1.
- **3.2 / F02 step 4** — `factory_command_required_priv` FFI + bridge method +
  `Server::checkPriv()` enforcement before dispatch (generic transport).
- **4.1 / F04 step 9** — mutation/generation audit
  (`factuanti-wp2-mutation-generation-audit.md`) + the power/fluid registration
  generation-owner fix (`add/remove_power_node`, `add/remove_fluid_node` bump generation).
- **4.3 / F04 step 13** — FFI reference updated (`factuanti-09-ffi-reference.md`): deleted
  per-machine FFI flagged, transfer/submit/priv/result FFI + op kinds + intent-id rules
  documented, Delta ABI updated, stale notes fixed, measurement fields recorded.
- **4.4** — FFI poison/containment: `poisoned_sim_lock_fails_fast` (+ the existing
  invalid-handle / cross-thread / worker-panic-guard tests).

Gates at landing: Rust `cargo test` 338 passed, `fmt`/`build --all-targets`/`clippy`/`audit`
clean (zero warnings). C++ `factuantiserver --run-tests` full suite green (the one skip is the
pre-existing engine `test_serialization.cpp` IEC559 check).

## REMAINING (the only actionable WP2 scope)

### Increment 4.2 — F04 step 2: real-bridge / stock-client capacity proofs — BLOCKED on WP3

Execute the WIP stack/output capacity proofs through the REAL `FactoryBridge` + the F09
harness (not only direct Rust calls): repeated-output `OutputFull` leaves every native list
byte-identical; a native input edited after local drain yields `NoInput` and is never
overwritten by a stale snapshot; commit-time native revalidation. Add the F09 e2e rows.

- **Why blocked:** it needs the F09 **Tier-2/3 stock-client harness** + an engine
  `ServerEnvironment` (the roadmap: "No stock-client scenario has ever run"; F04 step 2 is
  listed under "F09 harness — WP3"). The current in-process unit tests drive the FFI
  directly with synthetic stores (no `ServerEnvironment`), so the "real adapter +
  commit-time revalidation" done-criterion cannot be met here.
- **Dependency:** WP3 (F09 Tier-2 `factuanti_e2e_driver` + `util/test_factuanti_e2e.sh` +
  unmodified stock client).
- **Done (when unblocked):** the WIP capacity cases (`furnace_output_full_state`,
  `purifier_count_aware_no_truncation`, …) run through the real bridge; limits above 99/255
  + repeated item ids competing for one slot; no clamp remains.

### Increment 2.3 — F02 step 7: legacy submit/mirror deletion — DEFERRED

Delete the legacy C++ submit/mirror path once the batch fully owns inventory reconciliation.

- **Why deferred:** deleting `syncMachineInventories` / `packInventoryList` /
  `factory_sync_machine_inventories` (as the original step-7 text specifies) would break the
  inventory-drag→cycle flow — the batch (2.2) applies recipe/config poststates but does NOT
  yet sync native inventory edits into the machine mirrors, so the sync is still load-bearing.
  The legacy submit FFI (`factory_handle_formspec_submit` + `apply_logistics_config` +
  `FactoryBridge::submitFormspecFields`) is now **test-only** — production routes through the
  2.2 batch — so the step-7 core concern ("no second implementation" in production) is already
  mitigated.
- **Prerequisite (the real remaining work):** wire native-inventory reconciliation into the
  batch boundary (the commit reads the touched machines' native lists back and reconciles the
  mirrors through `factory_sync_machine_inventories_locked`), THEN delete the legacy submit
  FFI + the C++ sync path + migrate the remaining test consumers to the batch.
- **Done (when unblocked):** one canonical submit path (the batch); the old C++ submit handler
  is gone; the inventory-drag→cycle flow is proven through the batch.

## Out of scope / dependencies (unchanged)

- **Feature command handlers** (F10 tech, F17 stats/give/teleport, F23 scan, F24 logistics,
  F25 weather) — F02 built the TRANSPORT + ownership matrix only; each feature registers its
  own handler in its own wave.
- **F11 wave-1 recipes / `FluidRequirement`, F12 inserters/underground, F24 logistic network**
  — consume the batch/transfer/chest boundaries this WP hardened (later waves).
- **The literal two-distinct-miners conservation test** — blocked on the deposit-model decision
  (WP4 remainder), NOT part of WP2.
- **Node→stone transition** — WP4 remainder (deferred), NOT part of WP2.
- **Measured I/O targets** (ordinary commit p95 < 10 ms, checkpoint p95 < 50 ms, ≤ 20 commits/s)
  — recorded in the FFI reference; the soak/scale acceptance is WP10.