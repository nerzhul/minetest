# Factuanti — Steam-EU vertical slice (WP5 + WP6): IN PROGRESS

**Status:** IN PROGRESS — increments 0–1 **LANDED** (grounding spike `steam_slice` + F10
enforcement; record in git history, commit `3054eed51`, and roadmap §3.3). Remaining:
increments 2–5 (F11 wave-1, WP6 real-path proofs, F09 Tier-2 rows + steam scenarios,
SURVIVAL.md steam section) — their specs are kept below.
**Goal:** land the roadmap's next big playable wave: **WP5 (F10 enforced unlocks + F11
wave-1 recipes)** and **WP6 (survival vertical-slice acceptance)** so that a stock-client
survival player reaches **steam EU** — pump → boiler (coal + water → steam) → steam turbine
→ power-grid EU → machines — with no `/give`, no creative and no direct FFI, under
server-enforced progression. This completes the first half of the §1 vision
("coal discovery → steam → electricity") and unblocks WP7+.

**Sequencing note:** this wave is **independent of the storage convergence** — that track
has LANDED (plan 12: `factuanti.db` SQLite snapshot home; plans 13/14: the engine world
persistence on the unified Rust `world.sqlite`, C++ database layer deleted — record:
roadmap §3.3). The journal/crash-point test rows below may ride the landed plan-12 harness
(open question Q3). The early-game slice (commit `0180bf249`) is the proven
foundation: its Tier-2 driver helpers, harness wiring and SURVIVAL.md are reused, not
rewritten.

---

## 1. Why this is the next step (grounded in what exists)

**The steam simulation already exists in Rust** (phase 6 landings):

- Boiler dual role (machine AND fluid node): `factory_rust/src/content/node_defs.rs:227`
  (`machine("factuanti:boiler", MachineType::Boiler)` + `fluid = Some(FluidNodeType::Boiler)`;
  registry tests at :574 and :661).
- Boil loop: `factory_rust/src/sim/mod.rs:735` `tick_boilers` — fuel from the boiler's
  machine input via the `fuel_heat` table (purified AND raw coal, purity-proportional),
  water + heat → temperature → boil (`min(volume, 100)` converted, `BOIL_FUEL_HEAT`
  consumed), cool-down without fuel, reset to water when emptied.
- Fluid network: `factory_rust/src/sim/fluid.rs:308` `FluidGrid::tick` — pumps extract
  water (infinite source, phase 4b — **no water body required**), turbines consume steam
  (≤ 5 units/tick × `eu_per_steam`) and emit EU, `equalize_networks` moves fluid between
  connected nodes.
- EU injection: `factory_rust/src/sim/mod.rs:692` `tick_fluids` — turbine EU into
  `power_grid.set_node_production` per turbine position (registered by `add_fluid_node`),
  `total_eu_produced` feeds the ProducePower milestone.
- Placement wiring: `src/server.cpp:1709`/`:1747` (MEET_ADDNODE / MEET_REMOVENODE →
  `FactoryBridge::onFluidNodePlaced/Removed`, `src/factuanti/factory_bridge.cpp:500/510` →
  `factory_add_fluid_node`/`factory_remove_fluid_node`).

**The progression engine has landed and is now enforced** (F10 enforcement, increment 1,
commit `3054eed51`) — the bullets below record the as-planned pre-enforcement snapshot (the
`#[allow(dead_code)]` staging has since been removed and the gates wired):

- `factory_rust/src/content/progression.rs`: 7 milestones (M0–M6), ceiling rules
  (`tech_ceiling`, `item_unlocked`, `node_placeable`, `recipe_items_unlocked`) — all
  `#[allow(dead_code)]`.
- Node `unlock_tier` mapping landed and stability-tested:
  `factory_rust/src/content/node_defs.rs:322` (`NODE_UNLOCK_TIERS`: tier 0 = chest/belt/
  power_pole; tier 1 = generator_coal, steam_turbine, furnace_mk1, purifier_mk1,
  miner_mk1, boiler, pump, pipe, tank; tier 2 = solar/wind/battery/electric_furnace/
  assembler/mixer/sorters; tier 3 = refinery/enricher).
- Item tiers are real (`GameItem.tier`, `factory_rust/src/content/items.rs:21`).
- `/factuanti_tech` handler staged read-only: `src/server.cpp:3770`.
- Ore discovery raw→base mapping landed (F07 `OreIdentity.base_resource_item`,
  `sim/mod.rs:1957`; `discovered_ores` + M0 check at `:868`/`:918`).

**Recipe ingredients have landed (the 16 chains, `d43fc778c`) but the shape is still fixed
arrays** — F11 wave-1 (vectors + `FluidRequirement` + fail-closed loading + capacity/conservation)
is the remaining content gap:

- `factory_rust/src/sim/recipe.rs:34` — `Recipe { inputs: [RecipeSlot; 4], outputs:
  [RecipeSlot; 4], time_ticks, machine_type }` (fixed arrays, no `FluidRequirement`).
- `factory_rust/src/sim/machine.rs:270` `tick_process` (hint-only) + C++
  `FactoryBridge::applyCycleComplete` bounded mirror — the 11b §2 replacement targets.
- Simplified chains to REPLACE (11b §2 evidence): steel without coal, cement/concrete
  without aggregate/water, solar from glass alone, circuit board from a wafer alone,
  processor from wafers alone, advanced circuit from a processor alone.

**What WP6 still owes (real-path proofs, 11a F09 + roadmap §8.2 Phase 6):** boiler through
the real `MEET_ADDNODE` (exactly one machine + one fluid node, idempotent metadata, coal
consumed in game), real craft-action veto, node-backed ID round-trips through the real
adapter, drill targeting / formspec sync / `applyCycleComplete` with raw ore + gangue,
F09 Tier-2/3 rows, and the SURVIVAL.md steam section + human run.

**The early-game slice proved the substrate this wave reuses** (`0180bf249`): the
`survival_bootstrap` / `survival_automation` Tier-2 scenarios (hand-dig, craft grid,
purifier + furnace, miner/belt), the harness second-server wiring, and the driver helpers
(`digNodeAt` with stone accounting, `mineOreNode` grade probing, `escapeSideways`,
`fallPredictAndDeclare`, `craftItem`, stack-layout search, downward-pitch declaration).

---

## 2. The target gameplay loop (what the player experiences)

Continuation of SURVIVAL.md M1–M5 (already shipped): the new milestones are

- **M6 — Steam age (the slice's acceptance):** place a pump (infinite water source), pipe
  it to a boiler, fuel the boiler with coal, boil water → steam, pipe the steam to a steam
  turbine, and watch the turbine inject EU into the power grid — then power a machine
  (e.g. the furnace_mk1) with turbine EU alone.
- **Gating narrative (F10):** a fresh player can only place chest/belt/power_pole (tier 0).
  Mining coal fires **M0** (DiscoverOre) → ceiling 1 → the whole tier-1 set becomes
  placeable/craftable (furnace, generator, purifier, miner, boiler, pump, pipe, tank,
  turbine) and raw iron/copper/limestone unlock. Building the steam turbine fires **M1** →
  ceiling 2 (solar/wind/battery/electric machines/mixer/logistics). **M2** (10 000 committed
  EU) completes the steam-era accounting. Locked crafts/placements/recipes are refused
  server-side before any mutation.
- **Survival steam chain (F11 wave 1):** the turbine costs steel — steel is now the
  documented recipe (`iron_ingot ×2 + coal ×1`, furnace 120t / electric furnace 60t), so the
  no-`/give` path is: mine iron + coal → smelt ingots → steel → turbine parts → steam EU.

---

## 3. Scope decisions (honest, for a fast AND reliable wave)

1. **F11 = wave 1 only** (roadmap §5 WP5): vector recipes + the fixed `FluidRequirement`
   format + the item-only chains of the 11b §2 table. **Fluid-consuming recipes stay
   executable-from wave 3 (F21)** per F11's own wave definition — so cement/concrete
   (Water 10) are content-valid and rule-enforced (both aggregate variants exist; no
   aggregate-less or waterless recipe can be registered) but NOT yet executable. The §8.2
   Phase 6 line "Concrete works with documented aggregate and fluid rules" is then satisfied
   at the content/rule level; its fluid execution is deferred with F21. **Flagged as open
   question Q1** — the reviewer may instead pull minimal mixer-water execution forward.
2. **Two-track steam acceptance** (the early-game pattern): a `steam_slice` mechanics
   scenario (Tier-2 convention — `/give` for the steam machines, like `survival_automation`
   does) proves boiler/pump/pipe/turbine/EU mechanics over the real protocol; a
   `steam_survival` scenario proves the FULL no-`/give` acquisition→steam-EU path (the WP6
   acceptance line). Mechanics first (fast iteration), survival second (real acceptance).
3. **Enforcement lands Rust-decides / C++-applies**: every unlock decision is a Rust rule
   (U1/U2/U3/M1 single functions); the C++ adapter only applies the actual decision through
   native CAS/prediction/stock packets (11b §1 step 4). No C++ unlock parser or table.
4. **The landed early-game scenarios must keep passing under enforcement** (regression
   gate): the bootstrap already mines coal before any Tier-1 craft (phase-1 exit requires
   `coalMined()`; phase-2 crafts after) — compatible with M0-gating — but iron mined before
   M0 drops raw items (mining is ungated) while its recipes stay locked until ceiling 1.
   Increment 1 re-runs `survival_bootstrap` + `survival_automation` with enforcement ON.
5. **Deferred (documented, not silently dropped):** node→stone transition and the
   two-miner test (F07 remainders, blocked on the deposit-model decision), F16 art/state
   work, F12–F19 (later waves), the plan-13 engine persistence rewrite (separate track).

---

## 4. Implementation increments (execute in order, persist through each)

### Increment 0 — grounding spike: `steam_slice` — LANDED

The `steam_slice` scenario (fresh v6 world; M0 fired by a real coal dig; the
pump→boiler→turbine→EU→purifier chain over the real protocol) runs and PASSes. The gap it
exposed — the boiler boil burn hint was dropped by the generation gate together with the
stale ticks, freezing the native fuel accounting — is fixed (the hint rides the public
delta queue; the no-op inventory sync no longer bumps the generation). Full spec removed
per the WP2/WP3 convention; the record lives in git history and roadmap §3.3.

### Increment 1 — F10 enforcement (guide 11b §1, ordered steps 1–8) — LANDED

U1/U2/U3/M1 are the single explicit Rust decision functions (old unlock lists deleted);
placement, craft, recipe-selection and inventory edits are server-enforced against the
ceiling before any mutation; production/milestone accounting rides the actual batch results
(never hints); `/factuanti_tech` is live through the F02 transport; the node-backed item
tiers mirror `unlock_tier` (the craft-gate gap the `f10_gates` spike caught — node-backed
items had a hardcoded tier 0, so locked machines crafted at ceiling 0). Verification:
`f10_gates` (locked placement+craft refused at ceiling 0 → M0 by a real coal dig → both
succeed), `cycle`, `spike` and the survival re-run green; cargo gates green (377 tests).
Commit `3054eed51`. Full spec removed per the WP2/WP3 convention; the record lives in git
history and roadmap §3.3.

### Increment 2 — F11 wave 1 (guide 11b §2)

- **Format:** `Recipe` → vector `inputs`/`outputs` + `fluid_requirements:
  Vec<FluidRequirement>` + stable `id: u16` (never positional) + `time_ticks > 0`;
  `FluidRequirement { fluid_type, amount > 0 }`. Content loading FAILS CLOSED: unknown
  names/IDs, zero counts, duplicate IDs, invalid machine/type combinations are explicit
  load errors (no empty-slot fallback, no unknown-ID 99 stack limit, no `.min(limit)`
  clamps — delete them: `find_output_slot`/`produce_to_output` WIP hints included).
- **Content:** install the exact 11b §2 production table (16 chains: lime, cement,
  concrete ×2 aggregates, steel ×2 machines, glass, silicon, wafers, solar panel, circuit
  board, processor, gold wire, advanced circuit, copper plate, electric motor), REPLACING
  the simplified recipes (not leaving bypasses). Existing purification/smelting/rocket-part
  recipes move under the same vector/capacity rules. Existing published recipe IDs stay
  stable; new recipes append new IDs.
- **Capacity:** checked against the ACTUAL target native lists (aggregating repeated item
  IDs, simulating all outputs together) — not a fixed 4×4 assumption.
- **Cycle-commit contract (11b §2):** dry-run poststates + the deterministic outcome order
  `NoInput` (reset progress 0) > `NoPower` (hold) > `NoFluid` (hold at time_ticks) >
  `OutputFull` (hold at time_ticks); nothing consumed/created unless the full poststate is
  approved; the single `factory_batch_prepare_locked`/`commit_locked` boundary (F04/F08) —
  no second executor; `applyCycleComplete`'s bounded mirror is deleted/migrated in the same
  change.
- **Wave-1 executability:** item-only recipes execute; nonempty `fluid_requirements` are
  content-valid but NOT executable (never a waterless fallback) until F21/wave 3.
- **Tests:** conservation per chain; capacity refusals; outcome-order matrix; content-load
  fail-closed cases; ID stability; the two concrete aggregate variants mutually exclusive.
- **Done:** every 11b §2 done-criteria checkbox executed with recorded evidence; cargo
  gates green; the early-game + steam scenarios still PASS (recipe changes must not break
  purifier/furnace/steel paths used by them).

### Increment 3 — WP6 real-path proofs (roadmap §5 WP6 scope)

- **Boiler through the real MEET_ADDNODE:** placing `factuanti:boiler` in a live world
  registers EXACTLY ONE machine + ONE fluid node (idempotent metadata — re-placement,
  chunk reload, and duplicate-event safety); coal fed through the formspec is consumed in
  game (boil observed via fluid metadata + fuel decrement).
- **Real craft-action veto proof:** a locked craft attempt is refused server-side with no
  mutation (stock refusal/prediction repair observed by the driver).
- **Node-backed ID round-trips:** every unified node-backed ID exercised through the real
  server adapter (F03 row extension).
- **Drill/formspec/cycle with raw ore + gangue:** `applyCycleComplete`-equivalent actual
  results through the real bridge (the early-game scenarios already exercise purifier +
  furnace cycles — formalize the rows: purity display, gangue output, formspec sync).
- **Each proof is a recorded Tier-2 driver line or C++ integration row** — never a direct
  Rust call alone (11a F09 evidence rules).
- **Done:** every WP6 real-path bullet has executed evidence; 11b §1/§2 done criteria all
  checked; harness green.

### Increment 4 — F09 Tier-2 rows + the steam-EU scenarios

- **`steam_slice` (mechanics, /give machines):** the increment-0 spike hardened into a
  recorded scenario: M0 by real coal dig → tier-1 placements allowed → pump/pipe/boiler/
  turbine built → boiler fuelled → steam observed → turbine EU powers a machine → M1 fires
  (turbine built) → `/factuanti_tech` reflects the state.
- **`steam_survival` (the WP6 acceptance line, NO /give):** full chain on a fresh v6 world
  using the proven helpers: mine stone/coal/iron/copper (+ limestone/silica/silver as the
  chain requires) → purify/smelt → craft plates/gears/steel → craft ALL steam machines
  (boiler, pump, pipe, turbine — "every required machine has a survival acquisition path")
  → place → fuel → steam → EU → power a machine → assert: no admin items used (the driver
  records the privilege-free contract), milestone fires, conservation holds (coal consumed
  by the boil, steam→EU accounted, machine output = recipe output).
- **F04 step-2 capacity proofs (WP2 remainder):** full-chest backpressure, partial
  capacity, full/nearly-full output stacks never destroy input or truncate output — through
  the real bridge/stock-client path (the drained-batch revalidation of reservations).
- **Acceptance-matrix rows (11a F09):** fill/hold cycle, drag mid-cycle, chest-through-
  belt, edit-during-production — each a recorded driver scenario.
- **Journal/crash-point rows:** milestone-transition crash points per 11b §1 tests — to the
  extent the landed plan-12 harness provides the crash-injection scaffolding (open question
  Q3); otherwise land the Rust-side transition tests and mark the crash rows as riding that
  harness.
- **Done:** all rows recorded in `tests/factuanti_e2e_results.log`; harness green with the
  new scenarios wired into `util/test_factuanti_e2e.sh` (second-server pattern, fresh v6
  world per run).

### Increment 5 — SURVIVAL.md steam section + human Tier-3 run (acceptance)

- **Guide:** extend `games/factuanti/SURVIVAL.md` with the steam-age milestones (M6+):
  exact placement geometry (pump anywhere — infinite source; pipe runs; boiler fuel side),
  the gating narrative (what unlocks when), the steam-EU acceptance run checklist, and the
  F11 recipe table for the steel/concrete chains. Keep the §5 known-limits honest (add any
  new ones the increments find).
- **Human run (increment-4-style acceptance):** the user plays the steam slice following
  the guide; record the run (build/commit hash + logs, per 11a Tier-3 rules). Any friction →
  a fix-forward increment.
- **Done:** the guide matches the shipped build; the recorded human run closes WP6's
  "stock-client player reaches steam EU without /give, creative or direct FFI".

---

## 5. Verification gates (cumulative — every increment, then final)

- **Rust:** `cargo fmt` / `cargo build --all-targets` / `cargo clippy` (0 warnings) /
  `cargo test` / `cargo audit` green after every increment.
- **C++:** `factuantiserver` + `factuanti_e2e_driver` + `factuanti` build with zero NEW
  warnings (the pre-existing engine-header false positives are unchanged).
- **Harness:** `util/test_factuanti_e2e.sh` full run green — spike, cycle,
  survival_bootstrap, survival_automation (regression under enforcement), steam_slice,
  steam_survival, capacity/matrix rows — all recorded in
  `tests/factuanti_e2e_results.log`.
- **Guides:** every 11b §1 (F10) and §2 (F11) done-criteria checkbox executed with
  recorded evidence; roadmap §3/§4/§5 status lines updated in the same change (§8.1 rule);
  §8.2 Phase 6 checklist marked item-by-item (including the deferred concrete-execution
  line, Q1).
- **No stock-client/protocol/Lua change** (11a rule) — asserted by the release-symbol audit
  (scenario code absent from production binaries).

---

## 6. Out of scope (later waves — do NOT pull in)

- F21 type-safe fluid API + fluid-consuming recipe execution + oil content (wave 3 / 11c);
  refinery/fuel-filler behavior.
- F12 inserters/underground, F13 modules, F14 valves/power config, F16 depletion art/
  machine states, F17 stats/HUD, F24 logistic network (WP8).
- F18 reactor / F19 rocket (WP9); F15 exploration mapgen, F20/F21 oil fields, F22 gangue
  terrain, F23 scanner, F25 weather (WP7).
- F07 remainders: node→stone transition, the two-miner-one-deposit test (blocked on the
  deposit-model decision), F16 drill stages.
- B3 `stack_max` consistency (deferred; does not block this wave).
- Any client/protocol/Lua change.

---

## 7. Open questions for review

- **Q1 — Concrete executability vs the §8.2 Phase 6 line.** F11's own wave definition puts
  fluid-consuming recipes in wave 3 (after F21), so cement/concrete (Water 10) are
  content-valid but not executable in this wave. The Phase 6 checklist line "Concrete works
  with documented aggregate and fluid rules" is then satisfied at content/rule level only.
  Recommendation: accept the deferral (mark the line partially-satisfied in the roadmap,
  closed by F21); alternative: pull forward a minimal mixer-water execution now (extra
  scope + rework risk against F21's design).
- **Q2 — Gating order for the landed bootstrap.** With U1 enforcement, raw iron recipes
  lock until M0 (coal discovery). The bootstrap mines coal before crafting (compatible),
  but may drop raw iron before M0 (mining ungated — items unusable until ceiling 1).
  Recommendation: keep mining ungated (F07 owns deposits; M0 must fire FROM real digs) and
  adapt the driver only if a regression shows a lock breaking a loop.
- **Q3 — Journal/crash-point rows vs plan 12.** The F10 exactly-once milestone crash matrix
  (11b §1) needs crash-injection scaffolding; plan 12 (LANDED) built the storage
  harness. Recommendation: land the Rust-side transition tests in increment 1/4 and let the
  full crash matrix ride the plan-12 harness — confirm the split.
- **Q4 — `steam_survival` material budget.** The no-/give steam chain needs copper +
  limestone/silica/silver rows? (turbine = plates+gears+steel; steel = ingots+coal). The
  scenario mines what the recipes need — confirm the target recipe set (F11 table) is the
  acquisition contract, no extra chains.

---

## 8. Known pitfalls (early-game lessons that apply directly here)

1. **Formspec submits validate against the peer's LAST-SHOWN formspec**
   (`handleCommand_InventoryFields`) — re-open (`interactUseAt`) a machine's formspec right
   before its recipe submit; the boiler fuel load and every recipe selection follow this.
2. **Machine-output ejection prefers the first accepting neighbour**
   (`EJECT_OFFSETS` order `[+X,-X,+Z,-Z,+Y,-Y]`) — a coal generator beside a coal miner
   eats the ore as fuel; the automation scenario places the generator ABOVE the miner.
   Steam-slice geometry: keep fuel consumers out of the eject path.
3. **Native-node digs/punches must route past the Lua fallback** (landed fix —
   `serverpackethandler.cpp`): any NEW Factuanti interaction path must keep that routing;
   the builtin `core.node_dig` removes nodes and bypasses the batch codecs.
4. **The server culls block sends outside the camera sight cone** — the driver declares a
   downward pitch (`m_pitch = 9000`) while digging/descending; steam-slice placement needs
   the same visibility discipline.
5. **`PLAYERPOS` rides the unreliable channel** — fall/escape declarations are sent twice;
   a lost declaration desynchronises server position from the mirror (reach-check failures).
6. **Batch meta values use the full 32-byte buffer** (the 16-byte clamp broke
   `ore_type`) — any new meta field (fluid state, milestone counters) respects the buffer.
7. **Craft-grid shapeless matches are PER SLOT and ties resolve by LAST registration** —
   F11 installs the 16-chain table with unique input multisets (the Tier-1 collision fix
   pattern: chest 4 / purifier 6 / pipe 2 plates stays).
8. **Belt facedir comes from the player's aim** (`placementParam2`) — steam-slice pipe runs
   are nodes (no facedir), but any belt-adjacent proof respects the prediction formula.
9. **Ore deposits are KEPT nodes** (F07) — escape maneuvers handle shaft blockage; the
   steam scenarios reuse `escapeSideways`.
10. **Stone/conservation accounting counts EVERY dig** (`m_stone_dug` in `digNodeAt`) —
    new scenarios keep the single-counter invariant (join + dug = left + consumed).

---

## 9. Source-grounding appendix

| Claim | Grounding |
|---|---|
| Boiler dual role (machine + fluid node) | `factory_rust/src/content/node_defs.rs:227`, tests :574/:661 |
| Boil loop (fuel table, raw variants, BOIL_FUEL_HEAT) | `factory_rust/src/sim/mod.rs:735` `tick_boilers` |
| Fluid network tick (pumps infinite source, turbines, equalisation) | `factory_rust/src/sim/fluid.rs:308` |
| Turbine EU → power grid injection | `factory_rust/src/sim/mod.rs:692` `tick_fluids` |
| Fluid placement hooks (MEET_ADDNODE/REMOVENODE) | `src/server.cpp:1709/:1747`, `src/factuanti/factory_bridge.cpp:500/:510` |
| F10 rule engine (staged): ceilings, U1/U2/U3, milestones M0–M6 | `factory_rust/src/content/progression.rs` |
| Node unlock_tier mapping (23 nodes) + stability test | `factory_rust/src/content/node_defs.rs:322`, test `:706`/`:739` |
| Item tiers | `factory_rust/src/content/items.rs:21` |
| `/factuanti_tech` staged handler | `src/server.cpp:3770` |
| Ore discovery raw→base mapping | `factory_rust/src/sim/mod.rs:1957`, `:868`, `:918` |
| Current recipe shape (4-slot arrays) | `factory_rust/src/sim/recipe.rs:34` |
| Hint-only cycle worker | `factory_rust/src/sim/machine.rs:270` |
| Registry placeability bridge | `factory_rust/src/ffi.rs:1008`, `src/factuanti/placement.cpp:95` |
| F10/F11 full specs (rules, tables, steps, done criteria) | `.kilo/plans/factuanti-11b-implementation-content.md` §1 (F10), §2 (F11) |
| WP5/WP6 scope + §8.2 Phase 6 checklist | `.kilo/plans/factuanti-roadmap.md` §5, §8.2 |
| F09 Tier-2/Tier-3 evidence rules | `.kilo/plans/factuanti-11a-implementation-foundation.md` F09 §6/§9 |
| Early-game foundation (helpers, harness, guide) | commit `0180bf249`, `games/factuanti/SURVIVAL.md`, `src/test/factuanti_e2e_driver.cpp` |
| Ejection order (generator-above-miner rule) | `factory_rust/src/sim/belt.rs` `EJECT_OFFSETS` |
| Storage convergence track (LANDED; plans 12/13/14 deleted — record: roadmap §3.3, commits `4b126e53f` + `3639e438f`) | `factory_rust/src/world_storage/`, `src/factuanti/factory_world_persistence.h` |