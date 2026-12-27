# Factuanti — Steam-EU vertical slice (WP5 + WP6): REMAINING scope

**Status:** increments 0–1 **LANDED** (grounding spike `steam_slice` + F10 enforcement; record in git history, commit `3054eed51`, and roadmap §3.3). **Increment 2's Rust core LANDED uncommitted** (vector recipes + `FluidRequirement` + fail-closed loading + capacity/conservation + cycle-commit contract + consolidated machine states — landing record under increment 2). **Remaining: increment 2's C++ adapter + stock-client proofs, then increments 3–5** (F11 wave-1, WP6 real-path proofs, F09 Tier-2 rows + steam scenarios, SURVIVAL.md steam section).

**Goal:** land the roadmap's next big playable wave: **WP5 (F10 enforced unlocks + F11 wave-1 recipes)** and **WP6 (survival vertical-slice acceptance)** so that a stock-client survival player reaches **steam EU** — pump → boiler (coal + water → steam) → steam turbine → power-grid EU → machines — with no `/give`, no creative and no direct FFI, under server-enforced progression. This completes the first half of the §1 vision ("coal discovery → steam → electricity") and unblocks WP7+.

**Sequencing note:** this wave is **independent of the storage convergence** — that track has LANDED (roadmap §3.3). The early-game slice (commit `0180bf249`) is the proven foundation: its Tier-2 driver helpers, harness wiring and SURVIVAL.md are reused, not rewritten.

---

## 1. What exists (grounding)

**The steam simulation already exists in Rust** (phase 6 landings):

- Boiler dual role (machine AND fluid node): `factory_rust/src/content/node_defs.rs:227` (`machine("factuanti:boiler", MachineType::Boiler)` + `fluid = Some(FluidNodeType::Boiler)`).
- Boil loop: `factory_rust/src/sim/mod.rs:735` `tick_boilers` — fuel from the boiler's machine input via the `fuel_heat` table, water + heat → temperature → boil, cool-down without fuel.
- Fluid network: `factory_rust/src/sim/fluid.rs:308` `FluidGrid::tick` — pumps extract water, turbines consume steam (≤ 5 units/tick × `eu_per_steam`) and emit EU, `equalize_networks` moves fluid between connected nodes.
- EU injection: `factory_rust/src/sim/mod.rs:692` `tick_fluids` — turbine EU into `power_grid.set_node_production` per turbine position.
- Placement wiring: `src/server.cpp:1709`/`:1747` (MEET_ADDNODE / MEET_REMOVENODE → `FactoryBridge::onFluidNodePlaced/Removed`).

**The progression engine has landed and is now enforced** (F10 enforcement, increment 1, commit `3054eed51`):

- `factory_rust/src/content/progression.rs`: 7 milestones (M0–M6), ceiling rules (`tech_ceiling`, `item_unlocked`, `node_placeable`, `recipe_items_unlocked`).
- Node `unlock_tier` mapping landed and stability-tested: `factory_rust/src/content/node_defs.rs:322` (`NODE_UNLOCK_TIERS`).
- Item tiers are real (`GameItem.tier`, `factory_rust/src/content/items.rs:21`).
- `/factuanti_tech` handler live: `src/server.cpp:3770`.

**Recipe ingredients have landed (the 16 chains, `d43fc778c`) but the shape is still fixed arrays** — F11 wave-1 (vectors + `FluidRequirement` + fail-closed loading + capacity/conservation) is the remaining content gap:

- `factory_rust/src/sim/recipe.rs:34` — `Recipe { inputs: [RecipeSlot; 4], outputs: [RecipeSlot; 4], time_ticks, machine_type }` (fixed arrays, no `FluidRequirement`).
- Simplified chains to REPLACE: steel without coal, cement/concrete without aggregate/water, solar from glass alone, circuit board from a wafer alone, processor from wafers alone, advanced circuit from a processor alone.

**What WP6 still owes (real-path proofs):** boiler through the real `MEET_ADDNODE` (exactly one machine + one fluid node, idempotent metadata, coal consumed in game), real craft-action veto, node-backed ID round-trips through the real adapter, drill targeting / formspec sync / `applyCycleComplete` with raw ore + gangue, F09 Tier-2/3 rows, and the SURVIVAL.md steam section + human run.

---

## 2. The target gameplay loop (what the player experiences)

Continuation of SURVIVAL.md M1–M5 (already shipped): the new milestones are

- **M6 — Steam age (the slice's acceptance):** place a pump (infinite water source), pipe it to a boiler, fuel the boiler with coal, boil water → steam, pipe the steam to a steam turbine, and watch the turbine inject EU into the power grid — then power a machine (e.g. the furnace_mk1) with turbine EU alone.
- **Gating narrative (F10):** a fresh player can only place chest/belt/power_pole (tier 0). Mining coal fires **M0** (DiscoverOre) → ceiling 1 → the whole tier-1 set becomes placeable/craftable. Building the steam turbine fires **M1** → ceiling 2. **M2** (10 000 committed EU) completes the steam-era accounting. Locked crafts/placements/recipes are refused server-side before any mutation.
- **Survival steam chain (F11 wave 1):** the turbine costs steel — steel is now the documented recipe (`iron_ingot ×2 + coal ×1`, furnace 120t / electric furnace 60t), so the no-`/give` path is: mine iron + coal → smelt ingots → steel → turbine parts → steam EU.

---

## 3. Scope decisions (honest, for a fast AND reliable wave)

1. **F11 = wave 1 only** (roadmap §5 WP5): vector recipes + the fixed `FluidRequirement` format + the item-only chains of the 11b §2 table. **Fluid-consuming recipes stay executable-from wave 3 (F21)** per F11's own wave definition — so cement/concrete (Water 10) are content-valid and rule-enforced but NOT yet executable. **Flagged as open question Q1** — the reviewer may instead pull minimal mixer-water execution forward.
2. **Two-track steam acceptance** (the early-game pattern): a `steam_slice` mechanics scenario (Tier-2 convention — `/give` for the steam machines) proves boiler/pump/pipe/turbine/EU mechanics over the real protocol; a `steam_survival` scenario proves the FULL no-`/give` acquisition→steam-EU path (the WP6 acceptance line). Mechanics first, survival second.
3. **Enforcement lands Rust-decides / C++-applies**: every unlock decision is a Rust rule (U1/U2/U3/M1 single functions); the C++ adapter only applies the actual decision through native CAS/prediction/stock packets.
4. **The landed early-game scenarios must keep passing under enforcement** (regression gate): the bootstrap already mines coal before any Tier-1 craft — compatible with M0-gating — but iron mined before M0 drops raw items (mining is ungated) while its recipes stay locked until ceiling 1.
5. **Deferred (documented, not silently dropped):** node→stone transition and the two-miner test (F07 remainders, blocked on the deposit-model decision), F16 art/state work, F12–F19 (later waves).

---

## 4. Implementation increments (execute in order, persist through each)

### Increment 2 — F11 wave 1 (guide 11b §2)

**Landing record (Rust core, uncommitted, 2026-12-27):**

- **Format** (`sim/recipe.rs`): `Recipe` = vector `inputs`/`outputs` + `fluid_requirements: Vec<FluidRequirement>` + stable `u16 id` + positive `time_ticks`. The temporary 4×4 `CyclePayload` stays a bounded adapter: `payload_inputs`/`payload_outputs` return `None` (typed rejection, never truncation) for oversized recipes.
- **Fail-closed loading** (`content/recipes.rs`): a `RecipeSpec` table in registration order (published ids stay stable); unknown item names, zero counts, unknown fluid names, zero fluid amounts, zero cycle times, empty input/output lists and invalid machine types are explicit load errors — no empty-slot fallback, no skipped recipe, no fabricated stack limit.
- **Content**: the exact 11b §2 16-chain table (ingredients already correct since `d43fc778c`); cement + both concrete variants carry `Water 10`; no aggregate-less or waterless concrete bypass remains.
- **Capacity / conservation** (`sim/machine.rs`): `inputs_satisfied` (aggregated item ids) and `reserve_outputs` (aggregated outputs, count-aware, registry ceilings, refusal — no clamp, no fabricated limit) anywhere in the cycle path; the drained batch revalidates against the ACTUAL native lists at commit.
- **Cycle-commit contract**: `tick_process` order = missing items (reset progress to 0) > NoPower hold > ready evaluation; `ready_evaluate` = fluid executability > payload bound > output capacity, each hold keeping progress exactly at `time_ticks` (a held machine never advances: no silent clamp-back, no delta spam). `dry_run_cycle` revalidates at commit with the ordered statuses (`OP_STATUS_REFUSED_NO_POWER = 6` added); a NoInput refusal resets the machine through the batch record (progress 0, NoInput, inventories untouched); the miner keeps its F07 power gate.
- **Design decision (user, 2026-12-27)**: `MachineState` carries no per-resource state — a missing fluid folds into `NoInput` (the state is the coarse operational status); the *reason* lives in the cycle-decision status (`OP_STATUS_REFUSED_NO_FLUID` vs `NO_INPUT`) and the hold semantics. Recipes keep typed `fluid_requirements`: fluids are never item slots (F11 non-goal; F03 owns item identity, F21 owns fluid typing).
- **Wave-1 executability**: fluid recipes hold (NoInput state at `time_ticks`, dry-run `NO_FLUID`), never run waterless; execution arrives with F21 / wave 3.
- **Tests**: `sim/recipe_tests.rs` (9 cases: id stability, fail-closed loading, watered mutually-exclusive concrete variants, executability + payload bounds, aggregated capacity refusals, aggregated input checks, outcome order NoInput-beats-power + progress reset, NoPower hold, NoFluid/OutputFull holds at `time_ticks`, applied-cycle conservation); suite 392 green; cargo gates + C++ build green; harness spike/cycle/bootstrap/automation PASS.
- **Real-bridge proof (uncommitted, 2026-12-27)**: driver scenario `f11_chains` (`src/test/factuanti_e2e_driver.cpp`, wired into `util/test_factuanti_e2e.sh` as its own fresh-v6-world server section, `FACTUANTI_SKIP_F11=1` skips it): M0/M1/M3 earned by real actions (coal dig, turbine build, solar build), the steel cycle through a furnace-over-generator stack with exact conservation, the wafer + circuit-board assembler cycles, the gold-wire cycle, all through placement confirmations, formspec submits, inventory moves and the node-meta journal — never a direct Rust call. Recorded row: `steel_conserved=1 wafers=2 circuits=1 gold_wire=2 milestones=M0,M1,M3` (PASS).
- **Follow-ups filed from the proof run**: (a) the solar-panel / processor / advanced-circuit production rows stall when the recipe is switched after two assembler cycles (driver-side recipe-switch/sync investigation; the Rust unit tests cover the recipe semantics); (b) the concrete watered-hold rows over an e2e recipe switch (stone hold, wrong-aggregate reset, gangue hold) are unstable in the driver sequence — the hold semantics themselves are proven deterministically by `sim/recipe_tests.rs`.
- **Remaining for increment 2** (11b §2 Done criteria): the two follow-up rows above plus the journal/crash-point matrix (plan-12 harness, Q3) with increments 3–4.

- **Format:** `Recipe` → vector `inputs`/`outputs` + `fluid_requirements: Vec<FluidRequirement>` + stable `id: u16` (never positional) + `time_ticks > 0`; `FluidRequirement { fluid_type, amount > 0 }`. Content loading FAILS CLOSED: unknown names/IDs, zero counts, duplicate IDs, invalid machine/type combinations are explicit load errors (no empty-slot fallback, no unknown-ID 99 stack limit, no `.min(limit)` clamps — delete them: `find_output_slot`/`produce_to_output` WIP hints included).
- **Content:** install the exact 11b §2 production table (16 chains: lime, cement, concrete ×2 aggregates, steel ×2 machines, glass, silicon, wafers, solar panel, circuit board, processor, gold wire, advanced circuit, copper plate, electric motor), REPLACING the simplified recipes (not leaving bypasses). Existing purification/smelting/rocket-part recipes move under the same vector/capacity rules. Existing published recipe IDs stay stable; new recipes append new IDs.
- **Capacity:** checked against the ACTUAL target native lists (aggregating repeated item IDs, simulating all outputs together) — not a fixed 4×4 assumption.
- **Cycle-commit contract (11b §2):** dry-run poststates + the deterministic outcome order `NoInput` (reset progress 0) > `NoPower` (hold) > `NoFluid` (hold at time_ticks) > `OutputFull` (hold at time_ticks); nothing consumed/created unless the full poststate is approved; the single `factory_batch_prepare_locked`/`commit_locked` boundary (F04/F08) — no second executor; `applyCycleComplete`'s bounded mirror is deleted/migrated in the same change.
- **Wave-1 executability:** item-only recipes execute; nonempty `fluid_requirements` are content-valid but NOT executable (never a waterless fallback) until F21/wave 3.
- **Tests:** conservation per chain; capacity refusals; outcome-order matrix; content-load fail-closed cases; ID stability; the two concrete aggregate variants mutually exclusive.
- **Done:** every 11b §2 done-criteria checkbox executed with recorded evidence; cargo gates green; the early-game + steam scenarios still PASS (recipe changes must not break purifier/furnace/steel paths used by them).

### Increment 3 — WP6 real-path proofs (roadmap §5 WP6 scope)

- **Boiler through the real MEET_ADDNODE:** placing `factuanti:boiler` in a live world registers EXACTLY ONE machine + ONE fluid node (idempotent metadata — re-placement, chunk reload, and duplicate-event safety); coal fed through the formspec is consumed in game (boil observed via fluid metadata + fuel decrement).
- **Real craft-action veto proof:** a locked craft attempt is refused server-side with no mutation (stock refusal/prediction repair observed by the driver).
- **Node-backed ID round-trips:** every unified node-backed ID exercised through the real server adapter (F03 row extension).
- **Drill/formspec/cycle with raw ore + gangue:** `applyCycleComplete`-equivalent actual results through the real bridge (the early-game scenarios already exercise purifier + furnace cycles — formalize the rows: purity display, gangue output, formspec sync).
- **Each proof is a recorded Tier-2 driver line or C++ integration row** — never a direct Rust call alone (11a F09 evidence rules).
- **Done:** every WP6 real-path bullet has executed evidence; 11b §1/§2 done criteria all checked; harness green.

### Increment 4 — F09 Tier-2 rows + the steam-EU scenarios

- **`steam_slice` (mechanics, /give machines):** the increment-0 spike hardened into a recorded scenario: M0 by real coal dig → tier-1 placements allowed → pump/pipe/boiler/turbine built → boiler fuelled → steam observed → turbine EU powers a machine → M1 fires (turbine built) → `/factuanti_tech` reflects the state.
- **`steam_survival` (the WP6 acceptance line, NO /give):** full chain on a fresh v6 world using the proven helpers: mine stone/coal/iron/copper (+ limestone/silica/silver as the chain requires) → purify/smelt → craft plates/gears/steel → craft ALL steam machines (boiler, pump, pipe, turbine) → place → fuel → steam → EU → power a machine → assert: no admin items used (the driver records the privilege-free contract), milestone fires, conservation holds (coal consumed by the boil, steam→EU accounted, machine output = recipe output).
- **F04 step-2 capacity proofs (WP2 remainder):** full-chest backpressure, partial capacity, full/nearly-full output stacks never destroy input or truncate output — through the real bridge/stock-client path (the drained-batch revalidation of reservations).
- **Acceptance-matrix rows (11a F09):** fill/hold cycle, drag mid-cycle, chest-through-belt, edit-during-production — each a recorded driver scenario.
- **Journal/crash-point rows:** milestone-transition crash points per 11b §1 tests — to the extent the landed plan-12 harness provides the crash-injection scaffolding (open question Q3); otherwise land the Rust-side transition tests and mark the crash rows as riding that harness.
- **Done:** all rows recorded in `tests/factuanti_e2e_results.log`; harness green with the new scenarios wired into `util/test_factuanti_e2e.sh` (second-server pattern, fresh v6 world per run).

### Increment 5 — SURVIVAL.md steam section + human Tier-3 run (acceptance)

- **Guide:** extend `games/factuanti/SURVIVAL.md` with the steam-age milestones (M6+): exact placement geometry (pump anywhere — infinite source; pipe runs; boiler fuel side), the gating narrative (what unlocks when), the steam-EU acceptance run checklist, and the F11 recipe table for the steel/concrete chains. Keep the §5 known-limits honest (add any new ones the increments find).
- **Human run (increment-4-style acceptance):** the user plays the steam slice following the guide; record the run (build/commit hash + logs, per 11a Tier-3 rules). Any friction → a fix-forward increment.
- **Done:** the guide matches the shipped build; the recorded human run closes WP6's "stock-client player reaches steam EU without /give, creative or direct FFI".

---

## 5. Verification gates (cumulative — every increment, then final)

- **Rust:** `cargo fmt` / `cargo build --all-targets` / `cargo clippy` (0 warnings) / `cargo test` / `cargo audit` green after every increment.
- **C++:** `factuantiserver` + `factuanti_e2e_driver` + `factuanti` build with zero NEW warnings (the pre-existing engine-header false positives are unchanged).
- **Harness:** `util/test_factuanti_e2e.sh` full run green — spike, cycle, survival_bootstrap, survival_automation (regression under enforcement), steam_slice, steam_survival, capacity/matrix rows — all recorded in `tests/factuanti_e2e_results.log`.
- **Guides:** every 11b §1 (F10) and §2 (F11) done-criteria checkbox executed with recorded evidence; roadmap §3/§4/§5 status lines updated in the same change (§8.1 rule); §8.2 Phase 6 checklist marked item-by-item (including the deferred concrete-execution line, Q1).
- **No stock-client/protocol/Lua change** (11a rule) — asserted by the release-symbol audit (scenario code absent from production binaries).

---

## 6. Out of scope (later waves — do NOT pull in)

- F21 type-safe fluid API + fluid-consuming recipe execution + oil content (wave 3 / 11c); refinery/fuel-filler behavior.
- F12 inserters/underground, F13 modules, F14 valves/power config, F16 depletion art/machine states, F17 stats/HUD, F24 logistic network (WP8).
- F18 reactor / F19 rocket (WP9); F15 exploration mapgen, F20/F21 oil fields, F22 gangue terrain, F23 scanner, F25 weather (WP7).
- F07 remainders: node→stone transition, the two-miner-one-deposit test (blocked on the deposit-model decision), F16 drill stages.
- B3 `stack_max` consistency (deferred; does not block this wave).
- Any client/protocol/Lua change.

---

## 7. Open questions for review

- **Q1 — Concrete executability vs the §8.2 Phase 6 line.** F11's own wave definition puts fluid-consuming recipes in wave 3 (after F21), so cement/concrete (Water 10) are content-valid but not executable in this wave. The Phase 6 checklist line "Concrete works with documented aggregate and fluid rules" is then satisfied at content/rule level only. Recommendation: accept the deferral (mark the line partially-satisfied in the roadmap, closed by F21); alternative: pull forward a minimal mixer-water execution now (extra scope + rework risk against F21's design).
- **Q2 — Gating order for the landed bootstrap.** With U1 enforcement, raw iron recipes lock until M0 (coal discovery). The bootstrap mines coal before crafting (compatible), but may drop raw iron before M0 (mining ungated — items unusable until ceiling 1). Recommendation: keep mining ungated (F07 owns deposits; M0 must fire FROM real digs) and adapt the driver only if a regression shows a lock breaking a loop.
- **Q3 — Journal/crash-point rows vs plan 12.** The F10 exactly-once milestone crash matrix (11b §1) needs crash-injection scaffolding; plan 12 (LANDED) built the storage harness. Recommendation: land the Rust-side transition tests in increment 1/4 and let the full crash matrix ride the plan-12 harness — confirm the split.
- **Q4 — `steam_survival` material budget.** The no-/give steam chain needs copper + limestone/silica/silver rows? (turbine = plates+gears+steel; steel = ingots+coal). The scenario mines what the recipes need — confirm the target recipe set (F11 table) is the acquisition contract, no extra chains.

---

## 8. Known pitfalls (early-game lessons that apply directly here)

1. **Formspec submits validate against the peer's LAST-SHOWN formspec** (`handleCommand_InventoryFields`) — re-open (`interactUseAt`) a machine's formspec right before its recipe submit; the boiler fuel load and every recipe selection follow this.
2. **Machine-output ejection prefers the first accepting neighbour** (`EJECT_OFFSETS` order `[+X,-X,+Z,-Z,+Y,-Y]`) — a coal generator beside a coal miner eats the ore as fuel; the automation scenario places the generator ABOVE the miner. Steam-slice geometry: keep fuel consumers out of the eject path.
3. **Native-node digs/punches must route past the Lua fallback** (landed fix — `serverpackethandler.cpp`): any NEW Factuanti interaction path must keep that routing; the builtin `core.node_dig` removes nodes and bypasses the batch codecs.
4. **The server culls block sends outside the camera sight cone** — the driver declares a downward pitch (`m_pitch = 9000`) while digging/descending; steam-slice placement needs the same visibility discipline.
5. **`PLAYERPOS` rides the unreliable channel** — fall/escape declarations are sent twice; a lost declaration desynchronises server position from the mirror (reach-check failures).
6. **Batch meta values use the full 32-byte buffer** (the 16-byte clamp broke `ore_type`) — any new meta field (fluid state, milestone counters) respects the buffer.
7. **Craft-grid shapeless matches are PER SLOT and ties resolve by LAST registration** — F11 installs the 16-chain table with unique input multisets (the Tier-1 collision fix pattern: chest 4 / purifier 6 / pipe 2 plates stays).
8. **Belt facedir comes from the player's aim** (`placementParam2`) — steam-slice pipe runs are nodes (no facedir), but any belt-adjacent proof respects the prediction formula.
9. **Ore deposits are KEPT nodes** (F07) — escape maneuvers handle shaft blockage; the steam scenarios reuse `escapeSideways`.
10. **Stone/conservation accounting counts EVERY dig** (`m_stone_dug` in `digNodeAt`) — new scenarios keep the single-counter invariant (join + dug = left + consumed).

---

## 9. Source-grounding appendix

| Claim | Grounding |
|---|---|
| Boiler dual role (machine + fluid node) | `factory_rust/src/content/node_defs.rs:227`, tests :574/:661 |
| Boil loop (fuel table, raw variants, BOIL_FUEL_HEAT) | `factory_rust/src/sim/mod.rs:735` `tick_boilers` |
| Fluid network tick (pumps infinite source, turbines, equalisation) | `factory_rust/src/sim/fluid.rs:308` |
| Turbine EU → power grid injection | `factory_rust/src/sim/mod.rs:692` `tick_fluids` |
| Fluid placement hooks (MEET_ADDNODE/REMOVENODE) | `src/server.cpp:1709/:1747`, `src/factuanti/factory_bridge.cpp:500/:510` |
| F10 rule engine (landed + enforced) | `factory_rust/src/content/progression.rs` |
| Node unlock_tier mapping (23 nodes) + stability test | `factory_rust/src/content/node_defs.rs:322`, test `:706`/`:739` |
| Item tiers | `factory_rust/src/content/items.rs:21` |
| `/factuanti_tech` live handler | `src/server.cpp:3770` |
| Ore discovery raw→base mapping | `factory_rust/src/sim/mod.rs:1957`, `:868`, `:918` |
| Current recipe shape (4-slot arrays) | `factory_rust/src/sim/recipe.rs:34` |
| Hint-only cycle worker | `factory_rust/src/sim/machine.rs:270` |
| Registry placeability bridge | `factory_rust/src/ffi.rs:1008`, `src/factuanti/placement.cpp:95` |
| F10/F11 full specs (rules, tables, steps, done criteria) | `.kilo/plans/factuanti-11b-implementation-content.md` §1 (F10), §2 (F11) |
| WP5/WP6 scope + §8.2 Phase 6 checklist | `.kilo/plans/factuanti-roadmap.md` §5, §8.2 |
| F09 Tier-2/Tier-3 evidence rules | `.kilo/plans/factuanti-11a-implementation-foundation.md` F09 §6/§9 |
| Early-game foundation (helpers, harness, guide) | commit `0180bf249`, `games/factuanti/SURVIVAL.md`, `src/test/factuanti_e2e_driver.cpp` |
| Ejection order (generator-above-miner rule) | `factory_rust/src/sim/belt.rs` `EJECT_OFFSETS` |
| Storage convergence track (LANDED) | `factory_rust/src/world_storage/`, `src/factuanti/factory_world_persistence.h` |
