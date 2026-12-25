# Factuanti — Survival Acquisition Guide (F09 Tier-3 Human Run)

Status: RESEARCH/GUIDE document. Every claim below is grounded in the Rust content
(`factory_rust/src/content/`, `factory_rust/src/sim/`, `factory_rust/src/ui/`) and the
C++ integration (`src/factuanti/`, `src/network/serverpackethandler.cpp`, `src/client/game.cpp`,
`src/server.cpp`). File:line citations are given for each non-obvious step so a reviewer can
verify it against the source. Where the current build cannot complete a step, the guide says so
explicitly instead of inventing a workaround (§4).

---

## 1. Purpose and Tier-3 acceptance criterion

This document is the click-by-click survival acquisition guide required by:

- WP3 plan, increment 3.7 — "the click-by-click survival acquisition guide + the Tier-3 human
  run checklist (a stock-client player reaches steam EU without `/give`, creative or direct
  FFI)" (`.kilo/plans/factuanti-wp3-f09-stock-client-harness.md`, §3 Phase D).
- Roadmap WP6 — "A stock-client player reaches steam EU without `/give`, creative or direct
  FFI" (`.kilo/plans/factuanti-roadmap.md`, §WP6).
- Guide 11a F06 step 7 — "Document the approved non-circular acquisition path in
  `SURVIVAL.md`" (`.kilo/plans/factuanti-11a-implementation-foundation.md`, F06 §5).

**Acceptance criterion (operationalized).** A player on an unmodified stock Luanti client, in a
fresh Factuanti world, starting with an empty inventory, reaches the **steam-power stage of the
factory chain** — a fueled `factuanti:boiler` boiling water into steam and a `factuanti:steam_turbine`
converting that steam into EU injected into the power grid — using only:

1. gathering resources by hand/tools (manual dig),
2. hand crafting (the stock 3×3 player grid),
3. placing machines/belts/pipes and fueling/feeding them through their native UIs,
4. belt/logistics chains, smelting, and ore mining via drills (miners).

…with **no `/give`, no creative inventory, no direct FFI/Rust calls, and no admin privileges**.

"Steam EU reached" is observed when (a) milestone **M1 "Steam Power"** fires in chat
(`BuildMachine("factuanti:steam_turbine")`, `factory_rust/src/content/progression.rs:114-123`),
and (b) steam is verifiably flowing and producing EU: the boiler/turbine fluid state shows Steam
and at least one machine placed in the turbine's power network runs on turbine EU alone (§5,
phase 6). Note that M1's *condition* is only the turbine's placement — actual EU production
requires the full water→steam→EU chain, so the checklist verifies both.

The full intended progression context (roadmap §"Target game vision"):

```text
Tier 0  — Survival: manual mining and basic crafting
Tier 1  — Coal and steam: drills, purification, pump, boiler, turbine   ← this guide ends here
Tier 2  — Electrification: electric machines, solar, wind, batteries
Tier 3  — Advanced industry: electronics, oil, uranium and nuclear power
Tier 4  — Space: launch pad, rocket assembly, launch and victory
```

---

## 2. Prerequisites

- **Stock client.** An unmodified Luanti client binary from this fork. The game loads **no Lua
  mods** — all content is native Rust (`games/factuanti/game.conf`: "tout le contenu (nodes,
  items, recettes) est défini nativement en Rust, aucun mod Lua n'est chargé"). No client-side
  mod, no protocol change, no custom client build.
- **Server.** `factuantiserver` built from this fork, running the `factuanti` game. At startup
  the server registers, from Rust: nodes (`src/server.cpp:579`), plain items (`:580`), the eight
  ore deposits (`:589`), and the 24 player crafts before `CraftDefManager::initHashes`
  (`:596-598`, `:632`; adapter `src/factuanti/craft_registration.cpp`).
- **World.** Fresh world. `game.conf` sets `mg_name = flat` (the test-phase mapgen; terrain
  content arrives with phase 6). Ore scattering is enabled by default (`mg_flags` includes
  `MG_ORES`, `src/mapgen/mapgen.cpp:209-210`) and the flat mapgen calls `placeAllOres`
  (`src/mapgen/mapgen_flat.cpp:246`), so all eight deposits (`factory_rust/src/content/ores.rs:43-124`)
  generate inside the stone below the surface. The flat world's surface is `factuanti:stone` up
  to `ground_level` (default 8; `src/mapgen/mapgen_flat.cpp:274-317`, `src/mapgen/mapgen_flat.h:20`).
  Deposit depth bands (ores.rs `ORE_DEPOSITS`): coal y −200…−5, iron y −300…−10, copper
  y −300…−20, limestone y −150…−30, silica y −200…−40, silver y −500…−100, gold y −800…−200,
  uranium y −1500…−500. Coal/iron/copper are therefore reachable by digging down from the
  surface in any default-depth world.
- **No cheats.** No `/give`, no `creative_mode`, no direct FFI, no `/factuanti_*` admin mutation
  (the only Factuanti chat command is the read-only `/factuanti_tech`, available to every player
  with no privilege gate — `factory_rust/src/command.rs:60-65`, `src/server.cpp:3758-3790`).

---

## 3. How the game is played (interaction model)

These are the stock-engine interactions the guide relies on:

- **Dig:** hold the dig key (default: left mouse) on a node until the crack completes. The
  server validates the dig (`src/network/serverpackethandler.cpp:1134-1172`) and, for Factuanti
  nodes, routes the completed dig through the native hook
  `digFactuantiNode` (`serverpackethandler.cpp:1204-1240` → `src/factuanti/factory_bridge.cpp:602-713`).
  Ore deposits route through the locked drained batch (`OP_KIND_MANUAL_DIG`): Rust owns the dig
  decision (first-use init, full-inventory preflight, depletion, discovery); the node is KEPT on
  every outcome and one raw item is added to the player inventory (`factory_bridge.cpp:621-682`).
- **Place:** wield a node item and right-click the target face. The server places natively
  (`tryNativeNodePlacement`, `src/factuanti/placement.cpp:74-170`): it mirrors the stock
  `buildable_to` rules, checks protection, consumes exactly one item, and places via
  `addNodeWithEvent` so the simulation hooks fire (`MEET_ADDNODE` → machine/belt/power/fluid
  registration + `noteNodeBuilt`, `src/server.cpp:1655-1690`). The client predicts placement;
  mismatches are reverted honestly.
- **Machine / chest UI (designed path):** right-click a node that owns a formspec. The server
  builds it from Rust (`build_node_formspec`, `factory_rust/src/ui/formspec.rs:64-93`) and pushes
  it with `TOCLIENT_SHOW_FORMSPEC` under formname `factuanti <x> <y> <z>`
  (`serverpackethandler.cpp:1338-1360`, `src/factuanti/formspec_bridge.cpp:137-155`). Inside the
  form:
  - **Input/Output lists** are `nodemeta:<pos>` lists — drag & drop between the player inventory
    and the machine is applied NATIVELY by the engine to the node metadata
    (`TOSERVER_INVENTORY_ACTION`), no Lua (`formspec.rs:175-187`).
  - **Recipe selection** is a `textlist` of the machine-type-filtered recipes rendered as
    `"<inputs> -> <outputs> (<ticks> ticks)"`; clicking a row sends `recipe_list=CHG:<idx>`
    (1-based) which applies immediately server-side (`formspec.rs:189-237`,
    `factory_rust/src/ffi.rs:1188-1196`, `apply_recipe_index` `factory_rust/src/sim/mod.rs:999-1015`).
    The "Set Recipe" button is decorative (`formspec.rs:234-236`).
  - Open forms refresh at ~2 Hz only when their content changed
    (`src/server.cpp:982-995`, `src/factuanti/formspec_bridge.cpp:274`).
- **Progression view:** `/factuanti_tech` opens a read-only tech-tree form listing the seven
  milestones and the current ceiling (`formspec.rs:102-131`).
- **Milestone broadcasts:** when a milestone is reached, the server announces
  `[Factuanti] <message>` to all connected players (`src/server.cpp:955-963`,
  `factory_bridge.cpp:593-598`, messages in `progression.rs:61-76`).

> ⚠ **Two engine-level blockers currently prevent this interaction model from completing on a
> stock client.** They are verified from source and documented in §4. The walkthrough in §5 is
> the *designed* path (what the Tier-3 run must validate once the blockers are fixed); steps
> that the current build cannot execute are marked **⚠ BLOCKED** with the exact reason.

---

## 4. Current-build blockers (verified from source — read before running)

### Blocker A — bare hands cannot dig any Factuanti node

Verified facts:

1. Every Factuanti resource node is registered with a dig group but **without** `dig_immediate`
   or `oddly_breakable_by_hand`: stone/ores/machines carry `group_cracky: 3`, dirt/sand carry
   `group_crumbly` (`factory_rust/src/nodes.rs:258-313` stone, `:336-379` dirt/sand,
   `:642-710` ores; the C++ registrar only maps `cracky`/`crumbly`/factory groups —
   `src/factuanti/node_registration.cpp:100-113`; the `NodeDefPod` has no dig-immediate fields).
2. The engine's hand item (`""`) has `ToolCapabilities` with an **empty groupcaps map**
   (`src/itemdef.cpp:486-490`; defaults in `src/tool.h:60-72`).
3. `getDigParams` returns `diggable = false` when the wielded item's (or the hand's) groupcaps
   do not match the node's groups and the node has no `dig_immediate`
   (`src/tool.cpp:367-419`).
4. The client then refuses to complete the dig: `dig_time_complete = 10000000.0` and no crack is
   shown (`src/client/game.cpp:3274-3287`, `:3330-3337`), so `INTERACT_DIGGING_COMPLETED` is
   never sent and the Factuanti dig hook never runs. The server would independently refuse
   ("dug_unbreakable", `serverpackethandler.cpp:1160-1172`).
5. Contrast: games that want hand-diggable nodes register hand groupcaps via Lua
   (`games/devtest/mods/basetools/init.lua:47-66`) or use `oddly_breakable_by_hand`/`dig_immediate`
   (e.g. `games/minetest_game/mods/doors/init.lua:518`). Factuanti loads **no Lua**
   (`game.conf`) and registers **no tools** — every item is emitted with `item_type: 0` (craft
   material), and the C++ adapter only maps `item_type == 1` to `ITEM_TOOL`, which Rust never
   emits (`factory_rust/src/nodes.rs:1005-1011`, `node_registration.cpp:211-212`).

**Consequence.** In the current build a stock-client player cannot obtain stone, coal, iron or
any other resource by hand or with any wielded item. Phase 0 (§5) is the designed path; it is
blocked until a fix lands (for example: native hand groupcaps for Factuanti, a starter tool, or
`oddly_breakable_by_hand`/`dig_immediate` groups on the resource nodes). The Tier-3 run must
record this blocker rather than work around it with cheats.

### Blocker B — the machine/chest UI is unreachable from the stock client

Verified facts:

1. The server opens Factuanti formspecs **only** on `INTERACT_USE`
   (`serverpackethandler.cpp:1338-1360` → `getFormspecForNode`, `formspec_bridge.cpp:137-155`).
2. The stock client sends `INTERACT_USE` only when the wielded item's definition has
   `usable == true` (`src/client/game.cpp:2791-2794`).
3. `usable` is set only from a Lua `on_use` callback (`src/script/common/c_content.cpp:115-117`);
   the `ItemDefinition` default is `false` (`src/itemdef.cpp:179`). Factuanti registers its items
   through C++ without `usable` → **no usable items exist**.
4. Right-clicking a Factuanti node instead sends `INTERACT_PLACE`: all nodes are `rightclickable`
   by engine default (`src/nodedef.cpp:355`; `node_registration.cpp` does not override it), and
   the client routes a right-click on a rightclickable node to `INTERACT_PLACE`
   (`game.cpp:3007-3010`). The server treats `INTERACT_PLACE` as a placement attempt
   (`serverpackethandler.cpp:1254-1336` → `tryNativeNodePlacement`), never as a formspec open.
5. The client-side meta-formspec fallback requires a node-metadata `"formspec"` key
   (`game.cpp:2995-3003`); Factuanti machines carry `"formspec_type"="factory_machine"` instead
   (`src/factuanti/machine_inventory.cpp:46`), which the stock client does not interpret.

**Consequence.** In the current build a stock-client player cannot open the furnace, purifier,
generator, boiler, miner or chest UI: they cannot insert fuel or ore, cannot select recipes, and
cannot collect machine outputs by hand (only via belts/machines, which themselves need inputs).
Every machine-feeding step in §5 is therefore marked **⚠ BLOCKED (B)** until a fix lands (for
example: an engine-side right-click→formspec hook for Factuanti nodes, or marking the Factuanti
node items `usable`).

> Honesty note: neither blocker is mentioned in the plan documents; both were found by tracing
> the stock client/server dig and interact paths against the registered node/item content. They
> are exactly the kind of gap the Tier-3 human run exists to surface ("No stock-client scenario
> has ever run" — roadmap §3.2). The §5 walkthrough and §6 checklist are written so the run can
> proceed the moment the blockers are fixed, and so a run executed today would fail honestly at
> phase 0 with reproducible evidence.

---

## 5. Survival chain walkthrough (designed path, bare hands → steam EU)

Item names below are the real `factuanti:`-prefixed names from the unified registry
(`factory_rust/src/content/items.rs`, node-backed entries derived from
`factory_rust/src/content/node_defs.rs:283-308`). Recipes are the real machine recipes from
`factory_rust/src/content/recipes.rs` and the real player crafts from
`factory_rust/src/content/crafts.rs`. Machine cycle times are in ticks (20 TPS = 50 ms/tick).

### Phase 0 — Bare hands: stone and coal  ⚠ BLOCKED (A) in the current build

**Goal:** first `factuanti:stone` and first coal, and milestone M0.

1. From spawn (flat world: the surface is `factuanti:stone` up to y ≈ 8), hold the dig key on a
   stone node. **Expected (designed):** the node drops `factuanti:stone`
   (`node_defs.rs:267` terrain stone, `item_ref` 3; drop via the non-ore dig path
   `factory_bridge.cpp:684-712`, `drop_item_id: -1` → the node itself, `nodes.rs:292-313`).
   **⚠ Current build:** the dig never completes — Blocker A (§4). No crack, no drop.
2. Dig downward to find a coal deposit: node `factuanti:ore_coal` ("Coal Deposit",
   `nodes.rs:642-663`), y-band −200…−5 (`ores.rs:44-53`). Each deposit node carries a finite
   counter (`ore_remaining`, initialized deterministically on first use from world seed +
   position + content: `ores.rs:188-247`, purity weights 40/35/20/5 for the four grades
   impure/normal/rich/pure = 25/50/75/100 %).
3. Dig the deposit node (hold dig key). **Designed behavior** (`factory_bridge.cpp:621-682`,
   `ores.rs:274-368` `plan_manual_dig`): one dig withdraws exactly **1 deposit unit**
   (`MANUAL_DIG_UNITS = 1`) and gives **one raw grade item** matching the deposit's purity:
   `factuanti:raw_coal_impure` / `_normal` / `_rich` / `_pure` (ids 200-203, `items.rs:358-389`).
   The deposit node is KEPT (it becomes stone only at initialized zero — a separate future
   increment). A full inventory refuses the whole dig before any mutation with the system chat
   "Inventory full — ore deposit left unchanged." (`serverpackethandler.cpp:1225-1234`).
4. **Milestone M0 "Coal Discovery"** fires on the first actual coal extraction (the batch
   records `DiscoverOre` with the canonical base resource id 2 — `ores.rs:144-153`,
   `ffi.rs:5420-5429`, `sim/mod.rs:811-815`, `:851-882`): chat announcement
   `[Factuanti] Coal found! You can now build steam power: pump + pipes + boiler + steam
   turbine.` (`progression.rs:61-64`, `:104-113`). M0 raises the progression ceiling to tier 1
   (`progression.rs:109-110`).

Repeat digs on the same deposit each yield 1 more raw item (the counter decrements per dig;
`ores.rs:364-367`). Gather roughly: ~30-40 stone (bootstrap crafts), a few coal (generator
fuel + steel), and enough raw iron/copper for plates (phase 3).

### Phase 1 — Stone bootstrap: the first four crafts

**Goal:** `furnace_mk1`, `chest`, `generator_coal`, `purifier_mk1` from hand-gathered stone.

Open the inventory (default key) and use the stock 3×3 crafting grid. All four crafts are
**shapeless** — the inputs may sit in any slots; the total must fit the 9-slot grid
(`crafts.rs:20-33`, `MAX_CRAFT_INPUTS = 9`; the C++ adapter expands multi-input crafts into
per-slot entries, `src/factuanti/craft_registration.cpp:30-50`):

| Output | Count | Inputs (real names) | Source |
|---|---:|---|---|
| `factuanti:furnace_mk1` | 1 | `factuanti:stone` × 8 | `crafts.rs:54` |
| `factuanti:chest` | 1 | `factuanti:stone` × 8 | `crafts.rs:55` |
| `factuanti:generator_coal` | 1 | `factuanti:stone` × 9 | `crafts.rs:56` |
| `factuanti:purifier_mk1` | 1 | `factuanti:stone` × 9 | `crafts.rs:57` |

Notes:

- The guide 11a's original ×10 (generator) / ×12 (purifier) stone costs were **capped at the
  3×3 grid maximum of 9** (`crafts.rs:5-11`, `:56-57`; test
  `tier1_bootstrap_is_stone_single_input`, `crafts.rs:270-285`). Counts are explicitly "tunable
  balance" (`crafts.rs:8-11`).
- **No progression gate blocks these crafts today.** The full 24-craft set is registered but
  **not unlock-gated** (roadmap §register F06: "Full craft set landed (not gated)"; F10
  enforcement is staged — `progression.rs:181-229` rule functions carry
  `#[allow(dead_code)] // F10: staged for enforcement`). The intended gate (node `unlock_tier`
  1 for furnace/generator/purifier, unlocked by M0 coal discovery — `node_defs.rs:319-348`) is
  content, not active enforcement, in the current build. Record this honestly in the run log.
- Craft verification (the stock engine rejects an 8-stone furnace with 7 stones — guide 11a F06
  §6 C++ test 1).

### Phase 2 — Coal generator: the Tier-1 power bridge  ⚠ feeding it is BLOCKED (B)

**Goal:** the first EU on the power grid, fuel-driven (F05).

1. Wield `factuanti:generator_coal` and right-click the ground next to your work area. The
   server places it (`placement.cpp:74-170`) and the `MEET_ADDNODE` hook registers it as
   `MachineType::Generator` **and** a power generator node
   (`node_defs.rs:221-226` dual role; `sim/mod.rs:249-275` `add_machine`: the generator's power
   node starts at **zero** production — "no free power", `mod.rs:255-262`).
2. **Fuel it** — designed path: right-click the generator → formspec "Coal Generator (x,y,z)"
   with `Production: <N> EU/tick` and a single **Fuel:** slot (`formspec.rs:246-267`; node
   input size 1, `nodes.rs:198-226`). Drag any coal into the fuel slot.
   **⚠ Current build:** the formspec cannot be opened — Blocker B (§4). There is no other
   stock-client way to insert fuel (belts could insert into a machine input list in principle —
   `belt.rs:451-529` — but getting items onto a belt itself requires a machine output or the
   blocked UI, so no bypass exists).
3. **Production (verified):** each tick `update_coal_generators` consumes up to
   `GEN_FUEL_HEAT_PER_TICK = 4` heat units from the fuel slot and produces
   `heat × EU_PER_FUEL_HEAT` EU, where `EU_PER_FUEL_HEAT = GENERATOR_PRODUCTION_EU /
   BOIL_FUEL_HEAT = 100 / 4 = 25` (`sim/mod.rs:97-104`, `:786-803`;
   `power.rs:13` `GENERATOR_PRODUCTION_EU = 100`). Fuel heat table (`machine.rs:140-161`
   `fuel_heat`): purified `factuanti:coal` = 4, `raw_coal_pure` = 4, `raw_coal_rich` = 3,
   `raw_coal_normal` = 2, `raw_coal_impure` = 1. So per tick: purified/pure coal → **100
   EU/tick**, rich → 75, normal → 50, impure → 25. Unfueled → 0 EU and no `ProducePower`
   progress (`mod.rs:778-786` doc comment, F05).
4. **Powering machines:** every machine is a power-grid consumer node at its own position and
   the generator is a producer node (`mod.rs:249-275`); networks are 6-neighbour BFS over power
   nodes (`power.rs:283-331`). A machine is powered when its network's satisfaction
   (production/demand) ≥ 1.0 at the default priority 128 (`power.rs:176-214`, `:353-358`;
   `DEFAULT_PRIORITY = 128`, `power.rs:17`). **Practical rule:** place machines directly
   adjacent to the generator (or chain `factuanti:power_pole` nodes between them) so generator
   and machines share one network.
5. Milestone side-effect: placing the generator fires `noteNodeBuilt("factuanti:generator_coal")`
   (`server.cpp:1668-1674`) — recorded, but no milestone condition references the generator
   (M0 is coal discovery, M1 is the turbine), so no chat message.

### Phase 3 — Ore processing: purifier + furnace chain  ⚠ UI BLOCKED (B)

**Goal:** concentrate items and ingots/plates from raw ore. This is the core survival loop.

**3a. Place the processing machines.** Wield and right-click to place `factuanti:purifier_mk1`
and `factuanti:furnace_mk1` adjacent to the generator (same power network; draw 25 and 50 EU/t
respectively — `machine.rs:166-184`). Both are recipe machines (`node_defs.rs:213-220`).

**3b. Understand the ore pipeline (real names).** Deposits yield **raw grade items**; the
purifier converts 4 raw → **concentrate + crushed gangue**; the smelting recipes consume the
**concentrate** items (the `*_ore` / `coal` items in `recipes.rs` ARE the purified concentrates —
`recipes.rs:494-496` comment, `items.rs:345-357`):

| Raw mined item (grade) | Purifier output (per 4 raw) | Concentrate item |
|---|---|---|
| `factuanti:raw_coal_{impure,normal,rich,pure}` (200-203) | 1-4× `factuanti:coal` + 3-0× `factuanti:gangue` | `factuanti:coal` (id 2) |
| `factuanti:raw_iron_ore_{…}` (208-211) | 1-4× `factuanti:iron_ore` + 3-0× `factuanti:gangue` | `factuanti:iron_ore` (id 10) |
| `factuanti:raw_copper_ore_{…}` (216-219) | 1-4× `factuanti:copper_ore` + 3-0× `factuanti:gangue` | `factuanti:copper_ore` (id 11) |

Yield by grade (`recipes.rs:480-534`: concentrate count = grade index + 1, gangue = 4 − that;
`PURIFIER_TIME_TICKS = 60`): impure → 1 concentrate + 3 gangue; normal → 2 + 2; rich → 3 + 1;
pure → 4 + 0. Gangue is `factuanti:gangue` (id 260, `items.rs:614-624`), a byproduct usable as
concrete aggregate (beyond this guide's scope).

**3c. Run the purifier.** Designed UI: right-click the purifier → machine formspec
(`formspec.rs:134-244`) → in the **Recipe:** textlist click the row for the raw grade you hold,
e.g. `4x factuanti:raw_iron_ore_normal -> 2x factuanti:iron_ore + 2x factuanti:gangue
(60 ticks)` (row click sends `recipe_list=CHG:<idx>`, 1-based, applies immediately —
`ffi.rs:1188-1196`). Drag ≥ 4 raw items into the **Input:** list. The machine runs
(`State: Running`, progress bar) and every 60 ticks consumes 4 raw and adds concentrate +
gangue to the **Output:** list (hint-only worker + drained-batch commit —
`machine.rs:270-382`, `machine.rs:76-83`). Collect outputs by drag.
**⚠ Current build:** the formspec cannot be opened — Blocker B.

**3d. Run the furnace (smelting).** Real furnace recipes (`recipes.rs:152-213`), selected the
same way via the textlist (rows are the registry-ordered furnace recipes —
`apply_recipe_index` filters by machine type, `mod.rs:999-1015`):

| Recipe (textlist row content) | Ticks | Source |
|---|---:|---|
| `factuanti:iron_ore -> factuanti:iron_ingot` | 60 | `recipes.rs:155-162` |
| `factuanti:copper_ore -> factuanti:copper_ingot` | 60 | `recipes.rs:163-170` |
| `factuanti:iron_ingot -> factuanti:iron_plate` | 40 | `recipes.rs:198-205` |
| `factuanti:copper_ingot -> factuanti:copper_plate` | 40 | `recipes.rs:206-213` |
| `2x factuanti:iron_ingot + factuanti:coal -> factuanti:steel_ingot` | 120 | `recipes.rs:188-195` |
| `factuanti:silver_ore -> factuanti:silver_ingot` | 80 | `recipes.rs:171-178` |
| `factuanti:gold_ore -> factuanti:gold_ingot` | 80 | `recipes.rs:179-186` |

Important: the steel recipe's coal input is the **purified** `factuanti:coal` (id 2) — raw coal
grades are NOT valid smelting inputs (recipe slots match exact item ids — `machine.rs:298-325`).
Raw coal must be purified first (3b) to make steel. Raw coal IS acceptable as direct generator/
boiler fuel (fuel table, `machine.rs:152-161`).

**3e. Automate mining with a drill (miner).** Craft `factuanti:miner_mk1` (phase 5), place it
**directly on top of a deposit node** (the node below must be `factuanti:ore_*`): the placement
hook calls `updateMinerTarget` (`server.cpp:1676-1678` → `factory_bridge.cpp:347-388`), which
computes the deterministic target (raw grade item + remaining + purity from content + seed +
position, preferring the actual initialized counter). The drill then runs without any recipe:
every `MINER_CYCLE_TICKS = 60` ticks it extracts **1 raw grade item** into its output list
(`machine.rs:384-437` `tick_miner`; `DRILL_YIELD_UNITS = 1`, `ores.rs:276-280`), drawing 30 EU
(`machine.rs:171`). It stops (`NoInput`) when the deposit is exhausted or the target is cleared.
With a belt or machine adjacent, the drill's outputs are ejected automatically (3f).

**3f. Belts and machine-to-machine logistics (optional but designed).**
- `eject_machine_outputs`: each tick, a machine with a non-empty output slot ejects **1 item**
  to a neighbouring belt or machine (fixed neighbour order; backpressure if no target) as a
  hint-only `TransferIntent` that the drained batch commits atomically
  (`belt.rs:307-397`).
- `belt_mk1`: speed 8 progress-units/tick, capacity 4 items, crosses 255 in ~32 ticks (1.6 s)
  (`belt.rs:21-28`); items travel toward `target_pos = pos + direction.offset()`
  (`belt.rs:124-132`). Direction is `param2 & 7`: 0=North(−Z), 1=East(+X), 2=South(+Z),
  3=West(−X) (`belt.rs:85-96`). At placement, `param2` is computed by `placementParam2` as the
  cardinal direction `under − player_node_pos` (`src/factuanti/placement.cpp:44-72`,
  `:139-142`). **Derived rule (verify in-game):** this makes the belt travel horizontally
  *toward the player who placed it* — i.e. seemingly opposite to the usual "belt points where
  you face" convention. Stand on the side you want the belt to travel *toward*, and place the
  belt looking back at it; confirm the direction visually before building long lines. There is
  no wrench/rotation tool in the current content.
- Arrived belt items transfer to belts/logistics directly, or to machines/chests via a typed
  `TransferIntent` committed by the drained batch (native list validation, whole-stack
  backpressure) (`belt.rs:441-529` `resolve_transfer`).
- So the designed automation line is: **miner (on deposit) → belt → furnace/purifier input**,
  and **furnace output → belt → chest**, all without opening any UI after initial feeding.
  **⚠ Current build:** initial feeding of any machine requires the blocked UI (B); once items
  are inside a machine network the chain runs itself.

### Phase 4 — Components and steel (hand crafts + furnace)  ⚠ feeding furnaces BLOCKED (B)

**Goal:** gears, wire, steel — the inputs of every steam-era machine.

Hand crafts (shapeless, 3×3 grid — `crafts.rs:58-61`; these deliberately break the
assembler↔electronics cycle: "gear/wire come from plates, never from a machine output"):

| Output | Count | Inputs | Source |
|---|---:|---|---|
| `factuanti:gear` | 2 | `factuanti:iron_plate` × 1 | `crafts.rs:60` |
| `factuanti:wire` | 2 | `factuanti:copper_plate` × 1 | `crafts.rs:61` |

Steel: furnace recipe `2× factuanti:iron_ingot + factuanti:coal -> factuanti:steel_ingot`
(120 ticks, `recipes.rs:188-195`) — requires purified coal from the purifier (3b). The
assembler machine recipes `2x iron_plate -> gear` (60 t, `recipes.rs:216-223`) and
`copper_plate -> 2x wire` (30 t, `recipes.rs:224-231`) exist for later automation; the hand
crafts above are the survival path and need no assembler.

### Phase 5 — Steam-era machine crafting (all Tier-1 materials, no electronics)

**Goal:** craft every machine needed for the steam chain. These crafts use only tier-1
materials — "The first assembler must be craftable before any circuit board exists" is the
same principle (`crafts.rs:62-63`); the acyclicity of the whole acquisition graph is proven by
test `acquisition_graph_has_no_circular_dependency` (`crafts.rs:360-412`).

Real crafts (`crafts.rs:64-111`), all shapeless, all fitting the 3×3 grid:

| Output | Count | Inputs | Source |
|---|---:|---|---|
| `factuanti:miner_mk1` | 1 | `iron_plate`×3 + `gear`×3 + `copper_plate`×2 | `crafts.rs:64-72` |
| `factuanti:belt_mk1` | 2 | `iron_plate`×1 + `gear`×1 | `crafts.rs:73-77` |
| `factuanti:boiler` | 1 | `iron_plate`×4 + `gear`×3 | `crafts.rs:78-82` |
| `factuanti:pump` | 1 | `iron_plate`×2 + `gear`×2 + `copper_plate`×2 | `crafts.rs:83-91` |
| `factuanti:pipe` | 2 | `iron_plate`×1 | `crafts.rs:92` |
| `factuanti:steam_turbine` | 1 | `iron_plate`×3 + `gear`×3 + `steel_ingot`×2 | `crafts.rs:93-101` |
| `factuanti:power_pole` | 1 | `iron_plate`×1 + `wire`×3 | `crafts.rs:102-106` |
| `factuanti:tank` | 1 | `iron_plate`×4 + `gear`×1 | `crafts.rs:107-111` |

(All inputs are `factuanti:`-prefixed; abbreviated above for the table.)

**Intended placement gates (not enforced today):** the steam-era nodes carry F10 `unlock_tier`
1 — `generator_coal`, `steam_turbine`, `furnace_mk1`, `purifier_mk1`, `miner_mk1`, `boiler`,
`pump`, `pipe`, `tank` (`node_defs.rs:324-333`) — i.e. placeable once the ceiling ≥ 1 (M0 coal
discovery; `progression.rs:104-113`, rule U3 `node_placeable` `progression.rs:215-220`). Tier 0
(always placeable): `chest`, `belt_mk1`, `power_pole` (`node_defs.rs:320-323`). **But F10
enforcement is staged, not wired** (`progression.rs:181-194` section comment: the C++ adapter
that refuses locked crafts/placements is "a follow-up"; roadmap register F10: "enforcement
remains"). In the current build a player can craft and place everything from the start; the
milestone chain is advisory (chat + `/factuanti_tech` view). Record this in the run log.

### Phase 6 — The steam chain: pump → boiler → steam turbine ("steam EU")

**Goal:** the acceptance criterion. Water in, steam out, EU on the grid.

**6a. Place the fluid network.**
- `factuanti:pump` — place it **anywhere** (no water source required). Verified: the fluid tick
  treats the pump as an **infinite source in phase 4b** — it injects `PUMP_RATE = 5` water
  units/tick into itself up to its own capacity 100, with no check for an adjacent
  `factuanti:water_source` (`fluid.rs:45-46`, `:308-327`). This is a documented simulation
  simplification; the guide does not hide it.
- `factuanti:pipe` ×N — connect pump → boiler (and boiler → turbine). Fluid networks are 6-neighbour
  BFS over fluid nodes (`fluid.rs:179-292`); levels equalize between connected nodes like
  communicating vessels, at most `EQUALIZE_STEP = 10` units/node/tick (`fluid.rs:54-55`,
  `:365-434`). Pipe capacity 100, boiler 500, turbine 200, tank 1000 (`fluid.rs:79-142`).
- `factuanti:boiler` — dual-role node (machine + fluid — `node_defs.rs:227-232`); placing it
  registers both the fluid node and the machine whose **input slots hold the fuel**
  (`sim/mod.rs:554-577`, `:688-701`).
- `factuanti:steam_turbine` — fluid-only node (`node_defs.rs:252`); placing it also registers a
  **power-grid generator node at the turbine position** with production 0, updated every tick
  from steam (`sim/mod.rs:563-568`).

**6b. Fuel the boiler.** Designed UI: right-click the boiler → formspec with the fuel input
slots (boiler `inventory_input_size = 2`, `nodes.rs:505-533`); drag coal in. Acceptable fuels
and heat per item (`machine.rs:146-161`): purified `factuanti:coal` 4, `raw_coal_pure` 4,
`raw_coal_rich` 3, `raw_coal_normal` 2, `raw_coal_impure` 1 — so **any raw coal grade works**;
4 impure raw coal = 1 purified coal = 1 boil.
*UI honesty note:* because the boiler is registered as a machine, `build_node_formspec` returns
the **machine-style** formspec (state + "Input:" slots + inventory — `formspec.rs:64-73`,
`:134-244`); the fluid-gauge/"Fuel:"-labelled variant (`formspec.rs:269-312`) is what the
fluid-only test boiler shows (`formspec.rs:675-683`). Functionally the coal goes into the input
slots either way (`tick_boilers` reads the machine input — `mod.rs:707-718`).
**⚠ Current build:** Blocker B — the boiler UI cannot be opened.

**6c. Watch the boiler boil (verified mechanics).** `tick_boilers` (`mod.rs:701-759`): with
water in the boiler node and heat available in its fuel slots, temperature rises +1/tick; at
`BOIL_TEMPERATURE = 100` (`fluid.rs:52`) it converts `min(volume, 100)` units to **Steam** and
consumes `BOIL_FUEL_HEAT = 4` heat units (`machine.rs:163-164`, `mod.rs:727-748`). Without
fuel the temperature drops to 0 (`mod.rs:749-752`). At 20 TPS: ~5 s per boil while fueled.
The boiler node's fluid type flips Water → Steam and back when emptied (`mod.rs:754-757`).

**6d. Steam → EU at the turbine (the acceptance moment).** `FluidGridManager::tick`
(`fluid.rs:308-363`): each turbine with Steam consumes up to 5 units/tick and produces
`steam × eu_per_steam` EU with `eu_per_steam = 5` (`fluid.rs:131-142`) → **≤ 25 EU/tick per
turbine**. `tick_fluids` injects that EU into the power grid via `set_node_production` at the
turbine position and accumulates `total_eu_produced` (`mod.rs:658-686`). Machines in the
turbine's power network (adjacent, or via `power_pole`) are then powered by **steam EU** —
the same `is_machine_powered` path as the coal generator (phase 2 step 4).

**6e. Milestone M1 "Steam Power".** Placing `factuanti:steam_turbine` fires
`noteNodeBuilt("factuanti:steam_turbine")` (`server.cpp:1668-1674`) → milestone condition
`BuildMachine("factuanti:steam_turbine")` (`progression.rs:114-123`) → chat announcement
`[Factuanti] Steam power online! Electric machines unlocked. Explore deeper for limestone and
silica.` (`progression.rs:64-66`), ceiling → tier 2. **Honesty note:** M1's condition is the
turbine's *placement*, not verified steam flow — a turbine placed without water/fuel produces 0
EU. The checklist therefore requires the observable steam chain (6f) in addition to the chat
message.

**6f. Observe and prove "steam EU".**
- Right-click the turbine (once UI access is fixed) → fluid formspec shows `Fluid: Steam` and
  the level gauge (`formspec.rs:269-312`, `fluid_type_text` `:38-46`).
- Prove EU: place a machine **adjacent only to the turbine** — no coal generator in that power
  network — fuel/feed it, select a recipe, and observe `State: Running` instead of `No Power!`
  (`machine.rs:215-220`, `formspec.rs:28-36`). Good candidates with one turbine (≤ 25 EU/tick):
  the `purifier_mk1` (25 EU draw — satisfaction 25/25 = 1.0, powered — `machine.rs:183`,
  `power.rs:193-202`) or a 20 EU electric furnace. A `furnace_mk1` (50 EU) is **not** powered by
  a single turbine at the default priority 128: satisfaction 0.5 → load-shed cutoff 127 cuts
  priority 128 (`power.rs:205-214`); two turbines (2×25 = 50 EU → satisfaction 1.0) or a fueled
  generator alongside are needed. Alternatively observe `total_eu_produced` advancing (Rust-side;
  the generator formspec shows production for generator nodes — `formspec.rs:246-254` — while
  the turbine's EU is grid-injected without a dedicated player-facing readout in the current UI).

### Phase 7 — Beyond the acceptance criterion (context only)

Not required for Tier-3, listed so the reviewer sees the intended continuation
(`progression.rs:124-177`, roadmap §1):

- **M2 Electrification** — produce 10,000 EU total (`ProducePower(10_000)`,
  `progression.rs:124-133`); at the turbine's ≤ 25 EU/tick that needs ≥ 400 ticks of continuous
  steam flow (~20 s at 20 TPS) — or a fueled coal generator at 100 EU/tick (100 ticks, ~5 s).
- **M3 Renewable Energy** — build `factuanti:solar_panel` (tier-2 craft: glass×2 +
  silver_ingot + copper_plate×2 via assembler recipe `recipes.rs:369-380`; solar = DynamicGenerator
  30 EU/t at zenith, day/night-scaled — `node_defs.rs:240-245`, `mod.rs:761-776`).
- **Tier 2/3 machines** — `electric_furnace`, `assembler_mk1`, `mixer`, `battery`,
  `wind_turbine` (40 EU), `sorter`/`merger`/`splitter`, `refinery`, `enricher`
  (`crafts.rs:112-207`, `node_defs.rs:334-348`); electronics chain silica → glass/silicon →
  wafers → circuits → processor (`recipes.rs:323-406`).
- **Tier 3/4** — uranium enrichment, oil refining, rocket parts, launch (`recipes.rs:408-478`;
  milestones M5/M6 are inert F18/F19 sinks — `progression.rs:154-177`).

---

## 6. Tier-3 human-run checklist

Run this on an unmodified stock client against `factuantiserver`, fresh world, empty inventory.
Tick a box only with the recorded evidence (chat line, formspec state, inventory contents).
If a step is blocked by §4, record the blocker instead of ticking — a Tier-3 row flips to
EXECUTED only with a recorded run (WP3 plan §3 Phase D).

### Stage 0 — Environment and honesty preconditions
- [ ] Stock client (unmodified fork binary), `factuantiserver` + `factuanti` game, fresh world,
      `mg_name = flat`; no Lua mod loaded (`game.conf`).
- [ ] Player starts with an empty inventory; no `/give`, no creative, no FFI, no admin privs.
- [ ] `/factuanti_tech` opens the read-only tech tree: 7 milestones, `tech ceiling 0`, all
      pending (`formspec.rs:748-776`).
- [ ] §4 blockers re-checked against the build under test; each blocker's status (present/fixed)
      recorded with the commit hash.

### Stage 1 — Manual gathering (⚠ BLOCKED by A in the current build)
- [ ] Dig `factuanti:stone` from the surface; item appears in inventory.
- [ ] Locate `factuanti:ore_coal` (y −200…−5) and dig it: one
      `factuanti:raw_coal_<grade>` per dig, grade matching the deposit purity; node kept.
- [ ] First coal dig → chat `[Factuanti] Coal found! You can now build steam power: pump +
      pipes + boiler + steam turbine.` (M0; `/factuanti_tech` now shows ceiling 1).
- [ ] Full-inventory dig refusal: chat `Inventory full — ore deposit left unchanged.`, node and
      counter unchanged (`serverpackethandler.cpp:1225-1234`, `ores.rs:359-362`).
- [ ] Gather raw iron/copper deposits (`factuanti:ore_iron` y −300…−10, `factuanti:ore_copper`
      y −300…−20) → raw grade items.

### Stage 2 — Stone bootstrap crafts
- [ ] Craft `factuanti:furnace_mk1` (stone×8), `factuanti:chest` (stone×8),
      `factuanti:generator_coal` (stone×9), `factuanti:purifier_mk1` (stone×9) in the 3×3 grid
      (shapeless).
- [ ] Negative control: 7 stones do NOT craft the furnace (guide 11a F06 §6).
- [ ] No unlock denial observed (F10 enforcement staged — record as expected-if-fixed-later).

### Stage 3 — Coal generator (Tier-1 power bridge)  (⚠ feeding BLOCKED by B)
- [ ] Place `factuanti:generator_coal` adjacent to the work area; formspec title
      "Coal Generator (x,y,z)" (once UI access exists).
- [ ] Fuel slot accepts any coal grade; `Production:` reads 100/75/50/25 EU/tick for
      purified/pure, rich, normal, impure coal respectively (`mod.rs:786-803`, `machine.rs:152-161`).
- [ ] Unfueled generator shows 0 EU/tick and powers nothing (F05: no free power).
- [ ] A `furnace_mk1` placed adjacent to the fueled generator shows `State:` other than
      `No Power!` once a recipe is selected and inputs present.

### Stage 4 — Ore processing chain  (⚠ BLOCKED by B)
- [ ] Purifier recipe row selected (e.g. `4x factuanti:raw_iron_ore_normal -> 2x
      factuanti:iron_ore + 2x factuanti:gangue (60 ticks)`); 4 raw consumed, concentrate +
      gangue produced per grade table (`recipes.rs:480-534`).
- [ ] Furnace rows: `iron_ore -> iron_ingot` (60 t), `iron_ingot -> iron_plate` (40 t),
      `copper_ore -> copper_ingot` (60 t), `copper_ingot -> copper_plate` (40 t),
      `2x iron_ingot + coal -> steel_ingot` (120 t) — all produce the named outputs.
- [ ] Raw grade items are refused as furnace input (only concentrates smelt — exact-id matching).
- [ ] (Optional automation) `miner_mk1` placed over a deposit extracts 1 raw item / 60 ticks;
      output ejects to an adjacent belt/machine; belt carries it into the next machine's input.
- [ ] Belt direction verified against the §5 phase 3f derived rule (document the actual
      behaviour observed).

### Stage 5 — Components and steam-era crafts
- [ ] Hand-craft `gear`×2 (iron_plate×1) and `wire`×2 (copper_plate×1).
- [ ] Craft all eight steam-era machines with the exact inputs of §5 phase 5
      (`crafts.rs:64-111`): miner_mk1, belt_mk1×2, boiler, pump, pipe×2, steam_turbine,
      power_pole, tank.

### Stage 6 — Steam chain ("steam EU")  (⚠ BLOCKED by B)
- [ ] Pump placed (any position — infinite-source simplification recorded), pipes connect
      pump → boiler → turbine; fluid formspecs show Water rising through the network.
- [ ] Boiler fueled with coal (any grade); after ~100 ticks of heat the boiler fluid flips to
      **Steam** (`mod.rs:727-748`), fuel consumed at 4 heat/boil.
- [ ] Steam reaches the turbine; turbine consumes ≤5 steam/tick and injects EU
      (`fluid.rs:329-356`, `mod.rs:668-684`).
- [ ] Placing `factuanti:steam_turbine` fires chat `[Factuanti] Steam power online! Electric
      machines unlocked. Explore deeper for limestone and silica.` (M1; ceiling 2).
- [ ] A machine powered ONLY by the turbine (adjacent, no coal generator in its network; e.g.
      `purifier_mk1` at 25 EU draw) runs on steam EU (`State: Running`).

### Stage 7 — Acceptance
- [ ] **Steam EU reached without cheats** — all of: M1 chat message observed; steam verifiably
      flowing (boiler/turbine fluid state); turbine EU verifiably powering a machine; entire run
      executed with hand gathering, hand crafting, native placement, native machine UIs, belts
      and drill mining only.
- [ ] No `/give`, no creative, no direct FFI, no admin commands used at any point (self-attested
      + server log reviewed).
- [ ] Restart the server mid-run and after M1: crafts, inventories, deposit counters, machine
      states and milestones reconstruct consistently (F08 persistence; guide 11a F06 §6
      stock-client acceptance).
- [ ] Run recorded: build/commit hash, timestamps, logs, screenshots of each evidence item —
      filed per WP3 §3 increment 3.7 (F06 "craft action veto + SURVIVAL.md progression" flips to
      EXECUTED only with this recorded run).

---

## 7. Source-grounding appendix

Every specific in this guide comes from the files below. A reviewer can verify each step by
reading the cited symbol.

**Rust content — `factory_rust/src/content/`**
- `crafts.rs` — `load_all_crafts` (the 24 shapeless player crafts; stone bootstrap ×8/×8/×9/×9,
  gear/wire component crafts, steam-era machines, tier-2/3 machines), `MAX_CRAFT_INPUTS = 9`,
  `validate_crafts`, acyclicity + bootstrap tests. Grounds: §5 phases 1, 4, 5 tables; the
  "not unlock-gated" claim.
- `recipes.rs` — `load_all_recipes`: Tier-1 metallurgy (ore→ingot 60 t, ingot→plate 40 t,
  steel 120 t), electric-furnace 2× variants, limestone/silica/electronics chains, purification
  block (`PURIFIER_TIME_TICKS = 60`, `RESOURCES`/`GRADES` 4-raw→concentrate+gangue yield table),
  gangue concrete. Grounds: §5 phase 3 recipe/yield tables, phase 4 steel.
- `progression.rs` — `load_milestones` (M0 `DiscoverOre(2)` … M6), `MESSAGE_TEXTS` (the exact
  chat messages), `tech_ceiling`, rules U1/U2/U3 (`#[allow(dead_code)]` — staged, not enforced).
  Grounds: §1, §5 phases 0/2/5/6 milestone claims and the "advisory only" honesty notes.
- `items.rs` — `ItemRegistry::load` (all `factuanti:` item names/ids/tiers; raw-grade id scheme
  200+resource×8+grade; gangue 260; node-backed derivation). Grounds: every item name in §5.
- `node_defs.rs` — `NodeRegistry::load` (node roles: machine/belt/power/fluid/logistics/ore/
  terrain/container; `NODE_ITEM_IDS`; `NODE_UNLOCK_TIERS` F10 table; boiler/generator dual roles).
  Grounds: §5 node roles, placement tiers, unlock-tier honesty notes.
- `ores.rs` — `ORE_DEPOSITS` (8 deposits, y-bands, amounts, purity weights),
  `compute_ore_purity`, `deposit_init_candidate`, `MANUAL_DIG_UNITS = 1`, `DRILL_YIELD_UNITS = 1`,
  `plan_manual_dig` (conservation rules), `OreIdentity`/`raw_item_name`, `ORE_BASE_RESOURCE_ITEMS`
  (DiscoverOre ids). Grounds: §5 phases 0, 3e; §2 depth bands.

**Rust simulation — `factory_rust/src/sim/`**
- `machine.rs` — `MachineType`, `Machine::tick`/`tick_process`/`tick_miner`, `power_draw` table
  (Miner 30, Furnace 50, Purifier 25, Boiler 0 …), `MINER_CYCLE_TICKS = 60`, `fuel_heat` table,
  `BOIL_FUEL_HEAT = 4`, `stack_limit`, hint-only `cycle_pending` worker. Grounds: §5 phases 2-3,
  6c-6d mechanics.
- `recipe.rs` — `Recipe`/`RecipeSlot` (≤4 inputs/outputs), `RecipeRegistry` (sequential ids,
  registry order = textlist order). Grounds: §3 recipe selection, §5 phase 3.
- `belt.rs` — `BELT_MK1_SPEED = 8`, `BELT_CAPACITY = 4`, `BeltDirection::from_param2`/`offset`,
  `eject_machine_outputs` (hint-only TransferIntent), `tick_belts`, `resolve_transfer`,
  `insert_into_machine_input`/`machine_input_can_accept`. Grounds: §5 phase 3f.
- `power.rs` — `GENERATOR_PRODUCTION_EU = 100`, `DEFAULT_PRIORITY = 128`, `PowerNetwork`
  satisfaction/load-shedding, `PowerGridManager` BFS networks, `is_machine_powered`. Grounds:
  §5 phase 2 step 4, phase 6f.
- `fluid.rs` — `PUMP_RATE = 5`, `TANK_CAPACITY = 1000`, `BOIL_TEMPERATURE = 100`,
  `EQUALIZE_STEP = 10`, node capacities (pipe 100/boiler 500/turbine 200), `eu_per_steam = 5`,
  `FluidGridManager::tick` (pump infinite source, turbine steam→EU, equalization). Grounds:
  §5 phase 6.
- `mod.rs` — `add_machine` (generator zero-production start), `add_fluid_node` (turbine power
  node), `tick_fluids` (EU injection + `total_eu_produced`), `tick_boilers` (heat/boil loop,
  `consume_fuel`), `update_coal_generators` (`GEN_FUEL_HEAT_PER_TICK`, `EU_PER_FUEL_HEAT`),
  `note_ore_mined`/`note_node_built`/`check_milestones`, `apply_recipe_index`, F10 query
  wrappers (staged). Grounds: §5 phases 2, 6, 7; milestone plumbing.

**Rust UI/commands — `factory_rust/src/ui/formspec.rs`, `factory_rust/src/command.rs`**
- `build_node_formspec` dispatch (machine → generator → fluid → container), machine formspec
  (state/progress/nodemeta lists/recipe textlist/decorative button), generator formspec
  (Production + Fuel slot), fluid formspec (gauge + boiler fuel slot), tech-tree formspec
  (read-only). Grounds: §3, §5 phases 2-6 UI descriptions, checklist evidence items.
- `command.rs` — `factuanti_tech` registration (no privilege), `tech_handler`. Grounds: §2, §3.

**Rust node/item registration — `factory_rust/src/nodes.rs`**
- `get_node_definitions` (every node: drawtype, tiles, groups `cracky`/`crumbly`/factory,
  `has_inventory`, inventory sizes, `has_formspec`, `drop_item_id`), `get_item_definitions`
  (plain items only, `item_type: 0` — no tools). Grounds: §4 blockers A/B, §5 node names/sizes.

**C++ integration — `src/factuanti/`, engine hooks**
- `node_registration.cpp` — `nodeRegisterCallback` (groups mapping, ITEM_NODE items,
  `node_placement_prediction`), `registerItemsFromRust` (`item_type == 1` → ITEM_TOOL, never
  emitted), `registerContentAliases` (mapgen_* → factuanti:*). Grounds: §2, §4.
- `craft_registration.cpp` — `registerCraftsFromRust` (shapeless expansion, 3×3 bound, output
  counts). Grounds: §5 phase 1, §3.
- `ore_registration.cpp` — `registerOreDeposits` (OreManager ORE_SCATTER from Rust content),
  `ensureOreMetadata` (native counter init), purity/raw-item adapters. Grounds: §2, §5 phase 0.
- `factory_bridge.cpp` — `digFactuantiNode` (manual-dig batch routing, refusals),
  `updateMinerTarget` (drill target from the node below), `noteOreMined`/`noteNodeBuilt`,
  `drainMilestoneMessages`. Grounds: §3, §5 phases 0, 2, 3e, 6e.
- `placement.cpp` — `tryNativeNodePlacement` (buildable_to mirror, protection, param2,
  one-item consumption), `placementParam2` (belt/logistics direction formula). Grounds: §3,
  §5 phase 3f.
- `formspec_bridge.cpp` — `getFormspecForNode`, `buildFormspecFormname` ("factuanti x y z"),
  `handleFormspecSubmit` (inventory sync + serialized fields), `trackFormspec`,
  `refreshOpenFormspecs`. Grounds: §3.
- `machine_inventory.cpp` — `createMachineMetadata` (input/output lists, `formspec_type`).
  Grounds: §4 blocker B point 5.

**Engine hooks (this fork)**
- `src/network/serverpackethandler.cpp` — dig validation (`getDigParams` + hand fallback +
  "dug_unbreakable"), `digFactuantiNode` hook on `INTERACT_DIGGING_COMPLETED`,
  `INTERACT_PLACE` native placement fallback, `INTERACT_USE` Factuanti formspec path.
  Grounds: §3, §4 blockers A/B.
- `src/client/game.cpp` — `handleDigging` (dig params, `!diggable` → 10 000 000 s),
  `usable && DIG` → `INTERACT_USE` gate, `nodePlacement` (meta-formspec check, rightclickable →
  `INTERACT_PLACE`). Grounds: §4 blockers A/B.
- `src/tool.cpp` — `getDigParams` (groupcap matching, `dig_immediate`). Grounds: §4 A.
- `src/itemdef.cpp` — hand (`""`) default `ToolCapabilities` (empty groupcaps), `usable`
  default false. Grounds: §4 A/B.
- `src/nodedef.cpp` — `rightclickable = true` engine default. Grounds: §4 B.
- `src/script/common/c_content.cpp` — `def.usable = lua_isfunction(on_use)` (Lua-only). Grounds: §4 B.
- `src/server.cpp` — startup registration order (nodes/items/ores/crafts before `initHashes`),
  `MEET_ADDNODE` hooks (`noteNodeBuilt`, `onMachinePlaced`, `updateMinerTarget`), milestone
  chat broadcast, formspec refresh loop, `/factuanti_tech` transport. Grounds: §2, §3, §5.
- `src/mapgen/mapgen_flat.cpp`, `src/mapgen/mapgen.cpp`, `src/mapgen/mapgen_flat.h` — flat
  strata (stone ≤ ground_level), `placeAllOres` call, default `mg_flags` (ores on),
  `ground_level = 8` default. Grounds: §2.
- `games/devtest/mods/basetools/init.lua` — contrast case: a game registering hand groupcaps via
  Lua (Factuanti has none). Grounds: §4 A.
- `games/factuanti/game.conf` — no-Lua declaration, `mg_name = flat`. Grounds: §2.

**Plan documents (intent, not content)**
- `.kilo/plans/factuanti-wp3-f09-stock-client-harness.md` — increment 3.7, Tier-3 definition.
- `.kilo/plans/factuanti-11a-implementation-foundation.md` — F06 §5 step 7 (the approved
  acquisition path: manual dig → stone bootstrap → fueled coal generator → purifier/furnace →
  hand-crafted drill/belts/boiler/pump/pipes/turbine → steam EU), F07 (deposit/manual-dig
  rules), F09 tier definitions.
- `.kilo/plans/factuanti-roadmap.md` — tier vision, WP6 survival slice, F06/F10 register
  statuses ("not gated", "enforcement remains").

**Known unverifiable-from-source items (honesty register):**
1. Exact in-game feel of digging (crack durations, drop feedback) — the engine path is cited,
   but no run has been executed (roadmap §3.2: "No stock-client scenario has ever run").
2. Belt direction UX rule (§5 phase 3f) — derived arithmetically from `placement.cpp:60-72` +
   `belt.rs:85-96`; flagged "verify in-game" because it appears opposite to the common
   convention.
3. Boiler formspec variant shown by a dual-role boiler (§5 phase 6b) — derived from
   `formspec.rs:64-73` dispatch order; the fluid-gauge variant is only exercised by the
   fluid-only test (`formspec.rs:675-683`).
4. Whether F10 enforcement will gate the bootstrap crafts/placements as intended
   (`node_defs.rs:319-348` tiers) — staged only; the guide documents the intent and the current
   unenforced state.
5. Ore availability in the flat world at specific seeds/depths — deposit tables and scatter are
   verified, but no world has been generated and inspected for this guide.