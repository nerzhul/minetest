# Factuanti — Global Roadmap (single master plan)

**Status:** IN PROGRESS. **Consolidated:** 2026-12-24 audit.

This is the **single source of truth** for the Factuanti project: current status, approved scope,
priorities, binding contracts and acceptance gates. It consolidates the former overview, approved
roadmap, prioritized backlog and phase checklists into one prioritized roadmap. The detailed
implementation guides are **kept as references** (they own exact steps, ABI, data formats and tests);
this roadmap points to them and does not duplicate their depth.

---

## 0. Document map and how to use

| Document | Role | Status |
|---|---|---|
| **`factuanti-roadmap.md`** (this file) | Master roadmap: status, scope, priorities, contracts, acceptance gates | **LIVE — start here** |
| `factuanti-11a-implementation-foundation.md` | Detailed guide F01–F09: exact steps, ABI, transaction/storage contracts, tests, done criteria | Reference (kept) |
| `factuanti-11b-implementation-content.md` | Detailed guide F10–F19: progression, recipes, inserters, modules, stats, reactor, rocket | Reference (kept) |
| `factuanti-11c-implementation-world-systems.md` | Detailed guide F20–F25: oil, terrain, scanner, logistics network, weather | Reference (kept) |
| `factuanti-09-ffi-reference.md` | Current FFI/API surface (what exists now) | Reference (kept, living) |
| `factuanti-10-code-reference.md` | Current C++/engine integration points (what exists now) | Reference (kept, living) |
| `multi-dimensions.md` | Multi-dimension design — **OUT OF SCOPE** (needs protocol/client work) | Excluded, not ranked |

**How to use:** follow §4 (feature register) and §5 (prioritized backlog WPs) by priority. A WP is
**LAUNCHABLE NOW** when its entry is satisfied. Before implementing any feature, re-grep the actual
Rust/C++ source — the status here and the guides' "current evidence" blocks are snapshots, and the
tree moves fast. Never run two implementations or authorities beside each other.

---

## 1. Goal

Build `factuantiserver`, a fork of `luantiserver` adding a Factorio/Satisfactory-style factory
simulation written in **Rust**:

- **Stock Luanti client**: no client or protocol changes.
- **Native game logic**: nodes, items, recipes, machines, belts and networks defined and simulated
  in Rust, without Lua mods.
- **Reused C++ engine infrastructure**: protocol, map/DB, players, emerge/mapgen and serialization
  remain Luanti's.
- **Lua present but idle**: the VM remains in the build but loads no game mods.

Long-term progression: coal discovery → steam → electricity → renewables → nuclear → rocket launch
and victory.

### Target game vision

```text
Tier 0  — Survival: manual mining and basic crafting
Tier 1  — Coal and steam: drills, purification, pump, boiler, turbine
Tier 2  — Electrification: electric machines, solar, wind, batteries
Tier 3  — Advanced industry: electronics, oil, uranium and nuclear power
Tier 4  — Space: launch pad, rocket assembly, launch and victory
```

Resources: stone, coal, iron, copper, limestone, silica, silver, gold, uranium. Deposits have four
purity grades (25/50/75/100%); raw variants purify into concentrate + crushed gangue. Production
chains: raw→purifier→concentrate+gangue; coal+water→steam→EU; limestone→lime→cement→concrete;
silica→glass/silicon→wafers→circuits; uranium→U-235→nuclear fuel→EU+depleted; oil→refinery→rocket
fuel; rocket parts→multiblock→barrel fuel→launch→victory formspec.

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

**Scope exclusions (v1):** no circuit-signal network, blueprints, custom client entity, train, robot,
remote Moon, or true separate dimension.

---

## 3. Verified status (audit 2026-12-24)

### 3.1 Phase status

| Phase | Status | Notes |
|---|---|---|
| 0 — Fork and Rust build | **DONE** | Corrosion, `factory_bridge.cpp/h`, FFI round trip |
| 1 — Nodes from Rust | **DONE** | `node_registration.cpp`, `nodes.rs`, `types.rs` |
| 2 — Machine simulation | **DONE** | `sim/machine.rs`, `machine_inventory.cpp` |
| 3 — Belts | **DONE** | `sim/belt.rs` |
| 4 — Power grid | **DONE** | `sim/power.rs`: BFS, solver, load shedding, batteries |
| 4b — Fluids and heat | **DONE** | `sim/fluid.rs`: pipes, pumps, boilers, turbines |
| 5 — UI and interaction | **DONE** | `ui/formspec.rs`, `formspec_bridge.cpp` |
| 5b — Advanced logistics | **DONE** | `sim/logistics.rs`: sorters, mergers, splitters |
| 6 — Game content | **IN PROGRESS** | Native placement, unified registry, fueled generator, full craft set, F10 rule engine landed; enforcement + real-path proofs remain |
| 6b — Deposits and purification | **IN PROGRESS** | Ore rules, purity, raw drops, drills, purification, gangue, conservative digging landed; shared-counter/CAS + UI remain |
| 6c — Multiblocks and rocket | **TO DO** | Rocket items/recipes exist; no multiblock, reactor, launch pad, rocket state machine or victory |
| 7 — Hardening | **PARTIAL** | FFI `catch_unwind` + benchmarks + TickGuard + F08 foundation landed; release unwind, journal writer, scale, soak remain |
| Approved F01–F25 pack | **IN PROGRESS** | See §4 feature register; no feature has completed full real-adapter + stock-client acceptance |

### 3.2 Test evidence

- **Rust:** `cargo test --manifest-path factory_rust/Cargo.toml` → **193/193 passed**;
  `cargo build --all-targets` warning-free.
- **C++ `[factuanti]`:** **36 test cases** in `src/test/test_factuanti.cpp`, of which **3 have never
  been executed** (player crafts F06/6.5, command transport F02, manual digging F07/6b.2). No
  prebuilt binary exists. Last recorded run: **30 cases / 368 assertions passed**.
- **No stock-client scenario has ever run.** Neither suite proves the complete stock-client path or
  the remaining real packet-handler scenarios.

> The tree was actively edited during this audit (Rust count moved 96 → 178 → 193). Re-run both
> suites and refresh these numbers before starting any WP (backlog WP0).

### 3.3 Landed — do not redo

Four Factuanti commits plus uncommitted WIP on top. Landed and test-covered:

- **F01 core** native placement (`src/factuanti/placement.cpp`) **and** the F01 step-6 reginfo
  dispatch (`factory_node_registration_info` is the single `Server::onMapEditEvent` classification
  authority; C++ group/substring branches and the `find("miner")` pre-filter are gone).
- **F03 core** unified item registry (node-backed items from node defs, disjoint registration) +
  unknown-id `MAX_STACK_SIZE` fallback removed (6b.3): `stack_limit()` returns the registry ceiling
  or 0 (reject).
- **F05** fueled coal generator (fuel-driven dynamic power node; unfueled = zero EU, no milestone).
- **F06** full 24-craft player set via `CraftDefManager` (multi-input `CraftDefPod` ABI) —
  registered, **not** unlock-gated.
- **F04 step 1a** RAII `TickGuard` (resets `tick_in_progress` on worker panic).
- **F10** progression rule engine (`content/progression.rs`: ceiling table M0–M6, U1/U2/U3, inert
  M5/M6 sinks) + node `unlock_tier` mapping (23 placeable nodes) + read-only tech-tree view +
  `/factuanti_tech` via the F02 command transport — all staged `#[allow(dead_code)]`,
  **enforcement not done**.
- **F07 steps 1–3** deposit rules in Rust `content/ores.rs` (8 definitions, deterministic purity
  hash, raw-item mapping, conservative 1-unit manual-dig planner with full-inventory refusal), drill
  discovery by base resource id, clear-drill-on-exhaustion.
- **F08 foundation** (~2,900 lines, `sim/persistence.rs` + `sim/persistence/*`): bounded LE codecs,
  §4.2 record framing + chain, §4.3 snapshot payload + section directory, journal anchor, §4.6
  prepared/committed payloads, §4.4 canonical native-store images, §4.5 durable-hash manifest,
  machines/belts-logistics/power/fluid/progression section codecs, snapshot atomic replacement
  (temp → fsync → `.bak` rotation → rename → dir fsync, 32 MiB cap).

**Not landed (no end-to-end persistence):** no journal writer, no `factory_batch_*` FFI, no C++
`NativePersistenceAdapter`, no `recovery.rs`/`migrate.rs`, no compaction, no `FactorySim`
serialize/restore wiring. Nothing writes `<world>/factuanti_sim.dat`/`factuanti_journal.log` yet.

### 3.4 Current source layout

```text
src/factuanti/                       (thin engine adapters)
├── factory_bridge.cpp/h             ├── node_registration.cpp/h
├── ore_registration.cpp/h           ├── formspec_bridge.cpp/h
├── machine_inventory.cpp/h          ├── craft_registration.cpp/h
└── placement.cpp/h

factory_rust/src/
├── ffi.rs  nodes.rs  types.rs  command.rs  lib.rs
├── content/{node_defs,items,recipes,crafts,progression,ores,mod}.rs
├── sim/{mod,machine,recipe,belt,power,fluid,logistics,delta,tests}.rs
├── sim/persistence.rs + sim/persistence/{journal,manifest,native_store,
│        platform_fs,sections,snapshot,snapshot_payload}.rs
└── ui/{formspec,mod}.rs

games/factuanti/{game.conf (mg_name = flat), textures/}
```

There is currently **no** `sim/rocket.rs`, `sim/multiblock.rs`, `sim/weather.rs`, `sim/scanner.rs`,
oil module or `content/machines.rs`.

---

## 4. Feature register (F01–F25)

Priority: **P0** correctness/security/survival blocker; **P1** approved gameplay/content;
**P2** approved balance/presentation/operability. Status is as of the 2026-12-24 audit.

| ID | Feature | Pri | Deps | Guide | Status | WP |
|---|---|---|---|---|---|---|
| F01 | Native node placement and prediction | P0 | — | 11a | Core landed (WIP); real-path proof remains | WP3/6 |
| F02 | Formspec/command security and version hardening | P0 | F01 | 11a | Command transport landed; formspec hardening + veto remain | WP2 |
| F03 | Sparse item ID mapping and unified registry | P0 | — | 11a | Core landed (committed); real-path ID verification remains | WP6 |
| F04 | Stack, container, batch and tick-generation integrity | P0 | F03 | 11a | Step 1a landed; batch/CAS/panic containment remain | WP2 |
| F05 | Boiler dual registration and fueled generator | P0 | F01,F03 | 11a | Rust landed; real `MEET_ADDNODE` proof remains | WP6 |
| F06 | Native crafting and survival acquisition | P0 | F01,F03,F05 | 11a | Full craft set landed (not gated); real veto + `SURVIVAL.md` remain | WP5/6 |
| F07 | Deposit authority, manual digging, drill discovery | P0 | F03,F04 | 11a | Steps 1–3 landed; shared counter + `OreIdentity` + 2-miner test remain | WP4 |
| F08 | Versioned simulation persistence and batch journal | P0 | F03 | 11a | Foundation landed; writer/FFI/adapter/recovery/compaction/save-restore remain | WP1 |
| F09 | Stock-client end-to-end test harness | P0 | F01 | 11a | Not started; Tier-1 skeleton remains | WP3 |
| F10 | Shared progression, tech tree and enforced unlocks | P1 | F02,F06,F08 | 11b | Rule engine + view landed (staged); **enforcement remains** | WP5 |
| F11 | Recipe capacity and complete production chains | P1 | F03,F04,F06,F10 | 11b | Not started; wave-1 item recipes + `FluidRequirement` | WP5 |
| F12 | Inserters and underground belts/pipes | P1 | F01,F02,F04,F08 | 11b | Not started | WP8 |
| F13 | Machine modules and copy/paste settings | P1 | F01,F02,F10,F11,F12 | 11b | Not started | WP8 |
| F14 | Valves, power configuration and energy balance | P1/P2 | F02,F08,F10,F21,F25 | 11b | Not started | WP8 |
| F15 | Exploration mapgen, emerge tests and limestone strata | P1 | F03,F07 | 11b | Not started | WP7 |
| F16 | Depletion, machine states, art and bounded effects | P2 | F01,F07,F12 | 11b | Not started | WP8 |
| F17 | Production statistics, HUD alerts and admin commands | P2 | F02,F03,F08 | 11b | Not started | WP8 |
| F18 | Multiblock framework and nuclear reactor | P1 | F01,F04,F08,F10,F11,F12,F15 | 11b | Not started | WP9 |
| F19 | Rocket assembly, launch and victory | P1 | F08,F10,F11,F12,F16,F17,F18,F21 | 11b | Not started | WP9 |
| F20 | Oil-field biome and real liquid nodes | P1 | F01,F03,F15 | 11c | Not started | WP7 |
| F21 | Oil pumping, finite reservoirs, safe networks, refining | P1 | F02,F04,F07,F08,F11,F20 | 11c | Not started | WP7 |
| F22 | Gangue-based terrain engineering | P1 | F01,F03,F04,F06,F08,F11 | 11c | Not started | WP7 |
| F23 | Geological scanner | P1 | F01,F02,F07 | 11c | Not started | WP7 |
| F24 | Abstract logistic item network | P1 | F01,F02,F03,F04,F08,F12 | 11c | Not started | WP8 |
| F25 | Deterministic global server weather | P1/P2 | F02,F08 | 11c | Not started (wind still static `Generator` 40 EU/tick) | WP7 |

---

## 5. Prioritized backlog (launch-ready work packages)

Rank = order to attack. **LAUNCHABLE NOW** = entry satisfied by §3.3. Each WP lists remaining scope
only; the linked guide owns exact steps, tests and done criteria.

### WP0 — Stabilize the tree (prerequisite, small) — LAUNCHABLE NOW
Confirm the in-progress F08 section-codec edit is complete and the tree compiles; re-run
`cargo test` (expect ≥193) and `cargo build --all-targets` (zero warnings); build the C++ test target
and run `[factuanti]` for the first time (36 cases incl. the 3 unexecuted). Record actual numbers in
§3.2. Decide with the user whether to commit the WIP stack (commit needs explicit authorization per
`AGENTS.md` §5; the agent never pushes). **Entry:** none. **Exit:** both suites green, numbers current.

### WP1 — F08 persistence completion (P0, the big one) — LAUNCHABLE NOW
**Remaining:** statistics + `next_intent_id` section codecs; append-only `factuanti_journal.log`
writer (16 MiB cap); `factory_batch_prepare/commit/recover_locked` FFI; C++
`NativePersistenceAdapter` (`src/factuanti/persistence.cpp`); `sim/persistence/recovery.rs` +
`migrate.rs`; compaction/checkpoint (60 s and 8 MiB-journal triggers); per-database grouped durable
saves; end-to-end `FactorySim` serialize/restore wiring; crash-point, retention and I/O-budget tests.
**Entry:** WP0. Shares the drained-batch/lock substrate + `factory_batch_*` FFI with WP2 — land them
as one coordinated effort (§9: never two authorities). **Exit:** guide 11a F08 §9 done
criteria; restart restores consistent versioned state, no duplicate items/milestones; retention
≤ 80 MiB; crash tests pass. **Guide:** 11a F08; §6.2–6.3 below.

### WP2 — F04 batch/CAS/generation + F02 hardening (P0) — LAUNCHABLE NOW
**F04 remaining:** release `panic = "unwind"` (currently `abort` in `factory_rust/Cargo.toml`) +
rayon worker `catch_unwind` + RAII permit reset; drained-batch boundary (256-op / 8 MiB, hints
outside locks); atomic native CAS revalidation; generation-safe stale result+delta discard;
poisoned-lock / invalid-handle / deliberate-panic tests. **F02 remaining:** formspec submit
distance/privilege revalidation (verified absent in `handleCommand_InventoryFields`);
`formspec_version` clamped to the client-announced version; typed Rust pre-apply veto beside
`check_inv_access` **before** `a->apply(...)`; read-only session owner/kind/nonce tracking; hostile
tests. **Entry:** WP0; coordinate the shared `factory_batch_*` FFI with WP1. **Exit:** 11a F04 §9 +
F02 §9; locked/unvetted edits rejected server-side before mutation; release panic containment proven.

### WP3 — F09 Tier-1 e2e harness (P0, proves everything above) — LAUNCHABLE NOW (skeleton)
**Scope:** `src/test/test_factuanti_e2e.cpp` scenario matrix (F01–F08 rows) driving real packet
handlers/adapters in process under `ctest`, with fault injection after baseline, prepare, each DB
save, before/after commit, checkpoint/truncation and recovery. Tier 2 (`factuanti_e2e_driver` +
`util/test_factuanti_e2e.sh` + unmodified stock client) and Tier 3 (`SURVIVAL.md` human run) follow
once Tier 1 and the features exist. **Entry:** skeleton with WP0/WP2; F04/F08 rows need WP1/WP2.
**Exit:** 11a F09 §9 per tier; never count direct Rust tests as stock-client proof.

### WP4 — F07 full deposit authority (P0) — blocked by WP1+WP2
**Remaining:** remove the per-miner authoritative decrement (derived cache only); shared
`OreIdentity` resolver (base + visual-stage nodes); two-miners-on-one-deposit test; manual-dig /
drill / first-inspection interleaving; atomic first-use initialization inside the locked batch.
**Exit:** 07b §6b.1 criteria (now in §8.2); two miners cannot duplicate a deposit.

### WP5 — F10 enforcement + F11 wave-1 recipes (P1) — blocked by WP1+WP2
**F10 remaining:** server-side rejection of locked crafts/placements/recipes **before** mutation;
unlock-filtered recipe list (same server-side rule, not just hidden UI); progression persisted via
F08 section 5; gating test strategy. **F11 wave-1:** vector recipe representation (remove the
transitional 4-in/4-out FFI boundary when its consumer is gone); `FluidRequirement` data format;
concrete (stone/gangue aggregate + fluid), steel (iron + coal), solar-panel (glass/silver/copper).
**Exit:** locked content rejected server-side; wave-1 chains match documented ingredients.

### WP6 — Survival vertical-slice acceptance (P1, the playable milestone) — blocked by WP4+WP5
**Scope:** real-path proofs — boiler through `MEET_ADDNODE` (exactly one machine + one fluid node,
idempotent metadata, in-game coal consumption); real craft-action veto; every node-backed ID
round-trip through the real server adapter; drill targeting / formspec sync / `applyCycleComplete`
with raw ore + gangue; `SURVIVAL.md`; F09 Tier-2/Tier-3. A stock-client player reaches steam EU
without `/give`, creative or direct FFI. **Exit:** §8.2 survival criteria.

### WP7 — Wave 2 world systems (P1) — blocked by WP6
**Scope (dependency order):** F15 (exploration mapgen, limestone strata, real emerge tests) → F20
(oil-field biome + liquid nodes) → F21 (source-aware pumping, finite reservoirs, type-safe fluid API,
refining) → F22 (gangue terrain) → F23 (bounded read-only geological scanner) → F25 (deterministic
global weather; wind becomes `PowerNodeType::Wind = 5`). **Exit:** §8.2 wave-2 criteria; 11c per-feature done.

### WP8 — Wave 3 factory depth + operability (P1) — blocked by WP7
**Scope:** F12 (inserters + underground, shared `TransferIntent` path) → F13 (modules + copy/paste)
→ F14 (valves, power config, energy balance) → F16 (depletion visuals, machine states, purity UI,
gangue/uranium art) → F17 (production statistics, HUD alerts, `/factuanti_stats`/`give`/`teleport`)
→ F24 (abstract world-shared logistic item network). Finish remaining F11 fluid chains. **Exit:**
§8.2 wave-3 criteria; 11b F12–F17 + 11c F24 done.

### WP9 — Wave 4 nuclear + rocket endgame (P1) — blocked by WP8
**Scope:** F18 (multiblock framework + functional reactor: consume `nuclear_fuel`, produce EU, return
`depleted_uranium`, invalid-structure shutdown) → F19 (rocket assembly state machine, launch pad,
countdown, victory formspec with real F17 statistics; Moon milestone once). This is the whole of
phase 6c. **Exit:** §8.2 wave-4 criteria; 11b F18/F19 done.

### WP10 — Wave 5 hardening, scale and soak (P0 acceptance) — blocked by WP9
**Scope:** verify release FFI + worker panic containment; reproducible scale benchmarks (50K
machines / 20K belts / 5K power / 2K fluid / 20 TPS / Rust tick < 20 ms / C++ delta < 10 ms /
durable batch p95 < 10 ms / snapshot ≤ 32 MiB / journal ≤ 16 MiB / Rust memory < 500 MB); optimize
only where measured; 72-hour soak (TPS ≥ 18, bounded memory/deltas, no corruption, restored state
matches, stock clients play throughout). **Exit:** §8.2 wave-5 + final pack acceptance.

### Dependency graph

```text
WP0 (stabilize)
  ├─► WP1 (F08 persistence)  ─┐
  ├─► WP2 (F04 batch/CAS + F02 veto) ─┤  (WP1+WP2 share the drained-batch / factory_batch_* substrate)
  └─► WP3 (F09 Tier-1 skeleton) ──────┘
                 │
        WP1+WP2 ─┴─► WP4 (F07 full deposits)
                 ├─► WP5 (F10 enforcement + F11 wave-1)
                 └───────────────┴─► WP6 (survival vertical slice)
                                            │
                              WP6 ─► WP7 (wave 2: F15,F20–F23,F25)
                              WP7 ─► WP8 (wave 3: F12–F14,F16,F17,F24)
                              WP8 ─► WP9 (wave 4: F18,F19 = phase 6c)
                              WP9 ─► WP10 (wave 5: scale + soak + release)
```

**LAUNCHABLE NOW:** WP0, WP1, WP2, WP3-skeleton. **Recommended first large dev task:** WP0 →
WP1+WP2 (coordinated) → WP3 skeleton, i.e. the Wave 0/1 correctness-and-persistence foundation.

---

## 6. Binding contracts (condensed — full specs in the guides)

These are normative. The exact ABI, byte layouts, numbered steps and tests live in the guides; this
section is the authoritative summary a roadmap reader must not violate.

### 6.1 Rust-first architecture and layer ownership

| Layer | Owns | Must not do |
|---|---|---|
| Stock C++ engine | Map/block storage, native inventories and metadata, authentication, distance/privilege/protection checks, mapgen execution, client packets and engine save files | Contain **any** Factuanti game rule or a second authoritative simulation |
| Rust `factory_core` | Item/node/recipe registries, simulation, deposits and purity, machines, belts, power, fluids, logistics, progression, scanner queries, terrain rules, weather, multiblocks, reactor, rocket, statistics and the Factuanti save format | Bypass engine security or claim a native mutation succeeded without the adapter's actual result |
| Thin C++ Factuanti adapter | Register Rust content, forward typed player/map events, provide atomic native snapshots and compare-and-swap operations, apply approved changes, emit stock packets from Rust view models | Make independent gameplay decisions or retain a parallel authoritative simulation |

When a Rust replacement lands, **remove** the superseded C++ hook, classification table, mirror and
FFI, and update all call sites and tests in the same change. Add a world migration only when saved
IDs or save layouts change. Do not leave dead paths alive for internal "compatibility".

**Player-edit veto:** for every client-originated edit to a Factuanti `nodemeta` inventory,
`Server::handleCommand_InventoryAction` must call a typed Rust allow/deny query beside
`check_inv_access` and **before** `a->apply(...)`. The engine checks distance/privileges/protection;
Rust checks item/list/unlock/metadata rules. Denial applies nothing and triggers normal client
prediction repair. "Native-wins" applies only to edits that passed this veto and to native storage
during ordinary recovery — never to an illegal client edit applied and later reverted.

**Transactions/batches/generations:** Rust prepares commands; the adapter atomically revalidates
expected native revisions, inputs, fluids and complete output capacity using compare-and-swap, then
returns the actual result; Rust commits only that result. Acquire `EnvAutoLock` before the Rust
simulation lock and keep one transaction scope across the native batch, actual result reporting and
mirror synchronization. One adapter transaction per drained batch (not per machine). Expected
`NoInput`/`OutputFull`/`NoFluid` outcomes are part of the computed poststate; a mismatch before
`prepared` rejects the whole batch with no mutation; a mismatch after `prepared` stops mutation,
leaves the record `prepared` and enters read-only mode. Rust owns generation numbers; stale worker
results and deltas are discarded together. Engine-internal mapgen/liquid/falling-node/LBM mutations
may bypass hooks — CAS revalidation and block-load reconciliation are their safety net.

### 6.2 Storage homes (single home per data class)

| Data class | Storage-of-record | Rust role |
|---|---|---|
| Map nodes, terrain, engine liquids | Engine map save | Rust supplies definitions/view models; engine-internal changes handled by CAS + block-load reconciliation |
| Player inventories | Engine player save | Pre-apply Rust veto; accepted edits are native-wins inputs |
| Machine/chest native inventories | Engine map/metadata save | Rust owns transfer/production rules + derived mirrors, not a second inventory authority; native values win ordinary recovery |
| Finite ore/oil remaining counters in node metadata | Engine map/metadata save | Rust owns extraction/purity rules + derived caches only; native metadata wins; no second authoritative counter in the Rust snapshot/journal |
| Chest configuration in nodemeta | Engine map/metadata save | Rust rebuilds its mirror from native config |
| Machine progress, belts, in-transit sorter/merger/splitter buffers, power/fluid sim, progression, statistics, weather override, reactor/rocket state, `next_intent_id` | Rust `<world>/factuanti_sim.dat` + `<world>/factuanti_journal.log` | Rust restores from the latest valid committed snapshot + committed journal deltas |
| Derived connectivity, network IDs, mirror caches, adapter high-water marks | No independent home | Rebuild after load; never authoritative |

Native-wins applies to **all** native-stored inventories and finite counters during ordinary
recovery. An ambiguous native/Rust mismatch is never guessed: it follows the journal recovery or
enters read-only quarantine.

### 6.3 Write-ahead batch journal and recovery (full spec: 11a F08 §4–6)

Physical save: `<world>/factuanti_sim.dat` (current snapshot + at most one backup, each hard-capped
**32 MiB**) and `<world>/factuanti_journal.log` (append-only, hard-capped **16 MiB**). Each prepared
record + its commit marker ≤ **8 MiB**. Steady-state Factuanti persistence ≤ **80 MiB** excluding
native engine saves. Checkpoint when total journal bytes reach 8 MiB or at the 60-second close,
synchronously between one commit and the next prepare. Every journal entry stores canonical
preimage/postimage SHA-256 hashes, a monotonic `batch_id`, the generation, a complete Rust poststate
delta and `next_intent_id`. Record framing: 128-byte header + payload + 32-byte trailer, with a
`previous_record_sha256` tamper/evidence chain.

Batch algorithm: (1) establish a durable baseline under lock, skip the flush only when the live
canonical hash equals the recorded durable hash; (2) dry-run + durably write `prepared` with
canonical pre/postimage hashes; (3) apply validated field-scoped postimages and durably save every
affected store in one grouped transaction **per database** (map blocks separate from player stores);
(4) `factory_batch_commit_locked` atomically persists the `committed` record, then applies the
prepared Rust delta, synchronizes mirrors from verified native readback, closes the generation once,
and returns actual results for stock-packet publication. At most one unresolved `prepared` record.

Recovery: start read-only, load durable native stores + newest valid snapshot + committed journal
deltas. Native stores win their data classes; Rust save wins Rust-only classes; rebuild derived
state. A `prepared` record with no valid committed record for the same `batch_id` is rolled forward
idempotently only when each durable store matches its recorded preimage or postimage (mixed stores
completed individually); any store matching neither or unreadable **quarantines the whole world
read-only** — never overwrite, clamp or guess. A valid committed record never rolls newer native
state back. A backup is used only when its recorded native baseline still matches durable native
stores and no newer valid committed delta exists. Save corruption: try primary, then valid backup,
else quarantine. Only a legitimate new world with neither primary nor backup starts fresh.

### 6.4 Canonical transfer / intent contract (full spec: 11b F12/F24, 11c F24)

One logical transfer model shared by F12 (inserters/underground) and F24 (abstract logistics).
Intent fields: `intent_id: u64`, six `i16` position coordinates, `item_id: u16`, `count: u16`,
`from_list`/`to_list: u8`, `from_slot`/`to_slot: i16` (slot `-1` = first fitting slot; nonnegative =
exact; out-of-range invalid). Result repeats `intent_id` with `status` + actual `moved` count.
Statuses: `0` applied, `1` source changed, `2` destination limited/full, `3` metadata skip, `4`
invalid, `5` stale generation, `6` duplicate/replayed intent. Partial moves leave the leftover at
source. Rust allocates monotonic `u64` IDs from a session **allocation high-water** under the Rust
lock; the durable `next_intent_id` is the **completed/replay high-water**, written in every committed
batch and never decreasing. Clients never submit an intent, ID, source, destination, slot or count
directly. In-flight messages and high-water caches are session-scoped, rebuilt after restart, never
auto-replayed.

### 6.5 Command ownership and privilege contract

F02 provides only the thin engine command/auth/packet adapter; each feature owns its Rust command
handler (no F10/F17 ownership cycle). The engine adapter checks `Server::checkPriv()` and emits
stock packets; Rust owns parsing, cooldowns, diagnostics and view models.

| Command | Owner | Required access | Behavior |
|---|---|---|---|
| `/factuanti_tech` | F10 | Every player | Read-only world/team milestone and unlock formspec |
| `/factuanti_scan` | F23 | Every player possessing `factuanti:geological_scanner` in the main inventory | Bounded read-only scan, shares the item cooldown |
| `/factuanti_stats` | F17 | `factuanti_admin` | Bounded production and network statistics; no mutation |
| `/factuanti_logistics` | F24 | `factuanti_admin` | Read-only logistic diagnostics; never accepts arbitrary transfers |
| `/factuanti_weather auto` | F25 | `factuanti_admin` | Cancel the override and resume deterministic weather |
| `/factuanti_weather <state> [duration_s]` | F25 | `factuanti_admin` | Set Clear/Overcast/Rain/Storm; default 300 s, allowed 1–3600 s, mandatory persisted expiry |
| `/factuanti_give` | F17 | `factuanti_admin` | Administrative item grant with explicit full-inventory leftover handling |
| `/factuanti_teleport` | F17 | `factuanti_admin` | Administrative teleport through existing player-position synchronization |

`factuanti_admin` is provisioned by the operator in the existing auth backend (`auth.txt` or SQLite).
Do not depend on stock Lua `/grant` while game Lua is idle; do not add a Lua shim or second auth
database. `/factuanti_tech` is the only command landed so far (F02 transport).

### 6.6 Fixed gameplay and safety decisions

| Area | Decision |
|---|---|
| Progression | Unlocks and milestones are shared by the world/team in v1 and enforced server-side in Rust |
| Recipes | Internal Rust recipes use vectors. Wave 1 fixes the `FluidRequirement` data format. A 4×4 FFI payload is only transitional while an adapter requires it; F21 owns the type-safe fluid-network API in wave 2 |
| Deposits | One native-metadata storage-of-record counter per deposit, Rust-owned extraction rules and derived caches only. Manual digging extracts 1 unit, preserves the node until zero and refuses before mutation when the full yield does not fit |
| Deposit initialization | Absent required ore/oil fields remain explicitly `Uninitialized`; initialized zero is valid exhaustion; partial/contradictory present fields are corrupt. Read-only scanners/mirror rebuilds never create metadata. For ores, the first approved F16 inspection or drill/manual extraction initializes purity/max/remaining deterministically inside the locked F08 batch; inspection does not decrement, extraction initializes + decrements atomically. For oil, v1 has no inspection initializer; the first approved F21 pump extraction initializes + decrements in one atomic postimage. Concurrent first users revalidate the native hash so exactly one initialization succeeds |
| Depletion | Full above 66%, medium above 33% through 66%, low above 0% through 33%, stone at zero. One Rust `OreIdentity` maps base and stage nodes |
| Fluids | Water, crude oil, steam and fuel never mix in one connected component. Fluid requirements are revalidated atomically at commit |
| Logistics | F24 is one world-shared abstract network of `nodemeta` chests. F12 separately retains the existing physical sorter/merger/splitter buffers as Rust-owned in-transit state (config stays native). No robots, owner-less detached inventories or circuit-signal network |
| Weather | One global state derived in O(1) from `hash(world_seed, epoch)`, `epoch = game_time / WEATHER_EPOCH_S`, `game_time` engine-persisted. `WeatherState`: Clear = 0, Overcast = 1, Rain = 2, Storm = 3. Wind adds logical `PowerNodeType` 5. No per-node `weather_factor` |
| Terrain | Gangue is a construction/terrain resource. Landfill is all-or-nothing with precomputed targets/supply and pre-mutation refusal. Post-prepare failure follows §6.3 roll-forward/quarantine, never an ad-hoc rollback |
| Reactor | Invalid structure means immediate shutdown and zero EU. Temperature is status/warning only in v1 |
| Rocket | `rocket_fuel_barrel` items, server-authoritative assembly/countdown, bounded stock feedback and a victory formspec. No remote Moon or custom entity in v1 |
| Release panics | Use `panic = "unwind"` in release and catch at every `extern "C"` boundary. Wrap the rayon worker body in `catch_unwind` plus an RAII guard that always resets `tick_in_progress` and permits. Poisoned locks/invalid handles return explicit errors; deliberate FFI and worker panics are tested |
| Mapgen | Rust supplies definitions; C++ only registers them with the stock `OreManager`/`BiomeManager`/obj-def APIs. Keep `flat` for deterministic tests and require real emerge tests |

### 6.7 Transitional internal ABI assignments

Current numeric FFI assignments are transitional aids, not external compatibility requirements. If a
Rust replacement removes the C++ consumer, remove the obsolete POD, mirror, assertion and FFI and
update `factuanti-09-ffi-reference.md`. Reserved values: `DeltaType::MinerExtractRequest` = 10,
`DeltaType::TransferIntent` = 11, next unassigned delta type = 12, `MachineType::Inserter` = 10,
`MachineType::Reactor` = 11, `FluidNodeType::Valve` = 6, `FluidNodeType::FuelFiller` = 7,
`PowerNodeType::Wind` = 5. The live FFI surface is in `factuanti-09-ffi-reference.md`.

---

## 7. Delivery waves

Waves describe ordering, not permission to defer tests, migration or persistence. F09 expands
continuously and every stateful feature includes save/restore work in its own done criteria.

- **Wave 0 — Correctness and interaction foundation** (WP0–WP3): F01–F05 + F07, designing F08,
  first F09 scenarios. Correct prediction/exactly-once hooks; high item IDs round-trip; full outputs
  cannot destroy inputs; stale results/deltas cannot apply after a native mutation; boiler works
  through its real path; two miners cannot duplicate a deposit; hostile formspec/inventory edits
  rejected; measure batch latency at representative scale now.
- **Wave 1 — Playable survival and persistence** (WP4–WP6): F06, F08, F09, F10, then F11 item
  recipes + `FluidRequirement`. A new player reaches steam EU without `/give`/creative/direct FFI;
  locked crafts/placements/recipes rejected server-side; restart during production restores
  consistent state; journal prepare/apply/commit crash tests pass; stock-client harness covers
  mining, crafting, placement, belts, purification, boiler, turbine, inventories, restart.
- **Wave 2 — Exploration and world systems** (WP7): F15, then F20–F23 + F25 in dependency order.
  F21 consumes F11 `FluidRequirement`; F23/F25 use F02's command adapter; F24 waits for F12 (wave 3).
  Real chunks generate resources deterministically; limestone strata + regeneration tested; oil
  biomes generate finite oil lakes while ordinary biomes retain water; multiple pumps cannot duplicate
  oil; refinery has a legitimate oil input; gangue has a construction role; scanner bounded/read-only;
  weather changes wind/solar deterministically and survives restart.
- **Wave 3 — Factory depth and operability** (WP8): F12–F14, F16, F17, F24, then finish remaining F11
  chains. F24 follows F12's shared transfer path; F14 follows F21/F25; fluid-consuming F11 recipes
  follow F21; F17 is complete before F19. Inserters/underground conserve items/fluids; modules and
  copied settings cannot bypass progression; valves/power controls validated server-side and persist;
  logistic transfers conserve items and reject stale/replayed intent IDs; stats/HUD/admin commands
  have bounded lifetimes and privilege checks.
- **Wave 4 — Nuclear and space endgame** (WP9): F18 and F19 after survival, persistence, production
  and oil paths are playable. Multiblocks activate/deactivate/revalidate after reload; reactor
  consumes fuel, produces EU, returns depleted uranium; rocket parts/fuel accepted only in order and
  persist across restart; launch feedback uses existing packets; victory displays real statistics;
  Nuclear and Moon milestones fire only from functional in-game events.
- **Wave 5 — Hardening and scale acceptance** (WP10): verify release FFI/worker panic containment, run
  reproducible scale benchmarks, optimize only where measurements justify it, perform the 72-hour soak.
  Do not claim the 50K/20K targets from micro-benchmarks alone.

---

## 8. Acceptance gates

### 8.1 Per-feature done criteria

Every feature's exact done criteria live in its guide section (11a F01–F09, 11b F10–F19, 11c F20–F25).
A feature is **done** only when its guide done criteria are satisfied **and** linked to executed test
evidence — real adapter/stock-client path, not direct Rust calls alone. Update the guide, this
roadmap's §3/§4 status and §5 WP together; remove implemented or stale material rather than leaving
competing plans.

### 8.2 Phase and pack acceptance (consolidated checklists)

**Phase 6 — content (survival vertical slice):**
- [ ] Every unified node-backed ID and the drill/formspec/cycle-commit paths use the same mapping
      through the real server adapter.
- [ ] The real placement hook registers the boiler exactly once and coal is consumed in game.
- [ ] A stock-client survival player can mine, craft, place a drill and purifier, fuel a boiler and
      power a machine without admin items.
- [ ] Every required machine has a survival acquisition path.
- [ ] Locked crafts, placements and recipes are rejected server-side, not merely hidden.
- [ ] Concrete works with the documented aggregate and fluid rules.
- [ ] Oil and nuclear milestones reference only content that exists and is obtainable.
- [ ] Rust tests and C++ integration tests covering these paths pass.

**Phase 6b — deposits and purification:**
- [ ] Two miners cannot duplicate a shared deposit, and all miners stop when it is exhausted.
- [ ] Full and nearly full output stacks never destroy input or truncate output through the real
      bridge/stock-client path; F08 batch-lock revalidation of the reservation.
- [ ] A drill-only player can see its purity and remaining amount (F16 UI).
- [ ] Depletion visuals and the final stone transition work with a stock client (F16).
- [ ] Gangue and uranium presentation match the documented art direction (F16).
- [ ] A real emerge test verifies ore placement, depths and deterministic purity (F15).
- [ ] Limestone strata and documented existing-world regeneration behavior are tested (F15).
- [ ] Scanner results are bounded and read-only; gangue terrain engineering conserves items (F23/F22).

**Phase 6c — multiblocks and rocket:**
- [ ] Reactor and launch-pad patterns activate, deactivate and reload correctly.
- [ ] The reactor consumes fuel, produces EU and returns depleted uranium.
- [ ] Rocket parts and fuel are accepted only in the intended order and persist across restart.
- [ ] The launch-pad formspec shows accurate assembly and fuel state.
- [ ] Countdown messages, particles and sounds use existing stock packets.
- [ ] The victory formspec shows real server-side statistics.
- [ ] Nuclear and Moon milestones fire only from their functional in-game events.
- [ ] A stock-client player can complete the documented path from coal discovery to the v1
      launch/victory ending without admin items.

**Phase 7 — hardening:**
- [ ] All required simulation state survives restart and chunk reload.
- [ ] The release panic strategy is explicit, documented and tested.
- [ ] Formspec submissions revalidate distance/privileges and reject the hostile test cases.
- [ ] The scale targets are measured with reproducible benchmarks.
- [ ] Stats are available through FFI, logs and privilege-checked `/factuanti_stats`.
- [ ] The 72-hour soak test passes without corruption, crash or unbounded resource growth.

**Phase 7 edge-case acceptance (consolidated from the former hardening phase):**

| Case | Required behavior |
|---|---|
| Crash during a tick or save | Restart restores a consistent, versioned state |
| Disconnect with a formspec open | No crash, stale refresh or leaked tracking entry |
| Chunk unload with active machines | State is saved before unload and restored on load |
| Belt loop | Detection without unbounded queue growth or server freeze |
| 100K+ power nodes (beyond-target stress) | Placement/removal stays bounded and does not freeze the server; report separately from the 5K target |
| Multiple miners on one deposit | Shared remaining amount cannot be duplicated |
| Save-format migration | Old worlds load through a tested migration; unsupported/corrupt state follows backup/quarantine recovery, never silent defaults or clamping |

Observability (F17, full spec in guide 11b): a `FactoryStats` snapshot + `factory_get_stats` FFI
covering machine/belt/logistics/power/fluid node counts, delta queue depth, emitted/applied/dropped
deltas, tick duration, async backlog, stale results and persistence size/last-save duration;
read-only `/factuanti_stats` behind `factuanti_admin` and periodic bounded log summaries. No client
modification or second authorization database.

**Final approved-pack acceptance (F01–F25):**
- [ ] Every F01–F25 guide has its done criteria satisfied and linked to executed test evidence.
- [ ] A stock-client player can progress from coal discovery to the rocket/victory ending without
      admin items.
- [ ] No miner, pump, inserter, underground endpoint or logistic transfer duplicates or destroys
      items under the documented edge cases, including journal crash recovery.
- [ ] All simulation and newly added world-system state survives restart and chunk reload.
- [ ] Oil and ordinary water lakes generate deterministically and remain distinct in pipes.
- [ ] Scanner, terrain engineering, logistics and weather match their approved behavior.
- [ ] Locked content and unvetted inventory edits are rejected by the server before mutation.
- [ ] Replaced C++ game-logic paths are removed, with no duplicate registration or authority.
- [ ] Rust tests, C++ adapter integration tests and stock-client acceptance scenarios pass.
- [ ] Scale and soak results are reported separately and honestly; no unexecuted target is marked
      as verified.

---

## 9. Rules for the implementing LLM

1. Read the root `AGENTS.md`, this roadmap, the relevant feature section in the guides and every
   source file before editing.
2. Implement exactly one feature ID (or one coordinated WP) at a time. Do not rewrite adjacent
   subsystems opportunistically. Never run two implementations or authorities beside each other.
3. Keep repository code, tests, comments and documentation in **English** (`AGENTS.md` §1).
4. Put Factuanti game rules in Rust. Keep C++ limited to engine security/storage/packet adapters.
5. When replacing a C++ path, remove its obsolete hooks, mirrors and FFI in the same change; update
   internal references without changing the external protocol.
6. Add Rust tests for rules and C++ integration tests for real engine adapters. Add a stock-client
   scenario whenever player interaction, mapgen, inventories or presentation changes.
7. Include persistence, journal crash-point, migration and corrupted-save tests for every stateful
   feature.
8. Bound scan results, batch sizes, journal bytes, HUD elements, particles, sounds and map-update
   bursts. Measure batch latency early and often.
9. Do not mark a feature done from direct Rust calls alone when the real engine path differs.
10. Update this roadmap, the feature guide and the relevant done criteria together; remove
    implemented or stale material rather than leaving competing plans.
11. **Do not commit, push, tag or perform other Git mutations without separate explicit permission.**
    The agent never pushes. Preserve the existing Git identity; add the model as a `Co-authored-by:`
    trailer when committing.

### Known deviations and integration risks (current reality)

| Area | Current reality |
|---|---|
| Node classification | Rust exact-name `NodeRegistry` covers all 37 current nodes; consumed by the native placement fallback, `machineTypeFromNodeName` and the `Server::onMapEditEvent` reginfo dispatch. The typed dispatch has landed but the map-event path has no direct unit test — acceptance needs the F09 stock-client harness |
| Formspec submission | The last shown form name is checked, but distance/privileges are not revalidated and no `formspec_version` tag is emitted. F02 owns the hardening |
| Item IDs | Unified Rust registry derives node-backed items; additive sparse ID-space mapping retained; unknown-id fallback removed. Remaining: every-entry/real-server-path verification and the F04 batch/CAS work |
| Crafting and tiers | Full craft set registered but **not** unlock-gated. F10 rule engine + `unlock_tier` landed Rust-internally (staged `#[allow(dead_code)]`); enforcement needs F02/F06/F08 wiring + a gating test strategy |
| Recipes | Cycle FFI is a transitional 4-input/4-output payload. Fluid inputs are not consumed; several recipes remain simplified; stone-aggregate concrete is absent; oil/nuclear chains lack sources or consumers (F11/F18/F20/F21) |
| Mapgen | `flat` calls `placeAllOres` when `MG_ORES` is enabled, but no end-to-end generation test exists. Limestone uses scatter, not horizontal strata (F15) |
| Deposits | Rules live in Rust `content/ores.rs`; C++ `ore_registration.cpp` is a thin adapter. Metadata is initialized lazily and each miner keeps its own remaining mirror, so the shared-counter/CAS model (F04/F07 full target) remains |
| UI and art | Purity is not displayed; intermediate depletion textures and uranium glow are absent (F16). `factuanti_item_gangue.png` is committed and needs engine/stock-client validation |
| Inventory capacity | Registry-based `stack_limit()` and count-aware reservation committed with direct Rust tests; full-output edges still lack real C++ bridge/stock-client integration and F08 commit-time revalidation |
| Renewable energy | Solar uses the day/night cycle and batteries store EU. Wind is fixed at 40 EU/tick; weather/altitude absent (F25). The 100 EU/tick battery cap is per network, not per battery |
| Persistence and panics | Native inventories and ore metadata persist, but Rust progress, belts and networks are not restored yet (F08 foundation landed, no end-to-end save/restore). Release still uses `panic = "abort"`; worker `catch_unwind`/release-unwind remains (F04/Phase 7) |

---

## 10. References

- Detailed guides: `factuanti-11a-implementation-foundation.md` (F01–F09),
  `factuanti-11b-implementation-content.md` (F10–F19),
  `factuanti-11c-implementation-world-systems.md` (F20–F25).
- Current-state references: `factuanti-09-ffi-reference.md` (FFI/API),
  `factuanti-10-code-reference.md` (engine integration points).
- Out of scope: `multi-dimensions.md` (requires protocol/client work; violates §2).
- Project rules: root `AGENTS.md`.