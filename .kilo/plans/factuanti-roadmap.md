# Factuanti — Global Roadmap (single actionable plan)

**Status:** IN PROGRESS. **Consolidated and re-prioritized:** 2026-12-27; **working-tree
re-checked and the priority matrix added:** 2026-12-28 (§3.4–§3.5). The immediate goal is a
**human-testable Tier 0 / P0 Survival session**. This file is the only actionable backlog; the
former early-game, steam-slice, WP3-T2 and guidance remaining-work lists are merged here.

**Verification baseline (2026-12-29, HEAD `e8758b2cf` + the §3.6.2/§3.7 fix working tree):**
Rust untouched by the fix — `cargo fmt --check` clean and **416/416 tests passed** rerun as
a sanity baseline; `factuantiserver`, `factuanti_e2e_driver` and `factuanti` rebuild without
warnings. E2E: **`tier0_survival` PASS recorded twice (2026-12-29)** with the §3.6.2
step-1b chat-command assertions and the §3.7 observed-gain wood accounting; `spike`+`cycle`
green in the same runs. The post-Q1-fix full-suite rows stand (`survival_bootstrap` PASS,
`f11_chains` PASS — both unaffected by this diff, they send neither `/guide` nor
`/factuanti_tech`; `survival_automation` stays red → S0). The human Tier 0 run (T0.4)
remains the open gate.

---

## 0. Document map and authority

| Document | Role | Status |
|---|---|---|
| **`factuanti-roadmap.md`** (this file) | Current status, priorities, increments, contracts and acceptance gates | **LIVE — start here** |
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

## 3. Verified status (audit 2026-12-27)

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
  feedback landed in T0.0/T0.1 (2026-12-28, §3.4); the content-rich `tier0_survival` E2E and the
  human run remain (T0.3/T0.4).

### 3.2 Evidence and honest gaps

| Area | Current evidence | Not proven / current gap |
|---|---|---|
| Rust | `cd factory_rust && cargo test`: **416 passed** (2026-12-29); `fmt`/`clippy`/`audit` clean | Rust checks must be rerun after each increment |
| C++ | `factuantiserver`, `factuanti_e2e_driver`, `factuanti` rebuilt warning-free (2026-12-29) | — |
| Stock-protocol E2E | **`tier0_survival` PASS recorded 2026-12-29** (fresh v6 world, seed 777, no `/give`); `spike`+`cycle` green; post-fix full-suite rerun (2026-12-29): **`survival_bootstrap` PASS (250 s)** — unblocked by the §3.6.1 crash fix — and **`f11_chains` PASS (135 s, milestones M0,M1,M3)**; historical bootstrap PASS records exist (2026-12-27) | `survival_automation` still red — the pre-existing "no buildable train geometry" signature (identical to the 2026-12-27T19:00Z rows; it `/giveme`s its components and never crafts, so the Q1 crash is not its cause) → S0. The f11 M3 stall did not reproduce in the 2026-12-29 run — intermittent; S1 stays open until the focused tests land |
| Guidance | Join smoke rows recorded `guide=1 huds=2` | Exact text, feat completion, phase change and quest recap are not content-verified; invalid C-string pointers can garble text and crash |
| Human acceptance | `SURVIVAL.md` and a throwaway v6 testworld exist | No recorded human Tier 0 run; no human steam run |
| Scale/soak | Micro-benchmarks and append-path measurements exist | Real-disk/integration targets, representative scale and 72-hour soak remain |

> Gaps closed by T0.0–T0.2 (2026-12-28, §3.4): FFI NUL-termination + bounded ownership and the
> zero-warning Rust rebuild (Rust/C++/Guidance rows), and `spike`+`cycle` E2E green with clean feat
> chat. Still open: the content-rich `tier0_survival` E2E (T0.3), the human Tier 0 run (T0.4) and
> scale/soak.

### 3.3 Blockers at audited HEAD (all resolved by T0.0–T0.2, 2026-12-28)

1. **FFI memory safety:** `factory_guidance_objective_list`, `factory_quest_completed_list` and
   `factory_quest_drain_completions` pass Rust `str::as_ptr()` values to C++ as NUL-terminated
   strings. They are not NUL-terminated; C++ reads adjacent static memory. The same functions
   also leak per-call pods/vectors. This is a P0 fix, not polish.
2. **Guidance mismatch:** P0 omits the required wooden-pickaxe craft even though quest 11 exists;
   the P1 “generator and furnace” objective only maps to the generator feat.
3. **Silent refusals:** craft, placement and dig gates log/refuse without telling the player why.
4. **Documentation drift:** `SURVIVAL.md` still claims the survival suite is proven, understates
   harness privileges/`/give` use in automation, omits the M0 precondition for Tier-1 crafts and
   has a duplicate section number.

All four were resolved by T0.0–T0.2 (2026-12-28): FFI memory safety → T0.0; guidance mismatch
(P0 pickaxe order, P1 split) and silent refusals → T0.1; documentation drift → T0.2. The
working-tree re-check and the completion record are in §3.4.

### 3.4 Working-tree re-check (2026-12-28)

Per the verification baseline, later working-tree edits were re-checked against §3 before T0.0.
That re-check (HEAD `0fda5e8c3` plus uncommitted edits, 2026-12-27 21:33–21:48) found three
deviations, all resolved by the two user decisions below: the guidance pods leaked per call
(“process-lifetime leak by contract”), P0 was ordered wood → stone → pickaxe (pickaxe after
stone), and `SURVIVAL.md` lacked the Tier 0 checklist.

**T0.0, T0.1 and T0.2 were completed on 2026-12-28** per those decisions and verified (Rust 416
tests, 3 C++ targets, `cargo audit` clean, E2E `spike` + `cycle` PASS with clean feat chat); the
pre-existing `f11`/`survival` shutdown crash is bisect-proven unrelated to this work (→ S1).
**T0.3 was completed on 2026-12-29** (§4): the `tier0_survival` scenario is wired into
`util/test_factuanti_e2e.sh` and has a recorded PASS at the current HEAD; it also exposed and
drove the fix of the P0 Q1-hook MoveSomewhere server crash (§3.6). **T0.4 remains:** no human
run is recorded.

User decisions recorded by the 2026-12-28 re-check (these resolved the working-tree deviations;
the working tree was brought in line, not the spec):

1. **Guidance pod ownership:** bounded reuse/destruction per T0.0 — the "process-lifetime leak
   by contract" comments are rejected; no per-call process-lifetime leak is allowed.
2. **P0 objective order:** the roadmap order wins — wood → **wooden pickaxe** → stone →
   coal/M0, with the pickaxe objective before "Mine stone". The working-tree order was
   corrected during T0.1.

### 3.5 Consolidated priority and dependency matrix

This matrix is a prioritization view over §4–§5, not a second remaining-work list: task IDs,
work specs and done criteria remain in §4/§5. Criticality: **BLOCKER** = Tier 0 human
acceptance gate; **HIGH** = blocks the next playable milestone or acceptance evidence;
**MEDIUM** = scheduled debt/decision work; **LOW** = conditional or deferred.

| # | Task | Pri | Criticality | Depends on | Status (re-check 2026-12-28) |
|---|---|---|---|---|---|
| 1 | T0.3 `tier0_survival` stock-protocol scenario | P0 | BLOCKER | T0.0, T0.1 (done) | **Done 2026-12-29** — PASS recorded at HEAD `4d5254324` + the §3.6 crash fix; prerequisite fix included |
| 2 | T0.4 Record the human Tier 0 run (§8.1 gate) | P0 | BLOCKER | T0.3 (done) | Not started |
| 3 | S0 Tier-1 early-game human run (no `/give`) | P1 | HIGH | T0.4 | Not started — the bootstrap E2E now PASSes post-fix (§3.6.1); the automation scenario still fails with the pre-existing "no buildable train geometry" signature (repair/replace stays in S0) |
| 4 | S1 F11 wave-1 proof gaps (solar/processor/circuit stalls, watered-hold) | P1 | HIGH | Tier 0 gate (§4) | Not started — `f11_chains` PASSed the 2026-12-29 rerun (M0,M1,M3); the stall is intermittent, the focused tests stay in S1 |
| 5 | S2 Tier-1/steam real-path proofs (boiler `MEET_ADDNODE`, craft veto, ids, drill) | P1 | HIGH | S1 | Not started |
| 6 | S3 Steam scenarios (`steam_slice` hardening + `steam_survival`) | P1 | HIGH | S1, S2, H1 | Not started |
| 7 | S4 Steam guide section + human steam acceptance | P1 | HIGH | S0, S3 | Not started |
| 8 | H1 F04/F09 capacity + acceptance-matrix proofs | P1 | HIGH | none (Tier-2 driver landed); coordinate with S3 | Not started |
| 9 | H3 F08/F10 crash + I/O matrix | P1 | HIGH | none | Not started |
| 10 | H4 Recovery usability (quarantine/resync) | P1 | MEDIUM | H3 | Not started |
| 11 | H2 F02 step-7 reconciliation + legacy-path removal | P1 | MEDIUM | none | Not started |
| 12 | H5 Legacy-world audit + explicit user decision | P1 | MEDIUM | user decision | Not started |
| 13 | E4 Guidance content rows (phase change, recap, ownership) | P2 | MEDIUM | T0.3 | Not started |
| 14 | E1 `stack_max` decision + registry forwarding | P2 | MEDIUM | user decision | Not started |
| 15 | E3 F07/F16 remainders (shared-deposit model) | P2 | MEDIUM | user decision | Not started |
| 16 | E2 Early-game navigation/pacing | P2 | LOW | T0.4 friction observation (conditional) | Not started |
| 17 | E5 Living-reference sync (09 FFI / 10 code) | P2 | LOW | T0 + F11 stabilization (S1) | Not started |
| 18 | World-systems wave: F15 → F20 → F21 → F22/F23, F25, F26 | P1/P2 | MEDIUM | F21 after F20; F21 unlocks fluid F11 recipes; F26 needs natural water (landed) | Not started |
| 19 | Factory-depth wave: F12 → F24, F13, F14, F16, F17 | P1/P2 | MEDIUM | F24 after F12; F14 after F21/F25; fluid F11 recipes after F21 | Not started |
| 20 | Nuclear/fusion/space wave: F18 → F27 → F19; F28 alongside | P1 | MEDIUM | F27 gates F19 (mandatory rocket engine) | Not started |
| 21 | Hardening/release: scale benchmarks → 72-hour soak → final F01–F28 acceptance | P1 | HIGH | waves 18–20 | Not started |

**Critical path to the first human acceptance:** T0.0 → T0.1 → T0.3 → T0.4, with T0.2 in
parallel. T0.0–T0.3 are complete and verified (2026-12-28/29, §3.4/§4); the critical path is
now T0.4 → the §8.1 human gate.

### 3.6 T0.3 findings and the P0 craft-take crash fix (2026-12-29)

Building `tier0_survival` exposed a **P0 server crash** and one integration gap:

1. **Q1-hook MoveSomewhere crash (FIXED, uncommitted at recording time).** The guidance-wave
   Q1 quest hook (`Server::handleCommand_InventoryAction`, landed in `6ff8a3dc6`, 2026-12-28)
   read `list->getItem(ma->to_i)` after `apply()` for every move landing in `main`/`hand`. A
   `MoveSomewhere` action resolves its destination slot inside `apply()` and restores
   `to_i = -1`, so the read went out of bounds (the `getItem` assert is compiled out in
   Release) and **segfaulted the server** — on every shift-move of a crafted result, which is
   exactly what the stock client sends (`guiFormSpecMenu.cpp` shift-move-after-craft). This is
   the true cause of the 2026-12-28T19:57Z `survival_bootstrap` "wooden pickaxe craft failed"
   row (the scenario crafts through the same craftresult→main take); the post-fix rerun
   **passed bootstrap in 250 s** (2026-12-29, §3.2). The `survival_automation` reds are a
   separate, earlier, pre-existing issue (the "no buildable train geometry" failure — it
   `/giveme`s its components and never crafts; → S0). Fix: capture the source stack before
   `apply`, bound the destination read, and fire `ItemCrafted` for a MoveSomewhere
   craft-result take from the captured source; the held-count snapshot is skipped for
   MoveSomewhere (the destination slot is unknown and the snapshot semantics are the held
   count — the next explicit move or hand swap refreshes it). The explicit-slot path is
   unchanged. Proven end-to-end by `tier0_survival` (its craft-result take is a
   MoveSomewhere) and by the post-fix full-suite rerun (§3.2).
2. **Builtin chat shadowing of the native Factuanti commands (FIXED 2026-12-29).**
   `builtin/game/chat.lua` eats every `/`-command it does not know ("-!- Invalid command")
   before `Server::handleChat` reaches the native Factuanti section, so **`/factuanti_tech`
   and `/guide` were unreachable through the stock chat path** (the native `/giveme` handler
   stays known-shadowed by the builtin's `/giveme`). `SURVIVAL.md` documents `/guide` as
   the player-facing guide reopen — it was broken for humans. Fix (native-before-Lua
   ordering — the first-listed option): the two read-only native commands now run BEFORE the
   `on_chat_message` script hook in `Server::handleChat`; the builtin stays untouched and
   `/giveme` stays after the hook, so the `/give`-based scenarios keep the builtin authority
   and zero scenario behavior changes. Proven end-to-end: `tier0_survival` step 1b asserts
   both commands through the stock chat path (the tech-tree formspec + the guide-form
   reopen) — two recorded PASS runs (2026-12-29, `chatcmds=tech+guide`). The ceiling stays
   proven through the real craft path (the stronger acceptance evidence): the locked-craft
   refusal at ceiling 0 and the same craft succeeding after M0. `SURVIVAL.md` §8 documents
   `/guide` as the reopen path.
3. **Harness additions.** `tier0_survival` runs on a dedicated fresh v6 world (seed 777,
   `FACTUANTI_TIER0_SEED` override, `FACTUANTI_SKIP_TIER0=1` skips); the tier0 server log is
   `tests/factuanti_e2e_tier0_server.log` and its panic grep runs before the shutdown (the S1
   shutdown crash happens after that point, when the cleanup trap kills the server).

### 3.7 The tier0 wood-conservation race and the observed-gain accounting (2026-12-29)

The §3.6.2 verification run exposed a **pre-existing scenario race** (not caused by the chat
fix — the fix changes no inventory state): a trunk drop that lands after its dig's
`settleWood` window and after the chop loop exits (e.g. during the feat-wait/craft pump)
enters the inventory uncounted — the player holds 4 wood, the craft consumes 3, and the
`join + chopped == left + 3` identity fails with `chopped=3 left=1` (the first §3.6.2
verification run, 2026-12-29). Boundary settling cannot close the class (a landing can occur
in any window).

Fix: **observed-gain accounting** in the driver — every positive main-list delta across a
`TOCLIENT_INVENTORY` update accumulates per item name (`m_item_gain_totals`); the server's
inventory updates are the authoritative item flow, so no pickup can escape the accounting.
The tier0 wood identity now reads the observed gain (`wood_gained`); the per-dig settle
windows stay for loop pacing and per-dig attribution. The counter is generic and inert for
the other scenarios (their accounting is unchanged). Two consecutive `tier0_survival` PASS
runs recorded (2026-12-29, `wood_gained=3 wood_left=0`). The stone identity does not show
the race in practice (shaft drops land at the feet); the counter is reusable for it if a
future run exposes it.

Also fixed in the same increment: `util/test_factuanti_e2e.sh` crashed on its documented
skip path (`FACTUANTI_SKIP_SURVIVAL=1` plus a failing run → `survival_log: unbound variable`
under `set -u`); the failure-report block now guards `${tier0_log:-}`/`${survival_log:-}`.

---

## 4. Priority 0 — Tier 0 playable test (execute in order)

### T0.0–T0.2 — Completed (2026-12-28)

T0.0 (guidance-FFI stabilization), T0.1 (P0 alignment + refusal feedback) and T0.2
(`SURVIVAL.md` Tier 0 honesty) are **done and verified**. Their detailed work specs and done
criteria are fulfilled, so they are kept as a record rather than pending instructions:

- **T0.0** — bounded thread-local FFI arenas (no per-call process-lifetime leak) + full
  `catch_unwind` fail-closed boundaries on the three guidance pods + `machine_owner`; exact-string,
  repeated-call/ownership and fail-closed tests. `spike`+`cycle` recorded PASS at current HEAD with
  clean feat chat (the NUL/panic fix is verified).
- **T0.1** — P0 order `wood → wooden pickaxe → stone → coal/M0`; recipe summaries sourced from the
  shipped craft table (double-suffix fixed); refusal feedback (Rust-owned once-per-session dedup +
  4 C++ presentation hooks), the bare-hand «Pickaxe required» line verified end-to-end in E2E. The
  locked-craft/placement exact-text driver assertion belongs to T0.3 (work item 2 below).
- **T0.2** — `SURVIVAL.md` Tier 0 first-run checklist (stops at M0, `FACTUANTI_SEED=777`),
  “after M0 — Tier 1” heading, `/give` honesty (`survival_automation` is a mechanics scenario),
  “proven” claims gated on current-HEAD evidence, guidance section renumbered §8.

Evidence: Rust 416 tests, 3 C++ targets, `cargo audit` clean. The pre-existing `f11`/`survival`
shutdown crash is bisect-proven unrelated to this work (→ S1, §3.5). **The remaining Tier 0
work is T0.3 + T0.4 below.**

### T0.3 — Completed (2026-12-29)

`tier0_survival` is implemented in `src/test/factuanti_e2e_driver.cpp`, wired into
`util/test_factuanti_e2e.sh` on a dedicated fresh v6 world (seed 777), and has a **recorded
PASS at the current HEAD** in `tests/factuanti_e2e_results.log` (2026-12-29) with `spike` and
`cycle` green in the same run. No `/give`, no creative, no direct FFI. The five work rows and
how they are proven:

1. **Join artifacts** — the guide form (`factuanti:guide`) and the guidance HUDs are asserted
   by exact text: the phase label, the four binding objectives (wood → wooden pickaxe → stone →
   coal/M0, with the craft-table recipe summary "3x wood at the craft grid (I)"), the
   `(none yet)` feats recap, the `Got it!` button, the held-item IMAGE HUD and the phase TEXT
   HUD `Phase 0 — Survival · 0/4 objectives` plus the four `· ` objective lines. The driver
   now parses HUDADD/HUDCHANGE text and formspecs by name to assert this.
2. **Bare-hand refusals** — the stone gate is proven at the surface when stone is in reach and
   otherwise at the first shaft stone node; the ore gate at the first coal node. Each refusal
   keeps the node and yields nothing, and the bounded `«Pickaxe required — bare hands cannot
   mine stone or ore.»` line is asserted to fire **exactly once** (full-string equality — the
   per-session dedup and the no-adjacent-memory-suffix property).
3. **Wood → pickaxe → stone** — three hand-chopped wood craft the wooden pickaxe through the
   engine craft grid (the result take is a MoveSomewhere — the §3.6 crash path); stone is then
   mined with it in the shaft (`First stone` feat asserted).
4. **Bounded descent + conservation** — depth floor -60, dig budget and a 20-minute wall-clock
   deadline; the mined raw coal grade joins the inventory; wood (`join+chopped == left+3`) and
   stone (`join+dug == left+grid+consumed`) identities hold.
5. **M0 once, ceiling 1, phase P1** — the milestone chat fires exactly once (full-string); the
   ceiling-0 lock probe (the tier-1 furnace craft refused with the exact `«Locked until M0
   (Coal Discovery) — the ceiling lifts with your first coal.»` line — the T0.1-assigned
   assertion) succeeds after M0 through the same craft grid (the ceiling lift observed through
    the real craft path; the read-only tech view was unreachable via stock chat at T0.3
    time — §3.6.2, now FIXED); the
   phase HUD switches to `Phase 1 — Coal & Tier-1 · 1/6 objectives`; the P0 feat lines
   (`First wood`, `Wooden pickaxe`, `First stone`, `First coal`) are each asserted exactly
   once. The scenario stops at M0 — no smelting or automation.

Evidence row (2026-12-29, recorded harness runs): `result=PASS scenario=tier0-survival
duration_ms≈50300 wood_chopped=3 wood_left=0 stone_dug=8-9 stone_left=0-1
coal_grade='factuanti:raw_coal_normal' coal_left=1 digs=17-18 depth=-6..-7
gates=stone+ore lock=refused->unlocked refusal=pickaxe:1x+locked:1x ceiling=1 phase=P1
furnace=1` (three consecutive recorded PASS rows; the seed-777 run is reproducible, the
deposit grade varies). The run also exposed and drove the §3.6.1 P0 crash fix (the craft take
crashed the server before the fix).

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
2. **H2 — F02 step-7 reconciliation then deletion.** Prove native-inventory → mirror
   reconciliation through the batch, then remove the legacy submit/mirror path and migrate its
   remaining test consumers.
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
   scheduled; until then, roadmap §3 is the status authority.

### P2-B — Approved long-term waves

- **World systems:** F15 → F20–F23 + F25 + F26 in dependency order. Real natural water liquids are
  landed; F20 oil-field biomes/finite oil and F26 hydro turbines are not. F26 produces EU only
  adjacent to natural water and refuses placement without it.
- **Factory depth:** F12–F14, F16, F17, F24; fluid-consuming F11 recipes follow F21. F17 production
  statistics/admin commands are distinct from the landed guidance-workstream HUDs.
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
| F02 | Formspec/command security | P0 | Steps 1–6 landed; legacy path remains | H2 |
| F03 | Sparse IDs and unified registry | P0 | Core and registry round-trip landed | Node-backed edge proofs in S2 |
| F04 | Stack/container/batch/generation integrity | P0 | Steps 1/3/4/9–13 landed; step 2 unblocked | H1 |
| F05 | Boiler dual registration and fueled generator | P0 | Rust and generator paths landed | Boiler real `MEET_ADDNODE` proof in S2 |
| F06 | Native crafting and survival acquisition | P0 | Full craft set and F10 gating landed | T0.4, then S0/S3/S4 |
| F07 | Deposit authority and digging | P0 | Manual-dig/drill batch codecs landed | E3 design decisions |
| F08 | Versioned persistence and journal | P0 | Core lifecycle landed | H3/H4/H5 |
| F09 | Stock-client E2E harness | P0 | Tier-1 matrix and Tier-2 driver landed; `tier0_survival` PASS recorded 2026-12-29 | T0.4, then H1 |
| F10 | Progression and enforced unlocks | P1 | Rule engine and enforcement landed | Human feedback in T0.1; crash matrix in H3 |
| F11 | Recipe capacity and production chains | P1 | Wave-1 format/core and partial real-bridge proof landed | S1; fluid execution with F21 |
| F12 | Inserters and underground belts/pipes | P1 | Not started | Factory-depth wave |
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
   `factuanti.db` + `factuanti_journal.log`; native inventories/counters remain native-wins for
   their data classes. Derived mirrors are rebuilt, never a second authority.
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
