# Factuanti — Forested world, wood & tools (early-game content wave)

**Status:** IMPLEMENTED (Phase 1) — 2026-12-27. Forests on the v6 mapgen (tree aliases),
wood + saplings, pickaxe progression (wood/stone/iron, durability), ore gate on every
deposit, wood/charcoal fuel, bootstrap + `SURVIVAL.md` + `survival_bootstrap` reworked
(wood → pickaxe → coal, gate proven, wear observed). Phase 2 (diverse biomes) remains a
separate follow-up decision (§3).

**Post-wave fixes (2026-12-27):**
- water/river water not diggable anymore (`diggable = false` + `dig_immediate = 0` on the
  liquid pods, new `NodeDefPod.diggable` field) — digging a liquid source hung the stock
  client; base-Luanti semantics restored. Water textures regenerated translucent (they
  were opaque near-black RGB with no alpha channel).
- world-storage FFI serialized (`STORAGE_LOCK`): the single rusqlite connection was used
  concurrently by the server thread (block save) and Emerge threads (block load) →
  "RefCell already mutably borrowed" panic/abort.
- e2e harness survival seed pinned to 777 (verified forest-adjacent; random seeds could
  spawn in treeless zones → flaky forest hunt); override via `FACTUANTI_SURVIVAL_SEED`.
- driver fixes: true 3-node interaction reach (was over-estimated 6.5), hotbar compaction
  (hotbar_itemcount = 8; stacks past slot 7 cannot be wielded), seek/chop robustness.

**Goal:** make the world *boisé* (Luanti-style forests), add a wood-based early system and a
tool progression, so the bootstrap becomes **gather wood → craft a wooden pickaxe → mine the
first coal (→ M0 → Tier 1) → machines**. Wood becomes an alternative fuel: consumed ~4× faster
than coal per heat, same EU output.

**Roadmap placement:** a new early-game content wave that reworks the `early-gameplay-v6`
bootstrap (which currently hand-mines coal directly). It does **not** depend on F11/F12; it
consumes the landed F07 dig path, F10 progression (M0), the fuel table and Luanti's native
tool/diggable mechanics.

---

## 1. Locked design decisions (2026-12-27 Q&A)

- **Tools:** full progression — wood → stone → iron pickaxes, with **durability** + per-tier
  mining-speed. (A wooden pickaxe is the first real tool; better ores/tools follow.)
- **Ore gate:** **all ores** (coal, iron, copper, gold, uranium, …) require a pickaxe
  (wooden+). **Stone / dirt / grass stay hand-mineable** — they are the bootstrap resource.
- **World:** Luanti-style biomes — distinct forest biomes with matching tree species.
- **Wood fuel:** low `heat` (≈1 vs coal's 4) → ~4× more wood items per heat ("brûle plus
  vite"), but `EU_PER_FUEL_HEAT` stays 25 → **same generator output (100 EU/tick), faster
  consumption**. (Confirmed by the user: consume more, same power.)

## 2. Grounding — what exists vs what's missing

- **mapgen_v6 already has tree infrastructure**: `treegen.h`, `np_trees`/`np_apple_trees`
  noise, the `MGV6_TREES` flag (`mapgen_v6.cpp:33`) and biome noise `np_biome`. But treegen
  places trees via the hardcoded node names `mapgen_tree` / `mapgen_leaves` / `mapgen_apple`
  (`treegen.cpp:54-56`); Factuanti registers **none** of them → the `Treegen: Mapgen alias
  'mapgen_tree' is invalid!` errors in the server log and a treeless world.
- **v6 treegen is single-species** and v6's biome is simple noise — *not* Luanti's rich
  `mg_biome`/BiomeManager system (distinct biomes + per-biome trees) used by mgv7/mgv5. True
  "diverse biomes" is therefore a bigger mapgen decision (see §3).
- **No tool system**: every node is hand-diggable (`dig_immediate = 2`). Luanti's native tool
  mechanics are available to leverage: `tool_capabilities` (durability wear, `group_caps`
  e.g. `{pickaxe=…}`, `full_punch_interval`), node `digging.ability` (tool-group requirement),
  and the engine `diggable` check (`serverpackethandler.cpp` "not diggable with tool").
- **Fuel table** (`fuel_heat`, `machine.rs:152`): coal grades only; `_ => 0`. Wood is not fuel.
- **Bootstrap** (`games/factuanti/SURVIVAL.md`): hand-mine stone/coal → craft machines
  (furnace 8×, generator 9×, purifier 6×, chest 4× stone). Coal dig → M0 → Tier 1.

## 3. Mapgen approach — THE key decision (phased)

- **Phase 1 — gameplay on v6 (recommended first):** register tree nodes + wire v6 treegen so
  forests appear on the *current* mapgen. Delivers the whole wood/pickaxe/fuel/ore-gate loop
  with minimal world-gen churn. One primary tree species (+ optionally a second/conifer),
  placed by v6 treegen + `np_biome`/`np_trees`. Existing worlds keep working.
- **Phase 2 — diverse biomes (evaluate after Phase 1 ships):** true Luanti-style biomes
  (temperate broadleaf, coniferous taiga, …) via mgv7 or the `mg_biome`/BiomeManager system.
  **Bigger scope**: a mapgen switch changes world-gen, is incompatible with existing worlds and
  the flat/survival test worlds, and re-plumbs ore scatter. Decide *whether* (and when) to
  switch after the gameplay loop is proven on v6.

> Recommendation: ship Phase 1 (forests + wood + tools + fuel + gate) on v6 first — it is the
> playable milestone — then evaluate Phase 2 as a separate world-gen wave. This plan scopes
> Phase 1; Phase 2 is listed as a follow-up decision, not committed work.

## 4. Content & systems (Phase 1)

### 4.1 Trees & wood
- **Tree nodes** (native Rust registration, `src/factuanti/node_registration.cpp`): a trunk
  (`factuanti:tree_trunk` or the `mapgen_tree` name treegen expects), `factuanti:tree_leaves`
  (or `mapgen_leaves`), and a sapling/plant. Trunk dig → `factuanti:wood` (+ chance of sapling);
  leaves → sapling/chance. Hand-diggable (no tool required for wood — it's the bootstrap).
- **treegen wiring**: register the nodes under the names treegen resolves (`mapgen_tree`,
  `mapgen_leaves`, `mapgen_apple` — or adapt `treegen.cpp` to Factuanti names), ensure the
  `trees` spflag is on for the survival/testworld mapgen, and confirm `np_trees` scatters them
  into forested patches. *Verify exact treegen node-name contract during implementation.*
- **Wood item** `factuanti:wood` — the fuel/craft feedstock.

### 4.2 Tools (Luanti-native)
- **Pickaxe items** `factuanti:pickaxe_wood`, `_stone`, `_iron` with `tool_capabilities`:
  `group_caps = {pickaxe = N}` (N = tier), `full_punch_interval`, `max_drop_level`, and
  **durability** (wear per use; broken tool → removed). Crafting: stick-less (no wood-stick
  step unless we add one) — e.g. wood pickaxe = wood + wood (or wood + nothing); stone/iron
  pickaxe scale from stone/iron + wood handles. *Exact recipes tuned in implementation; keep a
  unique input multiset (the `early_game_recipes_have_unique_input_multisets` invariant).*
- **Mining speed**: tool `group_caps.pickaxe` vs node `digging.groups` makes pickaxes faster
  on stone/ore than the hand.

### 4.3 Ore gate (all ores, stone hand-mineable)
- Set each **ore** node's `digging.ability` to require the pickaxe group (e.g.
  `{pickaxe = 1}`) so a bare hand (or a wood-only hand) cannot mine ore — the engine `diggable`
  check refuses ("not diggable with tool"). **Stone/dirt/grass keep no ability requirement**
  (hand-mineable). *Ore nodes are registered in `src/factuanti/ore_registration.cpp` /
  `node_registration.cpp`; add the ability there.*
- The wooden pickaxe (lowest tier) satisfies the gate → mines the first coal → M0.

### 4.4 Wood fuel
- `fuel_heat(factuanti:wood) = 1` (≈4× coal's consumption per heat; `EU_PER_FUEL_HEAT`
  unchanged → same 100 EU/tick). Optional **charcoal** (`factuanti:charcoal`, furnace recipe
  wood→charcoal) at heat 2 as a refined wood fuel. The generator/boiler already burn any fuel
  with heat > 0 via `energy_burn_plan` — no engine change beyond the table entry.

### 4.5 Bootstrap & guide
- New loop: spawn → hand-mine stone (machines) + chop trees (wood) → craft wood pickaxe →
  mine coal (gate opens) → M0 → craft Tier-1 machines → smelt. Update `SURVIVAL.md` + the
  `survival_bootstrap` driver scenario to the wood→pickaxe→coal ordering.

## 5. Ordered implementation steps (Phase 1)

1. **Tree nodes + wood item** (native registration; hand-diggable; drops). Cargo gates green.
2. **treegen wiring** — register under treegen's expected names (or adapt treegen), enable the
   `trees` flag for the survival/testworld mapgen; confirm forests appear (a fresh v6 world has
   trees; the `Mapgen alias invalid` errors disappear).
3. **Pickaxe items + recipes** (wood/stone/iron, `tool_capabilities`, durability). Unique
   input multisets.
4. **Ore gate** — `digging.ability = pickaxe` on ore nodes; stone/dirt hand-mineable. Verify a
   bare hand cannot mine ore but can mine stone; a wood pickaxe can mine ore.
5. **Wood fuel** — `fuel_heat(wood)` (+ charcoal optional); generator burns wood at same EU.
6. **Bootstrap + guide + scenarios** — rework `survival_bootstrap` (wood→pickaxe→coal), update
   `SURVIVAL.md`, keep `survival_automation` green.
7. **Tests** (below) + cargo gates + C++ builds + `util/test_factuanti_e2e.sh`.

## 6. Tests

- **Rust**: `fuel_heat(wood)` value; tool/pickaxe registration + durability; ore-gate decision
  (ore requires pickaxe, stone does not) if expressed in Rust; wood-fuel burn produces EU.
- **C++/e2e**: a fresh v6 world generates trees (no `Mapgen alias invalid`); bare hand mines
  stone but NOT ore; wood pickaxe mines ore; wood burns in the generator (same EU, faster
  consumption); `survival_bootstrap` completes the wood→pickaxe→coal→M0→smelt loop.
- **Regression**: `cycle`, `spike`, `f10_gates`, `steam_slice` stay green; existing worlds load.

## 7. Done criteria

- The world is forested on the survival/testworld mapgen (trees present, no treegen errors).
- Wood is an early resource: hand-chop → wood pickaxe → mine coal → M0 → Tier-1 machines.
- All ores require a pickaxe; stone/dirt/grass remain hand-mineable.
- Wood burns as fuel: ~4× the consumption of coal per heat, identical EU output.
- Tool progression (wood→stone→iron) with durability works; `SURVIVAL.md` + scenarios updated.
- Cargo gates + C++ builds + the e2e harness green.

## 8. Out of scope (Phase 2 / later)

- Diverse Luanti-style biomes via mgv7/BiomeManager (Phase 2 — separate world-gen wave, see §3).
- Non-pickaxe tools (axe/shovel tiers), armor, tool repairs/enchantments.
- Sapling replanting/forestry automation, wood-building aesthetic blocks (later content).
- Any stock-client/protocol change (the 11a F01/F09 rule).

## 9. Open questions

- **Q1 (mapgen):** confirm the phased approach — Phase 1 forests on v6 now, Phase 2 diverse
  biomes (mgv7/BiomeManager) evaluated later? (This is the biggest scope lever.)
- **Q2 (tree species):** one tree species for Phase 1, or two (broadleaf + conifer) for early
  variety?
- **Q3 (wood pickaxe recipe):** wood-only (e.g. 3 wood) or wood + a stick/handle step? (A stick
  step adds a crafting depth; wood-only is faster to bootstrap.)
- **Q4 (charcoal):** include wood→charcoal (heat 2) in Phase 1, or defer?

### Resolved (2026-12-27, implementation)

- **Q1:** phased approach confirmed — Phase 1 ships on v6 (tree aliases + treegen wiring);
  Phase 2 (mgv7/BiomeManager diverse biomes) stays a separate follow-up wave.
- **Q2:** one species for Phase 1 — every forested biome (normal/jungle/taiga) shares the
  same trunk/leaves pair via the mapgen aliases; a second species is Phase-2 variety work.
- **Q3:** wood-only — the wooden pickaxe is 3× wood (shapeless), the fastest bootstrap;
  no stick step.
- **Q4:** charcoal included in Phase 1 — furnace recipe 1 wood → 1 charcoal (30 ticks),
  fuel heat 2 (the refined wood fuel between raw wood and coal).