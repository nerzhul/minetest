# Plan — Inventory Authority Migration to Rust

Status: proposal, not started. Requires an explicit user decision on the
binding-contract amendment in §2 before Increment 1 begins.

Companion document: `factuanti-roadmap.md` §7 (binding contracts) and §5
(P1-B items H1/H2). This plan re-architects inventory ownership; it does not
replace the roadmap and inherits its execution rules (§10).

---

## 0. Objective and motivation

Make Rust the **single authority** for inventory content, so that:

- there is no dual game-rules path (the H2 debt — "no duplicate submit
  authority remains" — disappears by construction);
- inventory rules (what moves, what fits, what is locked) are tested directly
  in Rust (`cargo test`), not only through the engine;
- the C++ side keeps only transport (packets, formspec data), the `ItemStack`
  value type, and engine plumbing.

This is a re-architecture of the engine data flow, not a cleanup. It is
scoped in three increments, each with its own acceptance evidence, following
the `world_storage` precedent (one subsystem migrated at a time, FFI surface
landed and tested before consumers are rewired).

## 1. Scope and non-goals

**In scope:**

- Factuanti container inventories (machine `input`/`output` lists,
  `factuanti:chest` 8+8 lists) — Increment 1.
- Player inventories (main, craft, craftpreview, wield, detached) and the
  engine-internal mutation events that touch them (pickup, dig drops, tool
  wear, death drops, item-entity pickup, crafting results, rollback) —
  Increment 2.
- Removal of the Lua inventory API surface, the builtin re-implementation it
  forces, and the generic chat command transport that lets `/give` (and
  future inventory-touching commands) live in Rust — Increment 3.

**Non-goals (explicitly out):**

- `ItemStack` stays in C++. It is the engine's fundamental value type
  (referenced by ~80 files: SAOs, item entities, packets, serialization,
  rollback). Moving it would rewrite the whole content/entity layer. It is a
  representation, not inventory management.
- The client and the wire protocol. §2.1 of the roadmap (unmodified stock
  client, no protocol fork) is unchanged and non-negotiable.
- `minetest_game` / `devtest` gameplay. They are Lua games; their fate is an
  explicit user decision (Q2, §9), not a migration target.
- Node metadata, mapgen, lighting, protection semantics: stock C++ engine
  ownership per roadmap §7.1, unchanged.
- **Data migration of existing worlds.** The game is in active development:
  worlds start fresh, the Rust stores begin empty, containers and inventories
  are created from scratch. No import/conversion of legacy native inventory
  data is in scope.

## 2. Binding contracts (amendments required)

Roadmap §7.3 today reads: *"native inventories/counters remain native-wins
for their data classes. Derived mirrors are rebuilt, never a second
authority."*

This plan proposes the following amendments, each **explicit and separate**,
landed only with its increment:

- **A1 (Increment 1):** Factuanti container content data classes move from
  native-wins to **Rust-authority**. The native `NodeMetadata` inventory for
  Factuanti containers becomes a *transport mirror*: rebuilt from Rust state
  after every commit, used for formspec packing and client transport, never
  an authority, never hand-edited.
- **A2 (Increment 2):** Player inventory data classes move to
  **Rust-authority**. `RemotePlayer::inventory` becomes a transport mirror
  rebuilt from Rust state; `InventoryManager::put` decision logic moves to
  Rust; Lua `allow_*`/`on_*` callbacks lose gating authority (they may remain
  as post-hoc notifications until Increment 3 removes them).
- **A3 (Increment 3):** the Lua inventory API surface is removed; builtins
  that depended on it are re-implemented natively or Rust-backed; chat
  commands that touch inventory (`/give`) move to the Rust command registry
  through a generic, table-driven transport (step 3a).

Mirror rule (unchanged spirit, now stated for the new authorities): a mirror
is derived, idempotently rebuilt from the authority after each committed
batch, and is read-only for the engine. A mirror divergence is a bug to be
fixed, never a state to be merged back.

Fail-closed rules are preserved: a null/uninitialized Rust handle refuses
inventory operations (today's `vetoInventoryAction` behavior), and ambiguous
corrupt state quarantines read-only (§7.5 of the roadmap).

**No data migration.** The game is in active development: worlds start fresh,
the Rust authority stores begin empty, and containers/inventories are created
from scratch. Importing or converting existing native inventory data is
explicitly out of scope (see §1 and §7).

## 3. Current state (audit snapshot, 2026-12-29)

**Data structures (C++, stock):**

- `src/inventory.h`: `ItemStack` (:20), `InventoryList` (:156), `Inventory`
  (:279). `src/inventory.cpp` 1119 lines.
- `src/inventorymanager.cpp` 1034 lines: player detached/main/craft
  inventories; `put()` fires Lua callbacks `player_inventory_AllowPut/
  AllowTake/AllowMove` and `OnPut/OnTake/OnMove` (:156–226, :734, :806).
- `RemotePlayer::inventory` member; `Server::SendInventory`
  (`src/server.cpp:1990`) serializes it into `TOCLIENT_INVENTORY`.
- NodeMetadata inventories for containers, created by
  `src/factuanti/machine_inventory.cpp::createMachineMetadata` (input/output
  lists sized from the Rust registry), deserialized by
  `src/content_nodemeta.cpp`.
- Formspec transport for containers: `src/factuanti/formspec_bridge.cpp
  ::packInventoryList` packs the native `InventoryList` into formspec data.

**Mutation sites (server-side writes into native inventories):**

- `InventoryManager::put` (`src/inventorymanager.cpp`) — the native apply path
  for every `TOSERVER_INVENTORY_ACTION` (player drag & drop, craft, drop).
- `src/server.cpp:3867` — the native `/giveme` chat command
  (`playersao->getInventory()->addItem("main", stack)`, already
  `#ifdef BUILD_FACTUANTI_RUST`).
- `src/factuanti/factory_bridge.cpp` — batch-driven native writes.
- `src/rollback_interface.cpp:56-61` — `modify_inventory_stack` rollback
  actions (add/remove at location/list/index).
- `src/script/lua_api/l_inventory.cpp` — the Lua `InvRef` mutation methods.
- `src/inventory.cpp` — internal (`InventoryList::setItem` etc.).

Note: `src/gui/guiFormSpecMenu.cpp` is **client-side** formspec prediction —
out of scope (the client is unmodified, §1).

**The real pickup/drop/wear mechanism is builtin Lua** (engine Lua, alive per
roadmap §3.6):

- `builtin/game/item.lua:394-396` — pickup: `picker:get_inventory()` →
  `inv:add_item("main", itemstack)`.
- `builtin/game/item.lua:423-429` — dig replacement (`replace_with_item` →
  `inv:add_item`).
- `builtin/game/item.lua:464-468` — dig drops: `digger:get_inventory()` →
  `inv:add_item("main", item)`.
- `builtin/game/item.lua:522-528` — tool wear: `wielded:add_wear(dp.wear)`
  (ItemStack API).
- `builtin/game/item_entity.lua` — ground entities (`__builtin:item`): merge
  logic (:302-323), `on_punch` (:325+) → itemdef `on_pickup` callback.
- `builtin/game/chat.lua:776-808` — `/give`:
  `receiverref:get_inventory():add_item("main", itemstack)`; registrations
  `:830-842` (`give`, `privs = {give=true}`) and `:844-855` (`giveme`,
  same priv).

**Chat command transport today (F02):**

- A typed transport exists but is **read-only and single-command**:
  `factory_rust/src/command.rs` (199 lines) — `CommandEnvelope {command,
  peer_id, args}` (`peer_id` staged, `#[allow(dead_code)]` :29-31),
  `CommandResponse {chat, formspec, formname}`, static registry
  `COMMAND_HANDLERS` with one entry (`factuanti_tech`, no priv),
  `command_required_priv()`, `dispatch_command()`. Handler type:
  `fn(&FactorySim, &str) -> CommandResponse` — **immutable sim, no
  mutation path** ("Feature views are read-only — no mutating fields —
  unless the owning feature defines a mutation through the canonical batch
  path", command.rs:35-46 doc).
- FFI: `factory_dispatch_command` (`ffi.rs:1715`, callback-delivered
  response) + `factory_command_required_priv` (`ffi.rs:1782`).
- C++ routing is **hand-written per command** in `Server::handleChat`
  (`src/server.cpp:3690`), ordered before the script hook because builtin
  `chat.lua` consumes every unknown `/` command (roadmap §3.6.2, comment
  `:3736-3741`): `/factuanti_tech` (`:3748-3788`, via transport),
  `/guide` (`:3793-3808`, native `sendGuideFormspec` `:4190`), `/giveme`
  (`:3817-3878`, native, `EnvAutoLock` `:3862` + direct `inv->addItem`
  `:3867`; placed AFTER the script hook `:3805-3806`, so it is shadowed by
  the builtin on the stock chat path — bootstrap only, per comment
  `:3809-3815`).
- Missing for a generic system: mutation-capable dispatch, registry
  enumeration FFI, table-driven C++ dispatch, live peer/player identity,
  post-mutation inventory re-send.

**Factuanti container state today (audit 2026-12-29, deepened):**

- The Rust sim **already models and persists machine inventories**:
  `Machine.input/output: [ItemStack; 4]` (`factory_rust/src/sim/machine.rs:49-54,
  111-115`), persisted in the `factuanti.db` `MACHINES` section
  (`MachineRecord.input/output: [(u16, u16); 4]`,
  `factory_rust/src/sim/persistence/sections.rs:317-445`).
- **Chests are NOT in the simulation**: `factuanti:chest` (8+8 lists) is
  native-only; batches touch chest lists through native writes
  (`ffi.rs:3917`; the test helper at `ffi.rs:8079` confirms "NOT in the
  simulation").
- The **runtime direction is native → Rust**: `factory_sync_machine_inventories`
  (`ffi.rs:1606-1622`, "node metadata -> Rust", native-wins) is called from
  `src/factuanti/formspec_bridge.cpp:214,298` via
  `FactoryBridge::syncMachineInventories` (`factory_bridge.cpp:1047`) — the
  sim's in-memory inventories are a runtime mirror overwritten from native
  whenever a formspec opens or a submit is handled. Player drag & drop on
  machine formspecs is applied natively by the engine *before* that sync
  (`formspec_bridge.cpp:207-213`).
- The Rust slot POD has **no wear and no meta**: `ItemStack`/`SimItemStackPod`
  are `{item_id: u16, count: u16}` only (`machine.rs:49-54`,
  `factory_bridge.h:250-253`). Player tools (wear) and meta-carrying items
  need a POD extension in Increment 2 (§11, step 2e).

**Factuanti flow today (native-wins):**

- Rust sim emits deltas → `FactoryBridge::pollAndApplyDeltas` →
  `DTP_TRANSFER_INTENT` hint-only → Server drains hints into
  `NativePersistenceAdapter::runDrainedBatch` (`src/server.cpp:971`) as
  `OP_KIND_TRANSFER`/`OP_KIND_CYCLE_COMPLETE`/`OP_KIND_MINER_EXTRACT`/
  `OP_KIND_ENERGY_BURN`/`OP_KIND_MANUAL_DIG` ops.
- The batch runs under `SimWriteTransaction` (`src/factuanti/persistence.h:47`;
  lock order: engine `EnvAutoLock` first, Rust write transaction second).
- Prepare → CAS revalidation against native preimages captured through the
  `FactoryStoreProviderFn` callback → field-scoped apply (native writes) →
  grouped save → readback → sole commit.
- Player-action gating: `factuanti::vetoInventoryAction` /
  `vetoCraftAction` (`src/factuanti/factory_bridge.cpp:1103/1168`) run in
  `src/network/serverpackethandler.cpp:768–795` before `a->apply()`,
  fail-closed, NODEMETA positions only; player/detached positions are
  engine-owned and never reach Rust.
- The C++ adapter never applies item-move game rules natively (the old
  `applyInventory` path is deleted; `DTP_INVENTORY_PUT/TAKE` are reserved
  no-ops).

**Persistence homes:** engine world state in Rust-owned `<world>/world.sqlite`
(`world_storage`, plan 13; increment 1b FFI landed + tested, increment 1d
consumer rewire pending); simulation state in `factuanti.db` +
`factuanti_journal.log`.

**Precedent scale:** the `world_storage` DB-backend removal
(`4b126e53f`) touched 39 files, +5367/−443 — one subsystem. This plan is
several such increments.

**Test infrastructure available:** `src/test/test_factuanti.cpp`,
`test_factuanti_e2e.cpp`, `factuanti_e2e_driver.cpp`; Tier-1 matrix; Tier-2
stock-protocol driver with inventory/formspec machinery (commit `e22ba9298`);
`tier0_survival` PASS recorded.

## 4. Increment 1 — Factuanti containers (machines + chests)

**Goal:** the Rust store is the authority for container content; the native
`NodeMetadata` inventory becomes a transport mirror. Player inventory is
untouched by this increment.

### Steps

- **1a. Contract amendment A1 + design note.** Amend roadmap §7.3 for the
  container data classes. Document the mirror rebuild rule and the transport
  path (formspec `packInventoryList`, node-meta persistence, Tier-2
  observation). No code.
- **1b. Rust container store.** Authoritative per-position, per-list slot
  state (`item_id`, count, wear, meta) in the simulation store
  (`factuanti.db`), schema-versioned, journal-covered. Reuse the existing
  `InventorySlot` POD and canonical-hash machinery from `ffi.rs`.
- **1c. Container FFI family.** Read API (Rust state → C++ mirror/formspec
  packing) and write API (batch apply writes the Rust store directly; no
  native preimage CAS for container data classes). All entries wrapped in
  `catch_unwind`, fail-closed on null handle, guarded by the
  `SimWriteTransaction` owner token.
- **1d. C++ transport mirror.** After each committed batch, rebuild the
  `NodeMetadata` inventories of Factuanti containers from Rust state
  (idempotent, derived). `packInventoryList` and node-meta persistence read
  the mirror. The mirror is never written by engine game rules.
- **1e. Batch rewire.** `runDrainedBatch` container ops (`OP_KIND_TRANSFER`
  touching container lists, `OP_KIND_CYCLE_COMPLETE`, `OP_KIND_MINER_EXTRACT`
  outputs) apply to the Rust store; validation is against the Rust store
  itself (authority), not a native preimage. Keep the prepare → apply →
  grouped save → readback → sole commit cycle and the recovery rules.
- **1f. Veto unification for containers.** `vetoInventoryAction` NODEMETA
  queries become authority decisions in one place (Rust decides and applies);
  the separate veto + native apply double path is removed for containers.
- **1g. Tests and acceptance.**
  - Rust rule tests: container put/take/transfer/cycle/exhaust rules against
    the Rust store directly.
  - C++ integration: mirror rebuild idempotence, formspec packing from the
    mirror, node-meta persistence round-trip.
  - Tier-2 stock-client rows: open a machine formspec, transfer items
    in/out, chest-through-belt, restart persistence (content survives via
    `factuanti.db`, not node meta).
  - **Acceptance evidence is the real stock-client path** (roadmap §2.5 /
    §7.2): direct Rust calls alone are not acceptance.
- **Exit criteria:** container content authority is Rust; no native-wins
  reconciliation remains for container data classes; mirror divergence tests
  pass; Tier-2 rows recorded; H2's container-side duplicate-authority debt
  is closed.

**Increment-1 risks:**

- Formspec timing: the mirror must be rebuilt and committed before
  `SendShowFormspecMessage` / inventory re-send observes it. Mitigation:
  rebuild inside the commit cycle, before the delta drain returns.
- Persistence ordering: grouped save must cover `factuanti.db` and the
  engine save consistently; a crash between them must not desync authority
  and mirror (mirror is rebuilt, so a stale mirror heals on next load —
  prove this with a fault-injection row).

## 5. Increment 2 — Player inventory

**Goal:** Rust is the authority for player inventory content; every engine
mutation site routes through Rust; `SendInventory` reads Rust-owned state.

**Gate:** Increment 1 exit criteria met. This is the largest increment; it
may itself be split into 2a/2b sub-increments (Q4).

### Steps

- **2a. Contract amendment A2 + store.** Amend §7.3 for player data classes.
  Rust per-player inventory store (main/craft/craftpreview/wield lists +
  detached), persisted in the simulation store (Q3: home decision).
- **2b. Player-action path rewire.** `TOSERVER_INVENTORY_ACTION` → Rust
  decides (move/put/take/drop/craft, including F10 unlock vetoes and stack
  rules) and applies to the Rust store → mirror rebuild → `SendInventory`
  re-send. `InventoryManager::put` decision logic is removed; the Lua
  `allow_*`/`on_*` callbacks lose gating (post-hoc notification only, until
  Increment 3). The existing `vetoCraftAction`/`vetoInventoryAction` gating
  for player positions folds into the same authority decision.
- **2c. Engine-internal mutation rewiring.** Each site routes through Rust
  apply: pickup (`server.cpp:3794` addItem), dig drops, tool wear, death
  drops, item-entity pickup (SAO paths in `src/server/player_sao.cpp`,
  `serveractiveobject.cpp`), crafting results, rollback
  (`rollback_interface.cpp`). Each site keeps its engine-side semantics
  (ordering, settling, prediction fixups) but no longer owns the content
  decision.
- **2d. Transport.** `RemotePlayer::inventory` becomes the transport mirror;
  `SendInventory` (`server.cpp:1990`) serializes from the mirror rebuilt
  from Rust state. Incremental-send semantics (protocol ≥ 38) preserved.
- **2e. Representation boundary.** `ItemStack` (C++) ↔ Rust slot POD
  round-trips proven exhaustively (names, counts, wear, meta) — the boundary
  already exists (`InventorySlot`, `RawLists`, canonical hashes); extend its
  test coverage rather than redesign it.
- **2f. Tests and acceptance.**
  - Rust rule tests: player inventory rules (fit, stack max, locks,
    dig-preflight `inventory_fits`).
  - C++ integration: mirror rebuild, incremental send consistency, SAO
    pickup/drop round-trips, rollback.
  - Tier-2 stock-client rows: move/put/take/drop, craft, pickup, death
    drop, restart persistence.
  - **Acceptance evidence is the real stock-client path.**
- **Exit criteria:** no native inventory mutation site remains outside the
  Rust authority; `SendInventory` observes Rust state; dual-authority debt
  (H2) fully closed; Tier-2 rows recorded.

**Increment-2 risks:**

- Rewire breadth: 12 mutation sites + SAO paths, each with semantic weight
  (pickup ordering, drop settling, wear, rollback). Mitigation: sub-increment
  split (Q4) — player actions first, engine-internal events second — with the
  dual-path window closed inside each sub-increment, never across a release.
- Mirror freshness for prediction repair: the engine's bad-prediction repair
  (`SendInventory(player, true)`) must observe the just-committed Rust state.
- Rollback semantics: rollback must reconstruct Rust-owned state, not fight
  it.

## 6. Increment 3 — Generic chat commands + Lua inventory API removal

**Goal:** land a generic chat-command transport (the prerequisite that lets
`/give` and future commands live in Rust), then remove the inventory
management surface from Lua and re-implement the builtins that depended on
it.

**Gate:** Increment 2 exit criteria met, and Q2 (game fate) decided.

### Steps

- **3a. Generic chat command transport.** Extend the F02 registry
  (`factory_rust/src/command.rs`) with mutation-capable handlers dispatched
  under `SimWriteTransaction` discipline, add registry-enumeration FFI, and
  replace the hand-written per-command native-before-Lua blocks in
  `Server::handleChat` with one table-driven dispatcher. Migrate
  `/factuanti_tech` and `/giveme` to registry entries (proving generality;
  the shadowed native `/giveme` bootstrap becomes reachable, fixing the
  §3.6.2 shadowing note). Unregistered commands keep falling through to
  builtin Lua. Inventory-independent — may be pulled forward as a standalone
  mini-increment (Q8).
- **3b. Builtin re-implementation.** `/give` migrates to a Rust registry
  entry through 3a (first mutating non-Factuanti consumer, `give` priv);
  `builtin/game/item.lua` pickup/replacement/drops/wear paths become native
  or Rust-backed; `builtin/game/detached_inventory.lua` removed; audit the
  remaining builtins (`item.lua`, `misc.lua`, tests) for inventory usage.
- **3c. Remove bindings.** After 3b, so no builtin calls the surface
  anymore: `src/script/lua_api/l_inventory.cpp`
  (`Inventory`/`InventoryList`), inventory methods in `l_object.cpp`
  (`get_inventory`, `set_inventory`, `get_wielded_item`, `set_wielded_item`,
  `get_list`), `get_inventory` in `l_nodemeta.cpp`, detached-inventory
  callbacks in `src/script/cpp_api/s_inventory.cpp`, mutating `ItemStack`
  methods in `l_item.cpp` (read-only inspection may stay if a builtin needs
  it — decide per method).
- **3d. Game fate.** `minetest_game` (69 Lua files) and `devtest`: remove
  from the build, keep as reference, or mark incompatible — explicit user
  decision (Q2).
- **3e. Tests.** Build without the Lua inventory API; migrated chat commands
  and builtin interactions verified through the real client; no regression
  in Tier-1/Tier-2 rows.
- **Exit criteria:** no Lua entry point can read or write inventory content;
  no hand-written per-command chat block remains for a registered command;
  `/give` dispatches through the registry; builtins work natively; the
  decision on stock games is recorded.

## 7. Cross-cutting: persistence and recovery

- **Authority home:** container and player inventory content live in the
  simulation store (`factuanti.db` + journal), covered by the existing
  snapshot/journal/checksum machinery (`sha2`, hash chains, durable manifests).
  Engine world state stays in `world.sqlite`. (Q3 confirms the player-inventory
  home; the default is the simulation store, since the content authority is
  the simulation layer.)
- **Node-meta persistence** for Factuanti containers becomes mirror-derived
  (or is dropped once the mirror is proven — decide at Increment 1 exit).
- **Recovery:** with Rust as authority, the §7.5 cycle simplifies for the
  migrated data classes (no native preimage revalidation against a foreign
  store), but the unresolved-prepared-record and quarantine rules are kept
  verbatim. A crash between Rust commit and mirror rebuild heals on next load
  (mirror is rebuilt, never merged).
- **Development-stage worlds:** fresh-start behavior unchanged (no
  `world.sqlite` → fresh). No legacy inventory import exists or is planned;
  the Rust authority stores begin empty.

## 8. Test strategy and acceptance evidence

Per roadmap §2 and §7.2, for every increment:

1. **Rust rule tests** (`cargo test` in `factory_rust`): the migrated rules
   proven directly — container ops, player inventory rules, locks, stack
   limits, dig preflight.
2. **C++ integration tests** (`src/test/test_factuanti.cpp` and friends):
   mirror rebuild idempotence, FFI fail-closed behavior, transport packing,
   persistence round-trips, fault injection (crash between commit and mirror).
3. **Stock-client scenarios** (Tier-1 matrix, Tier-2 driver
   `factuanti_e2e_driver.cpp`): the real path — unmodified client opens
   formspecs, moves items, crafts, restarts. **This is the acceptance
   evidence**; direct Rust calls alone never are (§7.2).
4. Existing recorded rows (`tier0_survival` PASS, F04/F07/F09/F10 rows) must
   not regress; re-record where the data flow changed.

## 9. Open questions (user decisions required)

- **Q1 — Contract amendment:** approve amendments A1/A2/A3 to roadmap §7.3
  (Rust authority for containers, then player inventories, then Lua removal)?
  Without this, the plan cannot start Increment 1.
- **Q2 — Stock games:** `minetest_game` and `devtest` — remove from build,
  keep as broken reference, or maintain a Lua-compat shim? (Increment 3 gate.)
- **Q3 — Player-inventory store home:** simulation store (`factuanti.db`,
  default) or engine store (`world.sqlite`)? Affects persistence and recovery
  wiring. (Increment 2a.)
- **Q4 — Increment 2 split:** single increment, or 2a (player actions) /
  2b (engine-internal events) sub-increments? Recommended: split, to keep the
  dual-path window closed within each sub-increment.
- **Q5 — Lua callbacks during the transition:** keep `allow_*`/`on_*` as
  post-hoc notifications until Increment 3, or remove gating at Increment 2
  and the API at Increment 3 in one step? (Default: gating dies at 2b, API at
  3.)
- **Q6 — Slot metadata:** extend the shared slot POD with `wear: u16` now
  (recommended — chests can hold worn tools) and defer arbitrary `meta`
  strings as an open item, or include `meta` from the start? (Increments 1b
  and 2e; `MACHINES_SECTION_VERSION` bumps to 2 if the machine slot format
  changes — fresh worlds, no migration.)
- **Q7 — Increment 2c builtin approach:** route the existing builtin Lua
  inventory calls through a thin Rust-backed API adapter (recommended:
  builtins keep working unchanged until Increment 3 removes the surface), or
  re-implement the pickup/drop/wear builtins natively inside 2c?
- **Q8 — Command transport placement:** land the generic chat-command
  transport as Increment 3 step 3a (default — `/give` migration is its first
  consumer), or pull it forward as a standalone mini-increment (it is
  inventory-independent; only the `give` handler needs the Increment 2
  player-inventory authority)?

## 10. Execution rules (inherited from the roadmap)

- Implement one increment at a time; do not rewrite adjacent subsystems
  opportunistically.
- When Rust replaces a path, remove the obsolete C++ hook/FFI and update
  tests together (roadmap §7.1).
- Add Rust rule tests, C++ integration tests and a stock-client scenario
  whenever player-facing behavior changes.
- Do not mark work done from direct Rust calls alone when the real engine
  path differs.
- Never push; leave changes uncommitted for user review; conventional commits
  per AGENTS.md.

## 11. Implementation details (work packages per step)

Exact files, symbols and changes per step, so execution can start without
re-auditing. Line references are from the 2026-12-29 audit (§3).

### 11.1 Increment 1 — Factuanti containers

**1a. Contract amendment + design note.**

- Files: `.kilo/plans/factuanti-roadmap.md` §7.3 (amendment A1 text);
  this plan §2 (already drafted).
- Change: text only. Record: containers move to Rust-authority; the native
  `NodeMetadata` inventory becomes a transport mirror; mirror rebuild points
  (post-commit, world load); the transport path (`packInventoryList` reads
  the mirror).

**1b. Rust container store.**

- Machines — the store already exists, only the authority direction changes:
  - `factory_rust/src/sim/machine.rs:92-115`: `Machine.input/output:
    [ItemStack; 4]` stays as the authoritative store (no code change).
  - `factory_rust/src/sim/persistence/sections.rs:317-445`: `MachineRecord`
    already persists `input/output: [(u16, u16); 4]` — no schema change
    unless Q6 adds `wear` (then `MACHINES_SECTION_VERSION` 1→2, decoder
    version-strict as the existing pattern requires; fresh worlds, no
    migration).
- Chests — new store (they are NOT in the simulation today; cf. §3):
  - New module `factory_rust/src/sim/container.rs`:
    `Container { lists: Vec<ListSlots> }`, `ListSlots { name, slots:
    Vec<(u16, u16)> }` (8+8 for `factuanti:chest`, sizes from the registry
    `NodeRegInfoPod` — `types.rs:114,423`; both containers use the
    `input`/`output` list names created by `machine_inventory.cpp`, so the
    batch transfer list selector 0/1 covers chests too).
  - `factory_rust/src/sim/mod.rs`: `Sim` gains
    `containers: HashMap<BlockPos, Container>` plus accessors
    `get_container`, `get_container_mut`, `container_at`.
  - New persistence section in `sections.rs` following the `MachinesSection`
    pattern: `CONTAINERS_SECTION_VERSION = 1`, `ContainerRecord { x, y, z,
    lists }`, `canonical_bytes` (position-sorted) / `from_canonical_bytes`
    with `prevalidate_count`; wire into the snapshot/restore section list in
    `sim/persistence.rs` and the recovery machinery
    (`sim/persistence/recovery.rs`).
- Slot POD (Q6): extend `ItemStack` (`machine.rs:49-54`) and the C++ mirror
  `SimItemStackPod` (`src/factuanti/factory_bridge.h:250-253`) with
  `wear: u16` if approved; update the POD size assertions in
  `factory_rust/src/types.rs:841-852` accordingly.

**1c. Container FFI family.**

- New entries in `factory_rust/src/ffi.rs` (all `catch_unwind`-wrapped,
  fail-closed on null handle, `_locked` variants guarded by
  `write_transaction_active` like `ffi.rs:1669-1688`):
  - `factory_container_info_locked(handle, x, y, z, out_info) -> bool`
    (list count + sizes; POD `FactoryContainerInfoPod` in `types.rs`).
  - `factory_read_container_locked(handle, x, y, z, list_index, out_slots,
    cap) -> u32` — Rust slots → C++ buffer (feeds the mirror and
    `packInventoryList`).
  - `factory_apply_container_player_action_locked(handle, player_key, x, y,
    z, action_pod, out_result) -> bool` — the 1f authority apply for player
    actions on containers (POD `FactoryContainerActionPod` /
    `FactoryActionResultPod`; reuse the transfer-field contract of
    `FactoryBatchOpPod` — `types.rs:557-604`: `from_list`/`to_list` 0=input
    1=output, `from_slot`/`to_slot` -1=first fitting).
- C++ declarations: `src/factuanti/factory_bridge.h` (extern "C" block near
  `:255-288`) + thin `FactoryBridge` methods in `factory_bridge.cpp`.
- Remove/repurpose `factory_sync_machine_inventories[_locked]`
  (`ffi.rs:1606-1688`): the native→sim direction is deleted (the sim is the
  source). Test seeding consumers are rewired in 1g.

**1d. C++ transport mirror.**

- `src/factuanti/machine_inventory.cpp`: keep `createMachineMetadata` (list
  creation/sizing) and `storeNodeContainerMetadata`; add
  `rebuildContainerMirror(Map &map, v3s16 pos, const std::string &nodename,
  FactoryBridge *bridge)` — reads Rust slots via `factory_read_container_*`,
  idempotently rewrites the NodeMeta lists (clear + fill). Never an
  authority; never hand-edited.
- `src/factuanti/formspec_bridge.cpp`:
  - delete `syncMachineInventories` (`:181-204`) and its call sites
    (`:214`, `:298`);
  - `handleFormspecSubmit` (`:206+`): remove the pre-sync block and its
    comment ("les drag & drop du joueur ont déjà été appliqués à la node
    metadata par le moteur") — player container actions now route through
    the 1f authority apply, not native apply + sync;
  - `packInventoryList` (`:161-179`): unchanged — it packs the mirror lists
    whose freshness 1d guarantees.
- `src/factuanti/factory_bridge.cpp`: post-commit mirror rebuild — after
  `runDrainedBatch` reports `DrainedBatchOutcome.committed`
  (`src/factuanti/persistence.h`), rebuild mirrors for every container
  position touched by the batch (positions come from the drained hints /
  transfer results).
- Load path: when a Factuanti container node loads or is placed, rebuild its
  mirror from the Rust store; the native `NodeMeta` inventory
  (`content_nodemeta.cpp:30,59,76,92` deSerialize) is no longer the source —
  at Increment 1 exit decide whether container lists stay persisted in node
  meta (harmless, overwritten at load) or are dropped from persistence.

**1e. Batch rewire.**

- `factory_rust/src/ffi.rs`:
  - `factory_batch_prepare_locked` (`:4305`): container ops
    (`OP_KIND_TRANSFER` 4, `OP_KIND_CYCLE_COMPLETE` 1, `OP_KIND_MINER_EXTRACT`
    3 outputs, `OP_KIND_MANUAL_DIG` 2 container yields) validate against the
    Rust store (authority); `FactoryInvWritePod` collection is restricted to
    non-container native stores (deposit counters stay native-wins per the
    contract).
  - `factory_batch_verify_preimages_locked` (`:5952`): container preimages
    are no longer validated against native state.
  - `factory_batch_commit_locked` (`:5771`): cycle unchanged
    (`commit_batch` → `restore_persistence_sections` → transfer results);
    container poststates ride the Rust delta (MACHINES/CONTAINERS sections).
- `src/factuanti/persistence.cpp` (`runDrainedBatch`): the applier callback
  (`FactoryStoreApplierFn`, `types.rs:525`) no longer receives container
  writes; post-commit, the bridge rebuilds mirrors (1d).
- `src/server.cpp:885-971`: hint draining unchanged (op collection is
  identical); update the "the batch owns the native validation" comments to
  "the batch owns the authority validation (Rust store)".

**1f. Veto unification for containers.**

- `src/network/serverpackethandler.cpp:768-795`: for `InventoryAction`s whose
  NODEMETA location is a Factuanti container, route the action through
  `factory_apply_container_player_action_locked` (1c) instead of the native
  `a->apply()`; on success rebuild the mirror and re-send inventory/formspec
  as today. Player/detached locations stay native until Increment 2.
- `src/factuanti/factory_bridge.cpp:1103` (`vetoInventoryAction`): the
  NODEMETA queries fold into the authority decision (one call decides and
  applies); keep fail-closed on null handle. `:1168` (`vetoCraftAction`)
  unchanged in Increment 1 (crafting is player-inventory scope → Increment
  2).

**1g. Tests and acceptance.**

- Rust (`factory_rust/src/sim/tests.rs`,
  `sim/persistence/recovery/tests.rs`, `types.rs` size asserts): container
  store rules (put/take/transfer/exhaust), CONTAINERS section
  encode/decode/overflow, recovery round-trip, POD size updates (Q6).
- C++ (`src/test/test_factuanti.cpp`): mirror rebuild idempotence, FFI
  fail-closed (null handle → refuse), `_locked` guard discipline (call
  without transaction → false), post-commit rebuild; rewire the existing
  `factory_sync_machine_inventories` seeding rows
  (`test_factuanti.cpp:481,625,1216,1249,1646,1728`;
  `test_factuanti_e2e.cpp:173,343,465,559,1368`) to seed the Rust store
  directly (batch ops or a test-only seed entry, following the
  `ffi.rs:8079` test-helper pattern).
- Tier-2 (`src/test/test_factuanti_e2e.cpp`,
  `src/test/factuanti_e2e_driver.cpp`): open a machine formspec, drag & drop
  items in/out (authority apply + mirror + client observation),
  chest-through-belt, restart persistence (content survives via
  `factuanti.db`; node-meta mirror rebuilt at load).
- Acceptance evidence: the real stock-client path (roadmap §2.5/§7.2).

### 11.2 Increment 2 — Player inventory

**2a. Rust player-inventory store.**

- New module `factory_rust/src/sim/player_inventory.rs`: per-player lists
  (`main`, `craft`, `craftpreview`, `wield` + detached locations), slots
  using the shared slot POD (with `wear` per Q6).
- Player identity: reuse the canonical player key already used by the
  guidance/ownership FFI (`ffi.rs:2417` area — "canonical player id").
- Persistence: new section `PLAYER_INVENTORIES` in `factuanti.db` (Q3
  default), `PlayerInventorySection` following the `sections.rs` pattern
  (version, canonical order by player key, `prevalidate_count`), wired into
  snapshot/restore + recovery.
- FFI family (fail-closed, `_locked` discipline):
  `factory_player_inventory_read_locked(handle, player_key, list_name,
  out_slots, cap) -> u32`;
  `factory_player_inventory_action_locked(handle, player_key, action_pod,
  out_result) -> bool` (move/put/take/drop/craft, field-scoped postimages);
  test-only seeding entry following the `ffi.rs:8079` pattern.

**2b. Player-action path rewire.**

- `src/network/serverpackethandler.cpp` (~`:589-800`): every
  `TOSERVER_INVENTORY_ACTION` (all locations: player, detached, nodemeta)
  routes through the Rust authority apply; the native `a->apply()` stops
  being the content authority (it may remain for prediction repair only).
  `vetoCraftAction`/`vetoInventoryAction` fold into the single authority
  decision.
- `src/inventorymanager.cpp`: `put()` decision logic removed; the Lua
  `player_inventory_Allow*/On*` callbacks (`:156-226`, `:734`, `:806`) lose
  gating (Q5 default: gating dies here; API dies in Increment 3).
- `RemotePlayer::inventory` becomes the transport mirror: rebuilt from Rust
  state after each committed action; `checkModified`/`setModified`
  (`src/remoteplayer.h:97`) fed by the Rust-side change flag so incremental
  send (protocol ≥ 38) keeps working.

**2c. Engine-internal mutation rewiring (builtin Lua paths are the real
mechanism — §3).**

- Q7 default (adapter approach): the Lua inventory API becomes a thin
  Rust-backed adapter — `InvRef::add_item`/`remove_item`/`set_stack`/
  `get_stack` (`src/script/lua_api/l_inventory.cpp:419-436` method table)
  and `ObjectRef::l_get_inventory`/`l_get_wielded_item`/`l_set_wielded_item`
  (`l_object.cpp:289,332,350`) read/write the Rust store through the 2a FFI.
  Builtins keep working unchanged until Increment 3.
  Affected builtin call sites (no Lua edits needed under the adapter):
  `builtin/game/item.lua:394-396` (pickup), `:423-429` (dig replacement),
  `:464-468` (dig drops), `:522-528` (tool wear via `ItemStack` API — wear
  rides the extended slot POD), `builtin/game/item_entity.lua` (ground
  merge stays entity-local; inventory transfer goes through the adapter),
  `builtin/game/chat.lua:776-808` (`/give`).
- `src/server.cpp:3867` (native `/giveme`): route through the Rust authority
  apply instead of `inv->addItem` directly.
- SAO paths: `src/server/player_sao.cpp:581-603` (`getInventory`,
  `getWieldedItem`, `setWieldedItem`) read/write the mirror; the mirror is
  the engine-facing view of the Rust store.
- Rollback: `src/rollback_interface.cpp:56-61` (`modify_inventory_stack`)
  applies through the Rust authority (rollback reconstructs owned state,
  never fights it).
- Item entities (dig drops → `__builtin:item`): spawning stays engine/Lua;
  the stack content transfers into the player inventory through the adapter
  on pickup.

**2d. Transport.**

- `Server::SendInventory` (`src/server.cpp:1990`): serialize from the
  mirror; keep the protocol-version branches (`:2007-2013`) and the
  `setModified` bookkeeping (`:2005-2006`).
- Prediction repair (`SendInventory(player, true)` on refusals,
  `serverpackethandler.cpp:782,795`) observes the just-committed Rust state
  (mirror rebuilt inside the commit cycle).

**2e. Representation boundary.**

- Slot POD: `ItemStack`/`SimItemStackPod` extended per Q6 (`wear: u16`;
  `meta` deferred or included — decision recorded here).
- Round-trip proofs: extend the `factory_item_*` FFI tests
  (`ffi.rs:946-1001`: `factory_item_name`, `factory_item_count`,
  `factory_item_id_space`, `factory_item_stack_max`) with wear/meta
  round-trip rows; C++↔Rust stack conversion reviewed at every FFI boundary
  (mirror rebuild, action apply, transfer results).
- `MACHINES_SECTION_VERSION` bump only if the machine slot format changes
  (Q6); fresh worlds, version-strict decoder, no migration.

**2f. Tests and acceptance.**

- Rust: player inventory rules (fit, stack max via `factory_item_stack_max`,
  F10 unlock locks, dig-preflight `inventory_fits`), section
  round-trips, recovery.
- C++: mirror rebuild, incremental-send consistency, SAO pickup/drop
  round-trips, `/giveme`, rollback, tool wear through the adapter.
- Tier-2: move/put/take/drop, craft (grid + preview), pickup, dig drops,
  wear, restart persistence. Acceptance: real stock-client path.

### 11.3 Increment 3 — Generic chat commands + Lua API removal

**3a. Generic chat command transport.**

Rust (`factory_rust/src/command.rs`):

- Mutation-capable handler variant: keep `CommandHandler = fn(&FactorySim,
  &str) -> CommandResponse` (`:48`) for read-only views; add
  `CommandHandlerMut = fn(&mut FactorySim, &CommandContext) ->
  CommandResponse`, where `CommandContext` carries the requesting player's
  canonical key (same keying as the guidance/ownership FFI) plus `peer_id`.
- Extend `CommandSpec` (`:54-58`) with a mutability flag (or handler-variant
  enum); `dispatch_command` stays the read-only entry, a new
  `dispatch_command_mut(envelope, ctx, sim) -> CommandResponse` serves
  mutating entries and runs **only** under an active `SimWriteTransaction`
  (same guard discipline as the `_locked` FFI family, `ffi.rs:1669-1688`).
- `CommandEnvelope.peer_id` goes live (drop `#[allow(dead_code)]`,
  `:29-31`); the envelope carries the requesting player's canonical key
  resolved C++-side (Server knows name ↔ peer id), keeping Rust free of a
  peer registry.
- `CommandResponse` (`:39-46`) gains `inventory_mutated: bool` +
  `affected_player: Option<String>` (canonical key) so C++ knows whom to
  rebuild mirrors for and re-send inventory after a mutating dispatch.
- Registry enumeration for the C++ dispatch table: `command_count() -> u32`
  + `command_name(i, buf, cap) -> u32` (static registry — plain readers,
  mirroring `factory_item_name`, `ffi.rs:946`); the priv query stays
  `factory_command_required_priv` (`ffi.rs:1782`).
- New FFI: `factory_dispatch_command_mut_locked(handle, command, args,
  player_key, user_data, callback) -> bool` — `write_transaction_active`
  guard, `catch_unwind`, fail-closed on null handle. The C++-defined
  `CommandResponseCallback` gains `mutated: u8` + `affected_player:
  *const c_char` parameters (in-fork ABI change; the callback is already
  fork-defined).
- Registry entries migrated in this step: `factuanti_tech` (existing,
  read-only, unchanged) and `giveme` (mutating, `required_priv:
  Some("give")` — unified with the builtin semantics `chat.lua:847`; the
  native bootstrap block used `"privs"` (`server.cpp:3850`) — the registry
  dispatcher runs before the script hook in every configuration, so it
  subsumes the bootstrap role and the `"privs"` gate is dropped; recorded
  as a deliberate semantics change). The `give` entry is added in 3b.

C++ (`src/server.cpp`, `Server::handleChat` `:3690`):

- Build the dispatch table at bridge init from registry enumeration
  (name → required priv → mutating flag).
- Replace the hand-written blocks — `/factuanti_tech` (`:3748-3788`) and
  `/giveme` (`:3817-3878`) — with one table-driven dispatcher, still before
  the script hook (native-before-Lua ordering preserved; comment
  `:3736-3741` updated): prefix match (exact or space/tab-terminated, same
  rule as `:3749-3750`), `checkPriv` with the declared priv (existing
  pattern `:3762`), then dispatch — read-only via `factory_dispatch_command`
  or mutating via `factory_dispatch_command_mut_locked` under `EnvAutoLock`
  + `SimWriteTransaction` (lock order environment first, Rust second,
  `persistence.h:47`; the `/giveme` block's `EnvAutoLock` `:3862` is the
  precedent).
- Response delivery: existing callback path → chat line (return path /
  `SendChatMessage`) + formspec (`showFormspec` with the v1 stamp, pattern
  `:3779-3787`); when `inventory_mutated`, rebuild the affected player's
  mirror + `SendInventory` (reusing the 2b repair path).
- Unregistered commands fall through to `m_script->on_chat_message`
  (`:3806`) unchanged — stock behavior preserved (builtin `chat.lua` keeps
  consuming unknown `/` commands; builtin untouched per `:3740`).
- `/guide` (`:3793-3808`, `sendGuideFormspec` `:4190`) stays hand-written
  in this increment — its formspec path is already Rust-state-driven;
  registry migration is an optional follow-up, not required scope.
- The `/giveme` shadowing note (`:3809-3815`) resolves itself: the registry
  dispatcher intercepts before the hook in every configuration.

Tests:

- Rust (`command.rs` tests): registry enumeration (count/names stable);
  mutating dispatch refuses without a write transaction; a `giveme` test
  handler mutates the player inventory store under a test sim; read-only
  dispatch still never mutates (keep `dispatch_does_not_mutate_the_sim`,
  `:142`); declared privs asserted (`COMMAND_HANDLERS` len/priv rows,
  extending `:189-195`).
- C++ (`src/test/test_factuanti.cpp`): table dispatch routes registered
  commands; unregistered falls through to the Lua hook; priv enforced
  before dispatch; mutating dispatch guard discipline (no transaction →
  refuse); response delivery + inventory re-send after mutation.
- Tier-2 (`src/test/factuanti_e2e_driver.cpp`): `/giveme` through the real
  client chat changes the observable inventory; `/factuanti_tech` rows
  unchanged.

**3b. Builtin re-implementation.**

- `/give`: delete the builtin handler (`builtin/game/chat.lua:776-828`) and
  its registration (`:830-842`); add the Rust registry entry `give`
  (mutating, `required_priv: Some("give")` matching `:833`) through the 3a
  transport. The handler parses `<name> <ItemString> [<count> [<wear>]]`
  (params string `:831`): resolves the target player by name, parses the
  item string through the Rust item registry (`ffi.rs:946-1001`:
  `factory_item_name`/`factory_item_id_space`; wear per Q6; meta-carrying
  strings refused with a typed message — deferred per Q6), applies through
  the player-inventory authority (2a FFI), and answers with chat lines
  mirroring `handle_give_command` semantics (`:780-827`: empty/unknown
  item, partial add, success). First mutating non-Factuanti consumer.
- `builtin/game/item.lua` pickup/replacement/drops/wear (`:394-396`,
  `:423-429`, `:464-468`, `:522-528`): native or Rust-backed handlers
  replacing the 2c adapter calls (Q7 default: adapters until here).
- `builtin/game/item_entity.lua`: ground-entity merge/visual logic stays
  Lua (entity-local); inventory transfer goes native/Rust.
- `builtin/game/detached_inventory.lua`: removed.
- Audit + adapt: `builtin/game/tests/test_moveaction.lua`, remaining
  builtin inventory users, `builtin_files.cpp` hash table (regenerate after
  builtin edits).

**3c. Remove bindings.**

- `src/script/lua_api/l_inventory.cpp`: delete the `InvRef` method table
  (`:419-436`: `is_empty`, `get_size`, `set_size`, `get_width`, `set_width`,
  `get_stack`, `set_stack`, `get_list`, `set_list`, `get_lists`, `set_lists`,
  `add_item`, `room_for_item`, `contains_item`, `remove_item`,
  `get_location`) and `ModApiInventory::l_get_inventory` (`:439+`); delete
  the module registration if the file becomes inventory-only.
- `src/script/lua_api/l_object.cpp`: remove `l_get_inventory` (`:289`),
  `l_get_wielded_item` (`:332`), `l_set_wielded_item` (`:350`) and any
  `set_inventory`-family methods.
- `src/script/lua_api/l_nodemeta.cpp`: remove `get_inventory`.
- `src/script/cpp_api/s_inventory.cpp/.h`: remove
  `detached_inventory_Allow*/On*` and the `player_inventory_*` dispatch
  (no longer called after 2b).
- `src/script/lua_api/l_item.cpp`: remove mutating `ItemStack` methods
  (`add_item`, `remove_item`, `set_stack`, `set_count`, `set_wear`,
  `add_wear`, `set_meta`, ...); keep pure readers only where a builtin still
  needs them (`get_name`, `get_count`, `get_free_space`, `get_stack_max`,
  `get_wear`, `get_meta`) — per-method decision recorded at execution.

**3d. Game fate.** Q2 decision; if removed: build registration, docs.

**3e. Tests.** Build without the Lua inventory API; `/give`, `/giveme`,
`/guide`, pickup, dig, wear, formspecs verified through the real client;
Tier-1/Tier-2 rows re-recorded where the interaction path changed; no
regressions.