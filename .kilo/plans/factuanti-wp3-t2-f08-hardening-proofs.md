# WP3-T2 — F09 Tier-2 stock-client keystone + F08 hardening + real-path proofs: REMAINING scope

**Goal (remaining):** finish the F09 Tier-2 stock-client acceptance layer, the F08
persistence hardening remainders, and the Tier-1 real-path proofs. Every increment ends
with its row EXECUTED (recorded run) or a concrete, source-cited reason it is genuinely
intractable (then an honest placeholder).

**Status:** Phase 0 (the protocol-faithful client spike), the Tier-2 machinery, the
F08 crash-point drop-pattern suite + the append-path I/O lower bound, and the
**factory-slice production row** (generator → furnace → ingot, conservation, observed
through the stock protocol) are **LANDED** — the record lives in the git history and the
roadmap §3.3. Only the REMAINING scope is kept here.

## Landed (do not redo — record in git history + roadmap §3.3)

- **Increment 0.1** — headless protocol-faithful client (`bin/factuanti_e2e_driver` +
  `util/test_factuanti_e2e.sh`): connect → SRP → join → `INTERACT_PLACE` → authoritative
  `TOCLIENT_ADDNODE`. The stock client stays unmodified (11a F01/F09 rule). Commit `2bbf967ac`.
- **Increment 1.1** — the client does name-based inventory tracking, `TOSERVER_INVENTORY_ACTION`
  moves, machine formspec open/submit, and `NODEMETA_CHANGED` observation. The factory-slice
  `cycle` scenario asserts the FULL observable contract: placement confirmations, player-side
  conservation, the live machine-formspec stream, and **real production** (the generator burns
  coal through the drained batch, powers the furnace, which smelts ore → ingots; ore and fuel
  conservation hold). The production sub-row flipped from placeholder to **EXECUTED**.
- **Increment 1.2 (first half)** — F01 client-prediction match EXECUTED (`f01_prediction=match`).
- **Increment 2.1 (drop-pattern) + 2.3 (checkpoint p95)** — the F08 crash-point suite covers
  every between-operation point (baseline-flush, checkpoint/truncation, after-prepare
  roll-forward, after-commit replay-once) plus the first two mid-operation engine fault seams
  (`CommitAppendFails`, `CheckpointFails`, the map-save fault seam); the append-path I/O
  lower bound is measured (commit p95 ≈ 0.03 ms, checkpoint p95 ≈ 0.17 ms — far under target).

## REMAINING (the only actionable WP3-T2 scope)

### Increment 1.2 (second half) — restart-at-journal-crash-point variant
- Execute the F01 Tier-2 restart variant: restart the server at a journal crash point and
  verify the recovery decision table + the placement prediction survives. Depends on the 2.1
  mid-operation fault points + the restart path. **Done:** the F01 Tier-2 restart row is
  EXECUTED with a recorded run.

### Increment 1.3 — F04 step 2 real-bridge capacity proofs (== WP2 increment 4.2)
- Execute the WIP stack/output capacity proofs through the REAL `FactoryBridge` + the Tier-2
  harness: stack limits, container capacities, backpressure, id rules — proven against the
  stock-client contract. **Done:** F04 step 2 is no longer BLOCKED; the capacity proofs are
  EXECUTED. (Unblocked: the Tier-2 harness now runs real scenarios.)

### Increment 2.1 (mid-operation fault points) — F08 hardening
- The two remaining mid-operation engine-level fault-injection points, same test-only seam
  pattern (`PersistenceManager::set_fault_for_test` / `NativePersistenceAdapter::setTestFaultMapSaveFails`):
  *during player-database save* (`savePlayers`) and *during mirror/generation close + stock
  publication* (batch close). **Done:** the crash-point suite covers every save point; the
  roadmap's "engine crash-point tests" remainder closes. (The *during-recovery* point is
  largely redundant — covered by the `StoreUnreadable` / `JournalDamaged` recovery rows.)

### Increment 2.2 — legacy-world migration importer
- Land the importer that migrates existing (pre-Rust) worlds — currently quarantined
  read-only — onto the Rust persistence format, reusing the `migrate.rs` typed
  `migrate_vN_to_vN+1` chain. Ambiguous native/Rust mismatch follows the §6.1 recovery table
  or enters read-only quarantine; never guess. **Done:** legacy worlds migrate (or
  conservatively quarantine) under test; the roadmap's "legacy-world migration importer"
  remainder closes.

### Increment 2.3 (real-disk + integration I/O targets)
- Benchmarks for the realistic targets the append-path lower bound does not cover:
  realistic-section latency, real-disk fsync cost, and the integration targets
  (≤ 20 ordinary durable commits/s at 20 TPS, ordinary commit p95 < 10 ms, checkpoint/
  compaction p95 < 50 ms reported separately, no persistence-induced tick over 50 ms).
  **Done:** the targets are measured and met (or an honest, cited delta with the bottleneck).

### Phase 3 — real-path proofs on the Tier-1 fixture (parallel, low-risk)

#### Increment 3.1 — F05 real `MEET_ADDNODE` fuel flow
- Prove the fueled-generator/boiler path through REAL map events on the Tier-1 fixture:
  place the boiler/generator via the real `MEET_ADDNODE`, fuel it, and verify the power/fluid
  output — the "real MEET_ADDNODE proof remains" for F05. (Distinct from the Tier-2 factory
  slice, which proves the same flow over the stock protocol.) **Done:** the F05 real-path
  proof is EXECUTED.

#### Increment 3.2 — F02 legacy-path reconciliation (== WP2 increment 2.3)
- Verify the batch reconciles native inventory into the mirrors so the deferred F02 step 7
  (legacy submit/mirror deletion) can proceed; land the reconciliation proof or document the
  precise remainder. **Done:** the reconciliation is proven (or the remainder is cited),
  unblocking the F02 legacy-path deletion.

## Deferred (tracked, NOT WP3-T2 scope)

- **B3 — `stack_max` consistency** (deferred by the factory slice): node-backed items should
  take their `stack_max` from the Rust registry, not the node-path `99` hardcode
  (`src/factuanti/node_registration.cpp`). It does NOT block the factory slice (coal/ore/
  ingots are plain items at 999; machines are placed one at a time). Fix: add `stack_max` to
  the Rust `NodeDef`/`NodeDefPod`, populate from the registry, forward in
  `nodeRegisterCallback`, keep `registry_covers_every_engine_node` green. Needs a content
  decision on the per-node `stack_max` source.
- **F07 deposit-model** (shared deposits → the literal two-miner row) and **node→stone
  transition** (needs engine content ids) + F16 visual-stage nodes — out of scope (production
  decisions), tracked under WP4.

## Out of scope (needs a production/design decision — NOT autonomous)

- **WP5** (F10 progression enforcement, F11 recipe capacity) — game design (tech tree,
  unlocks, recipe chains).
- Stock-client GUI automation as the PRIMARY path (the real client under a dummy driver is a
  stretch ALTERNATIVE only if the 0.1 spike rules out the protocol-faithful client — it did
  not; the protocol client landed).

## Dependencies

- Phase 3 depends only on the landed Tier-1 fixture (parallelizable with Phases 1–2).
- Increment 1.3 (F04 step 2) depends on the Tier-2 harness (landed) — unblocked.
- WP2 increment 2.3 (legacy submit/mirror deletion) lands AFTER 3.2 (reconciliation).
- Increment 1.2 second half depends on the 2.1 mid-operation fault points.

## Discipline
- Do not revert a working increment to "clean up"; fix forward.
- Each increment ends with its row EXECUTED (recorded run) or a concrete, source-cited reason
  it is genuinely intractable (then an honest placeholder).
- Commit per landed increment (Conventional Commit, `(WP3)` suffix,
  `Co-authored-by: Qwen4-35B-A3B <noreply@local>`), preserving identity. Never push.

## Verification (gates, per increment + at close)

- **Rust:** `cargo fmt`, `cargo build --all-targets`, `cargo clippy`, `cargo audit`,
  `cargo test` — zero warnings, all green.
- **C++:** rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + the full suite
  green; client target compiles.
- **Tier-2:** `util/test_factuanti_e2e.sh` runs the driver/client against a real server;
  scenarios are recorded (a row flips to EXECUTED only with a recorded run).
- **I/O:** the 2.3 benchmarks report the p95/throughput targets.
- **Close:** every Tier-2 row this plan targets is EXECUTED or an honest cited placeholder;
  F04 step 2 is unblocked; the F08 remainders close.

## Suggested execution order

1.3 (F04 step 2 — unblocked, unblocks WP2 4.2) ∥ Phase 3 (3.1 → 3.2) ∥ Phase 2 remainders
(2.1 mid-op → 2.2 → 2.3 real-disk). 1.2 second half last (depends on 2.1 mid-op).