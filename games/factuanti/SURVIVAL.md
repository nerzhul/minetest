# Factuanti — Early-Game Survival Guide (v6 world)

Status: player guide — current implementation status and acceptance work are tracked in
`.kilo/plans/factuanti-roadmap.md` §3–§4. The Tier-2 driver scenarios (`survival_bootstrap` /
`survival_automation` in `util/test_factuanti_e2e.sh`) exercise the loop; roadmap §3.2 records
their latest evidence. This guide is the click-by-click human path for the same loop on a stock
client. Every claim is grounded in the shipped source (file:line citations in §6); where the
build cannot complete a step, the guide says so explicitly (§5). The deeper Tier-3 acceptance
(steam EU) is marked against what is playable now (§7).

Scope: spawn → forest hand-gather (wood) → the wooden pickaxe → stone + ore mining →
Tier-1 crafts → the
smelt loop (generator → furnace, purifier for iron) → the first automation (miner + belt →
chest). The game loads **no Lua mods** — all content is native Rust (`games/factuanti/game.conf`);
the stock client stays unmodified.

---

## 1. Quick start (exact commands)

```bash
# 1. Build the binaries (server + stock client + the headless test driver).
make -j"$(nproc)"

# 2. Launch a throwaway v6 world with the MANUAL-test server (port 30000 by
#    default; Ctrl-C stops the server and removes the world):
make factuanti-testworld

# 3. Connect the stock client (second terminal):
bin/factuanti --address 127.0.0.1 --port 30000 --name <player>
```

`make factuanti-testworld` runs `util/factuanti_testworld.sh` (CMakeLists.txt:412), which
seeds a fresh world with `mg_name = v6` + random seed + `mgv6_spflags =
caverns,large_caves,noland_rivers` and starts `bin/factuantiserver --gameid factuanti`.
The world is removed when the server exits — nothing is left behind.

The human path in this guide needs no `/give`, no creative and no privileges: every Tier-0
and Tier-1 item is acquired by hand or craft. (The Tier-2 harness seeds `interact,give,privs`:
`survival_bootstrap` is the no-`/give` path, while `survival_automation` uses `/give` to seed
the miner/belt components and is a mechanics scenario, not a no-admin survival proof — see §4.)

### Tier 0 first run — the acceptance path (stops at M0)

The first human acceptance (roadmap §4 T0.4, gate §8.1) is exactly this path on a fresh
seeded world. It stops at M0 (Coal Discovery); everything after belongs to Tier 1 (§2,
M3–M5, "after M0").

```bash
# 777 is the pinned E2E survival seed; override it for fresh-world experiments.
FACTUANTI_SEED=777 make factuanti-testworld
# second terminal:
bin/factuanti --address 127.0.0.1 --port 30000 --name <player>
```

1. **Join** — the guide form (`factuanti:guide`) and both guidance HUDs appear; the phase
   HUD reads `Phase 0 — Survival · 0/4 objectives`.
2. **Chop wood** — punch a tree trunk by hand (P0 objective 1, feat «First wood»).
3. **Craft the wooden pickaxe** (3 wood, craft grid `I`) — P0 objective 2. The craft
   objectives carry their recipe summary from the shipped craft table, so the guide never
   drifts from the balance.
4. **Wield the pickaxe** — a bare-hand punch on stone or ore is refused with one bounded
   chat line («Pickaxe required — bare hands cannot mine stone or ore.»); the gate holds,
   with no bypass.
5. **Mine stone** (P0 objective 3), then descend (dirt 1–4 nodes → stone) toward the coal
   zone (y ≤ -5).
6. **Mine a coal deposit** → raw coal yield; M0 (Coal Discovery) fires once: the ceiling
   lifts to 1 and the phase HUD switches to `Phase 1 — Coal & Tier-1` (P0 objective 4 done).
7. **Stop** with Ctrl-C and let the shutdown complete; record the build/commit, seed, logs
   and any friction.

The chest and the stone pickaxe are tier-0 optional practice, not acceptance requirements.

---

## 2. The gameplay loop (milestones 1–5)

### M1 — Spawn & read the land

You spawn on the v6 surface (hills, riversides, caves, **forests**). The bootstrap is
**wood + stone**: the surface is a thin dirt/grass layer over stone, and the forested
biomes grow trees (the v6 treegen places them through the `mapgen_tree` / `mapgen_leaves`
aliases — `src/factuanti/node_registration.cpp`). Trees are hand-choppable; everything
else is hand-mined. Water (sources and rivers) is NOT diggable — as in base Luanti
(`diggable = false` on the liquid pods): it is scenery, not a resource, and digging a
liquid source used to hang the stock client. Since the water wave the liquids are real:
a source spreads into adjacent air and falls into caves (the engine liquid tick,
`liquid_update`), the player swims in it (`liquid_move_physics`), and the underwater
view reads as translucent blue (liquid mesh faces + the `post_effect_color` tint)
instead of black — water also propagates sunlight, so a lit column stays lit
underwater.

Grounding: v6 mapgen + the Factuanti ore scatter (`src/mapgen/mapgen_v6.cpp:627` calls
`placeAllOres`; deposits registered in `src/factuanti/ore_registration.cpp:20`) + the
tree aliases (`src/factuanti/node_registration.cpp`, treegen contract in
`src/mapgen/treegen.cpp:54`) + the liquid registration (pods in
`factory_rust/src/nodes.rs`, applied in `src/factuanti/node_registration.cpp`).

### M2 — Hand-gather: wood by hand; the pickaxe opens stone and ore

- **Wood**: chop `factuanti:tree_trunk` by hand (0.5 s — wood is hand-diggable, it is
  the bootstrap resource). Each trunk drop is `factuanti:wood` + a 15% sapling chance;
  `factuanti:tree_leaves` drop a 10% sapling. Saplings replant the forest by hand.
- **Stone**: digging terrain stone drops `factuanti:stone` (1 per node) — but the stone
  family is **pickaxe-gated**: `factuanti:stone` and `factuanti:cobble` carry
  `dig_immediate = 0` like the deposits, so the bare hand is refused and the wooden
  pickaxe opens them. Descend a shaft **with the pickaxe wielded** (dig the node under
  your feet, fall, repeat) — the dirt layer is 1–4 nodes (hand-diggable), then stone.
  Dirt/grass/sand stay hand-mineable: they are the bootstrap terrain.
- **The ore gate**: EVERY deposit (`factuanti:ore_*`) carries `dig_immediate = 0`
  (`factory_rust/src/nodes.rs`) — the bare hand is refused ("not diggable with tool",
  `src/tool.cpp` `getDigParams` + the engine dig checks). The same gate covers the
  stone family: the pickaxe is the first real tool for every solid block under the dirt
  layer. A **pickaxe** (wood → stone →
  iron, `factory_rust/src/content/items.rs` `tool_spec`) opens the gate; the wooden
  pickaxe (3 wood, shapeless) is the first real tool and the key to the first coal.
- **Coal / iron ore**: with the pickaxe wielded, digging an ore node runs the F07
  manual-dig codec (`src/factuanti/factory_bridge.cpp:660`): the **node is kept** (it is
  a deposit, not a block — you can mine the same node repeatedly) and the dig yields the
  **raw grade item** (`factuanti:raw_coal_impure|normal|rich|pure`,
  `factuanti:raw_iron_ore_<grade>`, …) into your inventory through the drained batch.
  The grade (purity) is per-deposit-position and is revealed by the first dig's yield.
  The pickaxe wears down per dig (durability: `tool_uses`, engine wear formula); a
  broken tool is removed.

There is **no surface-exposed starter deposit** (§5): prospect by descending until the coal
zone (y ≤ -5) and then the iron zone (y ≤ -10) put ore within reach.

### After M0 — Tier 1

M0 (Coal Discovery) raises the progression ceiling to 1. The **furnace, generator,
purifier and miner** (plus the steam/iron-era boiler, pump, pipe and tank) are **Tier-1
content**: before M0 their crafts and placements are refused server-side with one bounded
chat line («Locked until M0 (Coal Discovery) …»). M3–M5 below are this Tier-1 content —
they are **out of the Tier 0 acceptance path** (§1). The **chest, belts, saplings and
power poles are tier-0** (never gated by M0); the pickaxe progression is paced by its
materials (wooden pickaxe from 3 wood at spawn, stone pickaxe once you can mine stone,
iron pickaxe after the first smelted ingot).

### M3 — Craft the Tier-1 bootstrap

Open the crafting grid (stock 3×3 player grid) and craft:

| Item            | Input        | Notes                                   |
|-----------------|--------------|-----------------------------------------|
| `factuanti:pickaxe_wood`  | 3× wood | the first tool — opens the ore gate      |
| `factuanti:furnace_mk1`   | 8× stone | smelting machine                        |
| `factuanti:generator_coal`| 9× stone | coal-fired EU source (100 EU/tick)      |
| `factuanti:purifier_mk1`  | 6× stone | raw ore → concentrate + gangue          |
| `factuanti:chest`         | 4× stone | storage (input/output 8+8 lists)        |
| `factuanti:pickaxe_stone` | 3× stone + 2× wood | faster + longer-lasting pickaxe |
| `factuanti:pickaxe_iron`  | 3× iron ingot + 2× wood | M0+ (the ingot is a coal-era product) |

The machine crafts total **27 stone**. The recipes are shapeless and match **per slot**
(one input per grid slot). The counts are tuned so every recipe has a **unique input
multiset** — the engine resolves shapeless recipes by last-registration on a tie
(`src/craftdef.cpp:1044` `getCraftResult`), so an ambiguous pair would make the earlier
recipe uncraftable (`factory_rust/src/content/crafts.rs:52`, regression test
`early_game_recipes_have_unique_input_multisets`).

The purifier is **required** for iron: the furnace consumes *purified concentrates*, never
raw ore (`factory_rust/src/content/recipes.rs:495`).

### M4 — Run the smelt loop

1. **Place the machines** stacked vertically (the power grid connects 6-adjacent machines —
   `factory_rust/src/sim/power.rs`): generator at your feet, furnace above it, purifier above
   that (chest anywhere handy).
2. **Open each machine** (right-click / use) — the formspec UI is native; the bridge syncs
   open-formspec inventories to the Rust core at ~2 Hz (`src/factuanti/formspec_bridge.cpp`,
   `refreshOpenFormspecs`), which is how your item moves reach the simulation.
3. **Select the recipes**: furnace → recipe 1 (`iron_ore → iron_ingot`, 60 ticks); purifier →
   the recipe matching your iron grade (the purifier list is registration-ordered
   coal(4), iron(4), copper(4), …: `CHG:5` impure, `CHG:6` normal, `CHG:7` rich, `CHG:8`
   pure — `factory_rust/src/content/recipes.rs:480`).
4. **Fuel the generator** with your mined raw coal (any grade works — the fuel table weighs
   raw coal 1–4 heat by purity, `factory_rust/src/sim/machine.rs:152`; the generator burns
   4 heat/tick and produces 25 EU per heat, `factory_rust/src/sim/mod.rs`
   `update_coal_generators`). **Wood works too** (forest & tools wave): `factuanti:wood`
   weighs 1 heat — 4 wood items per tick for the SAME 100 EU/tick (4× the consumption),
   and `factuanti:charcoal` (furnace: 1 wood → 1 charcoal, 30 ticks) weighs 2.
5. **Load the purifier** with 4 raw iron of one grade → one 60-tick batch → the concentrate
   (1–4 by grade) + gangue (the remainder).
6. **Move one concentrate into the furnace** → 60 ticks → `factuanti:iron_ingot` in the
   furnace output.

Conservation holds at every step: the deposit counter decrements natively (F07 drained
batch), fuel burns from the authoritative generator input, and machine outputs are the batch
poststates — the Tier-2 `survival_bootstrap` scenario asserts all of it.

### M5 — Stretch: the first automation (miner + belt → chest)

1. **Craft** `factuanti:miner_mk1` (3 iron_plate + 3 gear + 2 copper_plate),
   `factuanti:belt_mk1` (1 iron_plate + 1 gear → 2 belts), plates/gears from the furnace
   (`iron_ingot → iron_plate` 40 ticks; `1 iron_plate → 2 gear` hand craft) and copper from
   its ore chain.
2. **Place the miner directly above an ore deposit** — the placement adapter reads the node
   under the miner and targets the deposit automatically (`src/server.cpp:1705` dispatch →
   `src/factuanti/factory_bridge.cpp:379` `updateMinerTarget`). The drill extracts one raw
   item per 60-tick cycle through the drained batch (`factory_rust/src/sim/machine.rs:384`
   `tick_miner`, hint-only: the native counter is the authority, never the simulation
   mirror).
3. **Place a belt next to the miner** (any of its 6 neighbours — machine outputs eject to
   adjacent belts, `factory_rust/src/sim/belt.rs`). The belt's
   travel direction is the facedir derived from where you stand when placing it
   (`src/factuanti/placement.cpp:44` `placementParam2`); items cross a belt in ~32 ticks
   (speed 8).
4. **End the belt line at a chest** — arrived items are delivered to the chest's `output`
   list through the transfer batch (`factory_rust/src/sim/belt.rs` `resolve_transfer`).
5. **Power the miner (30 EU draw) from a coal generator placed ABOVE the miner** (or at
   least not on the belt's side): machine outputs eject to the first accepting neighbour in
   the order [+X, -X, +Z, -Z, +Y, -Y] (`factory_rust/src/sim/belt.rs` `EJECT_OFFSETS`), and
   a generator beside the miner would burn the extracted ore as fuel instead of letting the
   belt carry it. Above the miner, the generator is the last ejection target.

The Tier-2 `survival_automation` scenario proves the chain: miner over a deposit → belt →
chest, with the transport conservation asserted (chest received == deposit-counter
decrement, pipeline drained).

---

## 3. Machine reference (shipped values)

- **Generator** (`generator_coal`): burns 4 heat/tick from its input; 25 EU per heat
  (purified coal = 4 heat = 100 EU/tick; raw coal grades weigh 1–4 heat; wood = 1 heat,
  charcoal = 2 — same EU, faster consumption).
- **Furnace** (`furnace_mk1`, 50 EU draw): `iron_ore → iron_ingot` (60 t),
  `copper_ore → copper_ingot` (60 t), `iron_ingot → iron_plate` (40 t),
  `copper_ingot → copper_plate` (40 t), `limestone → lime` (…); recipe list order is
  registration order (`factory_rust/src/content/recipes.rs`).
  - **Using it**: right-click with an EMPTY hand (or a non-placeable tool) — with a
    placeable item in hand the right-click tries to place it instead and looks like
    "nothing happens". The form opens: pick a recipe in the list, drag the ore into the
    input list; the progress bar runs while the machine is powered.
  - **Power**: the furnace draws 50 EU from the grid — a generator burning coal must
    cover it; an unpowered furnace sits in `No Power!`.
  - **Unlock**: recipe entries show `[locked]` until the progression ceiling covers
    them (tier-1 recipes unlock at M0, coal discovery). A furnace built before M0
    refuses every recipe until then.
- **Purifier** (`purifier_mk1`, 25 EU draw): 4 raw items → concentrate (1–4 by grade) +
  gangue (the remainder); 60 t per batch. Grades: impure 25, normal 50, rich 75, pure 100
  purity (`factory_rust/src/content/ores.rs`).
- **Miner** (`miner_mk1`, 30 EU draw): 60-tick extraction cycles; targets the deposit under
  the drill; the native `ore_remaining` counter is the authority (initial amounts: coal
  5000, iron 3000, …; `factory_rust/src/content/ores.rs:51`).
- **Belt** (`belt_mk1`): speed 8, capacity per `factory_rust/src/sim/belt.rs`; horizontal
  directions only when placed (facedir from the player's aim).
- **Chest** (`factuanti:chest`): container with 8+8 input/output lists in node metadata
  (`src/server.cpp:1740` `storeNodeContainerMetadata`).

---

## 4. Tier-2 verification (what proves the loop without a human)

```bash
# Full harness (spike + cycle on the flat test world, tier0_survival on its
# own FRESH v6 world, then the survival scenarios on a further fresh v6
# world — minutes, not seconds):
util/test_factuanti_e2e.sh

# Skip the Tier-0 / survival scenarios for fast iteration:
FACTUANTI_SKIP_TIER0=1 FACTUANTI_SKIP_SURVIVAL=1 util/test_factuanti_e2e.sh

# Drive a scenario directly against a running server:
bin/factuanti_e2e_driver --host 127.0.0.1 --port 30000 --name E2eDriver \
    --password <pw> --scenario tier0_survival --verbose
```

- `tier0_survival` (roadmap T0.3 — the §1 Tier-0 checklist automated): join guide
  form + guidance HUDs with the exact P0 text, bare-hand refusals on stone and ore,
  the wooden pickaxe craft, the bounded coal descent and M0 → ceiling 1 →
  phase P1 — on a dedicated fresh v6 world with NO `/give`, NO creative and NO
  direct FFI. The seed is pinned to 777 (the human-run seed of §1);
  `FACTUANTI_TIER0_SEED` overrides it.
- `survival_bootstrap` (early-game + forest & tools waves): hand-chop trees and craft the
  wooden pickaxe on a fresh v6 world (no `/give`), prove the ore gate (the bare hand is
  refused on ore), mine coal/iron with the pickaxe, craft the four Tier-1 items through the
  engine craft grid, place the machine stack, fuel the generator with mined raw coal, purify
  a raw-iron batch and smelt the concentrate → ingot; conservation (stone + wood) and the
  pickaxe wear asserted at every phase.
- `survival_automation` (Tier-1 **mechanics** scenario — it `/giveme`s the miner/belt
  components, so it is NOT a no-admin survival proof): miner over a deposit + belt line →
  chest; transport conservation asserted (chest == deposit decrement, pipeline drained).

All scenarios record their runs in `tests/factuanti_e2e_results.log` (the F09 harness
contract: a row flips to EXECUTED only through a recorded run).

---

## 5. Known limits & honest gaps (verified from the shipped build)

1. **No surface-exposed starter deposit.** The ore scatter lives inside stone (coal
   y ∈ [-200, -5], iron y ∈ [-300, -10]); the bootstrap requires a prospecting descent.
   Surface-exposed starter ore is a design follow-up, not shipped.
2. **Hand-dig pacing + the ore gate.** Terrain is `dig_immediate = 2` (0.5 s) and the
   anti-cheat dig LagPool caps sustained mining at ~2 nodes/s — a fuel-hungry bootstrap
   (an impure coal deposit weighs 4× a pure one per heat) takes minutes of digging.
   Deposits are NOT hand-diggable (`dig_immediate = 0`): a pickaxe is required, so the
   wooden pickaxe (3 wood) is a hard prerequisite of the first coal. Intentional balance,
   not a bug.
3. **Journal poisoning after a failed batch.** A drained batch that prepares but fails its
   readback/CAS/save verification leaves its prepared record unresolved; the journal
   refuses further batches in the same session until the server reloads and recovery
   resolves it (`factory_rust/src/sim/persistence/journal_file.cpp:467`
   `has_unresolved_prepared`). Fail-closed by design; the survival path commits cleanly.
   A same-session recovery path is a follow-up.
4. **Restart after an unclean shutdown can quarantine the world read-only.** Killing the
   server (SIGTERM) right after a session was observed to leave the journal/snapshot pair
   out of sync; the next boot's recovery then quarantines (`QuarantineReason::
   JournalDamaged`, reason 2 — `factory_rust/src/sim/persistence/recovery.rs`) and every
   batch fails read-only. The Tier-2 harness is unaffected (fresh world per run, scenarios
   on one server instance); a human run should stop the server with Ctrl-C and let the
   shutdown complete. The recovery resync is a follow-up.
5. **Belt occupancy is observable, but only while items ride.** The belt visual delta
   journals the item count into the belt node metadata (created on demand) and dispatches a
   change event when it changes (`src/factuanti/factory_bridge.cpp` DTP_BELT_VISUAL_UPDATE)
   — an empty belt carries no metadata and emits no delta, so "no belt_items field" means
   "empty or never used", not "unobservable".
6. **Shapeless recipe collisions are guarded at build time.** The engine resolves
   shapeless recipes by last-registration when two share an input multiset (which would
   make the earlier recipe uncraftable). The full craft table — early-game AND the
   tier-2/tier-3 machines (the merger/splitter pay for their wider housing with an extra
   plate) — is validated for unique input multisets by a regression test
   (`factory_rust/src/content/crafts.rs` `all_crafts_have_unique_input_multisets`), so an
   ambiguous pair is caught before it ships.
7. **Tier-3 (steam EU) is not proven.** The deeper progression (boiler → steam turbine) is
   out of this slice's scope (roadmap §5, P1-A S3); §7 marks it honestly.

---

## 6. Source-grounding appendix

| Claim | Grounding |
|---|---|
| v6 test world + commands | `util/factuanti_testworld.sh`, `CMakeLists.txt:412` |
| Forest trees (v6 treegen + mapgen aliases) | `src/factuanti/node_registration.cpp` (aliases), `src/mapgen/treegen.cpp:54`, `src/mapgen/mapgen_v6.cpp:618` |
| Ore deposits (9 types, scatter, depths, initial amounts) | `src/factuanti/ore_registration.cpp:20`, `factory_rust/src/content/ores.rs:46`, `src/mapgen/mg_ore.cpp` (OreScatter), `src/mapgen/mapgen_v6.cpp:627` |
| Hand-diggable terrain (dig_immediate = 2) | `src/nodedef.cpp:333`, `src/factuanti/node_registration.cpp` |
| Ore gate (deposits dig_immediate = 0 → pickaxe required) | `factory_rust/src/nodes.rs`, `src/tool.cpp` `getDigParams`, `src/factuanti/factory_bridge.cpp` `digFactuantiNode` |
| Pickaxe tool caps + durability (wear per dig) | `factory_rust/src/content/items.rs` `tool_spec`, `src/factuanti/node_registration.cpp`, `src/factuanti/factory_bridge.cpp` (wear) |
| Wood/charcoal fuel (1/2 heat, same EU per heat) | `factory_rust/src/sim/machine.rs` `fuel_heat`, `factory_rust/src/sim/mod.rs` `energy_burn_plan` |
| Dig routing to the native bridge (no Lua fallback) | `src/network/serverpackethandler.cpp` (INTERACT_DIGGING_COMPLETED), `src/factuanti/factory_bridge.cpp:827` `digFactuantiNode` |
| F07 manual-dig yield (node kept, raw grade item, drained batch) | `factory_rust/src/sim/mod.rs` `dry_run_manual_dig`, `factory_rust/src/content/ores.rs` (`raw_item_name`) |
| Tier-1 craft set (unique multisets) | `factory_rust/src/content/crafts.rs:52`, `src/factuanti/craft_registration.cpp` |
| Shapeless per-slot matching + last-registration tie-break | `src/craftdef.cpp:1044` |
| Craft grid protocol (craft → Craft action → craftresult → main) | `src/inventorymanager.cpp` (`ICraftAction`), `src/test/factuanti_e2e_driver.cpp` (`craftItem`) |
| Furnace/purifier recipes + order | `factory_rust/src/content/recipes.rs:480` |
| Generator fuel (4 heat/tick, 25 EU/heat) | `factory_rust/src/sim/mod.rs` `update_coal_generators`, `factory_rust/src/sim/machine.rs:152` |
| Power grid (6-adjacency) | `factory_rust/src/sim/power.rs` |
| Miner targeting on placement | `src/server.cpp:1705`, `src/factuanti/factory_bridge.cpp:379` |
| Miner extraction (60-tick cycles, native-wins counter) | `factory_rust/src/sim/machine.rs:384` |
| Belt ejection/transport/delivery | `factory_rust/src/sim/belt.rs` |
| Belt facedir from the player aim | `src/factuanti/placement.cpp:44` |
| Chest container lists | `src/server.cpp:1740` |
| 2 Hz open-formspec inventory sync | `src/factuanti/formspec_bridge.cpp` (`refreshOpenFormspecs`) |
| Journal one-unresolved-prepared rule | `factory_rust/src/sim/persistence/journal_file.cpp:467` |
| Tier-2 scenarios + harness | `util/test_factuanti_e2e.sh`, `src/test/factuanti_e2e_driver.cpp` |

---

## 7. Tier-3 human-run checklist (marked against the shipped build)

The deep Tier-3 acceptance (a stock-client player reaches steam EU without `/give`,
creative or direct FFI) is **not yet met** — the steam chain (boiler → steam turbine) is
deeper progression (roadmap §5, P1-A S3) that this slice does not touch. The early-game
slice it builds on **is** playable now. The notes below mark scenario **coverage**; the
current pass/fail evidence lives in roadmap §3.2 and `tests/factuanti_e2e_results.log`
(the latest recorded survival run predates the T0.0 FFI fix and is being re-verified — a
historical PASS line is not current evidence).

- [x] **Stage 0 — Environment**: `make factuanti-testworld` + stock client connect (§1).
- [x] **Stage 1 — Manual gathering**: wood by hand; stone + coal/iron with the wooden
      pickaxe on v6 (M2), stone/ore gate (bare hand refused) — covered by
      `survival_bootstrap` (no `/give`).
- [x] **Stage 2 — Tier-1 crafts**: furnace/generator/purifier/chest from 27 stone (M3) —
      covered by `survival_bootstrap`.
- [x] **Stage 3 — Coal generator**: placed, fuelled with mined raw coal, powering the
      network (M4) — covered by `survival_bootstrap`.
- [x] **Stage 4 — Ore processing**: purifier batch + furnace smelt → iron ingot (M4) —
      covered by `survival_bootstrap`.
- [x] **Stage 5 — First automation**: miner over a deposit + belt → chest (M5) — covered by
      `survival_automation`, but that scenario `/giveme`s the components: it is a mechanics
      proof, **not** a no-admin survival proof. Components (gear/wire/plates) are craftable
      from the Tier-1 chain.
- [ ] **Stage 6 — Steam chain (boiler → steam turbine, "steam EU")**: NOT verified — the
      water/steam/fluid systems and the turbine chain await the steam wave (roadmap §5,
      P1-A S3); the early-game slice ends at ingots + first automation by design.
- [ ] **Stage 7 — Deep progression (electronics → solar/oil → nuclear → rocket)**: out of
      scope (roadmap §5, P2-B waves).
- [ ] **Sound pass (human ear, any stage)**: chop a trunk (wood dig loop → wood break →
      sapling), mine stone/ore with the pickaxe (loop → break), place blocks (material
      thud + refused-place bonk), footsteps on dirt/stone/wood/metal, jump + damage sounds.
      The assets live in `games/factuanti/sounds/` (see `SOUNDS.md`); this is the only
      acceptance item no headless harness can verify.

A human Tier-3 run of Stages 0–5 follows §1–§2 exactly (the Tier 0 path stops at M0, §1);
any friction found becomes a fix-forward increment (roadmap §4).

---

## 8. Phase guidance, ownership and feats (guide plan G1)

The server owns a player-facing "thread" from spawn to rocket; the stock client
only renders what the protocol already understands (no client change, no Lua).

- **Join guide form** (`factuanti:guide`, shown once on join, closable): the
  current phase, its objectives with `✓`/`·` progress markers, the completed
  feats recap, and a single `Got it!` button that closes the form (Esc / the
  client close button close it too; the guidance HUDs stay on screen). `/guide`
  reopens the form at any time (the native handler runs ahead of the engine's
  builtin chat handler — roadmap §3.6.2); the phase line + objective tracker
  HUDs keep the guidance on screen regardless.
  The bottom action bar (hotbar, 8 slots) selects the item to place / use.
- **HUDs**: a held-item image bottom-left (the wielded `factuanti:*` item's
  texture, refreshed on hand swap) and a phase line top-right
  (`Phase N — done/total`), refreshed whenever the guidance view changes.
- **Phases** map onto the progression milestones (single source of truth, rule
  M1): P0 survival → P1 coal & tier-1 (M0) → P2 steam (M1) → P3 solar &
  electronics (M3) → P4 advanced & nuclear (M4) → P5 rocket (later waves). A
  phase advances ONLY on milestone completion — no button, no chat bypass.
- **Machine ownership**: the placer is the machine's owner. The owner sets,
  from the machine formspec, an access level for others: `All` (modify —
  default), `Read` (others see a labels-only formspec; operating submits are
  refused) or `Private` (others get no formspec at all). Enforcement is
  server-side and fail-closed; native protection still gates dig and place.
- **Feats** ("hauts faits"): counter-based completions fed by the dig,
  placement and production chokepoints; each completion announces itself in
  chat and joins the guide-form recap. Production feats credit the machine's
  owner; an unowned machine credits every joined player.
