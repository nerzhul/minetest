# WP3 — F09 Tier-1 matrix completion: plan to an achievable target

**Goal (achievable, will not stop until reached):** the F09 Tier-1 in-process
scenario matrix fully reflects reality — land the two remaining blocked Tier-1
rows so every F01–F08 Tier-1 row is EXECUTED with a recorded run (or an honest
justified placeholder only if a row is proven genuinely intractable):

- **F04** "drained batch: one adapter transaction per batch" through the REAL
  `ServerMap` (increment 3.3).
- **F02** "node-form submit revalidated (privilege/distance/existence)" +
  "veto allow path applies exactly once (actual result)" (increment 3.2).

## Why these two are the whole remaining gap

The 3.1 real-Server fixture already drives the real `onMapEditEvent` map-event
path (F01 placement EXECUTED) and the F08 recovery/retention rows are EXECUTED
at the adapter/FFI level. Only two fixture capabilities are missing:

1. **Genuine map blocks.** The fixture skips mapgen, so `placeNode`'s
   `emergeBlock(create_blank)` yields blocks whose nodes are all
   `CONTENT_IGNORE`; the F04 batch's native apply/save (`saveMapBlocks`) aborts
   on them. Fix: give the fixture real generated blocks (flat mapgen, the
   game's `mg_name = flat`), so a placed machine lives in a genuine block.
2. **Registered SAOs.** `handleCommand_InventoryAction`'s `a->apply` fires Lua
   callbacks (`PLAYER_TO_SA` → `objectrefGetOrCreate`) that require the SAO to
   be registered in the environment's active objects; a merely-constructed SAO
   aborts with "Pushing orphan ObjectRef". Fix: register test SAOs through the
   production player flow (`static_spawnpoint` to bypass the mapgen spawn,
   `loadPlayer`, `addActiveObject`).

## Increments (execute in order, persist through each)

### A — map-block capability (unblocks F04 / 3.3)
- A1. Reproduce the F04 crash in isolation; confirm the blank-block cause.
- A2. Enable flat mapgen in the fixture (mirror `Server::init`'s mapgen steps:
     `EmergeManager` mapgen init + a generated/`emergeBlock`-with-generation
     path) so `placeNode` lands machines in genuine blocks.
- A3. Re-run the F04 "drained batch through the real ServerMap" row; flip the
     matrix row to EXECUTED with a recorded run.

### B — registered-SA O capability (unblocks F02 / 3.2)
- B1. Add a fixture test-player path that registers the SAO via the production
     flow (`static_spawnpoint` + `loadPlayer` + `addActiveObject`), with safe
     teardown (env owns player+SAO; unlink before destroy).
- B2. F02 "veto allow applies exactly once": a Move player→machine-input passes
     the veto and is applied once (ore lands in the machine input, leaves the
     player). Flip the row.
- B3. F02 "node-form submit revalidated": a hostile `handleCommand_InventoryFields`
     submit (no priv / node absent) is a no-op before any Rust prepare. Flip
     the row.

### C — close-out
- C1. Full matrix audit: every Tier-1 row EXECUTED or honest placeholder.
- C2. Gates: `cargo fmt/build/clippy/test/audit` + `factuantiserver
     --run-tests "[factuanti],[factuanti_e2e]"` + client target compile.

## Discipline
- Do not revert a working increment to "clean up"; fix forward.
- Each increment ends with the row EXECUTED (recorded run) or a concrete,
  source-cited reason it is genuinely intractable (then an honest placeholder).
- Commit per landed increment (Conventional Commit, `(WP3)` suffix,
  `Co-authored-by: Qwen4-35B-A3B <noreply@local>`), preserving identity.

## Status (2026-12-26 session)

**Landed + committed before this session:** WP2 audit verified; WP3 increments
3.1 (real-Server fixture + F01 placement row), 3.4 (F08 recovery decision
table), 3.5 (F08 retention churn), 3.6 (Tier-2 harness runner), 3.7
(SURVIVAL.md). All gates green (Rust 338 tests; C++ `[factuanti]` +
`[factuanti_e2e]` 54 cases / 1332 assertions; client + server compile).

**Increment A (map-block capability, F04 / 3.3) — LANDED:**
- The prior session's two findings held and were carried through: the fixture
  needed `Server::init`'s mapgen steps, and the drained batch needed the
  sim-vs-engine inventory models to agree.
- FIXTURE: the fixture now mirrors `Server::init`'s mapgen path — a fresh-world
  `map_meta.txt` (`mg_name = flat`, the game's `game.conf`, + a fixed seed,
  exactly what production world creation writes), `settings_mgr.makeMapgenParams()`
  + `EmergeManager::initMapgens` + `startThreads`, and `saveGlobals()` (the
  emerge threads' `EmergeScripting` unpacks `Server::m_lua_globals_data`). The
  Server now OWNS the emerge manager (`Server::m_emerge`), as in production —
  `EmergeThread::run` reads it through `Server::getEmergeManager()`. A new
  `generateBlock(pos)` drives the block through the real emerge path
  (`enqueueBlockEmerge` + bounded wait for `MapBlock::isGenerated`), and
  `placeNode` generates the containing block first, so the placement hooks
  create the machine nodemeta on a GENUINE flat-mapgen block (no more blank
  `CONTENT_IGNORE` blocks / "Block not found").
- INVENTORY MODEL (the production decision): the sim's durable machine
  inventory is 4×4 (`Machine.input/output` are `[ItemStack; 4]`; the snapshot
  format stores `input(4×4) + output(4×4)`, `sections.rs`), and the drained
  batch writes the FULL poststate (all 4 slots per list). The registered
  recipe-machine sizes (furnace 2/2, assembler 4/2, …) were the outlier that
  dropped the overflow slots natively and broke the readback hash. Aligned the
  registered sizes of every recipe machine (furnace, assembler, electric
  furnace, mixer, refinery, enricher, purifier) to 4/4 — `nodes.rs`; the
  fuel-slot machines (generator 1/0, boiler 2/0), the output-only miner (0/4,
  F07) and the chest (8/8) keep their tuned sizes. The player-facing formspec
  grid renders these sizes, so the view now matches the behaviour
  (`formspec.rs` test updated).
- ROW: the F04 "drained batch: one adapter transaction per batch" row is
  EXECUTED — the real-Server-map row places the furnace on a generated block,
  seeds it natively + syncs the mirror, and runs the FULL durable cycle
  (prepare → CAS → apply → grouped save → readback → sole commit) through the
  real adapter as ONE transaction under the env lock.

**Increment B (registered-SA O capability, F02 / 3.2) — LANDED:**
- FIXTURE: `addTestPlayer(name, peer_id, privileges, spawn)` registers a player
  through the PRODUCTION flow — auth entry (privileges), `static_spawnpoint`
  (deterministic spawn), `Server::emergePlayer` (RemotePlayer + `loadPlayer` +
  `finalize`) + `addPlayer` + `addActiveObject` — minus the network sends. The
  registered SAO (non-zero id) is what lets `InventoryAction::apply`'s Lua
  callbacks resolve instead of aborting on "Pushing orphan ObjectRef". Teardown
  (`removeTestPlayer` / the destructor) runs the env's own object removal
  (`PlayerSAO::disconnected` + `removeRemovedObjects`: SAO unlinked + saved +
  deleted, player unlinked + deleted) before the env dies; `ServerEnvironment`
  grants the fixture friend access for that. The fixture also wires the
  `ServerInventoryManager` (the F02 apply path) and `setFormspecState` (the
  last-shown form name the fields handler trusts).
- ROWS: both F02 rows are EXECUTED through the real packet handlers (under the
  env lock, as production):
  - "veto allow path applies exactly once": a real `TOSERVER_INVENTORY_ACTION`
    Move player→machine-input passes the typed Rust veto (input writes allowed)
    and is applied EXACTLY ONCE — the ore leaves the player's main list and
    lands in the machine nodemeta input (conservation holds).
  - "node-form submit revalidated (privilege/distance/existence)": a hostile
    `TOSERVER_INVENTORY_FIELDS` submit is refused BEFORE any Rust prepare — no
    interact privilege, node out of reach, and node absent (a never-emerged
    block reads back `CONTENT_IGNORE`) are each a no-op (no batch record) —
    while a legitimate submit from a privileged, in-range player IS routed
    through the canonical drained batch (the recipe change commits once).

**Increment C (close-out) — DONE:**
- C1 matrix audit: every Tier-1 row is now EXECUTED (21 rows) except F07
  "two miners cannot duplicate a shared deposit", which stays an HONEST
  JUSTIFIED PLACEHOLDER — the mechanism is proven at the FFI level by the
  same-deposit conservation proxy, and the literal two-DISTINCT-miners race is
  unreachable because `deposit_pos = miner_pos - Y` is injective (a shared
  deposit target needs a production deposit-model decision; out of WP3 scope,
  and outside this plan's scoped "remaining gap" of F04 + F02).
- C2 gates: `cargo fmt`/`build`/`clippy`/`test` (338)/`audit` green;
  `factuantiserver --run-tests "[factuanti],[factuanti_e2e]"` → 57 cases /
  1383 assertions green; client + server targets compile. (The only C++
  warnings are pre-existing engine warnings in files untouched by this work —
  `serverenvironment.cpp`, `server.h`, `enum_string.h` are byte-identical to
  HEAD; the changed files compile warning-free.)

**Net:** the F09 Tier-1 in-process scenario matrix fully reflects reality —
every F01–F08 Tier-1 row is EXECUTED with a recorded run, except the F07
two-miner row, which is an honest, source-cited placeholder (injective deposit
model). The two rows this plan set out to land — F04 (3.3) and F02 (3.2) — are
EXECUTED through the real ServerMap and the real packet handlers.