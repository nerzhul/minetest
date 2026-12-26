# Factuanti — Early-game gameplay slice (mapgen v6): PROPOSED

**Status:** PROPOSED — for review. Not started.
**Goal:** a *playable early-game survival loop* on the v6 world that the user tests
themselves with the stock client, building on the landed factory slice. The player
spawns, gathers stone/coal/iron by hand, crafts the Tier-1 bootstrap (furnace,
generator, chest), powers the furnace and smelts ore → ingots — and (stretch) starts
to automate with a miner + belt. This is the first *human-playable* slice of the
coal → factory progression (roadmap WP6 entry, scoped to the early game).

---

## 1. Why this is the next step (grounded in what landed)

The factory slice (committed `b350d7bd0`) proved the **smelt loop** authoritatively
(generator burns coal through the drained batch → powers the furnace → ore → ingot,
conservation holds) — but only over the Tier-2 driver with `/give` inputs. The
*survival acquisition path* around it is content-complete but never played end-to-end:

- **v6 world + ore scatter:** `util/factuanti_testworld.sh` (`make factuanti-testworld`)
  builds a throwaway `mg_name = v6` world for MANUAL client testing. Factuanti ore
  deposits (`ore_iron`, `ore_coal`, `ore_copper`, …) are registered through Luanti's
  `OreManager` (`src/factuanti/ore_registration.cpp` — "deposits are placed inside
  stone", uniform scattering), so they spawn in the world; terrain is stone/dirt/grass/
  sand/water/lava (`factory_rust/src/content/node_defs.rs`). **No wood/trees** — the
  bootstrap is stone.
- **Tier-1 stone bootstrap (F06):** `factory_rust/src/content/crafts.rs` —
  `furnace_mk1` (8 stone), `chest` (8 stone), `generator_coal` (9 stone),
  `purifier_mk1` (9 stone); component hand-crafts `gear` (1 iron_plate → 2), `wire`
  (1 copper_plate → 2); progression machines `miner_mk1`, `belt_mk1`, `boiler`, `pump`,
  `pipe`.
- **Machine recipes:** `factory_rust/src/content/recipes.rs` — iron_ore → iron_ingot
  (60t), iron_ingot → iron_plate (40t), iron+coal → steel, plates → gears/wire (assembler).
- **Acquisition + automation cores landed:** F07 manual-dig codec (mine ore → raw item
  + gangue, player-store batch path), F07 drill extraction (`OP_KIND_MINER_EXTRACT`),
  belts/chests (F03/F04 transfer batch), F10 rule engine (staged, not enforced — so no
  unlock gating blocks the early game).
- **`games/factuanti/SURVIVAL.md`** exists (the Tier-3 guide) but is a RESEARCH/GUIDE
  doc that still cites the deleted stock-client-harness plan and predates the factory
  slice; it needs a v6 + factory-slice rewrite.

**The gap:** nobody has played *mine stone → craft furnace/generator → mine coal/iron →
smelt → ingots* in a live v6 world. Increment 0 de-risks exactly that.

---

## 2. The gameplay loop (what the user tests)

Milestones the user can play with the stock client on `make factuanti-testworld`:

1. **Spawn & read the land** — connect, locate exposed stone + coal/iron ore deposits
   (v6 hills/riversides).
2. **Hand-gather** — punch/mine stone (terrain drop) and `ore_coal` / `ore_iron`
   (F07 manual-dig → raw item + gangue).
3. **Craft the bootstrap** — craft grid: `furnace_mk1` + `generator_coal` + `chest`
   from stone; place them.
4. **Run the smelt loop** — feed coal to the generator, iron ore to the furnace, set
   the recipe; the generator powers the furnace; ingots appear in the furnace output
   (the landed factory slice, now played by hand).
5. **Stretch — first automation** — craft `miner_mk1` (iron_plate + gear + copper_plate)
   + `belt_mk1`; place the miner on an ore vein, belt it toward a chest/furnace; watch
   it extract and move ore.

---

## 3. Implementation increments (execute in order, persist through each)

### Increment 0 — de-risk spike: reproduce the survival path in v6 (grounds everything)
- Build a v6 world, connect the **stock client** (`bin/factuanti`) and walk milestones
  1–4 by hand; in parallel drive the same path with a **new Tier-2 driver scenario**
  (`survival_bootstrap`) that uses NO `/give` for the bootstrap: mine stone → craft
  furnace/generator/chest → mine coal/iron → smelt → assert ingots + conservation.
- **Record the gaps:** does mining `factuanti:stone` drop stone? Do the F06 crafts
  resolve through the engine craft grid? Is the ore scatter reachable at v6 surface
  depth? Does the miner target/extraction play? Each gap → a concrete increment below.
- **Done:** the spike runs; the gap list is cited (file:line); the driver scenario
  exists (PASS or an honest per-step blocker).

### Increment 1 — survival-acquisition fixes (the gaps the spike finds)
- Expected candidate gaps (verify, don't assume): stone/terrain manual-dig drop path;
  craft-grid registration of the Factuanti craft set; ore-scatter depth/rarity so the
  bootstrap is reachable without cheating; raw-item mapping (ore → raw ore + gangue).
- **Done:** milestones 1–4 complete over the stock protocol with no `/give`, no
  creative, no direct FFI; the driver `survival_bootstrap` scenario PASSes.

### Increment 2 — first automation (stretch, milestone 5)
- Make the miner playable end-to-end: place `miner_mk1` on an `ore_*` vein, target the
  ore, verify native-wins extraction through the drained batch; belt the output to a
  chest/furnace; verify transport + buffering conservation.
- **Done:** miner → belt → chest moves ore with conservation; the driver proves it.

### Increment 3 — SURVIVAL.md rewrite (the user's guide)
- Rewrite `games/factuanti/SURVIVAL.md` as the click-by-click v6 early-game guide:
  exact commands (`make factuanti-testworld`, connect), each milestone with the
  file:line grounding, and the factory-slice loop integrated. Drop the dangling cite
  to the deleted `factuanti-wp3-f09-stock-client-harness.md`. Mark the Tier-3 run
  checklist against what the user can now do.
- **Done:** the guide matches the shipped build; no dangling plan cites.

### Increment 4 — Tier-3 human run (acceptance)
- The user plays milestones 1–5 on a v6 world following SURVIVAL.md; record the run
  (F09 Tier-3). Any friction → a fix-forward increment.
- **Done:** the stock-client player reaches smelted ingots (and, stretch, the first
  automated ore move) without `/give`/creative/FFI — roadmap WP6 entry satisfied for
  the early game.

---

## 4. Verification gates

- **Rust:** `cargo fmt` / `build --all-targets` / `clippy` / `test` / `audit` green,
  zero warnings.
- **C++:** rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + full suite green.
- **Tier-2:** `util/test_factuanti_e2e.sh` — the new `survival_bootstrap` (and stretch
  `survival_automation`) scenarios PASS with recorded runs.
- **Manual:** `make factuanti-testworld` + stock client → milestones 1–4 (and 5) played
  by hand, following SURVIVAL.md.

## 5. Out of scope (later waves — do NOT pull in)

- F10 unlock enforcement / F11 recipe capacity (WP5, game design) — the early game is
  ungated by design (F06 crafts are not unlock-gated).
- Deep progression (steel → electronics → solar → oil → nuclear → rocket), multiblocks,
  the reactor/rocket (WP7–WP9).
- The B3 `stack_max` consistency fix (deferred; tracked in the roadmap remainders — it
  does not block the early game: coal/ore/ingots are plain items at 999).
- Any stock-client or protocol change (the 11a F01/F09 rule).

## 6. Open questions for review

- **Scope of "début de gameplay":** milestones 1–4 (gather → craft → smelt) only, or
  include the stretch automation (milestone 5, miner + belt)? The plan sequences 1–4
  first, 5 as increment 2.
- **Ore reachability:** if the v6 OreManager scatter puts the bootstrap ore too deep /
  rare, do we tune the scatter, add a surface-exposed starter deposit, or accept a
  short prospecting walk? (Decided by the increment-0 spike.)
- **Driver vs hand:** should the acceptance be the Tier-2 driver scenario (automated,
  reproducible) or the hand run (the real Tier-3 test)? The plan does both.