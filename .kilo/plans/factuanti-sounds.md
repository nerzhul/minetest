# Factuanti — Sounds Wave: pretty dig / place / mine / chop sounds

**Status:** S1–S5 LANDED 2026-12-30 (29 synthesized assets in
`games/factuanti/sounds/`, ABI sound fields, per-material assignment + guard
test, engine serves the game `sounds/` dir; Rust 488/488, Catch2 `[factuanti]`
51/43/8 + `[factuanti_e2e]` 9/10 = documented baselines, tier2 harness PASS set
unchanged). The human in-game sound pass (SURVIVAL.md §7) is pending; S6
(pitch jitter) open. Design reference + work spec — `factuanti-roadmap.md`
remains the single actionable backlog (registered in its §0 document map).

---

## 1. Goal

Give Factuanti a complete, tasteful sound palette — the repeated dig/mine loop, the
block-break sound, placement, wood chopping, footsteps and player feedback — defined natively
(Rust content, C++ registration), delivered through the stock media protocol, with **zero
changes to the stock client or the protocol**.

## 2. Verified current state (2026-12-30 audit)

### 2.1 The engine sound pipeline is complete and network-ready

| Event | Where the sound is picked | Field |
|---|---|---|
| Dig loop (repeated punch while mining) | `src/client/game.cpp:3313-3326` picks it; played by `SoundMaker::cameraPunchLeft` (`src/client/sound_maker.cpp:46-51`); the punch event fires per dig-animation cycle (`src/client/camera.cpp:185-203`) | `ContentFeatures.sound_dig` (default `__group` → `default_dig_<main_group>`, gain 0.5) |
| Block break (dig complete) | `game.cpp:3380` summons `NodeDugEvent` → `SoundMaker::nodeDug` (`sound_maker.cpp:59-64`) | `ContentFeatures.sound_dug` |
| Place | `game.cpp:3192` → `m_player_rightpunch_sound = selected_def.sound_place` | `ItemDefinition.sound_place` of the **wielded item** |
| Place failed | `game.cpp:2990, 3025, 3134, 3202` | `ItemDefinition.sound_place_failed` |
| Use / punch things | `game.cpp:2780-2782` | `ItemDefinition.sound_use` / `sound_use_air` |
| Footsteps | `game.cpp:2662` → `SoundMaker::update` | `ContentFeatures.sound_footstep` |
| Jump / damage / fall | hardcoded names `player_jump`, `player_damage`, `player_falling_damage` (`sound_maker.cpp:24, 69, 75`) | asset files only |

- `SoundSpec` = `{name, gain, pitch, fade, start_time, loop}` (`src/sound_spec.h:17-43`).
  It is serialized to the client with node defs (`src/nodedef.cpp:499-501, 609-611`) and item
  defs (`src/itemdef.cpp:229-230, 248-249` via `TOCLIENT_ITEMDEF`) — the stock client already
  plays all of these; no protocol work.
- Media delivery: the server announces files from the game `textures/` dir + mod media dirs
  (`Server::fillMediaCache`, `src/server.cpp:3228-3261`; `ServerModManager::getModsMediaPaths`,
  `src/server/mods.cpp:75-90` — mods get `<mod>/sounds`); the client caches them
  (`src/client/clientmedia.cpp`) and `Client::loadMedia` routes `.ogg` files to the sound
  manager (`src/client/client.cpp:752+`). Per-file limit 16.7 MiB
  (`src/network/networkprotocol.h:25`) — no concern for one-shots.
- Numbered variants (`<name>.0.ogg`…`<name>.9.ogg`) are tried **in order, first existing file
  wins** (`src/client/sound.cpp:36-51`) — they are NOT randomly selected. Keep one file per
  sound unless S6 lands.

### 2.2 The four Factuanti gaps (all must be closed)

1. **No assets.** `games/factuanti/` holds only `textures/` (+ `game.conf`, `SURVIVAL.md`);
   zero sound files.
2. **The ABI carries no sound fields.** `NodeDefPod` / `ItemDefPod`
   (`factory_rust/src/types.rs:66, 279`, mirrored by `src/factuanti/node_registration.h:60, 138`)
   have nothing sound-related → `ContentFeatures.sound_*` stay at defaults (empty;
   `sound_dig` = `__group`), and the ITEM_NODE `ItemDefinition` built in
   `node_registration.cpp:234-243` has empty `sound_place*`. Everything is silent.
3. **The game-level `sounds/` dir is not served.** `fillMediaCache` collects the game
   `textures/` dir and mod dirs only; Factuanti loads no mods (`game.conf`: "aucun mod Lua n'est
   chargé"), so game-level sounds would never be announced to clients. Needs a one-line engine
   fix.
4. **No fallback net.** No `default_dig_<group>` assets exist, so any node relying on the
   `__group` fallback is silent too.

## 3. Sound palette (asset spec)

Directory: `games/factuanti/sounds/`. Format: OGG Vorbis, 44.1/48 kHz, mono for one-shots,
attack < 10 ms, loudness-normalized (~ -16 LUFS-I, peak ≤ -1 dBTP). Durations: dig loop
0.3-0.8 s, break 0.5-1.2 s, footstep 0.2-0.5 s. Typical size 20-150 KB per file.

`factuanti_` prefix on every game sound (no collision with user sound packs). Gain guidance:
dig loops are heard repeatedly → gain ≈ 0.5-0.7; break/place one-shots → 0.8-1.0.

| Family | Dig (loop) | Break | Footstep | Nodes |
|---|---|---|---|---|
| Wood | `factuanti_dig_wood` | `factuanti_dug_wood` | `factuanti_step_wood` | `tree_trunk` — the chopping sound |
| Leaves/plant | `factuanti_dig_leaves` | `factuanti_dug_leaves` | — | `tree_leaves`, `tree_sapling` (soft rustle) |
| Dirt/grass | `factuanti_dig_dirt` | `factuanti_dug_dirt` | `factuanti_step_dirt` | `dirt`, `dirt_with_grass` |
| Sand | `factuanti_dig_sand` | `factuanti_dug_sand` | `factuanti_step_sand` | `sand` |
| Stone | `factuanti_dig_stone` | `factuanti_dug_stone` | `factuanti_step_stone` | `stone`, `cobble`, `ore_limestone` |
| Metal/ore | `factuanti_dig_metal` | `factuanti_dug_metal` | `factuanti_step_metal` | all ore deposits (pickaxe-on-rock ring) |
| Machine | `factuanti_dig_machine` | `factuanti_dug_machine` | `factuanti_step_metal` | miner, furnace, assembler, turbine, boiler, pump, solar, wind, poles, chest… (industrial clank) |
| Glass | `factuanti_dig_glass` | `factuanti_dug_glass` | — | `glass` |

Shared one-shots: `factuanti_place_stone`, `factuanti_place_wood`, `factuanti_place_metal`
(material placement thuds), `factuanti_place_failed` (generic bonk), and the three hardcoded
player names: `player_jump.ogg`, `player_damage.ogg`, `player_falling_damage.ogg`.

Liquids: `diggable = false` → no dig/break sound; no water footstep in v1.

Sourcing: CC0/CC-BY packs (e.g. Kenney audio packs, freesound.org) or custom foley. Log source +
license in `games/factuanti/SOUNDS.md` (English, per AGENTS.md). The generator
lives at the game root (`games/factuanti/generate_sounds.py`) — the served
`sounds/` dir must hold media files only (the media protocol announces every
file in it).

## 4. Work packages

### S1 — Engine: serve the game-level `sounds/` dir

- `src/server.cpp`, `Server::fillMediaCache()` (~line 3237): add after the game-textures line:

  ```cpp
  fs::GetRecursiveDirs(paths, m_gamespec.path + DIR_DELIM + "sounds");
  ```

  (optionally also `models` for future `NDT_MESH` nodes — separate decision, not required now).
- Rationale: same convention as mods (`src/server/mods.cpp:79-86`); the media protocol is
  generic, so the stock client needs no change. Ordering only matters for same-name overrides;
  game sounds slot in after game textures, before mod media.
- **Done when:** the server log "media files collected" count includes the new `.ogg` files and
  a stock client downloads them into the media cache on join.

### S2 — ABI: sound fields on `NodeDefPod` (append-only)

New POD, identical layout on both sides:

```c
struct SoundSpecPod {
    const char *name;   // null/"" = unset
    float gain;         // 1.0 default
    float pitch;        // 1.0 default
};  // 16 bytes
```

Append to `NodeDefPod` **after `sunlight_propagates`** (keeps every existing offset stable —
the static asserts in `src/test/test_factuanti.cpp:106-141` pin them):

`sound_dig`, `sound_dug`, `sound_footstep`, `sound_place`, `sound_place_failed`
→ +80 bytes (sizeof 224 → 304).

- Rust: `factory_rust/src/types.rs` — add `SoundSpecPod` + the five fields (`#[repr(C)]`).
- C++: `src/factuanti/node_registration.h` — mirror the structs (hand-written mirror;
  cbindgen only exports `FactoryHandle`/`FactoryInitResult`).
- Tests: update the `static_assert` block (sizeof + new offsets; existing asserts must stay
  valid — that is the guard).
- **No `ItemDefPod` change needed:** placement reads `ItemDefinition.sound_place` of the wielded
  *node* item, which the node path registers; `ItemDefinition::serialize` already ships
  `sound_place`/`sound_place_failed` to the client (verified §2.1).
- `src/factuanti/node_registration.cpp`: add a `convertSoundSpec(const SoundSpecPod &)` helper
  (empty name → default `SoundSpec()`); wire `f.sound_dig/sound_dug/sound_footstep` in
  `nodeRegisterCallback`, and `itemdef.sound_place/sound_place_failed` in the ITEM_NODE branch
  (~line 234-243).
- **Done when:** `[factuanti]` Catch2 + static asserts green; add one assertion that a
  registered node carries the expected `sound_dig` name.

### S3 — Rust: assign sounds per material

- `factory_rust/src/nodes.rs`: helpers `fn snd(name: &str) -> SoundSpecPod` (gain/pitch 1.0)
  and `fn snd_g(name, gain, pitch)`; assign per the §3 table to every node:
  - `tree_trunk` → wood dig/dug/step (chopping); `tree_leaves`/`tree_sapling` → leaves;
  - `stone`/`cobble`/`ore_limestone` → stone; `dirt`/`dirt_with_grass` → dirt; `sand` → sand;
  - every ore deposit → metal dig + metal dug;
  - every machine/factory node → machine dig/dug + `step_metal`;
  - `glass` → glass; liquids → none.
- Placement: per-material `sound_place` (stone/wood/metal) + shared `factuanti_place_failed`.
- Guard test (Rust unit test): **every diggable `NodeDefPod` has a non-empty `sound_dig`**, and
  every node with `drop_item_id != 0` has a non-empty `sound_dug` — future nodes can never ship
  silent by accident.
- **Done when:** `cargo fmt` / `build --all-targets` / `clippy` / `audit` zero warnings, full
  test suite green including the new guard test.

### S4 — Player feedback assets

Provide `player_jump.ogg`, `player_damage.ogg`, `player_falling_damage.ogg` (hardcoded names in
`sound_maker.cpp:24, 69, 75`). Small effort, big feel. Optional — see decision D2.

### S5 — Verification (human checklist)

1. Build: Rust suite + C++ `factuantiserver` / `factuanti` / tests, zero warnings.
2. Server log: media count includes the sounds; stock client joins and downloads them
   (client verbose stream shows the media loads); no "sound not found" in the client log.
3. In-game: chop a trunk (wood loop → wood break → sapling chance), mine stone with the
   pickaxe (loop → break), place blocks (material thud), a failed place (bonk), footsteps across
   dirt/stone/wood/metal, jump + damage sounds.
4. Docs: add the sounds line to `games/factuanti/SURVIVAL.md` checklist and one Reference row
   to the roadmap §0 document map.

### S6 — Polish (optional, separate wave)

- Random pitch/gain jitter on repeated dig/footstep sounds in `SoundMaker` (small engine change)
  to kill repetition fatigue — design decision, not in this wave by default.
- Volume-balancing pass in-game once the palette is in.

## 5. Open decisions

| # | Question | Default |
|---|---|---|
| D1 | Asset sourcing: CC0 pack (fast, coherent) vs custom foley (distinctive)? | CC0 pack |
| D2 | Include the three `player_*` sounds (S4) in this wave? | Yes |
| D3 | Pitch jitter (S6) now or later? | Later |
| D4 | Serve game `models/` too, or `sounds/` only? | `sounds/` only |

## 6. Rules (AGENTS.md)

- Repo content in English (code, comments, README, commit messages).
- No commits without an explicit user instruction — leave the diff uncommitted and summarize.
- The ABI change touches Rust + C++ + static asserts **in the same increment** — never one side
  alone; the asserts are the contract.
- Verification baseline per the roadmap §8.3 (cargo suite, Catch2 `[factuanti]`/`[factuanti_e2e]`,
  e2e harness).