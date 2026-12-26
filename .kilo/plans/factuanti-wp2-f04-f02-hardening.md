# WP2 — F04 batch hardening + F02 session forms: REMAINING scope

**Feature:** F04 remainders + F02 remainders — the P0 foundation work package.
**Status:** 9 of 11 increments LANDED (2026-12-25). The landed increments' specs are
intentionally REMOVED from this file — the record lives in the git history and the
roadmap §3.3 "Landed — do not redo". Only the REMAINING scope is kept here. Both
remainders are now CARRIED by the WP3-T2 plan (increment 4.2 → WP3-T2 1.3; increment
2.3 → WP3-T2 Phase 3 increment 3.2), so this file is a stub pointer, not a second
source of truth.

## REMAINING (the only actionable WP2 scope)

### Increment 4.2 — F04 step 2: real-bridge / stock-client capacity proofs — carried by WP3-T2 1.3

Execute the WIP stack/output capacity proofs through the REAL `FactoryBridge` + the F09
harness (not only direct Rust calls): repeated-output `OutputFull` leaves every native list
byte-identical; a native input edited after local drain yields `NoInput` and is never
overwritten by a stale snapshot; commit-time native revalidation. Add the F09 e2e rows.

- **Unblocked:** the F09 Tier-2 stock-client harness now runs real scenarios (the
  factory-slice `cycle` row is EXECUTED end-to-end), so the "real adapter + commit-time
  revalidation" done-criterion is reachable. Tracked as WP3-T2 increment 1.3.
- **Done (when unblocked):** the WIP capacity cases (`furnace_output_full_state`,
  `purifier_count_aware_no_truncation`, …) run through the real bridge; limits above 99/255
  + repeated item ids competing for one slot; no clamp remains.

### Increment 2.3 — F02 step 7: legacy submit/mirror deletion — carried by WP3-T2 Phase 3 / 3.2

Delete the legacy C++ submit/mirror path once the batch fully owns inventory reconciliation.

- **Why deferred:** deleting `syncMachineInventories` / `packInventoryList` /
  `factory_sync_machine_inventories` (as the original step-7 text specifies) would break the
  inventory-drag→cycle flow — the batch applies recipe/config/energy-burn poststates but does
  NOT yet sync arbitrary native inventory edits into the machine mirrors, so the ~2 Hz sync is
  still load-bearing. The legacy submit FFI is now **test-only** — production routes through
  the OP_KIND_FORMSPEC_SUBMIT batch — so the step-7 core concern ("no second implementation"
  in production) is already mitigated.
- **Prerequisite (the real remaining work):** wire native-inventory reconciliation into the
  batch boundary (the commit reads the touched machines' native lists back and reconciles the
  mirrors through `factory_sync_machine_inventories_locked`), THEN delete the legacy submit
  FFI + the C++ sync path + migrate the remaining test consumers to the batch. Tracked as
  WP3-T2 Phase 3 increment 3.2.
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