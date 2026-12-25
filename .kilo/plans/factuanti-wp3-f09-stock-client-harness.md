# WP3 — F09 stock-client end-to-end test harness: implementation plan

**Feature:** F09 — the proof layer that validates F01–F08 through the REAL server
packet handlers and an unmodified stock client.
**Status:** PLANNED — the next step after WP2. **Why now:** WP2 is 9/11 landed; its
last increment (F04 step 2 / increment 4.2, real-bridge capacity proofs) is BLOCKED on
this WP's Tier-2 harness, WP1's engine crash-point tests ride the Tier-1 fault-injection
harness, and the roadmap repeatedly records "real-path proof remains" for F01/F02/F03/F05
and "No stock-client scenario has ever run." This WP closes the biggest evidence gap.
**Priority:** P0 ("proves everything above"). **Specs:** guide 11a F09 (§9 done criteria,
Tier definitions); roadmap §5 WP3; the binding scenario matrix in
`src/test/test_factuanti_e2e.cpp`.

## 1. Objective

Turn the F09 harness from a Tier-1 skeleton (11 executed in-process FFI rows) into the
real acceptance layer:

- **Tier 1 (in-process):** drive the REAL `Server` packet handlers / map-event path /
  `InventoryAction` apply and the real `NativePersistenceAdapter`, executing the UNEXECUTED
  matrix rows. "Direct Rust tests alone are not counted as real adapter or stock-client
  evidence" (11a F01/F09).
- **Tier 2 (stock client):** `factuanti_e2e_driver` + `util/test_factuanti_e2e.sh` + an
  UNMODIFIED stock Luanti client — a real server process, a scripted/real client, recorded
  scenarios. This is what unblocks WP2 increment 4.2 (F04 step 2) and F01 prediction.
- **Tier 3 (human):** `games/factuanti/SURVIVAL.md` click-by-click survival run (overlaps
  WP6 — the playable milestone).

**Done means:** every F01–F08 matrix row is either EXECUTED (with a recorded run) or an
honest, justified UNEXECUTED placeholder; a stock-client scenario has run for the first
time; WP2's 4.2 and WP1's crash-point tests have their harness.

## 2. Current state (audit)

- **Landed:** `src/test/test_factuanti_e2e.cpp` (registered in `src/test/CMakeLists.txt`):
  the F01–F08 `SCENARIO_MATRIX` with honest per-row `executed` status, `E2EWorld` (temp
  world dir), `E2ESyntheticStore` (in-process native map-block stand-in), and the executed
  Tier-1 rows (F08 fresh start / batch FFI round trip / restart-load / legacy quarantine;
  F02 v1 stamp + veto + hostile-formspec rejection; F03 full-registry round-trip; F04
  CAS mismatch → read-only recovery + prepare/commit crash → roll-forward + the WP2 chest /
  transfer-batch / delta-hint rows; F05 boiler dual registration).
- **Infrastructure gaps (the real work):**
  - NO in-process `Server` / `ServerEnvironment` / `ServerMap` test fixture exists — the
    Tier-1 rows that need "the real Server map-event path" / "the real packet handler" /
    "a real InventoryAction apply" have nothing to drive.
  - NO Tier-2 driver (`factuanti_e2e_driver`, `util/test_factuanti_e2e.sh`) and no stock-client
    scenario runner exist.
  - NO fault-injection harness (F08 "crash at every save point") — rides WP1's save points.
- **UNEXECUTED matrix rows (the Tier-1 targets):**
  | Row | Tier | Needs |
  |---|---|---|
  | F01 placement hook classifies via Rust reginfo (map event) | 1 | real `Server::onMapEditEvent` path |
  | F01 client prediction matches server placement | 2 | stock client |
  | F02 node-form submit revalidated (privilege/distance/existence) | 1 | real `Server::handleCommand_InventoryFields` |
  | F02 veto allow path applies exactly once (actual result) | 1 | real `InventoryAction` apply |
  | F04 drained batch: one adapter transaction per batch | 1 | real `NativePersistenceAdapter` + Server step |
  | F04 stale results+deltas dropped together on generation bump | 1 | C++ handler proof (real Server) |
  | F06 craft action veto + SURVIVAL.md progression | 3 | Tier-3 human run |
  | F07 two miners cannot duplicate a shared deposit | 1 | **BLOCKED** — deposit-model decision (WP4 remainder) |
  | F08 crash at every save point → recovery decision table | 1 | fault-injection harness (WP1 save points) |
  | F08 retention ≤ 80 MiB under churn | 1 | churn driver |

## 3. Ordered increments

Phases are dependency-ordered. Each increment ends with its rows EXECUTED (status flipped
in the matrix, with a recorded run) or an honest placeholder + the Rust/C++ gates (§6).

### Phase A — Tier-1 real-path harness (the foundation)

#### Increment 3.1 — in-process real Server/ServerEnvironment test fixture
- Build a reusable engine test fixture that instantiates a real `Server` + `ServerEnvironment`
  + `ServerMap` (the heavy-dependency fixture the UNEXECUTED rows need) and can inject a
  `NetworkPacket` / call the real packet handlers (`handleCommand_InventoryFields`,
  `handleCommand_InventoryAction`, `handleCommand_Interact`) and fire real map-edit events
  (`onMapEditEvent`) against the Factuanti adapter.
- **Done:** the fixture exists, is registered in `src/test/CMakeLists.txt`, and a smoke row
  drives one real handler without a stock client.

#### Increment 3.2 — execute the F02 real-handler rows
- F02 "node-form submit revalidated (privilege/distance/existence)": a real
  `handleCommand_InventoryFields` submit is revalidated (privilege / eye-to-node distance /
  node existence) before any Rust prepare — a hostile submit is a no-op. F02 "veto allow path
  applies exactly once (actual result)": a real `InventoryAction` apply passes the pre-apply
  veto once and commits from the actual durable result.
- **Depends:** 3.1. **Done:** both rows EXECUTED.

#### Increment 3.3 — execute the F01 placement + F04 batch-live rows
- F01 "placement hook classifies via Rust reginfo (map event)": a real `onMapEditEvent`
  placement dispatches on the Rust `NodeRegInfoPod` (the single authority) — the WP2 chest
  8+8 metadata path runs through the real map event. F04 "drained batch: one adapter
  transaction per batch" + "stale results+deltas dropped together on generation bump": the
  real `Server::AsyncRunStep`/`runDrainedBatch` path drives one transaction per drained batch
  and drops stale results+deltas together on a generation bump (the C++ handler proof).
- **Depends:** 3.1. **Done:** the three rows EXECUTED.

### Phase B — fault injection + retention (rides WP1 save points)

#### Increment 3.4 — F08 crash-point fault-injection harness
- A harness that aborts the process at every save point (baseline, each database save,
  before/after commit, checkpoint) and asserts the §6.1 recovery decision table on restart.
  WP1 landed "one prepare/commit roll-forward row executed"; this completes the table.
- **Depends:** WP1 save points (landed). **Done:** F08 "crash at every save point" EXECUTED.

#### Increment 3.5 — F08 retention churn
- A churn driver (many commits/checkpoints) asserting retention ≤ 80 MiB.
- **Done:** F08 "retention ≤ 80 MiB under churn" EXECUTED.

### Phase C — Tier-2 stock client (unblocks WP2 4.2)

#### Increment 3.6 — `factuanti_e2e_driver` + `util/test_factuanti_e2e.sh`
- A driver binary + shell runner that starts a real `factuantiserver` on a temp world,
  connects an UNMODIFIED stock Luanti client (scripted scenarios), runs the F01–F08
  stock-client scenarios, and records the results (the harness contract: a row flips to
  EXECUTED only when its run is recorded).
- **Unblocks:** WP2 increment 4.2 (F04 step 2 real-bridge capacity proofs) + F01 "client
  prediction matches server placement" (Tier 2).
- **Done:** the driver + runner exist; at least the F04 step-2 capacity scenarios and the
  F01 prediction row run against a stock client.

### Phase D — Tier-3 survival (overlaps WP6)

#### Increment 3.7 — `games/factuanti/SURVIVAL.md` human run
- The click-by-click survival acquisition guide + the Tier-3 human run checklist (a
  stock-client player reaches steam EU without `/give`, creative or direct FFI). Overlaps
  WP6 (the playable milestone) — coordinate, do not duplicate.
- **Done:** F06 "craft action veto + SURVIVAL.md progression" EXECUTED (Tier 3).

### BLOCKED (do not force)

- **F07 "two miners cannot duplicate a shared deposit"** — blocked on the deposit-model
  decision (`deposit_pos = miner_pos − Y` is injective; a shared deposit target needs the
  decision). Tracked separately (WP4 remainder), NOT part of WP3.

## 4. Dependencies

- **WP2:** increment 4.2 (F04 step 2) is BLOCKED on Tier-2 (increment 3.6). WP2 increment
  2.3 (legacy submit/mirror deletion) is DEFERRED — its prerequisite (wire native-inventory
  reconciliation into the batch) is independent of WP3 but should land before the legacy
  sync is deleted; track alongside.
- **WP1:** the F08 crash-point rows (increment 3.4) ride WP1's landed save points; WP1's
  legacy-world migration importer + measured I/O targets remain WP1 scope (not this WP).
- **Stock client:** Tier-2 needs an unmodified Luanti client binary + a scripted scenario
  runner; the client is NOT modified (11a F01/F09 rule).
- **WP6:** Tier-3 (SURVIVAL.md) overlaps the WP6 survival slice — coordinate.

## 5. Out of scope

- Any stock-client modification (the client stays unmodified — acceptance is against it).
- Counting direct Rust tests as real-adapter/stock-client evidence (11a rule).
- The F07 two-miner deposit-model decision (WP4 remainder).
- WP5 (F10 enforcement + F11 recipes) / WP6 (survival slice) proper — this WP only provides
  their acceptance harness; the feature work is those WPs.

## 6. Verification (per increment + at WP3 close)

- **Rust:** `cargo fmt`, `cargo build --all-targets`, `cargo clippy --all-targets`,
  `cargo audit`, `cargo test` — zero warnings, all green (the harness adds C++/driver
  code; the Rust sim gates stay green).
- **C++:** rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + the full suite
  (`--run-tests`) green. The Tier-1 fixture (3.1) and fault-injection (3.4) rows execute
  in-process; the matrix `executed` flags flip only with a recorded run.
- **Tier 2 (stock client):** `util/test_factuanti_e2e.sh` runs the driver against an
  unmodified client; scenarios are recorded (the row flips to EXECUTED with evidence).
- **WP3 close:** every F01–F08 matrix row is EXECUTED or an honest justified placeholder;
  a stock-client scenario has run for the first time; WP2 4.2 + WP1 crash-point tests have
  their harness. Exit: 11a F09 §9 per tier — "never count direct Rust tests as
  stock-client proof."

## 7. Suggested execution order

3.1 (real Server fixture) → 3.2 (F02 real-handler rows) → 3.3 (F01 placement + F04 batch-live)
→ 3.4 (F08 fault injection) → 3.5 (F08 retention) → 3.6 (Tier-2 stock client — unblocks
WP2 4.2) → 3.7 (Tier-3 SURVIVAL.md, overlaps WP6). Phase A (3.1–3.3) is the immediate next
step: it proves the just-landed WP2 C++ paths through the real handlers and is the
foundation Phase B/C build on.