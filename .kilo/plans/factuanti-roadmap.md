# Factuanti — Global Roadmap (single actionable plan)

**Status:** IN PROGRESS. Consolidated 2026-12-27; matrix added 2026-12-28; post-T0.3 cleanup
2026-12-29; inventory authority migration complete 2026-12-30; **architecture remediation
sessions 1–4 landed 2027-01-01 (uncommitted working tree) — backlog in
`factuanti-architecture-remediation.md` §2**. The immediate goal remains the
**human-testable Tier 0 / P0 Survival session** — T0.4 is the sole remaining Tier-0 step. This
file is the feature/gameplay backlog and the status authority; the architecture migration
backlog (D1 single-writer, D2 RON) lives in `factuanti-architecture-remediation.md`.

**Verification baseline (2027-01-01, post-remediation working tree):** Rust
`cargo fmt`/`build --all-targets`/`clippy` zero warnings, **549/549 tests passed** (debug +
release), `cargo audit` rc=0; `factuantiserver` and `factuanti_e2e_driver` rebuilt
warning-free. Catch2: `[factuanti]` 51 cases 42/9 and `[factuanti_e2e]` 19 cases 9/10 — the
documented F11 recipe-drift baseline family (grew by one `[factuanti]` failure after the T6
steel-recipe move; owner content-vs-tests decision pending, remediation §2.2). Live e2e:
**`f11_chains` PASS 2027-01-01** (steel_conserved=1, wafers=2, circuits=1, gold_wire=2,
milestones M0,M2,M1,M3 — the session-4 scenario earns M2 before the steel chain after the
steel + furnace_mk2 tier move); `spike` + `cycle` PASS (session 3). Not re-run against the
current tree: `tier0_survival`, `survival_bootstrap` (last PASS 2026-12-29), `drop-pickup`,
`steam_slice`, `f10_gates`. **The human Tier 0 run (T0.4) is the sole open Tier-0 gate.**

---

## 0. Document map and authority

| Document | Role | Status |
|---|---|---|
| **`factuanti-roadmap.md`** (this file) | Current status, priorities, increments, contracts and acceptance gates | **LIVE — start here** |
| `factuanti-architecture-remediation.md` | Architecture migration backlog (D1 single-writer, D2 RON) + completed-work record | **ACTIVE — sessions 1–4 landed 2027-01-01; remaining work in its §2** |
| `inventory-rust-authority.md` | Inventory authority migration record (A1–A3 landed) | **COMPLETE 2026-12-30** — compact record; contracts live in §7.3 |
| `factuanti-11a-implementation-foundation.md` | Design reference F01–F09: ABI, storage, transaction contracts and tests | Reference; its status banners are historical |
| `factuanti-11b-implementation-content.md` | Design reference F10–F19; F27/F28 sections pending | Reference; its status banners are historical |
| `factuanti-11c-implementation-world-systems.md` | Design reference F20–F26; F26 section pending | Reference; its status banners are historical |
| `factuanti-guidance-hud.md` | Design reference for phases, HUDs, feats and machine ownership/access | Reference; no separate backlog |
| `factuanti-09-ffi-reference.md` | FFI/API reference | Living reference; E5 sync debt is explicit in its header |
| `factuanti-10-code-reference.md` | C++/engine integration reference | Living reference; E5 sync debt is explicit in its header |
| `games/factuanti/SURVIVAL.md` | Click-by-click player guide and human-run checklist | Player documentation; update with each playable increment |

**How to use:** execute §4 in order, one increment at a time. After Tier 0, execute §5 by priority.
The consolidated priority/criticality/dependency matrix is §3.5; §4/§5 remain the work specs and
done criteria. An increment is done only when its code, tests, player documentation and this roadmap are updated
together. Re-grep the source before implementing: guide "current evidence" blocks are snapshots,
not status authority. Never maintain a second remaining-work list beside this file.

---

## 1. Goal and tier boundaries

Build `factuantiserver`, a fork of `luantiserver` adding a Factorio/Satisfactory-style factory
simulation written in **Rust**:

- **Stock Luanti client**: no client or protocol changes.
- **Native game logic**: nodes, items, recipes, machines, belts and networks defined and simulated
  in Rust, without Lua mods.
- **Reused C++ engine infrastructure**: protocol, map/DB, players, emerge/mapgen and serialization
  remain Luanti's.
- **Lua present but idle**: the VM remains in the build but loads no game mods.

Long-term progression: coal discovery → steam → electricity → renewables → nuclear → fusion →
rocket launch and victory. Fusion is mandatory: it produces the rocket engine and gates F19.

### Target game vision

```text
Tier 0  — Survival: manual mining and basic crafting
Tier 1  — Coal and steam: drills, purification, pump, boiler, turbine
Tier 2  — Electrification: electric machines, solar, wind, hydro, batteries
Tier 3  — Advanced industry: electronics, oil, uranium and nuclear power
Tier 4  — Fusion and space: plasma fusion, rocket engine, assembly, launch and victory
```

### Tier 0 test boundary (current priority)

**In scope for the first human test:**

1. Join a fresh v6 world with the unmodified stock client; see the guide form and phase HUD.
2. Chop tree trunks by hand and craft the wooden pickaxe (3 wood).
3. Observe clear bare-hand refusals on stone and ore; mine stone with the pickaxe.
4. Descend through dirt/stone and mine one coal deposit with the pickaxe.
5. Receive the raw coal yield, fire **M0 (Coal Discovery)**, raise the ceiling to 1 and display
   the transition from **P0 Survival** to **P1 Coal & Tier-1**.
6. Stop the server cleanly and record the run, seed, build and any friction.

**Out of the Tier 0 acceptance gate:** furnace/generator/purifier/miner placement, smelting,
belt automation, steam EU, F11 chain completion, scale/soak and general persistence hardening.
Those are Tier 1+ or later proof work (§5). Crafting a stone pickaxe or a chest is optional
practice, not an acceptance requirement.

This boundary matches the implemented progression: wood, the wooden pickaxe, stone and raw coal
are available at ceiling 0; furnace, generator, purifier and miner are tier-1 content unlocked by
M0. There is no implemented progression deadlock before M0.

---

## 2. Non-negotiable external compatibility

1. An unmodified Luanti client must connect, render, interact and synchronize without a protocol
   fork, new opcode, changed packet layout or client mod.
2. Use existing nodes, formspecs, chat, HUD, sounds, particles, sky/cloud and map-update packets.
3. Lua remains idle. Interaction uses native engine adapters and Rust, not game Lua.
4. Existing worlds need a tested migration when saved IDs or save layouts change. Removing an
   internal FFI or C++ hook requires call-site/test updates, but not a world migration by itself.
5. Every replacement must prove the real stock-client path. Direct Rust tests alone are **not**
   acceptance evidence for placement, crafting, mapgen, inventories or presentation.

**Scope exclusions (v1):** no circuit-signal network, blueprints, custom client entity, train,
robot, remote Moon, or true separate dimension.

---

## 3. Verified status (audit 2027-01-01)

### 3.1 Landed — do not redo

- **Foundation (F01–F10):** native placement and unified item/node registries; typed inventory
  vetoes; drained-batch mutation with `SimWriteTransaction`, generation checks and commit-time
  CAS; journal/snapshot/recovery lifecycle; native-wins deposit extraction and manual-dig codecs;
  F10 progression rules with server-side enforcement; F09 Tier-1 matrix and the Tier-2
  stock-protocol driver.
- **Engine persistence:** engine world state lives in Rust-owned `<world>/world.sqlite`; the C++
  database backends were removed (commits `4b126e53f`, `3639e438f`). Simulation state uses
  `factuanti.db` plus `factuanti_journal.log`.
- **Early game:** v6 survival scenarios and `SURVIVAL.md`; forests, wood, pickaxes and durability;
  ore and stone pickaxe gates; wood/charcoal fuel; real flowing/swimmable water; pastel textures;
  full-table craft-multiset uniqueness; driver wood-drop settling (commits `0180bf249`,
  `dfb698403`, `ef4ef4af8`, `35873f049`, `14342ac8e`, `d181e1957`, `997113644`).
- **F11 wave 1:** vector recipes, stable ids, `FluidRequirement`, fail-closed loading,
  count-aware capacity/conservation and the cycle-commit contract landed in `5fbd2aa09`.
  `f11_chains` landed in `1cdef0635` with real-bridge steel/wafer/circuit-board/gold-wire proof.
  Fluid-consuming recipe execution still waits for F21.
- **Guidance workstream:** Rust phase/objective and quest/feat engines, persistence, machine
  ownership/access, native guide form, two HUDs, completion chat and `SURVIVAL.md` documentation
  landed in `8166861e6`, `98faf93dc`, `0fda5e8c3`. FFI stabilization, P0 alignment and refusal
  feedback landed in T0.0/T0.1 (2026-12-28); the content-rich `tier0_survival` E2E landed in
  T0.3 (2026-12-29); the human run remains (T0.4).
- **Tier-0 E2E + its fixes (2026-12-29):** the `tier0_survival` scenario, harness wiring and the
  Q1-hook MoveSomewhere crash fix (`e8758b2cf`); the native `/guide` + `/factuanti_tech` chat
  ordering ahead of the builtin handler, the observed-gain tier0 wood accounting and the harness
  skip-path guards (`4d8d5bd95`). Findings and fix records: §3.6–§3.7.
- **Architecture remediation (sessions 1–4, 2027-01-01, uncommitted working tree):** phase-0
  regression tests + the T6 FurnaceMk2 content move; FFI safety hardening; persistence
  crash-safety + recovery hardening; phase-2 remainder + phase-3 core; session-3 category-A
  items; the session-4 owner tier move (steel_ingot + furnace_mk2 → tier 2) with the
  `f11_chains` M2 phase and two live-run bug fixes (`factory_add_machine` missing the
  `FurnaceMk2 = 10` arm; driver NODEDEF list missing `factuanti:furnace_mk2`). Record:
  `factuanti-architecture-remediation.md` §4.

### 3.2 Evidence and honest gaps

| Area | Current evidence | Not proven / current gap |
|---|---|---|
| Rust | `cd factory_rust && cargo test`: **549 passed** (2027-01-01, debug + release); `fmt`/`clippy`/`audit` clean | Rust checks must be rerun after each increment |
| C++ | `factuantiserver`, `factuanti_e2e_driver` rebuilt warning-free (2027-01-01); Catch2 `[factuanti]` 51 cases 42/9, `[factuanti_e2e]` 19 cases 9/10 (recipe-drift baseline family, owner decision pending) | Catch2 stale recipe expectations need the owner content-vs-tests decision (remediation §2.2) |
| Stock-protocol E2E | **`f11_chains` PASS 2027-01-01** (146 s, steel_conserved=1, wafers=2, circuits=1, gold_wire=2, milestones M0,M2,M1,M3 — session-4 scenario earns M2 before the steel chain); `spike`+`cycle` PASS (session 3, 2027-01-01); earlier records: `tier0_survival` PASS twice 2026-12-29, `survival_bootstrap` PASS (250 s) 2026-12-29, `f11_chains` PASS (135 s, M0,M1,M3) 2026-12-29 | Not re-run against the current tree: `tier0_survival`, `survival_bootstrap`, `drop-pickup`, `steam_slice`, `f10_gates`. `survival_automation` still red — the pre-existing "no buildable train geometry" signature → S0. The recipe-switch stall family (solar/processor rows) stays open → S1 |
| Guidance | `tier0_survival` asserts the exact P0 join text, the P0→P1 phase switch, the P0 feat lines and the `/guide` reopen (2026-12-29) | Non-Tier-0 phase-change, quest-recap and ownership/access rows are not content-verified → E4 |
| Human acceptance | `SURVIVAL.md` and a throwaway v6 testworld exist | No recorded human Tier 0 run; no human steam run |
| Scale/soak | Micro-benchmarks and append-path measurements exist | Real-disk/integration targets, representative scale and 72-hour soak remain |

> Gaps closed by T0.0–T0.2 (2026-12-28), T0.3 + §3.6–§3.7 (2026-12-29) and the remediation
> sessions 1–4 (2027-01-01): FFI NUL-termination + bounded ownership, the zero-warning rebuilds,
> the `tier0_survival` E2E, green `spike`+`cycle`, the FFI-safety + persistence crash-safety
> hardening, and the live `f11_chains` PASS with the mk2 live-registration fix. Still open: the
> human Tier 0 run (T0.4), the E4 guidance content rows, the recipe-switch stall family (S1),
> the E6 wording decision and scale/soak.

### 3.3 Blockers at audited HEAD (resolved — record)

The 2026-12-27 audit found four blockers — FFI memory safety (non-NUL guidance pods + per-call
leaks), the P0/P1 guidance mismatch, silent craft/placement/dig refusals and `SURVIVAL.md`
drift. All four were resolved by T0.0–T0.2 (2026-12-28: bounded FFI arenas + fail-closed
boundaries; the P0 order `wood → wooden pickaxe → stone → coal/M0` + refusal feedback; Tier-0
checklist honesty) and verified. Details in git history (`3b46ce038`, `f9a1cd9c3`).

### 3.4 Working-tree re-check (2026-12-28 — record)

A pre-T0.0 re-check found three deviations, resolved by two user decisions the working tree was
brought in line to: **(1)** guidance pods use bounded reuse/destruction — no per-call
process-lifetime leak is allowed; **(2)** the P0 objective order is
`wood → wooden pickaxe → stone → coal/M0`, pickaxe before "Mine stone". T0.0–T0.3 completed
2026-12-28/29. **T0.4 remains:** no human run is recorded.

### 3.5 Consolidated priority and dependency matrix

This matrix is a prioritization view over §4–§5, not a second remaining-work list: task IDs,
work specs and done criteria remain in §4/§5. Criticality: **BLOCKER** = Tier 0 human
acceptance gate; **HIGH** = blocks the next playable milestone or acceptance evidence;
**MEDIUM** = scheduled debt/decision work; **LOW** = conditional or deferred.

| # | Task | Pri | Criticality | Depends on | Status (2027-01-01) |
|---|---|---|---|---|---|
| 1 | T0.4 Record the human Tier 0 run (§8.1 gate) | P0 | BLOCKER | none (T0.0–T0.3 landed) | Not started — the sole remaining Tier-0 gate; `/guide` works for the run (§3.6.2) |
| 2 | S0 Tier-1 early-game human run (no `/give`) | P1 | HIGH | T0.4 | Not started — the bootstrap E2E PASSes post-fix (§3.6.1); the automation scenario still fails with the pre-existing "no buildable train geometry" signature (repair/replace stays in S0) |
| 3 | S1 F11 wave-1 proof gaps (solar/processor/circuit stalls, watered-hold) | P1 | HIGH | Tier 0 gate (§4) | Partially landed — `f11_chains` PASS 2027-01-01 (M0,M2,M1,M3, gold_wire=2) after the session-4 scenario fix; the recipe-switch stall investigation (solar/processor/advanced-circuit rows are filed as follow-ups in the scenario) and the watered-hold rows stay open |
| 4 | S2 Tier-1/steam real-path proofs (boiler `MEET_ADDNODE`, craft veto, ids, drill) | P1 | HIGH | S1 | Not started |
| 5 | S3 Steam scenarios (`steam_slice` hardening + `steam_survival`) | P1 | HIGH | S1, S2, H1 | Not started |
| 6 | S4 Steam guide section + human steam acceptance | P1 | HIGH | S0, S3 | Not started |
| 7 | H1 F04/F09 capacity + acceptance-matrix proofs | P1 | HIGH | none (Tier-2 driver landed); coordinate with S3 | Not started |
| 8 | H3 F08/F10 crash + I/O matrix | P1 | HIGH | none | Not started |
| 9 | H4 Recovery usability (quarantine/resync) | P1 | MEDIUM | H3 | Not started |
| 10 | H2 F02 step-7 reconciliation + legacy-path removal | P1 | MEDIUM | none | **Closed 2026-12-30** — superseded by the inventory migration: the Rust store is the sole decider (no reconciliation path remains) and the legacy submit/chat paths are removed (plan: `inventory-rust-authority.md`) |
| 11 | H5 Legacy-world audit + explicit user decision | P1 | MEDIUM | user decision | Not started |
| 12 | E4 Guidance content rows (phase change, recap, ownership) | P2 | MEDIUM | none (T0.3 landed) | Not started |
| 13 | E1 `stack_max` decision + registry forwarding | P2 | MEDIUM | user decision | Not started |
| 14 | E3 F07/F16 remainders (shared-deposit model) | P2 | MEDIUM | user decision | Not started |
| 15 | E2 Early-game navigation/pacing | P2 | LOW | T0.4 friction observation (conditional) | Not started |
| 16 | E5 Living-reference sync (09 FFI / 10 code) | P2 | LOW | T0 + F11 stabilization (S1) | Not started — debt grew: the references predate the inventory migration (A1–A3), the sounds ABI and the session 1–4 FFI/persistence changes; their headers carry the updated debt note |
| 17 | World-systems wave: F15 → F20 → F21 → F22/F23, F25, F26 | P1/P2 | MEDIUM | F21 after F20; F21 unlocks fluid F11 recipes; F26 needs natural water (landed) | Not started |
| 18 | Factory-depth wave: F12 (inserters, underground belts/pipes, belt sorters/mergers/splitters) → F24, F13, F14, F16, F17 | P1/P2 | MEDIUM | F24 after F12; F14 after F21/F25; fluid F11 recipes after F21 | Not started |
| 19 | Nuclear/fusion/space wave: F18 → F27 → F19; F28 alongside | P1 | MEDIUM | F27 gates F19 (mandatory rocket engine) | Not started |
| 20 | Hardening/release: scale benchmarks → 72-hour soak → final F01–F28 acceptance | P1 | HIGH | waves 17–19 | Not started |
| 21 | Architecture remediation (D1 single-writer migration, D2 RON content) | P1/P2 | MEDIUM | owner decisions in remediation §2.3 | Sessions 1–4 landed 2027-01-01 (uncommitted); remaining work in `factuanti-architecture-remediation.md` §2 — D1 migration + D2 not started |
| 22 | E6 Post-tier-move content wording (P1 "Smelt steel" objective, M0 chat message) | P2 | MEDIUM | session-4 tier move (landed) | Not started — owner decision: reword or re-tier (steel + furnace_mk2 are tier 2; in survival M2 now fires before M1) |

**Critical path to the first human acceptance:** T0.4 → the §8.1 human gate — the sole
remaining Tier-0 step (T0.0–T0.3 landed 2026-12-28/29: `3b46ce038`, `f9a1cd9c3`, `e8758b2cf`,
`4d8d5bd95`; findings/fixes §3.6–§3.7).

### 3.6 T0.3 findings and fixes (2026-12-29 — all resolved, record)

1. **Q1-hook MoveSomewhere OOB crash** — fixed `e8758b2cf` (the hook read `list->getItem(to_i)`
   after `apply()` had restored `to_i = -1`; fix captures the source stack before `apply`).
   Proven by `tier0_survival` + the post-fix bootstrap rerun (250 s). The `survival_automation`
   reds are a separate pre-existing issue ("no buildable train geometry" → S0).
2. **Builtin chat shadowing of `/factuanti_tech` + `/guide`** — fixed `4d8d5bd95` (the two
   read-only native commands run before the `on_chat_message` script hook; `/giveme` stays
   after it). Proven by two recorded PASS runs (`chatcmds=tech+guide`).
3. **Harness:** dedicated fresh v6 world (seed 777, `FACTUANTI_TIER0_SEED` /
   `FACTUANTI_SKIP_TIER0` overrides), tier0 server log + panic grep before the shutdown.

### 3.7 The tier0 wood-conservation race (2026-12-29 — resolved, record)

Late trunk drops could land after their dig's settle window and escape the wood conservation
identity. Fixed by **observed-gain accounting** in the driver (`m_item_gain_totals` accumulated
over `TOCLIENT_INVENTORY` deltas — the server inventory updates are the authoritative item
flow); two consecutive PASS runs recorded (`wood_gained=3 wood_left=0`). The skip-path `set -u`
crash in `util/test_factuanti_e2e.sh` was fixed in the same increment.

---

## 4. Priority 0 — Tier 0 playable test (execute in order)

### T0.0–T0.2 — Landed (2026-12-28, `3b46ce038` + `f9a1cd9c3`)

Bounded guidance-FFI arenas + fail-closed boundaries + exact-string/ownership tests (T0.0),
P0 order `wood → wooden pickaxe → stone → coal/M0` + craft-table summaries + refusal feedback
(T0.1), `SURVIVAL.md` Tier-0 checklist honesty (T0.2). **The remaining Tier 0 work is T0.4.**

### T0.3 — Landed (2026-12-29, `e8758b2cf` + `4d8d5bd95`)

`tier0_survival` automates the Tier-0 checklist with NO `/give`, NO creative and NO direct
FFI: exact P0 join text, step-1b chat-command reachability, bare-hand stone/ore refusals, the
wood → pickaxe → stone loop with conservation identities, and M0 → ceiling 1 → phase P1.
PASS recorded twice (2026-12-29); findings/fixes §3.6–§3.7. **The remaining Tier 0 work is
T0.4.**

### T0.4 — Record the human Tier 0 run

**Run:**

```bash
cmake --build build --target factuantiserver factuanti -j4
FACTUANTI_SEED=777 make factuanti-testworld
# second terminal:
bin/factuanti --address 127.0.0.1 --port 30000 --name <player>
```

Play the Tier 0 checklist in `SURVIVAL.md`, stop with Ctrl-C and let shutdown complete, then record
the build/commit, seed, client/server logs and observed friction.

**Done:** every Tier 0 acceptance box in §8.1 is checked by a real human run. Any friction gets a
fix-forward T0.x increment; do not revert working systems or silently narrow the acceptance path.

---

## 5. Consolidated backlog after Tier 0

Priority order below replaces the stale WP1–WP10 “NEXT IN ORDER” list. Feature IDs and guide
references remain stable; this section is the sole remaining-work list.

### P1-A — Tier 1 / steam vertical slice (next playable milestones)

1. **S0 — Record the Tier-1 early-game human run.** Continue after M0 through the no-`/give`
   furnace/generator/purifier → ingot path, then prove and play the first miner + belt → chest
   automation without admin items. Repair or replace the current `/give`-based automation scenario
   rather than counting it as survival acceptance; record the human run separately from Tier 0.
2. **S1 — Close F11 wave-1 proof gaps.** Investigate and fix the solar-panel/processor/
   advanced-circuit recipe-switch stalls and the concrete watered-hold driver instability from
   `f11_chains`; distinguish driver synchronization bugs from Rust rule bugs with focused tests.
   Status 2027-01-01: `f11_chains` PASSes live (session 4) with the steel/wafer/circuit/
   gold-wire rows executed; the recipe-switch stall investigation (the solar/processor/
   advanced-circuit rows are filed as follow-ups inside the scenario) and the watered-hold
   rows remain open.
3. **S2 — Complete the Tier-1/steam real-path proofs.** Re-grep first, then prove only the missing rows:
   boiler through real `MEET_ADDNODE` exactly once with idempotent metadata and in-game coal
   consumption; real craft veto; node-backed id round-trips; drill/formspec/cycle with raw ore and
   gangue. Use recorded stock-protocol or real-adapter evidence, never direct Rust calls alone.
4. **S3 — Land the two steam scenarios.** Harden `steam_slice` as the mechanics row and add
   `steam_survival` as the full no-`/give` acquisition → boiler → turbine → EU path. Use the F11
   recipe table as the acquisition contract; add no extra material chains without a user decision.
   Coordinate capacity coverage with H1 instead of duplicating it.
5. **S4 — Steam guide and human acceptance.** Add the steam section to `SURVIVAL.md`, then record
   a human run reaching steam EU without admin items.

**Exit:** the Tier-1 early-game loop and the steam loop each have recorded no-admin human runs;
all F11 wave-1 rows are executed or have an honest, source-cited placeholder.

### P1-B — Correctness and persistence proof debt

These items do not block the Tier 0 test unless T0 exposes them, but they precede broad content
expansion.

1. **H1 — F04/F09 real-bridge capacity and acceptance-matrix proofs.** Prove stack limits,
   container capacities, backpressure and id rules through the real `FactoryBridge` and stock
   protocol. Add recorded driver rows for fill/hold cycle, drag mid-cycle, chest-through-belt and
   edit-during-production. The Tier-2 harness exists; this is **unblocked**, not blocked.
2. **H2 — F02 step-7 reconciliation then deletion. CLOSED 2026-12-30** — superseded by the
   inventory migration: the Rust store became the sole decider (no reconciliation path
   remains) and the legacy submit/chat paths are removed (`inventory-rust-authority.md`).
3. **H3 — F08/F10 crash and I/O matrix.** Add the player-database-save and batch-close fault
   points, the F01 restart-at-crash-point variant, and the complete F10
   milestone-transition/publication crash matrix specified by guide 11b §1 (including commit
   append/close, checkpoint/truncation and recovery). Add real-disk/integration p95 and throughput
   measurements.
4. **H4 — Recovery usability.** Reproduce the unclean-shutdown quarantine and unresolved-`prepared`
   same-session poisoning; implement unambiguous resync/roll-forward while preserving
   fail-closed quarantine for ambiguous state.
5. **H5 — Audit and decide remaining legacy behavior separately for engine and simulation state.**
   Engine layer: the current user directive keeps no four-file migration and starts a world without
   `world.sqlite` fresh. Simulation layer: inventory the coverage of the existing `migrate.rs`
   chain and one-time `factuanti_sim.dat` import, then identify which pre-Rust worlds or older
   `factuanti.db` versions still quarantine. Record an explicit user decision for any remaining
   importer; **do not build a new importer or duplicate/remove the existing migration chain until
   then**. Test and document current fresh-start, migration and quarantine behavior without
   conflating the two storage layers.

**Exit:** real-path capacity and recovery rows are recorded; no duplicate submit authority remains;
the legacy-world behavior matches an explicit user-approved contract.

### P2-A — Early-game and guidance follow-ups

1. **E1 — B3 `stack_max`:** decide the per-node source/values with the user, then forward the Rust
   registry value through the node-item registration path instead of the hardcoded 99.
2. **E2 — Early-game navigation and pacing (only if T0 observes friction):** decide whether to
   keep the prospecting descent, add a guaranteed nearby starter deposit or expose surface ore;
   address kept-ore shaft navigation and add spare-pickaxe guidance. Balance/worldgen changes
   require an explicit user design decision.
3. **E3 — F07/F16 remainders:** decide the shared-deposit model before the literal two-miner test;
   schedule node→stone/clear-all and visual-stage/purity UI as separate content increments.
4. **E4 — Guidance content rows:** finish the non-Tier-0 phase-change, quest recap and
   ownership/access scenarios. Optional statbar media is not prioritized.
5. **E5 — Synchronize the living references:** update `factuanti-09-ffi-reference.md` for F11 and
   the guidance/ownership FFI surface, and `factuanti-10-code-reference.md` for current enforcement,
   early-game and guidance hooks. Add the F26/F27/F28 design sections when those waves are
   scheduled; until then, roadmap §3 is the status authority. Scope note 2027-01-01: the debt
   now also covers the inventory migration (A1–A3), the sounds ABI and the session 1–4
   FFI/persistence changes.
6. **E6 — Post-tier-move content wording (new, session 4):** the P1 guidance objective
   "Smelt steel" (`guidance.rs` PHASE_OBJECTIVES) and the M0 chat message ("You can now build
   steam power: pump + pipes + boiler + steam turbine") promise steel/steam at ceiling 1, but
   the steam_turbine craft needs tier-2 steel (steel_ingot + furnace_mk2 moved to tier 2 by
   owner decision, session 4) — in survival M2 (Electrification) now fires before M1. Reword
   the objective/message or re-tier the content; owner decision.

### P2-B — Approved long-term waves

- **World systems:** F15 → F20–F23 + F25 + F26 in dependency order. Real natural water liquids are
  landed; F20 oil-field biomes/finite oil and F26 hydro turbines are not. F26 produces EU only
  adjacent to natural water and refuses placement without it.
- **Factory depth:** F12–F14, F16, F17, F24; fluid-consuming F11 recipes follow F21. F12 covers the
  inserters, the underground belts/pipes and the physical belt sorters/mergers/splitters (native
  configuration + Rust-owned in-transit buffers, guide 11b §3 — the already-registered
  `factuanti:sorter`, `factuanti:merger` and `factuanti:splitter` nodes and their WIP logistics
  path are consolidated there); F24's chest network stays separate. F17 production statistics/admin
  commands are distinct from the landed guidance-workstream HUDs.
- **Nuclear/fusion/space:** F18 → F27 → F19, with F28 alongside the nuclear chain. F27 consumes
  depleted-uranium-derived plasma, produces clean EU and builds the mandatory rocket engine. F28
  uses `node_damage` and a wearable hazmat suit reducing that radiation damage by 95%.
- **Hardening/release:** representative scale benchmarks, optimization only where measured, then
  the 72-hour soak, final F01–F28 pack acceptance and the separate guidance-workstream gates.

---

## 6. Feature register (F01–F28 + guidance workstream)

Priority: **P0** correctness/security/survival blocker; **P1** approved gameplay/content;
**P2** approved balance/presentation/operability. Status is a concise snapshot; §4/§5 own the work.
`G` labels the already approved guidance wave; it is **not** a new feature ID and does not expand
the approved F01–F28 pack.

| ID | Feature | Pri | Current status | Next work |
|---|---|---|---|---|
| F01 | Native node placement and prediction | P0 | Core and real placement paths landed | Missing real-path rows in S2 |
| F02 | Formspec/command security | P0 | Steps 1–6 + the generic command transport landed; the legacy per-command paths are removed (3a); session-2 FFI hardening (catch_unwind on every entry, `slice_or_empty`, fail-closed null checks) | — |
| F03 | Sparse IDs and unified registry | P0 | Core and registry round-trip landed | Node-backed edge proofs in S2 |
| F04 | Stack/container/batch/generation integrity | P0 | Steps 1/3/4/9–13 landed; step 2 unblocked; session-2 generation-bump discipline on every machine mutation | H1 |
| F05 | Boiler dual registration and fueled generator | P0 | Rust and generator paths landed | Boiler real `MEET_ADDNODE` proof in S2 |
| F06 | Native crafting and survival acquisition | P0 | Full craft set and F10 gating landed | T0.4, then S0/S3/S4 |
| F07 | Deposit authority and digging | P0 | Manual-dig/drill batch codecs landed | E3 design decisions |
| F08 | Versioned persistence and journal | P0 | Core lifecycle + session 2–3 crash-safety/recovery hardening landed (finish_prepared error matching, retention pre-check, atomic `write_anchor`, replay base validation + `base_batch_id` chaining, `truncate_invalid_tail` pre-validation) | H3/H4/H5 |
| F09 | Stock-client E2E harness | P0 | Tier-1 matrix and Tier-2 driver landed; `tier0_survival` PASS recorded; the drop-pickup row added 2026-12-30; `f11_chains` PASS 2027-01-01 (M0,M2,M1,M3) after the session-4 scenario fix | T0.4, then H1 |
| F10 | Progression and enforced unlocks | P1 | Rule engine and enforcement landed; session-4 owner tier move (steel_ingot + furnace_mk2 → tier 2; M2 now precedes M1 in survival) | Human feedback in T0.1; crash matrix in H3; E6 wording |
| F11 | Recipe capacity and production chains | P1 | Wave-1 format/core landed; the mk2 furnace (2x1) landed (T6) with its live-registration bug fixed (session 4); real-bridge rows executed in the session-4 `f11_chains` PASS (steel/wafer/circuit/gold-wire) | S1 (recipe-switch stalls); fluid execution with F21 |
| F12 | Inserters, underground belts/pipes and belt sorters/mergers/splitters | P1 | Not started; the registered sorter/merger/splitter nodes + WIP logistics path are consolidated per guide 11b §3 | Factory-depth wave |
| F13 | Machine modules and copy/paste | P1 | Not started | Factory-depth wave |
| F14 | Valves and power configuration | P1/P2 | Not started | After F21/F25 |
| F15 | Exploration mapgen and limestone strata | P1 | Not started | World-systems wave |
| F16 | Depletion, machine states and art | P2 | Some consolidated machine states landed; depletion/purity art remains | E3/factory-depth wave |
| F17 | Production statistics and admin commands | P2 | Not started; guidance-workstream HUDs are separate | Factory-depth wave |
| F18 | Multiblocks and nuclear reactor | P1 | Not started | Nuclear/fusion/space wave |
| F19 | Rocket assembly, launch and victory | P1 | Not started; gated by F27 engine production | After F27 |
| F20 | Oil-field biome and finite oil | P1 | Natural water liquids landed; oil fields not started | World-systems wave |
| F21 | Oil pumping, finite reservoirs and refining | P1 | Not started | After F20; enables fluid recipes |
| F22 | Gangue terrain engineering | P1 | Not started | World-systems wave |
| F23 | Geological scanner | P1 | Not started | World-systems wave |
| F24 | Abstract logistic item network | P1 | Not started | After F12 |
| F25 | Deterministic global weather | P1/P2 | Not started; wind remains static | World-systems wave |
| F26 | Hydroelectric power | P1 | Not started; natural water exists | World-systems wave |
| F27 | Plasma fusion and rocket engine | P1 | Not started; mandatory for F19 | After F18 |
| F28 | Radiation and hazmat protection | P1 | Not started | Alongside nuclear chain |
| G | Phase guidance, feats and machine access (workstream) | P1 | Core, wiring and guide landed; FFI stabilized (T0.0) and Tier-0 content verified (T0.3); the Q1-hook MoveSomewhere crash is fixed (§3.6) | T0.4, then E4 |

---

## 7. Binding contracts (condensed)

The detailed ABI and format specifications remain in the guides; these rules are normative.

1. **Rust-first ownership:** Rust owns game rules, registries, simulation, progression, guidance and
   Factuanti save format. Stock C++ owns engine security, native map/inventory/metadata semantics,
   mapgen execution and packets. Factuanti C++ is only a thin registration/event/snapshot/CAS/apply
   adapter. When Rust replaces a path, remove the obsolete C++ hook/FFI and update tests together.
2. **Real-path evidence:** player-facing acceptance uses the unmodified stock protocol/client.
   Direct Rust tests prove rules, not placement, crafting, presentation or inventory integration.
 3. **Storage homes:** engine world state is in `<world>/world.sqlite`; simulation state is in
    `factuanti.db` + `factuanti_journal.log`. Derived mirrors are rebuilt, never a second
    authority.
    **Amendments A1–A3 (inventory-rust-authority plan, approved by the user execute directive
    2026-12-29, landed 2026-12-30):** inventory content is **Rust-authority** end to end.
    A1 — Factuanti container content (machine `input`/`output` lists, `factuanti:chest` lists)
    moved from native-wins to the simulation store; the native `NodeMetadata` inventories of
    Factuanti containers are transport mirrors — rebuilt idempotently from Rust state after
    every committed batch, read-only for the engine, never merged back. A2 — player inventories
    (main/craft/craftpreview/craftresult; detached stays engine-owned) moved to the same
    authority; `RemotePlayer::inventory` is a transport mirror; the Lua `allow_*`/`on_*`
    callbacks lost gating authority. A3 — the Lua inventory surface is removed (InvRef, object/
    nodemeta inventory readers, ItemStack mutators, the player/detached dispatch);
    `/give`/`/giveme`/`/pulverize`/`/clearinv` run through the generic Rust command registry
    transport. Deposit counters and the other native data classes remain native-wins.
4. **Legacy worlds:** under the current engine-layer user directive, a world without
   `world.sqlite` starts fresh and no legacy four-file migration is implied. That directive does
   not decide the remaining simulation-side legacy-world import: existing `migrate.rs` and
   one-time `factuanti_sim.dat` behavior stays as implemented while H5 audits coverage and any
   explicit decision still needed. Ambiguous or corrupt state follows backup/recovery or read-only
   quarantine — never guess, clamp or silently default.
5. **Batch/recovery:** prepare → CAS revalidate → field-scoped apply → grouped save → readback →
   sole commit. A mismatch after prepare leaves an unresolved record for the recovery rules in
   this section; ambiguous stores quarantine read-only. At most one unresolved prepared record exists.
6. **Progression:** the ceiling is the maximum unlock tier over completed milestones, independent
   of completion order. Tier-0 content is available at ceiling 0; M0 raises it to 1. Guidance
   phases derive from the same milestone set and never bypass server enforcement.
7. **Recipes:** internal recipes use vectors and stable ids with typed `FluidRequirement`s.
   Wave-1 item recipes execute; fluid-consuming recipes remain non-executable until F21 rather
   than gaining a waterless fallback.
8. **Deposits:** one native metadata counter per deposit; manual extraction preflights the full
   yield and preserves the node until exhaustion. Shared-deposit behavior needs the E3 design
   decision before claiming a two-miner proof.
9. **Guidance/ownership:** phase, objectives and feats are Rust-owned and per-player. The machine
   placer is its owner; access is `All`/`Read`/`Private`, enforced server-side. FFI strings and
   buffers must have explicit length/termination and ownership contracts.
10. **Long-term safety decisions:** hydro requires adjacent natural water; fusion is mandatory for
    the rocket engine; radiation uses `node_damage` with 95% hazmat mitigation; no remote Moon or
    custom client entity in v1.

---

## 8. Acceptance gates

### 8.1 Tier 0 human-test checklist

- [ ] T0.0–T0.3 are complete and current-HEAD Rust/C++ builds pass.
- [ ] `tier0_survival` has a recorded PASS with no `/give`, creative or direct FFI.
- [ ] `spike` and `cycle` remain recorded PASS; older survival failures are triaged honestly.
- [ ] A human joins a fresh seeded v6 world with the stock client and reads the exact P0 guide/HUD.
- [ ] The human reopens the guide with `/guide` and sees the same P0 guide form (the §3.6.2 fix).
- [ ] The human chops wood, crafts the wooden pickaxe and sees clear bare-hand stone/ore refusals.
- [ ] The human mines stone, descends, mines coal and receives the expected raw yield.
- [ ] M0 fires once; ceiling 1 and the P0 → P1 HUD transition are visible; feat text is not garbled.
- [ ] No FFI panic, invalid-memory symptom or unbounded per-call guidance allocation is observed.
- [ ] The server is stopped cleanly; the run (build, seed, logs and friction) is recorded.

### 8.2 General feature and pack acceptance

- Every feature is done only when its guide criteria are satisfied and linked to executed real-path
  evidence. Update this roadmap, the relevant guide/reference and `SURVIVAL.md` together.
- Tier 1/steam acceptance requires the documented no-admin path to steam EU, not only a `/give`
  mechanics scenario.
- Persistence acceptance requires restart/chunk-reload consistency, crash-point evidence and
  explicit behavior for fresh, legacy, corrupt and ambiguous worlds.
- Final approved-pack acceptance covers F01–F28, the complete no-admin progression to
  rocket/victory, conservation under documented edge cases, and separately reported scale/soak
  results. The guidance workstream (`G`) has its own T0/E4 gates and is not renumbered into the
  approved pack without a user decision.

### 8.3 Verification commands

```bash
# Rust (run from factory_rust so its Cargo configuration is loaded)
cd factory_rust
cargo fmt --check
cargo build --all-targets
cargo clippy --all-targets
cargo test
cargo audit

# C++ (the build/ tree has both client and server enabled)
cmake --build ../build --target factuantiserver factuanti_e2e_driver factuanti -j4

# Stock-protocol harness and manual Tier 0 world
cd ..
util/test_factuanti_e2e.sh
FACTUANTI_SEED=777 make factuanti-testworld
```

---

## 9. Rules for the implementing agent

1. Read root `AGENTS.md`, this roadmap, the relevant design reference and the actual source before
   editing. Implement one increment at a time; do not rewrite adjacent subsystems opportunistically.
2. Keep repository code, tests, comments and documentation in **English**. Follow the repository
   comment-discipline rules.
3. Put game rules in Rust; keep C++ limited to engine security/storage/packet adapters. Remove
   replaced paths instead of leaving parallel authorities.
4. Add Rust rule tests, C++ integration tests and a stock-client scenario whenever player
   interaction, mapgen, inventories or presentation changes.
5. Include persistence and recovery coverage for every stateful feature; bound queues, FFI buffers,
   HUD elements, particles and map-update bursts.
6. Do not mark work done from direct Rust calls alone when the real engine path differs. Do not
   disable or skip a failing test without explicit user direction.
7. Update this roadmap and the player guide in the same change. Do not recreate separate active
   plan files or duplicate remaining-work lists.
8. **Do not commit, push, tag or perform other Git mutations without separate explicit permission.**
   Never push. Preserve the configured Git identity when a commit is explicitly requested.

---

## 10. References

- Architecture migration: `factuanti-architecture-remediation.md` (D1/D2 decisions, remaining
  work §2, completed-work record §4).
- Design guides: `factuanti-11a-implementation-foundation.md` (F01–F09),
  `factuanti-11b-implementation-content.md` (F10–F19; F27/F28 pending),
  `factuanti-11c-implementation-world-systems.md` (F20–F26; F26 section pending).
- Guidance design: `factuanti-guidance-hud.md` (`G` workstream; design only, backlog in §4/§5).
- FFI/integration references: `factuanti-09-ffi-reference.md`, `factuanti-10-code-reference.md`
  (E5 synchronization debt is marked in their headers).
- Player guide: `games/factuanti/SURVIVAL.md`.
- Landed implementation record: Git history and §3.1; do not re-implement landed waves from stale
  guide banners.
- Project rules: root `AGENTS.md`.
