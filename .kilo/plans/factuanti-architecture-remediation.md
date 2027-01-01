# Factuanti — Architecture Remediation (single-writer + data-driven content)

Decision record and migration backlog produced by the architecture review of
branch `game/factoti`. Status: approved by the project owner. **Current state
(2027-01-01):** phases 0–3 core landed in sessions 1–4 (uncommitted working
tree) — 549 Rust tests green (debug + release), fmt/clippy/build/audit clean,
live e2e `f11_chains` PASS. §2 lists only what remains; §4 compresses the
completed work to a record (the detailed session logs were removed on
2027-01-01 per owner instruction; the history lives in git and code
comments). The feature/gameplay backlog and the status authority live in
`factuanti-roadmap.md`; this file owns the architecture migration only.

## 1. Decisions

### D1 — Single writer (Rust sole authority) — decision stands, migration NOT started

All simulation state (machine inventories, deposit counters, containers,
player inventories, fluids, power) is owned by Rust and persisted through the
existing hash-chained journal + snapshots. The native C++ side becomes an
**idempotent full-state mirror** for rendering and formspecs.

Rationale: the dual-authority protocol (hint-only worker + drained batch +
native-wins + CAS revalidation + mirror reconciliation) is the root cause of
the duplicated-spend / infinite-fuel / duplication bugs documented in the
code itself. A distributed transaction between two authorities cannot be
made reliable at scale; a single writer with a local durable journal can.

Consequences (target end-state, not yet reached):
- The prepare → CAS → apply → commit → readback path is removed for machine
  inventories. `factory_batch_prepare_locked` (~1500 lines) shrinks to
  persisting Rust poststates.
- Mirror deltas carry full state, not increments: a lost delta is healed by
  the next one. No acknowledgement channel is needed.
- Deposit counters (`ore_remaining`) migrate into Rust-owned persisted
  state; node metadata becomes a mirror. This eliminates the remaining
  native-wins path.

Landed transition mechanics (sessions 1–4): the `cycle_pending` watchdog
(timeout + release, `machine.rs`), `set_machine_recipe` clearing a pending
cycle, and keeping the pending batch on commit error (retryable).

### D2 — Data-driven content (RON) — decision stands, NOT started

Content (items, fuels, machines, recipes, ores, milestones, quests) moves
from Rust literals scattered across 6+ files to declarative RON files
validated fail-closed at load by Rust (serde). Explicit stable numeric ids
are kept in the data files (validated unique at load) so existing saves
remain compatible; name-based resolution replaces every hardcoded id table
(`fuel_heat`, drop ids, milestone ids).

Load-time validations (server refuses to start on broken content):
- unknown item/machine/fluid names;
- duplicate ids;
- recipe distinct inputs/outputs exceeding the target machine's slots;
- zero counts / zero cycle time;
- craft input-multiset uniqueness.

Lua remains a possible later addition for modding; it is not part of this
plan.

## 2. Remaining work

### 2.1 Blocked on D1 (architectural, not local patches)

- **T2 burn-accumulator conservation:** `gen_burn_acc` is debited eagerly in
  `update_coal_generators` while the EnergyBurn fuel-decrement hints travel
  the lossy results boundary (generation gate / 4096 buffer / queue purge).
  A dropped hint leaves the accumulator debited but the fuel unconsumed —
  EU minted from nothing. The boiler hints on the public queue have the same
  contradiction with `bump_generation` purges. A complete fix needs either
  the D1 single-writer migration (Rust-owned fuel + production in one
  authoritative step) or an acknowledgement channel (debit-on-confirm);
  both are architectural, not local patches. (Phase 1.1 remainder — the
  watchdog and the commit-error half landed in sessions 1–2.)
- **Remaining phase 3 items** (no per-tick full-state clone of
  machines/belts/logistics, cosmetic vs conservation delta channels,
  incremental power-grid rebuilds) are coupled to the same D1 shape.
- **Phase 1.3 remainder:** the charge-rate battery flow
  (`production + min(charge, CHARGE_RATE_PER_TICK)`) was never implemented
  as specified — the power model was reworked demand-driven instead
  (2026-12-31). Owner decision: keep the battery charge flow on the D1
  roadmap or drop it.

### 2.2 Scheduled (not blocked)

- **Phase 2 structure:** split `ffi.rs` (~12.7k lines) into a directory by
  domain; move `dry_run_*` into `sim/`.
- **Phase 4 / D2:** RON content loaders, unified fail-closed load policies,
  single node classification, name-resolved id tables (`fuel_heat`, drop
  ids, milestone ids).
- **Dedicated FFI test for `factory_persistence_finish_prepared`**
  (crash→recover→finish): the error-propagation fix landed in session 3
  without coverage on that path.
- **Audit of remaining legacy `sample_delta` values** in manager tests
  (only the 5 base_batch_id-chaining sites were migrated in session 3).
- **E2E scenarios not yet run against the current tree:** `tier0_survival`,
  `survival_bootstrap`, `steam_slice`, `f10_gates`, `drop_pickup`, `idle`;
  repair or replace `survival_automation` (pre-existing "no buildable train
  geometry" signature); re-run `spike` + `cycle` against the post-session-4
  staticlib.
- **Catch2 recipe-drift baseline** (2027-01-01: `[factuanti]` 51 cases
  42 passed / 9 failed, `[factuanti_e2e]` 19 cases 9 / 10): the stale
  recipe expectations (furnace row indices shifted by the T6 steel-recipe
  move) need the owner's content-vs-tests decision — shared with
  `inventory-rust-authority.md` §5 item 1.

### 2.3 Open owner decisions

- **Backup ladder over-quarantine:** `newer_committed_delta_exists`
  quarantines even when the newer committed deltas are replayable from the
  backup (e.g. compaction crash: corrupt primary, anchor bound to the
  backup, deltas based on the backup). Relaxing it changes the documented
  §4.5 norm and the locking test — deferred per owner decision (session 2);
  the anchor-binding check + the replay base validation are the
  prerequisites if it is ever relaxed.
- **Normal checkpoint path (`retained_records`, manager.rs):** retains
  records above committed-through with re-chained hashes — normally empty
  (checkpoint runs between commit and prepare), but a non-empty retain
  would break commit→prepared references at replay exactly like the removed
  recovery field. Design decision required; not touched.
- **`ItemMetadata` version:** accepts 0..=1 because ffi.rs still encodes
  version 0 in production; tightening to == 1 requires migrating the
  producers first.
- **Post-checks `check_retention`** remaining in `save_snapshot`,
  `maybe_checkpoint`, `initialize_fresh`, `adopt_loaded_state`,
  `finish_compaction` (SQLite growth projection not exact — design decision
  required).
- **Session-4 tier-move wording (new):** the P1 guidance objective
  "Smelt steel" (`guidance.rs` PHASE_OBJECTIVES) and the M0 chat message
  ("You can now build steam power: pump + pipes + boiler + steam turbine")
  promise steel/steam at ceiling 1, while the steam_turbine craft needs
  tier-2 steel — in survival M2 (Electrification) now fires before M1.
  Reword the objective/message or re-tier the content (tracked as roadmap
  E6).
- **Game-design items from the review:** boiler fluids, satisfaction gate,
  per-node priority.

## 3. Verification discipline

- Every fix lands with its regression test; `cargo test` (debug and
  release), `cargo clippy` zero warnings, `cargo build --all-targets`.
- Conservation is demonstrated by tests: items, fluid volume, EU, ore
  counters.
- Existing tests are never weakened; a fix that would require changing an
  existing test is escalated to the owner first.
- No commit without an explicit owner instruction.

## 4. Completed work (record)

- **Sessions 1–4 (2027-01-01, uncommitted working tree on `game/factoti`):**
  phase-0 regression tests (T1/T3/T4/T5/T7) + the owner-directed T6
  FurnaceMk2 content move (mk1 stays 1x1, mk2 is 2x1, steel recipe moved);
  wave-2 generation-discipline / logistics / transfer fixes; FFI safety
  (every extern entry of both FFI files under `catch_unwind`,
  `slice_or_empty`, fail-closed null checks, commit-error batch retention);
  persistence crash-safety + recovery hardening (finish_prepared error
  matching, retention pre-check, `ResolvePrepared` contract, atomic
  `write_anchor`, replay base validation + `base_batch_id` chaining,
  `truncate_invalid_tail` pre-validation, store-version fail-closed reads);
  phase-2 remainder (deterministic multi-generator deficit,
  inventory-target guard, output reservation split) + phase-3 core
  (`Arc<RecipeRegistry>`, precomputed input/output aggregates, purifier
  auto-detection index); session-3 category-A items (A1 finish_prepared
  INTERNAL, A2 sync-path miner extraction, A4 fuel lore from
  `sim::fuel_joules`, A5 `map_list_blocks` negative errors, A6 replay
  chaining; A3 closed as a documented decision); session-4 owner tier move
  (steel_ingot + furnace_mk2 → tier 2) with regression tests, the
  `f11_chains` M2 phase, and two live-run bug fixes (`factory_add_machine`
  missing the `FurnaceMk2 = 10` arm — a placed mk2 was never registered in
  the sim; driver NODEDEF list missing `factuanti:furnace_mk2`).
  Test count: 500 → 549. Live evidence: `f11_chains` PASS (2027-01-01,
  steel_conserved=1, wafers=2, circuits=1, gold_wire=2,
  milestones=M0,M2,M1,M3); `spike` + `cycle` PASS (session 3).
- **Landed before this plan (committed, ≤ 2026-12-31):** see
  `factuanti-roadmap.md` §3.1 — do not redo.
- **Carried-forward note:** at the next section-version bump, wire
  `MigrationChain` into the restore path (A3 ruling, session 3).
