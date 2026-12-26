# WP3-T2 — F09 Tier-2 stock-client keystone + F08 hardening + real-path proofs

**Goal (achievable, will not stop until reached):** unlock the next large
autonomous block of Factuanti development by (1) building the F09 **Tier-2
stock-client harness** — the keystone that unblocks F04 step 2 (real-bridge
capacity proofs), the F01 "client prediction" row, and the real-path proofs
the roadmap repeatedly marks "remains" for F01/F02/F03/F05; (2) hardening
**F08 persistence** (engine-level crash-point suite, legacy-world migration
importer, measured I/O targets); and (3) landing the **real-path proofs** that
run on the now-complete Tier-1 fixture (F05 real `MEET_ADDNODE` fuel flow, F02
legacy-path reconciliation). Every increment ends with its row EXECUTED
(recorded run) or a concrete, source-cited reason it is genuinely intractable
(then an honest placeholder).

## Why this bundle (the unlock)

- The roadmap records "real-path proof remains" for F01/F02/F03/F05 and
  **F04 step 2 (real-bridge capacity proofs) is BLOCKED on the WP3 F09
  Tier-2/3 harness** (`factuanti-wp2-f04-f02-hardening.md` increment 4.2).
  Tier-2 is the single keystone that unblocks all of them at once.
- The Tier-2 server-side foundation already exists (`util/test_factuanti_e2e.sh`,
  increment 3.6: starts a real `factuantiserver` + the real game, scans the log,
  records the result). The missing piece is the **headless/protocol client** that
  drives Factuanti input; the protocol building blocks are separable from the GUI
  (`NetworkPacket`, `clientopcodes.cpp`/`serveropcodes.cpp`, `PeerHandler`), so a
  protocol-faithful test client can be built **without modifying the stock client**
  (the 11a F01/F09 rule).
- The F08 remainders (crash-point suite, legacy importer, I/O measurements) and
  the Tier-1 real-path proofs are well-specified engineering on landed cores —
  no game-design decisions, fully autonomous.
- This is the acceptance foundation for the WP6 survival slice (the playable
  milestone): a stock-client scenario has never run; this plan changes that.

## Current state (audit)

- **Tier-1 COMPLETE** (the just-landed WP3 Tier-1 matrix completion): 21 Tier-1
  rows EXECUTED through the real `Server` handlers / map-event path / real
  `ServerMap` + the F07 honest placeholder (injective deposit model). The e2e
  fixture generates genuine flat-mapgen blocks and registers production players.
- **Tier-2 foundation** (increment 3.6): `util/test_factuanti_e2e.sh` starts a
  real server + game and records a result; NO stock-client scenario has run.
- **F08 core** landed (WP1): journal writer/scanner/compaction, snapshot codec,
  §6.1 recovery engine, migration chain (`migrate.rs`), manager, FFI batch
  surface, C++ adapter + Server wiring; live-server lifecycle proven. Remain:
  engine crash-point suite (one decision-table row executed), legacy importer,
  measured I/O.
- **F04 step 2** BLOCKED on Tier-2. **F05** real `MEET_ADDNODE` proof remains.
  **F02** legacy-path deletion (step 7) DEFERRED — the batch must reconcile
  native inventory into the mirrors first.

## Increments (execute in order, persist through each)

### Phase 0 — Tier-2 de-risk spike

#### Increment 0.1 — headless protocol client spike
- Build a minimal headless client tool (e.g. `src/test/factuanti_e2e_driver.cpp`
  + a `util/` runner hook) that reuses the engine `NetworkPacket` + opcode
  serialization + connection/`PeerHandler` code WITHOUT IrrlichtMt/GUI.
- Prove the chain: connect to a real `factuantiserver` (temp world, `factuanti`
  game), complete the Luanti handshake (TOSERVER_INIT/INIT2, hello, auth,
  media-accept), join, send ONE `INTERACT_PLACE` (place a node), and receive the
  server's placement confirmation.
- **Decision gate:** if connect + join + place works → Phase 1 proceeds with the
  protocol-faithful client (it speaks the stock protocol; the stock client's game
  logic stays unmodified, satisfying the acceptance rule). If the handshake is
  infeasible headlessly → evaluate the alternative (the real `bin/factuanti`
  under a dummy video driver + scripted input) and record the decision; if both
  are infeasible, Phases 2–3 proceed alone (still substantial) and Tier-2 stays
  an honest placeholder with the cited blocker.
- **Done:** the spike runs against a real server and records connect + join +
  place; the Tier-2 client approach is decided and cited.

### Phase 1 — Tier-2 stock-client scenarios (unblocks F04 step 2 + F01)

#### Increment 1.1 — protocol client + stock acceptance scenarios
- Complete the client (handshake, auth, media, gameplay packet send/receive).
- Drive the guide 11a F09 stock-client acceptance scenarios (11a:552): fill an
  output and hold a cycle; drag inputs mid-cycle; fill a chest through a belt;
  edit inventories during production. Each asserts the authoritative result —
  no item vanishes or duplicates, and the authoritative result is what the
  client receives.
- **Done:** the scenarios run against a real server via the client and are
  recorded (the harness contract: a row flips to EXECUTED only with a recorded run).

#### Increment 1.2 — F01 client-prediction row (Tier-2)
- Execute "F01 client prediction matches server placement" (Tier-2): the client
  places a node, predicts, and the prediction is verified against the server's
  authoritative result. Plus a Tier-2 restart-at-journal-crash-point variant.
- **Done:** the F01 Tier-2 row is EXECUTED with a recorded run.

#### Increment 1.3 — F04 step 2 real-bridge capacity proofs (unblocks WP2 4.2)
- Execute the WIP stack/output capacity proofs through the REAL `FactoryBridge`
  + the Tier-2 harness (WP2 increment 4.2): stack limits, container capacities,
  backpressure, id rules — proven against the stock-client contract.
- **Done:** F04 step 2 is no longer BLOCKED; the capacity proofs are EXECUTED.

### Phase 2 — F08 persistence hardening (parallel, low-risk)

#### Increment 2.1 — engine-level crash-point suite
- Extend the 3.4 fault-injection harness to engine-level crashes at EVERY save
  point (11a:549): after baseline flush, after prepare, during the map-database
  save, during the player-database save, before/during/uncertain commit append,
  after commit append, during mirror/generation close + stock publication, during
  checkpoint/truncation, and during recovery. Verify the §6.1 decision table, one
  commit record/close, no in-memory mutation after an append failure, and
  committed-record recovery without a second append/close after a post-commit
  failure. Verify conservation for transfers, extraction, deposit decrement/output
  and milestone delivery (11a:549).
- **Done:** the crash-point suite is EXECUTED beyond the single prepared/commit
  roll-forward row; the roadmap's "engine crash-point tests (one row executed)"
  remainder closes.

#### Increment 2.2 — legacy-world migration importer
- Land the importer that migrates existing (pre-Rust) worlds — currently
  quarantined read-only — onto the Rust persistence format, reusing the
  `migrate.rs` typed `migrate_vN_to_vN+1` chain. Ambiguous native/Rust mismatch
  follows the §6.1 recovery table or enters read-only quarantine; never guess
  (11a:71).
- **Done:** legacy worlds migrate (or conservatively quarantine) under test; the
  roadmap's "legacy-world migration importer" remainder closes.

#### Increment 2.3 — measured I/O targets
- Benchmarks proving the roadmap §Bandwidth targets (11a:559): at most 20
  ordinary durable commits/s at 20 TPS; ordinary commit p95 < 10 ms;
  checkpoint/compaction p95 < 50 ms reported separately; no persistence-induced
  tick over 50 ms.
- **Done:** the targets are measured and met (or an honest, cited delta with the
  bottleneck identified).

### Phase 3 — real-path proofs on the Tier-1 fixture (parallel, low-risk)

#### Increment 3.1 — F05 real MEET_ADDNODE fuel flow
- Prove the fueled-generator/boiler path through REAL map events on the Tier-1
  fixture: place the boiler/generator via the real `MEET_ADDNODE`, fuel it, and
  verify the power/fluid output — the "real MEET_ADDNODE proof remains" for F05.
- **Done:** the F05 real-path proof is EXECUTED.

#### Increment 3.2 — F02 legacy-path reconciliation
- Verify the batch reconciles native inventory into the mirrors so the deferred
  F02 step 7 (legacy submit/mirror deletion) can proceed; land the reconciliation
  proof or document the precise remainder.
- **Done:** the reconciliation is proven (or the remainder is cited), unblocking
  the F02 legacy-path deletion.

## Dependencies

- Phase 1 depends on Phase 0 (the spike decides the client approach).
- Phase 2 is independent of Phases 0–1 (parallelizable).
- Phase 3 depends only on the landed Tier-1 fixture (parallelizable).
- F04 step 2 (1.3) depends on Phase 1 (the Tier-2 harness).
- WP2 increment 2.3 (legacy submit/mirror deletion) should land AFTER 3.2
  (reconciliation), per the stock-client-harness plan §4.

## Out of scope (needs a production/design decision — NOT autonomous)

- **F07 deposit-model** (shared deposits → the literal two-miner row) and
  **node→stone transition** (needs engine content ids) + F16 visual-stage nodes.
- **WP5** (F10 progression enforcement, F11 recipe capacity) — game design
  (tech tree, unlocks, recipe chains).
- Stock-client GUI automation as the PRIMARY path (the real client under a dummy
  driver is a stretch ALTERNATIVE only if the 0.1 spike rules out the
  protocol-faithful client).

## Discipline

- Do not revert a working increment to "clean up"; fix forward.
- Each increment ends with its row EXECUTED (recorded run) or a concrete,
  source-cited reason it is genuinely intractable (then an honest placeholder).
- Commit per landed increment (Conventional Commit, `(WP3)` suffix,
  `Co-authored-by: Qwen4-35B-A3B <noreply@local>`), preserving identity. Never push.

## Verification (gates, per increment + at close)

- **Rust:** `cargo fmt`, `cargo build --all-targets`, `cargo clippy`,
  `cargo audit`, `cargo test` — zero warnings, all green.
- **C++:** rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + the
  full suite green; client target compiles.
- **Tier-2:** `util/test_factuanti_e2e.sh` runs the driver/client against a real
  server; scenarios are recorded (a row flips to EXECUTED only with a recorded run).
- **I/O:** the 2.3 benchmarks report the p95/throughput targets.
- **Close:** every Tier-2 row this plan targets is EXECUTED or an honest cited
  placeholder; F04 step 2 is unblocked; the F08 remainders close; a stock-client
  scenario has run for the first time.

## Suggested execution order

0.1 (spike) → Phase 1 (1.1 → 1.2 → 1.3) ∥ Phase 2 (2.1 → 2.2 → 2.3) ∥
Phase 3 (3.1 → 3.2). Phase 0 first (it decides the riskiest, highest-unlock
piece); Phases 2–3 can run in parallel with it since they need no Tier-2.

## Status (in progress — Phase 0 + Phase 1 machinery landed)

**Decision gate (increment 0.1) — RESOLVED: protocol-faithful client.** The
headless driver (`bin/factuanti_e2e_driver`, `src/test/factuanti_e2e_driver.cpp`)
reuses the engine `NetworkPacket`/MTP `Connection`/opcode serialization/SRP
stack with NO IrrlichtMt runtime and NO GUI; the stock client binary stays
unmodified (11a F01/F09 rule). It connects to a real `factuantiserver`,
completes the Luanti handshake (INIT/HELLO → SRP login → AUTH_ACCEPT/INIT2 →
definitions → CLIENT_READY), joins, and drives Factuanti input. Phase 1
proceeds with this client.

**Increment 0.1 — EXECUTED (recorded run).** `util/test_factuanti_e2e.sh`
seeds the sqlite3 auth DB (SRP verifier + `interact,give,privs`), boots a real
server, and the driver runs the spike: join → `/giveme` → `INTERACT_PLACE` →
the authoritative `TOCLIENT_ADDNODE` confirmation + inventory consumption.
Recorded PASS in `tests/factuanti_e2e_results.log`. Also fixed the live-server
F01 gap: `item_OnPlace` is now gated for Factuanti placeable items
(`serverpackethandler.cpp`) so the native placement fallback runs (the builtin
default `on_place` previously swallowed placements of natively-registered
items). Commit `2bbf967ac`.

**Increment 1.1 — machinery EXECUTED; production sub-row a cited placeholder.**
The client now does name-based inventory tracking, `TOSERVER_INVENTORY_ACTION`
moves (`MoveSomewhere` for auto-slot — a plain `Move` with `to_i<0` is rejected
by `IMoveAction::apply`), machine formspec open/submit (`recipe_list=CHG:1`),
and `NODEMETA_CHANGED` observation. The F09 cycle scenario (generator+furnace,
feed, recipe submit, mid-cycle drag, inventory edit) asserts the OBSERVABLE
contract: placement confirmations, player-side conservation of every move, and
the live machine-formspec stream. Recorded PASS. Commit `e22ba9298`.

**Tier-2 findings (defects surfaced by the harness — F04/F05 core, outside this
WP3 harness scope; the production/output row stays an honest placeholder until
they land):**
1. **Generator fuel is not delta-applied.** `factory_rust/src/sim/mod.rs`
   `update_coal_generators()` consumes fuel from the Rust mirror via
   `consume_fuel()` WITHOUT emitting an `InventoryTake` delta, so the burn never
   reaches the native nodemeta; the ~2 Hz native→Rust sync
   (`sync_machine_inventories`) rolls the mirror back. The generator never
   establishes a trusted power output (the furnace formspec reads
   `State: No Power!`), so the smelt cycle cannot complete over the protocol.
2. **Machine nodemeta inventories are not client-broadcast.** Inventory-action
   edits to a machine nodemeta are not sent as `TOCLIENT_NODEMETA_CHANGED`, so
   the client cannot authoritatively observe a machine input/output list (this
   run observed `gen_in=0`, `furn_in_ore=0` despite the moves landing).
3. **`stack_max` mismatch.** The engine registers node items with
   `stack_max=99` (`src/factuanti/node_registration.cpp`), while the Rust
   registry declares 999 (`factory_rust/src/content/items.rs`) — the native
   inventory enforces 99, so a 500-coal move only partially lands.

**Increment 1.2 (first half) — F01 client-prediction verification EXECUTED;
restart variant a cited placeholder.** The spike's `INTERACT_PLACE` now
asserts the full prediction match: the authoritative `TOCLIENT_ADDNODE` equals
the predicted placement exactly (feet position + chest content + `param2=0`;
the confirmation gate already matches content). Recorded as
`f01_prediction=match` in `tests/factuanti_e2e_results.log` (run PASS). The
`under->above` resolution path (aimed-under not buildable) is exercised by the
cycle scenario's generator/furnace placement (resolved to `above`). The
 **restart-at-journal-crash-point variant** stays a cited placeholder: it needs
 the F08 crash-point suite (increment 2.1) plus the restart path — the journal
 crash point and restart verification land together with 2.1.

**Increment 2.1 (drop-pattern) + 2.3 (checkpoint p95) — landed.** The F08
crash-point suite covers every *between-operation* (drop-pattern) point:
baseline-flush (`27a51f3c3`), checkpoint/truncation (`549a0c057`), plus the
existing after-prepare (roll-forward) and after-commit (replay-once) tests;
recovery's handling of corrupt/incomplete/uncertain journal tails is already
proven by `recovery/tests.rs` (a partial commit marker after a valid prepared
 record -> `TruncateUnpreparedTail`). The first two *mid-operation*
 engine-level fault-injection points landed: a test-only fault seam
 (`PersistenceManager::set_fault_for_test` / `FaultPoint`, `None` in
 production) drives the failure paths — `CommitAppendFails`
 (`failed_commit_append_leaves_no_mutation_and_recovers`: a failed commit
 leaves no in-memory mutation, §6.1, and the unresolved prepared batch rolls
 forward) and `CheckpointFails`
  (`failed_checkpoint_leaves_no_mutation_and_recovers`: a failed checkpoint
  does not advance the snapshot; recovery still loads the prior baseline). The
   Rust-owned durability path (journal, snapshot, checkpoint, commit) is now
   crash-proven at the manager level. The remaining mid-operation points split
   by layer: *during map-database save* LANDED on the C++
   `NativePersistenceAdapter` side — a test-only fault seam
   (`NativePersistenceAdapter::setTestFaultMapSaveFails`, process-global,
   always false in production) fails the grouped map save and the e2e row
   `F08 grouped map-save failure aborts the batch before commit` proves
   `runDrainedBatch` aborts the batch before its sole commit (the prepared
   record is left for the §6.1 recovery roll-forward). *During player-database
   save* and *during mirror/generation close + stock publication* remain
   C++-side follow-ups (same seam pattern, `savePlayers` / batch close); the
   *during-recovery* point is largely redundant — recovery's I/O-failure
   quarantine is already covered by the `StoreUnreadable` / `JournalDamaged`
   rows in `recovery/tests.rs`.
 The 2.3 I/O-target benchmarks measure the append-path lower bound
 on the temp-dir filesystem (real-disk fsync is deployment-dependent):
 `ordinary_commit_p95_measured` records p50=0.021 ms / p95=0.031 ms over 100
 prepare+commit pairs and `checkpoint_compaction_p95_measured` records
 p50=0.126 ms / p95=0.172 ms on empty sections — both far under the roadmap
 targets (commit p95 < 10 ms, checkpoint p95 < 50 ms). Realistic-section
 latency, real-disk fsync cost, and the integration targets (20 commits/s at
 20 TPS, no tick over 50 ms) need the server harness and remain as follow-ups.

Remaining: 2.1 mid-operation fault-injection points (+ the 1.2 restart variant),
2.2 (legacy importer), 2.3 (real-disk + integration targets: 20 commits/s at
20 TPS, no tick over 50 ms), 1.3 (F04 step-2 capacity proofs), Phase 3 (F05
real `MEET_ADDNODE` fuel flow, F02 reconciliation).