# Factuanti — Rust-first Foundation Implementation Guide (F01–F09)

**Status authority:** `factuanti-roadmap.md` §3–§5. This is a design reference, not an actionable
plan. Every dated status banner and every “Current evidence” / “Present-to-verify WIP” block below
is a historical snapshot, not current status or a remaining-work list. Re-grep the source and
execute only the increments assigned by the roadmap.
**Scope:** design detail for F01–F09; later feature IDs appear only as interface/dependency
constraints.
**Evidence convention:** “Target” symbols are proposed interfaces, not claims about the current
tree. Tuning values and unexecuted tests remain labeled in their original design context.

> **Status update (2027-01-01, post-remediation sessions 1–4).** Landed since the banners
> below: T0.0–T0.3 (guidance FFI repair, P0 order, the `tier0_survival` E2E), the 2026-12-30
> inventory authority migration (A1–A3 — Rust sole decider for container + player inventory
> content, Lua inventory surface removed), the sounds wave (S1–S5), and the architecture
> remediation sessions 1–4 (FFI safety hardening, persistence crash-safety + recovery
> hardening, phase-2 remainder + phase-3 core, the T6 FurnaceMk2 move, the session-4 tier
> move with the live `f11_chains` PASS). Suites: Rust **549/549** (debug + release), Catch2
> `[factuanti]` 51 cases 42/9 + `[factuanti_e2e]` 19 cases 9/10 (recipe-drift baseline
> family). Status authority remains `factuanti-roadmap.md` §3–§5; the architecture backlog is
> `factuanti-architecture-remediation.md` §2. The banners below are historical snapshots.

> **Status banner (2026-12-24, post-WP1/WP2/WP3 — committed `03609a559`).** Landed since the
> original audit: the F08 persistence **lifecycle** (journal writer/scanner/compaction, snapshot
> codec, §6.1 recovery engine, migration chain, `PersistenceManager`, `FactorySim`
> capture/restore + durable `next_intent_id`, the guarded FFI batch surface, the C++
> `NativePersistenceAdapter` + Server wiring; live-server fresh→checkpoint→restart proof in the
> roadmap §3.2), F04 step 1 completion (release `panic="unwind"` + worker `catch_unwind`) and
> step 4 (generation-safe `TickResults.deltas` publication + queue purge), F02 steps 1/2/5 (v1
> stamp, node-form revalidation, typed pre-apply inventory veto) and the F09 Tier-1 scenario
> matrix. Suites: Rust **288/288**, C++ `[factuanti]` **36 cases**, `[factuanti_e2e]` **3 cases**.
> The per-feature "Current evidence" blocks below are audit-time snapshots — each feature section's
> status banner is current. Execution order is in `factuanti-roadmap.md` §5.

> **Status banner (2026-12-24, drained-batch live path).** Landed on top of `03609a559`: F04
> step 3 (hint-only recipe worker — a completed cycle holds progress at the cycle length and
> marks `cycle_pending`; the worker never consumes or produces, `FactorySim::apply_ready_cycles`
> is the synchronous reference and the batch commit the production path), the `SimWriteTransaction`
> owner-thread guard (per-thread token, `factory_write_transaction_begin/end`, every `_locked`
> mutation FFI fails fast without it), commit-time CAS revalidation
> (`factory_batch_verify_preimages_locked` — pre/postimage hashes recorded per touched store;
> mismatch or unreadable store stops mutation and leaves the record prepared for §6.1 read-only
> recovery) and the drained-batch live path (`NativePersistenceAdapter::runDrainedBatch`:
> guard → prepare → CAS → field-scoped apply → grouped map save → readback → sole commit, wired
> from `Server::AsyncRunStep`; miners keep the eager `applyCycleComplete` path until WP4). F07
> guide steps 1–2 (rule layer): the single fail-closed `OreIdentity` resolver
> (`parse_ore_identity`/`is_ore_identity` + `factory_is_ore_identity`; the C++ prefix check is
> retired in `isOreNodeName`) and the native deposit state/depletion classifier
> (`DepositAmount`/`deposit_amount_from_metadata`/`deposit_depletion` + the
> `factory_deposit_amount_state`/`factory_deposit_depletion` FFI). F09 Tier-1 executed rows:
> F02 hostile-formspec rejection, F03 full-registry round-trip, F04 CAS mismatch → read-only
> recovery, F04 prepare/commit crash → roll-forward, F05 boiler dual registration. Suites: Rust
> **305/305**, C++ `[factuanti]` **36 cases / 681 assertions**, `[factuanti_e2e]` **8 cases /
> 442 assertions**.

## 0. Common authority, storage, and transaction contracts

### 0.1 External constraints and layer responsibilities

1. **Stock client and protocol are unchanged.** No new opcode, packet layout, client mod, custom entity, or production scenario hook. Use existing nodes, formspecs, chat, HUD, inventory, map-update, and other stock packets.
2. **Game Lua remains idle.** Do not add a Lua shim, Lua game-rule callback, or Lua authentication database.
3. **Stock C++ engine:** owns authentication, distance/privilege/protection checks, native map/block storage, native player and node inventories, node metadata storage, mapgen execution, engine save files, and stock packets. It must not contain a second Factuanti rules engine.
4. **Rust `factory_core`:** owns every Factuanti rule and logical simulation: item/node/recipe/ore registries, machines, belts, power, fluids, logistics, extraction and purity rules, progression, scanner queries, weather rules, reactor/rocket rules, statistics, generations, and the Factuanti save format. Rust must never claim a native mutation succeeded without the adapter's actual result.
5. **Thin Factuanti C++ adapter:** registers Rust content, forwards typed events, captures canonical native snapshots, performs atomic compare-and-swap/apply of Rust-approved field-scoped postimages, coordinates durable engine saves, reports actual results, and emits stock packets from Rust view models. It makes no independent gameplay decision and keeps no parallel authoritative simulation, deposit counter, recipe table, progression table, or generation counter.
6. **Replacement is deletion plus call-site migration.** When Rust replaces a path, remove the superseded Factuanti C++ hook, classification table, mirror, FFI, POD, and assertion and update all call sites/tests in the same change. Do not leave dead paths alive for internal “compatibility.” A world migration is required only when saved IDs or saved layouts change; removing an internal FFI alone does not require one.
7. **Repository language:** all new documentation, code, comments, test names, and user-facing strings are English. The dirty WIP contains newly added non-English comments; its owner must translate them before any commit. This guide does not edit that WIP.

### 0.2 Storage-of-record matrix (roadmap §6.2)

This matrix is binding for F01–F09. “Rust owns simulation” does not permit a second authoritative copy of a native store.

| Data class | Storage of record | Rust role and ordinary recovery |
|---|---|---|
| Map nodes, terrain, engine liquids | Engine map save | Rust supplies definitions/view models. Engine-internal changes are handled by CAS revalidation and block-load reconciliation. |
| Player inventories | Engine player save | Factuanti interactions receive a pre-apply Rust veto. Accepted edits are native-wins inputs. |
| Machine/chest native inventories | Engine map/metadata save | Rust owns transfer/production rules and derived mirrors, not a second inventory authority. Native values win ordinary recovery. |
| Finite ore/oil remaining counters in node metadata | Engine map/metadata save | Rust owns extraction/purity rules and derived caches only. Initialized native metadata wins ordinary recovery; absent required fields remain `Uninitialized`, and no second counter or initialization candidate is persisted in the Rust snapshot/journal. Bounded transient canonical journal images are recovery data only. |
| Chest configuration in nodemeta | Engine map/metadata save | Rust rebuilds its mirror from native config. |
| Physical sorter/merger/splitter configuration in nodemeta | Engine map/metadata save | Rust rebuilds its derived mirror from native config; only the physical buffers' in-transit items belong to Rust persistence. |
| Machine progress, belts and physical sorter/merger/splitter buffers in transit, power/fluid simulation, progression, statistics, weather override, reactor/rocket state, and `next_intent_id` | Rust `<world>/factuanti_sim.dat` snapshot plus `<world>/factuanti_journal.log` | Restore the latest valid committed snapshot plus committed journal deltas. Physical logistics configuration remains native nodemeta. |
| Derived connectivity, network IDs, mirror caches, and adapter high-water marks | No independent home | Rebuild after load; never treat them as authoritative or persist them as a second state home. |

**Deposit initialization (roadmap §6.6):** `DepositView`/`DepositAmount` shall represent the complete absence of the required native ore/oil fields as **`Uninitialized`**, not as zero, and report no authoritative purity/max/remaining, depletion stage, or estimated cycles; this is a derived view and requires no new native metadata key. Canonical native preimages preserve field presence (an absent key is distinct from a present key containing zero). Any partial or contradictory present field set is invalid/corrupt, not `Uninitialized`, and must be refused or quarantined rather than clamped, completed, or overwritten. Read-only scanners (including F23), presentation caches, and mirror/block-load rebuilds never create metadata, report an authoritative amount, or emit a Rust snapshot/journal delta.

For **ores**, the first approved F16 normal inspection or drill/manual extraction may derive a deterministic candidate from content, world seed and position **only inside the locked F08 dry-run**. For **oil**, v1 has no inspection initializer: only the first approved F21 pump extraction may derive that candidate. The candidate is attempt-local, non-authoritative and unpersisted. Every refusal discards it and causes no deposit initialization, native metadata/counter/output decrement, discovery or candidate persistence. F04's established progress, expected-outcome, journal and generation handling remains unchanged: an expected `OutputFull`/held-progress or other refusal outcome may be recorded in a batch journal/Rust progress delta, but that record contains no candidate, deposit initialization or decrement; a validation failure before durable `prepared` leaves the previous committed state untouched. A mismatch after durable `prepared` follows F08 recovery exactly, never an ad-hoc refusal. Approved **ore inspection** writes identity/type, purity, max and `remaining = max` in one atomic postimage **without decrement or mining discovery**. Approved ore or oil **extraction** writes the initial fields and `remaining = max - yield` together with the output/player postimage and decrement in the **same atomic postimage**. Later operations use actual initialized native state: inspection after extraction neither reinitializes nor resets it, and extraction after inspection decrements from the inspected max. Concurrent first users revalidate the native hash and evolving batch poststate under `EnvAutoLock` → `SimWriteTransaction`; exactly one **initialization transition** succeeds, although later valid extractions may each decrement once. F16 owns only the player-facing **ore** inspection, F21 owns oil content/rates and pump extraction, and F23 remains read-only with no F08 delta. Transient canonical journal pre/postimages are recovery data only, never a second counter authority.

Native-wins applies to **all** native-stored inventories and **initialized** finite counters during ordinary recovery, not only player edits. Absent deposit fields remain `Uninitialized` and are never reconstructed as zero or from a read-only preview. Rust-only work since the last committed snapshot may be lost, but an ambiguous native/Rust mismatch is never guessed: it follows the journal recovery table or enters read-only quarantine.

### 0.3 Canonical drained-batch boundary owned by F04/F08

The following names are the target internal boundary for this guide. They are not current APIs. Feature operations are Rust `BatchOperation` implementations called inside this boundary; they must not open a separate adapter transaction per machine.

| Target symbol | Responsibility |
|---|---|
| `factory_batch_prepare_locked` | Under `EnvAutoLock` then the Rust simulation lock, dry-run every drained hint against the verified native baseline and evolving batch poststate; return the complete approved poststate or a typed refusal. F08 durably writes the prepared record before native apply. |
| `factory_batch_commit_locked` | Sole commit/close helper. After actual native apply/save readback verifies every required postimage hash/result, it first durably appends the committed record itself, then applies the prepared Rust delta, synchronizes mirrors from verified native readback, closes generation once when required, and returns actual results for stock-packet publication. The caller never appends a second record or performs a second mirror/generation close and releases locks only after publication. |
| `factory_batch_recover_locked` | Run startup recovery read-only before new mutations, using the exact F08 decision table; return read-only/quarantine status when recovery cannot prove the next state. |
| `factory_inventory_edit_veto_locked` | Typed Rust allow/deny for a client-originated Factuanti inventory edit, called beside `check_inv_access` and **before** `a->apply(...)`. |
| `factory_transfer_result_locked` | Encode the actual transfer result (`intent_id`, status, actual `moved`) inside the batch result path; it is not a second transaction or generation owner. |
| `factory_sync_machine_inventories_locked` | Reconcile derived Rust mirrors from actual post-result native inventories inside the same batch scope; never use it as a second game-rules authority or an independent generation bump. |
| `NativeBatchAdapter` (C++) | Capture canonical stores, verify/flush durable baselines, apply approved field-scoped postimages, perform grouped durable saves per database, and return actual hashes/results. |
| `SimWriteTransaction` (C++) | Non-copyable locking guard only. Acquire `EnvAutoLock` first and the Rust simulation lock second; hold one scope across baseline, prepare, apply/save, actual-result reporting, commit, and mirror sync. |

**Canonical general recipe-cycle interface owned by this guide:** general machine cycles use a target Rust `RecipeCycleOperation` implementation of `BatchOperation` inside `factory_batch_prepare_locked` → `NativeBatchAdapter` CAS/apply/grouped save → `factory_batch_commit_locked`, which owns the durable commit append/close and returns actual results for publication; startup or uncertain recovery uses `factory_batch_recover_locked`. Full native inventory readback uses `factory_sync_machine_inventories_locked`, and an actual transfer result, when present, uses `factory_transfer_result_locked` inside the commit path. These are the exact canonical names for 11b/11c. General recipe cycles, including F21 refinery cycles, use `RecipeCycleOperation`; F21 pump/reservoir and fluid-network operations use their own Rust `BatchOperation` codecs through the same boundary. There is **no** separate `factory_cycle_*` or `factory_refinery_*` prepare/commit/recover family and no unlocked alias. Every locked helper requires the active `SimWriteTransaction` guard/context, verifies its owning thread, and runs inside the single `EnvAutoLock` → Rust-lock scope; it must not acquire either lock again or open another transaction.

**Batch rules:**

- Hints are collected **outside** `EnvAutoLock` and the Rust simulation lock. The group window never holds those locks. The initial correctness-test bound is 256 operations or 8 MiB of journal data, whichever comes first; split a larger batch before preparation. Production may tune the operation bound upward only within the independent 8 MiB prepared-record and 8 MiB prepared-plus-commit caps and the maximum 50 ms group-commit window. The 256 value is a test cap, not a production throughput target.
- Use **one adapter transaction per drained batch**, not one global-lock transaction per machine. Every already-drained entry remains only a hint and is revalidated individually in the dry-run under the same locks. Expected `NoInput`, `OutputFull`, and `NoFluid` outcomes are part of the computed poststate.
- At baseline, compare each touched store's live canonical hash with the adapter's recorded last-durable hash. Skip the flush **only** when they are equal. Otherwise durably save that store, including accepted unsaved edits, and reload or otherwise verify its durable canonical contents before capturing the preimage hash.
- Dry-run and prepare against the same locked snapshot. Rust revalidates every operation, native inputs, fluids, unlocks, and complete output capacity, including repeated item IDs across all outputs. Prepare atomically persists a record containing canonical preimages/postimages and hashes, a monotonically increasing `batch_id`, generation, the complete touched Rust poststate delta sufficient to reconstruct every touched Rust class from the previous committed snapshot, and `next_intent_id`.
- Apply exactly the validated field-scoped postimages under the same lock scope. Production uses one grouped durable transaction **per database** per batch: one for all touched map blocks and, when touched, one for player stores. Map and player databases are distinct; cross-database atomicity is not assumed. An engine save is acknowledged only after its durable write succeeds.
- Commit only after every touched native postimage is durable and read back with the expected hash/actual result. `factory_batch_commit_locked` first atomically persists the committed record itself for the same `batch_id`, referencing the prepared Rust delta by hash and repeating `next_intent_id`; the caller must not append a second record. Only after durable success does the helper apply the prepared Rust delta, synchronize derived mirrors from verified native readback, close generation once when required, and return actual results for stock-packet publication. The caller performs no second mirror/generation close and releases locks only after publication. If the append fails or is uncertain, do not mutate in-memory state or publish; leave `prepared` and enter read-only recovery. A post-commit close failure enters read-only mode and recovers from the committed record rather than blindly appending again. A valid committed record never rolls newer native state back to an old journal postimage.
- At commit, `NoInput` resets progress to 0. `OutputFull`/`NoFluid` hold progress exactly at `recipe.time_ticks` (ready to commit) without consuming inputs or fluids. Never clamp restored counts, truncate output, or partially apply a cycle.
- A validation failure or mismatch before the durable `prepared` write rejects the whole batch with no mutation and leaves the previous committed state untouched. For **every** mismatch or adapter failure after `prepared`, including a CAS mismatch detected before the first native write, roadmap §6.3 governs: stop all mutation, leave the exact record `prepared`, enter read-only recovery, and roll forward only exact preimage-matching stores, commit exact postimage-matching stores, or quarantine. There is no `aborted`, preimage-restoration, whole-batch rollback, or per-machine compensation branch. Never guess when durability is uncertain.
- At most one unresolved `prepared` record can exist. Startup recovery finishes before new mutations, and the single lock scope excludes later batches while one is unresolved.

**Generation and worker rules:**

- Rust owns generation numbers. The adapter reports enumerated visible mutations: adapter-applied changes, packet-handler edits, and `MapEditEvent`-dispatched edits, including `TOSERVER_INVENTORY_ACTION`. Adapter-visible edits invalidate generations. Rejected no-ops do not bump generation.
- Worker deltas travel inside `TickResults`. Results and their deltas publish only when `results.generation == current_generation`; stale results and their deltas are discarded together. Undrained older entries are purged on a generation bump. No worker may push directly to the public delta queue and no feature may use a side queue.
- Engine-internal mapgen, liquid-transform, falling-node, and LBM mutations may bypass those hooks. Do not claim they are reported. CAS revalidation against current native state and block-load reconciliation are their safety net. Test a liquid/map mutation between hint and commit.
- Transfer intents use the generation-checked result stream, are drained in a bounded local batch, processed in ascending `intent_id` order with F04 §4's allocation/completed/replay/retirement rules, and revalidated individually. Clients never submit an intent, ID, source, destination, slot, or count directly.

**Panic containment:**

Release Rust uses `panic = "unwind"`. Every `extern "C"` boundary catches panic and returns an explicit error; a panic must not become a neutral success value. Wrap the Rayon worker body in `catch_unwind` plus an RAII guard that always resets `tick_in_progress` and permits. Poisoned locks and invalid handles return explicit errors. Deliberate FFI and worker panic tests are required. The current `factory_rust/Cargo.toml` still has release `panic = "abort"`; F04 must replace it and test the replacement.

### 0.4 Player-edit veto and native-wins boundary

For every client-originated edit to a Factuanti `nodemeta` inventory, `Server::handleCommand_InventoryAction` must call `factory_inventory_edit_veto_locked` beside `check_inv_access` and **before** `a->apply(...)`.

1. Parse and validate the action and perform the engine's distance, privilege, and protection checks. Collect the typed hint outside the simulation lock.
2. Acquire `EnvAutoLock` and then the Rust lock. Re-read the current native snapshot and re-run the relevant access check. Call Rust with the action, source/destination inventory locations, list names, slots, item identity/count/metadata, and expected native hash.
3. Rust checks item/list/unlock/metadata rules and returns typed allow or deny. Denial applies nothing, increments no counter/generation, and triggers normal client prediction repair. If a newly discovered edit path cannot be intercepted, reject it for Factuanti lists rather than allowing an unvetted mutation.
4. If allowed, apply the action under the same scope, capture the actual result, and report the adapter-visible mutation for generation invalidation. A vetted edit that changes only the player inventory and no authoritative Rust state uses the engine native-wins path; it does not need a fabricated Rust delta or journal record. If it changes authoritative Rust state or intersects an in-flight batch, the same locks serialize it and the drained batch revalidates/journals the complete native-plus-Rust poststate.
5. “Native-wins” applies only to edits that passed this veto and to native storage during ordinary recovery. It never means that an illegal client edit is applied and later reverted.

### 0.5 Command ownership and cross-feature contracts

F02 supplies only the generic engine command/auth/packet adapter. Each feature owns its Rust command handler; there is no F17 dispatcher prerequisite and no F10/F17 ownership cycle.

| Command | Owner | Required access and behavior |
|---|---|---|
| `/factuanti_tech` | F10 | Every player; read-only world/team milestone and unlock formspec. |
| `/factuanti_scan` | F23 | Every player possessing `factuanti:geological_scanner` in the **main inventory**; bounded read-only scan sharing the item cooldown. Wielding is required only for item use. |
| `/factuanti_stats` | F17 | `factuanti_admin`; bounded production/network statistics, no mutation. F17 owns this only in wave 3. |
| `/factuanti_logistics` | F24 | `factuanti_admin`; read-only logistic diagnostics, never arbitrary transfers. |
| `/factuanti_weather auto` | F25 | `factuanti_admin`; cancel override and resume deterministic weather. |
| `/factuanti_weather <state> [duration_s]` | F25 | `factuanti_admin`; set Clear/Overcast/Rain/Storm, default 300 s, allowed 1–3600 s, with mandatory persisted expiry. |
| `/factuanti_give` | F17 | `factuanti_admin`; administrative item grant with explicit full-inventory leftover handling; wave 3 only. |
| `/factuanti_teleport` | F17 | `factuanti_admin`; administrative teleport through existing player-position synchronization; wave 3 only. |

The engine adapter checks `Server::checkPriv()` and emits stock packets. Rust owns parsing, cooldowns, diagnostics, and view models. `factuanti_admin` is provisioned by the operator in the existing auth backend (`auth.txt` or equivalent SQLite tables). Do not depend on stock Lua `/grant` for an unregistered custom privilege while game Lua is idle, and do not add a Lua shim or second auth database.

Weather is one global state derived in O(1) from `hash(world_seed, epoch)`, where `epoch = game_time / WEATHER_EPOCH_S` and `game_time` is engine-persisted. Independent stateless state/wind draws intentionally replace a previous-state transition matrix. Target `WeatherState` values are new: Clear = 0, Overcast = 1, Rain = 2, Storm = 3. Existing power/fluid enum values remain unchanged; wind adds logical `PowerNodeType` 5. There is no per-node `weather_factor`. F08 persists the override and expiry, not a second authoritative engine clock.

Recipe and wave boundaries are also binding: F11 supplies wave-1 item recipes and the `FluidRequirement` format; F21 supplies the wave-2 type-safe fluid-network API; fluid-consuming F11 recipes follow in wave 3. F24 follows F12's shared transfer path in wave 3. F23 and F25 use F02's generic adapter directly and do not depend on F17.

### 0.6 Present-to-verify WIP and source notes

- `factory_rust/src/content/node_defs.rs` now implements exact-name classification, placeability
  and param2 roles for all 37 current nodes. Its three direct tests pass in the 193/193 Rust suite.
  `factory_node_placeable()` and `factory_node_machine_type()` exist in `ffi.rs`, but no C++
  mirror or caller consumes them; the old C++ classification remains active. This is implemented
  Rust foundation work, not completed F01 integration.
- The additive dirty-WIP `ItemRegistry::id_space()` / `factory_item_id_space()` returns maximum ID + 1, and `FactoryBridge::buildItemMaps` uses it. `factory_item_count()` keeps entry-count semantics. Representative high/sparse-ID C++ round-trips pass in the executed 26-case suite. Preserve this API; do not recreate or rename it. Dynamic every-entry checks, sorted dropdown mapping, the complete unified node-backed registry and real server-path integration remain work.
- The dirty WIP already contains `stack_limit(item_id)`, count-aware `find_output_slot`/multi-output `reserved` simulation, and direct tests including `purifier_count_aware_no_truncation`, `furnace_output_full_state`, and `purifier_output_full_preserves_input`. These are present-to-verify inputs. The unknown-ID 99 fallback is gone (F03 core: `stack_limit()` returns the registry ceiling or 0); `produce_to_output` still carries the defensive `.min(limit)` clamp that F04 step 2 must remove, and real bridge/stock-client/commit-time revalidation remains unrun. F04 must build on this work rather than claim it is absent or recreate it.
- Boiler `group_factory_machine = 1` is already present in the dirty WIP alongside its fluid group. Mark it present-to-verify, not a step to redo. Exactly-once registration, chunk-index idempotence, double-tick prevention, and real fuel/path integration remain required.
- `games/factuanti/textures/factuanti_item_gangue.png` exists as an untracked 16×16, 16-bit grayscale PNG. Do not call it missing. Require actual engine decode, format/texture validation, and stock-client render validation; if conversion is needed, the asset owner supplies a reviewed compatible file.
- `BiomeManager::create(BIOMETYPE_NORMAL)` is valid in the current `src/mapgen/mg_biome.h` and is used by `src/unittest/test_mapgen.cpp`. Do not change it based on the incorrect independent-review R6 claim; re-check the actual API before mapgen work.

---

## F01 — Native node placement and prediction

> **Status (2026-12-24):** core landed — native placement fallback
> (`src/factuanti/placement.cpp`) and the reginfo dispatch is the single `onMapEditEvent`
> classification authority. Remaining: batch/CAS/journal integration for placement and the real
> packet-handler/stock-client proofs (F09).


### 1. Objective and non-goals

**Objective:** a stock client places every obtainable Factuanti node through the real `INTERACT_PLACE` path with engine-equivalent placement rules and honest prediction. C++ retains engine security, native map/player storage, and prediction fixup; Rust owns exact-name classification, placeability, unlocks, and logical registration. Placement is a hint outside locks and, when it changes native and Rust state, one operation in F04's drained batch with canonical map/player preimages and postimages.

**Non-goals:** game Lua callbacks; client/protocol changes; a C++ Factuanti classification or registration rules table; wallmounted/color variants unused by current content; a new protection-mod API; preserving obsolete C++ hooks for internal ABI compatibility; consuming an item before actual placement success.

### 2. Current evidence versus target

**Current evidence:**

- **Stale (landed):** `Server::handleCommand_Interact` now has a native Factuanti fallback in `src/factuanti/placement.cpp` for `INTERACT_PLACE`: engine-equivalent `buildable_to`/`under`/`above` rules, protection, client-formula `param2`, placement via `addNodeWithEvent`, exactly-one-item consumption and honest prediction from readback. Privilege and distance checks still run before the action switch in the engine security adapter and must remain there. The remaining F01 work is the batch/CAS/journal integration and the real packet-handler/stock-client proofs (F04/F08/F09), not the fallback itself.
- The same handler currently calls `fixupNodePrediction(..., !had_prediction)`, so a predicted placement is treated as wrong even when it matches. `Server::fixupNodePrediction` re-sends affected node/metadata state when prediction is not successful.
- `Game::nodePlacement` in `src/client/game.cpp` and `core.item_place_node` in `builtin/game/item.lua` define the engine rules to mirror at the adapter boundary: node item and pointed node, loaded `under`/`above`, `buildable_to`/`place_to`, protection, param2, attached-node check where applicable, native add, then one-item consumption. The Lua file is reference evidence only; it remains idle.
- `Map::addNodeWithEvent` returns bool and dispatches `MEET_ADDNODE` through `Server::onMapEditEvent`; both the bool and the actual event result must be checked before item consumption. Facedir prediction uses the client formula; belts/logistics consume `param2 & 0x07`.
- No current Factuanti content has been identified as requiring an `attached_node` check. Therefore no current node needs that branch; if future Rust content adds the group, implement the real walkable-attachment check with that content. Do not add a comment in place of the required check.
- **Stale (landed, F01 step 6):** `Server::onMapEditEvent` no longer uses C++ substrings/group branches. The single dispatch authority is now the Rust `factory_node_registration_info` (`NodeRegInfoPod`): the belt/power/fluid/logistics branches forward Rust exact-name types and content values (belt speed, power production/capacity) and the ore branch's `find("miner")` pre-filter is removed (`machineTypeFromNodeName == MTP_MINER`, a thin wrapper over `factory_node_machine_type`, is the only guard). The swap is behaviour-preserving, locked by `engine_groups_match_registry_roles` + Rust tests + ABI static_asserts. The typed dispatch has landed, but the map-event path still has no direct unit test, so acceptance needs the F09 stock-client harness.
- `factory_rust/src/content/node_defs.rs` implements the exact Rust `NodeRegistry` for all 37 current nodes, with placeability, logical roles and param2 metadata; its direct tests are in the Rust suite. `factory_node_placeable()`, `factory_node_machine_type()` and `factory_node_registration_info()` are all consumed by the native placement fallback and the `Server::onMapEditEvent` reginfo dispatch.

**Target:** consume the existing Rust `NodeRegistry` classification and placeability through a thin native placement/CAS adapter; one drained-batch transaction for combined map/player/Rust changes; actual readback determines registration and prediction success.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `src/network/serverpackethandler.cpp` | `Server::handleCommand_Interact`, `Server::fixupNodePrediction` | Keep engine security/prediction; collect a typed placement hint and emit exactly one verified fixup. |
| `src/client/game.cpp` | `Game::nodePlacement` | Reference for predicted node/param2 and attachment rules; do not modify the stock client. |
| `builtin/game/item.lua` | `core.item_place_node` | Reference for server placement rules only; leave Lua idle. |
| `src/factuanti/placement.cpp/.h` (new) | `PlacementAdapter`, `PlacementHint`, `PlacementCasResult` | Thin canonical snapshot/CAS/apply and actual-result adapter; no Factuanti placeability rules. |
| `factory_rust/src/content/node_defs.rs` | Existing `NodeDef`, `NodeRegistry`, exact-name classification | Consume the tested registry in the native adapter; extend it for attachment metadata, unlocks and future nodes. |
| `factory_rust/src/sim/batch.rs` (new) | `PlacementOperation`, `BatchOperation` | Dry-run and commit placement inside the canonical batch, never a per-machine transaction. |
| `factory_rust/src/ffi.rs` | `factory_batch_prepare_locked`, `factory_batch_commit_locked` | Use the common boundary; remove obsolete placement-specific mirrors when their consumers are deleted. |
| `src/server.cpp` | `Server::onMapEditEvent` | Reduce to generic typed-event forwarding and native storage coordination; remove classification/default registration branches. |
| `src/factuanti/factory_bridge.cpp/.h` | `machineTypeFromNodeName`, direct placement mirrors | Delete superseded substring classification and duplicate registration calls/FFI/POD/assertions. |
| `src/test/test_factuanti.cpp` | placement/adapter TEST_CASEs | Real handler, CAS failure, prediction, enumeration, journal, and generation-race coverage. |

### 4. Data and ABI changes

- Internal `PlacementHint` carries peer/action, pointed thing, `under`/`above`, wielded item identity/count/metadata, predicted node name/param2, and the observed generation. It is collected outside locks and is not a network packet or authoritative command.
- The prepared operation contains expected canonical map-block and touched player-inventory preimage hashes, approved node/param2/metadata postimages, exactly-one wielded-item consumption, expected refusal outcomes, and the complete touched Rust delta. `PlacementCasResult` reports actual node/event/inventory results and durable postimage hashes.
- Map canonical images include node content ID, `param1`, `param2`, gameplay metadata, inventories, and item metadata as specified in F08. Player images include only touched inventory fields. No lighting, timestamps, compression, or unrelated player fields enter the hash.
- No external ABI changes. Delete obsolete internal classification/registration PODs and assertions with their consumers. Saved node/item ID or metadata layout changes, if any, receive an explicit F08 migration; internal FFI removal alone does not.

### 5. Ordered implementation steps

1. **Keep engine security and placement semantics in C++.** Before preparing, validate `interact`, distance, protection, pointed thing, loaded positions, and engine `buildable_to`/`place_to` rules. Capture `under`, `above`, wielded stack, and predicted node/param2 outside the Rust lock. Implement the real attached-node walkability check only when content declares that group.
2. **Prepare the whole placement in the drained batch.** Under `EnvAutoLock` then `SimWriteTransaction`, verify durable baselines and call `factory_batch_prepare_locked`. Rust verifies the item is an obtainable registered node, content/unlocks permit the requested placement/param2, and expected native hashes still match. Dry-run computes the complete node/metadata/player poststate and any typed refusal before mutation.
3. **Apply only the approved native postimages.** The adapter compares expected hashes and uses the real engine placement path. Call `addNodeWithEvent` once for the approved node postimage; check its bool **and** the actual `MEET_ADDNODE` result before consuming the wielded item, and do not apply the node a second time. Only then apply the approved player field postimage, with grouped per-database durable saves for the map and player stores. If the engine cannot expose a single atomic placement-plus-item operation, keep both postimages in the same prepared batch and use F08 recovery on uncertainty; never consume first or improvise partial compensation.
4. **Commit/close through the single helper and publish actual success before unlock.** After durable/readback verification, call `factory_batch_commit_locked` as the sole commit/close helper. It appends the committed record itself, applies the captured map event, registers logical objects exactly once, reconciles derived inventories through `factory_sync_machine_inventories_locked` from actual native readback, closes generation once when required, and returns actual results for stock-packet publication. The caller performs no second append, registration, mirror, or generation close and releases the guard only after publication. Duplicate events are no-ops with no second chunk-index entry, tick, commit record, or generation bump.
5. **Verify prediction from readback.** Read the actual node at `place_to` (and `under` when they coincide), recompute the client-predicted name/param2 from server-known inputs, and set `prediction_success = had_prediction && actual.name == predicted.name && actual.param2 == predicted.param2` for a predicted placement. If inputs cannot be reproduced, pass false. Run `fixupNodePrediction` exactly once on every exit path; rejected placements leave the wielded item untouched.
6. **Delete and migrate old paths.** Remove `machineTypeFromNodeName`, C++ group-specific classification/registration decisions, direct `onMachinePlaced`/`onBeltPlaced`/similar calls, and obsolete FFI/POD/assertions. Migrate callers/tests to typed hints plus the batch boundary. F08 reconciles existing-world nodes from actual native state without duplicate simulation objects; migrate saved data only if its IDs/layouts changed.

### 6. Tests

**Rust tests** (`factory_rust/src/content` and `factory_rust/src/sim/tests.rs`):

The exact-name/no-fallback enumeration already exists in `content/node_defs.rs` and passes; repeat it when F14/F18/F21 add nodes. The unified obtainable-item check remains F03 work.

1. Prepare rejects unknown items, invalid param2, missing unlocks, and stale hashes without mutation. Actual commit registers once; a repeated actual event leaves maps, chunk indexes, tick count, and generation unchanged.
2. Dry-run computes node plus exactly-one item plus metadata together. A native edit after draining but before prepare/apply is refused by hash revalidation. Prepared/commit crash tests cover map and player stores independently.

**C++ adapter integration tests** (`src/test/test_factuanti.cpp`):

1. Drive real `INTERACT_PLACE` packets for a belt, drill, and boiler: correct node/param2, wielded stack −1, one Rust registration, one batch generation close, and durable map/player results.
2. Force `addNodeWithEvent` false and separately force an event/item-apply failure: no item is consumed before success, no logical registration commits, and the prepared/read-only recovery path is followed when durability is uncertain.
3. Match and deliberately mismatch predicted node/param2: success is true only for actual readback match; `had_prediction` alone never passes. Verify exactly one fixup per path.
4. Enumerate every `has_inventory` node through the real map-event adapter and prove F04's generic metadata path runs, including the all-groups-zero chest.
5. Hold a worker, place through the real handler, then release/poll: the older result and all its deltas are discarded together; one item is consumed and no node/machine is duplicated or lost. Repeat with an engine-internal map/liquid mutation between hint and commit to prove CAS/block-load reconciliation.

**Stock-client acceptance (F09):** place and orient a belt, place a drill/boiler, dig them back, and observe no incorrect prediction revert or duplicate registration. Existing-world migration places no duplicate simulation objects.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** unloaded target, protection/distance/privilege failure, player movement before processing, duplicate map event, item-apply failure, and future attached nodes all have explicit refusal or F08 recovery outcomes.
- **Security:** C++ security checks are never bypassed by Rust. Rust never trusts a client-supplied item count, predicted success flag, or native success claim; the adapter reports actual results.
- **Persistence:** map/player saves remain engine-owned. Placement that changes Rust state uses the F08 prepared/commit journal and canonical field-scoped images. Derived registration/connectivity is rebuilt after load.
- **Bandwidth:** existing node/inventory/fixup packets only; no new packet or broadcast. Fixup and inventory updates are bounded to affected positions/lists.

### 8. Dependencies

Roadmap register: F01 has no content prerequisite. Implementation ordering uses F03 for obtainable identities, F04 for the batch/CAS/generation boundary, and F08 for journal design. F02 uses F01 for interaction tests; F05/F06 consume placement; F09 starts here. F14/F18/F21 extend Rust classification, not C++ substring logic.

### 9. Done criteria

- [ ] Real stock-client placement mirrors engine security/placement rules and consumes one item only after `addNodeWithEvent` bool **and** actual event result succeed.
- [ ] `prediction_success` compares actual node name and param2 with prediction on every predicted path; fixup occurs exactly once.
- [x] Rust exact-name enumeration covers all 37 current nodes with no unknown/default classification; three direct tests pass in the Rust suite. Repeat the enumeration when content adds nodes.
- [ ] Actual events register once, including chunk indexes, with one batch generation owner.
- [ ] Placement uses canonical map/player preimages, dry-run, prepared/commit records, and grouped per-database saves when Rust state changes; crash recovery cannot duplicate an item or node.
- [ ] Old C++ classification/registration paths and dead FFI/POD/assertions are deleted, with callers, tests, and any required saved-data migration updated in the same change.
- [ ] Real C++ adapter integration tests and stock-client scenarios pass; direct Rust tests alone are not counted as real adapter or stock-client evidence.

---

## F02 — Formspec, command, and inventory-edit security hardening

> **Status (2026-12-24):** steps 1/2/5 landed — v1 stamp at both send sites
> (`stampFormspecVersion`), node-form submit revalidation (privilege/distance/node existence;
> `quit` untracks regardless), typed Rust pre-apply veto (`factory_inventory_edit_veto_locked` +
> `vetoInventoryAction` before `a->apply(...)`, output-list writes denied, prediction repair;
> Rust + C++ tests). Remaining: session forms (steps 3–4), accepted-submit batch integration
> (step 6), legacy-path deletion (step 7).


### 1. Objective and non-goals

**Objective:** (a) C++ revalidates engine security for every Factuanti node-form submit; (b) every emitted formspec carries `formspec_version[1]`, preserving current layouts; (c) read-only session forms validate owner/session/kind and reject every mutating field; (d) F02 supplies only generic engine command/auth/packet transport while feature owners supply Rust handlers; (e) every client Factuanti inventory edit receives a typed Rust allow/deny beside `check_inv_access` before `a->apply(...)`; (f) accepted mutations use F04's drained-batch boundary.

**Non-goals:** client changes; removing or version-gating currently used v1 elements; claiming `box[]` requires v3; a C++ recipe/logistics/command rules engine; an F17 dispatcher prerequisite; an F10/F17 cycle; new network fields; preserving the old C++ submit handler as a second implementation.

### 2. Current evidence versus target

**Current evidence:**

- `Server::handleCommand_InventoryFields` checks the last-shown form name but does not recheck Factuanti privilege/distance before calling `factuanti::handleFormspecSubmit`. `handleCommand_NodeMetaFields` provides the engine pattern: `checkPriv(..., "interact")` and `checkInteractDistance(...)`. `pkt_read_formspec_fields` sanitizes input and applies the existing formspec field size cap; re-grep the exact constant before changing it.
- Node form names are `factuanti <x> <y> <z>`, built/parsed in `formspec_bridge.cpp`. Clients announce formspec version in `TOSERVER_CLIENT_READY`; the server stores it in `RemotePlayer::formspec_version`.
- `parseBox` in `src/gui/guiFormSpecMenu.cpp` is registered in the element dispatch table and has no v3 requirement; `box[]` is valid in v1. Defaults such as `real_coordinates` and `NOCLIP` vary by version, not element availability. An absent `formspec_version[...]` tag defaults to v1, and current Factuanti forms are untagged. Explicitly emitting v1 therefore preserves their existing layout.
- `Server::handleCommand_InventoryAction` currently performs `check_inv_access` and later calls `a->apply(m_inventory_mgr.get(), playersao, this)` without a typed Rust Factuanti veto. Move/Drop/Craft paths and any newly discovered path must be audited.
- Forms are sent from the interact path and `refreshOpenFormspecs`. Accepted submits currently reach C++/Rust mirror logic without one canonical drained-batch transaction.

**Target:** fixed v1 forms, node/session security, generic command transport with feature-owned handlers, pre-apply inventory veto, and accepted changes prepared/applied/committed through F04/F08.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `src/network/serverpackethandler.cpp` | `handleCommand_InventoryFields`, `handleCommand_InventoryAction`, interact/send paths | Engine security, pre-apply typed veto, session owner checks, typed submit/command forwarding, and stamped stock packets. |
| `src/factuanti/formspec_bridge.cpp/.h` | `stampFormspecVersion` (new), session registry, send/refresh adapters | Fixed v1 stamping and security/session transport only; remove C++ game-field decisions. |
| `factory_rust/src/ui/formspec.rs` | view models and field parsers | Rust-owned v1 layouts, read-only session views, and strict field validation. |
| `factory_rust/src/command.rs` (new) | `CommandEnvelope`, feature handler registry | Generic typed command transport; F10/F17/F23/F24/F25 register their own handlers directly. |
| `factory_rust/src/ffi.rs` | `factory_inventory_edit_veto_locked`, `factory_batch_prepare_locked`, `factory_batch_commit_locked` | Canonical guarded veto and batch boundary; delete obsolete submit/mirror FFIs with consumers. |
| `factory_rust/src/sim` | feature `BatchOperation` implementations | Own every accepted game-rule decision and outcome. |
| `src/test/test_factuanti.cpp` | hostile form/inventory/command TEST_CASEs | Security, v1, read-only, pre-apply veto, actual-result, and generation-race tests. |

### 4. Data and ABI changes

- No external packet or existing `factory_get_node_formspec` signature change is needed for fixed v1. Stamp `formspec_version[1]` at interact and refresh sends; do not remove `box[]`, change defaults, or alter current elements implicitly.
- A future feature that genuinely needs formspec vN must pass the announced client version, explicitly choose `real_coordinates` true/false, and gate each new element from parser evidence. That future change is the only justified version-signature change.
- Node form names remain `factuanti <x> <y> <z>`. Read-only session names use `factuanti session <kind> <nonce>` with a server-generated u64 nonce unique among live sessions. The session record stores peer ID, kind, last-shown name, and read-only capability; nonces remain stable across refreshes and are pruned on disconnect.
- `CommandEnvelope` is internal typed data containing command name, peer ID, raw bounded arguments, required privilege, and a feature handler ID. It is not a new client packet. F02 does not own tech, scan, stats, logistics, weather, give, or teleport rules.
- `InventoryEditVeto` carries the actual action and source/destination fields plus expected native hash. Accepted formspec/command mutations use canonical native preimages/postimages and the complete touched Rust delta in F08; read-only/rejected submissions have no journal record and no generation bump.

### 5. Ordered implementation steps

1. **Stamp v1 at both send sites.** Add `stampFormspecVersion`: replace an existing leading version tag with `formspec_version[1]`, otherwise prepend that tag. Apply it to interact and refresh sends. Preserve `box[]` and current layout bytes apart from the tag.
2. **Revalidate node-form security in C++.** After parsing the node form name and before Rust prepare, recheck `interact`, eye-to-node distance, protection, and current node/formspec existence. Process a valid `quit` for untracking even when another validation fails, without accepting any mutating field. Never trust a client-supplied position beyond the last-shown form name and these server checks.
3. **Harden read-only session forms.** Validate session existence, submitting peer ID, stored kind, nonce, and last-shown name. Scanner/tech/stats/logistics/weather views are read-only unless their owning feature explicitly defines a mutating operation through the normal batch path. Reject every mutating field in a read-only session; forged/other-owner sessions cannot untrack or mutate anything. Only a valid `quit` untracks.
4. **Install generic command transport without taking feature ownership.** F02 parses the stock command envelope, calls `Server::checkPriv()` for the feature-declared privilege, and emits stock packets. Rust feature handlers own parsing details, cooldowns, diagnostics, and view models according to §0.5. In particular, F10 owns tech, F23 owns scan and checks `factuanti:geological_scanner` in the main inventory, F24 owns logistics, F25 owns weather, and F17 owns only stats/give/teleport in wave 3. Do not add an F17 dispatcher prerequisite or F10/F17 dependency.
5. **Add the pre-apply inventory veto.** In `Server::handleCommand_InventoryAction`, call `factory_inventory_edit_veto_locked` beside `check_inv_access` and before `a->apply(...)` for every Factuanti nodemeta edit. Revalidate under `EnvAutoLock` then Rust lock; deny with no mutation/generation and prediction repair. Audit Move, Drop, Craft, and every newly discovered path; unvetted Factuanti lists reject. Accepted player-only edits are native-wins and invalidate generation as adapter-visible mutations; a player-only edit with no authoritative Rust delta uses that native-wins path rather than a fabricated journal delta.
6. **Forward accepted fields/commands to the batch when they change authoritative Rust state or intersect a batch.** Capture current canonical native snapshots and call `factory_batch_prepare_locked`; Rust strictly parses known fields, checks recipe/logistics/unlock rules, and returns a complete poststate or refusal. The adapter applies approved field-scoped postimages and grouped durable saves; after durable/readback verification, `factory_batch_commit_locked` solely appends the committed record, applies the prepared Rust poststate, reconciles mirrors through `factory_sync_machine_inventories_locked`, closes generation once when required, and returns actual results for publication before guard release. The caller performs no second append, mirror sync, or generation close. A vetted native-only player edit follows §0.4 instead of being forced through a Rust delta.
7. **Delete duplicate C++ game logic.** Remove the old C++ field-mutation/mirror path and obsolete submit/command FFIs/PODs, migrating callers/tests to the generic adapter and batch boundary. No later feature may add a C++ side handler for game fields.

### 6. Tests

**Rust tests:** unknown keys, `CHG:0`, `CHG:99999`, non-numeric dropdowns, excessive lines, forged command envelopes, and invalid session kinds are rejected without panic; every current v1 layout test remains unchanged; accepted commands produce no logical mutation until actual durable adapter results arrive. Feature-handler tests prove the §0.5 ownership matrix and scanner main-inventory rule without routing through F17.

**C++ adapter integration tests:**

1. `stampFormspecVersion` prepends/replaces/idempotently reapplies v1 and leaves a `box[...]` body byte-identical apart from the tag.
2. Wrong form name, missing privilege, out-of-distance submit, protection failure, and node removal all reject without mutation; valid `quit` untracks. Accepted in-distance submits use only the canonical locked batch boundary.
3. Session matrix: valid quit succeeds; every mutating field is rejected/logged; forged nonce, wrong kind, and another peer's session fail; node and session namespaces cannot be swapped.
4. Instrument a real `InventoryAction` test double and the real handler to prove the Rust veto occurs beside `check_inv_access` and before `a->apply`. Denial causes no apply/counter/generation and emits prediction repair. Allow causes exactly one actual apply and one adapter-visible generation invalidation. Test Move, Drop, Craft, and an intentionally unvetted Factuanti path, which must reject.
5. Hold a worker while an accepted submit changes native state: older results/deltas are discarded together. Rejected/read-only submits leave native state, Rust state, and generation equal. Repeat with an engine-internal map/liquid mutation to exercise CAS/block-load reconciliation.
6. Deliberate parser panic/poisoned-lock tests return explicit errors and never cross FFI.

**Stock-client acceptance (F09):** a real client renders the v1 form identically, cannot submit after walking away, cannot mutate read-only sessions, and cannot bypass inventory veto through drag/drop or craft packets. Command tests verify privilege and feature ownership, including scanner possession in the main inventory and weather duration bounds/expiry through F25's handler.

### 7. Edge cases, security, persistence, bandwidth

- **Security:** retain sanitization and the existing formspec field cap; C++ owns security context, Rust owns game validation, and neither trusts a client success flag. Session nonces are never client-chosen. Administrative privileges use the existing operator auth backend only.
- **Edge cases:** quit during failed validation, refresh with stable nonce, disconnect pruning, future explicit vN features, dead players, and inventory actions intersecting an in-flight batch all have defined behavior without changing current v1 layout.
- **Persistence:** session tracking is in-memory. Accepted game state persists through F08 and native engine saves, not through the session registry. Weather override/expiry persists in Rust; deterministic epoch uses engine-persisted `game_time`.
- **Bandwidth:** the v1 tag adds about 20 bytes per send; existing change-only refresh and stock packet limits remain. Scan/diagnostic results and error messages are bounded by their owning features.

### 8. Dependencies

F02 needs F01 for interaction tests and F04/F08 for accepted-mutation batch/journal handling. F10/F17/F23/F24/F25 consume the generic adapter directly according to §0.5; none requires an F17 dispatcher. F11 wave-1 item recipes/`FluidRequirement`, F21 wave-2 fluid API, wave-3 fluid recipes, and F24-after-F12 are interface constraints, not reasons to move command ownership into F02.

### 9. Done criteria

- [ ] Node forms revalidate privilege, distance, protection, and node existence; hostile submits are no-ops.
- [ ] Every emitted form carries v1; `box[]` and all current layouts remain valid and unchanged apart from the tag; no unnecessary version-signature change exists.
- [ ] Session forms validate owner/nonce/kind and reject every mutating field; only a valid quit untracks.
- [ ] F02 is only generic command/auth/packet transport; F10/F17/F23/F24/F25 ownership matches §0.5, with no F17 dispatcher prerequisite or F10/F17 cycle.
- [ ] Every client Factuanti inventory edit has typed Rust allow/deny beside `check_inv_access` before `a->apply`; unvetted paths reject and denial has no mutation/generation.
- [ ] Accepted mutations use canonical drained-batch prepare/apply/commit, actual durable results, and mirror sync; old C++ game-field paths are deleted.
- [ ] Rust, real C++ adapter, and stock-client tests pass, including pre-apply veto ordering and generation races.

## F03 — Sparse item ID mapping and the unified Rust registry

> **Status (2026-12-24):** core landed — unified registry with node-backed
> items and the unknown-id `MAX_STACK_SIZE` fallback removed (`stack_limit()` returns the
> registry ceiling or 0). Remaining: every-entry/real-server-path verification (F09).


### 1. Objective and non-goals

**Objective:** make one Rust content registry authoritative for every plain item and every obtainable node-backed item: stable `u16` IDs, exact names, sorted dropdown order, and stack limits. Stone, machines, belts, chests, ore items, and future gravel/concrete use that registry for recipes, native inventory adapters, chests, and logistics. C++ only registers the Rust definitions and maintains derived adapter lookup caches; it never owns a second item registry and never registers an `ItemDefinition` twice. Unknown IDs/names are rejected, never given a default stack limit.

**Non-goals:** renumbering any published ID; assigning simulation IDs to non-obtainable nodes without an explicit content decision; changing the stock protocol; duplicate C++ item/node registration; preserving obsolete internal POD layouts or dense dropdown indices; recreating the additive WIP ID-space API.

### 2. Current evidence versus target

**Current evidence / present-to-verify WIP:**

- `factory_rust/src/content/node_defs.rs` already exists with the tested F01 exact-name classification for all 37 current nodes. It does **not** yet contain native stack limits, `NodeItemRef`, obtainable IDs or the POD-literal content from `nodes.rs`; extend this file rather than creating a parallel node registry.
- The additive dirty-WIP `ItemRegistry::id_space()` and `factory_item_id_space()` return max ID + 1, and `FactoryBridge::buildItemMaps` iterates that space while skipping gaps. Representative high/sparse-ID round-trips pass in the executed C++ suite; retain this API. `factory_item_count()` still returns `ItemRegistry::len()` (entry count), not the ID-space bound. Dynamic every-entry and real server-path verification remain work.
- Node-backed coverage is partial. `factuanti:solar_panel` = 60 and `factuanti:battery` = 61 already have `GameItem` entries and matching nodes; stone, `miner_mk1`, `belt_mk1`, and other obtainable node items are absent and currently resolve to ID 0. Preserve 60/61 and add only missing obtainable entries; never duplicate a name or ID.
- `item_dropdown_items()` and `apply_logistics_config` still assume dense indices. `stack_limit(item_id)` now returns the registry ceiling or 0 (the `MAX_STACK_SIZE = 99` fallback is gone — F03 core landed); the defensive `.min(limit)` clamp in `produce_to_output` still must be removed by F04 step 2. These are present-to-verify partial work, not the required registry.
- C++ `nodeRegisterCallback` hardcodes node-item `stack_max = 99`; plain item registration clamps with `min(pod->stack_max, 0xFFFF)` and skips names found in `getNodeFactuantiInfo`. `nodes::get_item_definitions()` currently constructs registry output independently of a single unified node/item content model. `NodeDefPod` currently has no `stack_max` field.

**Target:** one validated Rust registry and one stack-limit source per item, disjoint exactly-once C++ registration, dynamic sparse lookup, and no unknown-ID fallback anywhere in game rules or adapters.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/content/node_defs.rs` | Existing `NodeDef`, `NodeRegistry`; planned `NodeItemRef` | Extend the tested classification with pure Rust node content: native item stack limit and optional obtainable registry ID. |
| `factory_rust/src/content/items.rs` | `GameItem`, `ItemRegistry`, `id_space`, `len` | Authoritative unified plain + obtainable node-backed entries, validation, sorting, and lookups; preserve additive ID-space semantics. |
| `factory_rust/src/nodes.rs` | `get_node_definitions`, `get_item_definitions` | Convert pure Rust content to registration PODs; use the registry singleton; emit disjoint node/plain sets. |
| `factory_rust/src/types.rs` | `NodeDefPod` | Append `stack_max: u32` if the registration adapter still needs this POD; update the C++ mirror/assertions to actual layout or remove obsolete PODs. |
| `factory_rust/src/ffi.rs` | `factory_item_count`, `factory_item_id_space`, `factory_item_name`, `factory_item_stack_max` (new) | Preserve additive ID-space/entry-count semantics; expose derived name/limit queries with unknown-ID rejection. |
| `factory_rust/src/ui/formspec.rs`, `factory_rust/src/ffi.rs` | `item_dropdown_items`, `apply_logistics_config` | Share `sorted_entries()` and map selection to actual IDs. |
| `src/factuanti/node_registration.cpp/.h` | `nodeRegisterCallback`, `itemRegisterCallback` | Register disjoint Rust node/plain-item sets only; remove hardcoded limits, clamps, and dead skip logic. |
| `src/factuanti/factory_bridge.cpp/.h` | `buildItemMaps`, derived name/limit caches | Iterate additive ID space for adapter lookups only; no authoritative C++ registry. |
| `src/test/test_factuanti.cpp` | registration/registry TEST_CASEs | Dynamic every-entry, every-limit, gap, real-bridge, and no-duplicate-registration proof. |

### 4. Data and ABI changes

- Every existing registry ID remains frozen, including node-backed 60/61. This guide's allocation convention for missing **obtainable** node-backed items is explicit new IDs from 300 upward, recorded in the Rust allocation table and then frozen; never derive IDs from position or `len()`. A non-obtainable node has `NodeItemRef = None`: it still has a native item stack limit for engine registration but no simulation ID unless a later content change explicitly makes it obtainable. If the content authority chooses different saved IDs, F08 must migrate them explicitly.
- Unified entry data is conceptually `ItemEntry { id: u16, name: String, display_name: String, stack_max: u32, node_backed: bool, node_name: Option<String> }`. Validate unique IDs/names, valid node pairings, and limits in 1..=65535 before any registration callback. Invalid content returns a typed error; never substitute 99 or ID 0 with a positive count.
- For node-backed items, pure Rust `NodeDef.stack_max` is the single limit source for both `NodeDefPod` and the derived unified `GameItem`. For plain items, `GameItem.stack_max` is the source for `ItemDefPod`. C++ `ItemDefinition` consumes those pods; it is not another source.
- `factory_item_count()` remains unified registry entry count. `factory_item_id_space()` remains max ID + 1 and is the only sparse-map iteration bound. `factory_item_name(id)` returns null for a gap; `factory_item_stack_max(id)` returns an explicit unknown/error result for an unknown/gap ID (a C ABI may use a separate validity flag, never a fabricated limit). Valid entries have limits in 1..=65535. These queries feed derived adapter caches, not game rules.
- `NodeDefPod.stack_max` is an internal ABI change, not a compatibility requirement. Update both mirrors and compiler-confirmed assertions to actual layout, or delete the POD if its consumer is replaced. Existing worlds migrate by stable item name/ID through F08 only when saved IDs/layouts change; obsolete C++ ABI is not migrated.

### 5. Ordered implementation steps

1. **Extend the pure Rust node content.** Preserve the tested exact-name classification already in `content/node_defs.rs` and move the remaining POD-literal knowledge from `nodes.rs` into those native Rust `NodeDef` values. Add native item `stack_max` and `NodeItemRef { id }` only when obtainable. Preserve `solar_panel` = 60 and `battery` = 61; assign missing obtainable nodes explicit IDs from 300 upward under this guide's allocation convention. `nodes.rs` becomes a thin POD conversion adapter.
2. **Build and validate the unified Rust registry.** Combine plain `GameItem` values with node-backed entries derived from every `NodeItemRef`. Derive node-backed name/display/limit from the same `NodeDef`, add `node_backed`, and implement `sorted_entries()`, `stack_max_of(id) -> Option<u16>`, and exact-name lookup. Validate duplicate IDs/names, missing obtainable pairings, and limits before registration; invalid content fails closed.
3. **Register disjoint sets once.** `get_node_definitions()` emits every node with its `NodeDef.stack_max`; `get_item_definitions()` uses `content::item_registry()` and emits only plain (`node_backed == false`) items. C++ `nodeRegisterCallback` registers nodes and their `ITEM_NODE`s; `itemRegisterCallback` registers only the disjoint plain set. Remove hardcoded 99, `min(..., 0xFFFF)`, and the now-dead node-backed skip branch. Defensive C++ checks reject invalid pod values rather than clamping them.
4. **Preserve and expose derived sparse queries.** Keep the executed additive `factory_item_id_space()`/`buildItemMaps` path and extend its verification to every entry and the real server path; add name/limit queries and populate only derived adapter caches. Rust prepare/capacity rules call Rust `stack_max_of` directly. Replace dense dropdown logic with one `sorted_entries()` ordering: selection 1 means None and selection `k > 1` maps to `sorted_entries()[k-2].id`; persisted configs store IDs, not indices.
5. **Reject unknowns everywhere.** Rust FFI and game handlers reject unknown IDs/names with explicit errors. A derived C++ cache miss is an invalid adapter result, never ID 0 with a positive count or limit 99. Audit recipes, machine input/output, chests, belts, logistics, formspec packing, miner targets, transfers, and F08 restore. F24 must consume this same registry and F04's chest/conservation fix rather than claiming chest metadata already exists.
6. **Delete and migrate superseded paths.** Remove the old independent registry construction, dense dropdown mapping, unknown-ID `stack_limit()` fallback, `.min(limit)` inventory clamps, and duplicate C++ registry/consumer PODs. Retain the WIP's useful count-aware reservation only as a dry-run hint until F04 proves real bridge and commit-time behavior. Migrate recipes, chests, logistics, and save data through one explicit legacy name→unified-ID map in F08 only where saved IDs/layouts change; update tests and the FFI reference in the same change.

### 6. Tests

**Rust tests:**

1. Iterate **every unified entry dynamically**: name↔ID round-trip, nonzero `stack_max_of`, sorted order, and `factory_item_count() == registry.len()` versus `factory_item_id_space() == max_id + 1`. Assert existing 60/61 and representative old/new IDs without using a hardcoded registry total.
2. Enumerate every `NodeDef`: each `NodeItemRef` has exactly one derived registry entry with the same name/limit; each `None` has no simulation ID; no duplicate name/ID exists. Validate every plain/node pod limit against its single Rust source and reject zero/overflow/duplicates.
3. Gap/unknown IDs return `None`/null/explicit error and every consumer rejects them. Dropdown first, middle, last, and None selections round-trip to actual IDs. Legacy name→ID migration preserves every published ID and rejects an unknown legacy name without inventing a limit.
4. Retain and extend the WIP count-aware tests for known IDs, but add repeated-item-ID outputs, multiple outputs competing for one slot, unknown IDs, and limits above 99/255. Direct Rust tests are necessary but not sufficient for F04 acceptance.

**C++ adapter integration tests:**

1. After real registration, iterate the entire additive ID space: every named entry round-trips through derived maps, and actual `ItemDefinition.stack_max` equals `factory_item_stack_max(id)` for **every entry**, not a sample. Gaps return null/explicit unknown.
2. Prove node and plain registration sets are disjoint and each engine item name is registered exactly once, including solar panel, battery, stone, a machine, a belt, and a chest.
3. Resolve every craft input/output (F06), chest stack, belt transfer, and logistics dropdown through the same derived adapter view; an unknown name produces an explicit error and no native mutation. Exercise high IDs through the real bridge and stock packets, not only direct Rust calls.

**Stock-client acceptance (F09):** craft/place node items, store stone and machines in chests, and select every sorter entry including first/last; counts, limits, and selected IDs remain correct after restart/migration.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** sparse gaps, non-obtainable nodes, duplicate content, invalid limits, legacy unknown names, and IDs above the old 8-bit range all fail closed with typed content errors.
- **Security:** clients never submit authoritative numeric IDs; Rust validates every internal ID and the adapter reports actual native registration/mutation results.
- **Persistence:** F08 stores stable unified IDs plus explicit migrations only for Rust-owned state. Native inventories/metadata remain engine stores. Derived C++ caches are rebuilt at startup and are never save authorities.
- **Bandwidth:** no network change; dropdown/formspec content remains bounded by existing formspec limits and sorted registry size is explicitly bounded.

### 8. Dependencies

F03 has no roadmap prerequisite. F04/F05/F06/F07/F08 consume it directly; F11 wave-1 item recipes/`FluidRequirement`, F22/F24, and later logistics consume the same registry and sorted selection contract. F21's wave-2 type-safe fluid API and wave-3 fluid recipes must not introduce a parallel item/stack mapping. No later guide may add a parallel ID or stack-limit mapping.

### 9. Done criteria

- [x] Additive `factory_item_id_space()`/derived `buildItemMaps` iteration is retained and representative high/sparse IDs are verified in the executed C++ suite.
- [ ] `factory_item_count()` dynamic entry-count behavior and every-entry/real server-path ID-space verification are tested.
- [ ] Every plain and obtainable node-backed entry, including existing 60/61 and allocated 300+ IDs, round-trips dynamically with one authoritative Rust limit and no unknown-ID default.
- [ ] Every actual C++ `ItemDefinition` limit agrees for every registered entry; node/plain registration is disjoint and exactly once through the real bridge.
- [ ] Sorted dropdown/logistics/recipes/chests/belts/miners/restore all use the unified registry; dense indices, duplicate registries, hardcoded 99, and clamp fallbacks are deleted.
- [ ] Obsolete internal POD/FFI paths are removed and any saved ID/layout change has an explicit tested migration; Rust, real C++ bridge, and stock-client tests pass.

---

## F04 — Stack, container, batch transaction, and generation integrity

> **Status (2026-12-24):** steps 1/3/4 landed — release `panic="unwind"`, worker
> `catch_unwind` + RAII `TickGuard`; worker deltas travel inside `TickResults` and publish/drop
> together generation-safely; every generation bump purges older undrained queue entries
> (stale + same-generation tests). The hint-only recipe worker holds progress at the cycle length
> and marks `cycle_pending` (the batch commit owns consumption/production); the
> `SimWriteTransaction` owner-thread guard, commit-time CAS revalidation
> (`factory_batch_verify_preimages_locked`) and the drained-batch live path (`runDrainedBatch`
> wired from `AsyncRunStep`) have landed with in-process CAS/roll-forward proof. The batch
> substrate landed with F08 (`factory_batch_prepare/commit_locked`). Remaining: step 2 (real
> bridge/stock-client proofs), steps 5–13; miners keep the legacy `applyCycleComplete` path until
> WP4.


### 1. Objective and non-goals

**Objective:** move cycle, inventory-transfer, container metadata, and generation rules into Rust while retaining native storage in the engine. Build on the existing WIP stack/output work, but require real bridge/stock-client and commit-time revalidation. Use one canonical adapter transaction per drained batch, with hints outside locks, durable baseline verification, dry-run, prepared record, field-scoped apply, grouped per-database saves, and durable commit. Complete output capacity includes all outputs together and repeated item IDs. Generic native container metadata covers every Rust `NodeDef.has_inventory` node, including the previously missed chest.

**Non-goals:** a C++ cycle/commit/transfer rules driver; independent C++ generation bumps; per-machine global-lock transactions; recreating the WIP stack/output implementation; content balance changes; fixed recipe-slot logic in Rust; silent item loss; truncation, clamping, or partial cycle application; dead C++ mirrors retained for internal compatibility; claiming engine-internal mutations are reported when they are not.

### 2. Current evidence versus target

**Current evidence / present-to-verify WIP:**

- The dirty WIP adds registry-based `stack_limit(item_id)`, count-aware `find_output_slot`, multi-output `reserved` simulation, and direct tests including `purifier_count_aware_no_truncation`, `furnace_output_full_state`, and `purifier_output_full_preserves_input`. This audit ran the direct Rust suite: 193/193 tests passed. This work is **present-to-verify**, not real bridge or stock-client integration.
- Unknown IDs still fall back to `MAX_STACK_SIZE = 99`; `produce_to_output` still clamps with `.min(limit)`. Workers still mutate machine state and consume/produce before an authoritative native commit. Real C++ bridge/stock-client and commit-time revalidation remain unverified.
- `TickResults` currently carries generation and machine/belt/logistics snapshots but no deltas. Workers push deltas directly into the shared `delta_queue`; `poll_deltas` drains that queue before `apply_results` drops stale results when `current_generation` changed. A stale delta can therefore reach native state after its snapshot was rejected.
- C++ `applyCycleComplete`, `applyInventory`, `consumeInputStack`, and `produceOutputStack` mirror Rust mutations and can log leftovers as lost. These are replacement targets, not a second transaction implementation to preserve.
- `factuanti:chest` has `has_inventory = true` and 8+8 input/output lists but all factory groups are zero. Existing group branches in `Server::onMapEditEvent` never call `createMachineMetadata`; `applyInventory` can return silently after Rust removed a belt item. This is a confirmed conservation bug.
- `Server::handleCommand_InventoryAction` applies native actions after `check_inv_access` without the required typed Rust veto. Native player/inventory/metadata mutations, including the real `a->apply(...)` in `TOSERVER_INVENTORY_ACTION`, do not all report a generation-changing actual event.
- `factory_rust/Cargo.toml` currently sets release `panic = "abort"`; the roadmap requires release unwind, FFI containment, and Rayon worker containment/RAII reset.

**Target:** retain useful WIP hints/tests, remove fallback/clamp/authoritative worker mutation, and prove complete batch behavior through real adapters and stock clients. Native stores remain authoritative for their data classes; Rust owns rules, logical poststate, generations, and journal format.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `TickResults`, `request_tick`, `poll_deltas`, `apply_results`, `current_generation` | Own batch preparation/commit, generations, result publication, and bounded local batches; remove direct worker queue publication. |
| `factory_rust/src/sim/batch.rs` (new) | `BatchHint`, `DrainedBatch`, `BatchOperation`, `PreparedBatch`, `BatchResult` | Typed hints, dry-run/poststate, actual-result commit, and per-feature operation codecs. |
| `factory_rust/src/sim/machine.rs` | `stack_limit`, `find_output_slot`, `reserved`, `produce_to_output`, `tick_process` | Preserve useful count-aware work as hints; use F03 limits, remove unknown fallback/clamps, and move authoritative mutation to commit. |
| `factory_rust/src/sim/recipe.rs` | recipe vectors and output simulation | Validate complete inputs/fluids/outputs together, including repeated IDs; F11 owns later recipe content/`FluidRequirement`. |
| `factory_rust/src/sim/persistence.rs` (new) | `PersistenceManager`, journal/baseline/recovery | Implement F08 physical records and durable baseline/append/compaction/recovery. |
| `factory_rust/src/ffi.rs` | canonical batch/veto/transfer/sync FFIs | Expose only the actual locked boundary; catch every panic and delete obsolete per-machine paths with consumers. |
| `factory_rust/Cargo.toml` | release profile | Use release `panic = "unwind"`; retain deliberate-panic tests. |
| `src/factuanti/factory_bridge.cpp/.h` | `NativeBatchAdapter`, `SimWriteTransaction`, old cycle/inventory drivers | Locking and canonical snapshot/CAS/apply/save adapter only; delete game drivers/mirrors/FFI/POD paths. |
| `src/server.cpp` | `AsyncRunStep`, `onMapEditEvent` | Collect hints outside locks, drain before commits, forward typed native events, and provide one generic metadata storage path. |
| `src/network/serverpackethandler.cpp` | `handleCommand_InventoryAction` and other edit handlers | Keep engine security; add pre-apply Rust veto and report every actual native mutation through the locked boundary. |
| `src/factuanti/machine_inventory.cpp` | `createMachineMetadata` | Retain only as an idempotent native storage helper called generically for every `has_inventory` node. |
| `src/test/test_factuanti.cpp` | transaction/CAS/generation/chest TEST_CASEs | Real bridge, actual-result, batch, whole-batch recovery, stale-batch, conservation, and lock-order proof. |

### 4. Data and ABI changes

- `BatchHint` contains an operation ID, feature/operation kind, typed payload, observed generation, and optional transfer `intent_id`. It is collected outside locks and has no authority. `DrainedBatch` contains at most the configured operation/byte bound and is split before preparation if necessary.
- `NativeStoreKey` identifies a map block by block position or a player by stable player ID. Each touched store has canonical field-scoped preimage/postimage bytes and SHA-256 hashes as defined in F08. Map images cover nodes/param1/param2/gameplay metadata/inventories/item metadata; player images cover only touched inventory fields.
- `PreparedBatch` contains `batch_id`, generation, base snapshot ID, verified durable baseline manifest, every operation's expected outcome, canonical native pre/postimages and hashes, the complete touched Rust poststate delta, and `next_intent_id`. `CommittedBatch` repeats `batch_id` and `next_intent_id` and references the prepared record/Rust delta by hash. Each prepared record and the prepared-plus-commit pair, including all headers/trailers, are each at most 8 MiB.
- Transfer intent fields remain the roadmap contract: `intent_id: u64`, six `i16` position coordinates, `item_id: u16`, `count: u16`, `from_list`/`to_list: u8`, and `from_slot`/`to_slot: i16`. Slot `-1` means first fitting slot for chest/logistics moves; a nonnegative slot is exact for inserters. Out-of-range slots are invalid. Results repeat `intent_id` and carry status plus actual `moved`: 0 applied, 1 source changed, 2 destination limited/full, 3 metadata skip, 4 invalid, 5 stale generation, 6 duplicate/replayed. Partial moves leave the leftover at source.
- Rust allocates monotonic `u64` intent IDs from a session **allocation high-water** under the Rust lock. A new save starts with durable `next_intent_id = 0`, so the first ID is 0. Durable `next_intent_id` is the **completed/replay high-water**, not the allocation high-water; it never decreases and is written in every committed batch. During live play, an ID at or above the allocation high-water is invalid (4), an ID below the completed high-water or repeated in the batch is duplicate (6), and an issued ID in `[completed, allocation)` remains eligible after generation/native revalidation. Checked overflow refuses issuance read-only.
- Drain at most 256 intents by default, sort ascending, and retire issued IDs, including expected refusals but never never-issued IDs. Retiring highest issued ID `h` advances the completed high-water to `max(previous, h + 1)`; an older undrained ID below that new watermark subsequently receives duplicate (6) and must be regenerated as a fresh hint. Persist the exact prepared value in every nonempty intent batch and repeat the current value in every other committed batch. Expected per-intent refusals are isolated; a post-prepare mismatch follows F08 §5, never a per-intent or whole-batch ad-hoc rollback.
- In-flight messages and allocation/completed/adapter high-water caches are session-scoped and not persisted. After restart they rebuild from recovered durable `next_intent_id`; old messages are discarded, never automatically replayed. An ID allocated but never included in `prepared` may be reused only as a fresh post-restart intent because no native apply was allowed. Once `prepared` exists, recovery commits its exact IDs/results/next ID before allocation resumes. Cross-restart idempotency rests on the journal, persisted completed high-water, and native revalidation, not disposable caches.
- Every FFI/helper invoked while `SimWriteTransaction` is held requires the active guard/context and its canonical `_locked` form. Any unlocked call attempted while a write guard is held fails fast on every thread; startup/no-guard registration is explicit and is never a mutation path. Feature-specific operation codecs do not independently bump generation or open native transactions.
- Delete obsolete per-machine cycle/inventory/miner FFIs, PODs, mirrors, and static assertions when their consumers are removed. Do not enlarge or preserve them merely for compatibility. Saved ID/layout changes alone require world migration.

### 5. Ordered implementation steps

1. **Contain panics and establish the write scope.** Change release to `panic = "unwind"`; wrap every extern-C entry in `catch_unwind` with explicit error returns. Wrap each Rayon worker body in `catch_unwind` and an RAII guard that always resets `tick_in_progress` and permits. Implement non-copyable `SimWriteTransaction` only as the locking adapter: it requires `EnvAutoLock` already held, acquires the Rust simulation lock, records the owning thread, and releases in reverse order. Test lock order, owner misuse, poison, invalid handles, and deliberate worker/FFI panics.
2. **Preserve and verify the WIP stack/output work.** Inspect and retain `stack_limit(item_id)`, count-aware `find_output_slot`, multi-output `reserved`, and their direct tests as present-to-verify input. Route every limit through F03's unified registry; remove the unknown-ID 99 fallback and `.min(limit)` behavior. Do not recreate the WIP. Add real `FactoryBridge` and stock-client tests plus commit-time native revalidation before calling this work integrated.
3. **Collect hints outside locks and drain one published delta batch locally before commits.** Workers and packet/map handlers emit typed hints into tick-local collectors or the bounded hint queue without holding `EnvAutoLock`/Rust lock. Before any commit, drain the published delta batch into a transaction-local buffer, at most the configured operation/byte bound; split larger work before preparation. Every already-drained entry is still only a hint and must be revalidated against current native state in the dry-run under the same locks. Use one adapter transaction for the entire drained batch, never one per machine. Process transfer intents in ascending ID order and apply §4's allocation/completed/replay checks and retirement rules before game-state changes; expected refusals retire only issued IDs, and the exact prepared completed/replay value is persisted. Purge every older undrained stale entry on a generation bump; never leave it in a side queue.
4. **Make worker publication generation-safe.** Add `deltas` to `TickResults` and give each worker a tick-local collector for machine, belt, fluid, logistics, and miner deltas. Workers never push to the public queue. `apply_results` runs before public draining and appends snapshots/deltas only when result generation equals Rust's current generation; otherwise it drops both together. A Rust generation bump purges every older **undrained** queue entry. Stale local entries are refused before native mutation; no feature may drain a side queue. F07 miner grants, F12 inserter/underground results, F21 pump/refinery fluid results, and F24 logistics results must all apply through this same `TickResults` generation check and locally drained batch boundary; none may use an independent native commit or result queue.
5. **Verify durable baselines and dry-run every hint.** Under `EnvAutoLock` then Rust lock, compare each touched store's live canonical hash with the recorded last-durable hash. Skip flush only on equality; otherwise durably save and reload/verify the store, including accepted unsaved edits, then capture its preimage. Against that same locked snapshot and the evolving batch poststate, call `factory_batch_prepare_locked`. Rust revalidates recipe identity/progress/unlocks/power, every native input, fluids, and one simulated **complete output inventory**. Sum repeated item IDs across all output slots and reserve all outputs together; independent `find_output_slot` checks are hints only. Expected `NoInput`/`OutputFull`/`NoFluid` outcomes are computed in the poststate. Prepare mutates no native state before its durable record exists.
6. **Durably prepare the complete batch.** Serialize the canonical prepared record with verified baseline manifest, all native pre/postimages and hashes, every expected operation outcome, the complete touched Rust delta, `batch_id`, generation, and `next_intent_id`. Check both the prepared-record size and the prepared-plus-commit size against their independent 8 MiB caps before writing; split if necessary. Atomically append/fsync the prepared record through F08. A validation failure or mismatch before this durable write rejects the whole batch with no mutation and leaves the previous committed state untouched. At most one unresolved prepared record is allowed.
7. **Apply field-scoped postimages and save per database.** The adapter compares expected preimage hashes and applies exactly the approved native changes under the same lock scope. Perform one grouped durable transaction for all touched map blocks and a separate one for all touched player stores; do not assume cross-database atomicity. Read back/verify actual canonical postimage hashes and durable acknowledgments. Any CAS/apply mismatch or uncertain durability after `prepared`, even one detected before the first native write, stops all mutation, leaves the record prepared, and enters read-only F08 §6.1 recovery; do not improvise partial compensation or restore preimages outside that decision table.
8. **Commit/close through the single helper and publish only actual durable results before unlock.** After every touched native postimage is durable and read back with the expected hash/actual result, call `factory_batch_commit_locked` as the sole commit/close helper. It first appends/fsyncs the committed record itself with the same `batch_id`, prepared/Rust-delta hash, and repeated `next_intent_id`; the caller must not append a second record. Only after durable success does the helper apply the prepared Rust delta and production/progress outcomes, reconcile full actual native inventories through `factory_sync_machine_inventories_locked` (never a blind second mirror stack), close generation once when required, and return actual results for stock-packet publication. The caller performs no second mirror/generation close and releases locks only after publication. `NoInput` resets progress to 0; `OutputFull`/`NoFluid` hold progress exactly at `recipe.time_ticks` without consuming inputs/fluids. An intent batch commits its exact prepared IDs/results/completed `next_intent_id` before allocation resumes; every other committed batch repeats the current value. If the append fails or is uncertain, do not mutate in-memory state or publish; leave `prepared` and enter read-only recovery. A post-commit close failure enters read-only mode and recovers from the committed record rather than blindly appending again.
9. **Audit every native mutation and generation owner.** Create a written row for placement/digging, player inventory Move/Drop/Craft (`TOSERVER_INVENTORY_ACTION` around actual `a->apply(...)`), formspec/command submits, map-edit hooks, belt/chest transfers, cycle/fluid/power/logistics changes, F08 reconcile/migration, and F16 stage transitions. Each row names its typed hint, actual-result path, and single Rust generation owner. Rows for native-plus-Rust changes name canonical snapshot/CAS and prepared/commit; vetted player-only native-wins rows name the pre-apply veto and actual native result without a fabricated Rust delta. Adapter-visible edits invalidate generation; rejected no-ops do not. Engine-internal mapgen/liquid/falling/LBM paths use CAS and block-load reconciliation instead of a false claim of notification.
10. **Provide generic container metadata storage.** At one generic post-map-event storage point, call idempotent `createMachineMetadata` for every placed Factuanti node whose Rust `NodeDef.has_inventory` is true, independent of groups; this creates the chest's real 8+8 lists. In the incremental patch, place the generic call after all existing group branches, then remove those superseded group calls in the same change so the final path has exactly one generic call. Delta-driven placement that suppresses `onMapEditEvent` must invoke the same storage helper and typed actual-event path explicitly. F24 must reference this fix rather than claiming chest metadata already exists.
11. **Move inventory/transfer rules to Rust and report actual moves.** Replace C++ `applyInventory` game logic with typed Rust transfer preparation inside the batch. The adapter atomically applies the approved native move and reports every actual outcome through `factory_transfer_result_locked` inside `factory_batch_commit_locked`; it is not a second generation owner. Full destinations produce backpressure with the entire leftover at source; partial native moves report actual `moved` and leave only the unmoved leftover at source. Missing metadata/list, unknown item, bad slot, source mismatch, stale generation, and replay all have explicit outcomes—never a silent return or “lost” log. Rust keeps the unmoved count at source in the approved poststate and reconciles derived mirrors from full actual native readback in the same scope; it never fabricates a refund.
12. **Delete and migrate superseded implementations.** In the same change remove old `FactoryBridge` cycle drivers, `applyCycleComplete` mirror application, C++ `applyInventory` rules, `consumeInputStack`/`produceOutputStack` mirror helpers, direct worker queue pushes, independent C++ generation invalidation, and obsolete FFI/POD/static assertions. Migrate all call sites/tests to the canonical batch boundary. F08 migrates existing logical state only where saved IDs/layouts require it; no old path remains alive for internal compatibility.
13. **Close the interface and measurement audit.** Update `factuanti-09-ffi-reference.md` to the actual remaining calls and require later guides to consume the canonical boundary. Record batch operation/byte caps, group window, baseline flush skip rate, grouped saves per database, journal bytes, ordinary/checkpoint latency, and persistence-induced tick time using F08's metrics. F24 references steps 10–11 for chest metadata and actual-move conservation.

### 6. Tests

**Rust tests** (`factory_rust/src/sim/tests.rs`, `sim/batch.rs`, and `sim/persistence.rs`):

1. Retain the WIP direct tests and add prepare-hint tests: workers advance/mark ready without consuming native inputs, fluids, or outputs. Complete output simulation sums repeated item IDs and reserves all outputs together; an over-full result is refused without clamping.
2. Actual-result rules: only an applied durable result commits production; `NoInput` resets progress; `OutputFull`/`NoFluid` hold progress exactly at `recipe.time_ticks`; stale results are discarded and only a fresh hint may retry. Any post-prepared CAS/apply/save mismatch or uncertain durability—including one found before the first native write—leaves prepared/read-only for F08 recovery, with no preimage-restoration or aborted branch. Prepare refusal and mid-cycle removal leave no ticket or reserved item to refund.
3. Unknown IDs and over-full inputs/outputs return errors with byte-identical prior state; the old 99 fallback and `.min(limit)` behavior are gone. Test limits above 99/255 and repeated item IDs competing for the same slots.
4. Hold a worker after creating a tick-local delta, bump generation through an actual native event, then release/poll: snapshot and delta are discarded together. A same-generation control publishes exactly once. Verify every older undrained entry is purged after a generation bump.
5. Drain a published batch locally, then change native input before prepare/apply: the already-drained hint is revalidated and cannot consume the changed stack. Use a buffer smaller than the batch, bump generation, and prove every older undrained entry is purged. Verify ascending transfer IDs; status 4 at/above allocation high-water; status 6 below completed high-water or repeated in one batch; eligibility for issued IDs in `[completed, allocation)`; retirement of expected refusals but never never-issued IDs; highest-`h` watermark advancement and older-undrained duplicate handling; restart discard/unprepared-ID reuse rules; and exact prepared IDs/results/next-ID recovery before allocation resumes.
6. Batch bounds: prove 256 operations/8 MiB is enforced for correctness tests, larger work is split before prepare, neither the prepared record nor prepared+commit exceeds its independent 8 MiB cap, and production tuning cannot exceed caps or the 50 ms window. Measure rather than assume the active operation rate.
7. Every audit row proves one Rust generation owner and affected-mirror sync; a feature commit plus generic commit cannot double-bump one mutation. Deliberate panic, Rayon panic, poison, and invalid handle tests return errors without crossing FFI and always reset worker flags/permits.
8. Journal tests cover baseline flush/skip, prepared, each per-database save, failed/uncertain commit append, after commit append, post-commit mirror/generation/publication failure, checkpoint/truncation, and recovery itself. Prove the single helper emits one commit record and one close, append failure causes no in-memory mutation/publication, and post-commit failure recovers from the committed record without a second append/close. Include machine-to-machine transfers, player extraction, deposit decrement/output, and milestone delivery; no item is duplicated or silently reconstructed.

**C++ adapter integration tests** (`src/test/test_factuanti.cpp`):

1. Real native CAS success consumes/produces exact counts and reports actual revision/results; native input edited after local drain yields `NoInput` and is never overwritten by a stale snapshot. Repeated-output `OutputFull` leaves every native list byte-identical. Run the WIP stack/output cases through the **real bridge**, not only direct Rust calls.
2. Inject a CAS mismatch after `prepared` but before native apply and separately inject failure after a partial native apply: in both cases the record stays prepared and the world enters read-only recovery, with F08 deciding from exact pre/post hashes and no preimage-restoration or aborted branch; uncertain durability is never guessed. Lock-order violations and every unlocked guard-held call fail fast without deadlock.
3. Place the all-groups-zero chest through the real map-event path: generic metadata creates 8+8 lists. Enumerate every `has_inventory` node dynamically and prove exactly one generic storage call; delta-driven placement cannot bypass it.
4. Belt→chest transfers through the actual batch result path conserve source + destination + actual `moved`; full-chest backpressure leaves the entire leftover at source; partial capacity reports actual moved; freeing space allows exactly one later transfer. Missing metadata/list and unknown IDs never silently return or log items as lost.
5. Drive a real `TOSERVER_INVENTORY_ACTION` with the Rust veto denying and allowing. Prove deny occurs before `a->apply` and causes no mutation/generation; allow reports one actual adapter-visible mutation. Hold a worker with a pending cycle/inventory delta during the action, then release/poll: no stale snapshot or delta applies and no item is duplicated/lost. Repeat for placement, formspec, F16 stage, and engine-internal liquid/map mutation rows.
6. Fault-inject crashes after baseline flush, after prepare, during the map-database save, during the player-database save, before/during/uncertain commit append, after commit append, during mirror/generation close and stock publication, during checkpoint/truncation, and during recovery. Verify the F08 decision table, one commit record/close, no in-memory mutation after append failure, and committed-record recovery without a second append/close after post-commit failure. Verify conservation for transfers, extraction, deposit decrement/output, and milestone delivery.
7. Source/CI checks prove deleted C++ drivers, mirrors, and FFI/POD paths are absent and all guard-held calls use canonical `_locked` names. Instrument one drained batch containing many machines and prove one adapter transaction, not one per machine.

**Stock-client acceptance (F09):** fill an output and hold a cycle, drag inputs mid-cycle, fill a chest through a belt, edit inventories during production, and restart at journal crash points; no item vanishes or duplicates and the stock UI receives the actual authoritative result.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** repeated outputs, output count above stack max, native edits after drain, small buffers, full/missing chest metadata, partial moves, stale/replayed intents, engine-internal map/liquid changes, panic/poison, and uncertain durable writes all have explicit refusal/recovery behavior.
- **Security:** clients never choose commands, sources, destinations, slots, counts, or success results. C++ retains engine security and pre-apply access checks; Rust validates game rules; native CAS prevents stale overwrites. Unvetted Factuanti inventory paths reject.
- **Persistence:** F08 stores Rust-only progress/state and journal deltas without clamping. Native inventories/finite counters remain native-wins in ordinary recovery. Reconcile uses the same actual-event generation boundary before new results publish. Exceeding a persistence cap stops mutation read-only rather than truncating state.
- **Bandwidth:** no network field changes. Local batches are bounded by operation/byte caps and native/view updates use existing bounded stock packets. Persistence targets are at most 20 ordinary durable commits/s at 20 TPS, ordinary p95 <10 ms, checkpoint/compaction p95 <50 ms reported separately, and no persistence-induced tick over 50 ms.

### 8. Dependencies

F04 needs F03 and F08's format/recovery design. Its guard/panic skeleton starts before F01; generic container/CAS/batch boundaries land before interaction features; cycle closure follows real F01/F02 paths. F07/F11/F12/F18/F21/F24 consume this boundary. F11 supplies wave-1 item recipes and `FluidRequirement`; F21 supplies wave-2 type-safe fluid API; fluid recipes and F24 follow in wave 3 after F12. F24 also depends on the generic chest fix; F08 reconcile and F16 transitions consume the same generation boundary.

### 9. Done criteria

- [ ] The existing WIP `stack_limit(item_id)`, count-aware multi-output reservation, and direct tests are preserved as present-to-verify input and subsequently proven through the real bridge, stock client, and commit-time native revalidation; no unknown-ID 99 fallback or clamp remains.
- [ ] One canonical adapter transaction handles each drained batch; hints are collected outside locks, every drained hint is dry-run/revalidated, complete repeated-ID output capacity is simulated together, and only actual durable results commit.
- [ ] Baseline flush is skipped only on live/recorded durable hash equality; prepared contains complete native images and touched Rust delta plus `next_intent_id`; apply/save is field-scoped and grouped per database; committed follows only after all postimages are durable.
- [ ] After durable/readback verification, `factory_batch_commit_locked` alone appends the committed record, applies the prepared Rust delta, synchronizes mirrors, closes generation once, and returns actual results for publication; the caller never performs a second append/close and unlocks only after publication. Append failure and post-commit close failure follow their distinct recovery rules.
- [ ] Every post-`prepared` CAS/apply/save mismatch, including one detected before the first native write, leaves `prepared` and enters read-only F08 recovery; no aborted, preimage-restoration, or per-machine rollback branch exists.
- [ ] Intent allocation/completed high-waters, status 4/6 boundaries, issued-ID retirement, exact prepared IDs/results/`next_intent_id`, restart reuse limits, and recovery-before-allocation all match roadmap §6.4 and have dynamic tests.
- [ ] Worker deltas travel inside `TickResults`; stale results and deltas are discarded together, older undrained entries are purged, and every native mutation row—including `TOSERVER_INVENTORY_ACTION`—has one Rust generation owner. Engine-internal mutations use CAS/block-load reconciliation.
- [ ] Generic metadata covers every `has_inventory` node, especially the all-groups-zero chest; transfers report actual `moved`, conserve items, apply full-chest backpressure, and never silently return or lose leftovers.
- [ ] `NoInput` resets progress; `OutputFull`/`NoFluid` hold ready progress without consumption; no restored count is clamped and no cycle is partially applied.
- [ ] Release panic containment, Rayon RAII reset, journal crash/recovery tests, real C++ adapter tests, and stock-client tests pass; old C++ drivers/mirrors/dead FFI/POD/assertions are deleted with call-site migration.

---

## F05 — Boiler dual registration and coal-generator fuel

> **Status (2026-12-24):** landed — fueled coal generator (fuel-driven dynamic power
> node; unfueled = zero EU, no milestone). Remaining: the real `MEET_ADDNODE` boiler proof
> (F09/WP6).


### 1. Objective and non-goals

**Objective:** Rust registers a placed boiler exactly once as a machine and exactly once as a fluid node, with idempotence covering HashMaps, chunk indexes, networks, and generation. Rust also owns boiler heat and coal-generator fuel/power rules. C++ only forwards actual map/inventory events and provides native metadata/inventory storage through the canonical batch adapter.

**Non-goals:** C++ registration classification or fuel logic; balance retuning beyond labeled constants; weather (F25); progression mechanics (F10); treating current undirected fluid connectivity as final (F21 owns directional ports and the wave-2 type-safe fluid API); preserving duplicate C++ hook logic; redoing the present-to-verify boiler group addition.

### 2. Current evidence versus target

**Current evidence / present-to-verify WIP:**

- The dirty WIP already contains boiler `group_factory_machine: 1` with `group_factory_fluid: 1`, `has_inventory: true`, and two input slots. This is **present-to-verify** content to inspect/retain, not a step to redo and not proof of exactly-once registration.
- Current `Server::onMapEditEvent` makes machine/fluid registration decisions in C++ group branches and name substrings. Under Rust-first those decisions move to Rust `NodeRegistry`/`FactorySim`; the C++ branches are removed rather than extended.
- `FactorySim::add_machine` currently inserts into `machines` and unconditionally pushes into `machines_by_chunk`; belts have the same hazard. A duplicate event can therefore double-tick one logical machine. `boiler_positions` is a HashSet, but the fluid node map still needs an explicit idempotence rule.
- Generator production currently has an unconditional EU accrual path in `request_tick` that can produce free power and advance milestones without fuel. Fuel heat and boiler simulation already live in Rust and remain there.
- Fluid connectivity is currently undirected six-neighbor BFS. F21 will migrate pumps/boilers/turbines to directional ports and finite reservoirs; F05 must not codify the current topology as final.

**Target:** exact Rust dual classification, idempotent actual-event registration in the batch, native fuel inventory snapshots with Rust fuel rules, and no unfueled EU or milestone progress.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/content/node_defs.rs` | boiler/generator/fluid `NodeDef` | Own exact-name dual classification and content flags; verify the WIP group value rather than reapplying it. |
| `factory_rust/src/sim/mod.rs` | `applyMapEventActual`, `add_machine`, `add_belt`, `add_fluid_node`, `request_tick` | Actual-event registration, chunk-safe idempotence, and removal of unconditional generator EU accrual. |
| `factory_rust/src/sim/machine.rs` | fuel/heat constants and helpers | Labeled tunable Rust rules only. |
| `factory_rust/src/sim/fluid.rs` | network rebuild and F21 port marker | Keep simulation in Rust; record directional migration contract and wave-2 type-safe API boundary. |
| `factory_rust/src/sim/batch.rs` | map-event/fuel `BatchOperation` codecs | Prepare/commit actual map and inventory results inside the drained batch. |
| `factory_rust/src/ffi.rs` | canonical batch/map-event boundary | Forward actual results under the write scope; delete obsolete direct registration FFIs with consumers. |
| `src/server.cpp` | `onMapEditEvent`, `AsyncRunStep` | Generic typed-event forwarding and native storage only; delete group game decisions. |
| `src/factuanti/factory_bridge.cpp/.h` | direct machine/fluid placement mirrors | Remove superseded C++ registration logic and dead FFI/POD paths. |
| `src/test/test_factuanti.cpp` | real-hook/idempotence/fuel TEST_CASEs | Prove actual dual registration, no double tick, no free power, and journal/generation behavior. |

### 4. Data and ABI changes

- No external ABI changes. The present-to-verify boiler group value remains content used by the registration adapter; it is not a reason to preserve C++ group-branch game logic. Rust `NodeDef` explicitly maps the boiler's exact full name to both logical machine and fluid endpoint.
- Internal map-event hints carry actual node name, param2, position, event type, observed generation, and canonical map-block preimage. Fuel operations carry the complete touched native inventory lists and expected hashes. Prepared records include the touched Rust machine/fluid/power delta and `next_intent_id` when applicable.
- Native fuel inventories remain engine map/metadata stores and are native-wins in ordinary recovery. Rust persists machine progress, heat/power/fluid simulation state, and progression in F08; derived networks and chunk indexes rebuild rather than load.
- Remove obsolete C++ classification mirrors/FFIs/assertions when deleted. F03's stack-limit POD change is independent. F21's later directional-port saved-layout change, if any, receives its own explicit migration.

### 5. Ordered implementation steps

1. **Verify, do not redo, the WIP content.** Inspect and retain boiler `group_factory_machine = 1` and `group_factory_fluid = 1` in the real build. Encode the same dual classification explicitly in Rust `NodeRegistry`; the boiler's exact full name maps to both logical machine and fluid endpoint, with no C++ substring decision. Every new machine/fluid/logistics node receives an explicit Rust classification branch and an explicit exact-name C++ native-registration branch (or a data-driven exact-name registration table generated from Rust), plus an enumeration test proving no factory node falls through as unknown or default Pipe; cross-reference F14/F18/F21. The C++ branch registers storage/content only and makes no gameplay classification decision.
2. **Collect and prepare one actual map event.** C++ `onMapEditEvent` becomes a generic security/storage adapter and collects the actual event as a hint outside locks. Under `EnvAutoLock` + `SimWriteTransaction`, the batch verifies the canonical native baseline and calls `factory_batch_prepare_locked`. Rust validates node identity/revision and computes registration/metadata poststate; C++ does not independently call machine/fluid registration functions.
3. **Make every registration index idempotent.** `add_machine` checks an existing position before any map/chunk/power/generation mutation and also makes chunk insertion duplicate-safe. Apply the same rule to belts, fluid nodes, power nodes, and logistics nodes. A duplicate actual event returns “already present” with no generation bump or second tick; removal retains/cleans all stale chunk entries. The first successful boiler event registers one machine and one fluid node and has one batch generation owner.
4. **Apply generic metadata and actual native results.** Use F04's generic `has_inventory` metadata path for the boiler, then apply approved map/inventory postimages and grouped durable saves. After durable/readback verification, `factory_batch_commit_locked` solely appends the committed record, applies the prepared Rust poststate, reconciles derived mirrors with `factory_sync_machine_inventories_locked` from full native readback, closes generation once when required, and returns actual results for publication before guard release; the caller performs no second append, mirror sync, or generation close.
5. **Keep heat and fuel in Rust.** `tick_boilers` reads the Rust mirror reconciled from actual native fuel inventory snapshots, applies the Rust fuel table, and converts water to steam only under Rust fluid rules. Player fuel edits arrive through F02's pre-apply veto and F04's batch prepare/CAS/actual-commit path; C++ has no fuel table or consumption decision. Revalidate fuel, water, output capacity, and expected hashes at commit time.
6. **Remove free generator power.** Start generator power production at zero. New Rust `tick_generators` consumes fuel and sets EU only from actual heat/fuel results; delete unconditional `generators * GENERATOR_PRODUCTION_EU` accrual. The fueled coal generator remains the approved Tier-1 bridge until steam; F10 later gates it after coal discovery. No unfueled generator may advance `ProducePower` or other milestones.
7. **Cross-reference F21 and delete old paths.** Record that F21 replaces undirected boiler/turbine/pump connectivity with directional ports and Rust-owned finite reservoirs and owns the wave-2 type-safe fluid API. Remove C++ group-specific registration branches, direct placement mirrors, and obsolete FFI/POD/assertions; migrate tests to actual map events and the canonical batch boundary.

### 6. Tests

**Rust tests:**

1. One actual boiler event creates one machine and one fluid node; a duplicate leaves every map, chunk vector, network, and generation unchanged and advances progress only once per tick. Repeat for belts and every other dual-classified node dynamically.
2. Fueled boiler heat/boiling follows the Rust fuel table; no fuel or no water produces no steam. Generator without fuel produces zero EU and no `ProducePower` progress; fueled production matches the labeled heat constants exactly once.
3. Native fuel-edit actual results reconcile mirrors without duplication; stale worker fuel/power deltas are discarded by F04's generation boundary. Prepared/commit tests revalidate fuel and water after draining and before apply.

**C++ adapter integration tests:**

1. Drive one real `MEET_ADDNODE` for the present-to-verify boiler and assert Rust machine +1 and fluid node +1 through the batch boundary; repeat the event and assert no count, chunk-index, tick, or generation change.
2. Insert coal through the real native inventory path with pre-apply veto, reconcile with locked actual-result sync, and run pump→boiler→turbine→consumer: water boils, steam arrives, and EU is produced only from Rust rules. Edit fuel between hint and commit and prove revalidation refuses stale consumption.
3. An unfueled coal generator stays at zero through the real placement/inventory path; adding fuel through a typed actual event enables production. Source checks confirm old C++ classification/registration branches are gone.
4. Inject crashes after prepared, after map save, and before/after commit during boiler/fuel changes; recovery preserves native fuel and Rust progress without duplicate EU, fuel, or steam.

**Stock-client acceptance (F09):** place a boiler, drag coal into its fuel slot, connect the steam chain and observe formspecs; an unfueled generator provides no power and a fueled one does. Restart and verify fuel/progress/network reconstruction.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** duplicate add/remove events, missing fuel/water, full steam/output, non-fuel items, chunk reload, native fuel edits during a tick, and directional-port migration all remain idempotent and conservative.
- **Security:** EU and fuel consumption are computed in Rust from actual native results; clients cannot forge production, registration success, or inventory edits.
- **Persistence:** F08 stores Rust boiler/generator progress and power/fluid state; native fuel inventories remain engine stores and native-wins in ordinary recovery. Derived networks rebuild rather than load. Journal crash recovery covers combined native/Rust changes.
- **Bandwidth:** existing map/inventory/formspec traffic only; worker deltas use F04's bounded generation-checked batch.

### 8. Dependencies

F05 needs F01 and F03, plus F04's actual-event/batch boundary and F08 for stateful changes. F10 gates the generator after coal discovery; F08 persists its Rust state; F21 later owns directional ports, finite fluid sources, and the wave-2 type-safe fluid API. F11's wave-1 `FluidRequirement` is consumed by later fluid recipes, not reimplemented here. F01's Rust classification enumeration includes the boiler and every later node.

### 9. Done criteria

- [ ] Present-to-verify boiler content is verified, not reapplied; one actual event registers one Rust machine and one fluid node, and duplicates cannot double-tick, duplicate chunk entries, or bump generation.
- [ ] Boiler heat, generator fuel, and EU production are Rust-only and driven by actual native inventory results; unfueled production and milestone progress are zero.
- [ ] Fuel/water/output capacity and native hashes are revalidated at commit; combined native/Rust changes have prepared/commit journal coverage and crash tests.
- [ ] C++ group-classification/registration logic and dead mirrors are deleted; all guarded calls use the canonical locked batch boundary.
- [ ] F21 directional migration and wave-2 fluid API boundary are explicit; Rust, real-hook C++ adapter, journal, and stock-client tests pass.

---

## F06 — Native crafting and the complete survival acquisition path

> **Status (2026-12-24):** the full 24-craft set landed via `CraftDefManager`
> (multi-input `CraftDefPod` ABI) — registered, **not** unlock-gated. Remaining: the real
> craft-action veto proof, `SURVIVAL.md` (Tier 3) and F10 gating.


### 1. Objective and non-goals

**Objective:** Rust owns player-craft definitions, name validation, craft/unlock rules, and the complete survival acquisition path. Factuanti-specific C++ is limited to registering validated definitions with the stock `CraftDefManager`, forwarding typed craft hints, applying approved native postimages, and reporting actual engine results. A fresh stock-client player can reach steam EU without `/give`, creative inventory, direct FFI calls, or game Lua.

**Non-goals:** C++ recipe/progression rules; client changes; final balance; machine-internal recipe-chain completion (F11); milestone enforcement (F10); declaring approved later oil/nuclear content unavailable; preserving a duplicate C++ craft validator; bypassing the pre-apply inventory veto or batch journal.

### 2. Current evidence versus target

**Current evidence:**

- No crafts are currently registered before `m_craftdef->initHashes(this)` in `src/server.cpp`. The stock engine already provides the 3×3 player craft grid, preview, and `getCraftResult` / `ICraftAction::apply` native inventory path.
- `IWritableCraftDefManager::registerCraft` and `CraftDefinitionShapeless`/`Shaped` in `src/craftdef.cpp/.h` are engine registration/storage APIs. They are suitable for a thin adapter after Rust validates the complete content set; they are not a reason to put craft rules in C++.
- The real craft action currently reaches `a->apply(...)` after engine access checks without the required Factuanti typed Rust veto and canonical batch/journal boundary.
- The external gangue PNG exists and is **present-to-verify**: untracked, 16×16, 16-bit grayscale, non-interlaced. Existence does not prove Irrlicht decoder compatibility or visible stock-client rendering. The asset owner must validate both; this guide does not edit, convert, or track the file.
- Roadmap later tiers remain approved: F18 supplies nuclear/multiblock content, F20/F21 oil and refining, F19 the rocket, and F22 gangue-based construction. F11 completes machine chains. Do not repeat older statements that this approved content is unavailable.

**Target:** validated Rust crafts registered once before `initHashes`, real craft actions vetted before apply and committed only from actual durable results, and a documented non-circular Tier-1 path from manual resources to steam.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/content/crafts.rs` (new) | `CraftDef`, `load_all_crafts`, validation | Authoritative player crafts and acquisition requirements using vector inputs/outputs. |
| `factory_rust/src/content/items.rs`, `content/node_defs.rs` | unified registries | Validate every input/output and obtainable node item. |
| `factory_rust/src/sim/batch.rs` | `CraftOperation` | Dry-run recipe/unlock/input/output rules and commit actual engine results inside the batch. |
| `factory_rust/src/ffi.rs` | startup craft registration emission and canonical batch FFIs | Registration conversion plus guarded actual craft results; remove obsolete craft-mirror FFIs with consumers. |
| `factory_rust/src/sim` | craft prepare/actual commit | Own recipe/unlock/input/output rules and progression effects. |
| `src/factuanti/craft_registration.cpp/.h` (new) | `registerCraftsFromRust` | Thin `CraftDefManager` registration adapter and actual registration result only. |
| `src/server.cpp` | initialization and craft-event forwarding | Register before `initHashes`; forward typed engine craft snapshots/results. |
| `src/network/serverpackethandler.cpp` | `handleCommand_InventoryAction` craft path | Engine security plus typed Rust veto before `a->apply`, then actual-result reporting. |
| `games/factuanti/SURVIVAL.md` (new) | acquisition guide | Click-by-click path and F09 Tier-3 checklist. |
| `src/test/client/test_irr_image_loader.cpp` | image-loader TEST_CASE | Decode the real gangue PNG and reject corrupt controls. |
| `src/test/test_factuanti.cpp` | craft/adapter TEST_CASEs | Registration, actual craft, veto ordering, migration, journal, and generation-race proof. |

### 4. Data and ABI changes

- Rust craft definitions use vectors/native structs. `CraftDefPod` is only a temporary startup registration boundary if the C++ manager still needs it; update its mirror/assertions to actual layout and remove the POD/FFI when that consumer disappears. It is not an external compatibility constraint.
- Startup registration runs during single-threaded initialization outside a write guard. Every craft-action FFI used under `SimWriteTransaction` uses the canonical locked batch boundary; there is no independent per-craft native transaction or compensation path.
- A craft hint captures the complete craft/player inventory snapshot outside locks. Prepared data contains expected touched player-field preimages, approved consumed/produced postimages, recipe/unlock validation, complete output capacity, actual-result fields, and any touched Rust progression delta plus `next_intent_id` when a milestone/intent is involved.
- Internal Rust recipes use vectors. Wave 1 also fixes F11's `FluidRequirement` data format; a 4×4 FFI payload is only transitional while an adapter requires it. F21 owns the wave-2 type-safe fluid-network API, and fluid-consuming F11 recipes follow in wave 3.
- No stock packet changes. Existing worlds require content/save migration only where F08 state references crafts/progression or saved IDs/layouts change; obsolete internal C++ craft ABI is not preserved.

### 5. Ordered implementation steps

1. **Define and validate all crafts in Rust.** Create `content/crafts.rs` with the approved initial content table, keeping balance values labeled as tunable. Before emitting any registration callback, resolve every input/output against F03's unified registry and actual nodes, validate counts/grid bounds/unlock requirements, and reject duplicate or unknown definitions with a typed content error. Node-backed names use the same registry as plain items; C++ does not make a second keep/skip decision.
2. **Register through a thin C++ adapter.** `registerCraftsFromRust` converts the already validated Rust definitions to engine itemstrings and calls `CraftDefManager` before `initHashes`. It returns the actual registered count/result to Rust. Any engine rejection is logged and fails the content load rather than silently dropping a craft. Prove node and plain registration remain disjoint under F03.
3. **Collect and vet real craft actions.** On a real `TOSERVER_INVENTORY_ACTION` craft, C++ retains engine security and captures the complete craft/player inventory snapshot as a hint outside locks. Under `EnvAutoLock` then Rust lock, re-run access checks and call `factory_inventory_edit_veto_locked` before any `a->apply`. Rust revalidates recipe, inputs, output capacity, and current unlock rules; denial applies nothing and triggers prediction repair.
4. **Prepare and apply the complete craft poststate when Rust state is involved.** First classify the vetted action: a craft that changes only the player inventory and no authoritative Rust state uses §0.4's native-wins path and reports its actual result/generation invalidation. If it changes progression/unlocks/other Rust state or intersects an in-flight batch, call `factory_batch_prepare_locked` with the vetted hint and verified native baseline. Rust computes exact consumed inputs, produced outputs, leftovers, and progression poststate; the adapter compares expected hashes and applies only approved native fields using the stock craft/inventory machinery. Player stores use their own grouped durable transaction; map stores are included only if the operation touches them. Report actual consumed/produced stacks and durable hashes.
5. **Commit/close through the single helper and publish actual results before unlock.** For the batch path, after durable/readback verification, `factory_batch_commit_locked` solely appends the committed record, commits progression/mirrors/generation only from actual success, reconciles affected derived inventories through `factory_sync_machine_inventories_locked` from native readback, closes generation once when required, and returns actual results for publication before guard release; the caller performs no second append, mirror sync, or generation close. Full output/insufficient input/unlock denial consumes nothing. Any uncertain durability follows F08 prepared recovery, never an improvised partial craft compensation.
6. **Delete duplicate C++ game logic.** Remove any C++ craft-name validation, recipe selection, progression decision, or mirror application beyond registration conversion and actual-result forwarding. Migrate callers/tests to the vetted batch path and remove dead POD/FFI/assertions when no consumer remains.
7. **Document the approved non-circular acquisition path in `SURVIVAL.md`:**
   1. Manual-dig stone and coal/iron deposits (F07 preserves deposit nodes until exhaustion and refuses a full-inventory yield before mutation).
   2. Hand-craft the stone-only bootstrap: `furnace_mk1` from 8 stone, `chest` from 8 stone, `generator_coal` from 10 stone, and `purifier_mk1` from 12 stone. These are the explicit initial Tier-1 content values, still subject to labeled balance review; every name must resolve through F03.
   3. Place and fuel the coal generator with any raw coal grade (F05). This is the explicit Tier-1 power bridge until steam; F10 gates it after coal discovery.
   4. Power the purifier to produce iron concentrate and gangue; power the furnace to produce ingots and plates. Use actual native inventory results, not admin items.
   5. Hand-craft the drill, belts, assembler, boiler, pump, pipes, and turbine from the documented intermediate items; the assembler produces gears. Validate every recipe name/count against the unified registry and prove the acquisition graph has no circular dependency.
   6. Build pump→boiler→turbine using raw coal boiler fuel; steam EU replaces the Tier-1 bridge.
   7. Continue through F11 machine chains and the approved later roadmap: electronics/solar/wind/batteries, F20/F21 oil, F18 nuclear, F19 rocket, and F22 gangue construction. F11 supplies wave-1 item recipes/`FluidRequirement`; F21 supplies wave-2 fluid API; fluid recipes follow in wave 3. This guide does not declare any approved content unavailable.
8. **Validate the gangue asset and commit hygiene.** Resolve item 260's texture to the existing PNG, decode the actual file through `video->createImageFromFile`, check dimensions/pixel format/alpha, and render its inventory icon with an unmodified stock client. If the 16-bit grayscale source is unsupported, the asset owner supplies a reviewed compatible conversion; do not call it missing or ignore decoder failure. Before any commit, the WIP owner translates every newly added non-English comment and re-scans the complete dirty diff; this guide does not edit the WIP.

**Initial Tier-1 player-craft values (tunable balance, not current registration evidence):**

| Output | Count | Method | Inputs |
|---|---:|---|---|
| `factuanti:furnace_mk1` | 1 | shapeless | `factuanti:stone` × 8 |
| `factuanti:chest` | 1 | shapeless | `factuanti:stone` × 8 |
| `factuanti:generator_coal` | 1 | shapeless | `factuanti:stone` × 10 |
| `factuanti:purifier_mk1` | 1 | shapeless | `factuanti:stone` × 12 |

Later player crafts are added only from the approved F06/F11 content tables after dynamic registry validation. The player grid is 3×3; the current machine recipe 2-input limit does not apply to player crafts. `required_milestone` remains zero in the initial bootstrap; F10 owns later gating, including the coal generator after coal discovery.

### 6. Tests

**Rust tests:**

1. Enumerate every craft dynamically: all names resolve against the unified registry/actual nodes, counts/grid bounds are valid, and no unintended duplicate exists. Unknown output/input content fails before any registration call.
2. Prepare refuses insufficient inputs, insufficient output space, and locked recipes without mutation. Only an actual applied durable engine result consumes/produces and updates progression once. Test native edits between hint and commit.
3. The documented acquisition graph has no circular dependency and reaches steam from the stone bootstrap and fueled Tier-1 generator. Validate later F11/F18/F20/F21/F19/F22 references as roadmap interfaces, not as claims of current content.
4. Journal tests cover player-database save failure, prepared/commit recovery, and restart during crafting/progression; no item or milestone is duplicated or silently reconstructed.

**C++ adapter integration tests:**

1. Register the validated set with a real `CraftDefManager`: actual registration count matches Rust emission, an engine rejection is reported, and no duplicate craft is registered. Eight stones craft a furnace; seven do not; multi-output crafts produce the correct count.
2. Drive a real craft action through the native handler: preview and actual result agree, input and output stacks conserve exactly, the Rust veto occurs before `a->apply`, and only locked batch FFIs are used.
3. Hold a worker during `TOSERVER_INVENTORY_ACTION` craft: the actual native event invalidates older results/deltas and no item or milestone is duplicated/lost. Fault-inject player save and commit crashes and verify F08 recovery.
4. Source checks prove no Factuanti C++ craft validator or second progression/recipe path remains.

**Client image test:** decode the real PNG with the null video driver; assert non-null 16×16 image data and expected pixels/alpha, with truncated/corrupt controls failing loudly. Tier 2 checks for decoder/missing-texture errors and Tier 3 confirms the visible icon.

**Stock-client acceptance (F09):** execute the complete `SURVIVAL.md` path with real input, verify the gangue icon visibly renders, restart and confirm crafts/inventories/progression remain consistent without admin items.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** unknown content, engine registration rejection, insufficient grid/output space, full-inventory leftovers, native edits during craft, decoder failure, and restart at each journal point all fail explicitly without partial mutation.
- **Security:** Rust revalidates every craft server-side; C++ retains engine security and pre-apply veto and reports actual native results. Clients cannot forge recipe outcomes, unlocks, or progression.
- **Persistence:** crafts are Rust content revalidated at startup; selected unlocks/progression persist through F08, and player inventories through engine saves with explicit reconciliation. Craft-related native/Rust changes use the journal when both change.
- **Bandwidth:** existing craft/inventory packets only; registration is startup-only and image assets use the stock texture path.

### 8. Dependencies

Roadmap register: F06 needs F01, F03, and F05; implementation also uses F04/F08 for vetted craft transactions and persistence. F10 consumes unlock fields and gates the generator after coal discovery; F11 completes wave-1 item chains and owns `FluidRequirement`; F21 owns wave-2 fluid API; fluid recipes follow in wave 3. F18/F20/F21/F19/F22 supply later approved content. F09 proves the full path with a real stock client.

### 9. Done criteria

- [ ] Every craft name validates dynamically against the unified Rust registry/actual nodes; C++ performs only `CraftDefManager` registration/actual-result adaptation and no duplicate game rules exist.
- [ ] Every real craft action receives typed Rust allow/deny before `a->apply`; actual results alone consume/produce and update progression. Rust-state-changing crafts have one batch generation owner and journal coverage, while vetted player-only crafts follow §0.4 native-wins without a fabricated delta.
- [ ] The stone-only bootstrap and fueled coal generator form the explicit Tier-1 bridge to steam; F10 gates later use and the complete stock-client path has no circular dependency or admin items.
- [ ] Later approved F11/F18/F20/F21/F19/F22 content is referenced by roadmap wave/ownership, not declared unavailable; wave-1 item recipes/`FluidRequirement`, wave-2 fluid API, and wave-3 fluid recipes remain distinct.
- [ ] The existing gangue PNG passes real decoder and stock-client render validation; new WIP comments are English before commit.
- [ ] Rust, real C++ adapter, image, journal crash/recovery, and full stock-client acceptance tests pass.

---

## F07 — Single-authority ore deposits, conservative digging, and drill discovery

> **Status (2026-12-25):** rule layer landed — the single fail-closed `OreIdentity` resolver
> (`parse_ore_identity`/`is_ore_identity`, now carrying `base_resource_item` for DiscoverOre), the
> native deposit state/depletion classifier (`DepositAmount`, `deposit_amount_from_metadata`,
> `deposit_depletion`) and the conservative manual-dig planner. Drill extraction is
> **native-wins through the drained batch**: `tick_miner` is hint-only, the C++ bridge routes drill
> hints to `OP_KIND_MINER_EXTRACT`, and `runDrainedBatch` reads the native counter through the
> provider, applies the field-scoped decrement + output and commits only the actual result — the
> dual-authority eager path (`applyMinerOreDepletion`) is removed. DiscoverOre is re-hooked onto the
> batch commit. **First-use init landed:** the batch derives the deterministic candidate
> (`deposit_init_candidate`: grade + capacity from content + world seed + position), commits it
> atomically as four metadata fields on first extraction and re-applies the in-batch init for a second
> op on the same deposit; the world seed is supplied via `factory_set_world_seed` (from
> `batchPrepare`); `ensureOreMetadata` is retired from the drill path (`updateMinerTarget` computes
> purity/capacity from seed + content). Two-op conservation on one deposit is proven at the FFI level.
> **Manual-dig codec landed (2026-12-25):** manual digging now routes through the locked drained batch
> (`OP_KIND_MANUAL_DIG` + `dry_run_manual_dig`) — Rust owns the dig decision (full-inventory preflight via
> `simulate_manual_dig_yield`, first-use `DepositInitCandidate`, depletion, DiscoverOre) and the engine keeps
> inventory storage; the batch applies the player yield + deposit-counter postimages atomically under the CAS
> (player-store path: `capturePlayer` / `FactoryPlayerWritePod` / `applyPlayerWrites` / `savePlayers`), and
> exhaustion clears the attached drills (`clear_miners_targeting_deposit`). The legacy C++ manual-dig +
> `ensureOreMetadata` path is retired; the node is KEPT on every outcome (the node→stone transition is a
> separate increment — it needs engine content ids).
> Remaining (WP4 / guide steps 3, 5–13): the literal two-miners/shared-deposit conservation test (blocked:
> `deposit_pos = miner_pos − Y` is injective — a deposit-model decision is needed), and the node→stone
> transition + clear-all visual on exhaustion.


### 1. Objective and non-goals

**Objective:** maintain one native-metadata storage-of-record remaining counter per deposit once initialized, with Rust owning all extraction, identity, purity, depletion, and discovery rules and only derived caches in Rust. Absent ore metadata remains explicitly `Uninitialized` with no authoritative amount until the first approved F16 **ore** inspection or drill/manual extraction; absent oil metadata remains `Uninitialized` until the first approved F21 pump extraction, with no oil inspection initializer in v1. First drill/manual extraction handles ore absence in its locked dry-run, and every refusal initializes nothing. Read-only scanners and mirror/block-load rebuilds never create metadata. Drills and manual digs prepare typed hints, dry-run against canonical native map/player snapshots, apply approved field-scoped postimages through F04's batch CAS, and commit only actual durable results. Manual digging extracts exactly 1 unit using the same unit conversion as drills, preserves the node until zero, and refuses before any decrement when the complete yield does not fit the **full player inventory**.

**Non-goals:** independent C++ deposit/purity/decrement rules; a second authoritative Rust counter persisted in the Rust snapshot/journal; destroying a deposit on an ordinary dig; dropping or partially extracting a refused yield; independent per-miner counters; guessed F16 stage names; two miners duplicating a shared counter; finite oil rules (F21 reuses this pattern); preserving unlocked miner/sync FFIs or obsolete delta layouts for compatibility.

### 2. Current evidence versus target

**Current evidence:**

- Rust miners and C++ `applyMinerOreDepletion` currently decrement separate copies of `ore_remaining`. `Machine::tick_miner` decrements `miner_ore_remaining` and produces output in Rust; C++ `FactoryBridge::applyMinerOreDepletion` independently decrements node metadata and replaces an exhausted node with stone. C++ also replaces exhausted nodes outside the normal map-event path, so Rust can keep producing from an exhausted deposit.
- `FactoryBridge::updateMinerTarget` copies metadata remaining/purity into each miner through the current unlocked target FFI, which is a removal target rather than an interface to preserve. It lacks a canonical target ore position, so clear-all-on-exhaustion is not yet representable and multiple miners can desynchronize a shared deposit.
- Current manual digging removes the whole ore node/metadata before adding one raw item and can log a full-inventory leftover as lost. This is a confirmed conservation bug to replace.
- `isOreNodeName` currently accepts a bare `factuanti:ore_*` prefix, while exact C++ tables drive `findOreDef`/`oreNameToRawItemName` purity/raw-item/metadata lookups. A stage node can pass the prefix check and fail the exact lookup. No F16 stage nodes exist yet; their names must be explicit future registry entries.
- `ensureOreMetadata` can initialize `ore_type`, `ore_purity`, `ore_max`, and `ore_remaining` in native node metadata. Its existence is not roadmap §6.6 compliance: target call paths must represent absent required fields as `Uninitialized` and restrict initialization to approved locked F08 inspection/extraction postimages. Native metadata remains the finite-counter storage of record; no second counter belongs in the Rust snapshot/journal.
- `MinerExtractRequest = 10` and `TransferIntent = 11` are transitional internal assignments, not external compatibility requirements.

**Target:** one native counter per initialized canonical deposit position, explicit `Uninitialized` for absent metadata, Rust `OreIdentity` for base and stage nodes, atomic first-inspection initialization without decrement or first-extraction initialization plus decrement, full-inventory manual-dig preflight, actual-result mirror sync, and clear-all miners on proven exhaustion. Read-only scanners and mirror/block-load rebuilds never initialize or report an authoritative amount.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/content/ores.rs` (new) | `OreIdentity`, `OreRegistry`, `parseOreIdentity`, `OreYield` | One explicit base/stage registry and canonical raw-item/purity identity shared by all consumers; `OreYield` is the single drill/manual base-unit conversion helper (manual is exactly 1). |
| `factory_rust/src/sim/deposits.rs` (new) | `DepositView`, `DepositAmount`, `DepositInitCandidate`, `NativeDepositSnapshot`, extraction prepare/actual commit | Represent all-fields-absent as `Uninitialized`, all-fields-present/valid as initialized, and partial/contradictory fields as invalid/corrupt; keep deterministic candidates attempt-local and never persist a second counter. |
| `factory_rust/src/sim/machine.rs` | `tick_miner`, miner target state | Emit requests/hints only; remove authoritative local `miner_ore_remaining` decrement and store canonical target ore position. Target assignment and block-load/mirror rebuilds only read native presence and never initialize absent metadata. |
| `factory_rust/src/sim/batch.rs` | `MinerOperation`, `ManualDigOperation`, `DepositInitializationOperation` | Dry-run initialized and first-use extraction/inspection poststates, including native output/player capacity, inside the drained batch. `DepositInitializationOperation` is an internal Rust `BatchOperation` type only, dispatched exclusively through `factory_batch_prepare_locked`/`factory_batch_commit_locked` under `SimWriteTransaction`; it is never a standalone helper, public FFI, or unlocked alias. |
| `factory_rust/src/ffi.rs` | canonical locked miner/manual/discovery operation codecs and common batch boundary | Use only `factory_batch_prepare_locked`/`factory_batch_commit_locked` and the existing batch-boundary `_locked` calls under `SimWriteTransaction`; remove unlocked predecessors and duplicate mirror paths. |
| `factory_rust/src/sim/persistence.rs` | Rust state sections and native presence reconciliation | Persist discovery/progression/machine progress only; do not persist a second ore/oil counter or an initialization candidate. Restore/rebuild preserves `Uninitialized` when native fields are absent. |
| `src/factuanti/factory_bridge.cpp/.h` | `applyMinerOreDepletion`, `updateMinerTarget`, direct mirrors | Delete independent decrement/authority and forward canonical snapshots/actual results only. |
| `src/factuanti/ore_registration.cpp/.h` | `ensureOreMetadata`, `findOreDef`, `oreNameToRawItemName` | Consume Rust ore definitions; retain native metadata storage adapter and remove C++ prefix/purity/deposit rules. |
| `src/network/serverpackethandler.cpp` | interact security, chat, prediction fixup, inventory veto | Forward typed dig events; preflight full inventory; emit refusal chat and authoritative stock fixups. |
| `src/server.cpp` | `onMapEditEvent` | Generic typed-event forwarding; no independent depletion or target authority. |
| `src/test/test_factuanti.cpp` | deposit/adapter TEST_CASEs | Locked-batch, full-inventory, multi-miner, stage, crash, and stale-CAS proof. |

### 4. Data and ABI changes

- Native metadata remains the counter storage of record once initialized. Existing ore fields are `ore_type` (canonical base ore identity), `ore_purity` (25/50/75/100), `ore_max`, and `ore_remaining`; F21 owns the corresponding oil fields and rates. Canonical map-block images include the presence or absence of every gameplay metadata key, node content ID/param1/param2, and any related inventory/item metadata. `NativeDepositSnapshot` carries explicit per-field presence bits derived from that canonical image: all required fields absent is `DepositAmount::Uninitialized`; all present and valid is `DepositAmount::Initialized`; any partial, unknown, contradictory, zero-max, or remaining-greater-than-max set is invalid/corrupt. Absence is not `remaining = 0`, and invalid present data is never treated as absent, clamped, completed, or overwritten. If a new native key such as an identity version is introduced, it is a saved-layout change requiring an explicit F08 migration; do not silently add a second counter.
- `DepositView` combines canonical `OreIdentity` with `DepositAmount`. `DepositInitCandidate` contains only the deterministic identity/type, purity where applicable, and max derived from approved content plus world seed and position; it exists only inside the first approved locked dry-run, is never an authoritative read-only preview, and is discarded on every refusal. It is not a native key, Rust snapshot section, journal authority, or second counter.
- Rust `OreIdentity` contains the canonical base node name, canonical base resource ID, raw-item base, and optional explicit stage variant. `parseOreIdentity` maps every approved base and F16 stage node to its base identity and fails closed for unknown names. Drilling, manual digging, purity, depletion, discovery, scanner queries, and deposit presentation all call this one resolver; no prefix-only acceptance or separate exact-name guesses remain.
- `MinerTarget` derived data contains `miner_pos`, canonical `deposit_pos`, and `OreIdentity`. It is rebuilt from actual native nodes/map events/block loads and is not a second authority; rebuilding it reads presence but never creates missing metadata. `MinerExtractRequest = 10` remains only while a real adapter consumer needs that transitional message; `TransferIntent = 11` stays reserved for F12/F24 and 12 is next unassigned. Delete obsolete POD/mirror/assertion layouts when consumers disappear; do not preserve a union size for compatibility.
- Target canonical locked operation codecs used inside F04's batch are `factory_set_miner_target_locked`, `factory_miner_prepare_locked`, `factory_miner_commit_locked`, `factory_manual_dig_prepare_locked`, `factory_manual_dig_commit_locked`, `factory_clear_miners_targeting_locked`, `factory_note_ore_mined_locked`, and `factory_sync_machine_inventories_locked`. They are operation codecs called by `factory_batch_prepare_locked`/`factory_batch_commit_locked` under `EnvAutoLock` + `SimWriteTransaction`, **not** independent adapter transactions. No unlocked miner/grant/discovery/sync wrappers may bypass the batch. F16 inspection and F21 pump extraction supply Rust `BatchOperation` codecs through these same outer helpers and guard; they do not acquire a separate transaction or call an unlocked initialization API.
- A drill prepared operation contains the expected deposit map-block hash and field-presence bits, canonical target position/identity, complete native miner input/output preimages, and the exact output postimage computed by `OreYield`. For an initialized deposit it contains the native purity/max and `remaining - yield`; for an `Uninitialized` deposit it contains the attempt-local candidate's complete initial fields and `remaining = max - yield`, with output and decrement in the same postimage. A manual-dig prepared operation uses exactly 1 base unit through that same helper, preflights the **full player inventory** before any decrement, and additionally contains every touched player inventory field pre/postimage and the entire yield simulation; its first-use postimage uses `remaining = max - 1`. Actual results report native presence/counter/node/inventory hashes and moved counts; Rust never blindly adds a second mirror stack. `Uninitialized` is not `RefusedEmpty`: only an initialized zero counter takes the empty path.

### 5. Ordered implementation steps

1. **Create one Rust `OreIdentity` registry for base and stage nodes.** Consolidate legacy deposit/raw-item data into `content/ores.rs`. Every canonical base and every approved F16 visual-stage name gets an explicit entry containing canonical base node, raw-item base, and stage. `parseOreIdentity` fails closed for unknown names. Drilling, manual digging, purity, depletion, discovery, scanner queries, and deposit presentation all call this one resolver; remove the C++ prefix check and separate exact-name guesses. F16 adds actual stage names in the same content change—F07 tests use a clearly labeled synthetic stage until then.
2. **Move purity and depletion rules to Rust while retaining native counter storage.** Define the deterministic content + world-seed + position derivation as `DepositInitCandidate`, but invoke it only inside the first approved locked inspection/extraction dry-run; read-only scanners, presentation, mapgen registration, and mirror/block-load rebuilds must not call it or expose its result as an authoritative amount. For an initialized native snapshot, use its actual purity/max/remaining and reject zero max, remaining greater than max, unknown identity, or contradictory fields as corrupt. Use roadmap thresholds with `u64` arithmetic: full when `remaining * 100 > ore_max * 66`; medium when above 33% and at most 66%; low when nonzero and at most 33%; stone at initialized zero. `Uninitialized` is not zero and is not exhausted. A base→stage→base transition changes presentation only and preserves canonical identity and the native counter. The native adapter applies only approved node/metadata storage postimages.
3. **Migrate legacy rules and storage once without initializing deposits.** Move deposit tables, exact lookup, purity, and raw-item mapping into Rust. Reduce C++ ore registration to native storage/mapgen adapters that consume Rust definitions and read/write metadata with actual results; retire `ensureOreMetadata` as a gameplay initializer and permit only the thin field-scoped storage apply of an approved Rust postimage. F08 migrates existing valid native fields only when the saved layout changes: complete initialized metadata remains native-wins, all-required-fields-absent remains `Uninitialized`, and partial/contradictory present metadata follows the corrupt/quarantine path rather than being completed or clamped. Migration, restart, and mirror/block-load rebuilds never derive or write a candidate. Delete the old C++ independent decrement and Rust per-miner authoritative counter rather than leaving both authorities alive. Do not add `ore_remaining`, an oil counter, or `DepositInitCandidate` to the Rust snapshot/journal; transient canonical journal images remain recovery data only.
4. **Emit miner requests as hints only.** At `MINER_CYCLE_TICKS`, `tick_miner` produces and decrements nothing, holds completed progress, and emits `MinerExtractRequest` into F04's tick-local collector. F04 publishes only a generation-matching result and drains a bounded local batch before commits. The drained request remains a hint requiring fresh prepare/CAS.
5. **Prepare drill extraction from either initialized or absent native state, with full-output preflight.** Under `EnvAutoLock` + `SimWriteTransaction`, the adapter captures the current deposit node/metadata presence bits and canonical hash plus the complete native miner input/output snapshots, verifies durable baselines, and calls `factory_miner_prepare_locked` inside `factory_batch_prepare_locked`. Every already-drained request remains only a hint. Rust resolves `OreIdentity` and classifies the snapshot as initialized, `Uninitialized`, or corrupt; corrupt/partial present fields are refused through the F08 corruption path, never completed or clamped. For an initialized deposit, Rust uses the actual native purity/max/remaining and expected hash. For an `Uninitialized` deposit, Rust may derive `DepositInitCandidate` only in this approved first-extraction dry-run, computes the drill yield with `OreYield`, and uses the candidate solely to size that attempt; it does not publish an authoritative preview or persist the candidate. Rust simulates the entire native output addition using F03 limits before preparing any decrement. A full output, invalid target, stale hash, or other refusal returns a typed refusal with no metadata initialization, native counter decrement, output, discovery, or candidate persistence; `OutputFull` otherwise retains exactly F04's ready-progress hold and expected-outcome treatment, but still initializes nothing. On success, the prepared postimage contains either the initialized native decrement or the complete first-use identity/purity/max fields plus `remaining = max - yield`, together with the output postimage in one atomic operation. Sequential dry-run poststate and native-hash revalidation serialize all miners targeting one deposit: exactly one first-use initialization transition can succeed, while a later hint must be revalidated against the actual initialized poststate and may perform its own single decrement only if still valid; a stale first-init hint is reprepared, never applied with its old candidate.
6. **Apply and commit only actual drill results.** Under the same `EnvAutoLock` + `SimWriteTransaction`, the C++ adapter compares the expected deposit presence/hash and inventory hashes, applies only Rust-approved output/counter/node postimages with grouped durable map saves, and verifies durable readback hashes/actual results. The approved postimage must contain initialization plus decrement together for a first extraction, or only the revalidated decrement for an already initialized deposit; no commit path may initialize from a stale candidate after the native hash changed. On success, `factory_batch_commit_locked` appends the committed record itself and invokes `factory_miner_commit_locked`, which updates Rust progress/discovery/derived views exactly once, and `factory_sync_machine_inventories_locked`, which re-syncs the **full native input/output inventories** so Rust never adds a second mirror stack. The outer helper closes generation once and returns actual results for publication before guard release; the caller performs no second append, mirror sync, or generation close. On refusal/failure before prepared, no deposit initialization or decrement occurs; after prepared, F08 recovery decides from actual pre/post hashes and rolls forward the exact atomic postimage or quarantines. `NoInput`/invalid/exhausted targets reset or clear as specified; `OutputFull` holds ready progress without decrement **and without first-use initialization**.
7. **Clear every miner on actual exhaustion.** When the committed native counter reaches zero, Rust approves the stone transition in the same prepared postimage and `factory_batch_commit_locked` calls `factory_clear_miners_targeting_locked(ore_pos)` under `SimWriteTransaction`. It clears **all** derived miner targets whose canonical target position matches, returns the count, and leaves miners targeting other deposits untouched. `factory_sync_machine_inventories_locked` in that same outer helper confirms actual node/inventory results; no stale request can grant again and the caller performs no second sync/close.
8. **Report discovery only after actual extraction, never after inspection or a read-only view.** Under `EnvAutoLock` + `SimWriteTransaction`, both successful drill and manual commits call `factory_note_ore_mined_locked` inside `factory_batch_commit_locked` with the canonical **base** resource ID, never a raw grade or stage ID. Refused digs, denied grants, stale/replayed requests, F16 inspection (including first-use initialization), F23 scans, and mirror/block-load rebuilds report nothing. Target creation/replacement uses `factory_set_miner_target_locked` inside `factory_batch_prepare_locked` with canonical identity and ore position; it only reads native presence and never initializes absent metadata. A visual stage retains the deposit, while a different base ore is a new deposit and never inherits the old counter.
9. **Preflight the FULL player inventory and deposit state for manual digging before any decrement.** The C++ security adapter captures the complete player `Inventory`—every list, not only the wielded stack—and the current node/metadata presence bits and canonical hash as a hint outside locks. Under `EnvAutoLock` + `SimWriteTransaction`, `factory_manual_dig_prepare_locked` inside `factory_batch_prepare_locked` re-reads the complete player inventory and deposit snapshot, revalidates identity/current native state, and classifies initialized, `Uninitialized`, or corrupt state. For an initialized deposit it uses actual native values; for an `Uninitialized` deposit it derives `DepositInitCandidate` only in this approved first-extraction dry-run. It computes the fixed 1-base-unit yield with the same `OreYield` conversion used by drills and simulates that entire yield on a copy of the complete inventory using only Rust-approved destination lists and F03 limits **before preparing any metadata initialization or decrement**. Any leftover returns `RefusedInventoryFull` with the node kept and no metadata creation/initialization, counter or derived-cache mutation, inventory/output mutation, discovery, or candidate persistence. F04's established expected-outcome/progress journal and generation handling remains unchanged, but it records no deposit initialization or decrement. Only an initialized zero counter returns `RefusedEmpty`; `Uninitialized` is not empty, and corrupt/partial present metadata is never treated as either. No partial extraction, world drop, or refusal-time initialization is allowed.
10. **Revalidate and commit manual digging atomically, including first-use initialization.** If preflight fits, Rust returns a typed prepared operation with expected deposit presence/hash and full player-inventory hashes and the complete yield. For a first extraction its single postimage contains the complete initial identity/purity/max fields, `remaining = max - 1`, and the player output; for an initialized deposit it contains only the revalidated `remaining - 1` and player output. Under the same `EnvAutoLock` + `SimWriteTransaction`, the adapter re-reads/compares the full player inventory and deposit presence/hash, applies the approved map and touched player postimages, and performs separate grouped durable map/player saves. A leftover or other validation failure found during dry-run before the durable prepared write refuses the whole dig with no deposit mutation; a stale first-use candidate or hash mismatch is discarded and the operation is reprepared against actual native state, including a fresh full-inventory preflight, never applied over it. If another first user initialized the deposit, the reprepared operation uses that actual initialized counter and may perform only its own valid later decrement; it never initializes again. Once prepared exists, any mismatch or uncertain durability follows F08 exactly: roll forward only exact preimage stores, commit only exact postimage stores, and quarantine any neither/unreadable store, preserving initialization plus decrement as one indivisible postimage. On actual durable/readback success, `factory_batch_commit_locked` appends the committed record itself and invokes `factory_manual_dig_commit_locked`, which updates derived state/discovery once and calls `factory_clear_miners_targeting_locked` at initialized zero; the outer helper closes generation once and returns actual results for publication before guard release, with no caller second append/sync/close. The node is kept on every refusal and on successful non-exhausting extraction.
11. **Emit honest stock refusal/prediction feedback.** A full-inventory refusal sends the English system chat `Inventory full — ore deposit left unchanged.` and `SendInventory(player, true)`. It also sends authoritative node/metadata fixup with `prediction_success = false`; no world item is spawned and no metadata decrement occurs. Successful kept-node digging uses the same false/fixup rule when the client predicted removal. For every predicted dig, compare the actual node name and `param2` with the server-recomputed prediction; `had_prediction` alone is never success. A non-ore removal control may report true only when readback is actually air with the expected param2. Test all three paths.
12. **Wire first inspection and later consumers through the same locked boundary.** F07 owns the shared deterministic deposit-initialization logic as an internal Rust `BatchOperation`, not a new public FFI or unlocked helper. F16's first approved normal inspection submits that operation through `factory_batch_prepare_locked` and `factory_batch_commit_locked` under `EnvAutoLock` → `SimWriteTransaction`; its atomic native postimage writes identity/type, purity where applicable, max, and `remaining = max` with zero decrement, no output, no mining discovery, and no reset of an already initialized counter. Subsequent inspections are read-only. F21 pump extraction uses the same operation through those outer helpers and guard, but its first approved extraction postimage initializes and decrements together; F21 owns oil content, rates, and reservoir rules. F23 scanners, presentation caches, mapgen registration, and mirror/block-load rebuilds use read-only native snapshots, report no authoritative amount while fields are absent, and create neither native metadata nor a Rust snapshot/journal delta. Every concurrent first user revalidates native hash and evolving poststate, so exactly one initialization transition succeeds; inspection/inspection, inspection/extraction, and extraction/extraction races never duplicate initialization or decrement the same yield twice.
13. **Delete and migrate obsolete paths.** Remove C++ deposit/purity tables and prefix lookup, `ensureOreMetadata` as a gameplay initializer, independent metadata decrement, Rust per-miner counter authority, mirror depletion at cycle completion, and every unlocked miner/grant/discovery/sync alternative. Migrate call sites/tests to the canonical locked batch codecs and existing worlds through F08's one-time native-metadata import/revision reconciliation only if saved layouts change; absent fields remain `Uninitialized` during that reconciliation. F21 pumps must reuse this native-counter + prepare/CAS/actual-commit pattern so two pumps cannot duplicate a shared reservoir; F12/F24 use F04's same generation boundary.

### 6. Tests

**Rust tests** (`factory_rust/src/sim/tests.rs` and `sim/deposits.rs` tests):

Every locked codec call below runs under `EnvAutoLock` → `SimWriteTransaction`, with `factory_batch_prepare_locked` or `factory_batch_commit_locked` as the outer batch helper. Pure `OreIdentity`/`OreYield` rule tests perform no native mutation and call no standalone FFI.

1. Enumerate every canonical base and explicit stage dynamically: `parseOreIdentity`, canonical base/raw-item lookup, deterministic candidate derivation, and discovery ID agree; unknown prefix-like names fail closed. Repeat with every actual F16 stage when it lands. Separately enumerate presence combinations: all required fields absent produces `DepositAmount::Uninitialized` with no authoritative amount; a present zero is distinct from absence; partial, contradictory, zero-max, and remaining-greater-than-max present sets are invalid/corrupt and are never clamped, completed, or overwritten.
2. **Two miners on absent metadata:** attach both through `factory_set_miner_target_locked` inside `factory_batch_prepare_locked` under `SimWriteTransaction`, then submit their hints through `factory_batch_prepare_locked` invoking `factory_miner_prepare_locked`. Prove exactly one first-use initialization transition commits through `factory_batch_commit_locked` invoking `factory_miner_commit_locked`; native hash and evolving-poststate revalidation prevent a stale candidate from being applied twice. Each accepted extraction decrements exactly once and is followed by `factory_sync_machine_inventories_locked`, with no blind mirror add. Prove conservation as `successful_taken + ore_remaining == ore_max` after initialization, whether the second hint is validly reprepared as a later extraction or refused; never require only one extraction when two sequential extractions are legal. Repeat with separate racing batches and with a full output on the first hint: the refusal initializes nothing and leaves all required fields absent.
3. **First inspection versus first extraction, in both orders:** use a clearly labeled synthetic F16 `BatchOperation` consumer until F16 lands, dispatched only through `factory_batch_prepare_locked`/`factory_batch_commit_locked` under `SimWriteTransaction`. Inspection first must initialize with `remaining == max`, zero decrement, no output, and no `factory_note_ore_mined_locked` discovery; a later extraction through `factory_miner_prepare_locked`/`factory_miner_commit_locked` decrements from that actual max. Extraction first must initialize and decrement in one postimage (`remaining == max - yield`) with output; a later inspection must neither reinitialize nor reset/decrement it and must not report discovery. Assert exactly one initialization in each order. Add inspection/inspection and extraction/extraction race controls, plus a synthetic F21 pump consumer until F21 lands, proving the same atomic first-extraction rule for oil without a second counter.
4. `OutputFull` on an absent deposit holds only F04's specified ready progress and expected outcome, with no metadata initialization, decrement, output, discovery, or candidate persistence; invalid/corrupt/exhausted targets follow their distinct refusal paths. `factory_batch_commit_locked` invoking `factory_clear_miners_targeting_locked` clears several miners at one initialized-zero position and none at another; `Uninitialized` never takes the exhausted path. Stale local requests are refused or reprepared before mutation.
5. `factory_batch_prepare_locked` invokes `factory_manual_dig_prepare_locked` under `SimWriteTransaction`; manual preflight refuses a full or partially full **complete inventory copy** before any decrement, with the node kept and no metadata creation/initialization, counter or derived-cache mutation, inventory/output mutation, discovery, or candidate persistence. F04's specified expected-outcome/progress journal and generation handling is separately asserted and contains no deposit initialization or decrement. Repeat on absent metadata to prove refusal leaves it `Uninitialized`, and on initialized zero to prove only that state returns `RefusedEmpty`. A synthetic multi-unit helper test with only partial room refuses the whole yield; the game constant remains exactly 1. A successful first manual extraction through `factory_batch_commit_locked` invoking `factory_manual_dig_commit_locked` proves `remaining = max - 1` and the player output commit atomically.
6. Read-only scanner, presentation, mapgen-registration, mirror, and block-load tests start with genuinely absent metadata and prove no metadata creation, no authoritative purity/max/remaining/depletion/estimated-cycles amount, unchanged native hashes, and no Rust snapshot/journal delta. F23 coverage uses its real read-only scanner/snapshot path when that feature lands; it is not a synthetic initializing consumer. Restore/restart and legacy migration preserve absent fields as `Uninitialized`, preserve complete initialized native metadata as native-wins, quarantine partial/corrupt present fields, and never clamp an invalid count. Serialize the Rust snapshot/journal and prove neither a second `ore_remaining`/oil counter nor `DepositInitCandidate` is present; transient canonical journal images remain recovery data only.
7. Base→stage→base transitions preserve canonical identity, initialized purity/native counter, and raw item through the shared `OreIdentity`; unknown stage names fail closed. `factory_note_ore_mined_locked` inside `factory_batch_commit_locked` fires once per canonical base resource only after actual extraction commit; inspection, refused, stale, and replayed requests fire nothing.
8. Fault-inject refusal before prepared and crashes after baseline, after prepare, during each map/player save, before/during/uncertain commit append, after commit append, during mirror/generation close/publication, and during recovery for first-use drill and manual extraction. Verify all-pre/all-post/mixed/neither decisions preserve initialization plus decrement as one atomic postimage: refusal leaves metadata absent, recovery never exposes a partial initialization, and no ore, output, discovery, commit record, or generation close is duplicated.

**C++ adapter integration tests** (`src/test/test_factuanti.cpp`):

Every case below drives the real handler/adapter inside one `EnvAutoLock` → `SimWriteTransaction` drained batch. The outer `factory_batch_prepare_locked`/`factory_batch_commit_locked` helpers invoke the named codecs; no case calls a miner, manual-dig, discovery, clear, or sync codec as a standalone transaction.

1. Drive real drill requests through `factory_batch_prepare_locked` invoking `factory_miner_prepare_locked`, native CAS, then `factory_batch_commit_locked` invoking `factory_miner_commit_locked` and `factory_sync_machine_inventories_locked`: actual output and native derived metadata match the counter after every success, with no second mirror stack, commit record, or generation close. Start one case with all required metadata absent and prove the first successful postimage contains complete initialization plus decrement atomically; start another with initialized metadata and prove no reinitialization occurs.
2. **Two real miners on absent metadata:** attach both through `factory_set_miner_target_locked` inside `factory_batch_prepare_locked` under `SimWriteTransaction`, even if normal topology usually permits one. Race their requests through `factory_batch_prepare_locked` invoking `factory_miner_prepare_locked` and `factory_batch_commit_locked` invoking `factory_miner_commit_locked`; prove exactly one initialization transition, native-hash/evolving-poststate revalidation, no stale candidate application, and `successful_taken + ore_remaining == ore_max` after all accepted extractions. Verify actual initialized-zero exhaustion clears all through `factory_batch_commit_locked` invoking `factory_clear_miners_targeting_locked` while other targets remain. Repeat with the first output full: no field is created and the deposit remains `Uninitialized`.
3. Fill every player inventory list so the full yield cannot fit, first with absent metadata and then with initialized metadata. Drive the real dig handler under `SimWriteTransaction` via `factory_batch_prepare_locked` invoking `factory_manual_dig_prepare_locked`: assert `RefusedInventoryFull`, one English chat, unchanged complete inventory/node/metadata presence/counter/discovery, no drop, no deposit initialization/decrement or candidate persistence, and `prediction_success = false` with node/metadata/inventory fixup. Separately assert F04's specified expected-outcome/progress journal and generation handling, with no deposit mutation in that record. The absent case must remain absent, not become zero or initialized; repeat to prove no duplication.
4. A successful first manual commit through `factory_batch_commit_locked` invoking `factory_manual_dig_commit_locked` under `SimWriteTransaction` yields exactly 1 raw item and keeps the node while atomically writing initial fields and `remaining = max - 1`; a subsequent initialized commit decrements the actual native counter by 1 without resetting it. Repeated successes reach initialized zero and stone and clear all miners through `factory_clear_miners_targeting_locked` in the same outer helper. Only initialized zero returns `RefusedEmpty` without mutation; `Uninitialized` does not. A non-ore removal controls the actual-air prediction-success path.
5. **Real first-inspection/extraction races:** using a clearly labeled synthetic F16 consumer until F16 lands, submit inspection only through `factory_batch_prepare_locked`/`factory_batch_commit_locked` under `SimWriteTransaction`, and race it against real drill/manual extraction in both orders. Inspection first leaves `remaining == max`, no decrement/output/discovery; extraction first leaves `remaining == max - yield` with output, and later inspection neither reinitializes nor resets it. Assert exactly one initialization and canonical native readback/hash verification in both orders. Add a synthetic F21 pump consumer until F21 lands for the same oil first-extraction atomicity check; F23 uses only the real read-only scanner adapter and proves unchanged native and Rust snapshot/journal hashes and no authoritative amount on absent fields. Source/CI checks confirm no independent C++ decrement, metadata initializer, or unlocked helper route remains.
6. Pause between preflight and CAS, change the deposit presence/metadata or a player list through another real event, then resume: expected-hash comparison or guarded revalidation refuses/recovers without a stale decrement or stale first-use initialization. Interleave manual digs, drill grants, inspections, and native inventory actions during an in-flight tick; no stale CAS applies and conservation always holds. Transition base→synthetic stage→base while drilling/scanning; all lookups retain identity and initialized counter, and F16 repeats with real stage nodes when available.
7. Fault-inject refusal before prepared and crashes after baseline flush, after prepare, during map save, during player save, before/during/uncertain commit append, after commit append, during mirror/generation close and stock publication, and during recovery for first-use and initialized drill/manual dig. Verify all-pre/all-post/mixed/neither recovery, one commit record/close, and committed-record recovery without a second append/close after post-commit failure; initialization plus decrement is never partially exposed, refusal leaves absent metadata absent, and no ore or item is duplicated.

**Stock-client acceptance (F09):** through the real handlers and the same `EnvAutoLock` → `SimWriteTransaction` outer batch helpers, dig a previously uninspected deposit with space and with a completely full inventory; verify refusal chat, unchanged node/presence/counter/inventory, no initialization on refusal, and prediction fixup. Drill to initialized-zero depletion, observe discovery once and stone transition, and compare base/F16 stage behavior when F16 is available. Race two players digging/drilling and inspection versus extraction on absent metadata; exactly one initialization occurs and accepted yields never exceed the native total. Restart and rebuild mirrors/block loads: initialized native counters persist, absent metadata remains `Uninitialized` with no authoritative amount, and derived targets rebuild without writes.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** unloaded deposit, unknown/stage name, all-fields-absent `Uninitialized`, partial/corrupt present metadata, initialized zero, output/full player inventory, native edit between hint and commit, multiple miners, inspection/extraction races, replayed request, stage transition, and uncertain map/player durability all refuse or recover without duplication, silent initialization, or clamping. A refusal keeps the node and leaves absent metadata absent; only initialized zero is exhausted.
- **Security:** clients never submit amounts, purity, identity, target counter, initialization candidates, or success. C++ retains engine security and pre-apply inventory veto; Rust owns game decisions and derives candidates only inside approved locked dry-runs; native CAS supplies actual results. Derived metadata/cache cannot be used as a second counter or an authoritative read-only preview.
- **Persistence:** initialized native ore/oil metadata is the finite-counter storage of record and native-wins in ordinary recovery; absent required fields remain `Uninitialized`. The Rust snapshot/journal stores discovery/progression/machine progress but no second ore/oil counter or `DepositInitCandidate`. Transient canonical journal pre/postimages are temporary recovery data, not a second storage home or counter authority. Legacy import/migration happens once only if layout migration is needed, preserves absence, and never initializes during restart or derived-cache/block-load rebuilds.
- **Bandwidth:** one internal request/result round trip per 60-tick drill cycle and no new packet. A refusal sends only requester-unicast node/metadata/inventory fixup plus one small chat, with no broadcast, world item, authoritative preview, or retry loop; flood tests assert that exact bounded message set. Read-only scans and mirror rebuilds emit no initialization traffic.

### 8. Dependencies

F07 needs F03 and F04; F08 design starts with F01/F07 state shapes and owns native-metadata presence migration/journal recovery. F16 registers every stage in `OreIdentity` and owns the player-facing first normal inspection through F07's shared internal `BatchOperation` and the common locked F08 helpers, with zero decrement/discovery and read-only subsequent views. F21 owns oil content/rates and reuses the same locked first-extraction initialization-plus-decrement pattern for finite reservoirs. F23 scans through `OreIdentity` as a real read-only consumer with no metadata writes, authoritative absent amount, Rust snapshot/journal delta, or F08 dependency. F12/F24 share F04's generation-checked batch. F11's later recipe/delta work must use actual remaining ABI payloads and must not preserve obsolete union layouts.

### 9. Done criteria

- [ ] For every initialized canonical deposit, exactly one native-metadata remaining counter exists and is the sole authority; absent required ore/oil fields remain explicitly `Uninitialized` with no authoritative amount, partial/contradictory present fields are corrupt rather than absent, and no independent C++ decrement/initializer or second counter/candidate in the Rust snapshot/journal remains.
- [ ] Read-only F23 scanners, presentation, mapgen registration, and mirror/block-load rebuilds prove unchanged native and Rust snapshot/journal hashes, create no metadata, and report no authoritative purity/max/remaining/depletion/estimated cycles while absent; migration/restart preserves that absence.
- [ ] Every mutating implementation step and test uses the target locked codecs `factory_set_miner_target_locked`, `factory_miner_prepare_locked`/`factory_miner_commit_locked`, `factory_manual_dig_prepare_locked`/`factory_manual_dig_commit_locked`, `factory_clear_miners_targeting_locked`, `factory_note_ore_mined_locked`, and `factory_sync_machine_inventories_locked` inside `EnvAutoLock` → `SimWriteTransaction` with `factory_batch_prepare_locked`/`factory_batch_commit_locked` as the outer helpers; F16/F21 consumers use their internal Rust `BatchOperation` only through those same outer helpers, with no unlocked alias. Successful committed extractions re-sync full native input/output inventories through `factory_sync_machine_inventories_locked`, with no blind mirror add.
- [ ] First approved F16 **ore** inspection initializes deterministically from content + world seed + position inside the locked F08 batch with `remaining = max`, zero decrement/output/discovery, and no reset of initialized state; subsequent inspections are read-only. First drill/manual **ore** extraction or F21 **oil pump** extraction initializes and decrements in the same atomic postimage (`max - yield`, manual `max - 1`), and later operations use actual native state. F16 has no oil inspection initializer in v1.
- [ ] Two-miners-on-absent-metadata, inspection/inspection, inspection/extraction in both orders, and extraction/extraction tests prove native-hash/evolving-poststate revalidation permits exactly one initialization transition, no stale candidate application or duplicate decrement, and conservation (`successful_taken + remaining == max` after initialization); later legal extractions are not mistakenly forbidden.
- [ ] Manual digging through `factory_batch_prepare_locked` invoking `factory_manual_dig_prepare_locked` and `factory_batch_commit_locked` invoking `factory_manual_dig_commit_locked` under `SimWriteTransaction` preflights the complete player inventory and full 1-unit yield before any decrement or first-use initialization. Refusal keeps the node, leaves absent metadata absent and causes no counter/derived-cache/inventory/output/discovery mutation or candidate persistence, sends English chat, and emits prediction/inventory fixup without a drop; F04's specified expected-outcome/progress journal and generation handling remains unchanged and records no deposit initialization/decrement. Only initialized zero returns `RefusedEmpty`.
- [ ] Full drill output and every other refusal initialize nothing and persist no candidate; F04's specified `OutputFull` ready-progress hold/expected-outcome handling remains unchanged but contains no deposit initialization or decrement.
- [ ] One shared Rust `OreIdentity` covers every base and F16 stage for drilling, digging, purity, depletion, discovery, inspection, and scanning; transitions preserve identity/initialized native counter and unknown names fail closed.
- [ ] Multiple miners cannot exceed native `ore_max`; actual initialized-zero exhaustion clears all targeting miners through `factory_batch_commit_locked` invoking `factory_clear_miners_targeting_locked` under `SimWriteTransaction`; discovery uses `factory_note_ore_mined_locked` in that outer helper once per base resource after actual extraction success, never after inspection/refusal.
- [ ] First-use and initialized drill/manual native+Rust changes have prepared/commit journal coverage and refusal plus all-pre/all-post/mixed/neither crash tests proving atomic initialization/decrement, no partial initialization, and no duplicated ore/item/discovery/commit/close; old C++/unlocked paths and obsolete POD/assertions are deleted with any required legacy migration.
- [ ] Rust, real C++ adapter, stock-client conservation/prediction/stale-race/read-only tests pass; direct Rust tests alone are not acceptance, and synthetic F16/F21 consumer tests are not represented as completed F16/F21 integration.

---

## F08 — Versioned simulation snapshot, append-only batch journal, and recovery

> **Status (2026-12-24, WP1):** core landed — codecs/framing, journal
> writer/scanner/compaction, snapshot record codec, the §6.1 recovery engine (every table row
> tested), the migration chain with synthetic v1→v2 vectors, `PersistenceManager` (retention
> ≤ 80 MiB, read-only mode, 60 s / 8 MiB checkpoint), `FactorySim` capture/restore + durable
> `next_intent_id`, the guarded FFI batch surface, the C++ `NativePersistenceAdapter` + Server
> wiring; live-server fresh→checkpoint→restart proof recorded in the roadmap §3.2. Remaining:
> deposit-init semantics inside batches (F07), the player-store path, the legacy-world importer,
> engine crash-point tests (F09), the drained-batch live replacement (F04) and the measured I/O
> targets.


### 1. Objective and non-goals

**Objective:** Rust owns the complete Factuanti persistence implementation: bounded hand-written little-endian serialization, SHA-256 checksums, atomic snapshot replacement, append-only prepared/commit journal, durable-hash baseline manifests, per-database native save coordination, restore, migration, compaction, and read-only recovery. Engine map blocks, player inventories, native metadata, and finite counters remain engine-owned storage with the storage homes in §0.2. Production uses current snapshot plus one backup, an append-only journal, grouped per-database saves, and durable-hash baseline skip; a single-file rewrite is correctness bring-up only.

**Non-goals:** a second C++ snapshot/journal format, header/writer, or recovery-rules layer; serde/bincode; per-node authoritative simulation metadata; a second Rust ore/oil counter or native inventory authority; preserving old serialize FFIs for compatibility; fresh sim, empty progression, or clamped counts over corruption/newer saves; changing engine map/player save formats or the stock protocol; treating a full snapshot rewrite per batch as production scale evidence.

### 2. Current evidence versus target

**Current evidence:**

- **Stale (landed, F08 foundation):** the Rust persistence *substrate* now exists in `factory_rust/src/sim/persistence.rs` + `sim/persistence/*` (~2,900 lines, uncommitted WIP, 193/193 suite): bounded little-endian codecs with typed `PersistenceError` (no panic/clamp), SHA-256 via the pinned `sha2` crate, the §4.2 128-byte record header/trailer framing + chain, the §4.3 snapshot payload + section directory, the journal anchor, the §4.6 prepared/committed record payloads, the §4.4 canonical map/player/item-metadata native-store images with domain-separated hashes, the §4.5 durable-hash manifest, the machines/belts-logistics/power/fluid/progression section codecs, and the snapshot atomic-replacement lifecycle (temp → fsync → validated-primary `.bak` rotation → rename → directory fsync, 32 MiB cap). **Still missing:** the remaining section codecs (statistics/next-intent), the append-only journal writer, the `factory_batch_prepare/commit/recover_locked` FFI, the C++ `NativePersistenceAdapter` (`src/factuanti/persistence.cpp`), `recovery.rs`/`migrate.rs`, compaction/checkpoint, per-database grouped saves, and every crash-point/retention/I-O test. There is still **no end-to-end save/restore**: nothing writes `<world>/factuanti_sim.dat`/`factuanti_journal.log` and `FactorySim` has no serialize/restore wiring yet.
- Native map/player/metadata saves exist, but current ore metadata and C++ mirror state reflect the old architecture and require explicit legacy reconciliation rather than being treated as a new Rust authority.
- Native finite ore counters currently live in node metadata, while Rust miners also keep per-miner remaining values. F07 removes the latter authority; F08 must not reintroduce it in the Rust snapshot/journal. Restore and reconciliation preserve all-required-fields-absent as `Uninitialized`, complete valid initialized fields as native-wins, and partial/contradictory present fields as corrupt rather than completing or clamping them.
- `loadGameConfAndInitWorld` in `src/content/subgames.cpp` creates `world.mt` and `map_meta.txt` when absent and knows whether the world existed before creation. This can supply evidence for distinguishing a legitimate new world from an existing/unmarked world, but origin evidence is not a second save authority and must be tested for main-menu and dedicated-server creation.
- Current Rust release panic is abort; F04 changes it to unwind with FFI/Rayon containment. Persistence readers must return typed errors for every invalid input rather than relying on panic behavior.

**Target:** versioned snapshot + append-only checksummed journal with exact prepared/commit recovery, native canonical field-scoped hashes, per-database grouped durable saves, bounded retention, and measured I/O budgets.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `factory_rust/src/sim/persistence.rs` (new) | `PersistenceManager`, `SnapshotCodec`, `JournalCodec`, `NativeStoreCodec`, `DurableHashManifest`, `RecoveryManager` | Own the entire snapshot/journal lifecycle, canonicalization, hashing, append/compaction, recovery, and migration. |
| `factory_rust/src/sim/persistence/` (new modules) | `snapshot.rs`, `journal.rs`, `native_store.rs`, `recovery.rs`, `migrate.rs` | Keep bounded LE codecs and recovery decisions separately testable. |
| `factory_rust/src/sim/deposits.rs`, `sim/mod.rs` | serializable Rust-owned state | Include machine progress, belts and physical sorter/merger/splitter buffers in transit, power/fluid simulation, progression/statistics, weather override/expiry, reactor/rocket state, and `next_intent_id`; exclude native counters/inventories/logistics configuration and derived caches. |
| `factory_rust/src/ffi.rs` | `factory_batch_prepare_locked`, `factory_batch_commit_locked`, `factory_batch_recover_locked` | Canonical guarded engine-adapter boundary and actual I/O results; replace old serialize/restore paths when consumers are removed. |
| `factory_rust/Cargo.toml` | release profile and `sha2` dependency | Release unwind (F04) and a reviewed Rust SHA-256 implementation, pinned in `Cargo.lock`. |
| `src/content/subgames.cpp` | `loadGameConfAndInitWorld` | Supply engine world-origin evidence before creating a previously nonexistent world; do not own Factuanti recovery. |
| `src/server.cpp` | init, `AsyncRunStep`, shutdown | Supply world path/origin/canonical native snapshots and typed schedule/shutdown events; coordinate grouped engine saves. |
| `src/factuanti/persistence.cpp/.h` (new thin adapter) | `NativePersistenceAdapter` | Supply canonical native-store snapshots, durable save/readback acknowledgments, and world path; no second Factuanti save format or recovery rules. |
| `src/factuanti/persistence.cpp/.h` (former C++ writer, if present) | C++ snapshot/journal writer/recovery/reconcile | Delete the second game-format writer and recovery logic; retain only the thin native-store adapter. |
| `src/test/test_factuanti.cpp` | real temp-world adapter TEST_CASEs | Engine-save/Rust-snapshot/journal crash, migration, recovery, retention, and generation-race proof. |

### 4. Physical data formats and canonicalization

All integers are little-endian. Strings/vectors have explicit bounded lengths; readers check overflow, truncation, allocation caps, offsets, versions, IDs, and counts before allocation. No serde/bincode. SHA-256 is 32 bytes. Every cap below includes headers, directories, padding, and trailers.

#### 4.1 Files and retention

- `<world>/factuanti_sim.dat`: current snapshot, hard cap **32 MiB**.
- `<world>/factuanti_sim.dat.bak`: at most one previous snapshot backup, hard cap **32 MiB**.
- `<world>/factuanti_journal.log`: append-only journal, hard cap **16 MiB**, including anchor, prepared/commit records, headers, and trailers.
- Each prepared record is independently hard-capped at **8 MiB**, and a prepared record plus its commit marker is hard-capped at **8 MiB total**, including both common headers, payloads, and trailers. The pair cap is not permission for a larger prepared record. Larger work is split before preparation.
- Steady-state Factuanti persistence is therefore at most **32 + 32 + 16 = 80 MiB**, excluding native engine saves. Temporary compaction files must be bounded and included in the implementation's space accounting; exceeding a cap stops mutation read-only rather than truncating state.
- A correctness-test single-file layout must enforce the equivalent bound of two 32 MiB snapshots plus two 8 MiB records. Single-file/full rewrite is correctness bring-up only, not production and not scale evidence.

#### 4.2 Common record header and trailer

Every snapshot/journal record uses this 128-byte header followed by payload and a 32-byte trailer:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | Magic: `FACTSIM\0` for snapshot or `FACTJNL\0` for journal |
| 8 | 4 | `format_version` (initially 1) |
| 12 | 4 | `record_type`: 1 snapshot, 2 journal anchor, 3 prepared, 4 committed |
| 16 | 8 | `header_bytes` = 128 |
| 24 | 8 | `payload_bytes` |
| 32 | 8 | `batch_id` (snapshot: committed-through batch; prepared/commit: same batch) |
| 40 | 8 | `generation` |
| 48 | 8 | `next_intent_id` |
| 56 | 8 | `base_snapshot_id` |
| 64 | 32 | `previous_record_sha256` (zero for first record in a file) |
| 96 | 32 | `payload_sha256` |
| 128 | payload | Canonical payload bytes |
| 128 + payload_bytes | 32 | `record_sha256 = SHA256(header || payload)` |

`previous_record_sha256` is the prior record's trailer hash, forming a tamper/evidence chain within each file. `payload_sha256` covers only payload bytes. Readers validate magic, version, type, header length, total length, payload hash, record hash, chain, monotonic batch IDs, and caps. A record is durable only after its complete header/payload/trailer is written and fsynced. An incomplete tail is invalid journal data. If it is an incomplete **prepared** record and no valid prepared record or native batch mutation exists, recovery may remove that proven unprepared tail after verifying the durable baseline. If a valid prepared record exists, an incomplete commit marker means “no valid committed record,” not automatic quarantine: run the §6.1 pre/post table, so all-post stores can receive a complete commit, all-pre/mixed stores roll forward, and any neither/unreadable store quarantines. If framing or chain damage prevents validation of the prepared record itself, use the backup/quarantine ladder; never mark a prepared record aborted or guess.

#### 4.3 Snapshot and journal-anchor payloads; section directory

`snapshot_id` is a monotonically increasing `u64` allocated by Rust. A snapshot's header `batch_id` is its committed-through batch ID, its header `base_snapshot_id` is the previous snapshot ID (zero for the first), and its payload repeats its own `snapshot_id`. Prepared records and Rust deltas use that ID as `base_snapshot_id`; the journal anchor binds the ID to the exact snapshot record hash.

Snapshot payload layout:

```text
snapshot_payload_version u32
section_count          u32
snapshot_id            u64
native_manifest_bytes  u64
rust_state_bytes       u64
native_manifest        canonical DurableHashManifest bytes
section_directory      section_count × 24-byte entries
section_data           canonical section payloads, sorted by section_id
```

The first record of a new/compacted journal is a type-2 anchor with `previous_record_sha256 = 0` and this payload:

```text
anchor_version             u32
reserved                   u32
snapshot_id                u64
snapshot_record_sha256     32 bytes
committed_through_batch_id u64
next_intent_id             u64
native_manifest_hash       32 bytes
```

The anchor repeats the snapshot header's committed-through batch and `next_intent_id`; any retained later records have greater batch IDs and chain from that anchor. Every prepared record's `base_snapshot_id`, Rust delta base, and anchor must agree. A later snapshot/compaction starts a new anchor chain; records from older chains are never applied to the newer snapshot. Compaction discards older-chain records only after the new snapshot is durable and coverage is proven. If a crash leaves a valid newer primary with an older anchor, recovery finishes compaction under §6.1 instead of replaying old deltas or automatically using the backup.

Each 24-byte directory entry is:

```text
section_id       u32
section_version  u32
offset           u64   // relative to section_data start
length           u64
```

Offsets are 8-byte aligned with zero padding, ordered, non-overlapping, and bounds-checked. `rust_state_bytes` includes directory, padding, and section data. Unknown newer versions of known sections are unsupported and follow the backup/quarantine ladder. Unknown section IDs may be skipped only when explicitly marked skippable by the format version; authoritative state is never silently skipped.

Initial section assignments (each non-reserved assignment has its own `section_version` and migrator; reserved IDs emit no payload):

| ID | Rust-owned contents |
|---:|---|
| 1 | Machine progress/state |
| 2 | Belts and physical sorter/merger/splitter buffers in transit; physical logistics configuration remains native |
| 3 | Power simulation |
| 4 | Fluid simulation, including types, volumes, and port state |
| 5 | F10 `ProgressionState`: completed milestone IDs and production/discovery/built counters; the unlock ceiling is derived |
| 6 | F17 production statistics; this is the sole statistics home |
| 7 | Durable completed/replay high-water `next_intent_id`, not the session allocation high-water; the value is also repeated in the header |
| 8 | Reserved: F10 unlock ceilings derive from section 5 and are never duplicated as a second unlock set |
| 9 | F12 authoritative Rust inserter/underground state other than section-2 physical buffers; native inventories/configuration and session high-water caches are excluded |
| 10 | F13 **per-player `ClipboardSlot` copy/settings slots**, one per player name; F13 owns its labeled 4 KiB cap and native module stacks are excluded |
| 11 | F14 authoritative valve/power/battery configuration; native metadata is a derived cache and weather samples are excluded |
| 12 | Reserved: F15 definitions are startup content, generated nodes/terrain/counters are native, and the approved design has no F15 save section |
| 13 | Reserved: F17 HUD/alerts/session views are session-only; production statistics belong only to section 6 |
| 14 | F18 reactor/multiblock controller, structure-revision, temperature, and pending-cycle state; native map nodes/inventories are excluded |
| 15 | F19 rocket assembly/countdown/launch state; native pad inventories are excluded |
| 16 | Reserved: F21 fluid/progress state uses sections 1/4, F20 generated map/liquids and all finite oil counters are native, and no duplicate oil/fluid section is created |
| 17 | Reserved: F22 terrain rules are stateless, map/player fields are native, and session request IDs/high-water caches are disposable; F22 still requires F08 map/player journal recovery |
| 18 | Reserved: F23 scanner cooldown/in-flight/HUD/waypoint state is session-only, cleared on restart/logout, and adds no F08 dependency |
| 19 | Reserved: F24 uses section 7 for `next_intent_id`; chest config/inventories are native, membership/demand rotation is derived, and queues/high-water caches are session-only |
| 20 | F25 weather override state and mandatory expiry only; no separate duration, automatic weather sample, or per-node factor |
| 21+ | Reserved for later versioned feature sections |

Sections are disjoint authorities. Derived unlock ceilings, connectivity/network IDs, mirror caches, and adapter high-water marks are rebuilt and never assigned a second section. A per-prepare F13 module snapshot may appear only as attempt-scoped delta data, never as standalone authoritative snapshot state. Do not persist native map nodes/inventories/metadata counters, player inventories, chest config, or physical logistics configuration as authoritative snapshot sections. Deposit state adds no section: all required native fields absent remains `Uninitialized`; complete valid initialized fields remain native-wins; partial/contradictory present fields are corrupt and follow quarantine, never silent completion or clamping. `DepositInitCandidate` is attempt-local and is never a snapshot section or Rust-delta authority. Native values appear only in temporary canonical journal pre/postimages for recovery, including field presence; those images are not a second counter authority. A new save starts with durable `next_intent_id = 0` and first ID 0. The durable value is the completed/replay high-water, never the allocation high-water, and never decreases. It is written in the snapshot and every committed batch: the exact prepared value in each nonempty intent batch and the current value in every other committed batch. In-flight messages and allocation/completed/adapter high-water caches are session-scoped, rebuild after restart, and old messages are never automatically replayed. An allocated but unprepared ID may be reused only as a fresh post-restart intent; once prepared exists, recovery commits exact IDs/results/next ID before allocation resumes. F12/F24 consume the single roadmap §6.4 contract; no private intent-ID save or side queue is created.

#### 4.4 Native canonical store images

A native store is the smallest independently saveable/reloadable engine unit touched by the batch. Canonical forms are versioned and field-scoped; hashes cover logical fields, never compressed file bytes.

**Map block:** key is block position (`x`, `y`, `z` as `i32`). Canonical payload contains:

```text
store_version       u32
node_count          u32
nodes               node_count entries in deterministic engine index order:
                      content_id u32, param1 u8, param2 u8, reserved u8
metadata_count      u32
metadata entries    sorted by raw key bytes:
                      key_len u32, key bytes, value_len u32, value bytes
inventory_list_count u32
inventory lists     sorted by list name:
                      name_len u32, name bytes, slot_count u32,
                      slots in ascending index:
                        slot_index u32, item_id u32, count u32,
                        item_metadata_len u32, canonical item_metadata bytes
```

Include every node content ID/`param1`/`param2`, all gameplay-relevant node metadata key-values, inventory list names/slot indices/item IDs/counts/item metadata. Exclude lighting banks, timestamps, compression, and unrelated entities. The Rust content schema defines which metadata keys are gameplay-relevant; unknown keys are not silently discarded from a store that the schema says to cover.

For schema-covered gameplay metadata, absence is represented by the lack of that key's sorted entry; a present key containing zero or an empty value is represented by an entry with its actual `value_len` and bytes. The versioned schema enumerates every required key, so canonical encoding/decoding distinguishes **absent** from **not scanned**; an uncovered or unreadable store is an error, never assumed absent. `NativeDepositSnapshot` derives its per-field presence bits by exact key lookup in this canonical entry set, then classifies all required fields absent as `Uninitialized`, all present and valid as initialized, and any partial/contradictory set as corrupt. Those bits are checked against the same preimage/postimage hash. This preserves the established sorted-entry record layout and creates no second counter, candidate, or save section.

**Player:** key is the adapter's stable engine player ID (length-prefixed canonical ID bytes). Canonical payload contains only touched inventory fields:

```text
store_version       u32
touched_list_count  u32
touched lists       sorted by list name:
                      name_len u32, name bytes, list_size u32,
                      touched_slot_count u32,
                      touched slots in ascending index:
                        slot_index u32, item_id u32, count u32,
                        item_metadata_len u32, canonical item_metadata bytes
```

Exclude position, breath, timestamps, and other volatile fields. Apply and recovery write only these canonical fields, never a whole stale player file. `list_size` detects layout changes; untouched slot contents are not hashed or overwritten.

**Item metadata canonicalization:** use a versioned sequence of sorted key/value fields with explicit lengths and fixed-width numeric values; no pointers, platform endianness, compression, or timestamp fields. Item IDs/counts use checked conversions to the format's `u32` fields; the registry remains `u16` where required and overflow is an error, never truncation.

**Hash domain separation:**

```text
map_hash     = SHA256("factuanti.native.map.v1\0" || canonical_map_bytes)
player_hash  = SHA256("factuanti.native.player.v1\0" || canonical_player_bytes)
manifest_hash = SHA256("factuanti.manifest.v1\0" || canonical_manifest_bytes)
```

#### 4.5 Durable-hash manifest

`DurableHashManifest` maps every native store referenced by a snapshot/batch to its canonical version and last verified durable hash. Canonical entries are sorted by `(store_class, store_key)` and contain:

```text
manifest_version u32
entry_count      u32
entries:
  store_class       u32   // 0 map block, 1 player
  store_version     u32
  key_len           u32
  reserved          u32
  key bytes
  last_durable_hash 32 bytes
  durable_save_id   u64   // engine save acknowledgement/sequence
```

The adapter maintains this as recovery metadata, not a second native authority. At baseline under locks, compare live canonical hash with `last_durable_hash`. Skip flush only on equality; otherwise durably save the store (including accepted unsaved edits), reload/verify canonical contents, update the entry, and capture the resulting preimage. A prepared record carries the verified baseline manifest plus each touched store's preimage/postimage hashes and bytes. A snapshot records the manifest and committed-through batch ID needed to validate a backup.

A backup is usable only when **every store in its recorded native baseline manifest matches the current durable native stores** and **no newer valid committed journal delta exists**. If any required store is unreadable/mismatched or a newer valid committed delta exists, the backup is invalid; quarantine rather than falling back and erasing newer Rust-only state.

#### 4.6 Prepared and committed payloads

Prepared payload:

```text
prepared_version       u32
operation_count        u32
store_count            u32
reserved               u32
rust_delta_bytes       u64
manifest_bytes         u64
operation_results_bytes u64
store_images_bytes     u64
rust_delta             canonical complete touched Rust poststate delta
manifest               canonical verified DurableHashManifest
operation_results      canonical operation IDs/kinds/expected outcomes
store_images           canonical entries below
```

Each operation-result entry is `{ operation_id u64, kind u32, status u32, reserved u32, payload_len u64, payload bytes }`, sorted by `operation_id`; statuses include the expected refusal/held outcomes and are not native success claims. For an intent batch, entries carry the exact issued IDs and expected refusals, and never-issued IDs are not retired. Actual commit must match the prepared IDs/results/`next_intent_id` or follow the post-prepare mismatch rule; recovery commits those exact prepared values before allocation resumes. Each store image entry contains `store_class`, `store_version`, `key_len`, reserved, key bytes, `preimage_len u64`, `postimage_len u64`, `preimage_sha256`, `postimage_sha256`, preimage bytes, and postimage bytes, with checked lengths and canonical ordering. Journal images are temporary recovery data, not a second authoritative inventory/deposit counter. For a first-use deposit operation, `operation_results` records only the approved/refused outcome. A refused attempt has no initialization postimage and persists no candidate; any expected F04 outcome remains separate. For an approved inspection, the native pre/postimages carry the complete field-presence transition and the postimage has all required fields present with `remaining = max` and no output/decrement; for an approved extraction, the prepared postimage set has them present with `remaining = max - yield` together with its output/player postimage, recovered as one indivisible batch. The attempt-local candidate and a standalone remaining counter are never added to `rust_delta`.

The Rust delta contains `delta_version`, `base_snapshot_id`, `base_batch_id`, `next_intent_id`, touched section count, and a complete poststate for every touched Rust section (or a versioned forward delta proven sufficient to reconstruct that complete poststate from the base snapshot). It includes expected refused/held outcomes such as `NoInput`, `OutputFull`, and `NoFluid`. Header, delta, and commit copies of `next_intent_id` must match.

Committed payload:

```text
commit_version          u32
reserved                u32
batch_id                u64
prepared_record_sha256  32 bytes
rust_delta_sha256       32 bytes
next_intent_id          u64
poststate_manifest_hash 32 bytes
```

The committed record references the exact prepared record and Rust delta by hash and repeats `batch_id`/`next_intent_id`. Its existence is valid only after all touched native postimages were durable and read back with the expected hash/actual result. `factory_batch_commit_locked` writes it before any in-memory close or stock-packet publication; no caller or recovery path appends a second record for that batch.

### 5. Ordered implementation steps

1. **Implement bounded Rust codecs and hashes.** Add bounded LE reader/writer pairs with typed errors and prevalidated counts. Add the reviewed Rust `sha2` dependency (for example the `0.10` series, pinned after review) and standard SHA-256 test vectors; C++ `hashing::sha256` is not called for save authority. Implement common records, snapshot directory, native store canonicalization, manifest, prepared/commit payloads, and domain-separated hashes exactly as above.
2. **Implement snapshot atomic replacement.** Serialize a consistent Rust-owned snapshot and native baseline manifest. Write a temporary file in the same directory, flush/fsync it, preserve the previous **validated** primary as the single `.bak`, atomically rename the temporary file over the primary, then fsync the parent directory through a small Rust platform-fs helper. Never write the target directly and never rotate a corrupt primary over a valid backup. Return actual I/O results; a failed save leaves the previous good primary/backup intact, returns an explicit error, and stops the affected batch/read-only recovery path rather than clearing state or silently retrying. Measure snapshot size against 32 MiB before replacement.
3. **Implement hint collection and durable baseline verification.** Collect hints outside `EnvAutoLock`/Rust lock and close the group window at the configured maximum 50 ms without holding locks. Drain/split the batch, then acquire `EnvAutoLock` followed by Rust lock. For every touched store compare live canonical hash to the manifest's last-durable hash; skip flush only on equality, otherwise durably save/reload/verify and capture the resulting preimage. A crash before a valid prepared record needs no batch recovery; ordinary engine save semantics apply, subject to invalid-tail handling in §4.2.
4. **Dry-run and durably prepare.** Against the same locked snapshot and evolving poststate, revalidate every operation and compute complete actual native/Rust poststate, including expected refused/held outcomes and `next_intent_id`. For an approved first-use deposit inspection/extraction, derive `DepositInitCandidate` only inside this locked dry-run; inspection prepares complete initial fields with `remaining = max` and no decrement, while extraction prepares complete initial fields and `remaining = max - yield` together with output/player postimages. Full output/player inventory or any other refusal initializes nothing and persists no candidate; expected F04 refusal/held-progress outcomes retain their established journal/progress treatment. Serialize the prepared record and verify both the prepared record and prepared+anticipated commit are each <=8 MiB, plus journal retention rules. Atomically append and fsync the prepared record before any native apply. A validation failure or mismatch before this write rejects the whole batch with no mutation and leaves the previous committed state untouched. Startup recovery and the single lock scope ensure at most one unresolved prepared record.
5. **Apply and save native stores per database.** Apply exactly the validated field-scoped postimages under the same lock. Use one grouped durable transaction for all touched map blocks and a separate grouped durable transaction for touched player stores; use a fixed documented order and record each acknowledgement. Do not assume cross-database atomicity. Read back/verify every canonical postimage hash. Any CAS/apply mismatch or uncertain durability after `prepared`, including one detected before the first native write, stops all mutation, leaves the record prepared, and enters read-only mode; recovery uses §6.1, with no partial compensation, preimage-restoration shortcut, or aborted branch.
6. **Commit/close through the single helper, then publish before unlock.** Only after every touched native postimage is durable and read back with the expected hash/actual result, call `factory_batch_commit_locked` as the sole commit/close helper. The Rust helper first appends/fsyncs the committed record itself with the same `batch_id`, prepared/Rust-delta hashes, and repeated `next_intent_id`; no caller appends a second record. Only after durable success does it apply the prepared Rust poststate, synchronize derived mirrors from verified native readback, close generation once when required, and return actual results for stock-packet publication. The caller performs no second mirror/generation close and releases locks only after publication. An intent batch commits its exact prepared IDs/results/completed `next_intent_id` before allocation resumes; every other committed batch repeats the current value. If the append fails or is uncertain, do not mutate in-memory state or publish; leave `prepared` and enter read-only recovery. A post-commit close failure enters read-only mode and recovers from the committed record rather than blindly appending again. A valid committed record proves the native postimages were durable and verified before commit; later valid native play may be newer and must not be rolled back.
7. **Checkpoint and compact synchronously between batches.** The 50 ms group window and 60 s checkpoint deadline are independent. Measure the deadline from the last durable completed checkpoint, initially world recovery/creation completion. Milestone, admin, and shutdown events close the current group window immediately but neither reset that deadline nor substitute for a checkpoint. When **total journal bytes reach 8 MiB** or the deadline expires, stop new prepares; finish or recover any already prepared batch first, and checkpoint only with no unresolved prepared record. Run compaction synchronously between one commit and the next prepare, which waits for it. Write a new snapshot containing the latest committed Rust state, native baseline manifest, committed-through batch ID, `snapshot_id`, and `next_intent_id`, and make it durable using step 2. Then write a compacted-journal temporary whose first record is a new anchor bound to the exact new snapshot record hash and repeating its committed-through batch/`next_intent_id`/manifest hash, followed only by proven later valid records. Fsync the temporary, atomically rename it over the journal, and fsync the parent directory. Until that journal replacement is durable, recovery uses the §6.1 anchor-mismatch row to finish compaction; covered old deltas are never replayed. Reset the 60 s deadline only after the journal replacement is durable, and never discard an unresolved prepared record before commit or quarantine.
8. **Start read-only and recover exactly.** At startup, load durable native stores plus the newest valid Rust snapshot/journal and run `factory_batch_recover_locked` before new mutations. Apply the decision table in §6. Rebuild derived unlock ceilings, connectivity/network IDs, mirrors, and session high-water marks after recovery. Only a proven legitimate new world with no primary snapshot, no journal, and no backup starts fresh Rust-owned state; it reconciles newly generated native nodes without initializing absent deposit metadata. Existing/unmarked worlds without Rust snapshot/journal files take explicit tested legacy migration or read-only quarantine, never an empty fresh simulation; migration, restart, mirror, and block-load rebuilds preserve `Uninitialized` and never derive or persist a candidate. Any Rust-only work not covered by a valid journal is explicitly reported as unrecovered rather than silently reconstructed.
9. **Enforce read-only recovery and caps.** Every Rust mutator checks recovery mode and returns an explicit refusal; ticks produce no mutations. The C++ adapter only forwards actual status and emits bounded stock chat/formspecs. Engine map/player/native data remains intact for inspection/repair. Exceeding snapshot/journal/pair caps stops mutation read-only rather than truncating state. Only an operator supplying a valid supported snapshot/journal and restarting clears read-only recovery.
10. **Reconcile native and Rust classes without a second authority.** For loaded positions use canonical native snapshots/CAS and keep unloaded positions pending for block-load reconciliation. Native map/player/machine/chest inventories and initialized finite ore/oil counters win their native classes in ordinary recovery; all-required-fields-absent deposits remain `Uninitialized`, and partial/contradictory present metadata is corrupt/quarantined rather than treated as zero or completed. Restore, migration, mirror, and block-load reconciliation never derive or persist `DepositInitCandidate` or initialize absent fields; only an approved locked first-use batch can do that. Rust wins only Rust-owned progress/simulation/progression classes. Accepted player edits must have passed F02's veto. Rebuild derived connectivity and caches; never load network IDs or adapter high-water marks as authority. Each actual mutation has one Rust generation owner and purges older undrained entries before new ticks/results resume.
11. **Version migrations and delete the old writer.** `format_version` and each non-reserved `section_version` have typed `migrate_vN_to_vN+1` chains; prove the mechanism with a synthetic v1→v2 test vector before it is needed. Unknown newer versions follow the backup/quarantine ladder. If an older experimental Rust snapshot/journal contains duplicate native counters/inventories, import only verified Rust-owned classes, reconcile against native stores, preserve all-required-fields-absent as `Uninitialized` and complete valid initialized native metadata as native-wins, quarantine partial/contradictory fields, and remove the duplicate authority through an explicit saved-layout migrator. Migration never initializes absent deposits or clamps counts. Remove any former C++ snapshot/journal writer/header/checksum/recovery rules and obsolete serialize FFIs/POD/assertions, migrating call sites/tests to the canonical boundary in the same change.
12. **Measure production I/O, not just correctness.** Implement and measure durable-hash baseline skip, grouped engine save transactions, and append-only checksummed journal with periodic atomic snapshot compaction. Wave 0/1 measurements set final operation/window configuration; Wave 5 scale acceptance uses the targets in §7. If a budget or cap is missed, scale exit fails rather than weakening recovery.

### 6. Recovery decision table and tests

#### 6.1 Normative recovery decisions

Start read-only. Once a valid `prepared` record exists, recovery either completes that exact batch or quarantines the world; there is no `aborted` branch.

| Condition | Required action |
|---|---|
| No unresolved prepared record | Load latest valid committed snapshot, apply committed journal deltas, and load current native stores. Native stores win their data classes; initialized finite counters are native-wins, all-required-fields-absent deposits remain `Uninitialized`, and partial/contradictory present deposit fields quarantine rather than being completed or clamped. The Rust snapshot/journal wins Rust-only classes; rebuild derived state without deriving candidates or creating metadata. Current native contents may differ from old journal postimages after later valid play—never roll native state back to a historical committed postimage. |
| Prepared, no valid committed record for same `batch_id`; **every** touched durable store matches preimage | No batch write survived. Write every postimage, durably save all touched stores using grouped per-database transactions, verify every postimage hash/actual result, then call `factory_batch_commit_locked` for the sole durable commit/close. |
| Prepared, no valid committed record; **every** touched durable store matches postimage | Native apply is already durable. Verify hashes/readback, then call `factory_batch_commit_locked`; it persists only the committed journal record before in-memory close/publication and performs no second native apply. |
| Prepared, no valid committed record; **mixed** preimage/postimage stores | Roll forward only preimage-matching stores; leave postimage-matching stores unchanged; durably save the rolled-forward stores, verify every touched store against postimage hash/readback, then call `factory_batch_commit_locked` for the sole durable commit/close. |
| Any touched store matches neither preimage nor postimage or cannot be read | Quarantine the whole world read-only. Never overwrite, clamp, or guess which work was lost. |
| Valid committed record exists | Its existence proves all native postimages were durable and verified before commit. Use current native state (native-wins) and Rust state reconstructed from latest valid snapshot plus committed deltas; do not repair native stores from the old postimage. |
| Valid committed record exists but close/publication failed | Enter read-only mode. Reconstruct the prepared Rust delta and in-memory state from the committed record, verify current native readback, rebuild mirrors and close generation once during recovery, then publish actual results when recovery completes. Never append another committed record for the same batch. |
| Newest snapshot/journal invalid | An older snapshot backup may be used only when its recorded native baseline still matches durable native stores **and no newer valid committed journal delta exists**. Otherwise quarantine; falling back could erase newer Rust-only state. |
| Valid newer primary snapshot with an older/mismatched journal anchor after checkpoint crash | Start read-only. Validate the primary and old chain, prove there is no unresolved prepared record, and prove the primary's committed-through batch/`next_intent_id` covers every old committed Rust delta through that point. Atomically install the new anchor bound to the primary and retain only proven later records; never reapply covered deltas. Native stores then follow ordinary native-wins/CAS reconciliation. If coverage cannot be proven, use the backup rule above; any newer valid committed delta makes that backup invalid, so quarantine rather than guess. |
| Primary snapshot/journal corrupt or newer unsupported | Try primary, then a backup satisfying both baseline-match and no-newer-valid-committed-delta conditions. If neither is valid, or a prepared store matches neither image, quarantine read-only. Never start fresh, empty progression, or clamp counts over corrupt/newer saves. |
| No primary snapshot, no journal, no backup, and proven legitimate new world | Initialize fresh Rust-owned state and reconcile newly generated native nodes without creating or initializing deposit metadata; absent fields remain `Uninitialized` until approved first inspection/extraction. This is the only fresh-start case. |
| No files but existing/unmarked/uncertain world origin | Use explicit tested legacy migration from native stores if supported, preserving all-required-fields-absent as `Uninitialized` and never deriving a candidate; otherwise quarantine read-only. Never treat missing files as permission to erase old progression or start fresh. |

Deposit-specific application of the table: presence bits and complete required-field sets are part of the canonical preimage/postimage hashes. For first inspection, all-pre means the deposit is still `Uninitialized` and roll-forward writes the exact initialized/no-decrement postimage; all-post means that postimage is already durable and recovery only commits. For first extraction, initialization and decrement/output are one prepared postimage set: all-pre rolls forward the complete set, all-post only commits, mixed rolls forward only preimage-matching stores and verifies the complete set before commit, and neither/unreadable quarantines. Recovery never derives a candidate, initializes absent fields outside the exact prepared postimage, exposes a committed partial initialization, or resets an initialized counter. A legitimate new world starts with absent native deposits still `Uninitialized`; corruption/newer versions use only a qualifying backup or read-only quarantine, never fresh state or clamping.

After roll-forward, verify every touched store against its postimage hash/readback. `factory_batch_recover_locked` invokes `factory_batch_commit_locked` for the single durable commit/close with the same `batch_id`, Rust poststate/delta hash, and `next_intent_id`; there is no recovery-specific second append, mirror, or generation path. Repeating recovery after an uncertain commit first looks for a valid committed record and recovers close from it instead of appending again. Roll-forward itself is idempotent because each store is accepted only as an exact preimage or postimage. At most one unresolved prepared record exists; startup recovery finishes before new mutations.

#### 6.2 Rust tests

1. Round-trip every assigned §4.3 section with representative fields: mid-cycle machines, raw-grade belt items, physical sorter/merger/splitter in-transit buffers, synthetic F12 inserter/underground state, battery charge, fluid/port state, F10 progression, F17 statistics, a synthetic section-10 per-player copy/settings slot, F14 configuration, weather override/expiry, reactor/rocket state, and `next_intent_id`. Include an unknown explicitly skippable section. Prove native ore counters/inventories/module stacks/mapgen/terrain/chest config/physical logistics configuration, derived unlock ceilings/network IDs, and F17/F23/F24 HUD/session queues/high-water marks are not duplicated as Rust authorities; reserved sections contain no payload.
2. Validate common header/trailer, payload hashes, chain hashes, section offsets/alignment, manifest ordering, and domain-separated native hashes against fixed test vectors. Reject truncation, bad magic/checksum/version, overflowing offsets/lengths, excess payload, absurd counts, unknown IDs, and over-limit counts with typed errors and no panic/clamping.
3. Execute every row of §6.1: valid committed with and without failed close/publication; all pre; all post; mixed map/player stores; any neither; unreadable store; corrupt/newer primary with valid qualifying backup; backup with mismatched baseline; backup with newer valid committed delta; checkpoint anchor mismatch with provable and unprovable coverage; neither valid; proven new world; existing/unmarked no-file world. Prove no corruption case starts fresh, empties progression, or reapplies a covered delta.
4. Prove recovery idempotence by repeating recovery after uncertain commit and after each roll-forward step. Verify exact postimage hashes, same `batch_id`/Rust delta/`next_intent_id`, and no duplicate items/milestones/deposit units. After a durable commit followed by mirror/generation/publication failure, prove recovery uses the committed record, performs one close, and appends no second record.
5. Test durable baseline skip when live hash equals recorded durable hash and flush/verify when it differs, including accepted unsaved native edits. Test grouped map versus player saves and crash between the two databases.
6. Test retention arithmetic at 8 MiB total journal bytes and 60 seconds, prepared record and prepared+commit at their independent 8 MiB caps, journal at 16 MiB, snapshot/backup at 32 MiB, and total 80 MiB. Verify the deadline starts at recovery/creation and resets only after durable journal replacement, milestone/admin/shutdown do not reset it, checkpoint occurs between batches before next prepare, and truncation occurs only after snapshot durability; cap excess enters read-only without truncating state.
7. Legacy migration imports native metadata/counters once where required, prevents duplicate migration, preserves progress, preserves all-required-fields-absent as `Uninitialized` and complete valid initialized fields as native-wins, quarantines partial/contradictory fields, and never initializes during migration/rebuild or clamps invalid counts. Read-only mutator refusal and deliberate panic/poison containment pass.
8. Atomicity fault injection at temporary write, fsync, backup rotation, rename, directory fsync, journal append, compaction, and truncation: readers see either the previous complete record/snapshot or the new complete one, never a partial authoritative state. Specifically crash before/after the new primary rename, before/after the compacted-journal rename, and before/after parent-directory fsync; prove the anchor-mismatch row finishes proven compaction exactly once, retains proven later records, and quarantines unprovable coverage without double apply.
9. Crash during prepared append with no native mutation permits only the proven unprepared-tail cleanup; crash during commit append with a valid prepared record follows all-pre/all-post/mixed recovery, including committing an all-post batch with a fresh complete marker. A failed/uncertain commit append causes no in-memory mutation or publication; a post-commit close/publication failure recovers from the committed record without a second append or close. Corrupt framing that hides the prepared record follows the backup/quarantine ladder.
10. Intent persistence proves new-save `next_intent_id = 0`/first ID 0; allocation versus completed/replay boundaries and status 4/6; issued-range eligibility; retirement of expected refusals but never never-issued IDs; highest-`h` advancement and older-undrained duplicate handling; exact prepared value in nonempty intent batches versus current value in other committed batches; restart message discard and unprepared-ID fresh-reuse limits; and recovery of exact prepared IDs/results/next ID before allocation resumes.
11. **Deposit presence and first-use recovery:** canonicalize map blocks with all required fields absent, present zero/empty values, complete valid initialized fields, and every partial/contradictory combination. Prove absent is distinct from zero, `NativeDepositSnapshot` presence bits derive from the sorted entries, invalid sets quarantine, and neither a candidate nor a second counter appears in the Rust snapshot/journal delta. Execute first inspection and first drill/manual extraction at all-pre/all-post/mixed/neither crash points: all-pre writes the exact complete postimage, all-post only commits, mixed rolls forward only preimage stores, and neither quarantines, with no partial initialization or duplicate decrement/output/discovery. Repeat with two miners on absent metadata and first-inspection-versus-first-extraction in both orders; exactly one initialization transition succeeds and full output/player refusal initializes nothing. Read-only scanner/mirror/block-load restart creates no metadata or authoritative amount. A proven new world with no files starts with absent deposits still `Uninitialized`; corrupt/newer saves use a qualifying backup or read-only quarantine, never fresh state or clamping.

#### 6.3 C++ adapter integration tests

Use a real temporary world and engine map/player saves plus the Rust snapshot/journal. Kill/restart at each documented crash point: after baseline flush, after prepare, during each native save (map database and player database separately), before commit append, during/uncertain commit append, after commit append, during mirror/generation close and stock publication, before/after the checkpoint primary rename, before/after the compacted-journal rename and parent-directory fsync, during truncation, and during recovery itself. Cover machine-to-machine transfers, player extraction, deposit decrement/output, milestone delivery, and restart. Verify actual durable acknowledgements and canonical readback hashes, not mocked success; repeat checkpoint and post-commit close recovery to prove covered deltas are not applied twice and no second commit record or mirror/generation close occurs.

Deposit-specific real-adapter cases start with all required metadata absent: read-only scanner/mirror/block-load restart leaves native and Rust snapshot/journal hashes unchanged and reports no authoritative amount; two miners and first inspection versus first drill/manual extraction race through `factory_batch_prepare_locked`/`factory_batch_commit_locked` under `EnvAutoLock` → `SimWriteTransaction`, proving exactly one initialization transition; full output/player refusal leaves absence and the node/inventory unchanged. Crash after prepare and during map/player saves for first extraction proves initialization plus decrement/output recover as one postimage set with no duplicate item, counter, or discovery. A proven new world remains `Uninitialized` until approved first use, while corrupt/newer fixtures quarantine or use a qualifying backup.

Verify world-origin evidence for previously nonexistent worlds, including main-menu and dedicated-server creation. Existing/unmarked worlds enter migration or read-only quarantine rather than fresh start. Corrupt/newer restart produces quarantine/read-only actual results; map/player/native data remains intact, mutations are refused, and bounded stock notices are sent.

Reconcile a removed node, an accepted native player edit, a stale derived cache, and an engine-internal liquid/map mutation through the canonical boundary: native classes follow §0.2, Rust-only classes follow the committed delta, one Rust generation owner applies, and an older in-flight result cannot publish.

#### 6.4 Retention arithmetic and I/O measurements

Let `J` be total journal bytes before an append and `P + C <= 8 MiB` be the prepared+commit pair including all headers/trailers. If `J >= 8 MiB`, compact before the append. If `J < 8 MiB`, then `J + P + C < 16 MiB`; thus a below-threshold journal can grow by at most one pair to the 16 MiB cap. A threshold-reaching journal is compacted before any further append. Only after the new snapshot is durable may the journal be truncated through that snapshot ID. A prepared record is never discarded before commit or quarantine.

| Measurement | Target | Required method |
|---|---|---|
| Ordinary durable batch commit rate | <=20 commits/s at 20 TPS continuous production (50 ms grouping) | Count actual committed/fsynced batches over representative active machine mixes; report active fraction and operation rate. |
| Ordinary durable-batch latency | p95 <10 ms | Measure baseline verification through durable commit acknowledgement; report lock wait and I/O separately as diagnostics. |
| Checkpoint/compaction latency | p95 <50 ms, reported separately | Measure snapshot write/fsync/rename plus journal compaction/truncation; do not hide it in ordinary percentile. |
| Persistence-induced server tick | no tick >50 ms | Measure maximum and distribution including checkpoint/compaction; missing target fails scale acceptance. |
| Group window | maximum 50 ms under continuous load; 256 ops is test cap only | Record actual window, operation count, and journal bytes; production tuning stays within 8 MiB pair and time caps. |
| Theoretical scale reference | 50,000 machines at 20-tick cycles => at most 50,000 native cycles/s if every machine is active | Measure actual active fraction and native operation rate; never assume all machines active. |
| Snapshot scale cap | 32 MiB at 50K machines, 20K belts, 5K power nodes, 2K fluid nodes | Measure serialized snapshot and manifest at target scale; missing cap fails scale acceptance. |
| Baseline/save efficiency | durable-hash skip, one grouped save per touched database per batch | Report flush skip ratio, map/player save counts, fsync count, journal bytes, and checkpoint bytes/latency. |

The initial 256-op/full-rewrite/per-store-fsync implementation is correctness bring-up only and is not scale evidence. Wave 0/1 measure representative scale early; Wave 5 performs reproducible scale and 72-hour soak acceptance. Missing an I/O budget or cap fails the scale exit criterion rather than weakening recovery.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** orphan temporary files, crash after rename, invalid backup, main-menu new world, unloaded chunks during migration, failed migration, copied/newer snapshot/journal, absent versus present-zero/partial deposit metadata, first-use initialization/extraction crash, incomplete journal tail, cross-database crash, compaction crash, and recovery crash all have explicit safe outcomes.
- **Security:** snapshot/journal are server-local; SHA-256 detects accidental corruption, not malicious local actors. Every read/allocation is bounded and quarantine preserves evidence for repair. Native canonicalization excludes volatile/unrelated fields so hashes are stable and scoped.
- **Persistence limits:** current+backup each <=32 MiB, journal <=16 MiB, prepared record <=8 MiB and prepared+commit <=8 MiB independently, total <=80 MiB excluding native saves. Checkpoint at 8 MiB total journal bytes or 60 s between batches; truncate only after snapshot durable; cap excess stops mutation read-only.
- **Bandwidth:** no network field changes for Rust snapshot/journal I/O. Recovery notices and reconcile updates use bounded stock chat/formspec/map/inventory packets.

### 8. Dependencies

F08 needs F03 and starts its design with F01/F07 state shapes. F04 owns the batch/write/generation boundary and calls F08 for durable prepare/commit/recovery. F07 supplies `NativeDepositSnapshot` presence semantics; F16 first inspection and F21 first extraction use the same locked F08 batch, while F23 scanners and mirror/block-load rebuilds remain read-only and add no section/delta. Recovery preserves absence, keeps initialized native counters native-wins, and quarantines corrupt partial metadata; candidates never persist. Only authoritative Rust-owned classes add assigned sections/migrations; native-only or session-only state gets no new section, but this does not remove explicit roadmap transaction dependencies such as F22 → F08. F10 uses section 5 and derives unlocks; F12 persists section-2 physical in-transit buffers while physical logistics configuration remains native; F13 consumes section 10 per-player copy/settings slots while module stacks remain native; F17 stores production statistics only in section 6 and keeps HUD/session views transient; F25 consumes section 20 override/expiry and engine-persisted `game_time`. F15/F20 generated terrain, F22 terrain/inventory mirrors, F23 scanner session state, and F24 chest config/membership/queues receive no duplicate sections; F22 nevertheless uses F08 map/player journal recovery, and F24 uses the shared `next_intent_id`/journal contract. F11 wave-1 `FluidRequirement`, F21 wave-2 fluid API, wave-3 fluid recipes, and F24-after-F12 remain interface/wave constraints, and any authoritative Rust state they add uses this format rather than private save files. F09 proves real restart, migration, corruption, crash, retention, and I/O paths.

### 9. Done criteria

- [ ] Rust alone serializes, checksums, writes, rotates, appends, compacts, restores, migrates, and quarantines the snapshot/journal; engine map/player/native saves remain, and any old C++ writer/FFI paths are deleted.
- [ ] Physical common record, snapshot directory, native canonical store, durable-hash manifest, prepared/commit payloads, domain-separated hashes, and bounded LE readers match §§4.1–4.6 with fixed test vectors.
- [ ] Baseline flush is skipped only on live/recorded durable hash equality; otherwise save/reload/verify occurs. Apply/save is field-scoped and grouped per database; committed follows only after every native postimage is durable.
- [ ] `factory_batch_commit_locked` is the only commit append/close path after durable/readback verification; it returns actual results for publication before unlock, callers and recovery never append a second record or close mirrors/generation twice, and post-commit close failure recovers from the committed record.
- [ ] Every §6.1 recovery row is tested, including all-pre/all-post/mixed/neither/unreadable, valid committed with and without failed close/publication, qualifying/non-qualifying backup, corrupt/newer input, repeated recovery, a post-prepared CAS mismatch before the first native write, and checkpoint anchor mismatch with provable/unprovable coverage. There is no aborted, preimage-restoration, or rollback branch after prepared and at most one unresolved prepared exists.
- [ ] Valid committed never rolls newer native state back. Backup requires matching recorded native baseline and no newer valid committed delta; otherwise quarantine read-only—never fresh, empty, or clamped.
- [ ] Only a proven legitimate new world with no primary snapshot, no journal, and no backup starts fresh Rust-owned state, and it leaves absent native deposits `Uninitialized` until approved first inspection/extraction. Existing/unmarked worlds without Rust snapshot/journal files take tested legacy migration or read-only quarantine; corruption/newer versions use a qualifying backup or quarantine, never fresh, empty, or clamped state.
- [ ] Canonical native pre/postimages distinguish absent keys from present zero/empty values and partial/corrupt field sets; `NativeDepositSnapshot` presence bits are derived and hash-checked without changing the sorted-entry layout or adding a counter/section. First inspection/extraction all-pre/all-post/mixed/neither tests prove atomic initialization (and extraction decrement/output), exactly one initialization under races, no candidate persistence, and no recovery-derived initialization.
- [ ] Native inventories and initialized finite counters remain native-wins; all-required-fields-absent deposits remain `Uninitialized`, partial/contradictory fields quarantine, and the Rust snapshot/journal contains only the disjoint Rust-owned sections assigned in §4.3 plus `next_intent_id`, with no derived authority, second ore/oil counter, or `DepositInitCandidate`.
- [ ] The section directory preserves its exclusions: F10 unlocks are derived, F13 persists per-player slots but not native modules, F17 persists statistics but not HUD/session views, F25 persists only override/expiry, and the reserved F15/F20/F22/F23/F24 rows contain no duplicate native, derived, or session-only state.
- [ ] Section 2 round-trips physical sorter/merger/splitter in-transit buffers while their configuration remains native; section 7 and the journal implement roadmap §6.4 completed/replay `next_intent_id` semantics exactly, including restart reuse limits and recovery before allocation resumes.
- [ ] Retention arithmetic and caps are enforced: 32 MiB current +32 MiB backup +16 MiB journal =80 MiB, prepared record <=8 MiB and prepared+commit <=8 MiB independently, checkpoint at 8 MiB total journal bytes or 60 s between batches, truncation only after snapshot durable, cap excess read-only.
- [ ] Crash tests after baseline/prepare/each database save/before-after commit/checkpoint-truncation/during recovery pass for transfers, extraction, first-use deposit inspection and initialization-plus-decrement/output, initialized deposit decrement/output, milestone delivery, restart, and read-only mirror/block-load rebuild without duplication, partial initialization, silent reconstruction, or metadata creation on absent deposits.
- [ ] Measured production I/O meets <=20 ordinary commits/s, ordinary p95 <10 ms, checkpoint p95 <50 ms separately, and no persistence tick >50 ms; scale snapshot cap and 72-hour soak are separately reported, with no unexecuted target marked verified.

---

## F09 — Real stock-client end-to-end test harness

> **Status (2026-12-24, WP3 skeleton):** `src/test/test_factuanti_e2e.cpp`
> landed — the F01–F08 scenario matrix with honest per-row status; executed Tier-1 rows: F08
> fresh start / batch FFI round trip / restart-load / legacy quarantine, F02 v1 stamp + veto
> decision. Remaining: the unexecuted Tier-1 rows (real packet handlers, fault injection at
> every save point, CAS mismatch, retention churn, two-miner duplication), Tier 2
> (`factuanti_e2e_driver` + `util/test_factuanti_e2e.sh` + stock client) and Tier 3
> (`SURVIVAL.md`).


### 1. Objective and non-goals

**Objective:** prove the Rust-first implementation through (Tier 1) real server packet handlers and native adapters in process, (Tier 2) the real protocol stack with a separate test-only driver **and** an unmodified stock client connected simultaneously, and (Tier 3) human input-driven acceptance with the stock client. Include replacement/deletion, real bridge, journal crash/recovery, world-migration, retention, and I/O evidence—not just direct Rust calls.

**Non-goals:** modifying the client/protocol; game Lua mods or Tier-2b client modding; a production runtime scenario hook; replacing Rust/C++ unit suites; claiming that protocol coexistence proves human input-driven play; counting present-to-verify WIP or the verified 193/193 direct Rust tests as real bridge/stock-client acceptance.

### 2. Current evidence versus target

**Current evidence:**

- This audit ran the Rust suite (**193/193 tests passed**) and the current C++ `[factuanti]` suite (**36 test cases (3 unexecuted); last recorded run 30 cases/368 assertions passed**). Existing Rust tests call simulation methods directly and C++ tests exercise bridge/FFI paths; neither alone drives all real packet handlers or a stock client. No stock-client scenario was run.
- `util/test_multiplayer.sh` already demonstrates real server/headless-client launch, sentinel files, and log checks. Its Lua helper mod is unavailable because Lua remains idle; only the launch/sentinel pattern is reused.
- The project produces separate `factuanti` client and `factuantiserver` binaries. No stock-client scenario harness currently exists.
- Real handlers under test include interact, inventory action, inventory fields, and node metadata fields. New tests must assert typed adapter calls, pre-apply veto ordering, canonical snapshots/CAS, actual native/durable results, journal records, and outgoing stock packets.
- Dirty WIP stack/output, boiler, and PNG work remains present-to-verify for the real path. Representative ID-space `FactoryBridge` mapping checks now pass in the C++ suite; this does not prove the drill/formspec/cycle-commit server path, stock-client behavior, or commit-time native revalidation. Direct WIP tests alone prove none of those integration paths.

**Target:** three honestly scoped tiers with real handler/adapter/protocol/stock-client evidence and explicit unexecuted labels until runs are recorded.

### 3. Exact files and symbols to inspect or change

| File | Symbol | Required action |
|---|---|---|
| `src/test/test_factuanti_e2e.cpp` (new) | Tier-1 scenario TEST_CASEs | Real handlers, typed Rust/adapters, canonical native results, journal records, and stock packets in process. |
| `src/test/CMakeLists.txt` | test sources | Register Tier 1 with `ctest`; add compile-gated driver target separately. |
| `src/test/e2e_driver.cpp` (new) + CMake `FACTUANTI_E2E` | `factuanti_e2e_driver` | Separate compile-gated test binary with CLI scenario selection; never linked into production. |
| `util/test_factuanti_e2e.sh` (new) | Tier-2 launcher | Server + unmodified headless stock client + driver, sentinels/logs, isolated temp worlds. |
| `util/test_multiplayer.sh` | launch/sentinel pattern | Reference only; do not reintroduce its Lua helper mod. |
| `.github/workflows/linux.yml` | CI job | Run Tiers 1–2, crash/recovery scenarios, replacement/deletion audits, and production symbol checks. |
| `games/factuanti/SURVIVAL.md` (F06) | Tier-3 checklist | Human input-driven acceptance and migration/recovery checks. |
| `factory_rust/src/sim/tests.rs` | direct Rust suite | Retain the verified 193/193 baseline and add rule/codec tests; do not present it as stock-client proof. |

### 4. Data and ABI changes

None to shipped ABI or protocol. `factuanti_e2e_driver` is a separate executable built only with `FACTUANTI_E2E=ON`; it is never linked into production client/server targets. No production config key, flag, or runtime hook can activate scenario behavior. Test-only packet capture does not alter packet layouts. Test fixtures may create temporary worlds, corrupt copies of snapshot/journal files, and fault-injection controls only inside test builds.

### 5. Ordered implementation steps — three tiers, honestly scoped

**Tier 1 — real handlers and adapters in process (automated, `ctest`).**

1. Create `test_factuanti_e2e.cpp`: start a real server on a temporary world (flat mapgen for deterministic tests), create a test player session, construct the exact stock-client packets, and invoke the real handlers. Capture outgoing stock packets and assert the canonical locked batch sequence, pre-apply veto ordering, canonical native CAS results, durable save acknowledgements, journal records, and actual native readback; direct Rust calls alone do not pass a scenario.
2. Implement this scenario matrix:

| Scenario | Required proof |
|---|---|
| F01 placement | Security, engine placement rules, actual node/param2 readback, one-item CAS after bool+event success, prediction fixup, Rust exact-name enumeration, map/player journal recovery, and old C++ classification removal |
| F02 formspecs/commands/inventory | Distance/privilege/protection rejection, fixed v1/`box[]`, read-only session owner/kind/nonce, §0.5 command ownership, scanner main-inventory rule, weather bounds/expiry through F25, and typed Rust veto beside `check_inv_access` **before** `a->apply` with unvetted-path rejection |
| F03 registry | Additive ID space versus entry count, every-entry name/limit round-trip through real registration, sorted dropdown, high-ID real bridge/packets, and no duplicate engine registration |
| F04 transactions | Existing WIP `stack_limit`/count-aware tests through real bridge and stock path, commit-time native revalidation, one adapter transaction per drained batch, complete repeated outputs, hints outside locks, baseline hash skip/flush, prepared/apply/commit, grouped per-DB saves, stale result+delta discard, undrained purge, generic chest metadata, actual-move backpressure, physical-buffer persistence with native configuration, completed/replay `next_intent_id` recovery, single commit append/close with publication before unlock, and post-commit close recovery without a second append/close |
| F05 boiler/generator | Present-to-verify boiler content through real map event, chunk-safe duplicate no-op/double-tick prevention, Rust fuel rules, zero unfueled EU, and fuel/native edit revalidation |
| F06 crafting | Real craft registration/preview/action, pre-apply veto, actual consumed/produced stacks, in-flight generation race, full acquisition path, player-save journal recovery, and gangue decode/render checks |
| F07 deposits | Initialized native metadata as sole counter; absent required fields explicitly `Uninitialized`, with read-only scanners/mirror rebuilds creating nothing and reporting no authoritative amount; canonical locked batch codecs; full-inventory refusal before mutation/initialization; two miners on absent metadata and first-inspection/extraction races with exactly one initialization; atomic first-use initialization plus decrement; clear-all initialized-zero exhaustion; base/stage `OreIdentity`; full native mirror sync; and map/player crash recovery |
| F08 persistence | Physical record/codec vectors, canonical native hashes/manifest including metadata presence/absence, baseline skip/flush, append-only prepared/commit journal, per-DB grouped saves, every recovery-table row including first-use deposit initialization/decrement, backup baseline/no-newer-delta rule, retention arithmetic, checkpoint/truncation, and measured I/O budgets |
| Replacement audit | Deleted C++ drivers/mirrors/FFI/POD paths are absent, remaining guard-held calls are `_locked`, call sites/tests are migrated, and existing worlds do not duplicate state; migration occurs only for saved ID/layout changes |

3. Wire scenarios into `ctest` with per-scenario timeout and diagnostic logs. A scenario that bypasses the real handler/adapter path is marked invalid, not passed. Include fault injection after baseline, prepare, each database save, before/after commit, checkpoint/truncation, and during recovery.

**Tier 2 — real protocol stack plus unmodified stock client (automated, CI).**

4. Create the separate **`factuanti_e2e_driver`** test binary. Its CLI supports `factuanti_e2e_driver --address 127.0.0.1 --port <p> --scenario <name>` and `--list`; unknown scenarios exit with an error. It connects as a test protocol peer using existing stock serialization code and is compile-gated out of production. No client mod or production runtime hook is used.
5. Create `util/test_factuanti_e2e.sh` from the existing multiplayer launch pattern: fresh temp world, start `factuantiserver`, start the **unmodified** `factuanti` client headless (`video_driver=null`, `ALSOFT_DRIVERS=null`, `--go --address 127.0.0.1`), then run the selected driver scenario while that stock client remains connected. Use sentinel files/log greps and write `$worldpath/test_failure` on failure.
6. **State Tier-2 claims precisely:** it proves scenario behavior over the real socket/protocol stack and that the unmodified stock client coexists—connects, accepts Factuanti mapblocks, receives well-formed formspec/inventory/map packets, and stays connected without protocol errors. It does not inject keyboard/mouse input and does not prove input-driven play.
7. Add Tier 2 to CI together with a release-target symbol audit proving scenario code and deleted C++ game drivers are absent from production binaries. Run real-bridge WIP scenarios and commit-time native edit races here as well as in Tier 1.

**Tier 3 — human input-driven acceptance (pre-release).**

8. Execute `SURVIVAL.md` click by click with a stock client: manual dig with available and full inventory on absent and initialized deposits, refusal chat/unchanged node with no refusal-time initialization, crafting, placement, fuel, purification and visible gangue icon, smelting, drill/belts, full-chest backpressure, steam power, and restart. Add first approved F16 inspection versus first extraction in both orders and a two-player first-use race when F16 is available, read-only scanner/restart/mirror rebuild checks proving absent metadata stays `Uninitialized` with no authoritative amount, legacy-world migration, corrupt/newer-snapshot/journal read-only recovery, journal crash points, and F16 base/stage identity. Exercise command ownership/privileges, scanner main-inventory requirement, and weather override/expiry through the owning features when those waves are accepted. Record the completed run, build/commit hash, measurements, and logs in the PR. Tier 3 alone exercises real human input; Tiers 1–2 do not replace it.

### 6. Tests

The per-feature sections define detailed acceptance cases; Tier 1 consolidates them. Harness self-tests cover startup timeout, server/client crash detection, `--list`, unknown-scenario exit, world cleanup and double-run stability, sentinel failure, snapshot/journal verification after save scenarios, stock-packet capture, and fault-injection activation only in test builds.

The image suite decodes the real gangue PNG and rejects corrupt controls; Tier 2 checks for decoder/missing-texture errors and Tier 3 confirms the visible icon. Replacement audits fail if an obsolete C++ authority path or non-locked guarded FFI remains. Persistence scenarios verify physical files and hashes after baseline/prepare/each database save/before-after commit/checkpoint-truncation/recovery, not merely Rust return codes.

Record direct Rust results separately as **193/193 verified in this audit**, the current C++ `[factuanti]` suite separately as **36 cases (3 unexecuted), last recorded 30/368**, real packet-handler/Tier-2 protocol results separately, Tier-3 human acceptance separately, and scale/soak results separately. Never convert an unexecuted target into a checked done criterion.

### 7. Edge cases, security, persistence, bandwidth

- **Edge cases:** loopback only (`127.0.0.1`), configurable test port, headless audio/video drivers, startup timeout, client crash, isolated temporary worlds, incomplete journal tails, and crash during recovery all have explicit harness behavior.
- **Security:** scenario code exists only in test builds; production symbol inspection and absence of any runtime scenario hook are CI requirements. No client binary, network protocol, or game-Lua change is allowed. Fault injection cannot be enabled in production.
- **Persistence:** restart/migration scenarios reuse one temp world; unrelated scenarios use fresh isolated worlds. Created-new, legacy, corrupt/newer, mixed-pre/post, and backup-invalid fixtures are distinct. Quarantine/read-only fixtures verify that native data remains intact.
- **Bandwidth:** local loopback and existing stock packet limits only; scenario result bursts, logs, scan/diagnostic outputs, and recovery notices are bounded.

### 8. Dependencies

F09 starts with F01 and expands continuously with every feature. Wave 0 implements F01–F05 and F07 while designing F08 and building initial handler/adapter scenarios; measure representative batch latency now. Wave 1 implements F06/F08/F09/F10, then F11 wave-1 item recipes and `FluidRequirement`. Wave 2 implements F15 then F20–F23/F25 in dependency order; F21 consumes F11's format and owns the type-safe fluid API, F23/F25 use F02 directly without F17, and F24 waits for F12 in wave 3. Wave 3 implements F12–F14/F16/F17/F24 and remaining F11 fluid chains; F24 follows F12, F14 follows F21/F25, and F17 owns only stats/give/teleport before F19. Waves 4–5 add endgame and hardening/scale/soak acceptance. Every replacement updates its scenario in the same change as deletion/migration.

### 9. Done criteria

- [ ] Tier 1 runs in `ctest` through real handlers/adapters and covers F01–F08, canonical locked batch interfaces, pre-apply veto ordering, local-batch revalidation/purge, real WIP bridge/commit-time behavior, chest conservation, full-inventory refusal before initialization, absent/`Uninitialized` read-only behavior, two-miner and first-inspection/extraction races, atomic first-use initialization/decrement recovery, native-counter/base-stage identity, journal recovery, replacement deletion, and migration.
- [ ] `factuanti_e2e_driver` is a separate compile-gated CLI binary; no production hook, client mod, or deleted game path exists in release symbol audits.
- [ ] Tier 2 runs the unmodified stock client alongside the driver over the real protocol stack, with claims limited to scenario protocol behavior and stock-client coexistence/packet acceptance.
- [ ] Tier 3 has a completed human input-driven run recorded before release, including survival, full-inventory refusal without initialization, first-use inspection/extraction and read-only absent-deposit restart checks when the owning features are available, migration, corruption/newer recovery, and journal crash points.
- [ ] F08 physical format/recovery/retention tests and measured I/O targets are reported separately; scale and 72-hour soak results are not inferred from micro-benchmarks.
- [ ] Direct Rust evidence is labeled **193/193 verified in this audit** and the current C++ suite as **36 cases (3 unexecuted), last recorded 30/368**, with neither presented as stock-client proof; no real packet-handler, crash, scale, or soak target is marked executed without recorded evidence.
- [ ] No client binary, network protocol, or game-Lua change was required for any tier.

---

## Implementation order and dependency graph

Aligned with roadmap §§9–10: Wave 0 implements F01–F05 and F07 while designing F08 and building first F09 scenarios; Wave 1 implements F06/F08/F09/F10 and then F11 wave-1 item recipes/`FluidRequirement`. Replacement, call-site migration, persistence, and tests are part of each feature's order, not cleanup deferred to the end. Internal FFI removal does not itself require world migration; saved ID/layout changes do.

| Order | Item | Basis |
|---|---|---|
| 0 | F09 Tier-1 skeleton + F08 physical format/recovery design + F04 panic/write-scope/batch skeleton | Shared test, locking, canonical store, and journal infrastructure; full F04 still needs F03 |
| 1 | F03 pure Rust unified node/item registry | No prerequisites; preserve additive `factory_item_id_space()` and existing IDs; unblocks F04–F08 |
| 2 | F04 P0 generic chest metadata + canonical native store/CAS + drained-batch/generation boundary | Needs F03 and F08 design; lands before interaction features so every native mutation has an actual-event path |
| 3 | F01 typed placement + existing Rust classification integration | Uses the order-2 boundary and tested `node_defs.rs` registry; removes C++ classification/registration logic |
| 4 | F02 security/session/command transport + pre-apply inventory veto | Needs F01 interaction paths; accepted submits use locked batch actual results; feature command ownership stays in §0.5 |
| 5 | F04 cycle closure, prepared/commit journal integration, and old-driver deletion | Needs F03/F08 and real F01/F02 paths; proves one transaction per drained batch and per-DB saves |
| 6 | F05 Rust boiler/generator registration and fuel | Needs F01/F03/F04; verify present-to-verify boiler content and chunk idempotence |
| 7 | F07 native-counter deposits/`OreIdentity`/manual refusal + presence/first-use initialization legacy design | Needs F03/F04; supplies F08 native metadata presence migration/recovery and F16 inspection/F21 extraction/F23 read-only identity boundaries |
| 8 | F06 Rust crafts + survival path | Needs F01/F03/F05 (Wave 1); C++ is registration/vetted actual-result adapter only |
| 9 | F08 production snapshot/journal/compaction/recovery and measured I/O | Needs F03 and F01/F07 designs; reconcile uses F04 (following F06 is scheduling, not an F06 dependency) |
| 10 | F09 Tiers 2–3 + full replacement/acceptance run | Expands with every feature and all deletion/migration/crash/I/O regressions |

```text
Order 0: F09-T1 + F08-format/recovery-design + F04 panic/write/batch skeleton
   └─► F03 ─► F04-P0 ─► F01 ─► F02 ─► F04-cycle/journal closure
                                                  ├─► F05 ─► F06 ─┐
                                                  │      (F10 gates generator)
                                                  └─► F07 ─► F08 ─┼─► F09 Tiers 2–3 + full run
                                                         (design input)
F01 classification integration ─► F14/F18/F21 content registration
F04 generic chest + actual-move conservation ─► F24 (wave 3, after F12)
F04 canonical batch/native-store boundary ─► F07/F11/F12/F18/F21/F24
F07 presence/OreIdentity/locked initialization ─► F16 inspection/stages + F21 reservoirs + F23 read-only scanner
F04 actual-generation boundary ─► F08 reconcile/migration
F08 snapshot/journal ─► all stateful later features
F09 scenarios expand continuously from order 0
```

Arrows show selected ordering, not shortened later-feature dependencies. The roadmap register remains authoritative: F10 needs F02/F06/F08; F11 needs F03/F04/F06/F10; F12 needs F01/F02/F04/F08; F21 needs F02/F04/F07/F08/F11 `FluidRequirement`/F20; F22 needs F01/F03/F04/F06/F08/F11; F24 needs F01/F02/F03/F04/F08/F12 (not F17); F25 needs F02/F08 and existing solar/wind interfaces. F08's F07 arrow is a design input; its main register dependency remains F03, with F04 required for reconcile. F11 wave-1 item recipes/`FluidRequirement`, F21 wave-2 type-safe fluid API, wave-3 fluid recipes, and F24-after-F12 are explicit wave constraints.

## Remaining uncertainties (labeled; core decisions resolved)

1. **Tuning values:** later craft costs beyond the labeled Tier-1 bootstrap (F06), `GEN_HEAT_PER_TICK`/`EU_PER_HEAT` (F05), production operation cap/group window within the 8 MiB/50 ms caps (F04/F08), and content stack limits (F03). Manual digging is fixed at exactly 1 unit by the roadmap, not an open tuning choice. The 60 s checkpoint interval and all byte/latency caps are fixed roadmap requirements, not optional tuning.
2. **Unexecuted tests:** this audit ran the direct Rust suite (193/193 passed) and the current C++ `[factuanti]` suite (36 cases (3 unexecuted), last recorded 30/368); no stock-client scenario was run. The executed C++ suite does not cover every adapter path. All remaining C++ adapter, stock-client, journal crash/recovery, retention, I/O, scale, and 72-hour soak criteria stay planned until recorded evidence exists.
3. **New node-backed IDs:** exact constants from 300 upward are assigned during F03 implementation under this guide's allocation convention and then frozen. Existing IDs, including node-backed 60/61, are fixed. Any different saved-ID decision requires explicit F08 migration.
4. **Source line numbers and target APIs:** source references are snapshots and drift; symbol names are authoritative. Re-grep before implementation, especially in the dirty WIP. All `factory_batch_*`/`NativeBatchAdapter`/new module names labeled target are proposed interfaces, not current evidence.
5. **Concurrent-WIP snapshot:** the F01 node registry/classification FFI is direct-tested but unwired (§0.6). Representative additive `factory_item_id_space()`/`buildItemMaps` C++ checks pass; `stack_limit(item_id)`, count-aware multi-output reservation and boiler `group_factory_machine = 1` remain present-to-verify for their real paths. Unknown-ID 99 fallbacks, `.min(limit)` clamps, worker-side authoritative consumption, and C++ game drivers still require the replacements above. Real server/stock-client/commit-time integration is unverified. New non-English source comments, including those in `src/factuanti/factory_bridge.h`, must be translated before commit.
6. **Gangue asset:** the untracked PNG exists and is 16×16 16-bit grayscale. Engine decode, pixel/alpha validation, and stock-client render remain unexecuted; if unsupported, the asset owner supplies a reviewed compatible conversion. The file is not missing.
7. **F16 stage content:** no actual visual-stage nodes exist in the current registry. F07 uses a synthetic stage for resolver tests and clearly labeled synthetic F16/F21 consumers for first-use ordering/race tests; F16 must register actual names and repeat dynamic identity, native-counter-preservation, first-inspection/first-extraction, crash, read-only, and stock-client tests. Synthetic consumers are not completed F16/F21 integration.
8. **Engine save/origin details:** the exact grouped map/player durable-transaction APIs, stable player-ID mapping, gameplay-metadata whitelist and required-key presence coverage, and main-menu/dedicated-server origin evidence must be verified against the engine during implementation. The canonical field scope and absence/presence recovery decisions are fixed; unverified engine mechanics must not be invented. Every engine-save/Rust-snapshot/journal crash point requires the explicit integration tests in F08.
