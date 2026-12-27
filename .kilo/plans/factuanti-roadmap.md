# Factuanti — Global Roadmap (single master plan)

**Status:** IN PROGRESS. **Consolidated:** 2026-12-27 cleanup — obsolete plans deleted
(`multi-dimensions.md`, `factuanti-wp2-f04-f02-hardening.md`, `factuanti-forest-wood-tools.md`,
`factuanti-water-flow.md`); landed increments pruned from active plans (record in §3.3).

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
| `factuanti-11b-implementation-content.md` | Detailed guide F10–F19: progression, recipes, inserters, modules, stats, reactor, rocket (+ F27 fusion / F28 radiation sections pending) | Reference (kept) |
| `factuanti-11c-implementation-world-systems.md` | Detailed guide F20–F26: oil, terrain, scanner, logistics network, weather, hydro (F26 section pending) | Reference (kept) |
| `factuanti-09-ffi-reference.md` | Current FFI/API surface (what exists now) | Reference (kept, living) |
| `factuanti-10-code-reference.md` | Current C++/engine integration points (what exists now) | Reference (kept, living) |
| `factuanti-early-gameplay-v6.md` | Early-game survival slice — increment 4 (Tier-3 human run) remaining | Active |
| `factuanti-steam-slice-wp5-wp6.md` | Steam-EU vertical slice — increments 2–5 remaining | Active |
| `factuanti-wp3-t2-f08-hardening-proofs.md` | WP3-T2 remaining scope (F04 step 2, F08 crash points, legacy importer, I/O targets) | Active |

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

Long-term progression: coal discovery → steam → electricity → renewables → nuclear → fusion → rocket
launch and victory. Fusion is mandatory: it produces the rocket engine and has its own milestone (F27 gates F19).

### Target game vision

```text
Tier 0  — Survival: manual mining and basic crafting
Tier 1  — Coal and steam: drills, purification, pump, boiler, turbine
Tier 2  — Electrification: electric machines, solar, wind, hydro, batteries
Tier 3  — Advanced industry: electronics, oil, uranium and nuclear power
Tier 4  — Fusion and space: plasma fusion (mandatory, builds the rocket engine), launch pad, rocket assembly, launch and victory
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
| 6 — Game content | **IN PROGRESS** | Native placement, unified registry, fueled generator, full craft set, F10 rule engine **and server-side enforcement** landed (commit `3054eed51`, `f10_gates` e2e); F11 wave-1 format landed (vector recipes + fail-closed loading + capacity/conservation + cycle-commit contract, uncommitted); WP6 real-path proofs + stock-client chain remain |
| 6b — Deposits and purification | **IN PROGRESS** | Ore rules, purity, raw drops, purification, gangue, conservative digging, the fail-closed `OreIdentity` resolver, the native deposit state/depletion classifier, native-wins drill extraction through the drained batch (hint-only worker, dual-authority eager path removed, DiscoverOre re-wired onto the batch commit), atomic first-use init and the locked manual-dig codec (full-inventory preflight, the player-store batch path, exhaustion miner-clear) landed; the two-miner test (blocked — deposit-model decision), node→stone/clear-all (deferred), F16 stages and the UI remain |
| 6c — Multiblocks and rocket | **TO DO** | Rocket items/recipes exist; no multiblock, reactor, launch pad, rocket state machine or victory |
| 7 — Hardening | **PARTIAL** | FFI `catch_unwind` + benchmarks + TickGuard landed; F08 lifecycle, release unwind, journal writer, `SimWriteTransaction` guard, commit-time CAS and the drained-batch live path landed (WP1/WP2); scale, soak and the crash-point suite remain |
| Approved F01–F28 pack | **IN PROGRESS** | See §4 feature register; the factory-slice production loop (F05 generator fuel-burn → F04 furnace smelt → ingot, conservation) completed stock-client (Tier-2) acceptance via the `cycle` scenario (2026-12-26); other features' full acceptance (real-adapter proofs, Tier-3 human run) remains |

### 3.2 Test evidence

- **Rust:** `cargo test --manifest-path factory_rust/Cargo.toml` → **338/338 passed** (2026-12-25,
  post WP2 landing: F04 transfer batch (`OP_KIND_TRANSFER` + `TransferIntent` +
  `factory_transfer_result_locked`), generic chest metadata, F02 accepted-submit batch
  (`OP_KIND_FORMSPEC_SUBMIT`), read-only session forms, command-transport priv query, per-machine
  FFI deleted + `_locked` sync, power/fluid generation-owner fix, FFI poison/containment — on top
  of the WP4 manual-dig codec and the WP1 persistence core);
  `cargo build --all-targets`, `cargo fmt --check`,
  `cargo clippy --all-targets` all clean (zero warnings); release builds with `panic = "unwind"`
  (F04 step 1); the suite also passed under AddressSanitizer (nightly) at the WP1 checkpoint.
- **C++:** full engine suite **71 cases / 70 passed / 1 skipped** (skip = pre-existing engine
  `test_serialization.cpp` IEC559 check; assertion totals vary with the randomized engine tests).
  The Factuanti subsets `[factuanti]` + `[factuanti_e2e]` are all passing (the chest-metadata,
  transfer-batch, submit-batch, session-form and structural ABI/guard rows).
- **Drained-batch live-path evidence (2026-12-24, in-process):** the CAS-mismatch row drives the
  real FFI through prepare → native edit → `factory_batch_verify_preimages_locked` mismatch →
  unresolved prepared record → restart quarantines read-only; the crash row proves a prepared
  record with untouched native stores rolls forward on restart (`plan == 2`). Both run inside one
  `SimWriteTransaction`. A live-server run of the drained batch is still pending (WP3/WP6).
- **Live-server evidence (2026-12-24, WP1 smoke):** a dedicated `factuantiserver` run on a fresh
  world anchored the journal (FreshStart), ran the 60 s checkpoint (snapshot `factuanti_sim.dat` +
  journal compacted to its anchor), and a second run over the same world recovered the committed
  state with **no quarantine warning**.
- **Stock-client scenarios HAVE run (2026-12-26, the factory slice).** The F09 Tier-1 matrix is
  COMPLETE (every in-process row EXECUTED except the F07 two-miner row — an honest placeholder,
  the deposit model is injective). Tier-2 (`bin/factuanti_e2e_driver` +
  `util/test_factuanti_e2e.sh`, an UNMODIFIED stock-protocol client) runs the factory-slice
  `cycle` scenario end-to-end: generator → furnace → ingot with ore + fuel conservation, the
  production row EXECUTED. Tier-3 (`SURVIVAL.md` human run) still pending.
- **Engine persistence on Rust SQLite (2026-12-26, post plans 13/14).** Rust suite **370/370
  passed** (fmt/build/clippy zero warnings; `cargo audit` clean) incl. the unified `world_storage`
  round trips + idempotent-schema tests. C++ suite **78 cases / 77 passed / 1 skipped** (the skip
  is the pre-existing engine IEC559 check; the three deleted database-backend test files explain
  the module drop, and the previously failing e2e fixture rows now pass because the fixture opens
  the unified world storage itself). Fresh-world dedicated-server smoke: all 8 `world.sqlite`
  tables present, no legacy per-service DB files, `world.mt` free of backend keys, clean SIGTERM
  shutdown.

### 3.3 Landed — do not redo

The Factuanti commit series (see `git log`; latest audit 2026-12-26). Landed and test-covered —
the details live in the git history and the §4 register; do not re-implement or re-litigate:

- **F01** native placement + reginfo dispatch (single `onMapEditEvent` classification authority).
- **F02 steps 1/2/5** v1 stamping at both send sites, node-form submit revalidation (privilege /
  distance / existence), typed pre-apply inventory veto (`factory_inventory_edit_veto_locked`)
  with prediction repair.
- **F03** unified item registry; unknown-id fallback removed (`stack_limit()` = ceiling or 0).
- **F04 steps 1+4** RAII `TickGuard`, release `panic="unwind"`, worker `catch_unwind`,
  generation-safe `TickResults.deltas` publication + queue purge on every generation bump.
- **F04 step 3 + live path** hint-only recipe worker: a completed cycle holds progress at the
  cycle length and marks `cycle_pending` — the worker never consumes or produces; the drained
  batch owns the authoritative mutation. `FactoryBridge` collects recipe-machine cycle positions
  as hints (`drainCyclePositions`; miners kept the eager native path until WP4, now removed), and
  `Server::AsyncRunStep` drains them into `NativePersistenceAdapter::runDrainedBatch` — one
  adapter transaction per drained batch: `SimWriteTransaction` → prepare → CAS revalidation →
  field-scoped apply → grouped map save → readback verification → sole commit.
- **F04 guard discipline** `SimWriteTransaction`: per-thread owner token; `begin`/`end` FFI
  (at most one active transaction per handle); every `_locked` mutation FFI fails fast
  (status 7/6) unless the calling thread owns it; C++ RAII wrapper closes on every exit path.
- **F04 commit-time CAS** `factory_batch_verify_preimages_locked`: the prepared batch records
  every touched store's pre/postimage hashes; before the native apply the adapter re-probes the
  live stores — a mismatch or unreadable store stops all mutation and leaves the record prepared
  for §6.1 read-only recovery.
- **F05** fueled coal generator — the fuel burn is now **persisted through the drained batch**
  (2026-12-26 factory slice): the `EnergyBurn` delta + `OP_KIND_ENERGY_BURN` op; the batch owns
  the authoritative native decrement (field-scoped, CAS-revalidated, journaled once, native-wins)
  and reconciles the Rust mirror at commit — no more infinite fuel. The machine-sync FFI also
  accepts an empty/null side (the generator owns a 1-slot fuel `input` list, no output list).
  **F06** full 24-craft set (not unlock-gated).
- **F07 steps 1–3 (roadmap numbering)** deposit rules, drill discovery, clear-on-exhaustion.
- **F07 guide step 1** the single fail-closed `OreIdentity` resolver
  (`parse_ore_identity`/`is_ore_identity` in `content/ores.rs` + `factory_is_ore_identity` FFI):
  drilling, digging, purity, depletion, discovery and presentation resolve through this one
  authority; the C++ prefix check is retired in `isOreNodeName` (the legacy `factory_is_ore_node_name`
  survives only for the conservative manual-dig guard). F16 adds visual stages as explicit entries.
- **F07 guide step 2 (rule layer)** the native deposit state model: `DepositAmount`
  (Uninitialized / Initialized{purity,max,remaining} / Invalid) via `deposit_amount_from_metadata`
  (partial, unknown, contradictory, zero-max or remaining>max sets are corrupt — never completed,
  clamped or overwritten) and `deposit_depletion` (u64 threshold math; Uninitialized/Invalid have
  no tier); exposed through `factory_deposit_amount_state` / `factory_deposit_depletion`.
- **F07 batch codecs (WP4, landed 2026-12-25)** the locked drained-batch deposit authority: native-wins
  drill extraction (`OP_KIND_MINER_EXTRACT` / `dry_run_miner_extract`, hint-only `tick_miner`, the eager
  dual-authority path removed), atomic first-use init (`deposit_init_candidate` committed as four metadata
  fields, world seed via `factory_set_world_seed`), DiscoverOre re-hooked onto the commit, and the
  manual-dig codec (`OP_KIND_MANUAL_DIG` / `dry_run_manual_dig`) — full-inventory preflight
  (`simulate_manual_dig_yield`), first-use init, depletion, and the **player-store batch path**
  (`capturePlayer` / `applyPlayerWrites` / `savePlayers` / player-store readback) that applies the 1-unit
  yield + deposit-counter postimages atomically under the batch CAS; exhaustion clears the attached drills
  (`clear_miners_targeting_deposit`); the legacy C++ manual-dig + `ensureOreMetadata` path is retired (the
  node is KEPT on every outcome — the node→stone transition is deferred).
- **F10** progression rule engine + `unlock_tier` mapping + tech-tree view + **server-side
  enforcement** (placement / craft / recipe / inventory-edit refusal of locked content;
  node-backed item tiers mirror `unlock_tier`) — landed in commit `3054eed51`, verified by
  the `f10_gates` e2e scenario (refusal at ceiling 0, post-M0 unlock). Do not redo.
- **F08 core** persistence lifecycle: codecs/framing, journal writer/scanner/compaction, snapshot
  codec, §6.1 recovery engine, migration chain, `PersistenceManager` (retention/read-only/
  checkpoint), `FactorySim` capture/restore + durable `next_intent_id`, guarded FFI batch
  surface, C++ `NativePersistenceAdapter` + Server wiring; live-server fresh→checkpoint→restart
  proof recorded (§3.2).
- **F09 Tier-1 matrix COMPLETE + Tier-2 stock client (2026-12-26):** every in-process Tier-1 row
  is EXECUTED through the real `Server` handlers / map-event path / real `ServerMap` (the F07
  two-miner row is an honest placeholder — the deposit model is injective). Tier-2
  (`factuanti_e2e_driver` + `util/test_factuanti_e2e.sh`, an UNMODIFIED stock-protocol client)
  runs the factory-slice `cycle` scenario end-to-end (generator → furnace → ingot, ore + fuel
  conservation, production EXECUTED). Earlier executed rows: F08 fresh start / batch FFI round
  trip / restart-load / legacy quarantine; F02 v1 stamp + veto + hostile-formspec; F03
  full-registry round-trip; F04 CAS mismatch → read-only recovery + prepare/commit crash →
  roll-forward; F05 boiler dual registration.
- **Engine world-persistence rewrite + C++ database removal (plans 12/13/14 — 2026-12-26,
  commits `4b126e53f` + `3639e438f`; the plan files are deleted, this entry is the record):**
  all engine world persistence (map blocks, players, auth, mod storage) lives in ONE Rust-owned
  `<world>/world.sqlite` (8 tables; the schema is applied idempotently on every open) behind the
  flat `factory_world_*` FFI (`factory_rust/src/world_storage/`,
  `src/factuanti/factory_world_persistence.h`). Deleted: the six C++ backends + `database.h`,
  the backend settings, the `--migrate*`/`--recompress` CLI, the client local map cache, the DB
  unittests and `DummyGameDef`'s dummy database. No legacy four-file backward compatibility
  (user directive): a world without `world.sqlite` starts fresh; no migration code remains.
  `factuanti.db` (sim, plan 12) and `rollback.sqlite` (rollback) stay separate; rusqlite stays on
  the system sqlite3 while `rollback.cpp` + the driver seed link it (the `bundled` switch returns
  only if/when rollback is ported). Client-side mod storage is gone by design
  (`core.get_mod_storage()` is a no-op on the client).
- **Early-game survival slice (mapgen v6), increments 0–3 (2026-12-26, commit `0180bf249`):**
  Tier-2 `survival_bootstrap` + `survival_automation` scenarios (no `/give`/creative/FFI),
  harness wiring, `games/factuanti/SURVIVAL.md` v6 rewrite — plus the fixes the spike uncovered
  (native dig routing past the Lua fallback, on-demand deposit metadata creation, the 32-byte
  metadata postimage fold, unique Tier-1 craft input multisets, machine-stack placement search,
  formspec re-open before submit). Increment 4 (the Tier-3 human run) remains — see
  `factuanti-early-gameplay-v6.md`.

**Not landed (remainders):** the F07 deposit-authority remainders — the literal two-DISTINCT-miners /
one-deposit conservation test (blocked: `deposit_pos = miner_pos − Y` is injective, so a shared-deposit
target needs a deposit-model decision), the node→stone transition + clear-all visual on exhaustion
(deferred — needs engine content ids), and F16 visual-stage nodes as explicit `OreIdentity` entries;
the legacy-world migration importer (existing worlds without Rust files quarantine read-only until it
lands); the F08 engine-level crash-point tests beyond the landed drop-pattern + the two mid-operation
fault points (`player-DB save`, `mirror close`) and the real-disk / integration I/O targets (ordinary
commit p95 < 10 ms, checkpoint p95 < 50 ms, ≤ 20 commits/s at 20 TPS) — WP3-T2; F04 step 2 (real-bridge
capacity proofs) and F02 step 7 (legacy submit/mirror deletion) — both blocked/deferred, carried by
WP3-T2 (1.3 / Phase 3 3.2); and **B3 `stack_max` consistency** (node-backed items should take their
limit from the Rust registry, not the node-path `99` hardcode — deferred by the factory slice, needs a
content decision on the per-node `stack_max` source). NOTE: F04 steps 9–13 (mutation audit, generic
chest metadata, transfer batch, per-machine FFI deletion, `_locked` sync, FFI audit) and the F02
session forms + accepted-submit batch LANDED with WP2 (9/11) — do not redo.

### 3.4 Current source layout

```text
src/factuanti/                       (thin engine adapters)
├── factory_bridge.cpp/h             ├── node_registration.cpp/h
├── factory_persistence.h            ├── factory_world_persistence.h (engine world-persistence FFI)
├── persistence.cpp/h                ├── ore_registration.cpp/h
├── formspec_bridge.cpp/h            ├── machine_inventory.cpp/h
└── craft_registration.cpp/h         └── placement.cpp/h

factory_rust/src/
├── ffi.rs  nodes.rs  types.rs  command.rs  lib.rs
├── world_storage/{mod,ffi,map,players,auth,modstorage}.rs   (engine world persistence)
├── content/{node_defs,items,recipes,crafts,progression,ores,mod}.rs
├── sim/{mod,machine,recipe,belt,power,fluid,logistics,delta,tests}.rs
├── sim/persistence.rs + sim/persistence/{journal,journal_file,manifest,manager,
│        migrate,native_store,operation_results,platform_fs,recovery,rust_delta,
│        sections,snapshot_db,snapshot_file,snapshot_payload}.rs
└── ui/{formspec,mod}.rs

src/test/{test_factuanti.cpp,test_factuanti_e2e.cpp,factuanti_e2e_fixture.cpp,factuanti_e2e_driver.cpp}
games/factuanti/{game.conf (mg_name = flat), textures/}
```

There is currently **no** `sim/rocket.rs`, `sim/multiblock.rs`, `sim/weather.rs`, `sim/scanner.rs`,
oil module or `content/machines.rs`.

---

## 4. Feature register (F01–F28)

Priority: **P0** correctness/security/survival blocker; **P1** approved gameplay/content;
**P2** approved balance/presentation/operability. Status is as of the 2026-12-24 audit.

| ID | Feature | Pri | Deps | Guide | Status | WP |
|---|---|---|---|---|---|---|
| F01 | Native node placement and prediction | P0 | — | 11a | Core landed (WIP); real-path proof remains | WP3/6 |
| F02 | Formspec/command security and version hardening | P0 | F01 | 11a | Steps 1/2/3/4/5/6 landed (v1 stamping, node-form revalidation, typed Rust pre-apply veto + prediction repair, read-only session forms owner/kind/nonce, generic command-transport priv query, accepted-submit drained-batch integration); legacy-path deletion (step 7) DEFERRED — the batch must reconcile native inventory into the mirrors first | WP2 |
| F03 | Sparse item ID mapping and unified registry | P0 | — | 11a | Core landed; full-registry id↔name round-trip through the real adapter executed (F09 row) | WP6 |
| F04 | Stack, container, batch and tick-generation integrity | P0 | F03 | 11a | Steps 1/3/4/9/10/11/12/13 landed (release `panic="unwind"`, worker `catch_unwind` + RAII, generation-safe publication, hint-only recipe worker, `SimWriteTransaction` guard, commit-time CAS, drained-batch live path, generic chest metadata, transfer batch `OP_KIND_TRANSFER`, per-machine FFI deleted + `_locked` sync, mutation/generation audit + power/fluid generation-owner fix, FFI-reference/measurement audit); step 2 (real-bridge capacity proofs) BLOCKED on WP3 F09 Tier-2/3 harness | WP2 |
| F05 | Boiler dual registration and fueled generator | P0 | F01,F03 | 11a | Rust landed; dual-role registration executed (F09 row); real `MEET_ADDNODE` proof remains | WP6 |
| F06 | Native crafting and survival acquisition | P0 | F01,F03,F05 | 11a | Full craft set landed (not gated); real veto + `SURVIVAL.md` remain | WP5/6 |
| F07 | Deposit authority, manual digging, drill discovery | P0 | F03,F04 | 11a | Deposit rules + `OreIdentity` resolver + native state/depletion classifier + the locked batch codecs landed (drill native-wins extraction, atomic first-use init, manual-dig with full-inventory preflight + the player-store batch path, exhaustion miner-clear); remain: node→stone (deferred), two-miner test (blocked — deposit-model decision), F16 stages | WP4 |
| F08 | Versioned simulation persistence and batch journal | P0 | F03 | 11a | **Core landed (WP1):** journal writer/scanner/compaction, snapshot codec, §6.1 recovery engine, migration chain, manager (retention/read-only/checkpoint), FactorySim serialize/restore, FFI batch surface, C++ adapter + Server wiring; live-server lifecycle proven. Deposit-init semantics in batches + the player-store path landed with WP4. Remain: legacy importer, engine crash-point tests (one row executed), I/O measurements | WP1 |
| F09 | Stock-client end-to-end test harness | P0 | F01 | 11a | Tier-1 skeleton landed; 11 rows executed (F08 lifecycle, F02 stamp/veto/hostile forms, F03 registry round-trip, F04 stale-drop/CAS, F05 boiler); real-handler + fault-injection rows and Tier 2/3 remain | WP3 |
| F10 | Shared progression, tech tree and enforced unlocks | P1 | F02,F06,F08 | 11b | Rule engine + view + **server-side enforcement** landed (commit `3054eed51`, `f10_gates` e2e) | WP5 |
| F11 | Recipe capacity and complete production chains | P1 | F03,F04,F06,F10 | 11b | 16-chain ingredient content landed (`d43fc778c`); wave-1 vector format + `FluidRequirement` + fail-closed loading + capacity/conservation + cycle-commit contract landed (uncommitted); fluid execution waits for F21; stock-client chain proofs remain | WP5 |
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
| F26 | Hydroelectric power — water turbines on natural water | P1 | F01,F03,F08,F10 | 11c | Not started (user-requested 2026-12-27; design §6.6, guide section pending) | WP7 |
| F27 | Fusion power — plasma-fed fusion reactor, mandatory (produces the rocket engine) | P1 | F01,F04,F08,F10,F11,F18 | 11b | Not started (user-requested 2026-12-27; design §6.6, guide section pending) | WP9 |
| F28 | Radiation hazard & protection — `node_damage` radiation sources + wearable hazmat suit | P1 | F01,F03,F08,F10 | 11b | Not started (user-requested 2026-12-27; design §6.6, guide section pending) | WP9 |

---

## 5. Prioritized backlog (launch-ready work packages)

Rank = order to attack. **LAUNCHABLE NOW** = entry satisfied by §3.3. Each WP lists remaining scope
only; the linked guide owns exact steps, tests and done criteria.

### WP1 — F08 persistence completion (P0, the big one) — CORE LANDED 2026-12-24
**Landed (committed — details in git history and §3.3):** the full persistence lifecycle
(journals, snapshots, §6.1 recovery, migration chain, manager, `FactorySim` capture/restore,
FFI batch surface, C++ adapter + Server wiring) with the live-server fresh→checkpoint→restart
proof (§3.2).
**Remaining (before WP1 can be marked done):** legacy-world migration importer (existing worlds without
Rust files quarantine read-only until it lands), engine-level crash-point tests at every save point (rides
the WP3 F09 harness; one prepare/commit roll-forward row executed), measured I/O targets. The native
deposit-init semantics inside batches and the player-store batch path landed with WP4 (the manual-dig
codec). **Exit (full):** guide 11a F08 §9.
**Guide:** 11a F08; §6.2–6.3 below.

### WP2 — F04 batch/CAS/generation + F02 hardening (P0) — 9/11 INCREMENTS LANDED 2026-12-25
**Landed (committed + current change):** release `panic = "unwind"` + worker `catch_unwind` +
RAII `TickGuard` (F04 step 1); generation-safe delta publication + queue purge (step 4); F02
steps 1/2/5 (v1 stamp, node-form revalidation, typed pre-apply veto); the hint-only recipe
worker (step 3: `cycle_pending`, no worker mutation, `apply_ready_cycles` reference path); the
`SimWriteTransaction` owner-thread guard on every `_locked` mutation FFI; commit-time CAS
revalidation (`factory_batch_verify_preimages_locked`); and the drained-batch live path
(`runDrainedBatch`: prepare → CAS → apply → grouped save → readback → sole commit, wired from
`AsyncRunStep`). **This session (WP2 increments 1.1–4.4):** F04 step 10 generic chest/container
metadata (chest 8+8 lists via the ONE generic storage point); step 11 transfer rules → Rust
batch (`OP_KIND_TRANSFER` + `TransferIntent`, `factory_transfer_result_locked`, C++
`applyInventory` deleted); step 12 per-machine FFI family deleted + `_locked` sync + fluid/
milestone delta fold; step 9 mutation/generation audit + power/fluid generation-owner fix;
step 13 FFI-reference/measurement audit; F02 step 3 read-only session forms; step 4 command
priv query; step 6 accepted-submit batch (`OP_KIND_FORMSPEC_SUBMIT`); FFI poison/containment
tests. Record: git history + the mutation/generation
audit appendix.
**Remaining (2 increments):** F04 step 2 (real `FactoryBridge`/stock-client capacity proofs —
**BLOCKED on WP3** F09 Tier-2/3 harness + engine `ServerEnvironment`); F02 step 7 legacy
submit/mirror deletion (**DEFERRED** — the batch does not yet reconcile native inventory into
the machine mirrors, so the C++ sync is still load-bearing; the legacy submit FFI is now
test-only). See `factuanti-wp3-t2-f08-hardening-proofs.md`.
**Entry:** satisfied. **Exit:** 11a F04 §9 + F02 §9 (the 2 remaining increments close it).

### WP3 — F09 Tier-1 e2e harness (P0, proves everything above) — Tier-1 COMPLETE + Tier-2 driver landed 2026-12-26
**Landed:** `src/test/test_factuanti_e2e.cpp` scenario matrix — every Tier-1 row EXECUTED through
the real `Server` handlers / map-event path / real `ServerMap` (the F07 two-miner row is an honest
placeholder — injective deposit model). Tier-2 (`bin/factuanti_e2e_driver` +
`util/test_factuanti_e2e.sh`, an UNMODIFIED stock-protocol client) landed and runs the
factory-slice `cycle` scenario end-to-end (generator → furnace → ingot, ore + fuel conservation,
production EXECUTED). The Tier-3 runner exists (`games/factuanti/SURVIVAL.md`); the human run is
pending. Detail: the WP3-T2 plan (remaining scope) + §3.2/§3.3.
**Remaining (WP3-T2):** F04 step-2 capacity proofs (1.3); F08 mid-operation crash points + real-disk
integration I/O (2.1/2.3); the legacy-world importer (2.2); the F01 restart-at-crash-point variant
(1.2 second half); the Tier-1 real-path proofs (Phase 3: F05 real `MEET_ADDNODE` fuel flow, F02
mirror reconciliation); the Tier-3 human run.
**Entry:** satisfied (Tier-1 complete, Tier-2 driver live). **Exit:** 11a F09 §9 per tier; never
count direct Rust tests as stock-client proof.

### WP4 — F07 full deposit authority (P0) — CORE LANDED (drill + manual-dig codecs); remainder blocked/deferred
**Landed (committed — details in git history and §3.3):** native-wins extraction rule through the drained
batch (`dry_run_miner_extract`, `OP_KIND_MINER_EXTRACT`, shared poststate overlay); hint-only `tick_miner`
+ C++ drill-hint routing + removal of the dual-authority eager path; DiscoverOre re-hooked onto the batch
commit; first-use init (`deposit_init_candidate` committed atomically as four metadata fields, world seed
via `factory_set_world_seed`, `ensureOreMetadata` retired from the drill path); two-op conservation on one
deposit proven at the FFI level. **Manual-dig codec landed (2026-12-25, `7b5524852`):** manual digging now
routes through the locked drained batch (`OP_KIND_MANUAL_DIG` + `dry_run_manual_dig`) — Rust owns the dig
decision (full-inventory preflight `simulate_manual_dig_yield`, first-use init, depletion, DiscoverOre) and
the engine keeps inventory storage; the batch applies the player yield + deposit-counter postimages
atomically under the CAS (the player-store batch path: `capturePlayer` / `applyPlayerWrites` /
`savePlayers` / player-store readback); exhaustion clears the attached drills
(`clear_miners_targeting_deposit`); the legacy C++ manual-dig + `ensureOreMetadata` path is retired; the
node is KEPT on every outcome (the node→stone transition is deferred).
**Remaining (blocked / deferred — not P0 substrate):** the literal two-DISTINCT-miners-one-deposit
conservation test — blocked: `deposit_pos = miner_pos − Y` is injective, so a shared-deposit target needs a
deposit-model decision; the node→stone transition + clear-all visual on exhaustion — deferred (needs engine
content ids; a separate increment); F16 visual-stage nodes as explicit `OreIdentity` entries (F16-owned).
**Exit:** 07b §6b.1 criteria (now in §8.2); two miners cannot duplicate a deposit (the test stays blocked on
the deposit-model decision — native-wins conservation already holds for the injective model).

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
global weather; wind becomes `PowerNodeType::Wind = 5`). F26 (hydroelectric water turbines on natural
water) is independent of the oil/weather chain and may parallelize once F02/F08/F10 are satisfied.
**Exit:** §8.2 wave-2 criteria; 11c per-feature done.

### WP8 — Wave 3 factory depth + operability (P1) — blocked by WP7
**Scope:** F12 (inserters + underground, shared `TransferIntent` path) → F13 (modules + copy/paste)
→ F14 (valves, power config, energy balance) → F16 (depletion visuals, machine states, purity UI,
gangue/uranium art) → F17 (production statistics, HUD alerts, `/factuanti_stats`/`give`/`teleport`)
→ F24 (abstract world-shared logistic item network). Finish remaining F11 fluid chains. **Exit:**
§8.2 wave-3 criteria; 11b F12–F17 + 11c F24 done.

### WP9 — Wave 4 nuclear + fusion + rocket endgame (P1) — blocked by WP8
**Scope:** F18 (multiblock framework + functional reactor: consume `nuclear_fuel`, produce EU, return
`depleted_uranium`, invalid-structure shutdown) → F27 (fusion power: a **plasma-fluid** reactor consumes
`depleted_uranium`-derived plasma, produces clean EU and **builds the rocket engine** — a mandatory gate
for F19) → F19 (rocket assembly state machine, launch pad, countdown, victory formspec with real F17
statistics; Moon milestone once). F28 (radiation hazard via `node_damage` + a wearable hazmat suit) ships
alongside the nuclear chain. This is the whole of phase 6c. **Exit:** §8.2 wave-4 criteria; 11b
F18/F19/F27/F28 done.

### WP10 — Wave 5 hardening, scale and soak (P0 acceptance) — blocked by WP9
**Scope:** verify release FFI + worker panic containment; reproducible scale benchmarks (50K
machines / 20K belts / 5K power / 2K fluid / 20 TPS / Rust tick < 20 ms / C++ delta < 10 ms /
durable batch p95 < 10 ms / snapshot ≤ 32 MiB / journal ≤ 16 MiB / Rust memory < 500 MB); optimize
only where measured; 72-hour soak (TPS ≥ 18, bounded memory/deltas, no corruption, restored state
matches, stock clients play throughout). **Exit:** §8.2 wave-5 + final pack acceptance.

### Dependency graph

```text
WP0 (stabilize) — DONE
  ├─► WP1 (F08 persistence) — CORE LANDED; remainder: legacy-world importer,
  │     crash-point tests, I/O targets ──────────────────────────────────┐
  ├─► WP2 (F04 batch/CAS + F02) — steps 1/3/4 + guard + CAS + drained-  │ (WP1+WP2
  │     batch live path LANDED; remainder: steps 2/9–13, session forms,  ├ share the
  │     batch integration) ──────────────────────────────────────────────┤ substrate)
  └─► WP3 (F09 Tier-1) — SKELETON + 11 ROWS LANDED; remainder:          ─────┘
        unexecuted rows, Tier 2/3
                 │
    WP4 (F07 full deposits) — CORE LANDED (drill + manual-dig codecs,
    │     player-store batch path); remainder: node→stone (deferred),
    │     two-miner test (blocked on the deposit-model decision), F16 stages
    │
    WP1+WP2 remainders ─┬─► WP5 (F10 enforcement + F11 wave-1)
                        └─► WP6 (survival vertical slice)
                                │
                  WP6  ─► WP7 (wave 2: F15, F20–F23, F25, F26)
                  WP7  ─► WP8 (wave 3: F12–F14, F16, F17, F24)
                  WP8  ─► WP9 (wave 4: F18 → F27 → F19, + F28 = phase 6c)
                  WP9  ─► WP10 (wave 5: scale + soak + release)
```

**NEXT IN ORDER:** WP4's core has landed (the drill + manual-dig codecs both run through the drained
batch; the player-store batch path landed with the manual-dig codec). The P0 critical path is now the
**WP1/WP2 remainders** (the legacy-world migration importer, F04 steps 2/9–13 and F02 session forms — they
share the drained-batch `factory_batch_*` substrate and the `SimWriteTransaction` lock discipline), then
**WP3 completion** (the unexecuted Tier-1 rows need the WP1/WP2 remainders plus fault injection), then
**WP5** (F10 enforcement + F11 wave-1 recipes), then **WP6** (the survival vertical slice — the playable
milestone). WP4's own remainders (node→stone, the two-miner test) are blocked/deferred and off the critical
path. WP6/WP7 cannot produce acceptance evidence before the F09 harness runs the real paths.

---

## 6. Binding contracts (condensed — full specs in the guides)

These are normative. The exact ABI, byte layouts, numbered steps and tests live in the guides; this
section is the authoritative summary a roadmap reader must not violate.

### 6.1 Rust-first architecture and layer ownership

| Layer | Owns | Must not do |
|---|---|---|
| Stock C++ engine | Map/block logic (in-memory state, serialization, active-object handling), native inventories and metadata semantics, distance/privilege/protection checks, mapgen execution, client packets and engine save files. World persistence (blocks/players/auth/mod storage) is **Rust-owned**: one `<world>/world.sqlite` behind a flat FFI (plans 13/14); the C++ `Database` layer and its backends are deleted | Contain **any** Factuanti game rule or a second authoritative simulation |
| Rust `factory_core` | Item/node/recipe registries, simulation, deposits and purity, machines, belts, power, fluids, logistics, progression, scanner queries, terrain rules, weather, multiblocks, reactor, rocket, statistics and the Factuanti save format; **plus the engine world storage** (`world_storage`: the unified `world.sqlite` — blocks, players, auth, mod storage — consumed by the C++ engine through `factory_world_*` FFI) | Bypass engine security or claim a native mutation succeeded without the adapter's actual result |
| Thin C++ Factuanti adapter | Register Rust content, forward typed player/map events, provide atomic native snapshots and compare-and-swap operations, apply approved changes, emit stock packets from Rust view models | Make independent gameplay decisions or retain a parallel authoritative simulation |

**World persistence (updated 2026-12-26, plans 13/14 — permanent, accepted divergence):** all
engine world persistence lives in ONE Rust-owned SQLite database, `<world>/world.sqlite`, opened
by `Server::init` and shared by every consumer (map, players, auth, mod storage) through the flat
`factory_world_*` FFI. The six C++ database backends, the `database.h` interfaces, the backend
settings and the `--migrate*` CLI are deleted; there is no backend selection. Upstream save
compatibility on this layer is intentionally not preserved: legacy four-file worlds
(`map.sqlite`/`players/`/`auth.sqlite`/`mod_storage.sqlite`) are NOT migrated — a world without
`world.sqlite` starts fresh. `factuanti.db` (sim) and `rollback.sqlite` (rollback) remain
separate. rusqlite stays on the system sqlite3 while C++ still links it (`rollback.cpp`, the e2e
driver seed); the `bundled` switch returns only if/when rollback is ported.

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
| Map nodes, terrain, engine liquids | `<world>/world.sqlite` `blocks` table (Rust-owned engine store; C++ `ServerMap` via FFI — plans 13/14) | Rust supplies definitions/view models and owns the storage engine; engine-internal changes handled by CAS + block-load reconciliation |
| Player inventories | `<world>/world.sqlite` `player*` tables (Rust-owned; C++ `ServerEnvironment` via FFI) | Pre-apply Rust veto; accepted edits are native-wins inputs |
| Machine/chest native inventories | `<world>/world.sqlite` (block nodemeta) | Rust owns transfer/production rules + derived mirrors, not a second inventory authority; native values win ordinary recovery |
| Finite ore/oil remaining counters in node metadata | `<world>/world.sqlite` (block nodemeta) | Rust owns extraction/purity rules + derived caches only; native metadata wins; no second authoritative counter in the Rust snapshot/journal |
| Chest configuration in nodemeta | `<world>/world.sqlite` (block nodemeta) | Rust rebuilds its mirror from native config |
| Auth credentials + privileges | `<world>/world.sqlite` `auth`/`user_privileges` tables | Rust owns the storage; the C++ auth Lua API marshals through the FFI |
| Mod storage (Lua `ModStorage`/`StorageRef`) | `<world>/world.sqlite` `entries` table | Rust owns the storage; byte-safe BLOBs |
| Machine progress, belts, in-transit sorter/merger/splitter buffers, power/fluid sim, progression, statistics, weather override, reactor/rocket state, `next_intent_id` | Rust `<world>/factuanti.db` (SQLite snapshot home: current + single backup) + `<world>/factuanti_journal.log` | Rust restores from the latest valid committed snapshot + committed journal deltas |
| Derived connectivity, network IDs, mirror caches, adapter high-water marks | No independent home | Rebuild after load; never authoritative |

Native-wins applies to **all** native-stored inventories and finite counters during ordinary
recovery. An ambiguous native/Rust mismatch is never guessed: it follows the journal recovery or
enters read-only quarantine.

### 6.3 Write-ahead batch journal and recovery (full spec: 11a F08 §4–6)

Physical save: `<world>/factuanti.db` (the SQLite snapshot home: the current snapshot + at most one
backup, each record hard-capped **32 MiB**, replaced transactionally) and
`<world>/factuanti_journal.log` (append-only, hard-capped **16 MiB**). Each prepared
record + its commit marker ≤ **8 MiB**. Steady-state Factuanti persistence ≤ **80 MiB**
(database + journal file sizes) excluding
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
| Hydro power | A `factuanti:water_turbine` is a **power node** (like wind/solar), not a fluid-machine: it produces EU only while adjacent to a natural mapgen water source (`water_source`/`water_flowing`), 0 EU otherwise. Water is renewable (no fuel, no pump cost, no depletion). Distinct from `steam_turbine` (fluid-network, coal-driven steam → EU). Output bounded to a tunable EU/tick; Rust-owned water-adjacency classification; placement refused server-side without adjacent water. Open: natural-river vs pipe-network water model, static vs flow-scaled output, exact recipe/milestone |
| Fusion power | A **plasma fluid** (`FluidType::Plasma`, additive after the reserved slots) is produced by a plasma reformer consuming `depleted_uranium` (fission waste) + energy; a multiblock fusion reactor (reuses F18 `sim/multiblock.rs`) consumes the plasma and produces large clean EU with **zero new waste**. Fusion is **mandatory**: it builds the rocket engine, gating the F19 engine recipe. Post-uranium (tier 4) with its **own milestone** — a functional sink fired by committed fusion EU / rocket-engine production, sitting between the nuclear and rocket milestones (the moon/rocket milestone is renumbered accordingly; guide 11b fixes the exact IDs). EU scale / cycle length / multiblock dimensions = tunable balance values. Rust-owned; committed via the F08 batch |
| Radiation & protection | Radioactive nodes (fission reactor, `depleted_uranium` waste, uranium processing) use the engine **`node_damage`** for contact damage — no area-exposure/pollution system in v1. A craftable **hazmat suit** renders as a Luanti **wear texture** and **reduces that radiation `node_damage` by 95%** (the player takes 5%; a tunable mitigation factor, not a full block) via a Rust-owned server-side rule (the C++ adapter applies the decision; the exact damage-interception seam is a guide-level detail). Clean fusion emits no radiation waste — it consumes the fission waste |

### 6.7 Transitional internal ABI assignments

Current numeric FFI assignments are transitional aids, not external compatibility requirements. If a
Rust replacement removes the C++ consumer, remove the obsolete POD, mirror, assertion and FFI and
update `factuanti-09-ffi-reference.md`. Reserved values: `DeltaType::MinerExtractRequest` = 10,
`DeltaType::TransferIntent` = 11, next unassigned delta type = 12, `MachineType::Inserter` = 10,
`MachineType::Reactor` = 11, `FluidNodeType::Valve` = 6, `FluidNodeType::FuelFiller` = 7,
`PowerNodeType::Wind` = 5, and F27 reserves `MachineType::FusionReactor` = 12 and
`FluidType::Plasma` = 5. The live FFI surface is in `factuanti-09-ffi-reference.md`.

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
- **Wave 2 — Exploration and world systems** (WP7): F15, then F20–F23 + F25 + F26 in dependency order.
  F21 consumes F11 `FluidRequirement`; F23/F25 use F02's command adapter; F24 waits for F12 (wave 3);
  F26 (hydro) parallelizes independently of the oil/weather chain.
  Real chunks generate resources deterministically; limestone strata + regeneration tested; oil
  biomes generate finite oil lakes while ordinary biomes retain water; multiple pumps cannot duplicate
  oil; refinery has a legitimate oil input; gangue has a construction role; scanner bounded/read-only;
  weather changes wind/solar deterministically and survives restart; a water turbine produces EU only
  at a natural water source and its placement is refused without adjacent water (F26).
- **Wave 3 — Factory depth and operability** (WP8): F12–F14, F16, F17, F24, then finish remaining F11
  chains. F24 follows F12's shared transfer path; F14 follows F21/F25; fluid-consuming F11 recipes
  follow F21; F17 is complete before F19. Inserters/underground conserve items/fluids; modules and
  copied settings cannot bypass progression; valves/power controls validated server-side and persist;
  logistic transfers conserve items and reject stale/replayed intent IDs; stats/HUD/admin commands
  have bounded lifetimes and privilege checks.
- **Wave 4 — Nuclear, fusion and space endgame** (WP9): F18, F27 and F19 after survival, persistence, production
  and oil paths are playable. Multiblocks activate/deactivate/revalidate after reload; reactor
  consumes fuel, produces EU, returns depleted uranium; the plasma-fed fusion reactor consumes
  `depleted_uranium`-derived plasma, produces clean EU and builds the rocket engine (the mandatory gate
  for F19); radiation damages players via `node_damage` and the wearable hazmat suit mitigates it (F28);
  rocket parts/fuel accepted only in order and persist across restart; launch feedback uses existing
  packets; victory displays real statistics; Nuclear, Fusion and Moon milestones fire only from
  functional in-game events.
- **Wave 5 — Hardening and scale acceptance** (WP10): verify release FFI/worker panic containment, run
  reproducible scale benchmarks, optimize only where measurements justify it, perform the 72-hour soak.
  Do not claim the 50K/20K targets from micro-benchmarks alone.

---

## 8. Acceptance gates

### 8.1 Per-feature done criteria

Every feature's exact done criteria live in its guide section (11a F01–F09, 11b F10–F19, 11c F20–F26).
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
- [ ] The plasma-fed fusion reactor consumes waste-derived plasma, produces clean EU with zero new
      waste and persists across restart (F27).
- [ ] The rocket engine is gated by fusion: it cannot be crafted/accepted until fusion has produced
      it (F27 → F19).
- [ ] Radioactive nodes damage players via `node_damage` and the worn hazmat suit reduces that
      radiation damage by 95% (F28).
- [ ] Rocket parts and fuel are accepted only in the intended order and persist across restart.
- [ ] The launch-pad formspec shows accurate assembly and fuel state.
- [ ] Countdown messages, particles and sounds use existing stock packets.
- [ ] The victory formspec shows real server-side statistics.
- [ ] Nuclear, Fusion and Moon milestones fire only from their functional in-game events; the fusion milestone gates the rocket engine (F27 → F19).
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

**Final approved-pack acceptance (F01–F28):**
- [ ] Every F01–F28 guide has its done criteria satisfied and linked to executed test evidence.
- [ ] A stock-client player can progress from coal discovery to the rocket/victory ending without
      admin items.
- [ ] No miner, pump, inserter, underground endpoint or logistic transfer duplicates or destroys
      items under the documented edge cases, including journal crash recovery.
- [ ] All simulation and newly added world-system state survives restart and chunk reload.
- [ ] Oil and ordinary water lakes generate deterministically and remain distinct in pipes.
- [ ] Scanner, terrain engineering, logistics and weather match their approved behavior.
- [ ] A water turbine sited at a river/lake injects EU into the grid; one with no adjacent water
      produces 0 EU and its placement is refused server-side (F26).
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
| Formspec submission | The last shown form name is checked, submits revalidate privilege/distance/node existence (F02 step 2) and every emitted form carries the v1 stamp (F02 step 1). Remaining: read-only session forms (owner/kind/nonce) and accepted-submit batch integration |
| Item IDs | Unified Rust registry derives node-backed items; additive sparse ID-space mapping retained; unknown-id fallback removed; the full-registry id↔name round-trip executes through the real adapter (F09 row). Remaining: real-server-path verification of node-backed entries (placement/inventory edges) |
| Crafting and tiers | Full craft set registered **and** unlock-gated (F10 enforcement landed, commit `3054eed51`): locked crafts/placements/recipes are refused before mutation; node-backed item tiers mirror `unlock_tier`; `f10_gates` e2e verifies refusal + post-M0 unlock |
| Recipes | Cycle FFI is a transitional 4-input/4-output payload. Fluid inputs are not consumed; several recipes remain simplified; stone-aggregate concrete is absent; oil/nuclear chains lack sources or consumers (F11/F18/F20/F21) |
| Mapgen | `flat` calls `placeAllOres` when `MG_ORES` is enabled, but no end-to-end generation test exists. Limestone uses scatter, not horizontal strata (F15) |
| Deposits | Rules live in Rust `content/ores.rs` behind the single fail-closed `OreIdentity` resolver (the C++ prefix check is retired in `isOreNodeName`; the legacy FFI survives only for the conservative manual-dig guard); the native deposit state/depletion classifier landed. Metadata is still initialized lazily and each miner keeps its own remaining mirror, so the shared-counter/atomic-batch-init model (F07 guide steps 3–13, WP4) remains |
| UI and art | Purity is not displayed; intermediate depletion textures and uranium glow are absent (F16). `factuanti_item_gangue.png` is committed and needs engine/stock-client validation |
| Inventory capacity | Registry-based `stack_limit()` and count-aware reservation committed with direct Rust tests; the full-registry id↔name round-trip now executes through the real C++ adapter (F09 row); full-output edges still lack real stock-client integration and the F08 commit-time revalidation of the reservation |
| Renewable energy | Solar uses the day/night cycle and batteries store EU. Wind is fixed at 40 EU/tick; weather/altitude absent (F25). Hydro (F26, planned) adds natural-water turbines as a third renewable. The 100 EU/tick battery cap is per network, not per battery |
| Persistence and panics | The F08 lifecycle is landed end-to-end (snapshot/journal/recovery/adapter/wiring; live-server proof in §3.2): Rust progress, belts and networks restore on restart. Release uses `panic = "unwind"` with worker `catch_unwind` + RAII (F04 step 1) and generation-safe delta publication (step 4). The hint-only recipe worker (step 3), the `SimWriteTransaction` owner-thread guard, commit-time CAS revalidation and the drained-batch live path (`runDrainedBatch`, wired from `AsyncRunStep`) have landed with in-process CAS/roll-forward proof. Remaining: F04 steps 2/9–13, the eager miner path (WP4), F02 session forms and the crash-point suite |

---

## 10. References

- Detailed guides: `factuanti-11a-implementation-foundation.md` (F01–F09),
  `factuanti-11b-implementation-content.md` (F10–F19, + F27/F28 pending),
  `factuanti-11c-implementation-world-systems.md` (F20–F26, F26 hydro section pending).
- Current-state references: `factuanti-09-ffi-reference.md` (FFI/API),
  `factuanti-10-code-reference.md` (engine integration points).
- Project rules: root `AGENTS.md`.