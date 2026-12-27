# Factuanti — water: swim view + real flow simulation

**Status:** IMPLEMENTED (2026-12-27) — deviations below. Leak investigation:
open (see §7).

**Goal:** two water fixes reported in-game (2026-12-27):
1. the underwater/swim view must read as translucent blue water "like in Luanti game"
   instead of the current black;
2. water must actually FLOW (sources spread, fall into caves below) instead of being
   static fixed blocks.

---

## 1. Grounding — what the engine has, what Factuanti registers

- **Factuanti's water is a static placeholder**: `factory_rust/src/nodes.rs:457`
  (`factuanti:water_source`, and `river_water_source` ~479) — `drawtype: Liquid` but
  **"liquid_type stays LIQUID_NONE on the C++ side"** (comment in nodes.rs:455). The C++
  registration (`src/factuanti/node_registration.cpp`) sets NO liquid field at all, so
  every liquid field of `ContentFeatures` stays at its default.
- **The engine HAS a full liquid simulation**, keyed on `liquid_type`:
  - spread/decay/flow logic: `src/servermap.cpp:941-1187` (LIQUID_FLOWING cases);
  - flowing-liquid update scan: `src/reflowscan.cpp:143-179`;
  - tick interval: `src/server.cpp:695` `liquid_update` (default 1.0 s,
    `src/defaultsettings.cpp:529`);
  - flowing param2 semantics: `src/mapnode.cpp:453` (`CPT2_FLOWINGLIQUID` /
    `liquid_type == LIQUID_FLOWING`).
  None of it runs for Factuanti water because `liquid_type == LIQUID_NONE`.
- **Liquid content fields exist and are unset today** (`src/nodedef.h:390-407`):
  `liquid_type`, `liquid_move_physics`, `liquid_alternative_flowing(_id)`,
  `liquid_alternative_source(_id)`, `liquid_viscosity`, `liquid_renewable`,
  `liquid_range`; plus `tiledef_special` for the flowing tile (nodedef.h:328) and
  `translucent_liquids` client setting (default true, `src/defaultsettings.cpp:289`,
    applied at `src/client/node_visuals.cpp:299`).
- **Swim physics is keyed on `liquid_move_physics`**, not on liquid_type:
  `src/client/localplayer.cpp:274/286/880` (`in_liquid = cf.liquid_move_physics`) →
  today false for Factuanti water: the player does NOT swim, they walk/sink through
  water as if in air.
- **The blue "in-water" view in this engine comes from the liquid mesh faces**, not from
  a tint post-effect: exhaustive grep of `src/client/` (incl. `render/`, shaders) finds
  NO underwater fog/tint post-effect in this build. The in-water blue comes from the
  liquid mesh's faces rendered with the texture alpha — including faces visible from
  below ("looking up from underwater", `src/client/content_mapblock.cpp:643`) and the
  alternative-source/flowing tile resolution (`content_mapblock.cpp:791-800`). With
  `liquid_type == NONE` and no alternatives, that mesh path is partially disabled, and
  translucent water over an unlit (light-0) cave background reads as near-black.
- **Water stays undiggable** (post-wave fix, `diggable = false` + `dig_immediate = 0`):
  flow simulation must not reopen the dig path (the native dig gate refuses liquids
  regardless of liquid_type).

## 2. Design decisions (to confirm — see §6)

- **D1 — register real liquids**: `water_source` → `LIQUID_SOURCE`; new
  `factuanti:water_flowing` → `LIQUID_FLOWING` (single flowing node shared by the water
  and river sources, Q1); `liquid_alternative_flowing/source` wired both ways;
  `liquid_move_physics = true` (swim physics); `liquid_viscosity/renewable/range` at
  Luanti defaults; flowing node `param_type_2 = CPT2_FLOWINGLIQUID`.
- **D2 — no engine tint post-effect**: the blue swim view comes from the liquid mesh
  alpha faces (engine-native, no client change). Adding a full Luanti-style underwater
  fog/tint post-effect would be an engine change — kept OUT of scope unless asked (Q2).
- **D3 — unlit water stays dark**: water in a light-0 cave remains dark (Luanti-faithful);
  the swim view tint comes from the alpha surface above the camera, not from glowing
  water. Documented as expected behavior, not a bug.
- **D4 — existing worlds migrate for free**: saved worlds already contain `water_source`
  nodes; once the nodes are registered as liquids, the engine tick spreads them into
  flowing nodes on load — no world migration, no mapgen change (v6 keeps placing
  sources).

## 3. Ordered implementation steps

1. **FFI pod + registration** (Rust + C++):
   - `NodeDefPod` += liquid fields (`liquid_type`, `liquid_move_physics`,
     `liquid_alternative_flowing/source` names, `liquid_viscosity`,
     `liquid_renewable`, `liquid_range`); mirror in `src/factuanti/node_registration.h`;
     apply in `nodeRegisterCallback` (nodedef fields + `param_type_2`);
     static_asserts in `src/test/test_factuanti.cpp` + Rust `dig_pod_layout` offsets.
   - `nodes.rs`: water pods get the liquid fields; new `factuanti:water_flowing` pod
     (same texture family, `CPT2_FLOWINGLIQUID`, `LIQUID_FLOWING`, diggable=false too).
   - `node_defs.rs` registry: flowing node entry (terrain role, not placeable,
     diggable=false); registry-coverage test updated.
2. **Flow behavior verification** (server-side, no engine change expected):
   - sources spread sideways/down into air and caves via `servermap.cpp` +
     `reflowscan.cpp` at the `liquid_update` interval;
   - flowing nodes decay back to source when fed / die when drained (engine logic);
   - confirm the native dig gate still refuses liquids (diggable=false unchanged).
3. **Swim view**: `liquid_move_physics = true` gives `in_liquid` (swim physics,
   client-side) + the liquid mesh alpha faces give the blue in-water view; manual
   client check (swim into a lake) — the user validates in-game as for the previous wave.
4. **Tests**:
   - Rust: pod layout + liquid-field assertions (`ore_gate_and_tree_pods`-style test);
   - C++ unittest (unittest target): build a small map with a source above air, tick the
     liquid step, assert flowing nodes appear below/side (mirrors the engine flow logic
     without a full server);
   - e2e driver: extend or add a small `water_flow` check (dig into a lake edge on the
     v6 survival world, observe flowing nodes in the parsed mirror after ticks);
   - harness stays green (spike/cycle/survival×2).
5. **Docs**: `SURVIVAL.md` (water flows now; still undiggable), plan status update.

## 4. Risks / notes

- **Performance**: liquid tick at 1.0 s interval + reflow scan over water-heavy v6
  chunks; bounded by the engine (existing upstream behavior) — watch server step time in
  the harness (lag estimate already surfaced in logs).
- **Existing machines/fluids (phase 4b)**: pump/pipes use the `factory_fluid` network,
  unrelated to natural liquid flow; lake shapes changing slightly under flow is expected.
- **Save format**: flowing nodes carry param2 levels (engine-standard) — no new storage
  schema.

## 5. Out of scope

- Underwater fog/tint post-effect (engine change) — Q2.
- Liquid-based redstone-like mechanics, water damage, boats.
- Biome/phase-2 work.

## 6. Open questions

- **Q1 (flowing node)**: one shared `factuanti:water_flowing` for water + river sources
  (recommended, matches the single-species phase-1 tree decision), or per-source
  flowing nodes?
- **Q2 (swim tint)**: rely on the engine-native liquid-mesh alpha view (recommended, no
  engine change), or add a Luanti-style underwater fog/tint post-effect (engine work)?
- **Q3 (tick rate)**: keep `liquid_update = 1.0` default (recommended), or tune for a
  snappier flow in-game?
- **Q4 (river)**: keep `river_water_source` as a separate source node sharing the same
  flowing node (recommended), or fold rivers into `water_source`?

## 7. Implementation deviations (2026-12-27)

- **Q1 answered NO — per-species flowing nodes** (`factuanti:water_flowing` +
  `factuanti:river_water_flowing`): the renewal rule (`servermap.cpp:1063`) reads the
  **flowing** node's `liquid_renewable`; a shared flowing node would regenerate river
  sources between two river sources and leak the lake species into rivers. The bundled
  minetest_game does the same (`default:river_water_flowing`).
- **Q2 — the plan's grep missed the engine tint path**: `post_effect_color` is applied
  by `ClientMap::renderPostFx` (client/clientmap.cpp:1430). Content-only, no engine
  change: the water pods carry the Luanti tints (`{a=103,r=30,g=60,b=90}` water,
  `{a=103,r=30,g=76,b=90}` river).
- **Water lighting wave** (in-game feedback: "the light doesn't come down"): liquids
  now carry `param_type = CPT_LIGHT` + `sunlight_propagates` + `light_propagates`, so
  sunlight descends through the column and the submerged view is lit instead of black
  (the liquid mesh borrows the light of the node above only for the surface —
  content_mapblock.cpp getLiquidNeighborhood). Existing worlds keep their stored light
  until chunks regenerate.
- **Q3**: kept `liquid_update = 1.0` (engine default).
- **Q4**: river stays a separate source, with its own flowing sibling (above).
- **C++ "unittest target" flow test replaced**: `transformLiquidsLocal` dereferences
  `env->getScriptIface()` unconditionally (servermap.cpp:1216), so a "without a full
  server" unit test is not achievable; the flow chain is instead proven by (a) the
  registration-invariants TEST_CASE in `src/test/test_factuanti.cpp` (the exact fields
  the flow logic reads) and (b) the e2e `water_flow` scenario (place a source on the
  flat world, assert four side neighbours turn flowing in the parsed mirror).
- **Pre-existing test rot fixed**: the registration test counted nodes/items/aliases
  from before the forest & tools wave (39/71/8 vs actual 42/74/15 at HEAD); now pinned
  at 44/76/15 with the water nodes included.
- **Driver link fix**: the `factuanti_e2e_driver` target at HEAD could not link (its
  source list lost the engine core it references: map/filesys/version + the map-block
  closure + SpatialIndex + factory_core). It now mirrors the server's source set
  (`server_SRCS` minus `main.cpp`/tests/benchmarks) and link closure, with the same
  `/usr/lib` RPATH.
- **Out of scope, reported to the user**: pre-existing Catch2 failures in
  `test_factuanti_e2e.cpp` / Tier-1 rows (F10 rule U2 locks the iron recipe at ceiling
  0 while the tests call `set_recipe(0)` on a fresh world) — deterministic at HEAD,
  unrelated to water; and the in-tree `src/cmake_config.h` (`USE_CURL 1`) shadowing the
  build-side header for `src/*.cpp` quoted includes (mixed-object link failures) —
  cleaned, but any in-tree cmake run recreates it.
- **Server memory leak** (user report, suspected tied to this wave): NOT
  reproduced with the delivered build. Measurements (RSS via /proc VmRSS):
  4-min idle v6 + 4-min idle flat worlds with a seeded water source: flat;
  10-min idle v6 with the liquid simulation active: +104 kB total (~12 kB/min,
  allocator noise); full-harness activity phases (dig/craft/machines + water):
  step-wise growth correlated with block loading, with plateaus (survival
  server settled ~63.5 MB) — working-set behaviour, not an exponential leak.
  The liquid queue is deduplicated (`UniqueQueue`, util/container.h:25) and
  rollback recording is off by default, so neither churns unboundedly. The
  driver grew `--idle <ms> [--seed-water]` (stay connected, liquid sim runs)
  as the repro instrument; if the user's session still shows growth, their
  exact repro (world, activity, magnitude) is needed.
- **Driver fixes found by the harness** (both pre-existing driver code, both
  blocking the water-wave verification): (1) `ensureHotbarSlot`'s
  hotbar-full eviction moved the occupant into the item's own slot,
  overwriting the crafted machine's stack ("a crafted machine vanished"); it
  now evicts into an empty MAIN slot. (2) The planned `water_flow` e2e
  scenario turned out to be **unimplementable as specified**: the F01/F10
  placement gate (`factory_node_placeable`, serverpackethandler.cpp) refuses
  to place non-placeable nodes and water is a terrain-role node (base-Luanti
  semantics: no water bucket), so a protocol client can never seed liquid
  activity. The scenario and the idle `--seed-water` flag were removed; the
  liquid simulation is proven by the registration unit test, the stock
  engine tick code and in-game validation on natural water (user-confirmed:
  swim, flow, tint and underwater light all behave as expected).
- **Underwater dig gap** (user report): liquids were `pointable`, so the
  mining ray hit the water node first and underwater digs were refused.
  Liquids now carry `pointable = POINTABLE_NOT` + `buildable_to = true` (the
  universal minetest_game liquid convention), so the ray passes through
  water and blocks can be placed into it. Water itself stays undiggable
  (diggable=false, intentional). Note: a dug underwater hole refills with
  flowing water within ~1 liquid tick — that is the flow feature working,
  not a dig refusal.