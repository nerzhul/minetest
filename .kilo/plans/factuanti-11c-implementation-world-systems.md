# Factuanti — F20–F26 Design Guide: World Systems

**Status authority:** `factuanti-roadmap.md` §3–§5. This is a design reference, not an actionable
plan. Dated suite counts, “Current evidence” blocks and unexecuted-criterion statements below are
historical snapshots, not current status or a remaining-work list. Re-grep the source and execute
only the increments assigned by the roadmap.
**Scope:** F20–F25 below: oil-field biome/liquid nodes, pumping/finite oil/fluid safety/refining,
gangue terrain, geological scanner, abstract logistics and global weather. The F26 hydro section is
pending. Landed natural water liquids do not mean that F20 oil fields or F26 turbines have started.
**External constraints:** unmodified stock Luanti client, unchanged protocol/packet layouts and
idle game Lua are mandatory. Repository documentation stays English.
**Authority:** Rust owns all Factuanti rules, simulation and Factuanti save format. Stock C++
keeps engine security, native map/inventory/metadata storage, mapgen execution and stock
packets. Factuanti C++ is only a thin registration/event/canonical-snapshot/CAS/apply/packet
adapter. When Rust replaces a path, delete obsolete C++ hooks, classification tables, mirrors
and FFI and update call sites/tests in the same change. Add world migration only when saved IDs
or save layouts change; hook/FFI removal alone does not require one.

> **Status update (2027-01-01).** Per the roadmap feature register: natural water liquids are
> landed; **F20 oil-field biome/finite oil, F21 pumping/refining, F22 gangue terrain, F23
> geological scanner, F25 weather and F26 hydro are NOT started** (the F26 hydro section of
> this document is still pending). Landed around them since this guide's last update: the
> 2026-12-30 inventory migration (A1–A3), the sounds wave (S1–S5) and the remediation
> sessions 1–4 (persistence crash-safety + recovery hardening relevant to §0.4–§0.6 below,
> live `f11_chains` PASS 2027-01-01). Suites: Rust **549/549**, Catch2 `[factuanti]` 51 cases
> 42/9 + `[factuanti_e2e]` 19 cases 9/10. Status authority: `factuanti-roadmap.md` §3–§6;
> architecture backlog: `factuanti-architecture-remediation.md` §2.

---

## 0. Cross-cutting contracts (read before implementing any feature)

### 0.1 Current engine/content evidence and registration boundaries

1. **Registration order.** `Server::init()` currently creates `FactoryBridge`, calls
   `registerNodesFromRust`, `registerItemsFromRust`, `registerContentAliases` and
   `registerOreDeposits`, then resolves node cross-references and initializes mapgens.
   `EmergeManager::getWritableBiomeManager()` rejects late registration. Biome registration
   therefore belongs in the early registration block before `runNodeResolveCallbacks()` and
   `initMapgens()`.
2. **Stock mapgen only.** Rust supplies definitions; C++ registers them through stock
   `NodeDefManager`, `ItemDefManager`, `CraftDefManager`, `OreManager`, `BiomeManager` and
   obj-def APIs. **No unimplemented Rust mapgen-execution callback is assumed or proposed.**
   F15 owns planned authoritative `factory_rust/src/content/mapgen.rs` definitions and the thin
   declarative `src/factuanti/biome_registration.cpp/h` adapter; F20 extends those same files.
   They do not exist in the current tree and are not present-to-verify implementations.
3. **Internal node ABI.** `NodeDefPod` is mirrored in `factory_rust/src/types.rs` and
   `src/factuanti/node_registration.h`; `nodeRegisterCallback` converts it to
   `ContentFeatures`, with compiler-confirmed assertions in `src/test/test_factuanti.cpp`.
   Land F03 first, then append F20's liquid block after F03's final ordered fields; never insert
   competing field layouts independently. Rust keeps strings alive in `STRING_STORAGE`; C++
   copies them. Internal POD/FFI layouts are transitional and are deleted with their consumers.
4. **Liquid wire format.** `ContentFeatures::serialize` writes `liquid_type`, both alternative
   names, `liquid_viscosity`, `liquid_renewable`, `liquid_range`, `drowning` and `floodable` in
   the liquid block. `liquid_move_physics` is **not** a field in that block:
   `ContentFeatures::deSerialize` first derives it from `liquid_type != LIQUID_NONE` and defaults
   `move_resistance` to `liquid_viscosity`. Current `serialize` subsequently emits
   `move_resistance` and `liquid_move_physics` in the later “new attributes” tail (the ≥5.5.0-dev
   reads), so those explicit tail values overwrite the derived defaults when present. Do not claim
   either that the flag is in the liquid block or that current serialization never writes it.
   `NodeDefManager::resolveCrossrefs()` resolves alternative IDs from names. F20 uses this existing
   stock serialization and changes no packet layout.
5. **Engine liquid flow.** `ServerMap::transformLiquidsLocal` preserves sources, creates new
   sources only with at least two sources and `liquid_renewable`, and gates spreading with
   `max_node_level >= (LIQUID_LEVEL_MAX + 1 - range)`. F20 sets oil range/renewable to zero so
   engine flow cannot bypass finite native-metadata reservoirs. Water keeps normal engine flow.

### 0.2 Runtime authority, player-edit veto, generations and panic containment

6. **Current asynchronous hole.** `TickResults` in `factory_rust/src/sim/mod.rs` currently has a
   generation and snapshots, but Rayon workers push deltas directly into `delta_queue` and
   `poll_deltas` drains before `apply_results` checks generation. This is present-to-verify WIP,
   not a completed boundary. F04 must carry worker deltas inside generation-checked
   `TickResults`, publish results and deltas only for the current generation, discard stale pairs
   together and purge undrained older entries.
7. **Generation coverage is explicit, not imaginary.** Rust owns generation numbers. The adapter
   reports enumerated visible mutations: adapter-applied changes, packet-handler edits and
   `MapEditEvent`-dispatched edits, including `TOSERVER_INVENTORY_ACTION`. Engine-internal
   mapgen, liquid-transform, falling-node and LBM mutations may bypass those hooks; do not claim
   they are reported. Current-native CAS revalidation and block-load reconciliation are their
   safety net. Test a liquid/map mutation between hint and commit.
8. **Mandatory client inventory-edit veto.** For every client-originated edit to a Factuanti
   `nodemeta` inventory, `Server::handleCommand_InventoryAction` calls the planned typed
   `factory_inventory_edit_veto_locked` allow/deny query **beside `check_inv_access` and before
   `a->apply(...)`**. Collect the typed action outside locks, then use `EnvAutoLock` →
   `SimWriteTransaction` for current-native revalidation and the veto/apply sequence; no unlocked
   call to the `_locked` helper is permitted. C++ checks distance, privileges and protection; Rust
   checks item/list/unlock/metadata rules. Denial applies nothing, increments no counter and
   triggers normal prediction repair. If a newly discovered edit path cannot be intercepted, reject
   it for Factuanti lists rather than allowing an unvetted mutation. “Native-wins” applies only to
   edits that passed this veto and to native storage during ordinary recovery; an illegal edit is
   never applied and later reverted. Accepted player-only edits are native-wins inputs; if they
   intersect an in-flight batch, the same guard serializes them and the batch revalidates.
9. **Panic containment.** Release uses `panic = "unwind"`; every `extern "C"` entry catches
   unwinds and returns explicit errors. Wrap each Rayon worker body in `catch_unwind` plus an
   RAII guard that always resets `tick_in_progress` and permits. Poisoned locks and invalid
   handles return errors. Deliberate FFI and worker panics are tested; no panic crosses FFI and
   no neutral error return is reported as success. Current release-abort comments/configuration
   are old WIP to replace, not behavior to preserve.

### 0.3 Storage-of-record homes (roadmap §6.2, literal)

| Data class | Storage-of-record and ordinary recovery |
|---|---|
| Map nodes, terrain and engine liquids | Engine map save. Rust supplies definitions/view models; engine-internal changes use CAS and block-load reconciliation. |
| Player inventories | Engine player save. Factuanti interactions require the pre-apply Rust veto; accepted edits are native-wins inputs. |
| Machine/chest native inventories | Engine map/metadata save. Rust owns transfer/production rules and derived mirrors, not a second inventory authority. Native values win ordinary recovery. |
| **Finite ore/oil remaining counters in node metadata** | **Engine map/metadata save. Rust owns extraction/purity rules and derived caches only. Native metadata wins ordinary recovery; no second counter is persisted in the Rust snapshot/journal.** |
| Chest configuration in nodemeta | Engine map/metadata save. Rust rebuilds its mirror from native config. |
| Physical sorter/merger/splitter configuration | Engine map/metadata save (native nodemeta). Rust rebuilds derived configuration views; there is no second configuration authority. |
| Machine progress, belts and physical sorter/merger/splitter buffers in transit, power/fluid simulation, progression, statistics, weather override, reactor/rocket state and `next_intent_id` | Rust `<world>/factuanti_sim.dat` snapshot plus `<world>/factuanti_journal.log`, restored from the latest valid committed snapshot plus committed deltas. Physical logistics configuration remains native nodemeta; only its in-transit items live here. |
| Derived connectivity, network IDs, mirror caches and adapter high-water marks | No independent home. Rebuild after load; never authoritative. |

Native-wins applies to **all** native-stored inventories and finite counters during ordinary
recovery, not only player edits. Rust-only work since the last committed snapshot may be lost,
but an ambiguous native/Rust mismatch is never guessed: follow journal recovery or quarantine.
Absent required ore/oil fields remain `Uninitialized` for read-only views; initialized zero is
valid exhaustion, while partial or contradictory present fields are corrupt. For **ores**, the
first approved F16 normal inspection or drill/manual extraction initializes from deterministic
content/seed/position in one locked F08 batch: inspection does not decrement, extraction initializes
and decrements atomically. For **oil**, v1 has no inspection initializer; only the first approved
F21 pump extraction initializes and decrements in one atomic postimage. Every refusal initializes
nothing. Scanners and block-load mirror rebuilds never initialize and report no authoritative amount
for absent fields.

### 0.4 Canonical native pre/postimages and journal records

10. **Native store and hash scope.** A native store is the smallest independently
    saveable/reloadable engine unit touched by a batch. Canonical forms are field-scoped and
    versioned; SHA-256 covers logical fields, never compressed file bytes:
    - **Map block:** key = block position; every node content ID, `param1`, `param2`; all
      gameplay-relevant node metadata key-values; inventory list names, slot indices, item IDs,
      counts and item metadata. Exclude lighting banks, timestamps, compression and unrelated
      entities.
    - **Player:** key = player ID; only touched inventory lists, slots, item IDs, counts and item
      metadata. Exclude position, breath, timestamps and other volatile fields. Apply/recovery
      writes only these canonical fields, never a whole stale player file.
11. **Journal entry.** Every production, extraction or transfer batch that changes native
    Factuanti state together with authoritative Rust state records canonical preimages/
    postimages and their SHA-256 hashes, monotonically increasing `batch_id`, generation, a
    complete Rust poststate delta sufficient to reconstruct every touched Rust class from the
    previous committed snapshot, and `next_intent_id`. Rust-only batches use the same prepared/
    commit records with an empty touched-native set. Journal images are temporary recovery data,
    **not** a second inventory or deposit-counter authority. A prepared record is capped at
    8 MiB; prepared plus commit marker, including headers, is at most 8 MiB. Split larger work
    before preparation.

### 0.5 One adapter transaction per drained batch

12. **Collect mutation hints outside locks.** Hints for a native-mutating batch are collected outside
    `EnvAutoLock` and the Rust simulation lock; the 50 ms group window never holds those locks while
    collecting. Read-only query snapshots such as F23 are not mutation batches and follow their own
    bounded consistency rules below rather than permission for unlocked live map access. The
    initial bound is **256 operations or 8 MiB of journal data, whichever comes first**. The 256
    value is a correctness-test cap, not a production throughput target; production may tune it
    within the byte cap and 50 ms window.
13. **Use one transaction per drained batch, not per machine/offer/intent.** Acquire
    `EnvAutoLock` first, then construct the **landed** non-copyable `SimWriteTransaction`
    (owner-thread write guard; see `factuanti-09-ffi-reference.md`), which acquires the Rust simulation
    lock second. Hold that one scope through baseline verification, dry-run/prepare, apply/save,
    actual-result reporting, commit and mirror/generation synchronization; destruction releases the
    Rust lock and then `EnvAutoLock` in reverse order. Require a mutable transaction reference at
    every locked helper entry point. The guard covers native source reads, capacity dry-run,
    prepare, mutation, pre-commit readback, commit and mirror/generation sync, so holding only the
    env lock or separate FFI lock/unlock calls is never considered atomic.
    The canonical planned boundary names are `NativeBatchAdapter` for canonical snapshot/CAS/apply/
    save and `factory_batch_prepare_locked`, `factory_batch_commit_locked` and
    `factory_batch_recover_locked` for the batch state machine. Actual transfer results use
    `factory_transfer_result_locked` **inside** `factory_batch_commit_locked`; full native mirror
    reconciliation uses `factory_sync_machine_inventories_locked` in that same scope; the client
    veto is `factory_inventory_edit_veto_locked`. These are target interfaces shared with 11a/11b,
    not permission to invent feature-specific unlocked calls, a second transaction or a second
    generation owner. Before `prepared`, an error return destroys an uncommitted guard after no
    batch mutation (any baseline flush is an ordinary durable save). After `prepared`, the guard
    marks the batch read-only and invokes or awaits §0.6 recovery; its destructor never discards
    the record or improvises a rollback. Panic/error paths use the same state machine and the
    separate worker-permit RAII reset in fact 9.
    1. **Durable baseline:** compare each touched store's live canonical hash with the adapter's
       recorded last-durable hash. Skip flush only when equal. Otherwise durably save that store,
       including accepted unsaved edits, and reload or otherwise verify durable canonical
       contents. Capture preimage hashes before any batch mutation. A crash before `prepared`
       needs no batch recovery; ordinary engine save semantics apply.
    2. **Dry-run and prepare:** against the same locked snapshot, revalidate every hint
       individually and compute the complete actual poststate, including expected
       refused/held outcomes. Sequential dry-run updates to the temporary poststate are what
       prevent multiple pumps/transfers from spending the same native counter or stack twice.
       Atomically persist `prepared` with baseline images/hashes, the complete touched Rust delta
       and `next_intent_id`. Validation failure before this durable write leaves the previous
       committed state untouched.
    3. **Field-scoped apply and durable native saves:** apply exactly the validated postimages
       under the same locks. Production uses one grouped durable transaction **per database** per
       batch: one for all touched map blocks and, when touched, one for player stores. Map and
       player databases are distinct; cross-database atomicity is not assumed. Acknowledge an
       engine save only after its durable write succeeds. Read back and verify every actual result
       and canonical postimage hash **before** commit; any mismatch follows fact 14.
    4. **Commit and close:** only after every touched native postimage is durable and verified,
       `factory_batch_commit_locked` atomically persists `committed` for the same `batch_id`,
       referencing the prepared Rust delta by hash and repeating `next_intent_id`; the caller must
       not append a second record. Only after that durable success does the same helper apply the
       prepared Rust delta to in-memory state, synchronize derived mirrors from verified native
       readback through `factory_sync_machine_inventories_locked`, encode actual transfer results
       through `factory_transfer_result_locked` when present, close generation once when required,
       and return actual results for stock-packet publication. The caller performs no second
       Rust-delta, mirror or generation close and releases the locks only after publication. If the
       durable commit append fails or is uncertain, do not mutate in-memory state or publish results;
       leave `prepared` and enter read-only recovery. A post-commit close failure also enters
       read-only mode and recovers from the committed record rather than blindly appending again.
       Result publication is session-only: a crash after commit but before publication is handled by
       recovery/full-native sync, never a side queue.
14. **Failure semantics.** Expected `NoInput`/`OutputFull`/`NoFluid` and per-entry transfer
    refusals are computed poststate outcomes; one expected refusal does not erase unrelated valid
    operations. `NoInput` resets progress to 0. `OutputFull`/`NoFluid` hold progress exactly at
    `recipe.time_ticks` without consuming inputs/fluids. Never clamp, truncate or partially apply
    a cycle. A mismatch **before** the durable `prepared` write rejects the whole batch with no
    mutation. Any mismatch **after** `prepared`, adapter failure or uncertain durability stops all
    mutation, leaves the record `prepared` and enters read-only mode; §0.6 then applies the roadmap
    §5.3 roll-forward/quarantine table. There is no aborted branch and no ad-hoc per-entry or
    whole-batch rollback.
15. **Unresolved work.** At most one unresolved `prepared` record may exist. Startup recovery
    finishes before new mutations, and the single lock scope excludes later batches while one is
    unresolved. Milestone, admin and shutdown close immediately. There is no aborted branch after
    `prepared`.

### 0.6 Recovery, retention, checkpoint and performance (roadmap §6.3 literally)

16. **Start read-only.** Run the planned `factory_batch_recover_locked` recovery boundary before new
    mutations, loading durable native stores plus the newest valid Rust snapshot/journal.
    - **No unresolved prepared:** load the latest valid committed snapshot, apply committed
      journal deltas and load native stores. Native stores win their classes; Rust save wins
      Rust-only classes; rebuild derived state. Current native contents may differ from old
      journal postimages after later valid play. **Never roll native state back to a historical
      committed postimage.**
    - **Prepared, no valid commit for that `batch_id`:** compare every touched durable native
      store's canonical hash with prepared preimage/postimage hashes:

      | Durable stores | Required recovery action |
      |---|---|
      | Every store matches preimage | Write every postimage, durably save all touched stores, then commit. |
      | Every store matches postimage | Native apply is already durable; persist only the committed record. |
      | Mixed preimage/postimage | Roll forward only preimage-matching stores; leave postimage-matching stores unchanged, durably save, then commit. |
      | Any store matches neither or is unreadable | Quarantine the whole world read-only. Never overwrite, clamp or guess. |

      After roll-forward, verify every touched store against its postimage hash. Recovery commits
      go through `factory_batch_commit_locked` in recovery mode: before invoking it, recovery
      rechecks that no valid committed record exists for that `batch_id`; the helper verifies
      readback and appends the missing `committed` record itself with the same Rust poststate and
      `next_intent_id`. The recovery caller never appends separately. Repeating recovery after an
      uncertain commit is idempotent because each store is accepted only as an exact preimage or
      postimage.
    - **Valid committed record:** it proves all native postimages were durable before commit.
      Use current native state (native-wins) and Rust state reconstructed from the latest valid
      snapshot plus committed deltas. Do not repair native stores from the old postimage, and do
      not invoke the commit helper or append/close that record again.
17. **Backup and corruption.** Try primary snapshot/journal, then a backup only when its recorded
    native baseline still matches durable native stores **and no newer valid committed journal
    delta exists**. Otherwise quarantine; falling back could erase newer Rust-only state. If
    neither is valid, or a prepared store matches neither image, enter read-only quarantine.
    Never start fresh, empty progression or clamp counts over a corrupt/newer save. Only a
    legitimate new world with neither primary nor backup starts fresh.
18. **Bounded production retention.** `<world>/factuanti_sim.dat` holds the current snapshot plus
    at most one backup, each ≤32 MiB at target scale. `<world>/factuanti_journal.log` is ≤16 MiB
    including headers/commit markers. A prepared+commit pair is ≤8 MiB. Checkpoint when **total
    journal bytes** reach 8 MiB or at the 60-second close, synchronously after one batch commits
    and before the next prepare; the next prepare waits for compaction. Truncate only after the
    new snapshot is durable, and only through that snapshot ID. Never discard a prepared record
    before commit or quarantine. Total Factuanti persistence is at most 80 MiB excluding native
    engine saves. Exceeding a cap stops mutation read-only rather than truncating state.
19. **Bring-up versus production.** Single-file rewrite/full-store-fsync/per-store-fsync logic is
    correctness bring-up only; a correctness-test single-file layout enforces the equivalent of
    two 32 MiB snapshots plus two 8 MiB records. Production requires an append-only checksummed
    prepared/commit journal with periodic atomic snapshot compaction, per-database grouped
    saves, and durable-hash baseline-flush skipping. Rust writes the snapshot and journal directly
    with bounded little-endian serialization, checksums, atomic snapshot replacement and durable
    journal appends. C++ supplies the world path, canonical native-store snapshots and durable
    engine-save coordination; it does not own a second Factuanti save format. These changes must
    preserve the recovery table exactly.
20. **Measure, do not assume.** Targets are at most 20 ordinary durable batch commits/s, ordinary
    p95 <10 ms, checkpoint/compaction p95 <50 ms reported separately, and no persistence-induced
    tick >50 ms (checkpoint time counts). The 32 MiB snapshot cap must be measured with 50K
    machines, 20K belts, 5K power nodes and 2K fluid nodes. Actual operation rate/active fraction
    must be measured; theoretical machine-cycle rates and microbenchmarks are not scale evidence.
    Missing a budget or cap fails scale acceptance rather than weakening recovery.
21. **Mandatory crash matrix.** Test after baseline flush, after prepare, during each native
    database save, before and after commit, during checkpoint/truncation and during recovery
    itself, for machine-to-machine transfers, player extraction, deposit decrement/output,
    milestone delivery, landfill map+player mutation, logistics replay/next-ID recovery, weather
    override and restart. Also inject the interval after commit but before result publication and
    prove full-native recovery without a side queue. Recovery must never duplicate items; work not
    covered by a valid journal is explicitly reported, never silently reconstructed.

### 0.7 Command ownership and privilege contract (roadmap §6.5, exact)

22. **F02 supplies only the generic thin engine command/auth/packet adapter.** Each feature owns
    its Rust command handler. There is no F17 dispatcher prerequisite and no F10/F17 ownership
    cycle. C++ checks `Server::checkPriv()` and emits stock packets; Rust owns parsing,
    cooldowns, diagnostics and view models.

    | Command | Owner | Required access | Behavior |
    |---|---|---|---|
    | `/factuanti_tech` | F10 | Every player | Read-only world/team milestone and unlock formspec. |
    | `/factuanti_scan` | F23 | Every player possessing `factuanti:geological_scanner` in the main inventory | Bounded read-only scan, sharing item cooldown; wielding is required only for item use. |
    | `/factuanti_stats` | F17 | `factuanti_admin` | Bounded production/network statistics; no mutation. |
    | `/factuanti_logistics` | F24 | `factuanti_admin` | Read-only logistic diagnostics; never accepts arbitrary transfers. |
    | `/factuanti_weather auto` | F25 | `factuanti_admin` | Cancel override and resume deterministic weather. |
    | `/factuanti_weather <state> [duration_s]` | F25 | `factuanti_admin` | Set Clear/Overcast/Rain/Storm; default 300 s, allowed 1–3600 s, mandatory persisted expiry. |
    | `/factuanti_give` | F17 | `factuanti_admin` | Administrative item grant with explicit full-inventory leftover handling. |
    | `/factuanti_teleport` | F17 | `factuanti_admin` | Administrative teleport through existing player-position synchronization. |

    F17 owns **only** stats/give/teleport and lands in **wave 3**, before F19. F10 owns tech;
    F23 owns scan; F24 owns logistics; F25 owns weather. F23/F24/F25 use F02 directly. Admin
    commands are not survival progression. `factuanti_admin` is provisioned by the operator in
    `auth.txt` or equivalent SQLite auth tables. Do not depend on stock Lua `/grant` while game
    Lua is idle, and do not add a Lua shim or second auth database.

### 0.8 Transitional content/simulation interfaces

23. F03 owns the unified Rust item registry, stable explicit IDs, stack limits and any required
    saved-ID migration; positional/`len()`-derived IDs are forbidden and existing published IDs
    do not move. Internal Rust recipes use vectors. F11 lands wave-1 item recipes and the
    `FluidRequirement` format; a 4×4 FFI payload is transitional only while an adapter requires
    it. F21 owns the wave-2 type-safe fluid-network API; fluid-consuming F11 recipes follow in
    wave 3. F12 owns the shared transfer path in wave 3; F24 follows it. `next_intent_id` is one
    shared Rust-owned completed watermark written by every committed batch: F12/F24 alone issue IDs
    and advance that watermark at commit using the shared F12-owned canonical high-water rules
    (guide 11b §0.4), which F24 consumes unchanged, and every other
    feature repeats the current durable value without resetting or independently allocating it.
    The session allocation high-water is never independently persisted. F14 consumes F21/F25 in
    wave 3 and is not their prerequisite.
24. Transitional assignments are `DeltaType::MinerExtractRequest = 10`,
    `DeltaType::TransferIntent = 11`, next unassigned delta type 12, `MachineType::Inserter = 10`,
    `MachineType::Reactor = 11`, `FluidNodeType::Valve = 6`, `FluidNodeType::FuelFiller = 7` and
    logical `PowerNodeType::Wind = 5`. Existing power/fluid enum values remain unchanged; F25's
    target `WeatherState` values are new. These are not external compatibility requirements; delete obsolete PODs, mirrors, assertions and FFI with
    their consumers and update `factuanti-09-ffi-reference.md` to what actually exists.

---

## F20 — Native oil-field biome and complete water/oil liquid node registration

### Objective and non-goals

Objective: Rust defines the oil-field biome and water/oil content; thin C++ adapters register
those definitions through **stock** `NodeDefManager` and `BiomeManager` APIs. Native mapgen turns
mapgen water into oil in the defined noise region, and stock clients render complete source and
flowing liquid nodes through existing nodedef serialization.

Non-goals: no custom mapgen or imaginary Rust mapgen-execution callback; no protocol/client
change; no Lua; no extraction/reservoir rules (F21); no parallel biome registration path; no
liquid items obtainable by players; no C++ biome tuning/rule copy.

**Fixed decisions:** native `Biome` `c_water`/`c_water_top` adaptation; flat tests enable
`lakes` and `hills`; source+flowing nodes and liquid fields follow F03's final internal POD
layout; liquid definitions skip `ITEM_NODE` and placement prediction; oil has range zero and is
non-renewable so only F21's approved native-metadata transactions change finite quantity.

### Current evidence (verified; dirty WIP is present-to-verify)

- `Biome` (`src/mapgen/mg_biome.h`) exposes `c_top`, `c_filler`, `c_stone`, `c_water_top`,
  `c_water`, `c_river_water`, `c_riverbed`, `c_dust`, `c_cave_liquid`, `c_dungeon*`, depth,
  position, heat, humidity, vertical-blend and weight fields. `Biome::resolveNodeNames()` reads
  the nodename backlog in that order; cave liquid has a separate list size.
- `BiomeManager::create(BIOMETYPE_NORMAL)`, `add()` and `nodedef->pendNodeResolve(b)` are the
  stock registration sequence. `BiomeGenOriginal::calcBiomeFromNoise` selects from heat/
  humidity noise, bounds, vertical blend and weight.
- `MapgenBasic::generateBiomes()` replaces scanned `c_water_source` with `c_water_top` near the
  surface or `c_water` below it; rivers use `c_river_water` separately.
- `MapgenFlat::makeChunk` runs terrain, then `MG_BIOMES` noise/`generateBiomes()`, ores and final
  `updateLiquid`. Flat flags are `lakes`, `hills`, `caverns`; default flags include biomes/ores.
  The game currently selects `mg_name = flat`.
- `factuanti:water_source` and `factuanti:river_water_source` currently exist with
  `NodeDrawType::Liquid`, but `NodeDefPod` has no liquid fields, so C++ leaves
  `liquid_type = LIQUID_NONE`. No flowing-water or oil nodes exist.
- `nodeRegisterCallback` currently auto-registers every node as an `ITEM_NODE` with placement
  prediction and a hardcoded stack limit. F03/F04 replace that limit through the unified
  registry; F20 adds the liquid exclusion. `drop_item_id = 0` or placement rejection alone is
  insufficient because the item would still exist.
- `registerContentAliases` already maps `mapgen_water_source` to `factuanti:water_source` and
  `mapgen_river_water_source` to `factuanti:river_water_source`.
- No `content/mapgen.rs` or `src/factuanti/biome_registration.cpp/h` exists currently. F15 must
  supply the authoritative definitions and thin declarative adapter before F20 extends them.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/content/mapgen.rs` | **new F15-owned definitions** | Authoritative Rust `BiomeDef` and defaults; F20 adds `factuanti:oil_field`; no C++ tuning copy or gameplay biome POD |
| `factory_rust/src/types.rs` | `NodeDefPod`, `TileDefPod`, `NodeDrawType` | Append liquid fields after F03's final ordered fields |
| `factory_rust/src/nodes.rs` | `get_node_definitions()`, `get_item_definitions()` | Complete water/river entries; add flowing water and oil source/flowing nodes; mark all six non-item liquids and exclude them from plain item definitions |
| `src/factuanti/node_registration.h/.cpp` | `NodeDefPod`, `nodeRegisterCallback` | Mirror/copy liquid fields; skip `ITEM_NODE` and placement prediction for liquids |
| `src/factuanti/biome_registration.cpp/h` | F15-owned thin declarative adapter | Register Rust definitions with stock `BiomeManager`; F20 extends the same adapter, with no mapgen callback or C++ rules |
| `src/server.cpp` | `Server::init()` | F15 wiring invokes the shared adapter before mapgen initialization; F20 adds no independent wiring |
| `src/test/test_factuanti.cpp` | registration/emerge tests | Compiler-confirmed node POD layout, adapter resolution, liquid-item absence and real emerge tests |
| `games/factuanti/textures/` | media inputs | Add/verify flowing-water and oil textures through existing media registration |
| test-world `map_meta.txt` | `mgflat_spflags` | `mgflat_spflags = lakes, hills`; keep general `mg_flags` biomes/ores enabled |

### Data / ABI changes

Append these **internal registration** fields to both `NodeDefPod` mirrors **after F03's completed
layout**; compiler-confirm sizes/offsets and delete them with any replaced consumer. Their order is
not the client wire order. `param_type_2` uses the real engine values `CPT2_NONE = 0`,
`CPT2_FLOWINGLIQUID = 2` and `CPT2_FACEDIR = 3`; existing belts keep FACEDIR while flowing liquids
use FLOWINGLIQUID. Existing ordinary nodes default to pointable=true, diggable=true,
buildable_to=false and param2=NONE so this addition does not silently change them.

```c
uint8_t  param_type_2;
bool     pointable;                 // adapter maps false to POINTABLE_NOT, true to POINTABLE
bool     diggable;
bool     buildable_to;
uint8_t  liquid_type;               // 0=None, 1=Flowing, 2=Source
const char *liquid_alternative_flowing;
const char *liquid_alternative_source;
uint8_t  liquid_viscosity;
uint8_t  liquid_renewable;
uint8_t  liquid_range;
uint8_t  drowning;
uint8_t  floodable;
uint8_t  move_resistance;           // later new-attributes tail, not liquid block
uint8_t  liquid_move_physics;       // later new-attributes tail; derived default on read
```

| Node | drawtype | type | flowing alternative | source alternative | viscosity | renewable | range |
|---|---|---|---|---|---:|---:|---:|
| `factuanti:water_source` | Liquid | Source | `factuanti:water_flowing` | self | 1 | 1 | 8 |
| `factuanti:water_flowing` | FlowingLiquid | Flowing | self | `factuanti:water_source` | 1 | 1 | 8 |
| `factuanti:river_water_source` | Liquid | Source | `factuanti:river_water_flowing` | self | 1 | 1 | 2 |
| `factuanti:river_water_flowing` | FlowingLiquid | Flowing | self | `factuanti:river_water_source` | 1 | 1 | 2 |
| `factuanti:oil_source` | Liquid | Source | `factuanti:oil_flowing` | self | 6 | **0** | **0** |
| `factuanti:oil_flowing` | FlowingLiquid | Flowing | self | `factuanti:oil_source` | 6 | 0 | 0 |

| Node kind | param2 | move_resistance | drowning | floodable | liquid_move_physics |
|---|---|---:|---:|---:|---:|
| Water/river source | NONE | 1 | 1 | 0 | 1 |
| Water/river flowing | FLOWINGLIQUID | 1 | 1 | 0 | 1 |
| Oil source | NONE | 6 | 0 | 0 | 1 |
| Oil flowing | FLOWINGLIQUID | 6 | 0 | 0 | 1 |

All six are non-walkable, light-propagating, non-ground-content, non-pointable, non-diggable,
buildable-to and non-obtainable. `floodable=false` avoids the engine-documented liquid-node
flooding problem. Validate viscosity/move resistance in 0..=7, range in 0..=8 and boolean POD
values as 0/1. Flowing oil exists for complete cross-reference resolution; range zero prevents
ordinary engine creation. The adapter copies fields mechanically and leaves alternative `_id`
fields to `resolveCrossrefs()`; current stock serialization independently emits the liquid block
followed by the later move-resistance/liquid-move-physics tail.

The Rust `factuanti:oil_field` `BiomeDef` fixes this exact nodename backlog:

1. `c_top = factuanti:sand`
2. `c_filler = factuanti:stone`
3. `c_stone = factuanti:stone`
4. `c_water_top = factuanti:oil_source`
5. `c_water = factuanti:oil_source`
6. `c_river_water = factuanti:river_water_source`
7. `c_riverbed = factuanti:sand`
8. `c_dust = ignore`
9. `c_cave_liquid = [ignore]` (list size 1)
10. `c_dungeon = ignore`, `c_dungeon_alt = ignore`, `c_dungeon_stair = ignore`

It also fixes `depth_top = 2`, `depth_filler = 3`, `depth_water_top = 0`, `heat_point = 80`,
`humidity_point = 0`, `weight = 0.4` (labeled tuning values), full XZ bounds supplied by the
engine generation limit, and Y bounds -64..128 covering the test water level. The thin adapter
range-checks conversions and copies these values into stock `Biome`/`m_nodenames`/
`m_nnlistsizes`; it owns no defaults and invokes no Rust mapgen-execution callback.

### Implementation steps

1. Land F03, then append the liquid block after its final POD fields in both mirrors; update
   assertions from compiler output and fix mirrors rather than silencing them.
2. Add and validate the six Rust node definitions: names, drawtypes, alternatives, non-item flags
   and liquid values must all resolve before registration.
3. In `nodeRegisterCallback`, copy param2, interaction, liquid-block and trailing-attribute fields
   mechanically, including the explicit boolean-to-`PointabilityType` mapping. Register each node
   but skip `ITEM_NODE` and `node_placement_prediction` for liquids; also exclude all six names
   from `registerItemsFromRust` and plain item definitions so a second path cannot recreate an
   obtainable liquid item. Do not set alternative `_id` fields or add a second serialization path.
4. Add `factuanti:oil_field` to F15's `content/mapgen.rs`. Extend the same declarative
   `biome_registration.cpp/h` adapter to register it through stock `BiomeManager` before
   `initMapgens()`. Add no C++ biome parameters, gameplay POD, custom mapgen or Rust execution
   callback.
5. Add/verify textures through the existing media path; never duplicate a present texture.
6. Configure flat test worlds with `mgflat_spflags = lakes, hills`; keep biomes/ores enabled.
7. Run Rust content tests, C++ registration/adapter tests and real fixed-seed emerge tests.
   Existing chunks are not retroactively rewritten; F15 owns any required saved-content/world
   migration and regeneration tests.
8. If a replacement removes an internal registration POD/FFI consumer, delete that consumer,
   mirror, assertion and call sites in the same change and rerun stock-client registration tests.

### Tests

- **Rust:** all liquid definitions round-trip; source/flowing drawtypes, param2, interaction flags
  and alternatives agree; referenced names exist; all six are absent from `get_item_definitions()`
  and non-obtainable; oil is non-renewable/range-zero and water renewable. Validate every viscosity/resistance/range/boolean
  bound. The oil `BiomeDef` validates its complete backlog/list size/bounds and leaves F15 defaults
  unchanged.
- **C++ adapter/integration (not yet run):**
  1. Compiler-confirmed ordered F03+F20 node POD layout and real enum values for NONE/FLOWINGLIQUID/
     FACEDIR and pointability mapping.
  2. After registration, aliases, node resolution and `resolveCrossrefs()`, all six liquids and
     every alternative ID match Rust. Actual `ContentFeatures` also match param2, pointable,
     diggable, buildable_to, floodable, drowning, move_resistance and liquid_move_physics.
  3. `IItemDefManager::isKnown(name)` is false and `getAll()` contains no entry for all six liquid
     names; none has placement prediction. Ordinary placeable nodes still register exactly one item
     and belts retain FACEDIR.
  4. Stock serialize/deserialize fixtures cover current and legacy protocol versions: liquid-block
     fields round-trip, a tail-absent read derives liquid movement from `liquid_type` and resistance
     from viscosity, and current tail values overwrite those defaults without any layout change.
  5. Oil biome `c_water`/`c_water_top` resolve to `oil_source`; count increases by exactly one;
     index 0/F15 defaults are untouched; no legacy C++ biome rule table exists.
  6. Real fixed-seed flat emerge with lakes/hills produces identical golden oil/water positions
     across two runs. Direct Rust content calls are not acceptance substitutes.
- **Stock-client acceptance (F09, not yet run):** an unmodified client renders oil/water lakes,
  sees water level over time while oil remains still during the labeled 10-minute soak, and finds
  no liquid item in creative inventory or administrative give output. No client/media/protocol
  errors occur.

### Edge cases, security, persistence, bandwidth

- **Shore artifact:** `generateBiomes()` tracks `water_above` using the water alias. Oil is not
  that alias, so columns below oil lakes can retain stone instead of expected top/filler. Verify
  visually; do not hide it with C++ gameplay rules.
- **Rivers/existing chunks:** rivers remain water; flat generates no river water in the fixture.
  Existing chunks change only through F15's explicit tested regeneration/migration path.
- **Security:** mapgen/media registration is server-side; Rust validation fails closed on unknown
  names, invalid ranges or duplicate registration.
- **Persistence:** definitions register at startup; generated nodes/liquids persist in the engine
  map save. Finite oil counters belong to F21's native metadata store, not an F20 Rust save.
- **Bandwidth:** existing nodedef synchronization carries new content at join; no per-tick F20
  traffic or new packet exists.

### Dependencies

- Roadmap register: **F01, F03, F15**.
- **F03:** unified registry/stable IDs/stack limits and the ordered internal content layout.
- **F15:** authoritative `content/mapgen.rs`, thin stock `BiomeManager` adapter, wiring,
  migration and real emerge fixture.
- **F01:** real placement/prediction for ordinary content; liquids intentionally have no item.
- **F21:** consumes the resulting nodes/fields and is not an F20 prerequisite.

### Done criteria

- [ ] Rust owns all six liquid definitions and the oil `BiomeDef`; C++ is only a thin stock
      registration adapter and contains no mapgen callback or biome rules.
- [ ] Ordered F03+F20 POD assertions pass; six liquids/alternative IDs, param2, interaction and
      movement fields resolve; stock current/legacy serialization fixtures pass; no liquid
      `ITEM_NODE`, plain item definition or placement prediction exists.
- [ ] Oil biome extends F15's definitions/adapter and resolves both water slots to `oil_source`.
- [ ] Real flat emerge generates deterministic oil and water lakes; executed soak shows no oil
      spread/renewal and water levels out.
- [ ] Required textures decode/render; any saved-content migration is explicit and tested.
- [ ] Stock-client acceptance passes with no protocol change and Lua idle.

## F21 — Source-aware pumping, finite oil, type-safe fluid networks, refining

### Objective and non-goals

Objective: Rust owns source-aware pumping, extraction rules, fluid-network safety, refining and
progress. Finite oil remaining counters live in **native node metadata as the storage-of-record**;
Rust keeps derived views/caches only. Thin C++ adapters supply canonical native snapshots,
compare-and-swap/apply and durable-save coordination with actual results. The refinery first
turns CrudeOil fluid into `rocket_fuel_barrel` items (slice 1), then produces a separate Fuel
network through directional ports (slice 2), and boiler/turbine migrate to those ports (slice 3).

Non-goals: no engine-side oil flow (F20 fixes range zero); no per-player fluid networks; no
rocket consumption (F19); no pump target filter in v1; no second Rust oil counter; no C++ pump
classification, reservoir decrements, refining rules or gameplay batch driver; no per-machine
transaction sequence.

**Fixed decisions:**
- Native `oil_remaining` metadata wins ordinary recovery. Rust owns extraction/purity rules and
  derived caches; the Rust snapshot/journal never persists a second oil counter. Journal
  pre/postimages are temporary recovery data, not another reservoir authority.
- Hints are collected outside locks. One drained pump/refinery batch uses one `EnvAutoLock` →
  **`SimWriteTransaction`** (Rust-lock) transaction following §0.5: durable baseline, individual dry-run
  revalidation, complete poststate prepare, field-scoped apply/grouped durable save, pre-commit
  readback, actual-result commit and batch-close mirror/generation sync.
- Rust classifies source snapshots through content definitions. Zero sources or multiple
  distinct source types refuses that hint; exactly one distinct type permits extraction.
- Physical 6-connectivity defines one component. Type starts `None`, pins on first accepted
  fluid and refuses different-type injection. Empty members do not split it. Removed nodes or an
  explicit connectivity break split it; F14 later supplies real closed valves. Reset to `None`
  only when every member is empty.
- Directional endpoints are `(BlockPos, FluidPort)`: front = input, opposite = output, other
  faces attach nothing. `FluidNodeType::FuelFiller = 7`; F14 owns real `Valve = 6` in wave 3.
  The obtainable `factuanti:fuel_filler` node-backed item receives an explicit frozen F03 unified
  ID from 300 upward; no parallel allocator or implicit positional ID is introduced.
- Exhaustion becomes `factuanti:stone` only in a Rust-approved native postimage.
- F08 snapshot+journal persistence and crash recovery land in the same change. Obsolete C++
  hooks/mirrors/FFI and their call sites/tests are removed with the Rust replacement.

### Current evidence (verified; dirty WIP is present-to-verify)

- `factory_rust/src/sim/fluid.rs` defines `FluidType { None=0, Water=1, Steam=2, CrudeOil=3,
  Fuel=4 }`, `FluidNodeType { Pipe=0, Pump=1, Tank=2, Boiler=3, Turbine=4, Refinery=5 }`,
  `PUMP_RATE = 5`, `TANK_CAPACITY = 1000` and `EQUALIZE_STEP = 10`. CrudeOil/Fuel are reserved.
- `FluidGridManager::tick()` currently adds pump-rate water without world interaction.
  `FluidNetwork::recompute()` chooses a type from encountered non-empty nodes and
  `equalize_networks()` can move different types in one component. These rule paths are
  superseded, not behavior to preserve.
- `FactorySim::tick_fluids` calls `fluid_grid.tick`; `tick_boilers` currently moves water to
  steam inside one node. Slice 3 removes that mixing path.
- `factuanti:refinery` currently has `group_factory_machine = 1`, `group_factory_fluid = 0`,
  `has_inventory = true` and 2+2 list sizes, so the current fluid group branch does not register
  it. Current `Server::onMapEditEvent` also classifies fluid/power nodes by node-name substrings
  and assigns C++ type/production values; that table is a removal target.
- The item recipe `crude_oil_barrel → rocket_fuel_barrel` exists, but the input barrel has no
  legitimate source. Current `sim/recipe.rs` still has fixed 2+2 item slots and no
  `FluidRequirement`; F11's wave-1 vector item recipes and `FluidRequirement` format are target
  interfaces, not completed integration.
- `FluidStatePayload` in `sim/delta.rs` currently carries only `fluid_type` and `fill_percent`;
  `SimDelta::fluid_state_change` has no port.
- `FactoryBridge::applyMinerOreDepletion` currently contains C++ mirror-depletion game logic.
  It is **current-but-superseded by F07's Rust extraction interface**. The native metadata
  counter remains the storage-of-record; the C++ decision hook/duplicate mirror path is removed
  and approved postimages are applied only by the thin adapter. F21 must not copy that hook or
  create a second Rust counter.
- `FactoryHandle` locks its simulation mutex per FFI call, and the current worker delta queue is
  not generation-safe (§0.2). F04's batch/write/generation boundary is mandatory first.
- Item IDs are sparse (gangue = 260, oil/fuel items = 90/91). F03's unified registry and real
  stack limits are required for native barrel output and later logistics.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/sim/fluid.rs` | `FluidGridManager`, `FluidNetwork`, `FluidNode`, `tick`, `recompute`, `equalize_networks`, `rebuild_all_networks` | Rust source classification, type-pin components, pump/refine dry-run rules, derived oil views and port endpoints; remove infinite-water/type-mixing paths; no authoritative oil counter |
| `factory_rust/src/sim/deposits.rs` | **planned F07-owned interface** | Canonical `OreIdentity` and native deposit/metadata snapshots, derived-cache reconciliation and extraction interface consumed for oil; no second counter |
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `tick_fluids`, `tick_boilers`, `request_tick`, `TickResults`, actual F04 locked batch boundary | Generation-checked hints, complete batch poststate, actual-result commit/recovery, Rust fluid/progress delta and batch-close generation/sync |
| `factory_rust/src/sim/recipe.rs` | F11 `Recipe`, `FluidRequirement` | Consume wave-1 vector item recipes and fluid requirements; add no competing format |
| `factory_rust/src/sim/delta.rs` | `FluidStatePayload`, `SimDelta::fluid_state_change`, typed batch messages | Add logical port data inside generation-checked results; remove superseded payloads with consumers |
| `factory_rust/src/nodes.rs` | refinery/boiler/turbine/pump/fuel-filler definitions | Rust-owned fluid/source/port/power kinds and inventory metadata; add `factuanti:fuel_filler` |
| `factory_rust/src/content/recipes.rs` | refinery recipes | Use F11 `FluidRequirement`; mark/remove the active legacy item-input execution path without adding an unrelated world migration |
| `factory_rust/src/ffi.rs` | actual locked batch adapter calls only | Expose only typed snapshot/command/actual-result calls still consumed; delete obsolete pump/refine POD and mirror paths |
| `src/factuanti/factory_bridge.h/.cpp` | **planned thin `NativeBatchAdapter`** and canonical deposit/metadata snapshot helpers | Canonical pre/postimages, expected-hash CAS, field-scoped apply, actual results and durable-save coordination; no pump/refinery gameplay rule drivers |
| `src/server.cpp` | `AsyncRunStep`, `onMapEditEvent` | Forward typed tick/map events and engine security context; remove old name classification and superseded depletion hooks |
| `src/network/serverpackethandler.cpp` | `handleCommand_InventoryAction` | Apply the mandatory typed Rust allow/deny beside `check_inv_access` before every client `a->apply(...)` |
| `src/test/test_factuanti.cpp` | adapter/journal tests | Real map/metadata/inventory CAS, conservation, post-prepare stop/recovery, generation and registration tests |

### Data / ABI changes

These are **new logical Rust/adapter types**, not claims about existing PODs. Temporary internal
mirrors are compiler-confirmed and deleted with their C++ consumers.

```rust
struct NativeDepositSnapshot {
    pos: BlockPos,
    node_id: u16,
    native_revision: u64,
    canonical_preimage_sha256: [u8; 32],
    oil_type: Option<FluidType>,       // native metadata storage-of-record
    oil_max: Option<u32>,              // native metadata storage-of-record
    oil_remaining: Option<u32>,        // native metadata storage-of-record
}
struct PumpPostimage {
    source_pos: BlockPos,
    accepted: u16,                     // chosen by Rust during batch dry-run
    new_remaining: Option<u32>,        // approved native metadata postimage
    replacement_node: Option<u16>,     // stone only when Rust computes zero
    expected_preimage_sha256: [u8; 32],
}
struct BatchResult {
    batch_id: u64,
    generation: u64,
    operation_results: Vec<OperationResult>,
    next_intent_id: u64,               // repeated in prepared and committed records
    resulting_generation: u64,
}
enum OperationResult {
    Pump {
        pump_pos: BlockPos,
        source_pos: Option<BlockPos>,
        fluid_type: FluidType,
        accepted: u16,
        status: OperationStatus,
    },
    Refine {
        machine_pos: BlockPos,
        output_item: Option<u16>,
        output_count: u16,
        status: OperationStatus,
    },
}
enum OperationStatus {
    Applied, NoSource, MixedSources, TypeConflict, NoCapacity,
    NoInput, NoFluid, OutputFull, NoPower, Stale, Invalid,
}
```

The adapter never chooses fluid, amount or replacement node and never independently decrements a
counter. It compares the expected canonical hash/revision, applies only approved field-scoped
postimages and returns actual results. If an engine store has no native revision counter, the
logical revision is zero and the canonical SHA-256 preimage is the sole CAS token; no engine
revision API is invented. Unexpected partial application follows §0.5: stop mutation, leave
`prepared` and enter exact roll-forward/quarantine recovery, never an improvised per-offer
rollback.

**Native reservoir rules:**

- `oil_type`, `oil_max` and `oil_remaining` are native node-metadata fields and the ordinary
  recovery authority. Initial amount (10 000 units/source) and crude-per-barrel rate are labeled
  tuning values.
- If metadata is absent, Rust may derive a deterministic candidate from content + world seed +
  position **only inside the locked F08 first-extraction dry-run**. It is attempt-local,
  non-authoritative and unpersisted, never a read-only preview, ordinary-recovery value or
  subsequent-extraction authority. Every refusal discards the candidate and initializes nothing.
  The first approved F21 pump extraction writes the initial native fields and
  `remaining = max - accepted` with the output postimage in the same atomic batch. V1 has no F16
  oil inspection initializer. Block-load reconciliation reads native metadata and rebuilds derived
  Rust views; it does not silently write a second counter.
- Scanner paths never initialize or decrement these fields. Journal images containing old/new
  counter values exist only for crash recovery and never become a second Rust snapshot/journal
  storage home.

**Ports and messages:**

- Logical endpoint key = `(BlockPos, FluidPort)`, `None = 0`, `Input = 1`, `Output = 2`.
  Pipes/tanks/pumps use `None`; refinery/filler/boiler/turbine use explicit endpoint faces. BFS
  never traverses through a machine to another face.
- `FluidNodeType` becomes `Pipe=0, Pump=1, Tank=2, Boiler=3, Turbine=4, Refinery=5`,
  `Valve=6` (F14), `FuelFiller=7`.
- While `FluidStateChange` remains transitional, `FluidStatePayload` and its mirror gain `port`,
  and `SimDelta::fluid_state_change` carries `(pos, port, fluid_type, fill_percent)` inside
  generation-checked `TickResults`. Compiler-confirm any temporary layout and delete it with the
  consumer.
- Port-specific **Rust view keys** are `(BlockPos, FluidPort)` and are used by `ui/formspec.rs` and
  generation-checked fluid messages. Rust snapshot+journal owns port types/volumes. Do **not** create
  `fluid_in_type`, `fluid_in_level`, `fluid_out_type` or `fluid_out_level` nodemeta mirrors: roadmap
  §5.1 assigns fluid simulation to Rust and derived caches no independent home. If dirty WIP already
  contains such keys, F08 migrates any authoritative values into the Rust fluid snapshot and removes
  the native mirror through guarded reconciliation. C++ formspec adapters only format Rust view
  values and interpret no fluid rules.

### Implementation steps

1. **Replace classification with typed Rust content.** Add fluid/source/port/power kind data to
   Rust node definitions and set `CPT2_FACEDIR` on refinery/filler/boiler/turbine while preserving
   the existing belt FACEDIR mapping. Front is the face defined by the existing param2/
   `BeltDirection` convention and opposite is its existing `opposite()` face. `onMapEditEvent`
   forwards node name, position, param2 and native revision as typed input; Rust resolves content
   and updates derived registries. Remove old
   substring-classification tables and duplicate C++ production values in the same change. Add
   refinery fluid registration data while retaining machine inventory/formspec data, and add the
   fuel filler through the same content path with its explicit F03 300+ node-backed item ID.
2. **Implement native-metadata reservoir reconciliation.** Consume F07's canonical deposit
   snapshot/interface for oil source identity and native counters. On block load, read native
   metadata and rebuild derived Rust views using explicit revisions; native values win ordinary
   recovery. Keep absent metadata marked uninitialized until the first approved extraction batch.
   Do not add `oil_remaining` to the Rust snapshot schema. Add migration only if saved IDs or
   layouts change; deleting a C++ hook alone requires call-site/test updates, not world
   migration.
3. **Implement the Rust single-component rule.** Rebuild by 6-connectivity over traversable
   nodes. Removed nodes/explicit closed edges break components; empty members do not. Ported
   machines join only through declared endpoint faces. Pin on first accepted fluid, refuse
   different-type injection, equalize only compatible volume and reset to `None` only when all
   members are empty. Expose the closed-edge interface for F14's real valve in wave 3; F21 tests
   it with removed nodes or a synthetic closed edge and does not depend on F14.
4. **Batch pump hints through the §0.5 transaction:**
   1. Collect due pump hints outside locks from generation-checked Rust results. Split at 256
      operations or 8 MiB, whichever comes first; never access the real map in the Rayon worker.
   2. Acquire `EnvAutoLock`, then construct the §0.5 `SimWriteTransaction` (which acquires the Rust lock) and establish
      canonical map-block durable baselines. The thin adapter captures each candidate pump's six
      neighbour node IDs, native revisions and canonical metadata preimages through guard-locked
      helpers. C++ does not classify them.
   3. During one locked dry-run, Rust maps IDs/names through content definitions. Zero sources or
      multiple distinct types produces an expected refusal. One type selects the first source in
      the exact order **+X, −X, +Y, −Y, +Z, −Z** (the current `NEIGHBOR_OFFSETS` order). Water
      requests `min(PUMP_RATE, compatible_network_capacity)`; oil requests
      `min(PUMP_RATE, effective_remaining, compatible_network_capacity)`. `effective_remaining` is
      the native counter, or only during the atomic first-initialization dry-run the explicitly
      labeled deterministic initial preview; a zero capacity/amount is an expected refusal and
      initializes nothing. Apply each accepted hint to the **temporary computed poststate** before
      validating the next, so N pumps cannot spend the same native remaining units or network
      capacity twice. Expected refusals change nothing.
   4. Rust prepares one durable record through `factory_batch_prepare_locked`, containing canonical
      map-block pre/postimages, the complete touched Rust fluid delta and current durable completed
      `next_intent_id`.
      For oil, the approved postimage
      contains the final native `oil_remaining` after all accepted hints; at zero Rust alone marks
      `factuanti:stone` replacement and metadata removal. Water needs no finite-counter postimage.
   5. The adapter compares expected hashes/revisions, applies only approved field-scoped map/
      metadata postimages and durably saves all touched map blocks in one grouped map-database
      transaction. It returns actual per-hint results and resulting revisions.
   6. Only after all required postimages are durable does `factory_batch_commit_locked` persist the
      matching committed record with the same `batch_id`, Rust-delta hash and `next_intent_id`, then
      apply only the actual prepared Rust results, update derived fluid views, reconcile full native
      mirrors through `factory_sync_machine_inventories_locked`, close generation once when required
      and return actual results. The caller performs no second delta/mirror/generation close. An
      entirely no-mutation batch does not bump generation.
   7. Any unexpected post-prepare mismatch/adapter failure stops all mutation, leaves `prepared`
      and enters read-only §0.6 recovery. Recovery rolls forward exact preimage-matching stores or
      quarantines ambiguous state; there is no aborted branch or partial per-pump rollback.
5. **Land refinery slice 1 (CrudeOil fluid → `rocket_fuel_barrel`) in the same batch model.**
   Remove the active legacy item-input execution path and old C++ refinery drivers; do not add a
   world migration solely for hook/FFI removal. If saved recipe IDs/layouts change, F08 supplies
   the required conservation migration. These general refinery recipe cycles use the shared Rust
   `RecipeCycleOperation` implementation of `BatchOperation` named by 11a/11b; pump/reservoir and
   fluid-network operations keep their own codecs through the same outer helpers. For each drained
   machine batch:
   1. Collect hints outside locks and establish canonical native inventory/map baselines under
      the single lock scope.
   2. Rust dry-run revalidates every machine against current native snapshots: recipe progress,
      F11 `FluidRequirement`, CrudeOil component type/volume, power and complete output capacity
      using F03 `stack_max_of`, summing repeated output item IDs. Worker progress is only a hint.
   3. Expected `NoInput` resets progress; `NoFluid`/`OutputFull` holds completed progress without
      consumption. These outcomes are part of the computed poststate and do not consume crude.
   4. Rust prepares exact approved native inventory postimages plus the complete Rust
      fluid/progress delta and `next_intent_id` through `factory_batch_prepare_locked`. The adapter
      CAS-revalidates expected
      stacks/revisions/capacity, applies only those postimages and durably saves touched map
      blocks as one grouped map-database transaction. C++ selects no recipe, fluid amount or
      output item.
   5. After durable readback, `factory_batch_commit_locked` persists the matching commit, applies
      the exact prepared crude-deduction/output/progress delta for accepted cycles and no consumption
      for expected refusals, reconciles full native inventories through
      `factory_sync_machine_inventories_locked`, closes generation once when required and returns
      actual results; the caller performs no second close. Normal destination limits are reported
      outcomes, not silent truncation. Unexpected post-prepare failure stops mutation and leaves
      `prepared` for §0.6 roll-forward/quarantine recovery. Crude is never consumed without actual
      producible output, and nothing is clamped or partially applied at the batch boundary.
6. **Land slice 2 (Fuel fluid + filler).** Rust defines refinery front=input/opposite=output and
   produces Fuel only into the output component, which pins to Fuel on first production. Add
   `factuanti:fuel_filler` (`FuelFiller = 7`) with a Fuel input port and the same batch
   prepare/CAS/actual-result protocol to produce `rocket_fuel_barrel`. Input and output components
   are always distinct; one undirected node never holds both networks.
7. **Land required slice 3 (boiler/turbine ports).** Rust `tick_boilers` consumes water from the
   boiler input component and coal through approved native inventory results, then pushes steam
   to the separate output component. The turbine consumes steam only from its input port and
   injects EU through Rust power rules. Migrate typed registration, any saved IDs/layouts, formspec
   view models and Rust snapshot/journal state together; native map/inventory stores remain native
   and no native fluid-view keys are created. Delete the old same-node mixing path. Use F04's actual
   locked batch preparation/commit/recovery boundary and post-result native sync; add no
   boiler-specific C++ cycle engine or parallel unlocked FFI names.
8. **Rust view models, thin presentation and player-edit veto.** `ui/formspec.rs` builds pump
   source/refusal status, per-port levels, refinery/filler progress and power state. C++ applies
   F02 distance/version/security checks and emits only resulting stock formspec/HUD/inventory
   updates. Every client-originated Factuanti inventory edit passes the typed Rust allow/deny
   beside `check_inv_access` before `a->apply(...)`; unvetted paths reject Factuanti lists.
9. **Persist and remove in the same change.** Rust snapshot+journal stores authoritative fluid
   volumes/types, refinery/filler progress and ported boiler/turbine state. Native map blocks,
   inventories and finite oil counters remain engine-saved stores of record. Pump/machine membership,
   connectivity, network IDs and view caches rebuild from native map/block load and restored Rust
   fluid state; no derived pump-registration or native fluid-view mirror is persisted. Execute the §0.6 recovery rules and the
   fact-21 crash matrix, including a liquid/map mutation between hint and commit. Remove superseded C++
   hooks, mirrors, classification tables and temporary FFI/POD paths, update all call sites/tests
   and make `factuanti-09-ffi-reference.md` describe only what remains.

### Tests

- **Rust tests:**
  1. Direct water/oil connection forms one component; first fluid pins it and second-type
     injection is refused without volume change.
  2. Removed nodes/synthetic closed edges split components that can pin different types; empty
     members do not split; real closed-valve integration belongs to F14 in wave 3.
  3. Fully drained components reset to `None`; partially filled components never reset.
  4. Zero/mixed source neighbourhoods refuse; one distinct type selects deterministically; water
     needs no finite-counter record.
  5. Type/capacity conflicts refuse; compatible water and oil hints inject exact dry-run amounts
     capped by both `PUMP_RATE` and remaining network capacity, with zero capacity refusing without
     mutation. Three pumps against a native 12-unit oil counter never extract more than 12 in one or
     repeated batches, and an absent-counter initialization preview is never spent twice.
  6. Absent metadata remains marked uninitialized until an approved batch; refused hints write
     nothing; native metadata wins restore and the Rust snapshot contains no second oil counter.
  7. Refinery dry-run/commit consumes exact crude only after actual full output success;
     OutputFull/NoFluid hold progress and NoInput resets it. Unexpected post-prepare failure leaves
     the exact prepared Rust delta for roll-forward commit or quarantine, never an aborted branch.
  8. Front/back/side port rules keep crude/Fuel and boiler water/steam components separate.
  9. Journal recovery covers all-pre, all-post, mixed pre/post and neither/unreadable stores;
     valid committed records never roll newer native state back; backup without matching baseline
     or with a newer valid delta is rejected. A legacy-native-key fixture has any `fluid_in_*`/
     `fluid_out_*` mirrors migrated/removed and never restored as authority; port-keyed Rust view
     models rebuild from the restored fluid sample, with no derived pump registry or native fluid
     cache saved.
- **C++ adapter/integration tests (not yet run):**
  1. Compiler-confirm every temporary layout still consumed; no assertion is hand-edited to pass.
  2. Real `ServerMap` batches with two pumps and a native 12-unit metadata counter decrement only
     actual accepted amounts and replace the source with stone exactly once at zero. Real water
     requests also stop at compatible network capacity and never overfill or mutate on zero capacity.
  3. Inject expected refusals, an unexpected pre-prepare revision mismatch, and post-prepare
     apply/stone-replacement failures. Expected refusals preserve unrelated valid operations; the
     unexpected pre-prepare mismatch rejects the whole batch with no mutation and leaves the previous
     committed state untouched. Unexpected post-prepare failure stops under one lock scope and enters
     recovery: all-pre stores roll forward, mixed stores update only preimage matches,
     neither/unreadable stores quarantine, and no path double-bumps generation.
  4. Expected refinery output-full leaves that cycle's crude/progress/native inventories unchanged
     without erasing unrelated valid operations; an unexpected pre-prepare revision mismatch rejects
     the whole batch with no mutation. Exact-fit output succeeds. Injected post-apply failure leaves
     `prepared`; recovery verifies exact native postimages and commits the same Rust delta or
     quarantines, with no partial crude deduction or barrel output.
  5. Real refinery placement registers typed endpoints exactly once despite the current fluid-
     group gap; old substring classification and `applyMinerOreDepletion` decision paths are
     absent after replacement.
  6. Engine-internal liquid/map mutation between hint and commit is caught by current-native CAS;
     block-load reconciliation rebuilds derived views without creating a second counter or saving a
     pump/network/native-fluid mirror. A legacy-native-key fixture has those keys absent after
     migration; no native fluid keys are created when none existed.
  7. Crash tests occur after baseline, prepare, each map/player database save, before/after commit,
     checkpoint/truncation and during recovery. Mixed stores roll forward only preimage stores;
     neither/unreadable stores quarantine read-only.
  8. Concurrent tick/poll cannot interleave inside the `SimWriteTransaction` scope; a helper called
     without its mutable guard proof is rejected, and separate env-only locking is not accepted as
     atomic. Owner misuse, deliberate FFI/Rayon panics, poisoned locks and invalid handles return
     explicit errors and reset worker permits through RAII.
- **Stock-client acceptance (F09, not yet run):** with an unmodified client, pump beside an oil
  lake, connect pipes and a powered refinery, and observe barrels in the output formspec. The lake
  shrinks only by accepted amounts and exhausted positions become stone; a second pump cannot
  duplicate oil; water into a crude component is refused with Rust status text. Complete the Fuel/
  filler and boiler/turbine port scenarios, then repeat with a real closed valve when F14 lands.
  Restart and crash-recovery runs preserve native counters, Rust fluid/progress state and items
  without duplication.

### Edge cases, security, persistence, bandwidth

- **Multi-pump safety:** sequential dry-run updates to one temporary poststate plus final canonical
  CAS prevent double spending; there is no per-pump lock transaction or independent counter.
- **Chunk unload:** unavailable neighbour snapshots produce expected refusal without mutation;
  later block-load reconciliation rebuilds derived views from native state.
- **Metadata writes:** only approved F21 batches initialize/update native oil counters. F23 scans
  are read-only and never initialize them.
- **Exhaustion:** Rust computes zero and approves stone in the prepared postimage; adapter events
  return as typed inputs and cannot create a second depletion path.
- **Security:** C++ retains engine distance/privilege/protection and the mandatory pre-apply
  inventory veto; Rust revalidates every game rule. Clients cannot submit pump/refine commands or
  success results; operation/byte caps bound each batch.
- **Persistence:** native counters/inventories/map are engine stores of record; Rust fluid/
  progress state uses snapshot+journal. Recovery follows §0.6 exactly, including mixed-database
  roll-forward and read-only quarantine for ambiguous state.
- **Bandwidth:** emit fluid/view updates only when logical type, port, fill percent or pin state
  changes; cap formspec/HUD refresh rates. Internal hints/journal records never appear on the
  client wire.

### Dependencies

- Roadmap register: **F02, F04, F07, F08, F11 `FluidRequirement`, F20**; F03 is also required for
  unified item IDs/stack limits.
- **F20:** source nodes and non-spreading oil liquid definitions.
- **F07:** canonical Rust deposit identity/extraction interface and native-metadata reconciliation;
  the old C++ decision hook is superseded, not reused.
- **F04:** batch write/generation boundary, real stack limits, generic native actual results and
  the chest/container foundation.
- **F08:** snapshot+journal persistence, recovery and migration in the same change.
- **F11:** wave-1 vector item recipes and `FluidRequirement`; F21 owns the wave-2 type-safe fluid
  API, and fluid-consuming F11 recipes follow in wave 3.
- **F02:** formspec/command security and the generic engine adapter.
- **F14 is a wave-3 consumer, not a dependency.** It supplies real valves/power configuration
  after F21/F25. F19 consumes resulting barrels; F24 can move them after F12.

### Done criteria

- [ ] Native node metadata is the sole oil-remaining storage-of-record; Rust owns extraction rules
      and derived views only, and no second Rust counter exists in snapshot/journal state.
- [ ] Rust owns source classification, type pins, refining, progress and authoritative port state;
      no C++ gameplay counter, classification table, pump/refinery driver or native fluid-view
      authority remains.
- [ ] Every pump/refinery batch uses one env-lock/Rust-lock transaction with durable baseline,
      individual dry-run, complete prepared poststate, field-scoped grouped apply, actual-result
      commit and batch-close generation/mirror sync.
- [ ] Multi-pump conservation, expected-refusal, post-prepare stop/roll-forward/quarantine,
      revision mismatch, engine-internal mutation and guard/panic tests pass on Rust fakes and real
      adapters when run; no aborted branch or partial committed batch exists.
- [ ] Slice 1 produces barrels from CrudeOil with complete capacity validation; slice 2 Fuel/
      filler and slice 3 boiler/turbine ports pass. F21's removed-node/synthetic-closed-edge tests
      pass; real-valve integration is an F14 consumer criterion, not an F21 dependency.
- [ ] Snapshot+journal all-pre/all-post/mixed/neither recovery, backup, checkpoint/truncation and
      restart tests pass in the same change; no persistence exception exists.
- [ ] Stock-client acceptance passes with no protocol change and Lua idle.

## F22 — Gangue-based terrain engineering

### Objective and non-goals

Objective: purification-supplied gangue becomes useful construction content. Rust owns recipes,
landfill target selection, build-rule revalidation and exact item conservation in
`sim/terrain.rs`. Thin C++ adapters register ordinary nodes/items, forward `INTERACT_USE`, capture
canonical map/player snapshots and apply approved postimages with actual results.

Non-goals: no gameplay-heavy `landfill.cpp`; no Rust map access; no detached/owner-less
inventory; no new privilege; no liquid/solid terrain removal in v1; no custom client prediction or
packet; no recycling recipe in v1; no second Rust inventory or terrain authority.

**Fixed decisions:**
- `factuanti:gangue_gravel` and `factuanti:concrete` are ordinary placeable node-backed items with
  `drop_item_id = -1` (drop themselves). Their obtainable node-backed entries receive explicit,
  frozen F03 unified IDs **from 300 upward**; F03's unified `NodeDef.stack_max` remains the single
  limit source.
  The landfill tool and other new plain items also receive explicit collision-free F03 IDs. This
  guide does not create a parallel numeric allocator.
- Existing WIP plain item `factuanti:concrete = 32` must not remain as a duplicate. F03 assigns its
  node-backed unified ID from 300 upward and F08 migrates every save containing WIP ID 32,
  including inventories and recipe references, by stable name with count/metadata conservation.
- F11 vector recipes define **1 gangue → 1 gangue_gravel** in the purifier and **1 cement + 2
  gangue → 2 concrete** in the mixer (tunable balance counts). They fit the transitional 4-input/
  4-output boundary; the old fixed 2+2 format is not retained. The duplicate cement-only concrete
  route is superseded by the canonical gangue recipe during F11 content migration. Wave-2 recipes
  contain solid inputs; wave-3 F11 adds water through `FluidRequirement` after F21, not through a
  private F22 fluid path.
- The wielded item must be `factuanti:landfill_tool`. It stays wielded and is not consumed. Supply
  is counted only from **other slots of the player's `main` inventory**; the wielded slot is
  excluded even if a hostile swap puts gravel there.
- One use precomputes at most 128 air-only targets. If the full target set cannot be authorized or
  the full N-item supply is absent, the request places and consumes zero. N placed nodes consume
  exactly N gravel, never a clamped or partial amount.
- Normal `interact`, distance, build and protection rules apply to **every** target through the
  same F01/F02 ordinary-placement authorization path. There is no Factuanti-specific privilege.
- F08 is a registered dependency. Because map and player databases are distinct, landfill uses
  pre-mutation refusal before `prepared` and roadmap §6.3 roll-forward/quarantine after `prepared`,
  never an ad-hoc rollback.

### Current evidence (verified; dirty WIP is present-to-verify)

- `content/recipes.rs` purifier recipes produce `factuanti:gangue` as the sterile fraction of four
  raw items; `MachineType::Purifier = 9` implements that output. **F11/purification, not F21,
  supplies gangue.** The same file currently has fixed-array mixer recipes, including
  `1 cement + 2 gangue → 2 concrete` and an older cement-only route.
- `content/items.rs` currently defines plain `factuanti:gangue = 260` and plain
  `factuanti:concrete = 32`. No gravel node/item or landfill tool exists in the inspected content.
- `games/factuanti/textures/factuanti_item_gangue.png` **exists as an untracked 16×16 PNG**:
  present-to-verify WIP, not missing. Engine decode and stock-client rendering have not been run.
  `factuanti_item_concrete.png` is a tracked 16×16 RGB PNG. No gravel/landfill textures were found;
  those are planned additions requiring decode/render tests.
- Current `NodeDefPod` has `drop_item_id: i16` but **no `stack_max` field**; `ItemDefPod` has
  `stack_max: u32`, while `nodeRegisterCallback` currently hardcodes node-item `stack_max = 99`.
  Existing placeable content uses `drop_item_id = -1`. F03's unified plain/node-backed registry,
  real node-item limits and explicit 300+ assignments are not complete.
- `Server::handleCommand_Interact` performs player, wield-index, `interact`, distance and prediction
  checks before its action switch. Its `INTERACT_USE` branch currently tries Factuanti formspecs and
  then stock `item_OnUse`; there is no terrain transaction. Ordinary placement delegates to the
  engine/script placement path, so F22 must reuse F01's complete per-target build/protection
  authorization rather than assuming the initial checks protect a whole volume.
- `src/factuanti/machine_inventory.cpp` and native map/player saves are storage adapters, not terrain
  rule engines. No `sim/terrain.rs`, landfill adapter or landfill tests currently exist.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/content/node_defs.rs` | Existing F01 classification `NodeDef`; **planned F03-owned** `NodeItemRef` and content fields | Extend the registry with authoritative gravel/concrete definitions, explicit 300+ item references, stack limits, `drop_item_id = -1` and textures |
| `factory_rust/src/content/items.rs` | `GameItem`, `ItemRegistry` | Unified tool/plain entries and concrete ID migration; no duplicate concrete name/ID |
| `factory_rust/src/nodes.rs` | POD conversion only | Emit validated definitions; remove any competing hardcoded limit/drop mapping |
| `factory_rust/src/content/recipes.rs` | purifier/mixer recipe builders | Canonical vector recipes within 4×4; preserve purification as gangue supply; migrate/remove the superseded cement-only route |
| `factory_rust/src/sim/terrain.rs` | **new** `plan_landfill`, `validate_landfill`, `apply_to_poststate` | Rust-only target, authorization-input, supply and conservation rules |
| `factory_rust/src/sim/mod.rs` | `FactorySim` batch prepare/commit/recovery interfaces | Generation-checked hints, temporary poststate, actual results and batch-close sync |
| `src/network/serverpackethandler.cpp` | `Server::handleCommand_Interact`, `INTERACT_USE` | Thin typed event forwarding after engine security and before generic formspec/`item_OnUse`; prediction repair on refusal |
| `src/factuanti/factory_bridge.h/.cpp` | **planned thin `NativeBatchAdapter`** | Fixed-schema map/player snapshots, expected-hash CAS, field-scoped apply, grouped durable saves and actual results; no target/recipe/supply decisions |
| `src/server.cpp` | ordinary build authorization and stock chat/inventory/map sending | Reuse F01/F02 security and emit only actual approved view updates |
| `src/test/test_factuanti.cpp` | real map/player adapter cases | Registration, exact-N conservation, all-target authorization, mid-batch failure and cross-database recovery |

### Data / ABI changes

New logical Rust/adapter types; no client wire field and no claim that these types already exist:

```rust
struct MapBlockPos {
    x: i16, y: i16, z: i16,       // native map-block key, not a node position
}
struct LandfillHint {
    request_id: u64,             // session correlation only, not a TransferIntent
    player_key: String,          // stable engine player-record key, not a session peer ID
    pointed_under: BlockPos,
    pointed_above: BlockPos,
    wield_index: u16,
    hint_generation: u64,
}
struct LandfillPlan {
    request_id: u64,
    targets: Vec<BlockPos>,      // 1..=128, fixed order
    place_node_id: u16,          // F03 gravel node content ID
    consume_from_main: Vec<(u16, u16)>, // (slot, exact count), ascending slots
    map_preimage_sha256: Vec<(MapBlockPos, [u8; 32])>,
    player_preimage_sha256: [u8; 32],
}
struct LandfillResult {
    request_id: u64,
    status: LandfillStatus,
    placed: u16,
    consumed: u16,
}
enum LandfillStatus {
    Applied, InvalidTarget, Unloaded, BuildDenied, ProtectionDenied,
    Stale, InsufficientSupply, AdapterError,
}
```

Clients submit none of the target list, node ID, slot list or counts. `request_id` is disposable
session correlation and is not the F24 `intent_id`. Every status except `AdapterError` is an
expected refusal with `placed = consumed = 0` and no postimage. `AdapterError` is unexpected and
follows the post-prepare stop/recovery rule rather than being converted into a partial success.

**Fixed target algorithm:**
1. Require a node `PointedThing`; center = authoritative `pointed_above`. Revalidate the pointed
   pair, wielded tool, player position and generation under the batch locks.
2. Enumerate the 9×9×9 cube with Chebyshev radius 4 around the center. Do not emerge chunks. Any
   unloaded/`ignore` cell refuses the whole request because the candidate set is not fully known.
   Loaded non-air cells (liquid, solid or metadata-bearing) are **skipped, not targets and not a
   reason by themselves to refuse**; this is what allows landfill next to ordinary terrain. No
   non-air cell is ever mutated and no position outside the cube is read for targeting.
3. Sort loaded air candidates by Y ascending (bottom-up), then squared distance to center, then X,
   then Z. Take the first `min(candidate_count, 128)` as the target set. If N = 0, refuse. Under
   the batch lock, revalidate **every selected target**: it must still be loaded air, buildable-to
   and pass the ordinary build/protection path. Any selected-target failure refuses the whole
   request. Unselected candidates are not mutated and need no build authorization.
4. Count gravel in ascending non-wielded `main` slots. If supply < N, refuse all N. Otherwise
   build exact per-slot decrements totaling N and preserve every untouched field and remaining
   stack's item metadata. The tool stack/count and wield index remain unchanged.

### Implementation steps

1. **Land content through F03/F11.** Add the two node-backed entries and tool through the unified
   registry; assign and freeze explicit IDs, with node-backed IDs from 300 upward. Migrate WIP
   concrete ID 32 in F08. Add and decode-test gravel/tool textures; reuse the tracked concrete
   texture where appropriate and verify the untracked gangue PNG rather than duplicating it.
   Register ordinary placement/digging with `drop_item_id = -1`. Convert the two recipes to F11
   vectors and validate all names/counts/limits dynamically.
2. **Implement pure Rust planning in `sim/terrain.rs`.** Input is an immutable authoritative
   snapshot plus F01/F02 authorization results; output is `LandfillPlan` or an expected refusal.
   Unit-test the fixed ordering and exact supply before any C++ mutation exists. Rust never calls
   `Map`, `RemotePlayer` or inventory mutation APIs directly.
3. **Forward a thin `INTERACT_USE` hint.** In `handleCommand_Interact`, retain all existing engine
   checks. For a registered Factuanti tool, capture authoritative pointed positions, wield index,
   stable player-record key and generation; do not trust client-supplied volume data or a session
   peer ID as a persistence key. Run the same per-target
   build/protection authorization used by ordinary placement during locked revalidation. A
   Factuanti-tool denial returns without falling through to `item_OnUse`; repair prediction and
   send one bounded Rust-authored chat reason.
4. **Execute one §0.5 transaction per drained batch:**
   1. Collect hints outside locks. Count every target position plus each touched player inventory
      as operations when applying the 256-operation/8 MiB correctness bound; split before a request
      would exceed either cap. A maximum-size request therefore cannot hide 128 mutations behind
      one operation counter.
   2. Acquire `EnvAutoLock`, then construct the §0.5 `SimWriteTransaction` (which acquires the Rust lock). Establish
       durable canonical baselines for every touched map block and only the touched `main` slots of
       each player through guard-locked helpers. Skip a flush only when the live hash equals the
       recorded durable hash.
   3. Revalidate every hint against current native state and compute all plans against one
       temporary poststate. Sequential updates prevent two players/requests from spending the same
       stack twice. Complete every target and full-supply check **before `prepared` and before the
       first mutation**. Any expected refusal contributes zero postimages and does not erase other
       valid requests in the batch.
   4. Durably prepare canonical map-block and field-scoped player pre/postimages, the complete
       touched Rust delta (empty if terrain rules are stateless), `batch_id`, generation and
       `next_intent_id` through `factory_batch_prepare_locked`. The `NativeBatchAdapter` applies only
       approved node and player-slot fields, then uses one grouped durable transaction for all map
       blocks and a separate one for player stores.
   5. After every required postimage is durable, `factory_batch_commit_locked` persists the matching
       commit with the same Rust delta and `next_intent_id`, applies that delta, returns actual
       placed/consumed counts, synchronizes full native mirrors through
       `factory_sync_machine_inventories_locked` and closes generation once for the mutating batch.
       The caller publishes those actual results before releasing locks and performs no second
       delta/mirror/generation close.
5. **Apply pre-mutation refusal and roadmap §6.3 recovery.** An unexpected validation/CAS mismatch
   before `prepared` rejects the whole batch with no mutation; expected per-request refusals are
   computed zero-postimage outcomes. After `prepared`, any apply mismatch, save failure or
   uncertain durability stops all mutation, leaves the record `prepared` and enters read-only
   §0.6 recovery. Recovery rolls forward the exact complete poststate (including mixed map/player
   stores) or quarantines; no partially applied request is committed and no ad-hoc rollback or
   `aborted` branch exists.
6. **Emit actual stock feedback only.** Send approved node/inventory updates from native readback,
   keep the tool wielded and show actual `placed`/`consumed`. Refusals send no fabricated success
   and no partial inventory update. Adapter-generated `MapEditEvent`s return as typed hints but
   cannot create a second landfill path.
7. **Persist, migrate and delete together.** Native map nodes and player `main` stacks remain the
   stores of record; Rust saves no duplicate terrain/inventory mirror. F08 journal/recovery and
   concrete-ID migration land in this change. No legacy `landfill.cpp` is created; any superseded
   generic C++ hook or temporary FFI found during implementation is removed with call sites/tests.

### Tests

- **Rust tests:**
  1. Dynamic registry/recipe validation covers every new name, explicit ID, stack limit and vector
      input/output count; all are within 4×4 and no duplicate concrete entry remains.
  2. Fixed target ordering is bottom-up/distance/X/Z; radius-4 candidate reads are at most 729 and
      placements at most 128. Loaded liquid/solid/metadata cells are skipped without mutation;
      any unloaded/`ignore` cell or selected target that is no longer air/buildable/authorized
      refuses the whole request without partial output. A terrain-adjacent air candidate remains
      usable.
  3. N = 0, supply N−1 and any failed target authorization refuse with zero placement/consumption.
      Supply exactly N and N+1 succeed with exactly N consumed; one leftover remains in the N+1
      case. The wielded slot is excluded and tool count/wield index never change.
  4. Two requests sharing one supply stack are sequentially dry-run against one poststate and can
      never consume more than its actual count. Slot decrements preserve unrelated item metadata.
  5. Recovery-model tests cover all-pre, all-post, mixed map/post + player/pre and reverse mixed
      states, neither/unreadable stores, repeated recovery and valid committed records followed by
      newer native play.
- **C++ adapter/integration tests (not yet run):**
  1. Real registration proves both nodes place/dig as themselves, actual stack limits match Rust,
      concrete ID 32 migrates without loss and liquid nodes still have no obtainable item.
  2. A real map/player batch places exactly N and consumes exactly N from non-wielded `main` slots;
      N−1 supply and one protected target change no node or item.
  3. Inject an unexpected pre-prepare validation/CAS mismatch and expected per-request refusals,
      then post-prepare failures after each individual target apply, after the map-database save,
      after the player-database save, and before/after commit. The pre-prepare mismatch rejects the
      whole batch with no mutation and leaves the previous committed state untouched; expected
      refusals contribute zero postimages only for their affected requests. Every post-prepare run
      ends either with the exact complete committed poststate or read-only quarantine—never a
      partial committed request.
  4. Mixed recovery rolls forward only preimage-matching stores and verifies all post hashes;
      repeating recovery does not place/consume twice. A store matching neither image quarantines.
  5. Hostile pointed coordinates, wield indices, target lists and inventory actions are rejected;
      ordinary distance/`interact`/build/protection checks cover every target. Engine-internal map
      changes between hint and commit fail CAS/revalidation. Guard-less helpers are rejected and the
      map+player failure injections prove that both sides remain inside one `SimWriteTransaction` scope.
  6. Execute the full §0.6 crash matrix after baseline, prepare, each database save, commit,
      checkpoint/truncation and during recovery; measure batch latency and journal bytes.
- **Stock-client acceptance (F09, not yet run):** purify ore to obtain gangue, produce gravel and
  concrete, place/dig both and confirm they drop themselves. Use the landfill tool with exact,
  insufficient and excess supply; verify all-or-nothing behavior, an unchanged wielded tool and no
  gravel consumption from the wielded slot. Restart and crash-recovery runs conserve every node
  and item with an unmodified client and idle Lua.

### Edge cases, security, persistence, bandwidth

- **Bounds:** 729 candidate positions, 128 placements, 256 weighted operations/8 MiB per
  correctness batch, no chunk emergence and no partial supply clamp. Production tuning may change
  operation count only within §0 byte/time caps; the 128-target gameplay cap remains fixed.
- **Security:** engine authentication, `interact`, distance, ordinary build/protection and the
  pre-apply inventory veto remain authoritative. Rust revalidates tool, targets, supply and unlocks;
  clients cannot submit a plan or actual result.
- **Persistence:** map and player fields are native stores of record. Cross-database prepared/
  commit recovery is mandatory in the same change; no Rust duplicate inventory or terrain save is
  introduced. Session request IDs/high-water caches are disposable.
- **Bandwidth:** only actual changed node/inventory fields use existing stock packets. Each request
  receives at most one bounded chat result; no target list or canonical pre/postimage is sent to a
  client.

### Dependencies

- Roadmap register: **F01, F03, F04, F06, F08, F11**.
- **F08** owns the snapshot/journal and §5.3 recovery used for the distinct map and player stores;
  pre-mutation refusal and roll-forward/quarantine provide the required all-or-nothing behavior.
- F01/F02 supply ordinary build authorization and prediction repair; F03 supplies unified IDs/limits;
  F04 supplies stack/container/generation integrity; F06 supplies ordinary acquisition/placement;
  F11 owns vector recipes and purification content. Wave-3 water requirements follow F21 but are
  not an F22 prerequisite.

### Done criteria

- [ ] Gangue comes from purification; canonical vector recipes produce gravel/concrete within 4×4,
      with no duplicate concrete ID/name and tested WIP ID-32 migration.
- [ ] Both construction nodes are ordinarily placeable, drop themselves and use explicit frozen
      F03 IDs/limits; gangue and new textures pass real decode/stock-client rendering.
- [ ] Rust alone computes the fixed capped target set and exact supply plan; C++ contains no
      gameplay-heavy landfill driver or duplicate rules.
- [ ] Every target passes normal build/protection checks and the full N-item non-wielded `main`
      supply is verified before mutation; N placements consume exactly N and the tool stays wielded.
- [ ] Pre-prepare refusal, mid-apply failure, map/player mixed recovery, repeated recovery and
      quarantine tests prove that no partial request is ever committed.
- [ ] F08 journal/migration, generation sync, performance measurements and stock-client acceptance
      pass in the same change; no persistence exception remains.

## F23 — Bounded read-only geological scanner

### Objective and non-goals

Objective: a player holding `factuanti:geological_scanner` can run a bounded query over an immutable
native snapshot. Rust owns eligibility filters, deposit interpretation, deterministic sorting and
view models in `sim/scanner.rs`; thin C++ adapters capture fixed-field map snapshots and emit stock
formspec/HUD/chat views.

Non-goals: no gameplay-heavy `scanner.cpp`; no Rust map access; no chunk emergence; no node/player/
deposit metadata writes; no scanner durability or item consumption; no client-supplied center,
radius, filter, result count or waypoint; no custom packet; no persistent waypoint save; no F17
dispatcher and no F08 dependency for this read-only feature.

**Fixed decisions:**
- Radius **32**, at most **150 000 position reads**, **32 results**, **16 waypoints**, and a
  **5000 ms per-player session cooldown** shared by item use and `/factuanti_scan` (cooldown value
  is tunable; bounds are safety requirements). One read means one position's node ID, param1,
  param2, revision and the fixed deposit fields below.
- The complete integer sphere contains exactly **137 065** positions
  (`x²+y²+z² ≤ 32²`), so 150 000 reads covers it with 12 935 reads of headroom. Every position must
  already be loaded; any unavailable read refuses the whole scan rather than returning silently
  incomplete results.
- `/factuanti_scan` is owned by F23 through **F02 directly**, is available to every player with the
  scanner anywhere in `main`, and has no admin gate. Item use requires the scanner to be wielded.
  Both use the authoritative player eye-block as center and share one cooldown.
- Rust's fixed filter recognizes F07 `OreIdentity` deposits and, after F20/F21, oil sources. Absent
  counters remain **uninitialized** and are reported without an invented amount; scanning never
  calls metadata initialization. Results sort by squared distance, then X/Y/Z and stable identity.
- Read-only means no native map/inventory/metadata mutation and no Factuanti save delta. Cooldown,
  in-flight flags and HUD IDs are session-only view/rate-limit state and clear on restart/logout.
- Forms are display-only and have no node-distance submit path. The only accepted submit field is
  `quit`; all other fields are rejected. Chat always carries a bounded summary as the fallback.

### Current evidence (verified; dirty WIP is present-to-verify)

- No `geological_scanner` item, `sim/scanner.rs`, scanner command handler or scanner test exists in
  the inspected Rust/C++ content. These are target additions, not completed WIP.
- Current ore metadata keys are `ore_type`, `ore_purity`, `ore_max` and `ore_remaining`.
  `src/factuanti/ore_registration.cpp::ensureOreMetadata` **writes/initializes** them, and
  `FactoryBridge::updateMinerTarget` calls it. The scanner must not reuse that path. F07 supersedes
  the C++ initialization/decision logic while native counters remain the storage-of-record.
- `FactoryBridge::applyMinerOreDepletion` currently decrements `ore_remaining` and replaces the node
  at zero. It is current-but-superseded by F07; F23 only reads the canonical fields and never
  copies either behavior.
- F21's planned native oil fields are `oil_type`, `oil_max` and `oil_remaining`. Oil results require
  F20/F21; the recommended order below places F23 after them so the delivered scanner includes both.
- Stock `HudElementType` already includes `HUD_ELEM_WAYPOINT = 4` and
  `HUD_ELEM_IMAGE_WAYPOINT = 5`; `Server::SendHUDAdd`/`SendHUDRemove` use existing packets. No new
  waypoint protocol is needed.
- F02 supplies only the generic command/auth/packet adapter. There is no current F17 dispatcher and
  no F23 dependency on F17.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/sim/scanner.rs` | **new** `ScanQuery`, `scan_snapshot`, `ScanResult`, `build_scan_view` | Fixed eligibility filter, bounded best-32 selection, deposit stage/amount interpretation and deterministic view models |
| `factory_rust/src/sim/deposits.rs` | **planned F07-owned** `OreIdentity`, stage/count helpers | Canonical identity and Full/Medium/Low interpretation; no scanner writes |
| `factory_rust/src/sim/fluid.rs` / `content` | F21 oil identity/metadata definitions | Oil eligibility and uninitialized/initialized view interpretation after F20/F21 |
| `factory_rust/src/content/items.rs` / existing `content/node_defs.rs` | unified registry; extend the F01 classification definitions | Explicit collision-free F03 ID, name, stack limit and scanner texture; tool is not consumed |
| `factory_rust/src/sim/mod.rs` | session cooldown/in-flight registry and generation snapshot | Per-player shared rate limiting and snapshot-generation tagging; no persistent scan state |
| `factory_rust/src/ui/formspec.rs` | **new scanner view builder** | At most 32 read-only rows and bounded text; no mutating controls |
| `src/factuanti/factory_bridge.h/.cpp` | **planned thin snapshot adapter** | Fixed-field, no-create native snapshot under env lock; no gameplay filter or metadata initialization |
| `src/network/serverpackethandler.cpp` | `handleCommand_Interact`, formspec input path | Forward wielded item use; F02 owns command/form security and rejects every field except `quit` |
| `src/server.cpp` | `SendHUDAdd`, `SendHUDRemove`, stock formspec/chat sending | Apply at most 16 session waypoints and bounded forms/chat views only |
| `src/test/test_factuanti.cpp` | real map/snapshot adapter cases | Read counts, fixed layout, no-write hashes, unloaded refusal, generation and stock-packet bounds |

### Data / ABI changes

The snapshot is an **internal bounded logical format**, not a client packet or an existing POD.
Positions are implicit in deterministic nested X/Y/Z sphere iteration, so coordinates are not
repeated per cell. Each cell has exactly 96 serialized bytes, without C struct padding:

```text
node_id: u16LE
param1: u8
param2: u8
flags: u8                 // presence bits for the seven optional fields below
native_revision: u64LE
ore_type_len: u8          // 0..64; fixed 64-byte field follows, unused bytes zero
ore_type: [u8; 64]
ore_purity: u8
ore_max: u32LE
ore_remaining: u32LE
oil_type: u8
oil_max: u32LE
oil_remaining: u32LE
```

Presence bits cover `ore_type`, `ore_purity`, `ore_max`, `ore_remaining`, `oil_type`, `oil_max` and
`oil_remaining`. The adapter reads only these fields and never calls `ensureOreMetadata` or any set
method. Maximum snapshot payload is `150000 × 96 = 14 400 000` bytes; a full sphere is
`137065 × 96 = 13 158 240` bytes. Exceeding either bound aborts before query/presentation.

```rust
struct ScanResult {
    pos: BlockPos,
    identity: DepositIdentity,   // F07 ore identity or F21 crude-oil identity
    stage: DepositStage,         // Full / Medium / Low / Uninitialized
    remaining: Option<u32>,      // native value only; never a Rust-created counter
    maximum: Option<u32>,
    purity: Option<u8>,
    snapshot_generation: u64,
}
```

Rust maintains only the best 32 results in a bounded heap while scanning, then sorts them by
`(distance_squared, x, y, z, identity)`. The first 16 become waypoints. No result contains a
mutable command, inventory slot or node-formspec identifier.

### Implementation steps

1. **Register the tool and command through existing owners.** Add the scanner's explicit F03 unified
   ID, stack limit and decode-tested texture. F23 implements `/factuanti_scan` parsing and view
   models in Rust; F02 supplies only command/auth/packet adaptation. Do not route through F10/F17.
2. **Validate before expensive reads.** Acquire `EnvAutoLock` then the Rust lock. The adapter first
   captures only the authoritative `main`/wielded stacks, stable player key, eye-block center and
   current generation. Rust validates exact command syntax, scanner presence (`main` for command,
   wielded for item use), session cooldown and per-player in-flight state, then records the
   in-flight owner. No map positions are read before this acceptance. Keep the env lock and release
   the Rust lock.
3. **Capture the bounded native snapshot under the env lock only.** C++ performs no-create reads in
   ascending X, then Y, then Z sphere order. A Rust worker may continue during this read-only capture;
   adapter-native mutation needs the env lock, and the later query uses only the immutable snapshot,
   so worker interleaving cannot alter its input. Any unavailable position, excess read/byte count or
   invalid field reacquires the Rust lock (still in env→Rust order), clears in-flight state and
   releases both locks with no cooldown or results. After a complete capture, reacquire the Rust lock
   while still holding the env lock, record the 5000 ms session cooldown and `snapshot_generation`,
   then release both. A session RAII guard resets in-flight state on every return/panic. Later query
   or presentation failure does not refund cooldown.
4. **Run Rust filtering outside both locks.** Use only the immutable snapshot and immutable Rust
   content identities. Do not access live map/player state from the worker. Maintain the bounded
   best-32 heap, interpret native counters and mark absent fields `Uninitialized`. Initialized zero
   is valid exhaustion and is excluded from active deposit results, not treated as corruption or
   absence; negative values, zero max and partial/contradictory field sets fail closed. Complexity
   is O(reads log 32), with at most 150 000 reads and 32 retained results.
5. **Recheck generation before presentation.** Under a short `EnvAutoLock` → Rust-lock scope, verify
   the same player/in-flight owner and unchanged generation. If either changed, discard the results
   and send a bounded “world changed; scan again” chat message; cooldown remains consumed. Otherwise
   mark the session view as published and emit the bounded stock outputs while the native view is
   stable. Results remain labeled with their snapshot generation and can never be submitted back as
   commands.
6. **Apply bounded read-only views.** Replace the player's previous scanner waypoint set: remove at
   most 16 old stock HUD IDs, add at most 16 `HUD_ELEM_WAYPOINT` elements for the first sorted
   results, show at most 32 rows in a display-only formspec, and send one chat summary containing
   total matches, returned count, completion/generation and nearest result. Failed/cooldown scans
   leave the prior view unchanged and send only the reason. Logout/restart clears session HUD IDs.
7. **Harden form input and audit writes.** F02 validates form ownership/version. The scanner form has
   no node position or distance submit path; `quit` is the sole accepted field and every other field
   is rejected without calling inventory/map/metadata mutation. Canonical pre/post hashes in tests
   prove scanning changes no native field and produces no snapshot/journal record.

### Tests

- **Rust tests:**
  1. Enumerate the radius-32 sphere and assert exactly 137 065 reads; the guard rejects read 150 001
      and payload byte 14 400 001. Verify fixed 96-byte logical serialization and presence bits.
  2. With more than 32 deposits, results are deterministic, nearest-first and capped at 32; only 16
      waypoints are emitted. Ties use X/Y/Z/identity, not hash iteration order.
  3. Full/Medium/Low thresholds match F07. Initialized zero is valid exhaustion and is excluded
      from active results; negative values, zero max and partial/contradictory fields are explicit
      invalid data, never clamped. Absent ore/oil metadata stays `Uninitialized` with no amount and
      no write, distinct from initialized zero.
  4. Oil identities are rejected before F20/F21 content exists and recognized afterward; scanner
      code contains no extraction, decrement, stone-replacement or metadata-initialization call.
  5. Command/item cooldown sharing, scanner-presence rules, extra-argument rejection, in-flight
      reset on every error/panic and generation-change discard all pass.
- **C++ adapter/integration tests (not yet run):**
  1. A real fully loaded map produces exactly 137 065 no-create reads and identical canonical native
      hashes before/after item and command scans. No block is emerged and no metadata appears.
  2. One unloaded position refuses the whole scan with no partial forms/HUD output; read/byte caps
      and malformed fixed fields fail closed.
  3. Real stock formspec/HUD/chat adapters emit at most 32 rows, 16 additions, 16 old-ID removals
      and one summary. Hostile form fields, coordinates, node-distance submissions and inventory
      actions are rejected before `a->apply` or any map/metadata setter.
  4. A native mutation between snapshot and presentation invalidates the generation and discards
      results. Concurrent command/item use cannot bypass the shared cooldown; logout/panic paths
      reset session state.
  5. Restart produces no Factuanti save delta and clears session cooldown/waypoints; native world
      hashes remain unchanged.
  6. Instrument lock hold times and worker progress: validation/generation checks use env→Rust order,
      native capture holds only the env lock, and filtering runs outside both. Measure snapshot p95
      against the labeled 50 ms responsiveness target at representative loaded-map scale; missing it
      fails scanner scale acceptance rather than enlarging radius or dropping consistency checks.
- **Stock-client acceptance (F09, not yet run):** without admin privileges, hold the scanner only in
  a non-wielded `main` slot and run `/factuanti_scan`; then wield it and use item interaction. Verify
  identical bounded results/cooldown, readable formspec, at most 16 working stock waypoints and chat
  fallback. Attempt hostile form submissions with an unmodified client harness, restart, and confirm
  no world/metadata/item change.

### Edge cases, security, persistence, bandwidth

- **Bounds/accuracy:** fixed radius/read/byte/result/waypoint caps; all-loaded requirement; no
  silent partial scan; deterministic ordering; generation-tagged views; no automatic chunk loading.
- **Security:** F02 authentication and stock interaction distance apply; Rust verifies scanner
  possession and every parse/cooldown rule. No admin privilege is required. Forms accept only
  `quit`, and no scan result can mutate a node, inventory or counter.
- **Persistence:** none is authoritative. The scan creates no Factuanti snapshot/journal delta and
  no native metadata. Session cooldown/in-flight/HUD state is deliberately rebuilt or cleared on
  restart/logout; this is why F08 is not an F23 dependency.
- **Lock scope:** this is a read-only query, not a drained native-mutating batch, so no write guard or
  journal is required. Small validation/generation checks use env→Rust order, native capture holds
  only the env lock, and filtering runs outside both. Unlocked live map access is forbidden; snapshot
  p95 has a labeled 50 ms responsiveness target.
- **Bandwidth/CPU:** the 14.4 MB snapshot never goes to clients. Network output is bounded to 32
  form rows, 16 waypoint additions/removals and one chat summary per successful scan; query work is
  O(150 000 log 32) worst-case and runs outside the env lock.

### Dependencies

- **F01, F02, F07** exactly as the roadmap register states; **F20/F21 are required for oil results**
  and the recommended order places F23 after them.
- F02 is used directly for `/factuanti_scan` and form/packet security. There is **no F17 dispatcher
  prerequisite**, no F10 cycle and no F08 persistence prerequisite for this read-only feature.

### Done criteria

- [ ] Scanner item possession is enforced for every player; command and wielded item use share the
      same session cooldown and use F02 directly, with no F17/admin dispatcher.
- [ ] A full radius-32 scan performs exactly 137 065 fixed-field reads and never exceeds 150 000
      reads/14.4 MB; unloaded or malformed input refuses the whole query without emerging chunks.
- [ ] Rust filters/sorts/interprets results over an immutable snapshot; native before/after hashes
      prove zero map, inventory, ore/oil metadata and Factuanti-save writes.
- [ ] Results/waypoints/forms/chat are deterministically bounded to 32/16/32/1; absent counters stay
      uninitialized and generation changes discard stale views.
- [ ] Hostile form/node-distance/inventory paths reject before mutation; lock-scope instrumentation
      proves env-only native capture and outside-both filtering, and snapshot p95 meets its labeled
      50 ms target at representative scale.
- [ ] Stock-client item, command, HUD, chat, restart and panic/concurrency acceptance passes with
      unchanged protocol and idle Lua.

## F24 — World-shared abstract chest logistics

### Objective and non-goals

Objective: Rust computes bounded transfer intents for **one world-shared abstract network of
native `nodemeta` chests**, owns configuration validation/replay protection and reconstructs its
mirror from native state. A thin C++ adapter revalidates and moves real native stacks with actual
counts inside the same canonical batch/journal transaction as F12.

Non-goals: no robots, wires, circuit-signal network, owner-less detached inventory, client-submitted
transfer, per-player network, new client packet or gameplay-heavy C++ logistics driver. F24 does
not own, delete or reclassify F12's physical sorter/merger/splitter buffers as chest-network state.
The approved v1 path retains and persists those physical in-transit buffers in Rust with native
nodemeta configuration; the F24 chest network remains separate.

**Fixed decisions:**
- Only `factuanti:chest` native `input`/`output` inventories participate in the F24 abstract
  network. Physical connectivity is irrelevant. `supply` chests offer items; `demand` chests accept
  them; missing/`passive` configuration does not participate. Load never writes a default config.
- Chest configuration is authoritative in **native nodemeta strings**. Rust's mirror is derived and
  rebuilt from native readback; F08 never dual-saves config and mirror. Failures never rewrite the
  existing mode/filter.
- F12 **retains and persists** physical sorter/merger/splitter in-transit buffers as Rust-owned
  state in the F08 snapshot/journal. Their configuration remains authoritative native nodemeta and
  their complete accepted stack data is conserved. These buffers and their configuration are not
  F24 chest-network state, and buffer removal is not an approved v1 path.
- F12/F24 share the exact logical contract and one ID algorithm below. A new save starts with
  durable `next_intent_id = 0`, so the first ID is 0. Rust allocates monotonic `u64` IDs from a **session
  allocation high-water** under the Rust lock, using checked increment and refusing new issuance
  before wrap/exhaustion. The durable `next_intent_id` is the **completed/replay high-water**
  recovered after restart, is written in every committed batch and never decreases; it does not
  include uncommitted session allocations or assert that every lower in-flight ID committed. A
  separate session **completed high-water** tracks drained/retired IDs during live play. In-flight
  messages are discarded on restart; the allocation and completed high-waters are session-only and
  rebuild from recovered `next_intent_id`. After restart, IDs below that recovered value are
  rejected as replayed and Rust issues fresh work rather than resurrecting old messages.
- Type 11 travels **only inside generation-checked `TickResults`**. There is no public
  `poll_deltas` side queue. Drain at most 256 messages (and 8 MiB), sort ascending by `intent_id`,
  and use one `EnvAutoLock` → **`SimWriteTransaction`** (Rust-lock) adapter transaction per drained
  batch, never per intent.
- Rust authoritatively rejects stale/replayed IDs before mutation. During live play the replay
  comparison uses the session **completed** high-water, not the newer allocation high-water, so an
  allocated but not-yet-drained ID is not falsely rejected merely because a later ID was allocated.
  The adapter repeats a mechanical completed-high-water check as defense-in-depth; it never
  allocates IDs or accepts a replay and is rebuilt from recovered `next_intent_id` after recovery.
- Move what fits and report actual `moved`. Full requested move = status 0; destination-limited
  partial/zero move = status 2 with leftover at source. Destination capacity and metadata
  compatibility are dry-run/reserved before any source take. Use no-swap `InventoryList::moveItem`
  (which restores leftover) or an exact approved field-scoped postimage apply, never a take-only
  API; source removal is never acknowledged before the destination result. Metadata that the actual
  adapter cannot preserve is skipped with status 3 when it prevents the move; metadata is never
  stripped. An unexpected exception after `prepared` follows §0.6 recovery, never silent loss.
- `/factuanti_logistics` is F24-owned through **F02 directly**, requires operator-provisioned
  `factuanti_admin`, and is read-only diagnostics. It accepts no intent, endpoint, slot or count.

### Current evidence (verified; dirty WIP is present-to-verify)

- `factuanti:chest` currently has `has_inventory = true`, 8 `input` + 8 `output` slots and
  `drop_item_id = -1`, but **all five factory groups are zero**. `Server::onMapEditEvent` calls
  `createMachineMetadata` only inside machine/belt/fluid/logistics group branches. Consequently
  the current all-groups-zero chest receives **no placement metadata/inventory at all**. Although
  `createMachineMetadata` itself has an `info->has_inventory` branch, it is never called for this
  chest. **F04's generic `has_inventory` placement/metadata fix is mandatory before F24**; do not
  claim the existing helper already covers chests.
- Current sorter/merger/splitter nodes have `group_factory_logistics = 1` but no native inventory.
  `sim/logistics.rs` implements physical face routing with node-owned `Vec<BeltItem>` buffers
  (`LOGISTICS_MAX_BUFFER = 8`) and direct `SegQueue<SimDelta>` output. `BeltItem` currently carries
  only item ID/count/progress, not item metadata. This is present-to-verify physical-node WIP. The
  approved target **retains and persists** these buffers as Rust-owned in-transit state, replaces
  the direct queue with generation-checked messages and completes stack conservation; it does not
  turn them into F24 chest-network state or delete their contents.
- Current `Server::onMapEditEvent` classifies logistics nodes by node-name substring and calls
  C++ `onLogisticsPlaced`; current `ffi.rs::apply_logistics_config` mutates Rust sorter/splitter
  configuration directly from form fields. These are WIP paths to replace: physical configuration
  becomes authoritative native nodemeta with a derived Rust mirror, while F24 chest configuration
  remains a separate native schema. Neither current path is F24 authority.
- `DeltaType` currently ends at `MilestoneReached = 9`; type 11 does not exist. `TickResults`
  currently carries machine/belt/logistics snapshots and a generation, while workers separately
  push `SimDelta` into public `delta_queue`; `poll_deltas` drains that queue before/around
  `apply_results`. F04/F12 must replace this with generation-checked transfer messages.
- `InventoryList::moveItem` in `src/inventory.cpp` takes the source, attempts destination add,
  restores leftover to source and returns the actual moved `ItemStack`.
  `InventoryList::moveItemSomewhere` returns no actual count. F24 uses `moveItem` with
  `swap_if_needed = false`, never the void API and never a swap.
- Current inventory/delta PODs do not carry full item metadata. Canonical map-block images in §0.4
  do include item metadata. Any transitional move POD that cannot preserve it is unsuitable for a
  live mutation and must be removed rather than used to strip metadata.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/sim/transfer.rs` | **planned F12-owned shared contract** | Exact `TransferIntent`, `TransferResult`, status/list/slot validation and generation-checked type-11 messages consumed unchanged by F24 |
| `factory_rust/src/sim/chest_network.rs` | **new F24 module** | Native-config mirror rebuild, world-shared supply/demand planning, deterministic intent generation, replay checks and diagnostics |
| `factory_rust/src/sim/logistics.rs` | current physical `LogisticsNode`, `tick_logistics`, `BeltItem` | Retain physical routing and in-transit buffers as F12 Rust-owned state; complete stack conservation and replace the direct queue with generation-checked messages; never use them as F24 chest authority |
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `TickResults`, `next_intent_id`, physical in-transit state, batch prepare/commit | Persist/restore retained physical buffers through F08 snapshot/journal; dedicated generation-checked transfer stream, bounded ascending batches, durable completed next ID, actual-result commit and batch-close sync |
| `factory_rust/src/sim/delta.rs` | `DeltaType`, `SimDelta`, `DeltaPayload` | Reserve logical type 11 only in the generation-checked envelope; remove any public-queue/type-11 POD path and its consumers |
| `factory_rust/src/content` / `nodes.rs` | chest definition and unified registry | Rust-owned chest logistics kind/config schema; retain existing frozen chest item ID and native 8+8 lists |
| `factory_rust/src/ui/formspec.rs` | chest config and diagnostic view builders | Typed mode/item-name fields and bounded read-only diagnostics; no intent/endpoint/slot/count controls |
| `factory_rust/src/ffi.rs` | actual F04/F12 locked batch/result boundary only | No unlocked transfer submission or public type-11 poll; delete temporary mirrors/PODs with consumers |
| `src/factuanti/factory_bridge.h/.cpp` | **planned thin native move/CAS adapter** | Canonical snapshots, mechanical high-water rejection, `InventoryList::moveItem` actual results, field-scoped apply/full-native readback and grouped durable save |
| `src/inventory.cpp/.h` | `InventoryList::moveItem`, `addItem`, `takeItem` | Inspect/reuse actual native stack semantics; no duplicate C++ logistics rules |
| `src/server.cpp` | `onMapEditEvent` | Forward typed chest and separate physical-logistics placement/removal/config events; store physical config in native nodemeta and remove substring classification from replaced paths |
| `src/network/serverpackethandler.cpp` | `handleCommand_InventoryAction`, formspec input | Mandatory typed Rust allow/deny beside `check_inv_access` before `a->apply`; F02 form distance/version/protection checks |
| `src/test/test_factuanti.cpp` | real chest/physical-logistics/inventory/journal cases | Generic metadata hole, layout, actual moves, replay/stale, metadata, retained-buffer restart/recovery and generation tests |

### Data / ABI changes

#### Canonical logical contract — identical field order/types to guide 11b

```rust
pub struct TransferIntent {
    pub intent_id: u64,
    pub from_x: i16, pub from_y: i16, pub from_z: i16,
    pub to_x: i16,   pub to_y: i16,   pub to_z: i16,
    pub item_id: u16,
    pub count: u16,
    pub from_list: u8,
    pub to_list: u8,
    pub from_slot: i16,
    pub to_slot: i16,
}
pub struct TransferResult {
    pub intent_id: u64, // repeated, never an array index
    pub status: u8,
    pub moved: u16,     // actual moved count
}
```

`BlockPos` already uses three `i16` coordinates, so no narrowing conversion is permitted. F24
uses list IDs **0 = `input`, 1 = `output`** from the shared F04/F12 list registry. It generates
`from_slot = to_slot = -1` (first fitting source/destination); nonnegative slots are exact for
F12 inserters. Any other negative value, out-of-range slot/list, unknown item, zero count or
unloaded/missing endpoint is status 4. F24 caps each generated intent at 64 items (tunable rate,
not a wire limit) and emits at most one intent per supply chest per tick.

Statuses are exactly:

| Value | Meaning | Required native effect |
|---:|---|---|
| 0 | Applied | Actual `moved == count`; source/destination readback matches approved postimages |
| 1 | Source changed | Expected source item/count/metadata no longer matches; `moved = 0` |
| 2 | Destination limited/full | Actual `0 ≤ moved < count`; leftover remains at source |
| 3 | Metadata skip | Metadata capability prevents the selected move; `moved = 0`, source unchanged |
| 4 | Invalid | Bad ID fields/list/slot/coords/count/endpoint; `moved = 0` |
| 5 | Stale generation | Intent envelope/revalidation generation is old; `moved = 0` |
| 6 | Duplicate/replayed intent | ID was already committed/seen or repeats in the batch; `moved = 0` |

Validation precedence is the shared F12 contract owned by guide 11b (§0.4 and the F12 section),
consumed unchanged here: never-issued ID (ID ≥ A) → status 4; ID < C or duplicate within the
batch → status 6; stale generation → status 5; other structural/role/slot/coordinate/item
validation for an issued ID → status 4; source changed → 1; metadata skip → 3; destination
limited/full → 2; otherwise applied → 0. Replay/high-water outcomes are checked before stale
generation and structural validation so they cannot be masked by them. An auto
source scan may skip a metadata-incapable stack and continue; status 3 is returned if that leaves
no movable source. Destination merging requires identical item metadata as well as item ID and
available stack limit. `moved` never exceeds `count`.

If a temporary C POD is actually required, use `#[repr(C)]` and the identical field order above.
Expected ordinary C layout is **TransferIntent size 32**: ID offset 0, six coordinates at 8/10/12/
14/16/18, item/count at 20/22, lists at 24/25, slots at 26/28. **TransferResult size 16**: ID 0,
status 8, moved 10. Compiler-confirm every size/offset in Rust and C++ and delete the POD with its
consumer; these are not external wire layouts. Generation belongs to the `TickResults` envelope,
not either struct.

#### Native chest config and network planning

Native nodemeta keys, all strings:

```text
factuanti_logistics_version = "1"
factuanti_logistics_mode    = "passive" | "supply" | "demand"
factuanti_logistics_item    = "*" | base-10 unified u16 item ID
```

Missing keys mean non-participating without a load-time write. A config submission contains only
mode and exact item name/`*`; Rust resolves the name to the unified ID and prepares the native
string postimage. Native readback then rebuilds the Rust mirror. If a legacy WIP Rust config
mirror exists, F08 performs a one-time versioned import only into absent native keys, native
values win conflicts, and the duplicate mirror is deleted after commit; there is no continuing
dual save.

Rust scans supply chests by position, then `input`/`output`, then ascending slot. It creates only
**supply → demand** intents with compatible filters; demand never re-offers received items.
Demand candidates are sorted by position and scanned from rotating offset
`(game_time + supply_index) % demand_count`, so fairness needs no persisted cursor. Each intent
contains actual endpoint positions/item/list IDs but auto slots. Unloaded participants are not
used. The abstract network has no owner partition; opting in is the security boundary, while
config/forms still require normal distance/build/protection checks.

#### Separate physical in-transit state (F12, not F24 chest state)

- The approved v1 path **retains and persists** physical sorter/merger/splitter buffers as
  Rust-owned in-transit state in the F08 snapshot/journal. F24 neither owns nor deletes them.
- Physical logistics configuration remains authoritative native nodemeta; F12 owns that separate
  key schema and Rust only rebuilds derived views. F24's chest keys and membership are not reused.
- The Rust in-transit representation preserves item ID/count/progress and every accepted item
  metadata field. A path that cannot preserve metadata refuses the affected move with status 3;
  it never strips metadata or discards a buffered stack. Direct `SegQueue` publication is replaced
  by the generation-checked stream.
- Retained buffers participate in the existing snapshot/journal size, crash-recovery and scale
  tests. All approved persistence caps remain unchanged.

#### ID, result and recovery envelopes

- Worker intent messages and main-thread result messages carry logical discriminant 11 only in
  `TickResults.transfer_messages`, alongside the envelope generation. Stale worker envelopes are
  discarded with all their deltas. An intent that becomes stale after drain but before locked
  revalidation receives status 5 in a new result envelope tagged with the **current** generation.
- Drain a bounded local batch, sort ascending ID and revalidate each intent individually under one
  lock scope. Expected status 1/2/3/4/5/6 outcomes are isolated and do not erase unrelated valid
  intents. Sequential dry-run updates to one temporary poststate prevent two intents spending the
  same source stack or destination space twice.
- Allocation uses the session allocation high-water under the Rust lock; that high-water advances
  only when Rust issues an ID and is never the replay authority. Applying the shared F12 status
  precedence (never-issued 4 → duplicate/replay 6 → stale generation 5 → issued structural
  validation 4), at batch start Rust rejects an ID **≥ allocation high-water** as never
  issued/status 4; **ID < completed high-water** or a duplicate within the batch is status 6 even
  when the envelope is also stale; a stale envelope that is not a replay is status 5. An issued ID
  in the issued-but-not-retired interval `[completed high-water, allocation high-water)` that is
  neither a replay nor stale remains eligible for individual structural and native revalidation,
  and gaps are not corruption. A never-issued ID, which receives
  status 4, contributes no high-water advancement and cannot block later valid IDs. An issued ID
  that receives an expected status-4 refusal is still retired like every other issued outcome.
  The completed high-water is
  initialized from recovered `next_intent_id` at startup and is not confused with the newer
  allocation high-water during live play. Durable `next_intent_id` is the recovery snapshot of that
  completed high-water, not a second live allocation check. The adapter repeats the mechanical
  completed-high-water check before any native move and returns an error that Rust maps to status 6.
  Live completed/adapter high-water caches advance only at commit; the prepared record carries the
  exact next value needed for roll-forward, and the committed record repeats it. Disposable session
  caches are never acceptance authorities.
- Drain a bounded local batch in ascending ID order and retire issued IDs, including expected
  refusals but never never-issued IDs. Let `h` be the highest retired issued ID. When one exists,
  `new_completed = max(previous completed high-water, h + 1)`; otherwise it is the previous
  completed high-water. Checked overflow refuses issuance/retirement read-only. Prepare canonical
  source/destination map-block pre/postimages, actual per-intent outcomes, the complete Rust delta
  and **`next_intent_id = new_completed`**. The session allocation high-water is never a term in
  this persisted value. Every nonempty intent batch persists the exact prepared value, even when
  every intent is refused; an empty drain creates no record, and every other committed batch
  repeats the current value. At commit, completed high-water becomes `new_completed` and durable
  next becomes the exact prepared value, so it never decreases. An older undrained ID below that
  new watermark subsequently receives status 6 and must be regenerated as a fresh hint.
- Apply with actual native move results and one grouped durable map-database transaction. Before
  commit, read back every touched native inventory and verify actual counts and canonical postimage
  hashes. Only after all postimages are durable and verified does `factory_batch_commit_locked`
  persist the committed record, apply the prepared Rust delta/next ID, encode each actual result
  through `factory_transfer_result_locked`, rebuild mirrors from verified full-native readback through
  `factory_sync_machine_inventories_locked`, advance the completed/adapter high-water marks and close
  generation once when required. It returns actual results; the caller publishes them in an envelope
  tagged with the resulting current generation before releasing locks and performs no second commit,
  Rust-delta, mirror or generation close. Neither locked helper opens another transaction or performs
  a second generation close.
- In-flight messages and allocation/completed/adapter high-water caches are session-scoped and are
  not persisted. The only durable ID watermark is completed `next_intent_id`; issuing an ID alone
  does not advance it. A prepared journal contains exact batch images/results and the complete
  touched Rust delta, not a side result queue. After restart, the caches rebuild from recovered
  `next_intent_id`; old messages are discarded and never automatically replayed. An ID allocated
  but never included in `prepared` may be reused **only as a fresh post-restart intent**, because no
  native apply was allowed; IDs are never reused within a live session. Once `prepared` exists,
  recovery commits its exact IDs/results/next ID before allocation resumes, so repeating recovery
  never executes intent logic again. Cross-restart idempotency rests on the journal, persisted
  completed high-water and native revalidation; valid committed records never overwrite newer
  native state.

### Implementation steps

1. **Land F04's generic chest metadata fix first.** Create native `input`/`output` lists for every
   `has_inventory` node independently of factory groups, with a regression fixture that keeps all
   groups zero. Then register the chest's Rust logistics kind and native config schema; remove the
   old C++ substring-classification path for the replaced chest path.
2. **Implement the shared F12 contract and retain physical state.** Add the exact
   structs/statuses/list/slot rules and dedicated type-11 `TickResults` stream. Remove public
   type-11 polling and every direct worker queue path, including the physical `SegQueue`. Keep
   physical in-transit buffers as Rust-owned F12 state and physical configuration as native
   nodemeta; do not fold either into the F24 chest network. Compiler-confirm temporary layouts only
   if a real adapter consumer remains.
3. **Rebuild chest state from native snapshots.** On placement/block load/config readback, capture
   node identity, native revision, inventory lists/full stacks and the three config strings. Rust
   validates version/mode/item ID and rebuilds derived membership. Missing/invalid config is
   non-participating or explicitly invalid in diagnostics; loading never repairs it by writing.
4. **Generate bounded intents in Rust.** Workers use the fixed supply/demand ordering, filter
   compatibility, 64-item/one-intent-per-chest rate and stateless demand rotation to compute needs
   from derived snapshots, without native access or ID allocation. On the main thread under the Rust
   lock, validate the current generation, allocate monotonic IDs from the session allocation
   high-water with checked increment (refuse before wrap/exhaustion) and emit intents only through
   generation-checked `TickResults`. Neither Rayon nor C++ allocates an ID, and clients never submit
   any part of an intent.
5. **Execute one canonical batch:**
   1. Collect/drain at most 256 messages or 8 MiB outside locks and sort ascending ID.
   2. Acquire `EnvAutoLock`, then construct the §0.5 `SimWriteTransaction` (which acquires the Rust lock) and establish
      durable canonical baselines for every touched chest map block through guard-locked helpers.
      Revalidate generation, replay, endpoints, lists/slots, full source stacks/metadata and
      destination capacity against current native state and one temporary poststate. Reserve the
      complete approved destination result before any source take.
   3. Prepare exact field-scoped postimages and expected per-intent outcomes with the complete Rust
      delta and next ID through `factory_batch_prepare_locked`. Auto-slot selection is mechanical
      first-fit under the contract. This step mutates no native state.
   4. Apply only the approved operations. For each valid move the thin `NativeBatchAdapter` uses
      no-swap `InventoryList::moveItem`, whose leftover restoration is required, or applies the exact
      approved postimage; it reports the returned/readback actual moved count. Partial leftover
      remains at source. Never use `moveItemSomewhere` or a take-only/remove-only operation when its
      lack of an actual destination result could hide loss. Durably save touched map blocks in one
      grouped map-database transaction, then read back full native source/destination inventories and
      verify actual counts and canonical postimage hashes **before commit**. If results differ from
      the prepared postimages or any apply/save result is uncertain, stop all mutation, leave
      `prepared` and enter §0.6 read-only recovery. Expected refusals do not trigger this path. Do
      not improvise a per-intent rollback or mark the batch aborted.
   5. After durable save and pre-commit readback verification succeed,
      `factory_batch_commit_locked` persists the committed record for the same batch with the same
      Rust-delta hash and next ID, applies the prepared delta, encodes actual results through
      `factory_transfer_result_locked`, uses the verified
      readback with `factory_sync_machine_inventories_locked` to rebuild mirrors and update
      completed/adapter high-water marks, closes generation once when required and returns actual
      results. The caller publishes them at batch close before releasing locks and performs no second
      commit/delta/mirror/generation close. An all-refused/Rust-only batch has no native apply or
      save; it still commits its outcomes and next ID, leaves generation unchanged and publishes in
      the current-generation envelope.
6. **Configure chests through native-wins vetted edits.** F02 checks form ownership, distance,
   version and protection; Rust allowlists mode/item name and checks unlocks. A standalone config
   mutation uses the same `SimWriteTransaction` and guard-locked canonical prepare/apply/readback
   helpers before rebuilding the mirror. If it intersects an in-flight transfer batch, the same
   guard serializes it and the batch revalidates; separate lock/unlock calls are forbidden. Every client
   inventory action independently passes the typed Rust veto beside `check_inv_access` **before**
   `a->apply(...)`; unvetted Factuanti list edits reject.
7. **Add read-only admin diagnostics.** `/factuanti_logistics` uses F02 and `Server::checkPriv` for
   `factuanti_admin`, provisioned only in the existing `auth.txt`/SQLite auth backend. Rust returns
   at most 64 chest rows sorted by position plus bounded totals/current generation/next ID/last 32
   session results. The form accepts only `quit`; extra command arguments or attempts to submit an
   intent/endpoint/slot/count are rejected. No F17 dispatcher is involved.
8. **Persist retained state and remove superseded paths together.** Native chest inventories/config
   and physical logistics configuration remain engine-saved. Rust snapshot+journal owns
   `next_intent_id`, the complete touched Rust simulation delta and the retained physical
   in-transit buffers, not a duplicate config/inventory mirror or a persisted in-flight/result-poll
   queue. Native physical-config readback rebuilds derived views; F24 chest membership remains
   separate. Session result publication is rebuilt from verified native readback/full-native sync.
   Membership, demand rotation, mirrors and disposable high-water caches get no second save home.
   Execute F08 migration only for actual saved ID/layout changes, conserving every retained buffer;
   it is not a physical-buffer removal path. Run the full crash matrix, including physical-buffer
   restore. Delete superseded C++ classification, unlocked/direct config mutation paths and public
   type-11 queue/POD paths, then update all call sites/tests/FFI documentation.

### Tests

- **Rust tests:**
  1. Assert exact struct field types/order and, for any temporary `repr(C)` POD, size 32/16 and every
     offset listed above. Verify all list/slot/coordinate/count/item validation and statuses 0–6,
     including validation precedence and `moved ≤ count`.
  2. Shuffle input IDs and prove ascending processing. An ID ≥ allocation high-water is status 4
     and contributes no high-water advancement, including for a hostile u64-high value; the next
     valid issued ID remains usable. A duplicate within the batch, an issued ID below completed
     high-water, and an adapter completed-high-water replay produce status 6 before mutation, even
     when the same intent is also stale (replay/high-water outcomes are never masked by stale
     generation, per the shared F12 precedence). An issued ID in
     `[completed high-water, allocation high-water)` is not falsely rejected merely because its
     numeric ID is below the newer allocation mark. Commit a later ID while an earlier ID remains
     in flight and prove the earlier ID is then status 6, never applied twice. Stale envelopes are
     discarded; post-drain staleness produces status 5 in a current-generation result envelope.
  3. Full move returns 0; partial and zero-capacity destinations return 2 with exact actual moved
     and leftover; source mismatch returns 1; metadata incapability returns 3 without source
     removal; invalid endpoints return 4.
  4. Two intents cannot spend one source stack or destination slot twice in sequential poststate
     dry-run. Supply→demand filters, stateless rotation, 64-item/one-intent rates and unloaded
     participant refusal are deterministic.
  5. A new save starts with `next_intent_id = 0` and first ID 0. Allocation/retirement use checked
     arithmetic and refuse overflow read-only; durable next never decreases and appears in every
     committed batch, including all-refused and unrelated Rust-only batches. Issuing an ID without
     retiring it does not advance durable next or persist the session allocation high-water.
     Prepared and committed records repeat the identical next value. Restart/recovery tests prove
     disposable caches are not persisted, old messages are discarded, prepared recovery commits
     exact IDs/results/next once, and valid committed state never rolls newer native inventories
     back. An ID allocated but never included in `prepared` may be reused only as a fresh
     post-restart intent; a live session never reuses an ID or automatically replays an old message.
  6. Native config readback rebuilds the mirror; missing config causes no write, native conflicts
     win migration and no failure changes mode/filter. Diagnostics remain bounded and read-only.
  7. Physical sorter/merger/splitter buffer serialization, restart and prepared recovery preserve
     every retained in-transit item ID/count/progress and accepted metadata field. Native physical
     config readback rebuilds derived views, F24 chest planning never offers or consumes those
     buffer items, and the existing snapshot/journal caps remain enforced.
- **C++ adapter/integration tests (not yet run):**
  1. Real placement of an all-groups-zero `has_inventory` fixture proves F04 creates metadata and
     exact list sizes; real chests then participate exactly once. Temporary POD static assertions
     match Rust or the POD is absent.
  2. Real `InventoryList::moveItem` tests cover full, partial, destination-full, exact/auto slots,
     no-swap and metadata-preserving merges. Actual returned counts equal native readback and
     leftover remains at source; a preflight destination refusal leaves the source byte-identical,
     and no take-only path exists. Status 3 fake-capability tests never strip metadata.
  3. Instrument lock acquisition to prove one `SimWriteTransaction` env/Rust-lock scope per 256-intent
     batch, not per intent; helpers without guard proof and env-only lock sequences are rejected.
     Inject duplicate/stale IDs, source/destination changes and engine-internal edits between hint
     and commit; the C++ mechanical high-water rejects a replay before any move and never allocates
     an ID, so no stale/replayed intent mutates native state.
  4. Inject an unexpected pre-prepare CAS mismatch, expected refusals, and post-prepare failures
     after source take, after destination apply, during grouped map save and before/after commit.
     The pre-prepare mismatch rejects the whole batch with no mutation and leaves the previous
     committed state untouched; expected refusals stay isolated. Unexpected post-prepare outcomes
     leave `prepared` and recover the exact whole batch or quarantine, never a partial committed
     transfer or duplicated item.
  5. Crash after baseline, prepare, each map-block/database save, before/after commit, after commit
     but before result publication, checkpoint/truncation and during recovery; repeat recovery and
     test mixed pre/post images, unreadable/neither stores, backup rejection, newer valid native
     play and full-native sync without a side queue.
  6. Real chest config/form/inventory packets prove native-string readback, pre-apply Rust veto,
     admin authentication and read-only diagnostics. Save inspection finds no second chest config
     or inventory authority and no persisted in-flight/high-water ledger.
  7. Real physical-logistics placement/config uses native nodemeta; block load rebuilds only the
     derived view while F08 restores the exact retained Rust in-transit buffers. F24 chest moves
     leave those physical buffers unchanged, and restart/crash recovery conserves every stack.
- **Stock-client acceptance (F09, not yet run):** place chests at unrelated positions, configure one
  supply and one demand chest through normal forms, and observe automatic stock inventory updates
  without robots or wires. Verify full/partial moves, metadata-bearing stacks, restart and replay
  recovery without duplication. Non-admin and hostile clients cannot use diagnostics or submit
  transfers; `factuanti_admin` diagnostics never mutates state. Run shared F12 inserter exact-slot
  scenarios against the same type-11 envelope. Separately exercise physical sorter/merger/splitter
  routing across restart and crash recovery, verifying native configuration and every retained
  in-transit stack while the F24 chest network remains independent.

### Edge cases, security, persistence, bandwidth

- **Replay/stale:** generation envelope + recovered next ID + session high-water + native
  revalidation + exact journal images are layered; no single disposable cache is treated as
  cross-restart proof. Overflow, ambiguous recovery or unreadable stores stop mutation read-only.
- **Conservation/metadata:** actual native moved counts, sequential poststate dry-run, no-swap move,
  leftover restoration, full-native readback and metadata-aware capacity prevent loss, duplication
  and silent metadata stripping.
- **Security:** world sharing occurs only between explicitly configured chests. Clients cannot
  choose endpoints or IDs; normal build/protection/distance and mandatory pre-apply inventory veto
  remain in C++. Admin diagnostics use the exact existing auth backend, not Lua `/grant` or a second
  database.
- **Persistence:** native chest inventories/config and physical logistics configuration win their
  native classes. Rust snapshot+journal owns next ID, authoritative simulation deltas and retained
  physical in-transit buffers. F24 chest membership remains separate; derived views/mirrors and
  disposable high-water caches rebuild after load. No in-flight persistence or dual config save
  exists, and all persistence caps remain unchanged.
- **Bandwidth/performance:** at most 256 intents/8 MiB and one grouped map-database transaction per
  batch; type 11 never appears on the client wire. Send only actual changed inventory/node fields,
  at most 64 diagnostic rows and 32 session result rows. Measure §0.6 p95/50 ms budgets rather than
  assuming abstract transfers are free.

### Dependencies

- **F01, F02, F03, F04, F08, F12**, exactly as the roadmap register states. **F24 is wave 3 after
  F12**, which owns the shared transfer path and the approved retained physical-logistics path.
- F04's generic `has_inventory` metadata fix and generation/batch boundary are hard prerequisites;
  F08 supplies journal/next-ID recovery; F03 supplies real IDs/stack limits/metadata-aware capacity.
- **No F17 dispatcher or prerequisite.** F24 owns `/factuanti_logistics` through F02 directly.
- F12 retains and persists physical in-transit buffers in the Rust snapshot/journal while their
  configuration remains native nodemeta. F24 consumes the shared transfer contract only and keeps
  its chest inventory, configuration and membership separate from that physical path.

### Done criteria

- [ ] Real chests receive native metadata through F04's generic fix, including an all-groups-zero
      regression fixture; native 8+8 inventories and config strings are the only stores of record.
- [ ] F12/F24 use the identical canonical intent/result fields, list/slot rules, statuses 0–6 and
      generation-checked type-11 envelope; no public poll side queue or client-submitted intent exists.
- [ ] Bounded ascending batches use one lock/journal transaction, actual native move counts and
      partial move-what-fits; source leftover and item metadata are conserved.
- [ ] New saves start at next ID 0; `[completed, allocation)` eligibility, issued-only retirement,
      checked overflow, exact prepared/next persistence, stale/duplicate/replay handling and
      fresh-only post-restart reuse pass restart/recovery and adapter high-water tests without
      duplication.
- [ ] Rust rebuilds config/membership from native readback with no dual save or failure rewrite;
      client inventory/config paths are vetted before mutation.
- [ ] `/factuanti_logistics` uses F02 and exact `factuanti_admin` provisioning and remains bounded,
      read-only diagnostics with no F17 dependency.
- [ ] F12 physical in-transit buffers are retained and round-trip through F08 snapshot/journal with
      native configuration and complete stack conservation; F24 chest state remains separate. All
      Rust, real C++ adapter, crash, performance and stock-client tests pass with unchanged
      protocol/Lua idle.

## F25 — Deterministic global server weather

### Objective and non-goals

Objective: Rust derives one global Clear/Overcast/Rain/Storm state and wind sample in O(1) from
native `world_seed` and `game_time`, computes solar/wind production every tick, owns admin override
rules and builds bounded view models. Thin C++ adapters supply the authoritative clock/seed and
apply existing sky/cloud/HUD/particle packets.

Non-goals: no previous-state transition matrix, recursive epoch walk, per-node `weather_factor`,
`env_meta` weather cache, C++ weather/power rules, gameplay-heavy `weather_present.cpp`, custom
skybox protocol, persistent particle/HUD view state or F17 command dispatcher.

**Fixed decisions:**
- Target `WeatherState` values are **new: Clear = 0, Overcast = 1, Rain = 2, Storm = 3**. Existing
  power/fluid enum values remain unchanged; wind adds logical `PowerNodeType::Wind = 5`, and
  existing power values 0–4 do not move. No current source `WeatherState` definition was found, so
  F25 adds this target definition and F14/every other consumer uses these exact values.
- `WEATHER_EPOCH_S = 300` seconds (tunable balance value), `epoch = game_time / WEATHER_EPOCH_S`.
  Independent domain-separated SHA-256 draws select state and wind directly from
  `(world_seed, epoch)`; no previous epoch/state is read. Override changes **state only**—wind always
  comes from the independent wind draw.
- Wind EU is exactly `clamp(40 * (0.5 + wind), 20, 60)`, evaluated in fixed-point as
  `clamp(40 * (500 + wind_milli) / 1000, 20, 60)` with `wind_milli ∈ 0..=1000` and integer floor.
- Solar EU is `floor(base_production * daylight_milli * solar_factor_milli / 1_000_000)`, where
  `daylight_milli = floor(existing daylight_factor(time_of_day) * 1000)`. Weather factors per mille
  are **Clear 1000, Overcast 650, Rain 350, Storm 100** (tunable balance values).
- `/factuanti_weather auto` and `/factuanti_weather <state> [duration_s]` are F25-owned through F02
  and require `factuanti_admin`. Duration defaults to 300 seconds, must be an integer in 1..=3600,
  and has a mandatory persisted `game_time` expiry. Only override state + expiry are persisted.
- Sky/cloud/HUD updates occur on join and effective view change, not every tick. Rain particles are
  session view only and have hard count/byte budgets. Automatic weather needs no Rust save entry;
  native `game_time` and world seed already persist.

### Current evidence (verified; dirty WIP is present-to-verify)

- No `sim/weather.rs`, weather command, `factory_get_weather`, weather override or Factuanti
  particle presenter exists in the inspected source. No current `WeatherState` definition was found;
  F25 adds the roadmap's new target enum with exact values 0–3. Existing power/fluid values remain
  unchanged and `PowerNodeType::Wind = 5` is additive. These are target additions and
  present-to-verify interface gaps.
- `PowerNodeType` currently has `Pole = 0`, `Generator = 1`, `Consumer = 2`, `Storage = 3` and
  `DynamicGenerator = 4`. `PowerNode::new_dynamic_generator` currently sets `node_type = Generator`
  while setting `is_dynamic = true`; this duplicate/contradictory classification is WIP to replace,
  not behavior to preserve. `PowerNode` has no weather factor today.
- `FactorySim::update_dynamic_generators` currently computes only
  `base_production * daylight_factor(time_of_day)`. `daylight_factor` is the existing sinusoidal
  day/night function with night 0 and zenith 1. `request_tick` updates dynamic generators before the
  power solver.
- `Server::onMapEditEvent` currently classifies names containing `solar` as type 4/base 30 and names
  containing `wind` as static `Generator` type 1/production 40. `nodes.rs` likewise documents fixed
  wind 40 and all three renewable nodes have `has_formspec = false`. F25 removes this C++ gameplay
  classification; F14 later consumes current production/global weather in its formspecs.
- `Server::AsyncRunStep` currently sends only `Environment::getTimeOfDayF()` through
  `FactoryBridge::setTimeOfDay`/`factory_set_time_of_day`, then calls
  `factory_request_tick(handle, dtime)`. It does not send `ServerEnvironment::getGameTime()` (u32)
  or `ServerMap::getSeed()` as one consistent clock sample.
- Stock presentation APIs already exist: `Server::setSky`/`SendSetSky`, `setClouds`/
  `SendCloudParams`, `SendHUDAdd`/`SendHUDChange`/`SendHUDRemove`, and `spawnParticle`/
  `SendSpawnParticles`. `SkyboxParams`/`CloudParams` are in `src/skyparams.h`; particle sending
  already radius-culls and uses single-packet protocol <50 or compressed batch protocol ≥50.

### Files and symbols to inspect or change

| File | Symbols | Target change |
|---|---|---|
| `factory_rust/src/sim/weather.rs` | **new** `WeatherState`, `WeatherSample`, `sample_weather`, `WeatherOverride`, view models | Stateless hash draws, override expiry, fixed-point production factors and bounded sky/cloud/HUD/particle views |
| `factory_rust/src/sim/power.rs` | `PowerNodeType`, `PowerNode`, constructors, `PowerGridManager` | Add `Wind = 5`; remove duplicate `is_dynamic` classification; compute typed solar/wind production from the current global sample |
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `daylight_factor`, `update_dynamic_generators`, `request_tick`, `TickResults` | Consume one `WorldClock`, update weather/production before power solve, tag results with generation + weather epoch and own override transactions |
| `factory_rust/src/ui/formspec.rs` | F14 consumer interface/test fixture | Expose actual current production and global `WeatherSample` to F14's later forms; F25 adds no parallel power-configuration system or per-node factor |
| `factory_rust/src/ffi.rs` | current `factory_set_time_of_day`, `factory_request_tick`; planned `factory_get_weather` | Replace split clock calls with one caught typed clock input; expose only the consumed read-only global weather view and delete obsolete signatures/mirrors |
| `src/factuanti/factory_bridge.h/.cpp` | `FactoryBridge::setTimeOfDay`, `requestTick`, weather view adapter | Capture `getGameTime`, `getTimeOfDayF`, `ServerMap::getSeed` together; forward typed input/readback and apply no game rules |
| `src/server.cpp` | `AsyncRunStep`, `onMapEditEvent`, `setSky`, `setClouds`, `SendHUD*`, `spawnParticle` | Supply one clock sample, remove solar/wind substring classification and apply bounded stock view models on change/join |
| `src/network/serverpackethandler.cpp` | command/forms security path | F02 generic admin authentication and stock packet adaptation only; F25 owns parsing/rules |
| `src/test/test_factuanti.cpp` | clock/layout/power/packet/recovery cases | Compiler layout checks, real clock/power/packet/adapters, admin auth, budgets and crash/recovery tests |

### Data / ABI changes

#### Authoritative clock and stateless draw

```rust
struct WorldClock {
    game_time: u64,       // ServerEnvironment::getGameTime() u32 widened; native-persisted seconds
    world_seed: u64,      // ServerMap::getSeed(), native-persisted map seed
    time_of_day: f32,     // existing normalized Environment::getTimeOfDayF()
    dtime: f32,           // existing server-step delta
}
struct WeatherSample {
    generation: u64,
    epoch: u64,
    state: WeatherState,  // effective state after optional override
    wind_milli: u16,      // 0..=1000, always automatic
    override_active: bool,
    override_expiry: u64, // 0 when inactive; otherwise mandatory game_time expiry
}
```

For domain `D`, compute `SHA256(D || world_seed_u64_LE || epoch_u64_LE)`, read the first eight bytes
as `draw_u64_LE`, and scale without floating point:
`scaled(draw, n) = ((draw as u128 * n) >> 64)`.

- State domain = `b"factuanti/weather/state/v1"`, `roll = scaled(state_draw, 100)`:
  Clear 0–49, Overcast 50–74, Rain 75–89, Storm 90–99 (weights 50/25/15/10, tunable balance).
- Wind domain = `b"factuanti/weather/wind/v1"`, `wind_milli = scaled(wind_draw, 1001)`.
  Bit 63 of the same wind draw selects cloud direction; it does not alter state or EU.
- If an unexpired override exists, replace only the state result. At
  `game_time >= override_expiry`, the override is inactive and automatic state resumes. Expiry
  addition and `highest_id + 1`-style arithmetic elsewhere use checked operations; overflow refuses
  the admin mutation read-only.

The current split FFI is replaced by one caught `factory_request_tick` input carrying `WorldClock`.
If the temporary C POD is used, its field order is `game_time:u64` (offset 0), `world_seed:u64`
(8), `time_of_day:f32` (16), `dtime:f32` (20), expected size 24; compiler-confirm both mirrors and
remove `factory_set_time_of_day` plus the old request signature/call sites/tests together.

#### Production and global view query

- Add `PowerNodeType::Wind = 5`; keep Pole 0, Generator 1, Consumer 2, Storage 3 and
  DynamicGenerator 4 unchanged. Constructors set the enum kind directly and delete `is_dynamic`.
  Base production comes from Rust content; current production is derived every tick before
  `PowerGridManager::tick`, not a persisted per-node weather multiplier.
- Wind uses the exact fixed-point formula above. Solar uses the exact daylight/weather formula
  above with u64 intermediates. Night produces zero; no negative/float-to-int wrap is allowed.
- Rust-native F14 view models call `FactorySim::weather_view()` and `power_production_at(pos)`.
  The consumed C++ formspec adapter uses caught read-only `factory_get_weather`, returning the same
  global sample, never a per-node factor. Its temporary POD order is `generation:u64` (0), `epoch:
  u64` (8), `override_expiry:u64` (16), `wind_eu:u32` (24), `wind_milli:u16` (28),
  `solar_factor_milli:u16` (30), `state:u8` (32), `override_active:u8` (33), expected size 40.
  Compiler-confirm or delete the POD with its consumer. Invalid handles/poison return `false`, not a
  neutral successful sample.

#### Override persistence and presentation

Rust snapshot/journal stores only:

```rust
struct WeatherOverride {
    state: Option<WeatherState>, // None = auto
    expires_at_game_time: u64,   // mandatory and nonzero for Some(state)
}
```

Every admin mutation is an immediate Rust-only prepared/commit batch under `EnvAutoLock` and the
§0.5 `SimWriteTransaction` (which acquires the Rust lock), with empty touched-native set, complete Rust delta,
generation and the current durable completed `next_intent_id` (no weather-driven reset/advance;
the session allocation high-water is not persisted). It bumps generation once at commit so old worker results cannot apply. Automatic
epoch samples are recomputed from native clock/seed and need no journal entry. Power/battery state
follows F08's existing Rust power-simulation home; derived current production and weather samples
are rebuilt, not duplicated as authorities.

`WeatherView` centrally defines complete regular-sky ARGB colors, cloud density/color/speed, one
bounded HUD text string and particle templates. Rust content records the verified
`SkyboxDefaults::getSkyDefaults/getSkyColorDefaults` ARGB constants as Clear's baseline (it does not
call C++ from Rust); other states apply Rust-owned presentation multipliers (tunable). Cloud density per mille
is **Clear 200, Overcast 550, Rain 800, Storm 1000** (tunable presentation). Cloud X speed in
milli-units is `direction * (2000 + 8000 * wind_milli / 1000)`, Y = 0; C++ only converts to stock
floats and calls existing setters. No custom skybox texture or packet is added.

### Implementation steps

1. **Replace clock/classification inputs.** Capture game time, seed, normalized time and dtime in one
   main-thread sample and pass it through one caught tick entry. Remove `setTimeOfDay`, old request
   signatures and C++ solar/wind name classification in the same change. Rust validates finite
   `time_of_day ∈ [0,1]`, finite nonnegative dtime and consistent generation/epoch before ticking.
2. **Implement pure `sim/weather.rs` draws.** Add golden SHA-256/scale functions, epoch computation,
   state weights, independent wind and override selection. No function accepts previous weather
   state, and no loop walks epochs. Include `weather_epoch` alongside generation in `TickResults`;
   a result is stale if either no longer matches.
3. **Integrate typed power production.** Add Wind 5, fix solar/wind constructors, remove
   `is_dynamic` and update every constructor/match/snapshot/migration consumer. Each main-thread
   tick computes one `WeatherSample`, updates every solar/wind node's current production using the
   fixed-point formulas, then runs the existing power solver. Delete C++ base-production decisions
   and any `weather_factor` field/cache found during the audit.
4. **Implement exact admin commands through F02.** C++ checks
   `Server::checkPriv(player->getName(), "factuanti_admin")` using the operator-provisioned existing
   auth backend before Rust parsing.
   Accept ASCII-case-insensitive full state names and canonicalize them; reject abbreviations,
   extra arguments, signed/fractional durations and overflow. `auto` clears the override; a state
   sets `expires_at_game_time = game_time + duration`. Commit immediately through the Rust-only
   journal path, log player/previous/new state/expiry/game time, then send confirmation only to the
   admin. There is no Lua `/grant`, shim, second auth DB or F17 dispatcher.
5. **Apply thin stock view adapters.** On player join and whenever effective state, wind, override
   or epoch changes, Rust emits a new view. C++ calls `setSky`, `setClouds` and adds/changes one
   session `HUD_ELEM_TEXT` weather element (bounded to 160 characters). It does not compute weather,
   production or transition logic and does not write `env_meta`.
6. **Bound particles.** Use individual `spawnParticle` requests, not persistent particle spawners.
   Every 250 ms of session presentation time, emit at most **4 Rain or 8 Storm particles per player**,
   **64 globally**, and **96 KiB of uncompressed serialized particle payload per player**; Clear and
   Overcast emit zero. Thus per-player rates are at most 16/32 particles/s and global rate at most
   256/s. Use deterministic round-robin player order and a radius cap of 32 blocks; drop excess with
   a diagnostic counter rather than borrowing from the next interval. Existing radius culling and
   protocol <50/≥50 packet paths remain unchanged. Particle scheduler/sequence is session-only.
7. **Persist/recover and remove obsolete paths.** F08 stores only override state+expiry and normal
   Rust power state. Test restart before/after expiry, `auto`, prepared/commit recovery, corrupt
   backup/quarantine and automatic derivation from the same native seed/time. HUD/particles are not
   saved. Delete old clock FFIs, C++ classification, duplicate dynamic flags/mirrors and update
   `factuanti-09-ffi-reference.md` to actual remaining interfaces.

### Tests

- **Rust tests:**
  1. Golden vectors cover both domain hashes, little-endian decoding/scaling, every weight range,
     epoch 0/boundary/large values and identical results across repeated runs. Instrument calls to
     prove O(1) and no previous-state/epoch recursion; state and wind draws vary independently.
  2. Wind tests at `wind_milli = 0/500/1000` produce exactly 20/40/60 EU and direct helper tests
     prove clamping below/above range. Solar tests cover night, zenith, all four factors, rounding
     and u32-max base without overflow.
  3. Enum tests freeze the new Weather 0–3 values and Power 0–5 values while proving existing power
     values 0–4 did not move; F21's fluid-enum regression tests prove existing fluid values did not
     move. Every constructor/match reports the correct kind and no `is_dynamic`/`weather_factor`
     path remains. Production updates before the power solver.
  4. Command parsing covers `auto`, every state, default 300, durations 1/3600, 0/3601/negative/
     fractional/extra args/overflow and case canonicalization. Expiry is exact at
     `game_time == expiry`; override changes state only and never changes the wind draw.
  5. Serialization contains only override state+expiry, not automatic current weather, previous
     state, per-node factors, HUD or particles. Recovery tests cover prepared/commit, primary/
     backup/corruption/quarantine and identical automatic samples after restart from same seed/time.
  6. View tests cover join/change-only updates, 160-character HUD bound, all particle count/rate/
     radius/byte caps, zero Clear/Overcast particles and deterministic round-robin under >16 players.
- **C++ adapter/integration tests (not yet run):**
  1. Compiler-confirm WorldClock size 24/offsets and WeatherView size 40/offsets if those PODs are
     consumed; otherwise prove them absent. Old clock signatures and C++ classification are gone.
  2. Real `Environment`/`ServerMap` input delivers one consistent seed/game-time sample. A clock or
     generation change between worker snapshot and result invalidates the complete result pair.
  3. Real solar/wind nodes match Rust EU each tick and `factory_get_weather` readback agrees with
     the Rust global sample. A small F14-consumer fixture proves current production + weather query
     composition; full F14 formspec acceptance remains in F14. Invalid handles, poison and deliberate
     panics return explicit errors and reset permits through RAII.
  4. Packet spies prove stock sky/cloud/HUD calls only on join/change and particle caps on both
     protocol <50 single sends and ≥50 batches, including serialized-byte limits and global load.
  5. Real `auth.txt` and SQLite provisioning tests accept only `factuanti_admin`; non-admin/extra
     arguments never mutate. Override/auto actions log expiry and survive restart/crash recovery;
     automatic weather needs no `env_meta` or Rust auto-state record.
  6. Run persistence crash points after prepare, before/after commit, checkpoint/truncation and
     during recovery, plus scale/latency measurements showing no persistence or presentation tick
     over 50 ms.
- **Stock-client acceptance (F09, not yet run):** with an unmodified client, observe deterministic
  epoch changes and matching solar/wind output before and after restart. As provisioned admin, run
  every state with default/custom durations, verify expiry and `auto`, sky/cloud/HUD/rain feedback
  and the read-only production/weather query fixture. Full F14 formspec acceptance is tracked in
  F14. Verify non-admin denial, particle budget behavior under many players and no custom protocol
  or active game Lua.

### Edge cases, security, persistence, bandwidth

- **Determinism:** fixed domain separators, little-endian integers and u128 scaling make automatic
  state/wind independent of platform float and hash-map iteration. Solar reuses the engine's
  normalized time-of-day input, then applies fixed-point factors; supported-target golden tests pin
  that existing daylight interface rather than claiming bit-identical `sin` across all platforms.
  Native seed/game time are the only automatic weather inputs; override expiry uses game time, not
  wall time.
- **Security:** only provisioned admins mutate override; parsing, duration and expiry are revalidated
  in Rust. Clients cannot submit weather through forms/HUD/particles. Admin actions are logged and
  confirmed only to the caller.
- **Persistence:** automatic state/wind/current production are derived; only override state+expiry
  and authoritative power state use Rust snapshot+journal. Recovery never invents an auto-state
  cache or overwrites newer native state with a historical image.
- **Bandwidth/CPU:** O(1) weather derivation per tick; sky/cloud/HUD only on join/change; hard
  particle count/global/byte/radius caps on every protocol path. No weather sample or particle
  template introduces a new client packet.

### Dependencies

- **F02, F08 and the existing solar/wind interfaces**, exactly as the roadmap register states.
- F02 is used directly for `/factuanti_weather`; there is **no F17 dispatcher prerequisite**. F08
  owns override journal/recovery. Existing `daylight_factor`, power grid and stock packet interfaces
  are consumed and corrected rather than duplicated.
- **F14 is a wave-3 consumer after F21/F25**, not a prerequisite. It supplies valves/power
  configuration forms that read current production plus the global weather view.

### Done criteria

- [ ] One authoritative clock/seed sample drives O(1) independent state/wind draws; golden tests
      prove deterministic epoch/restart behavior with no previous-state matrix or auto-save cache.
- [ ] New WeatherState values 0–3 and Power values 0–5 are frozen, existing power/fluid values are
      unchanged, and typed solar/wind production follows the exact fixed-point formulas before every
      power solve, with no `weather_factor`/`is_dynamic`/C++ classification path.
- [ ] Exact admin `auto` and state/duration syntax, default/range/expiry, existing auth provisioning,
      logging and F02 ownership pass; no F17 dispatcher exists.
- [ ] Only override state+expiry persists in snapshot+journal; restart, expiry, auto, prepared/
      commit/corrupt recovery and native seed/time reconciliation pass without duplicate state.
- [ ] Stock sky/cloud/HUD/particle views pass join/change, old/new protocol, count/rate/radius/byte
      and scale tests; the consumed query fixture exposes actual production plus global weather for
      F14 without making F14 an F25 prerequisite.
- [ ] Real C++ adapter and unmodified stock-client acceptance pass with unchanged protocol and Lua
      idle; no gameplay-heavy weather presenter remains. Full F14 forms are accepted in F14.

---

## Recommended implementation order and dependency notes

1. **Wave 2 after the wave-0/1 foundation:** implement **F15**, then **F20 → F21 → F22 → F23 → F25**
   in that order for a single implementer. F22 is independent of oil and may be parallelized after
   F11, but its map+player journal prerequisite must be satisfied. F23 follows F20/F21 so its delivered
   scanner includes ore and oil results. F25 is independent of F20–F24 and may be parallelized after
   F02/F08.
2. **Wave 3:** implement **F12 → F24**. F12 lands the shared canonical transfer path and retains/
   persists physical in-transit buffers with native configuration; F24 then adds the separate chest
   network using that unchanged transfer path. Implement **F14 after F21 and F25** (and its own F02/F08/F10 prerequisites);
   it consumes real valves, typed fluid ports and global weather rather than being their dependency.
3. Finish **fluid-consuming F11 recipes after F21**; F11's wave-1 vector item recipes and
   `FluidRequirement` format remain prerequisites, not completed current integration. F22's water
   requirement belongs to that wave-3 recipe work, not a private terrain fluid path.
4. **F17 owns only stats/give/teleport in wave 3 before F19.** F10/F23/F24/F25 use F02 directly;
   none consumes an F17 dispatcher and there is no F10/F17 cycle. F19 still waits for all of its own
   registered dependencies.
5. Every stateful feature lands its own tests, native/Rust storage reconciliation, required migration
   and F08 journal/recovery work in the same change. Read-only F23 instead proves that scanning
   creates no native or Factuanti-save delta. Wave labels are ordering, not permission to defer
   persistence or stock-client verification.

## Remaining uncertainties and verification limits

- **Verification:** as of the 2026-12-24 audit the direct Rust suite is **193/193 passed** and the
  C++ `[factuanti]` suite has **36 cases** (3 unexecuted; last recorded run 30/368). The F01
  node-classification registry now has a C++ consumer (the `Server::onMapEditEvent` reginfo
  dispatch), but real registration, emerge, adapter, crash/recovery, scale and stock-client
  criteria above remain unexecuted. Other dirty source and
  the untracked gangue PNG are present-to-verify WIP, never completed integration.
- **Tuning:** biome weights/depths, reservoir amounts/rates, recipe counts, landfill/scanner rates,
  weather epoch/weights/solar factors/cloud presentation and particle budgets are explicitly labeled
  tuning values. They require balance/performance acceptance but do not reopen the fixed safety and
  authority rules.
- **F03 numeric IDs:** exact new 300+ constants are not present in the current registry. F03 must
  assign and freeze them before content registration; this guide deliberately creates no parallel
  allocator. Any WIP save containing plain concrete ID 32 requires the specified F08 migration.
- **Protection integration:** current `INTERACT_USE` checks do not themselves authorize an entire
  landfill volume. F22 must reuse the actual F01/F02 ordinary-placement per-target protection path
  when it lands; no new Factuanti privilege or C++-only protection database is permitted.
