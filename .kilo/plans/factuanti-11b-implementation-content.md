# Factuanti — Implementation Guide 11b: Progression, Content, Factory Depth and Endgame (F10–F19)

**Status:** F10 — the progression rule engine, node `unlock_tier` mapping, read-only
tech-tree view AND the server-side enforcement (placement / craft / recipe / inventory-edit
refusal of locked content) — has **landed** (commit `3054eed51`, verified by the `f10_gates`
e2e scenario) — see the status banner below. F11–F19 remain PLANNED (aligned with the
approved `factuanti-roadmap.md`); no other feature in this guide is claimed to be
implemented.
**Authority:** roadmap §§4–10. Current source evidence is a snapshot; target rules are explicit.
**External constraints:** stock Luanti client, unchanged network protocol/packet layouts, idle game
Lua. Rust owns Factuanti rules, simulation and save format. Stock C++ keeps engine security,
native map/inventory/metadata storage, mapgen execution and stock packets. Factuanti C++ is only
a thin registration/event/canonical-snapshot/CAS/apply/packet adapter.

> **Status banner (audit 2026-12-24).** Rust suite now **193/193**; C++ suite **36 cases** (3
> unexecuted), last recorded 30/368. Landed since this guide's snapshot (uncommitted WIP): the F10
> progression rule engine (`content/progression.rs`: `tech_ceiling`, U1/U2/U3, ceiling table
> M0–M6, inert M5/M6 sinks), the node `unlock_tier` mapping for the 23 placeable nodes, the F10
> read-only tech-tree view + `/factuanti_tech` via the F02 command transport, the F06 full 24-craft
> player set, and the F08 persistence foundation. **F10 enforcement (server-side rejection of
> locked crafts/placements/recipes) has LANDED** (commit `3054eed51`; the `f10_gates` e2e
> scenario verifies refusal at ceiling 0 and the post-M0 unlock); F11–F19 are
> untouched. Execution order is in `factuanti-roadmap.md` §5.
`content/node_defs.rs` now exists for F01 exact-name classification of the current 37 nodes, with
three passing direct tests; feature-specific fields and nodes referenced below remain planned
extensions. Other dirty source and the untracked gangue PNG are **present-to-verify WIP**, never
completed integration. No journal-recovery, scale, latency or stock-client acceptance target is
claimed as verified. Re-grep source before implementing.
**Audience:** a less experienced LLM implementing one feature at a time. Every feature has current
evidence versus target, exact files/symbols, data formats, ordered steps, Rust tests, real C++
adapter tests, stock-client acceptance, edge cases/security/persistence/bandwidth, dependencies
and objective done criteria. Balance values have concrete defaults and are labeled as such.
**Symbol caveat:** files/symbols marked **new** or **planned** are proposed target names, not claims
that they exist. Every existing signature must be re-verified against source before implementation.

## 0. Mandatory shared contracts

### 0.1 Runtime authority, player edits, batches and panics

1. **Rust authority:** `factory_core` owns registries, recipes, progression, machines, belts,
   power, fluids, logistics, extraction/purity rules, scanner queries, terrain rules, weather,
   multiblocks, reactor, rocket, statistics and the Factuanti snapshot/journal format. It must not
   bypass engine security or claim a native mutation succeeded without the adapter's actual result.
2. **Thin C++ adapter:** register Rust content; forward typed player/map events; provide atomic
   canonical native snapshots and compare-and-swap (CAS); apply approved field-scoped changes;
   coordinate durable engine saves; emit stock packets from Rust view models. It contains no
   Factuanti game rule or second authoritative simulation.
3. **Player-edit veto:** for every client-originated edit to a Factuanti `nodemeta` inventory,
   `Server::handleCommand_InventoryAction` calls the F04 boundary
   `factory_inventory_edit_veto_locked` (a typed Rust allow/deny query — landed, F02 step 5)
   beside `check_inv_access` and **before** `a->apply(...)`. C++ checks distance/privileges/
   protection; Rust checks item/list/unlock/metadata rules. Denial applies nothing, increments no
   counter and triggers normal client prediction repair. A newly discovered path that cannot be
   intercepted is rejected for Factuanti lists. “Native-wins” never means applying an illegal edit
   and reverting it.
4. **Replacement:** when Rust replaces a path, delete the obsolete C++ hook, classification table,
   mirror, FFI, POD and assertion and update call sites/tests in the same change. Add a world
   migration **only when saved IDs or save layouts change**. Never leave two implementations alive.
5. **Hints and generations:** collect operation hints outside `EnvAutoLock` and the Rust simulation
   lock. Rust owns generations. Adapter-applied changes, packet-handler edits and `MapEditEvent`
   edits, including `TOSERVER_INVENTORY_ACTION`, are enumerated and reported; adapter-visible edits
   invalidate generations. Rejected no-ops, cosmetic-only packets and next-ID-only records do not bump
   generation. Actual adapter-visible mutations invalidate once at batch close, never per machine/
   intent. Worker results and deltas
   publish only for the current generation; stale results and deltas are discarded together and
   undrained older entries are purged.
6. **Engine-internal mutations:** mapgen, liquid-transform, falling-node and LBM mutations may
   bypass those hooks; do not claim they are reported. CAS revalidation against current native
   state and block-load reconciliation are their safety net. Test a liquid/map mutation between
   hint and commit.
7. **One transaction and one commit/close helper per drained batch:** never take one global-lock
   transaction per machine or intent. Acquire `EnvAutoLock` before the Rust simulation lock and hold
   one F04 `SimWriteTransaction` guard scope (landed — the owner-thread write guard; see
   `factuanti-09-ffi-reference.md`) across baseline, prepare, native apply/save/readback and the single
   `factory_batch_commit_locked` call. That helper verifies actual native readback against prepared
   hashes/results, durably appends the `committed` record itself, then applies the prepared Rust delta
   in memory, synchronizes derived mirrors, closes generation once when required, and returns actual
   results for stock publication. The caller never appends a second record, applies the delta,
   synchronizes mirrors or closes generation separately; it releases locks only after the helper
   returns and required stock publication completes. Every drained entry remains a hint and is
   revalidated individually in dry-run under those locks. The guard is only a locking/transaction
   adapter; it contains no game rules.
8. **Failure semantics:** expected `NoInput`/`OutputFull`/`NoFluid` outcomes are computed batch
   poststate. A validation failure **before** the durable `prepared` write leaves the previous
   committed state untouched. After `prepared`, any apply/readback mismatch, adapter failure or
   uncertain durability stops all mutation, leaves the exact record `prepared` and enters read-only
   §0.3 recovery. If the commit append fails or is uncertain, the helper has not mutated in-memory
   state or published results; leave `prepared` and enter read-only recovery. If the append succeeded
   but a later mirror/generation/close step fails, enter read-only recovery from the **committed**
   record and never blindly append again. For **prepared with no committed record**, recovery follows
   §0.3 exactly: roll forward only preimage-matching native stores, leave postimage-matching stores
   unchanged, then use the single helper to verify postimage readback, append the missing committed
   record itself and close the recovered Rust delta/mirrors/generation. For an **existing valid
   committed record**, recover directly from current native state plus the latest committed Rust
   deltas without calling the helper, appending or comparing current native state with historical
   postimages. Quarantine any neither/unreadable store. There is no aborted branch, preimage-
   restoration shortcut or improvised post-`prepared` partial/per-machine/per-intent durable rollback.
   Roadmap §8's per-intent isolation is implemented **before** `prepared` as a temporary-poststate
   savepoint, not as a durable abort branch.
9. **Cycle outcomes:** at commit, `NoInput` resets progress to **0**. `OutputFull`/`NoFluid` hold
   progress exactly at `recipe.time_ticks` (ready to commit) without consuming inputs or fluids.
   Never clamp restored counts, truncate output or partially apply a cycle.
10. **Panic containment:** release uses `panic = "unwind"`; catch at every `extern "C"` boundary.
    Wrap the Rayon worker body in `catch_unwind` plus an RAII guard that always resets
    `tick_in_progress` and permits. Poisoned locks and invalid handles return explicit errors.
    Test deliberate FFI and worker panics.
11. **Acceptance:** direct Rust tests alone are not acceptance for placement, crafting, mapgen,
    inventories or presentation. Every such feature requires real C++ adapter integration and a
    stock-client scenario through F09.

### 0.2 Storage homes and ordinary recovery (roadmap §6.2 — literal)

| Data class | Storage-of-record | Rust role and ordinary recovery |
|---|---|---|
| Map nodes, terrain and engine liquids | Engine map save | Rust supplies definitions/view models; engine-internal changes use CAS and block-load reconciliation. |
| Player inventories | Engine player save | Pre-apply Rust veto for Factuanti interactions; accepted edits are native-wins inputs. |
| Machine/chest native inventories | Engine map/metadata save | Rust owns transfer/production rules and derived mirrors, not a second inventory authority. **Native values win ordinary recovery.** |
| Finite ore/oil remaining counters in node metadata | Engine map/metadata save | Rust owns extraction/purity rules and derived caches only. **Native metadata wins ordinary recovery once initialized.** Absent metadata stays explicitly `Uninitialized` for read-only views; no second authoritative counter is persisted in the Rust snapshot/journal, and bounded transient journal images are recovery data only. |
| Chest configuration in nodemeta | Engine map/metadata save | Rust rebuilds its mirror from native config. |
| Physical sorter/merger/splitter configuration in nodemeta | Engine map/metadata save | Rust rebuilds derived configuration mirrors from native config; configuration is not moved into the Rust save. |
| Machine progress, belts and physical sorter/merger/splitter buffers in transit, power/fluid simulation, progression, statistics, weather override, reactor/rocket state and `next_intent_id` | Rust `<world>/factuanti_sim.dat` snapshot plus `<world>/factuanti_journal.log` | Restore from the latest valid committed snapshot plus committed journal deltas. Physical logistics configuration remains native nodemeta; only its in-transit items live here. F12 retains and persists the approved physical buffers; F24's chest network is separate. |
| Derived connectivity, network IDs, mirror caches and adapter high-water marks | No independent home | Rebuild after load; never authoritative. Rebuilding a mirror never initializes absent deposit metadata. |

Native-wins therefore applies to **all native-stored inventories and initialized finite counters**
during ordinary recovery, not only player edits. Approved physical sorter/merger/splitter in-transit
items are the explicit Rust-owned exception; their configuration remains native. Rust-only work since
the last valid committed record may be lost, but an ambiguous native/Rust mismatch is never guessed:
follow §0.3 or quarantine.

#### Deposit initialization (roadmap §6.6 — fixed)

Absent required ore/oil fields are explicitly **`Uninitialized`**; initialized zero is valid
exhaustion, while partial or contradictory present fields are corrupt. Read-only scanners and
mirror/block-load rebuilds never create metadata and report **no authoritative amount** for absent
fields. Any deterministic calculation is attempt-local input to an approved locked initialization,
never an authoritative read-only preview.

For **ores**, the first approved F16 normal inspection or F07 drill/manual extraction initializes
identity/type, purity, max and remaining from deterministic content, world seed and position inside
a locked F08 batch under `EnvAutoLock` then the Rust lock. Inspection initializes **without
decrement**; extraction initializes and decrements in the **same atomic postimage**. For **oil**, v1
has no inspection initializer: only the first approved F21 pump extraction initializes and decrements
in one atomic postimage. Every refusal initializes nothing. Concurrent first users revalidate the
native hash and evolving poststate, so exactly one initialization transition succeeds and no double
decrement is allowed. Only the first approved ore inspection is a mutating F08 batch; subsequent
inspections/views are read-only. F07 owns the shared initialization codecs, F16 owns only the
player-facing **ore** inspection, and F21 owns oil pump extraction. Native apply/save/readback and
the single `factory_batch_commit_locked` sequence remain exactly as specified in §0.3.

### 0.3 Canonical batch journal, durability and recovery (roadmap §6.3 — literal)

Every production, extraction or transfer batch that changes native Factuanti state together with
authoritative Rust state uses this protocol. Rust-only batches use the same prepared/committed
records with an empty touched-native set. Accepted player-only edits use the pre-apply veto and
native-wins rule; if they intersect an in-flight batch, the same locks serialize them and the batch
revalidates.

#### Canonical native images

A native store is the smallest independently saveable/reloadable engine unit touched by a batch.
Its versioned canonical form is field-scoped; SHA-256 covers logical fields, never compressed bytes.

- **Map block:** key = block position. Include every node content ID, `param1`, `param2`, all
  gameplay-relevant node metadata key-values, inventory list names, slot indices, item IDs, counts
  and item metadata. Exclude lighting banks, timestamps, compression and unrelated entities.
- **Player:** key = player ID. Include only touched inventory lists, slots, item IDs, counts and
  item metadata. Exclude position, breath, timestamps and other volatile fields. Apply/recovery
  writes only these canonical fields, never a whole stale player file.

Each journal entry contains canonical preimages/postimages and their SHA-256 hashes, a monotonic
`batch_id`, generation, a **complete Rust poststate delta** sufficient to reconstruct every touched
Rust class from the previous committed snapshot, and `next_intent_id`. A prepared record is capped
at **8 MiB**; prepared plus commit marker, including headers, is also at most **8 MiB**. Journal
images are temporary recovery data, not a second inventory or deposit-counter authority. The complete
prepared poststate includes the exact operation results needed to reconstruct stock publication; the
committed record references that prepared delta by hash, so recovery reuses the recorded results/view
and never recomputes game decisions from newer current native state. Stock packets are derived
publication, not game authority: recovery may regenerate them from the recorded committed view without
reapplying a functional Rust delta more than once and without claiming network exactly-once delivery.

#### Batch sequence

The initial correctness bound is **256 operations or 8 MiB of journal data**, whichever comes
first; split larger work before preparation. The 256 value is a test cap, not a production
throughput target. Production may tune the operation cap upward only within the 8 MiB prepared cap
and the maximum 50 ms group-commit window.

1. **Collect hints outside locks.** The 50 ms group window never holds `EnvAutoLock` or the Rust
   simulation lock.
2. **Establish a durable baseline under `EnvAutoLock` then the Rust lock.** Compare each touched
   store's live canonical hash with the adapter's recorded last-durable hash. Skip the flush only
   when equal; otherwise durably save that store, including accepted unsaved edits, and reload or
   otherwise verify its durable canonical contents. Capture preimage hashes before mutation. A
   crash before `prepared` needs no batch recovery; ordinary engine save semantics apply.
3. **Dry-run and prepare against the same locked snapshot.** Rust revalidates every operation and
   computes the complete actual poststate, including expected refused/held outcomes. Atomically
   persist `prepared` with baseline images/hashes, the complete Rust delta and `next_intent_id`.
   Validation failure before this durable write leaves the previous committed state untouched.
4. **Apply and save native stores under the same lock scope.** Apply exactly the validated
   field-scoped postimages and durably save every affected store. Production uses **one grouped
   durable transaction per database per batch**: one for all touched map blocks and, when touched,
   one for player stores. Map and player databases are distinct; cross-database atomicity is not
   assumed and mixed-image recovery handles a crash between them. Acknowledge an engine save only
   after its durable write succeeds. Any apply mismatch or uncertain durability stops all mutation,
   leaves the record `prepared` and enters read-only mode.
5. **Commit and publish through the single helper.** After every touched native postimage is durable
   and read back with the expected hash/actual result, call `factory_batch_commit_locked` under the
   same lock scope. The helper verifies that actual native readback against the prepared hashes and
   results, then atomically appends the `committed` record **itself** for the same `batch_id`,
   referencing the prepared Rust delta by hash and repeating `next_intent_id`; the caller never
   appends separately. Only after that durable append succeeds does the helper apply the prepared
   Rust delta in memory, synchronize derived mirrors from verified native readback, close generation
   once when required, and return actual results for stock-packet publication. The caller performs no
   second append, delta application, mirror synchronization or generation close, and releases locks
   only after publication. If the append fails or is uncertain, there is no in-memory mutation or
   publication: leave `prepared` and enter read-only recovery. A post-commit close failure enters
   read-only recovery from the committed record, never a blind re-append. A valid committed record
   never rolls newer native state back.

At most one unresolved `prepared` record may exist. Startup recovery finishes before new mutations,
and the single lock scope excludes later batches while one is unresolved. Milestone, admin and
shutdown close immediately. `next_intent_id` is written in **every committed batch**.

#### Retention, checkpoint and I/O budget

- Production storage is `<world>/factuanti_sim.dat` (current snapshot plus at most one backup,
  each hard-capped at **32 MiB**) and `<world>/factuanti_journal.log` (hard-capped at **16 MiB**,
  including headers and commit markers). A prepared+commit pair is at most **8 MiB**. Total
  Factuanti persistence is at most **80 MiB**, excluding native engine saves.
- Checkpoint synchronously between one commit and the next prepare when **total journal bytes**
  reach **8 MiB** or at the **60 s** close. The next prepare waits for compaction. Truncate only
  after the new snapshot is durable, through that snapshot ID. Never discard a prepared record
  before its commit or quarantine. Exceeding a cap stops mutation read-only rather than truncating
  state.
- A correctness-test single-file rewrite is bring-up only and enforces the equivalent bound of two
  32 MiB snapshots plus two 8 MiB records. Production requires an append-only checksummed
  prepared/commit journal with periodic atomic snapshot compaction, per-database grouped saves and
  durable-hash baseline skip.
- At 20 TPS, target at most **20 ordinary durable batch commits/s** (50 ms grouping), ordinary p95
  **<10 ms**, scheduled checkpoint/compaction p95 **<50 ms** reported separately, and **no
  persistence-induced tick over 50 ms**. Checkpoint latency also counts toward that tick limit.
- Measure actual operation rate/active fraction; do not infer it from 50,000 machines at 20-tick
  cycles. Measure the 32 MiB snapshot cap with 50K machines, 20K belts, 5K power nodes and 2K fluid
  nodes. Missing a recovery, cap, latency or 20 TPS requirement fails scale acceptance; do not
  weaken recovery or claim targets from micro-benchmarks.

#### Recovery algorithm

Start read-only and load durable native stores plus the newest valid Rust snapshot and journal.

- **No unresolved prepared:** load the latest valid committed snapshot, apply committed journal
  deltas and load native stores. Native stores win their classes; Rust save wins Rust-only classes;
  rebuild derived state. Current native contents may differ from old journal postimages after later
  valid play. **Never roll native state back to a historical committed postimage.**
- **Prepared, no valid committed record for the same `batch_id`:** compare every touched durable
  native store's canonical hash with prepared preimage/postimage hashes:

| Durable stores | Required action |
|---|---|
| Every store matches preimage | No batch write survived. Write every postimage and durably save all touched stores; the helper verifies readback, appends the missing committed record itself and closes the recovered batch. |
| Every store matches postimage | Native apply is already durable but no committed record exists. Call `factory_batch_commit_locked`; it verifies readback, appends only that missing committed record itself and closes. The recovery caller never appends separately. |
| Mixed preimage/postimage | Roll forward only preimage-matching stores, leave postimage-matching stores unchanged and durably save; the helper then verifies readback, appends the missing committed record itself and closes. |
| Any store matches neither or is unreadable | Quarantine the whole world read-only. Never overwrite, clamp or guess. |

After roll-forward **in this no-valid-committed branch only**, verify every touched store against its
postimage hash and call `factory_batch_commit_locked` in recovery mode. It revalidates actual readback
against the prepared hashes/results, appends the `committed` record itself with the same `batch_id`,
Rust poststate and `next_intent_id`, then applies the prepared Rust delta to the recovered in-memory
state, synchronizes derived mirrors from verified readback and closes generation once when required.
The recovery caller performs no separate append, delta application, mirror sync or generation close;
no stock publication occurs until recovery completes. Before invoking the helper, recovery rechecks
that no valid committed record exists for that `batch_id`; if one is found, it switches to the valid-
committed branch below instead of calling the helper or comparing current native state with historical
postimages. Repeated recovery is idempotent because each store is accepted only as an exact preimage
or postimage. There is **no aborted branch after prepared** and at most one unresolved prepared record.

- **Valid committed record:** it proves all native postimages were durable before commit. Use current
  native state (native-wins) and Rust state reconstructed from the latest valid snapshot plus committed
  deltas, then rebuild derived mirrors/session generation. Do **not** call `factory_batch_commit_locked`,
  append another record, require current native state to match a historical postimage or repair native
  stores from that postimage. A post-commit close failure follows this committed-record recovery path,
  never a second append or helper re-close; stock publication waits until the whole recovery succeeds.
  It may then use the exact recorded committed results/view. Functional progression/statistics/launch
  deltas restore exactly once from the valid snapshot plus subsequent committed deltas; recovery never
  invokes a caller-side functional sink again or claims network exactly-once delivery.
- **Backup/corruption:** try primary snapshot/journal, then a backup only when its recorded native
  baseline still matches durable native stores **and no newer valid committed journal delta exists**.
  Otherwise quarantine read-only. Never start fresh, empty progression or clamp counts over a
  corrupt or newer save. Only a legitimate new world with neither primary nor backup starts fresh.

Rust writes snapshot/journal directly using bounded little-endian serialization, checksums, atomic
snapshot replacement and durable journal appends. C++ supplies the world path, canonical native
snapshots and durable engine-save coordination; it owns no second Factuanti save format.

**Required crash tests for every stateful feature:** after baseline flush, after prepare, during
each native database save, before commit append, during or with uncertain commit-append durability,
after durable append but before/during in-memory close, and after a post-commit close failure; also
during checkpoint/truncation and recovery itself. Cover the feature's machine
transfers, player extraction/interaction, deposit or inventory decrement/output, milestone delivery
where applicable, and restart. Append failure/uncertainty must produce no in-memory mutation or
publication; post-commit close failure must recover from the committed record without a second
append. Recovery must never duplicate items; work not covered by a valid journal is explicitly
reported, never silently reconstructed.

### 0.4 Transitional ABI and canonical transfer contract

Numeric assignments are transitional internal aids, not external compatibility requirements:

| Assignment | Value | Owner |
|---|---:|---|
| `DeltaType::MinerExtractRequest` | 10 | F07 (11a) |
| `DeltaType::TransferIntent` | 11 | F12/F24 |
| Next unassigned delta type | 12 | — |
| `MachineType::Inserter` | 10 | F12 |
| `MachineType::Reactor` | 11 | F18 |
| `FluidNodeType::Valve` | 6 | F14 |
| `FluidNodeType::FuelFiller` | 7 | F21 (11c) |
| `PowerNodeType::Wind` (logical) | 5 | F25 (11c); F14 consumes |

The target `WeatherState` discriminants are **new and fixed**, not aliases of power/fluid values:

```rust
pub enum WeatherState {
    Clear = 0,
    Overcast = 1,
    Rain = 2,
    Storm = 3,
}
```

Existing power discriminants `Pole=0`, `Generator=1`, `Consumer=2`, `Storage=3`,
`DynamicGenerator=4` and existing fluid discriminants `Pipe=0`, `Pump=1`, `Tank=2`, `Boiler=3`,
`Turbine=4`, `Refinery=5` remain unchanged. Wind adds logical `PowerNodeType::Wind = 5`; the approved
fluid additions `Valve = 6` and `FuelFiller = 7` likewise do not renumber existing values. F25 owns
these weather values and stateless draws; F14 only consumes them, and no per-node `weather_factor` is
permitted.

Internal Rust recipes use vectors. Wave 1 fixes `FluidRequirement`; a **4-input/4-output FFI
payload is transitional only while an adapter requires it**. F21 owns the type-safe fluid-network
API in wave 2; fluid-consuming F11 recipes follow in wave 3. Any temporary payload actually used
has compiler-confirmed size/offsets and is deleted with its consumer.

**Common locked adapter boundary (planned 11a names, not current API claims):** general recipe
cycles, including F21 refinery cycles, use the Rust `RecipeCycleOperation` implementation of
`BatchOperation`; F21 pump/reservoir/fluid-network operations, F12/F24 transfers and other stateful
features use their own `BatchOperation` codecs. All use `factory_batch_prepare_locked`,
`factory_batch_commit_locked` and `factory_batch_recover_locked` inside the single `EnvAutoLock` →
`SimWriteTransaction` scope for the drained batch.
`factory_batch_commit_locked` is the **single commit/close helper** specified in §0.3 step 5: it
verifies actual native readback against prepared hashes/results, durably appends `committed` itself,
then applies the prepared Rust delta in memory, synchronizes derived mirrors, closes generation once
when required, and returns actual results for stock publication. `factory_transfer_result_locked`
and `factory_sync_machine_inventories_locked` are internal operations invoked by that helper. The
caller performs no Rust-delta application, second append, mirror/generation close or independent
transaction/generation ownership.
`NativeBatchAdapter` only captures canonical stores, CAS/applies approved fields, coordinates durable
saves and returns actual hashes/results for the helper's verification. Rust `BatchOperation` codecs
own every recipe, refinery, transfer and other game decision. Approved feature operation codecs such
as F07's miner and deposit-initialization codecs may run only inside these common calls; they are not
independent transactions or generation owners. Do not invent feature-specific C++
`factory_cycle_*`/`factory_refinery_*` rules drivers, unlocked equivalents or per-machine
transactions; delete obsolete ones with their consumers. Guides 11a, 11b and 11c use this same
`SimWriteTransaction` (landed — see `factuanti-09-ffi-reference.md`) and common locked boundary;
never add a second guard or unlocked alias.

F12 and F24 share one logical transfer model, whether Rust-native or a temporary FFI POD:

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

- `from_slot`/`to_slot = -1` means first fitting slot for chest/logistics moves; a nonnegative slot
  is exact for inserters. Out-of-range slots and coordinates are status 4 and are never truncated.
- Statuses: **0 applied, 1 source changed, 2 destination limited/full, 3 metadata skip, 4 invalid,
  5 stale generation, 6 duplicate/replayed intent**. Partial moves leave leftover at source and
  report actual `moved`. For each intent, the first matching outcome wins in this exact order:
  ID>=A invalid 4; ID<C or duplicate batch ID status 6; stale generation 5; other structural/role/
  slot/coordinate/item validation status 4 for an issued ID; source changed 1; metadata skip 3;
  destination limited/full 2; otherwise applied 0.
- Let **A** be the session **allocation high-water** and **C** the durable **completed/replay
  high-water** (`next_intent_id`). A new save starts with durable `next_intent_id = C = 0` and `A = 0`,
  so the first issued ID is 0. A is the exclusive next ID to issue under the Rust lock and advances
  only by checked issuance; it is session-only and never a replay authority. C is persisted in every
  committed batch, never decreases, and is not A. After restart, `A = C =` the recovered durable next
  value; during live play A may be newer than C. An ID `>= A` is invalid status 4 (never issued).
  Otherwise, `ID < C` or a duplicate within the batch is status 6; an issued ID in `[C, A)` remains
  eligible for the subsequent generation, structural and native revalidation. **Only never-issued IDs
  are excluded from retirement**; an issued structural/status-4 request is retired like other expected
  refusals.
- Drain a bounded local batch (default 256 for correctness tests), sort ascending IDs and retire each
  issued ID exactly once, including applied moves and expected status-1/2/3/4/5 refusals, excluding
  **only** never-issued IDs; a repeated/status-6 ID never moves C backward. If `h` is the highest
  issued ID retired by the batch, compute `C_prepared = max(C_previous, checked(h + 1))`, or keep
  `C_previous` when no issued ID is retired. Prepare `next_intent_id = C_prepared` in every nonempty
  intent batch, even when every intent is refused; an empty drain creates no record, and every other
  committed batch repeats current C. Prepared and committed records repeat the identical value. Only
  after the single commit helper's durable append does its post-append Rust-delta application set
  `C = C_prepared`; retirement never persists or advances A. An older undrained ID below the new C
  subsequently receives status 6 and must be regenerated as a fresh hint/ID. Gaps are not corruption,
  and a never-issued status-4 ID cannot block a later valid issued ID.
- In-flight messages, session A, the in-memory C cache and adapter replay caches are session-scoped
  and have no independent persistent home; C's authoritative durable value is persisted as
  `next_intent_id`. After restart, old messages are discarded, never automatically
  replayed, and `A = C =` recovered durable next. An allocated ID that never reached `prepared`
  (**never-prepared**) may be reused **only as a fresh post-restart intent** with fresh generation and
  native revalidation, because no native apply was allowed; it is never an automatic replay, and a
  live session never reuses an ID. Once `prepared` exists, recovery restores its exact IDs/results/C
  before allocation resumes: the single helper finalizes the batch only when the committed record is
  missing; an existing valid committed record is recovered directly from current native state plus
  committed deltas, without helper re-close or append. Cross-restart idempotency rests on the journal,
  durable C and native revalidation, not disposable caches.
- Intents use the generation-checked result stream; no independent poll side queue exists. Use **one
  adapter transaction per drained batch**. Revalidate every intent individually and isolate its
  expected refusal/actual result with a pre-`prepared` temporary-poststate savepoint, as roadmap §6.4
  requires. The single `factory_batch_commit_locked` verifies actual native readback/results against
  the prepared hashes/results, appends `committed` itself, then applies the prepared Rust delta,
  encodes actual transfer results through internal `factory_transfer_result_locked`, synchronizes
  full native mirrors through internal `factory_sync_machine_inventories_locked`, closes generation
  once when required, and returns actual results for stock publication. The caller does not append,
  apply the Rust delta/advance A or C, synchronize mirrors or close generation separately; rejected
  no-ops and C-only retirement without adapter-visible native mutation do not bump generation. An
  unexpected post-`prepared` failure follows §0.3, including append-failure and post-commit-close
  recovery, never a per-intent durable rollback or a second transaction/generation owner.
- Clients never submit an intent or authoritative ID, source, destination, slot or count directly.
  A formspec slot choice is only a typed request that Rust revalidates; it is not permission to
  construct a native transfer.

### 0.5 Current evidence and dirty-WIP register

The following is current evidence, not target approval. Dirty files are present-to-verify WIP.

| Current evidence | Source/status and target consequence |
|---|---|
| Recipes are 2-input/2-output arrays; machines have 4 input + 4 output slots | `factory_rust/src/sim/recipe.rs`, `content/recipes.rs`, `sim/machine.rs`. F11 generalizes recipes to Rust vectors; only a temporary adapter payload remains bounded 4x4. |
| Legacy worker consumes inputs at cycle completion and mirrors `CycleComplete` 2x2 to C++ | `sim/machine.rs` `tick_process`, `sim/delta.rs`, `factory_bridge`. Replace and delete the legacy consumer/path; do not preserve it as authority. |
| Dirty WIP has count-aware `find_output_slot(item, needed)` and `reserved = self.output` simulation | `factory_rust/src/sim/machine.rs` diff. **Present-to-verify hint only**; it is not commit authority. Complete tests and retain only as a Rust dry-run hint if useful. |
| Dirty WIP `stack_limit` falls back to 99 for unknown IDs and `.min(limit)` clamps remain in output/input paths | `sim/machine.rs`, `sim/mod.rs` diffs. **Non-compliant WIP:** F03/F04/F11 must replace unknown-ID fallback with explicit rejection and remove every clamp/truncation, even though direct Rust tests pass. |
| Dirty WIP adds `ItemRegistry::id_space()` / `factory_item_id_space()` and C++ `buildItemMaps()` iterates that ID space | `content/items.rs`, `ffi.rs`, `src/factuanti/factory_bridge.cpp` diffs. Representative high/sparse-ID C++ round-trips now pass. `factory_item_count()` remains entry count; F03 must complete dynamic every-entry checks, the unified plain/node-backed registry and real server-path tests. |
| Dirty WIP marks the boiler as both machine and fluid node | `factory_rust/src/nodes.rs` diff (`group_factory_machine = 1` with fluid group). **Present-to-verify:** prove idempotent metadata/registration and exactly one tick; do not claim completed integration. |
| `factuanti:stone` is node-backed rather than a plain item in the current registry | Current `content/items.rs`/node definitions. F03 supplies one stable unified registry entry and stack limit; F11 consumes it without a duplicate item, alias map or unknown-ID default. |
| `factuanti:concrete` is currently plain item 32; no concrete node definition was found in the inspected `nodes.rs` | Current `content/items.rs`/`nodes.rs`; 11c F22 plans the node-backed unified entry and any required F03/F08 conservation migration. **Present-to-verify, not completed integration.** F11 resolves F03 identity and never hardcodes/duplicates ID 32 or reverses F22's dependency on F11; terrain engineering remains in 11c. |
| Progression has 7 milestones; milestone 5/6 reference nonexistent placeholder node names | `content/progression.rs` `load_milestones()`. F10 keeps IDs stable but replaces placeholder conditions with functional F18/F19 event sinks; no placeholder nodes. |
| Actual tiers: tier 0 = coal (2), raw coal (200–203); tier 1 = 10–26, raw iron/copper/limestone (208–227), gangue (260); tier 2 = 30–36, 40–41, 50–51, 60–61, raw silica/silver (232–243); tier 3 = 70–74, 80–83, 90–91, raw gold/uranium (248–259); tier 4 = rocket parts (100–104) | Enumerated from `content/items.rs` `tier:` fields. Existing unlock lists name concentrate IDs only; raw IDs appear in no unlock list. F10's tier-ceiling rule prevents a raw-ore lockout. |
| Battery charge cap is per network; per-node priority is unused | `sim/power.rs` (`CHARGE_RATE_PER_TICK = 100`, `DEFAULT_PRIORITY = 128`, dead-code priority). F14 moves configuration/solver rules to Rust. |
| Legacy C++ classifies solar type 4, wind static Generator type 1 at 40 EU/tick; solar/wind/battery lack formspecs | `src/server.cpp` `onMapEditEvent`, `factory_rust/src/nodes.rs`. Delete legacy classification when Rust logical wind type 5/global weather lands. |
| Fluid networks currently choose a “dominant type”; no valves exist | `sim/fluid.rs`. F21 owns the wave-2 type-safe fluid API; F11/F14 consume it and never use dominant-type checks. |
| No inserter, underground belt/pipe, module, copy/paste, stats/admin command, multiblock, reactor or rocket implementation exists | Current `nodes.rs`, `sim/`, `ffi.rs`, `src/factuanti/`. All are target work, not completed features. |
| `add_machine` unconditionally pushes into `machines_by_chunk` | `sim/mod.rs` current/diff inspection required before implementation. Treat duplicate-tick hazard as present-to-verify; F12 step 1 must prove and fix idempotence for F16. |
| Mapgen is `flat`; ores are scatter and limestone is not strata; existing mapgen test checks registration only | `games/factuanti/game.conf` has one active `mg_name = flat`; `src/factuanti/ore_registration.cpp` `ORE_DEPOSITS[]`; `src/test/test_factuanti.cpp`. F15 requires Rust definitions, declarative registration and real emerge tests. No unimplemented Rust mapgen callback is assumed. |
| Legacy depletion replaces ore with stone at zero; uranium has `light_source: 0`; `NodeChange` exists without a Rust emitter | `factory_bridge.cpp` `applyMinerOreDepletion`, `nodes.rs`, `sim/delta.rs`. F07 owns extraction rules over the native counter; F16 uses Rust view models and deletes legacy presentation logic. |
| `Map::setNode` preserves node metadata; legacy delta swaps suppress map-edit re-registration | Verified in `src/map.cpp` (`set_node_in_block`/`setNodeNoCheck`) and legacy `m_applying_deltas` guard. F16 must prove the same properties through the replacement thin CAS adapter. |
| `factuanti_item_gangue.png` is an **untracked 16×16 PNG** | `games/factuanti/textures/` and `git status`. **Present-to-verify WIP:** engine decode and stock-client render have not been run. Do not call it missing or add a duplicate; enumerate all textures. |
| Current `texture:`/`tile("...")` filename audit | A read-only audit of `content/items.rs` and `nodes.rs` found every currently referenced filename present in `games/factuanti/textures/`; this is not an engine decode/render proof or a substitute for dynamic enumeration after new content. F16's medium/low/active and other new variant assets are not yet defined and must be added and validated, not reported as currently missing existing files. |
| PlayerSAO metadata is not a reliable persistence home | Previous source audit: `PlayerSAO::getStaticData` is fatal and RemotePlayer saving does not serialize SAO metadata. Re-verify before use. F13 clipboard/settings therefore use Rust snapshot/journal state, not SAO metadata. |
| Direct Rust tests pass **193/193**; the current C++ `[factuanti]` suite passes **36 cases (3 unexecuted), last recorded 30/368** | Executed in this audit. These suites do not prove WIP compliance, journal recovery, every C++ adapter path, stock-client acceptance or scale targets. |
| Release profile currently sets `panic = "abort"`; dev sets unwind | Verified in `factory_rust/Cargo.toml`; current `ffi.rs` comments also describe the old abort behavior. **Present-to-verify WIP:** F04 must change release to unwind, catch every boundary/Rayon worker with RAII reset and replace stale comments/tests before claiming containment. |

---

## 1. F10 — Team-shared progression, tech tree and server-enforced unlocks

> **Status (updated — LANDED, commit `3054eed51`):** the rule engine is no longer staged —
> `content/progression.rs` (ceiling table M0–M6, U1/U2/U3, inert M5/M6 sinks), node
> `unlock_tier` mapping, the read-only tech-tree view and `/factuanti_tech` via the F02 command
> transport, **and the server-side enforcement**: locked crafts/placements/recipes/inventory
> edits are refused before mutation, recipe lists are unlock-filtered, and node-backed item tiers
> mirror `unlock_tier` (the craft gate). Verified by the `f10_gates` e2e scenario (refusal at
> ceiling 0 → M0 by a real coal dig → post-M0 unlock). Its storage half landed with WP1: the F08
> progression section (5) is captured and restored. This was WP5 / steam-slice increment 1.

**Priority:** P1. **Wave:** 1. **Dependencies:** F02, F06, F08. **No F17 dependency.**

### Objective and non-goals

Implement world/team-shared progression in Rust: milestones unlock item tiers, recipes and machine
placement; a read-only tech formspec shows state; locked content is refused before mutation.
F10 owns `/factuanti_tech` through F02's generic engine command/auth/packet adapter.

Non-goals: per-player tech trees, client/protocol/Lua changes, placeholder reactor/rocket nodes,
C++ progression rules, or any F17 dispatcher/ownership cycle. F18/F19 later supply functional event
sources; F10 does not depend on them or on F17.

### Current evidence

- `content/progression.rs` `load_milestones()` returns 7 independent milestones;
  `MilestoneUnlocks.items` and `GameItem.tier` are dead code. `FactorySim::check_milestones()`
  evaluates conditions independently in ID order and tracks completed IDs/counters.
- `set_machine_recipe()` checks only machine type; formspec recipe lists are not unlock-filtered.
  Legacy C++ placement/craft hooks call `noteNodeBuilt` without Rust unlock decisions.
- Existing unlock lists reference concentrate IDs only; raw ore IDs appear in no list. The actual
  tier enumeration in §0.5 shows why “listed IDs or tier 0” would permanently lock raw ores.
- `DiscoverOre` uses base concentrate IDs while players mine raw grade IDs. F07 must map raw ->
  base in Rust before discovery; F10 acceptance exercises the real dig path.
- Current milestone 5/6 conditions reference nonexistent `factuanti:nuclear_reactor` and
  `factuanti:rocket_launched` nodes. Roadmap wave 4 requires milestones from functional events.

### Files/symbols to inspect or change

| File | Symbols |
|---|---|
| `factory_rust/src/content/progression.rs` | `Milestone`, `MilestoneUnlocks`, `load_milestones()`, tier-ceiling/unlock queries, functional event sinks |
| `factory_rust/src/content/items.rs` | `GameItem.tier`; consume F03 unified IDs |
| `factory_rust/src/nodes.rs` | Rust node `unlock_tier` definitions |
| `factory_rust/src/sim/mod.rs` | `check_milestones`, recipe/placement/craft decisions, actual functional-event handling |
| `factory_rust/src/ui/formspec.rs` | Existing `build_node_formspec`; **planned** `build_tech_tree_formspec` and unlock-filtered machine recipe view models |
| `factory_rust/src/commands/tech.rs` | **New F10-owned** `/factuanti_tech` parser/handler/view request; no shared dispatcher |
| `factory_rust/src/sim/batch.rs` | **New logical** progression poststate delta for F08 snapshot/journal batches |
| `src/server.cpp`, `src/network/serverpackethandler.cpp` / F02 adapter | Generic typed command/event forwarding, the actual `check_inv_access` lambda/`Server::checkPriv()`/protection and stock packets; no tech parser or unlock rules |
| `src/craftdef.h` | Declarative registration of Rust-supplied crafts only |

### Data formats and rules

- Replace `MilestoneUnlocks.items` with `unlocks_up_to_tier: u8`; keep milestone IDs 0–6 stable.
- **Rule U1:** `item_unlocked = tier == 0 || tier <= ceiling`, where `ceiling` is the maximum
  `unlocks_up_to_tier` over completed milestones (0 if none). Maximum makes completion order
  irrelevant. Resolve IDs through F03, never a local map.
- **Rule U2:** a recipe is unlocked iff every used item input/output is unlocked and every fluid
  requirement's source machine/fluid is unlocked. Water/steam are available once their pump/boiler
  is unlocked at tier <=1.
- **Rule U3:** placement requires `node.unlock_tier <= ceiling`; tier-0 nodes are always placeable.
- **Rule M1:** milestones are independent conditions evaluated in ascending ID order, each fires
  exactly once, and no milestone requires its predecessor. “Exactly once” means one authoritative Rust
  completed-ID/counter transition in the helper-applied committed delta after actual-result verification
  and durable append, restored idempotently from snapshot plus subsequent committed deltas; it is not a
  network-packet exactly-once claim. Tests, steps and done criteria all use this same rule.

| ID | Target condition | Ceiling |
|---|---|---:|
| 0 | `DiscoverOre(coal base ID 2)` | 1 |
| 1 | Build `factuanti:steam_turbine` (`unlock_tier = 1`) | 2 |
| 2 | `ProducePower(10_000)` from actual committed production | 2 |
| 3 | Build `factuanti:solar_panel` (item 60, tier 2) | 3 |
| 4 | `ProduceItem(processor ID 73, 1)` from actual committed output | 3 |
| 5 | **New functional sink:** F18 reports actual committed reactor EU production | 4 |
| 6 | **New functional sink:** F19 reports actual committed rocket launch | 4 |

Circularity: M0 needs tier-0 coal; M1's turbine is unlocked at ceiling 1; M3's solar panel at
ceiling 2; M4's processor at ceiling 3; F18's core uses `unlock_tier = 3` and its fuel chain is
available at ceiling 3; F19's tier-4 parts require M5's ceiling 4. Raw iron/copper/limestone and
gangue unlock at ceiling 1, raw silica/silver at 2, raw gold/uranium at 3. No raw variant is locked
out. M5/M6 event sinks may be tested synthetically in F10, but real firing is accepted only in
F18/F19; F10 does not depend on those features.

`ProgressionState` (completed IDs, production/discovery/built counters) belongs to Rust
snapshot/journal storage. A milestone batch includes its complete Rust poststate delta and
`next_intent_id`; native inventory/map changes use canonical images in the same batch when touched.
Functional sinks compute their event/milestone changes in Rust's temporary batch poststate. The helper
verifies the actual native/operation result against that prepared poststate, durably appends `committed`,
then applies the progression delta; the caller never invokes a functional sink or mutates progression
after the return. Helper-returned results drive normal stock publication; recovered committed views
keep on-demand tech formspecs current without re-invoking sinks or automatically replaying historical
milestone broadcasts.

### Ordered implementation steps

1. Replace item unlock lists with the ceiling table and implement U1/U2/U3/M1 as single Rust
   functions; delete the old lists rather than keeping two sources of truth.
2. Add Rust node `unlock_tier` definitions, including steam turbine 1, solar/wind/battery 2 and
   reactor core 3; expose them to placement decisions without changing stock node registration
   protocol. F12/F14/F19 add their fixed node tiers through this same already-defined interface,
   not through a parallel progression path.
3. Gate recipe selection and formspec filtering with U2 in Rust. Filtering is UX only; every typed
   submit revalidates server-side.
4. Forward authenticated placement/craft events to Rust. Rust returns allow/deny; the adapter
   applies only that actual decision through native prediction/inventory CAS and stock packets.
   For client inventory edits, invoke the Rust veto beside `check_inv_access` **before**
   `a->apply`; reject every unvetted Factuanti path.
5. Keep independent ascending-ID milestone evaluation and exactly-once authoritative transitions.
   Move production accounting to helper-verified actual F11/F12 batch results, never hints, and include
   completed IDs/counters in the same prepared Rust delta that the helper applies after durable append.
6. Replace placeholder M5/M6 conditions with functional event sinks in Rust batch operations. F18/F19
   later compute these sink deltas only from actual reactor EU/launch results verified by the helper;
   callers do not invoke sinks after commit. Do not add placeholder nodes or reverse dependencies.
7. Implement F10's own `/factuanti_tech` Rust handler and read-only view model through F02's
   generic adapter. It is available to every player and contains no admin mutation. Do not route it
   through F17.
8. Persist progression in Rust snapshot/journal with explicit migration only if saved layout
   changes. Add milestone-transition/publication crash tests from §0.3 and delete legacy C++ progression hooks/
   mirrors/FFI and call sites in the same change.

### Tests

- **Rust:** tier boundaries including raw iron/gangue after M0 and every raw tier; ceiling is max
  when M3 completes before M1; out-of-order independent milestones fire exactly once; locked
  recipe/placement/craft decisions; circularity table; functional M5/M6 sinks ignore placeholder
  build names and fire once for synthetic actual events; tech parser/view model is read-only.
- **C++ adapter:** typed command/event forwarding preserves engine security; locked decisions cause
  no native mutation and emit prediction repair/stock refusal; inventory veto occurs beside
  `check_inv_access` before `a->apply`, and an unvetted path is rejected; no C++ unlock parser/
  classification table remains.
- **Journal/crash:** crash milestone delivery after baseline, prepare, each database save, before
  commit append, during/uncertain commit append, after durable append before/during in-memory close,
  after post-commit close failure, checkpoint/truncation and during recovery. Append failure applies
  and publishes no milestone. Post-commit close failure uses direct committed-record recovery without
  helper re-close or blind re-append; the completed ID/counter restores exactly once. Recovery does not
  automatically rebroadcast a historical milestone, while on-demand tech views show the committed
  state. Repeat recovery is idempotent and never duplicates a functional milestone transition, item or
  broadcast; no network exactly-once claim is made. Backup use requires matching native baseline and no
  newer committed delta.
- **Stock client:** a fresh player cannot select/place/craft locked content; mining raw coal through
  the real dig path completes M0, unlocks raw iron and the documented next recipes, and
  `/factuanti_tech` updates without reopening. Restart/restart-recovery preserves exactly-once state.

### Edge cases, security, persistence and bandwidth

- A formspec open during milestone completion refreshes from the Rust view model; filtering never
  substitutes for enforcement. Missing F07 raw->base mapping is an integration failure caught by
  the real dig acceptance test.
- Clients cannot submit completed IDs, ceilings, unlock decisions or functional events. C++ retains
  engine security; Rust revalidates every mutating command.
- Native inventories/counters follow §0.2 native-wins ordinary recovery; progression follows Rust
  snapshot/journal recovery. Ambiguous mismatches quarantine rather than starting empty progression.
- Only seven v1 milestone broadcasts are expected; tech formspecs are generated on demand. Batch
  work and journal bytes follow §0.3 caps/budgets.

### Dependencies

F02 supplies secure generic command/event adaptation, F06 supplies real crafting/survival
acquisition, and F08 supplies the snapshot/journal batch format. F03/F04 provide unified content and
transaction integrity, while F09 proves the real client path. F18/F19 later provide functional event
sources only; neither they nor F17 is a prerequisite for F10.

### Done criteria

- [ ] U1/U2/U3/M1 are single explicit Rust rules; raw ores of every tier are unlockable and the
      circularity table passes.
- [ ] Locked crafts, placements, recipe selections and inventory edits are refused before mutation,
      with real adapter and stock-client tests.
- [ ] Milestones are independent, ascending-ID evaluated and order-independent for unlocks; each
      authoritative completed-ID/counter transition occurs exactly once in the helper-applied committed
      delta across journal crash/recovery tests, without automatic historical rebroadcast or a network
      exactly-once claim.
- [ ] M5/M6 use only Rust functional sink deltas from helper-verified actual results, with no caller-
      side sink invocation, placeholder nodes or F18/F19 reverse dependency.
- [ ] F10 owns `/factuanti_tech` through F02, all players read-only; there is no F17 dispatcher,
      prerequisite or F10/F17 cycle.
- [ ] Progression uses Rust snapshot/journal storage and §0.3 backup/quarantine rules; obsolete C++
      paths are deleted with call-site/test updates and migration only for saved layout changes.

---

## 2. F11 — Recipe capacity and complete production chains

**Priority:** P1. **Wave:** 1 for vector item recipes and the fixed `FluidRequirement` format;
wave 3 for fluid-consuming recipes after F21. **Roadmap dependencies:** F03, F04, F06, F10;
F08/F09 are required by the delivery wave and acceptance harness. Fluid recipes additionally
consume F21; oil content remains in 11c.

### Objective and non-goals

Generalize recipes beyond the current two-input/two-output arrays, make every cycle conserve items
and fluids, and complete the documented concrete, steel, solar-panel and electronics chains. Rust
owns recipe content, unlock checks, cycle decisions, production accounting and save deltas. The
thin adapter only supplies native snapshots, CAS/apply and actual results.

Non-goals: a C++ cycle/commit game driver, a second recipe registry, fixed two-slot logic, a
permanent 4x4 gameplay limit, silent truncation/clamping, fluid stored in item slots, a dominant
fluid-type check, or a new network protocol/Lua path. F21 owns the type-safe fluid-network API and
refinery/fuel-filler behavior; this section only consumes its interface in wave 3.

### Current evidence versus target

- `factory_rust/src/sim/recipe.rs` defines `RecipeSlot`, `Recipe { inputs: [RecipeSlot; 4],
  outputs: [RecipeSlot; 4], time_ticks, machine_type }` and `RecipeRegistry` (widened from 2×2
  to 4×4 in `d43fc778c`). `content/recipes.rs` `RecipeBuilder::add`/`add_multi`/`add_multi3`
  constructs those arrays. The target is vector-backed Rust
  content with stable recipe IDs and no positional ID derivation.
- `RecipeBuilder::slot` currently turns an unknown name into an empty slot; `add_multi` can retain
  a partially valid recipe. That is not conservative content loading. Target: unknown IDs/names,
  zero counts, duplicate recipe IDs and invalid machine/type combinations fail content validation
  explicitly; no unknown item receives a default stack limit.
- The 16-chain ingredient content has since landed (`d43fc778c`): steel takes coal as a real
  separate input, cement/concrete take the required aggregate, solar panels are glass + silver +
  copper, circuit boards are wafer + copper plate, processors are wafer + circuit board, advanced
  circuits are processor + gold wire, etc. What remains for F11 is the **format and the
  guarantees**, not the ingredients: the vectors/`FluidRequirement` shape, fail-closed loading,
  capacity/conservation against the real target lists and the cycle-commit contract below. The
  ingredient tables below are the target format.
- `sim/machine.rs` `tick_process` currently checks inputs, advances mutable Rust progress and
  consumes/produces at completion; `sim/delta.rs` `CyclePayload` and C++
  `FactoryBridge::applyCycleComplete` mirror a bounded 2x2 mutation. These are replacement paths.
  Dirty WIP `find_output_slot`/`reserved` is a useful **hint only**; its unknown-ID 99 fallback and
  `.min(limit)` clamps are non-compliant even though the direct Rust tests currently pass 193/193.
- Native machine/chest inventories are engine map/metadata storage in the target. Rust may keep a
  derived mirror for simulation, but must rebuild/confirm it from canonical native snapshots and
  actual batch results; it must not independently mutate native inventories.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/recipe.rs` | `RecipeSlot`, `Recipe`, `RecipeRegistry`; replace array fields with vectors and add validated `FluidRequirement` |
| `factory_rust/src/content/recipes.rs` | `RecipeBuilder`, `load_all_recipes`; make content fail closed and install the exact chains below without renumbering existing IDs |
| `factory_rust/src/content/items.rs` | Consume F03's unified plain/node-backed registry, including one `factuanti:stone` entry and `stack_max_of`; do not add a stone alias or fallback limit |
| `factory_rust/src/sim/machine.rs` | `Machine`, `tick_process`, `find_output_slot`, `produce_to_output`; turn mutation into hints/dry-run poststate and remove clamps/fallbacks |
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `TickResults`, `request_tick`, `apply_results`; publish generation-checked hints and commit only actual batch results |
| `factory_rust/src/sim/cycle.rs` | **New planned Rust module** for `CycleDecision`, complete input/fluid/output dry-run and actual-result application; use F04's one batch executor rather than creating a second executor |
| `factory_rust/src/sim/batch.rs` / F08 | **New logical interface** for prepared/committed Rust deltas, canonical native images and `next_intent_id`; F08 owns the concrete persistence implementation |
| `factory_rust/src/ui/formspec.rs` | Recipe selection and status view models; filter by F10 unlocks but revalidate every submit |
| `factory_rust/src/ffi.rs` | Use only the common planned `factory_batch_prepare_locked`/`factory_batch_commit_locked`/`factory_batch_recover_locked` boundary and any transitional bounded payload with a real consumer; catch every boundary and delete obsolete payloads/calls with that consumer |
| `src/factuanti/factory_bridge.cpp/.h` | `applyCycleComplete`, inventory mirror helpers and old cycle deltas are deletion/migration targets; retain only planned thin `NativeBatchAdapter` canonical snapshot/CAS/apply/save/actual-result adaptation under `SimWriteTransaction` |
| `src/factuanti/machine_inventory.cpp` | `createMachineMetadata` remains an idempotent native storage helper, not a recipe or capacity authority |
| `src/test/test_factuanti.cpp`, F09 scenarios | Real native adapter, crash/recovery and stock-client chain acceptance; no claim that these have already run |

### Data formats and ABI changes

New logical Rust types (not claims about existing PODs):

```rust
pub struct Recipe {
    pub id: u16,                         // stable; never derived from Vec position
    pub inputs: Vec<RecipeSlot>,         // item slots only
    pub outputs: Vec<RecipeSlot>,        // item slots only
    pub fluid_requirements: Vec<FluidRequirement>,
    pub time_ticks: u32,                 // > 0
    pub machine_type: MachineType,
}
pub struct FluidRequirement {
    pub fluid_type: FluidType,           // None is invalid in a requirement
    pub amount: u32,                     // > 0; F21 discrete fluid units
}
```

- Wave 1 fixes this format and lands item-only execution. `fluid_requirements` is empty for wave-1
  executable recipes. A recipe with a nonempty requirement is content-valid but not executable
  until F21's wave-2 API and the wave-3 fluid-chain slice land. Never run a waterless fallback.
- Rust vectors have no two-slot or four-slot semantic limit. Current native machine lists still
  have four input and four output slots; capacity is checked against the **actual target lists**,
  aggregating repeated item IDs and simulating all outputs together. A future machine with different
  list sizes uses the same rule.
- A temporary adapter payload may have four item inputs, four item outputs and separate fluid
  fields only while a real consumer requires it. More entries than that payload can represent are
  rejected with a typed error, never truncated. Expected POD sizes/offsets are **compiler-confirmed
  expectations**: generate/check `sizeof` and `offsetof` assertions from the actual mirrors; never
  hand-edit a guessed size into a static assertion. Delete the payload, mirrors and assertions when
  the consumer disappears.
- Existing published recipe IDs remain stable. Append new recipes with new IDs; do not reuse an ID
  for different ingredients. Changing internal Rust layout or removing an FFI does not itself
  require a world migration. F08 supplies a conservation migration only if saved recipe IDs or save
  layouts change.
- Resolve `concrete`, `stone`, `gangue_gravel` and every other plain/node-backed ingredient through
  F03's stable unified identity; never hardcode the current WIP plain `factuanti:concrete = 32` or a
  future node-backed ID as a second item. If F22's later node registration changes saved IDs, F03/F08
  own the conservation migration under 11c, including recipe references and item metadata, while
  preserving F22's dependency on F11. F11 does not design terrain engineering.
- Fluids are never inserted into `inputs`/`outputs`, and item stacks never represent water, steam,
  crude oil or fuel. F21's typed component/port API is the only fluid authority; no “dominant type”
  comparison is allowed.

### Exact production content

Times below retain current content values where available and are **balance defaults**, not new
measured facts. Water amounts are also balance defaults in F21 discrete units. Item names resolve
through F03; IDs are shown only where already verified in current source.

| Product / machine | Required item inputs | Required fluid | Output | Time |
|---|---|---|---|---:|
| Lime / Furnace | `limestone` x1 | — | `lime` x1 | 40 ticks |
| Cement / Mixer | `lime` x2 | Water 10 | `cement` x1 | 60 ticks |
| Concrete, stone aggregate / Mixer | `cement` x1 + unified `stone` x2 | Water 10 | `concrete` x2 | 80 ticks |
| Concrete, gangue aggregate / Mixer | `cement` x1 + `gangue` x2 | Water 10 | `concrete` x2 | 80 ticks |
| Steel / Furnace | `iron_ingot` x2 + `coal` (ID 2) x1 | — | `steel_ingot` x1 | 120 ticks |
| Steel / ElectricFurnace | `iron_ingot` x2 + `coal` (ID 2) x1 | — | `steel_ingot` x1 | 60 ticks |
| Glass / Furnace | `silica` x2 | — | `glass` x1 | 60 ticks |
| Silicon / ElectricFurnace | `silica` x4 | — | `silicon` x1 | 120 ticks |
| Wafers / Assembler | `silicon` x1 | — | `wafer` x2 | 100 ticks |
| Solar panel / Assembler | `glass` x2 + `silver_ingot` x1 + `copper_plate` x2 | — | `solar_panel` x1 | 200 ticks |
| Circuit board / Assembler | `wafer` x1 + `copper_plate` x2 | — | `circuit_board` x1 | 80 ticks |
| Processor / Assembler | `wafer` x2 + `circuit_board` x1 | — | `processor` x1 | 150 ticks |
| Gold wire / Assembler | `gold_ingot` x1 | — | `gold_wire` x2 | 40 ticks |
| Advanced circuit / Assembler | `processor` x1 + `gold_wire` x2 | — | `advanced_circuit` x1 | 180 ticks |
| Copper plate / Furnace or ElectricFurnace | `copper_ingot` x1 | — | `copper_plate` x1 | 40 / 20 ticks |
| Electric motor / Assembler | `wire` x4 | — | `electric_motor` x1 | 120 ticks |

The two concrete recipes are alternatives selected by their actual aggregate input; neither may be
registered as an aggregate-less or waterless recipe. The old simplified recipes are replaced, not
left as bypasses. Existing purification, smelting and rocket-part recipes remain subject to the
same vector/capacity rules; F21 replaces the legacy item-input oil refinery path in 11c rather than
this guide inventing a second oil design.

### Cycle commit contract

F11 consumes F04/F08's single batch mechanism. Worker progress and output-reservation calculations
are hints only. For each drained machine hint, under one `EnvAutoLock` then Rust-lock batch scope:

1. Capture the current canonical native inventories/metadata and Rust generation. Revalidate recipe
   ID, machine type, F10 unlock, module snapshot (F13), power and progress. Apply earlier operations
   in the same temporary batch poststate before validating the next operation.
2. Before a cycle is ready, no item or fluid is consumed and no output reservation is authoritative.
   For every server progress hint, the main-thread dry-run revalidates native item inputs and power:
   missing required items gives `NoInput` and resets progress to **0**; `NoPower` holds current
   progress. Only when both are valid does it apply the server-computed progress delta in the
   temporary poststate, up to `time_ticks`. Fluid and complete-output checks are ready-commit checks
   below; before ready they consume nothing and do not fabricate a `NoFluid`/`OutputFull` hold.
3. At a ready-cycle commit, revalidate **all native item inputs, all typed fluid requirements and
   complete output capacity before consuming anything**. Use this deterministic outcome order:
   stale/invalid first; missing item input gives `NoInput` and resets progress to **0** (the same
   rule already applied to pre-ready hints); `NoPower` then holds current progress (`time_ticks` when
   ready); missing fluid gives `NoFluid` and holds progress exactly at `time_ticks`; insufficient
   complete output capacity gives `OutputFull` and holds progress exactly at `time_ticks`. Thus
   `NoInput` always wins over power/fluid/output holds, and combined failures have one tested result.
4. Only an approved full poststate consumes exact item inputs, deducts exact typed fluid volume and
   creates every output. It then resets progress to 0 and records actual production/statistics and
   milestone events once. `NoInput`, `NoFluid` and `OutputFull` consume nothing and create nothing.
   No output is partially written and no restored count is clamped.
5. Prepare the complete Rust delta and canonical native pre/postimages, including
   `next_intent_id`, through `factory_batch_prepare_locked` and §0.3. The thin adapter
   CAS-revalidates and applies only approved fields, then returns actual native readback/results to
   the single `factory_batch_commit_locked` call. That helper verifies the readback against prepared
   hashes/results, durably appends `committed` itself, then applies the prepared Rust delta in memory,
   synchronizes derived mirrors through its internal `factory_sync_machine_inventories_locked`
   operation, closes generation once when required, and returns actual results for stock publication.
   The caller does not append, apply the delta, synchronize mirrors or close generation separately.
6. Expected refusals/holds are part of the computed batch poststate. A validation failure before
   `prepared` changes nothing. An unexpected native mismatch, adapter failure or uncertain durability
   after `prepared` stops the whole batch, leaves the exact record `prepared` and enters read-only
   §0.3 recovery. Commit-append failure/uncertainty produces no in-memory mutation or publication;
   a post-commit close failure recovers from the committed record without a blind re-append. For a
   prepared batch with no committed record, recovery follows §0.3's exact all-pre/all-post/mixed table
   through the same single helper or quarantines. An existing valid committed record follows the
   direct current-native/latest-committed-delta branch without helper re-close or append; never
   improvise a per-machine partial commit or post-prepared rollback.

### Ordered implementation steps

1. Land F03's unified registry first. Remove `stack_limit`'s unknown-ID 99 fallback, every
   `.min(limit)` inventory clamp, stone aliases and dense positional lookups. Make recipe content
   loading fail on unknown names/IDs instead of emptying a slot.
2. Convert `Recipe` and `RecipeRegistry` to stable-ID vectors and add the fixed
   `FluidRequirement` format. Validate nonempty inputs/outputs, positive counts/time, known machine
   types and fluid types, and duplicate IDs at startup.
3. Replace the simplified ingredient tables with the exact table above. Keep recipe IDs stable and
   add new IDs for new variants. Mark fluid recipes non-executable until their F21 wave-3 slice;
   remove the old bypass recipes in the same content change.
4. Convert `tick_process` and miner/production producers to generation-checked hints. Implement the
   Rust dry-run in the planned cycle module, including repeated-item aggregation, complete output
   simulation and the exact outcome order above. Retain dirty count-aware reservation only as a
   tested hint if it remains useful.
5. Wire the single F04/F08 `factory_batch_prepare_locked` → native CAS/apply/save/readback →
   `factory_batch_commit_locked` path, with `factory_batch_recover_locked` at startup. The commit
   helper alone verifies readback, appends `committed`, applies the prepared Rust delta, syncs mirrors,
   closes generation once when required and returns actual results for publication; the caller does
   no second append or close. Do not add a C++ gameplay commit loop or invented `factory_cycle_*`
   prepare/commit rules trio. Delete obsolete cycle mirror application, direct worker-to-public-queue
   deltas and dead POD/FFI paths with call-site/test updates.
6. Update formspec recipe lists and status views from Rust. Filtering is UX only; every selection
   and every native inventory edit passes the F10/F02 server-side checks and the pre-apply veto.
7. Land wave-3 fluid recipes through F21's typed API, including atomic fluid revalidation/deduction
   in the same batch as item inputs and outputs. F21 refinery/fuel-filler slices consume the same
   `factory_batch_prepare_locked`/`factory_batch_commit_locked` boundary and Rust operation codecs;
   do not invent `factory_refinery_*` rules calls. Keep their implementation and oil details in 11c.
8. Add snapshot/journal persistence and the complete crash matrix. Native inventories remain
   native-wins during ordinary recovery; Rust progress and production deltas restore from the
   latest valid committed record. Execute migration only for saved ID/layout changes.

### Tests

- **Rust rule/content tests:** dynamically validate every recipe and stable ID; prove vectors can
  represent more than two entries; verify every ingredient/fluid/time row above; reject unknown
  IDs, zero counts, duplicate IDs and temporary-payload overflow without truncation. Test repeated
  output IDs, shared slots, exact stack limits and the absence of the old 99 fallback/clamps.
- **Rust cycle tests:** successful commit consumes/produces exactly once; pre-ready and ready
  `NoInput` reset to 0; pre-ready `NoPower` holds current progress and consumes nothing; missing
  fluid/full output before ready consume nothing and create no hold, then ready `NoFluid` and
  `OutputFull` hold exactly at `time_ticks` with byte-identical inputs/fluids/outputs. Test the stated
  precedence for combined failures at both progress phases and exact server-delta advancement capped
  at `time_ticks`. Two machines sharing one fluid component cannot spend the same volume in one
  temporary batch poststate.
- **Generation/CAS tests:** change a native input, fluid level or output slot after the hint/drain;
  revalidation returns the actual hold/refusal and never overwrites the newer native edit. Inject a
  pre-`prepared` validation failure and prove byte-identical prior state; inject a post-`prepared`
  partial adapter failure or uncertain durability and prove stop/read-only recovery with exact
  all-pre/all-post/mixed roll-forward or quarantine, never a rollback branch. Separately inject
  commit-append failure/uncertainty and prove no in-memory delta, mirror/generation close or stock
  publication; inject a post-commit close failure and prove recovery from the committed record with
  no blind second append.
- **Journal tests:** after baseline, prepare, each map/player database save, before commit append,
  during/uncertain commit append, after durable append before/during in-memory close, after
  post-commit close failure, checkpoint/truncation and during recovery, restart a cycle and verify no
  duplicated inputs, outputs, fluid, production counts, milestones or publication. Test
  primary/backup/quarantine rules and never start fresh over corruption.
- **Real C++ adapter tests:** use actual node metadata inventories and canonical hashes; prove CAS
  success, native-edit revalidation, complete-capacity refusal, grouped per-database saves, actual
  readback verification against prepared hashes/results, exactly one helper-owned commit append and
  one helper-owned mirror/generation close per drained batch, with no caller-side second close.
  Audit that no C++ recipe or cycle rules remain.
- **Stock-client acceptance (F09):** without admin items, produce steel with iron + coal, solar
  panels with glass + silver + copper plates, circuit boards/processors/advanced circuits with the
  exact ingredients, and both concrete variants with water through the real fluid interface. Fill
  outputs, remove inputs and restart at each stage; observe holds/refusals and conservation with an
  unmodified client and idle Lua.

### Edge cases, security, persistence and bandwidth

- A client may request a recipe selection but never supplies authoritative ingredient counts,
  fluid deductions, output capacity or production totals. Formspec filtering is not enforcement;
  unvetted inventory paths reject Factuanti lists before `a->apply`.
- Metadata-bearing stacks must be preserved by the native CAS postimage. If an adapter cannot
  represent a required metadata-aware result, refuse the operation explicitly; never strip metadata
  to make a cycle fit.
- Native machine/chest inventories and finite counters follow §0.2; Rust progress, recipe state and
  statistics follow §0.3. A corrupt/newer save never falls back to empty recipes, fresh progression
  or clamped counts.
- Rebuild recipe/formspec lists on open, selection or unlock changes, not every tick. Any new
  paginated list uses at most 64 entries per page (UI default) and existing stock formspec packets;
  batch/journal caps and latency budgets remain those in §0.3.

### Dependencies

F03 unified IDs/limits, F04 stack/container/generation and batch integrity, F06 real crafting and
survival acquisition, F10 unlocks, and F08/F09 persistence/acceptance are prerequisites. F21 is a
prerequisite only for fluid-consuming execution; F12 automates input/output but is not required for
manual wave-1 recipe tests. F13 supplies module snapshots to later cycle prepares; F17 consumes
actual production results and never owns recipe rules.

### Done criteria

- [ ] Recipes are stable-ID Rust vectors with the fixed `FluidRequirement` and F03 unified
      plain/node-backed identities; no two-slot logic, unknown-ID default, stone/concrete duplicate or
      alias, hardcoded WIP concrete ID, clamp or active simplified bypass remains.
- [ ] Every concrete/steel/solar/electronics row above is registered with exact ingredients and is
      reachable through the real survival/unlock path; fluid recipes wait for F21 and never run
      waterless.
- [ ] Ready commits revalidate native items, typed fluids and complete output capacity before any
      consumption; exact `NoInput`/`NoFluid`/`OutputFull` behavior and whole-batch failure rules
      pass Rust and real adapter tests.
- [ ] Journal crash/recovery, backup/quarantine, native-wins ordinary recovery and no-duplication
      tests pass; migration occurs only for saved ID/layout changes.
- [ ] Real C++ adapter and unmodified-stock-client chain tests pass with Lua idle and no protocol
      change; obsolete C++ cycle paths and dead FFI/PODs are deleted with call-site/test updates.

---

## 3. F12 — Node-based inserters and underground belts/pipes

**Priority:** P1. **Wave:** 3. **Roadmap dependencies:** F01, F02, F04, F08; F03's unified
registry and F09's real-client harness are also required. Underground fluid endpoints consume
F21's wave-2 type-safe API. F24 follows this feature in wave 3 and reuses this module.

### Objective and non-goals

Add ordinary-node inserters and paired underground item/fluid endpoints with conservative,
server-authoritative transfers. Implement the roadmap's canonical transfer/replay contract once in
Rust and share it with belts, machines, chests, rocket submissions and F24. Retain the approved
physical sorter/merger/splitter in-transit buffers as Rust-owned F08 state while their configuration
stays native. Native C++ remains responsible for native inventory/metadata storage and atomic
snapshot/CAS/apply operations; Rust owns validation, intent IDs, game rules, mirrors and persistence
decisions.

Non-goals: direct Rust mutation of native inventories, a C++ transfer rules engine, a second F24
executor or poll queue, robots/custom entities, client-supplied authoritative coordinates or counts,
fluid mixing, abstract logistic-network design (11c), removing/replacing the approved physical
buffers or merging them into F24's separate chest network, or a protocol/Lua change.

### Current evidence versus target

- `sim/belt.rs` `eject_machine_outputs`, `tick_belts` and `resolve_transfer` currently mutate Rust
  machine/logistics state and emit inventory deltas; `sim/logistics.rs` has a second direct transfer
  resolution path. `sim/machine.rs` currently treats its arrays as the legacy source of truth.
  Target: native machine/chest inventories are storage-of-record, Rust mirrors are derived, and all
  native-boundary moves use the shared transfer contract. Rust-owned belt items, underground queues,
  and physical sorter/merger/splitter buffers in transit remain Rust snapshot/journal state under
  roadmap §6.2; their physical logistics configuration remains native nodemeta.
- `FactorySim::add_machine` in `sim/mod.rs` currently inserts into `machines` and unconditionally
  pushes the position into `machines_by_chunk`; it also creates the machine's power node. Duplicate
  placement/delta events can therefore cause duplicate ticking. This is present-to-verify WIP, not a
  proven idempotent integration. F16 depends on the required fix in step 1 below.
- `MachineType` currently ends at `Purifier = 9`; no inserter or underground endpoint exists.
  `Server::onMapEditEvent` currently classifies several node roles by name substrings and couples
  machine placement to power registration. Target: Rust node definitions supply the role and
  `MachineType::Inserter = 10`; C++ only forwards typed events and performs approved native storage.
- `sim/delta.rs` currently has a public delta queue and `NodeChangePayload` pointer-style transport;
  `TickResults` in `sim/mod.rs` carries generation and snapshots but not a canonical transfer
  envelope. Target: type-11 intents travel inside generation-checked `TickResults`; no independent
  transfer poll side queue exists.
- No canonical `TransferIntent`/`TransferResult`, underground pairing, inserter formspec or real
  native move adapter exists. All such symbols below are planned target interfaces unless explicitly
  identified as current evidence.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/transfer.rs` | **New shared Rust module:** `TransferIntent`, `TransferResult`, validation, ascending-ID batch dry-run, replay/high-water rules and actual-result application; F24 imports this same module |
| `factory_rust/src/sim/inserter.rs` | **New:** inserter due hints, orientation/slot resolution and power/state view models |
| `factory_rust/src/sim/belt.rs` | `Belt`, `BeltItem`, `tick_belts`, `eject_machine_outputs`, `resolve_transfer`; replace direct native-boundary mutations with shared intents and preserve Rust-only transit state |
| `factory_rust/src/sim/logistics.rs` | `tick_logistics`, `resolve_logistics_transfer`; consume the shared validator rather than maintaining a second executor |
| `factory_rust/src/sim/mod.rs` | `FactorySim`, `TickResults`, `add_machine`, `remove_machine`, `request_tick`, `apply_results`; make registration idempotent and carry generation-checked intents |
| `factory_rust/src/sim/machine.rs` | Add `MachineType::Inserter = 10`; keep inserter power coupling through the existing machine placement path, with no recipe-cycle behavior |
| `factory_rust/src/content/node_defs.rs`, `nodes.rs` | **New/extended Rust content:** inserter and underground endpoint definitions, orientation, inventory lists and unified obtainable IDs |
| `factory_rust/src/ffi.rs`, `types.rs` | Use the common locked batch boundary plus `factory_transfer_result_locked`/`factory_sync_machine_inventories_locked`; only temporary transport PODs while a real C++ consumer exists, compiler-confirmed and deleted with it |
| `src/factuanti/factory_bridge.cpp/.h` | Planned thin `NativeBatchAdapter`/`SimWriteTransaction`: canonical native snapshot/CAS/move/apply/save/actual-result adapter only; delete direct inventory game rules and duplicate mirrors |
| `src/server.cpp`, `src/network/serverpackethandler.cpp` | Forward typed map/inventory events; retain engine security and invoke the Rust pre-apply veto before every Factuanti `a->apply` |
| `src/factuanti/machine_inventory.cpp` | Idempotent native list/metadata creation only; no transfer decisions |
| `src/test/test_factuanti.cpp`, F09 | Real native move/CAS, lock/save-count, crash/recovery and stock-client scenarios |

### Canonical transfer data and replay rules

The logical Rust representation in §0.4 is normative. If a temporary C++ transport is unavoidable,
its field order is exactly:

```text
TransferIntentPod:
    u64 intent_id
    i16 from_x, from_y, from_z, to_x, to_y, to_z
    u16 item_id, count
    u8  from_list, to_list
    i16 from_slot, to_slot
TransferResultPod:
    u64 intent_id
    u8  status
    u16 moved
```

These are **compiler-confirmed layout expectations**, not permission to hand-edit guessed sizes or
offsets into assertions. `TransferIntent` is delta type **11**; `MinerExtractRequest` is type 10 and
12 is the next unassigned delta value. The result repeats the 64-bit `intent_id`, never an array
index. Statuses are exactly:

| Status | Meaning | Mutation/result rule |
|---:|---|---|
| 0 | Applied | Requested move completed; `moved` is the actual count. |
| 1 | Source changed | Source item/count/metadata no longer matches; `moved = 0`. |
| 2 | Destination limited/full | Destination could not accept the full request; `moved` may be partial or zero and leftover stays at source. |
| 3 | Metadata skip | Canonical item metadata cannot be preserved by this path; `moved = 0`, source unchanged. |
| 4 | Invalid | Never-issued intent ID>=A, or an issued request with unknown item/list/slot/coordinate, zero count, wrong role or other structural invalidity; `moved = 0`. |
| 5 | Stale generation | Generation/revision is stale; `moved = 0`, retry only from a fresh hint and fresh intent ID. |
| 6 | Duplicate/replayed | `ID < C` (including an older ID retired by a later high-water advance) or repetition within the batch; `moved = 0`. |

- `from_slot`/`to_slot = -1` means first fitting slot for chest/logistics moves. A nonnegative slot
  is exact for inserters. Out-of-range slots, coordinates or list IDs are status 4; never truncate
  them into a valid-looking request. Source and destination must be distinct.
- Resolve every item ID and stack limit through F03's one unified registry for plain and node-backed
  items, using `stack_max_of` for destination simulation. Unknown IDs/lists are status 4; there is no
  stone alias, unknown-ID 99 default or `.min(limit)` truncation. Metadata-compatible stacks and empty
  slots are simulated together, and any unmoved leftover remains at source.
- For each intent in ascending ID order, the **first matching outcome wins** in this exact order:
  ID>=A never-issued status 4; ID<C or duplicate batch ID status 6; generation check status 5; other
  structural/role/slot/coordinate/item validation status 4 for an issued ID; source item/count/
  metadata revalidation status 1; canonical metadata-preservation capability status 3; destination
  capacity status 2; otherwise applied status 0. Thus replay/high-water outcomes cannot be masked by
  stale generation or structural validation. Apply earlier approved operations to the temporary batch
  poststate before validating the next. Statuses 1/3/4/5/6 mutate nothing; status 2 mutates only the
  actual partial move, if any, and leaves all leftover at source.
- Rust allocates IDs from **A**, the session allocation high-water, under the Rust lock. A is the
  exclusive next ID to issue and advances only by checked issuance; overflow/exhaustion refuses
  issuance read-only. A new save starts `A = C = 0`, so the first ID is 0; after restart,
  `A = C =` recovered durable next. An ID `>= A` is never issued, receives invalid status 4, and causes
  no retirement or C advancement. **C** is the durable completed/replay high-water persisted as
  `next_intent_id` in every committed batch; it never decreases and is not A. Otherwise, `ID < C` or
  a duplicate within the batch is status 6; an issued ID in `[C, A)` remains eligible for individual
  generation, structural and native revalidation. A lower numeric ID is not rejected merely because
  Rust later allocated a newer ID.
- Sort each drained batch by ascending ID and retire each issued ID exactly once, including applied
  moves and expected status-1/2/3/4/5 refusals, excluding **only** never-issued IDs; a repeated/status-6
  ID never moves C backward. An issued structural/status-4 invalid request is retired; a never-issued
  status-4 ID is not. Let `h` be the highest issued ID retired by this batch and compute
  `C_prepared = max(C_previous, checked(h + 1))`, or `C_previous` if none is retired. Prepare
  `next_intent_id = C_prepared` in every nonempty intent batch, including an all-refused batch; an
  empty drain creates no record, while every other committed batch (including Rust-only
  configuration/milestone batches) repeats current C. Prepared and committed records contain the
  identical value. Only after the single commit helper's durable append does its post-append Rust
  delta set `C = C_prepared`; retirement never advances A, and issuance alone never advances C.
- Retiring a later ID intentionally makes an older undrained ID below the new C receive status 6 on
  its later arrival; it must be regenerated as a fresh hint with a fresh ID. Gaps from unissued or
  refused hints are not corruption and are not filled. Every live-session retry uses a fresh ID, and
  a live session never reuses an ID.
- In-flight messages, session A, the in-memory C cache and adapter replay caches are session-scoped
  and have no independent persistent home; C's authoritative durable value is persisted as
  `next_intent_id`. After restart, discard old messages rather than automatically
  replaying them and set `A = C =` recovered durable next. An allocated **never-prepared** ID may be
  reused **only as a fresh post-restart intent** with fresh generation and native revalidation,
  because no native apply was allowed; it is never an automatic replay, and a live session never
  reuses an ID. Once `prepared` exists, recovery restores its exact IDs/results/C before allocation
  resumes: the single helper finalizes only a missing committed record; an existing valid committed
  record is recovered directly from current native state plus committed deltas, without helper
  re-close or append. Cross-restart idempotency comes from the journal's exact records and recovery
  rules, durable C and current-native revalidation, never a disposable cache.
- The C++ tick adapter drains at most 256 generation-checked envelopes (correctness-test default)
  into a **bounded local batch** outside the locks and passes that transport batch to Rust. This is
  not a side queue and C++ makes no gameplay decision, ID allocation or replay/high-water decision.
  Rust solely validates/sorts the batch, performs the A/C allocation and replay checks before
  approving any native move, and returns one approved native poststate with actual results. The thin
  adapter only CAS-revalidates/applies those approved fields and reports native readback; it has no
  second replay authority. There is one adapter transaction per drained batch, not one per machine or
  intent.
- Under `EnvAutoLock` then the Rust lock, establish the §0.3 durable baseline, dry-run/revalidate
  each intent individually against the temporary batch poststate, compute the retired-ID
  `C_prepared` and prepare one journal record containing the exact prepared `next_intent_id = C_prepared`
  from the rules above. Before `prepared`, each intent has a temporary-poststate savepoint: statuses
  1/3/4/5/6 discard only that intent's uncommitted dry-run changes, status 2 retains only its computed
  partial move (if any) for later actual-result confirmation, and status 0 retains the computed full
  move, while unrelated valid hints continue. This is §8 isolation, not a durable abort branch. The
  thin native move adapter CAS-revalidates and applies only approved source/destination fields,
  preserves canonical item metadata and returns actual native readback/`TransferResult`s to the
  single `factory_batch_commit_locked` call. That helper verifies them against prepared hashes and
  results, durably appends `committed` itself, then applies the prepared Rust delta in memory
  (including `C = C_prepared` and derived session replay-cache updates), encodes actual results
  through internal `factory_transfer_result_locked`, synchronizes full native mirrors through internal
  `factory_sync_machine_inventories_locked`, closes generation once when required, and returns actual
  results for stock publication. The caller never appends, applies the prepared Rust delta/advances
  high-waters, synchronizes mirrors or closes generation separately. A batch with no adapter-visible
  native mutation does not bump generation, even when issued refusals advance C; durable C/replay
  validation still retires older IDs.
  Append failure/uncertainty produces no in-memory mutation or publication, and a post-commit close
  failure recovers from the committed record without a blind re-append.
- An unexpected adapter failure or mismatch after `prepared` stops the whole batch, leaves the
  exact record `prepared` and enters read-only §0.3 recovery. An unexpected pre-`prepared` batch
  validation failure discards the uncommitted batch and leaves the previous committed state untouched;
  expected per-intent refusals instead use the savepoints above. Commit-append failure/uncertainty
  produces no in-memory mutation or publication; a post-commit close failure recovers from the
  committed record without another append. For a prepared batch with no committed record, recovery
  follows §0.3's exact all-pre/all-post/mixed table through `factory_batch_commit_locked` or
  quarantines. An existing valid committed record uses the direct current-native/latest-committed-
  delta branch without helper re-close or append. Never acknowledge a move before the native result
  and required durable postimages are known, and never substitute a post-`prepared` per-intent or
  whole-batch durable rollback for that recovery.

### Required F08/F12 native-mirror reconciliation

This is a **required implementation task with acceptance tests**:

1. Inventory every machine, chest, belt-endpoint, physical sorter/merger/splitter and player-edit
   path. Record which fields are native map/metadata/player storage, which configuration is native
   nodemeta, and which transit/progress/buffer state is Rust-owned.
2. Make native engine inventories the storage-of-record for native machine/chest storage; C++ is
   not a game-rule authority. At block load and after `factory_batch_commit_locked` returns verified
   actual committed readback, rebuild or confirm Rust mirrors from the complete canonical native
   inventories, including list names, slot indices, counts and item metadata. The caller does not do
   a second mirror close. Delete legacy Rust direct-mutation/delta-mirroring paths and update all call
   sites/tests in the same change.
3. **Retain and persist** belt items, underground queues, and the existing physical
   sorter/merger/splitter in-transit buffers—including item IDs, counts, metadata and progress—in
   Rust snapshot/journal storage through F08, as roadmap §6.2/§6.6 requires. Their configuration stays
   native nodemeta and is rebuilt only as a derived mirror. Retention is mandatory: do not remove
   them, replace them with native inventories, or merge them into F24's separate world-shared
   nodemeta-chest network in v1.
4. Ordinary recovery is native-wins for **native-stored inventories and initialized finite
   counters**, not for the Rust-owned physical in-transit buffers. Restore those buffers from the
   latest valid committed Rust delta; never recreate them from native configuration or clone them
   into a second authority. Rust-only work since the last valid committed record may be lost, but an
   ambiguous native/Rust mismatch follows §0.3 recovery or quarantines; it is never resolved by
   clamping or inventing items. Add explicit restart/chunk-reload/crash tests for this reconciliation
   before F16 relies on it.

### Inserter rules

- Add `MachineType::Inserter = 10` and a Rust node definition for `factuanti:inserter` (planned
  content name). Inserter and underground item/pipe endpoints use fixed F10 **`unlock_tier = 1`**
  (content default), evaluated through F10's already-landed wave-1 interface; there is no optional
  unlock flag or alternative struct/group path and no reverse F10 dependency. Placement uses the
  existing machine/power coupling: `add_machine` creates exactly one machine entry and one consumer
  power node, and removal deletes both exactly once. The default inserter draw is **5 EU/tick** and
  its default transfer period is **10 ticks**; both are labeled balance defaults, not current
  measurements.
- Orientation comes from native `param2` using the existing `BeltDirection` convention. The source
  is the block behind the inserter and the destination is the block in front. The default lists are
  source `output` and destination `input`; the Rust formspec exposes validated slot selection.
  Inserter slot configuration is Rust machine state persisted in the snapshot/journal; native
  metadata is only a derived view cache.
- A due inserter emits a server-generated intent with count 1 (balance default), the current source
  stack's F03 item ID and exact configured slots. It never accepts a client-provided authoritative
  source, destination, item, count or intent ID; a formspec slot choice is only a request revalidated
  by Rust. Empty source, no power, wrong role and full destination produce the canonical actual
  result and leave items conserved.
- Direct native moves must preserve item metadata. If the path cannot carry canonical metadata,
  return status 3 and leave the source untouched. Inserters have no recipe progress and cannot be
  used to bypass F10 placement/recipe unlocks.

### Underground item belts

Planned content names are `factuanti:underground_belt_enter` and
`factuanti:underground_belt_exit`; register them through Rust content and F03, with textures checked
by F16. Use the following single pairing rule:

1. From an enter endpoint, inspect the horizontal ray in its facing direction at the same Y. Choose
   the **nearest compatible exit at distance 1 through 8 nodes inclusive** on that same X or Z axis.
   Do not pair vertically, across a corner, or beyond 8. Terrain between endpoints is allowed; both
   endpoints must be loaded and revalidated for a transfer.
2. Store the selected endpoint as native node metadata key `pair_pos`, encoded as decimal
   `x,y,z`; empty means unpaired. This is native metadata storage and a derived cache, not permission
   to trust a stale value. Rust recomputes validity after placement, removal and block load and uses
   CAS to repair the cache. An unpaired enter holds items and applies backpressure.
3. Default underground travel time is **20 ticks** and default queue capacity is **4 items**; both
   are balance defaults. Items in transit carry F03 ID, count, progress and canonical item metadata
   in Rust's own persisted representation, not an enlarged stack POD. If metadata cannot be
   represented within the journal/record cap, refuse entry with status 3 before mutation.
4. Exit delivery uses the same canonical intent/actual-result path for a native machine/chest
   destination, or the same Rust validator for a belt-to-belt handoff. A full/blocked exit leaves
   the item in the underground queue; it is never deleted, duplicated or silently dropped.

### Underground pipes

Planned content names are `factuanti:underground_pipe_enter` and
`factuanti:underground_pipe_exit`. Reuse the same nearest-exit/range/`pair_pos` rule, but fluid
movement uses F21's typed component/port operations and the §0.3 batch journal, **not** an item
`TransferIntent`. Closed/unpaired endpoints split or hold the component; incompatible pinned fluid
types are refused without mutation. Water, crude oil, steam and fuel never mix, and no dominant
type fallback is permitted. Fluid volumes/connectivity are Rust simulation state; native map nodes
remain engine storage.

### Ordered implementation steps

1. **Close the F08/F12 reconciliation and idempotence prerequisite.** Prove/fix `add_machine` so a
   repeated position/event is a no-op or a typed replacement, never a duplicate `machines_by_chunk`
   entry or power node. Add the native-mirror audit/rebuild tests above before implementing F16.
2. Add Rust node/content definitions and `MachineType::Inserter = 10`; replace C++ substring role
   classification with typed Rust decisions while retaining engine placement/security checks.
3. Implement §0.4's transfer types, status values, slot semantics and generation-checked type-11
   envelopes in `TickResults`. Remove the transfer side queue and direct worker/native mutation
   paths. Add only compiler-confirmed temporary PODs if a real adapter consumer remains.
4. Implement the shared Rust `BatchOperation` validator and thin native move adapter with ascending
   IDs, separate session A/durable C high-waters, exact issued-ID retirement and individual
   expected outcomes. Prepare `next_intent_id = C_prepared` through
   `factory_batch_prepare_locked`, then call the single `factory_batch_commit_locked`: it verifies
   actual readback/results, appends `committed` itself, applies the prepared Rust delta/high-water
   update, performs the internal transfer-result and full-native mirror synchronization operations,
   closes generation once when required, and returns actual results for publication. The caller does
   no second append, Rust-delta/high-water application, mirror sync or generation close—all in one
   `SimWriteTransaction` per drained batch. No adapter-visible native mutation means no generation
   bump, including an all-refused batch that only advances C.
5. Migrate existing belt, machine, chest and logistics native-boundary transfers to `sim/transfer.rs`.
   Keep Rust-owned belt advancement, underground queues, and physical sorter/merger/splitter
   in-transit buffers, journal them with item metadata, and keep their configuration native. Delete
   the old second executor and update F04/F08 call sites and tests; do not substitute F24's chest
   network for these physical buffers.
6. Implement inserter timing, orientation, exact slots, power coupling and formspec view models.
   Every client inventory edit passes the typed Rust allow/deny beside `check_inv_access` before
   `a->apply`; unvetted paths reject.
7. Implement underground item pairing, `pair_pos` CAS reconciliation, bounded transit queues and
   blocked-exit backpressure. Then implement underground fluid endpoints through F21; do not add a
   fluid type guess or a second transfer queue.
8. Persist Rust belt/underground/physical-buffer in-transit state and `next_intent_id` through F08
   snapshot+journal; persist native inventories/metadata and physical logistics configuration through
   canonical map/player stores, rebuilding only derived configuration mirrors. Run the complete
   crash/recovery matrix, including restart with in-flight intents, physical-buffer contents and
   chunk reload with stale `pair_pos`.
9. Make F24 consume this exact transfer module and contract in wave 3 while keeping its world-shared
   nodemeta-chest network separate from F12's physical buffers; do not implement a parallel F24
   executor. Delete obsolete C++ hooks/mirrors/FFI/PODs and migrate saved IDs/layouts only when
   necessary.

### Tests

- **Rust transfer tests:** every status 0–6 and the exact combined-failure precedence above;
  exact/first-fitting slots; invalid coordinates/lists; zero/unknown counts; plain and node-backed
  F03 stack limits with no unknown-ID default/clamp; partial destination capacity with leftover at
  source; metadata preservation and status 3. Prove a new save starts `A = C = next_intent_id = 0`
  and issues ID 0; `ID >= A` is never-issued status 4 with no retirement/C advancement even when the
  same request also has stale generation or invalid slots, and a later valid issued ID remains usable.
  Prove `ID < C` and a duplicate batch ID return status 6 even with stale generation/invalid structure;
  an issued `[C, A)` ID remains eligible despite newer allocations, with stale generation winning over
  later structural/source checks and an issued structural failure returning status 4. Retire a later
  ID while an earlier ID remains in flight, prove `C = max(C_previous, h + 1)` and the
  earlier ID then receives status 6; cover gaps, late IDs, fresh-ID retries and checked A-issuance/C-
  retirement overflow. Verify retirement includes applied moves and expected status-1/2/3/4/5
  refusals and excludes **only** never-issued IDs: issued invalid/status-4 and stale/status-5 IDs are
  retired, a never-issued status-4 ID is not, and status-6 duplicates never move C backward. Verify
  prepared and committed records repeat identical `next_intent_id = C_prepared`, every nonempty intent
  batch (including all-refused) persists it, an empty drain creates no record, every other
  committed/Rust-only batch repeats current C, and A/session caches are not persisted. Commit-append
  failure/uncertainty changes no C/delta/mirror/generation and publishes nothing; post-commit close
  failure recovers from the committed record without another append. Restart at
  `next_intent_id = 0/1/N`: set `A = C =` recovered next, discard old in-flight messages without
  automatic replay, and permit a never-prepared numeric ID to be reused **only as a fresh post-restart
  intent** with fresh generation/native revalidation. Test exact IDs/results/C recovery before
  allocation resumes through helper finalization when the committed record is missing and through
  direct current-native/committed-delta recovery when it exists, with no helper re-close or append in
  the latter; a live session never reuses an ID. A batch without adapter-visible native mutation does
  not bump generation, including an all-refused
  batch that only advances C; the new C still makes older issued IDs status 6.
- **Rust batch tests:** two intents touching the same source/destination see the temporary poststate.
  Prove pre-`prepared` savepoints: statuses 1/3/4/5/6 discard only their own temporary changes,
  status 2 retains only its computed partial move for actual-result confirmation, and unrelated valid
  hints continue. An unexpected pre-`prepared` batch validation failure leaves the previous committed
  state untouched; a post-`prepared` failure or uncertain durability stops the whole batch and enters
  exact §0.3 roll-forward/quarantine recovery, with no per-intent durable rollback. Inject
  commit-append failure/uncertainty and prove no high-water/delta/mirror/generation mutation or stock
  publication; inject post-commit close failure and prove committed-record recovery without another
  append. Verify one adapter transaction and one `factory_batch_commit_locked` close per drained batch
  by instrumentation, not by counting per-intent lock calls.
- **Rust inserter/underground tests:** orientation and exact slots, no-power/no-input/full-output,
  duplicate placement idempotence, nearest exit at distances 1 and 8, rejection at 9/vertical/corner,
  unpaired hold, 20-tick travel, queue capacity, blocked exit, chunk reload and stale `pair_pos`.
  Test fluid type refusal and no mixing through F21's API.
- **Rust physical-buffer persistence tests:** exercise sorter, merger and splitter in-transit buffers
  with metadata-bearing stacks, blocked outputs, restart/chunk reload and every §0.3 crash point.
  Prove buffer items/progress restore exactly once from F08, native configuration rebuilds only the
  derived mirror, no buffer is removed/recreated from config or cloned into F24's separate chest
  network, and commit-append/post-commit-close failures cannot duplicate or lose items.
- **Real C++ adapter tests:** actual native machine/chest inventories and item metadata; native edit
  between drain and commit; expected pre-`prepared` per-intent refusal with only that intent unchanged
  while unrelated valid hints continue; unexpected pre-`prepared` batch failure with the previous
  committed state untouched; computed-versus-actual partial-move mismatch; and post-`prepared` failure
  with exact §0.3 recovery. Verify canonical pre/postimage hashes, grouped map/player database saves,
  actual readback verification against prepared hashes/results, exactly one helper-owned commit append
  and helper-owned full-native mirror/generation close with no caller-side second close, no duplicate
  machine/power registration, and all §0.3 crash/recovery rows. Inject append uncertainty and
  post-commit close failure to prove no premature publication and no blind re-append.
- **Stock-client acceptance:** place/power an inserter and move items between real machine/chest
  slots; fill a destination and observe backpressure; build paired/unpaired underground belts through
  terrain and reload chunks; use underground pipes with compatible and incompatible fluids; restart
  during transfers. Hostile formspec/inventory submissions cannot choose arbitrary transfers and an
  unmodified client receives only normal inventory/map/prediction-repair packets.

### Edge cases, security, persistence and bandwidth

- Clients never submit intent IDs, source/destination coordinates, slots, item IDs or counts as
  authoritative data. Engine distance/privilege/protection checks remain in C++; Rust revalidates
  role, unlock, metadata and current native state before every apply.
- Native inventories/metadata/configuration and initialized finite counters are native-wins in
  ordinary recovery. Rust belt/underground/physical-buffer in-transit state, inserter slot
  configuration and durable C (`next_intent_id`) follow their §0.2 homes; physical
  sorter/merger/splitter configuration remains native and only its mirror is derived. Derived
  connectivity and session allocation/adapter replay caches are rebuilt and are not independent save
  authorities; durable C is the replay boundary. Retirement excludes ONLY never-issued IDs and
  includes expected refusals, not only successful moves.
- Bound each drain to 256 operations/8 MiB for correctness, split larger work before prepare, and
  obey §0.3's production caps, grouped saves and latency budgets. Belt visual updates and formspec
  refreshes are generation-checked and coalesced; no per-intent network packet or poll side queue is
  introduced.

### Dependencies

F01 placement, F02 interaction security, F03 unified content, F04 stack/generation integrity and F08
journal are mandatory; F09 proves the real path. F21 is mandatory for underground pipes and F24 is a
wave-3 consumer, not a prerequisite. F13/F18/F19 reuse the transfer module; F16 requires step 1's
idempotence fix. F17 consumes actual transfer/production results but does not own this feature.

### Done criteria

- [ ] Native engine machine/chest inventories are storage-of-record (not a C++ game-rule authority)
      with rebuilt/confirmed Rust mirrors; the explicit F08/F12 reconciliation and `add_machine`
      idempotence tests pass, including native-wins ordinary recovery.
- [ ] Physical sorter/merger/splitter in-transit buffers and item metadata are retained and persisted
      as Rust-owned F08 state, their configuration remains native nodemeta, restart/crash recovery
      conserves them exactly once, and F24's separate nodemeta-chest network neither replaces nor
      absorbs them.
- [ ] `MachineType::Inserter = 10`, fixed tier-1 node unlocks, existing machine/power coupling, exact
      slots and server-generated intents work through real placement and stock-client interaction,
      with no optional unlock path or reverse F10 dependency.
- [ ] TransferIntent is type 11 with F03 unified plain/node-backed IDs and stack limits, all canonical
      fields/statuses 0–6 and deterministic status precedence, generation-checked `TickResults`, no
      side queue and ascending-ID bounded batches. Prove new-save A=C=0, ID>=A invalid 4, ID<C or a
      duplicate batch ID status 6, [C,A) eligibility, `C_prepared = max(C_previous, checked(h + 1))`,
      retirement of issued expected refusals excluding ONLY never-issued IDs, and fresh-only
      post-restart reuse of never-prepared IDs. Prepared/committed records repeat identical
      `next_intent_id = C_prepared` in every nonempty intent batch and current durable C in every
      other committed batch; one adapter transaction and one helper close per batch are proven.
- [ ] Underground item endpoints obey nearest-exit distance 1–8/same-axis/`pair_pos`/20-tick/default
      queue rules and conserve items/metadata under blockage and reload; pipes use F21 typed fluids
      and never mix.
- [ ] Rust, real C++ adapter, journal crash/recovery and unmodified-stock-client tests pass; F24
      reuses this module and obsolete C++/FFI paths are deleted with call-site/test updates.

---

## 4. F13 — Machine modules and copy/paste settings

**Priority:** P1. **Wave:** 3. **Roadmap dependencies:** F01, F02, F10, F11, F12; F03/F04/F08
and F09 are required foundations/acceptance support.

### Objective and non-goals

Add a small, server-validated module inventory that changes machine speed and energy efficiency with
exact integer math, plus a persistent per-player copy/paste settings slot. Rust owns module rules,
cycle snapshots, clipboard state and view models. Native C++ stores the actual module inventory and
item metadata and applies only approved CAS changes.

Non-goals: duplicating module items through copy/paste, copying input/output inventories, trusting
client-supplied module IDs or settings, using PlayerSAO metadata as a persistence database,
extending stack PODs merely to synchronize module names, or bypassing F10/F11/F12 rules.

### Current evidence versus target

- No module inventory, module items, module math or clipboard implementation exists in current
  `nodes.rs`, `sim/` or `ui/formspec.rs`. `Machine` currently has input/output arrays, progress and
  recipe ID; `FactorySim::set_machine_recipe` checks only machine type and resets progress.
- Current `ItemStack`/`SimItemStackPod`-style transport carries item ID and count, not canonical
  item metadata. Native map_block canonical images in roadmap §6.3 do include item metadata. Target:
  keep module identity in F03's unified registry and native item stacks; never strip metadata to fit
  an internal POD.
- A previous source audit found `PlayerSAO::getStaticData` is fatal (`src/server/player_sao.cpp`)
  and RemotePlayer saving does not serialize SAO metadata as a reliable general settings store.
  Re-verify before implementation; this guide does **not** prescribe that API. The target is an
  explicit server-side per-player settings slot in Rust snapshot/journal state keyed by player name.
- Native machine/chest inventories are storage-of-record under roadmap §6.2. The new native
  `modules` list therefore follows the same native-wins ordinary-recovery rule; Rust's module mirror
  and any node-metadata ID cache are derived.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/modules.rs` | **New:** module definitions, exact speed/efficiency math, `ModuleSnapshot` and cycle-prepare integration |
| `factory_rust/src/sim/settings.rs` | **New:** versioned per-player `ClipboardSlot`, copy/paste validation and Rust snapshot/journal delta |
| `factory_rust/src/sim/machine.rs` | `Machine`, `set_machine_recipe` call path; store a module snapshot only for the current prepare attempt and discard it when that attempt becomes stale |
| `factory_rust/src/content/items.rs`, `content/node_defs.rs`, `nodes.rs` | F03 module item IDs/limits/tiers and Rust node inventory definitions; planned names `factuanti:speed_module` and `factuanti:efficiency_module` |
| `factory_rust/src/ui/formspec.rs` | Module list, current effective ticks/draw and copy/paste view models using F03 `sorted_entries()` rather than dense indices |
| `factory_rust/src/sim/mod.rs`, `sim/cycle.rs` | Read the native module snapshot at every cycle prepare/dry-run; re-read it after any generation invalidation instead of retaining a stale attempt |
| `factory_rust/src/ffi.rs` | Generic typed module/settings events only; no dedicated item-name sync or enlarged stack POD |
| `src/factuanti/machine_inventory.cpp` | Idempotent creation of the native `modules` list and storage metadata only |
| `src/network/serverpackethandler.cpp`, `src/server.cpp` | Engine distance/privilege/protection checks and typed pre-apply veto; no module math or clipboard authority |
| `src/factuanti/factory_bridge.cpp/.h` | Canonical native module snapshot/CAS/apply and derived cache synchronization; delete direct mirror mutation |
| `src/test/test_factuanti.cpp`, F09 | Real native module/metadata, persistence, copy/paste and stock-client tests |

### Data formats and exact module math

- The native `modules` inventory has **4 slots** and module items have **tier 2**; both are labeled
  balance defaults. F03 assigns stable explicit IDs and stack limits. Only speed and efficiency
  modules exist in v1; unknown module items are rejected, not ignored.
- The native inventory stacks, including canonical item metadata, are storage-of-record. A derived
  node-metadata key `factory_module_ids` contains the ordered `(item_id,count)` pairs for cheap view
  synchronization. It is rebuilt from the native inventory after every approved change and
  block load; it is never used to reconstruct or overwrite item stacks. This avoids extending
  `SimItemStackPod` or adding a dedicated item-name sync FFI while preserving metadata.
- Let `s` be the number of speed-module items and `e` the number of efficiency-module items in the
  native list. Use checked `u64` arithmetic:

```text
speed_multiplier_percent      = 100 + 50 * s
effective_ticks               = ceil(base_ticks * 100 / speed_multiplier_percent)
                              = (base_ticks * 100 + speed_multiplier_percent - 1)
                                / speed_multiplier_percent

efficiency_multiplier_percent = max(40, 100 - 30 * e)
effective_power_draw          = ceil(base_power_draw * efficiency_multiplier_percent / 100)
                              = (base_power_draw * efficiency_multiplier_percent + 99) / 100
```

`base_ticks` must be positive. Examples required in tests: base 100 ticks gives 67 ticks at `s=1`,
50 at `s=2` and 34 at `s=4`; efficiency is 70% at `e=1`, 40% at `e=2`, and remains 40% at `e=3`
and `e=4`. No floating-point rounding or clamping of restored counts is allowed.
- At **each cycle prepare/dry-run**, Rust reads the current canonical native module list and stores a
  `ModuleSnapshot { effective_ticks, effective_power_draw, speed_multiplier_percent,
  efficiency_multiplier_percent }` for that prepare attempt. The snapshot is included in the
  prepared delta and remains fixed only while that attempt's generation and native module preimage
  remain valid. Any adapter-visible module edit invalidates the generation: stale worker results and
  unprepared hints are discarded, and the next prepare reads a fresh snapshot. A conflicting edit
  after `prepared` makes the native store match neither exact recovery image and follows §0.3
  quarantine/roll-forward rules; old math never commits over that newer edit. A removed machine
  discards its snapshot with its state, never refunds or duplicates modules.
- Clipboard data is a small versioned Rust value keyed by player name:
  `ClipboardSlot { schema_version, source_machine_type, recipe_id, inserter_slots }`.
  `inserter_slots` is `None` for non-inserters and `Some((source_slot, destination_slot))` for an
  inserter. It contains no arbitrary settings map, item stacks, module items, input/output contents
  or authoritative native position. One slot per player and a 4 KiB serialized-size cap are
  security/UI defaults. It persists in `factuanti_sim.dat` plus `factuanti_journal.log`, not in SAO
  metadata or a second file.

### Copy/paste rules

1. Copy reads the source through a current Rust/native snapshot and stores exactly two kinds of
   settings: the selected recipe ID and, only when the source is an inserter, its two F12 slot
   selections. It never copies module items, inventory contents, power/valve/logistics configuration
   or any other feature's state, so paste cannot duplicate items or metadata. The formspec labels
   those excluded categories as not copied; there is no optional settings-blob path.
2. Paste is allowed only when source and target have the **same `MachineType`**. Rust rechecks the
   target's F10 recipe/placement unlocks and F11 recipe validity; for two inserters it also
   revalidates both slots through F12. Power/valve/logistics settings are never pasted, and no hidden
   cross-feature mutation is allowed.
3. The client submits a typed copy/paste request, not a raw clipboard blob. C++ performs engine
   distance/privilege/protection checks; Rust returns allow/deny before any native apply. Prepare the
   settings change through §0.3 (with an empty native set if no native field changes), then close it
   only through `factory_batch_commit_locked`: the helper verifies actual readback, appends
   `committed` itself, applies the prepared Rust delta, synchronizes derived caches/mirrors, closes
   generation once when required, and returns actual results. The caller performs no second append,
   Rust-delta application, mirror sync or generation close.
4. Any actual item transfer associated with a future settings operation must use F12's canonical
   intent path. Metadata-bearing transfers that cannot be preserved return status 3 with no mutation;
   v1 copy/paste itself moves no items.
5. A malformed/corrupt persisted clipboard is save corruption, not a reason to silently clear all
   state or clamp values. Follow primary/backup/quarantine recovery; only a valid new copy may
   replace a player's clipboard after the world is writable again.

### Ordered implementation steps

1. Add the two module content entries through F03 and the native four-slot `modules` list through
   Rust node definitions/idempotent `createMachineMetadata`. Validate every module ID/limit/tier and
   make the derived `factory_module_ids` cache rebuildable.
2. Implement the exact math and `ModuleSnapshot` in `sim/modules.rs`; integrate it with F11 cycle
   prepare so effective ticks/draw are fixed for one valid prepare attempt, never recomputed midway
   through that attempt. Module edits invalidate the attempt and the next prepare takes a fresh
   snapshot.
3. Add typed native module-edit events and the pre-apply Rust veto. Rebuild Rust mirrors from
   canonical native stacks after every actual result and block load; preserve all item metadata and
   reject unknown IDs or over-capacity edits without clamping.
4. Implement the Rust per-player clipboard slot and F02-forwarded copy/paste handlers. Enforce same
   `MachineType`, F10/F11 validation, bounded serialization and journal actual results; do not use
   PlayerSAO metadata or copy inventories/modules.
5. Add formspec view models for module counts, effective ticks/draw and clipboard status. C++ only
   emits the resulting stock formspec/inventory/prediction-repair packets.
6. Persist module-derived Rust state and clipboard settings through F08, run crash/recovery tests,
   and delete obsolete direct mirror/FFI paths with call-site/test updates. Add migration only if a
   saved ID or layout changes.

### Tests

- **Rust math tests:** all examples above, zero modules, maximum four modules, mixed speed/efficiency
  modules, `base_ticks=1`, large `u32` bases with checked `u64` intermediate arithmetic, exact ceil
  boundaries and the efficiency floor at 40. Verify an unchanged generation retains one prepare
  attempt's snapshot, a module edit discards stale in-flight work, the next prepare uses new values,
  and a conflicting post-`prepared` edit cannot commit old math over newer native stacks.
- **Rust registry/settings tests:** F03 `sorted_entries()` maps every module dropdown selection to
  the correct stable ID; unknown IDs and oversized clipboards fail closed; same-type/unlock checks,
  partial settings schemas and corrupt-save behavior are explicit. Copy/paste never changes item
  counts or metadata.
- **Native recovery tests:** edit the real `modules` inventory, restart/chunk-reload and prove the
  native list wins ordinary recovery while the Rust mirror/cache is rebuilt. Inject stale
  `factory_module_ids` and prove it cannot override native stacks.
- **Journal/CAS tests:** crash after baseline, prepare, each database save, before commit append,
  during/uncertain commit append, after durable append before/during in-memory close, after
  post-commit close failure, checkpoint/truncation and during recovery while changing modules or
  clipboard settings. Verify no duplicated module/items, no lost metadata, no double-applied settings
  delta, no publication before durable commit and no blind second append.
- **Real C++ adapter and stock-client tests:** insert/remove modules through actual node inventory
  actions, observe effective machine speed/draw and prediction repair on denial, copy/paste between
  same and different machine types, restart with a clipboard, and verify an unmodified client with
  Lua idle. Hostile submissions cannot inject module IDs, settings blobs or item duplication.

### Edge cases, security, persistence and bandwidth

- Module changes are adapter-visible native edits and invalidate generations; stale worker results
  and their deltas are discarded together. Engine-internal mutations still require CAS/block-load
  reconciliation.
- Native module stacks are native-wins during ordinary recovery; Rust cycle snapshots and clipboard
  slots use §0.3. Backup use requires a matching native baseline and no newer valid committed delta;
  otherwise quarantine read-only rather than clearing settings.
- Formspec module lists are bounded to four slots and clipboard data to 4 KiB (defaults). Refresh
  views on actual changes, not every tick; no module-name sync packet, new protocol field or Lua
  callback is added.

### Dependencies

F01/F02 provide placement and secure interaction; F03 supplies IDs/limits/sorted entries; F10/F11
supply unlock and cycle-prepare integration; F12 supplies metadata-safe transfers if any item move is
needed; F08/F09 supply persistence and acceptance. F14 owns power priority/battery configuration and
F17 owns statistics/commands; neither is a prerequisite for F13's module math.

### Done criteria

- [ ] The native four-slot module inventory, F03 identities and canonical item metadata are preserved;
      no stack POD extension, unknown-ID fallback or PlayerSAO persistence dependency exists.
- [ ] Exact speed/efficiency formulas, ceil behavior, 40% floor and per-prepare snapshots pass all
      boundary tests; module edits invalidate stale work and no old snapshot commits over newer
      native stacks.
- [ ] Copy/paste is same-`MachineType`, unlock-rechecked, typed pre-apply validated and journaled;
      it copies no items/modules and metadata-bearing transfers use status 3 without mutation.
- [ ] Native recovery, clipboard persistence, journal crash/recovery and real C++/stock-client tests
      pass; obsolete paths are deleted and migration is limited to saved ID/layout changes.

---

## 5. F14 — Fluid valves, power priorities, battery limits and energy interfaces

**Priority:** P1/P2. **Wave:** 3, after F21 and F25. **Roadmap dependencies:** F02, F08, F10,
F21, F25; F03/F04/F09 are required content, transaction and acceptance foundations.

### Objective and non-goals

Add real fluid valves, deterministic Rust power-priority/load-shedding configuration, per-battery
charge/discharge limits, and solar/wind view models driven by current global weather. Rust owns all
valve, power and configuration rules and persists authoritative configuration in its snapshot/journal.
C++ provides engine security, native metadata storage, CAS/apply and stock formspec/map packets.

Non-goals: a derived per-node `PowerNode.weather_factor` or equivalent field, a competing F14 weather
format/query authority or persisted weather sample, a static wind completion path, any unlock bypass,
C++ power/fluid rules, fluid mixing, or implementation of F25 weather/F21 oil systems in this guide.
Any transitional **planned F25** `factory_get_weather` POD belongs to F25/11c and exists only while
its C++ formspec consumer requires it.

### Current evidence versus target

- `sim/fluid.rs` `FluidNetwork::recompute` currently chooses the first non-empty node's type as a
  dominant type; `FluidNodeType` currently ends at `Refinery = 5`, and no valve exists. F21 replaces
  this with typed components/ports and closed-edge support. F14 adds `FluidNodeType::Valve = 6` and
  consumes that API; it does not reintroduce dominant-type behavior.
- `sim/power.rs` currently defines `PowerNodeType::{Pole=0, Generator=1, Consumer=2, Storage=3,
  DynamicGenerator=4}`, `DEFAULT_PRIORITY = 128` and `CHARGE_RATE_PER_TICK = 100`.
  `PowerNode.priority` is unused; `FactorySim::add_power_node` discards its priority argument and
  `update_machine_power` uses the global default. `distribute_charge`/`distribute_discharge` apply
  the 100 EU/tick cap to the whole network. Target: per-node priority and per-battery limits in Rust.
- `Server::onMapEditEvent` currently classifies solar by a name substring as type 4 at 30 EU/tick,
  wind as static Generator type 1 at 40 EU/tick, and battery as storage at 10,000 EU. These are
  legacy C++ game rules and present-to-verify evidence, not target behavior. Rust content must own
  the roles and base values. F25 adds the new fixed `WeatherState` values `Clear=0`, `Overcast=1`,
  `Rain=2`, `Storm=3` and logical `PowerNodeType::Wind = 5` before F14, while existing power/fluid
  discriminants remain unchanged; F14 consumes that interface rather than adding a second wind path.
- Solar currently uses `daylight_factor`/`FactorySim::set_time_of_day`; no global weather simulation
  exists in this repository snapshot. `FactorySim::power_production_at(pos)` already exists and
  returns the node's current production or zero. F25 owns global weather and the **planned**
  `FactorySim::weather_view()`/`factory_get_weather` interfaces. Current `PowerNode` has no
  `weather_factor`; it must remain absent. F14 reuses the existing production query and consumes
  F25's sample without persisting a derived multiplier on each power node.
- Solar, wind and battery nodes currently have `has_formspec: false` in `nodes.rs`; no power
  configuration formspec or valve formspec exists.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/fluid.rs` | `FluidNodeType`, `FluidGridManager`; add Valve=6 and consume F21 typed closed-edge/component operations |
| `factory_rust/src/sim/power.rs` | `PowerNodeType`, `PowerNode`, `PowerGridManager`, `distribute_charge`, `distribute_discharge`; replace global-priority/network-cap rules with deterministic Rust configuration/solver |
| `factory_rust/src/sim/mod.rs` | `FactorySim::add_power_node`, `update_machine_power`, `update_dynamic_generators`; consume node config and F25's current `WorldClock`/`WeatherSample` and production views directly |
| `factory_rust/src/sim/energy_config.rs` | **New planned Rust module:** valve state, priority/battery configuration, validated formspec commands and snapshot/journal deltas |
| `factory_rust/src/content/node_defs.rs`, `nodes.rs` | Rust valve/power node roles, fixed unlock tiers, base production/capacity and inventory/formspec definitions |
| `factory_rust/src/ui/formspec.rs` | Valve, priority, battery, solar and wind view models using existing `FactorySim::power_production_at(pos)` and **planned F25** `FactorySim::weather_view()` from 11c |
| `factory_rust/src/ffi.rs` | Generic typed configuration/event adapter only; no derived per-node weather field or F14 weather format. If the C++ formspec consumer remains, use **planned F25** caught read-only `factory_get_weather` and its compiler-confirmed temporary POD exactly as specified in 11c |
| `src/server.cpp` | Remove legacy name-substring power classification; forward typed map events and retain engine security |
| `src/factuanti/factory_bridge.cpp/.h` | Canonical native metadata snapshots/CAS/apply and stock packet emission only |
| `src/test/test_factuanti.cpp`, F09 | Real valve/power/configuration, restart, crash and stock-client acceptance |

### Data formats and fixed rules

New logical F14 Rust state (not existing PODs). F25/11c exclusively owns `WorldClock`,
`WeatherSample`, `WeatherState`, `WEATHER_EPOCH_S`, override expiry and any planned
`factory_get_weather` transport layout. `WeatherState` is the new fixed enum `Clear=0`, `Overcast=1`,
`Rain=2`, `Storm=3`; existing power/fluid enum values remain unchanged and wind is logical
`PowerNodeType::Wind = 5`. F14 declares no competing weather struct:

```rust
pub struct ValveState { pub open: bool }                 // default false
pub struct PowerConfig {
    pub priority: u8,                                    // Consumer: default 128; other types: fixed 128
    pub charge_limit: u32,                               // Storage: default 100 EU/tick; other types: 0
    pub discharge_limit: u32,                            // Storage: default 100 EU/tick; other types: 0
}
```

Configuration is type-scoped. Only `Consumer` nodes accept priority edits; poles, generators,
dynamic generators, wind and storage keep priority 128 and reject priority changes. Only `Storage`
nodes accept charge/discharge edits; every other node type keeps both limits at 0 and rejects those
fields. Formspecs expose only the applicable fields, and the Rust validator rejects wrong-type
fields rather than silently ignoring or clamping them.

- **Valves:** `factuanti:fluid_valve` is planned content with fixed F10 `unlock_tier = 2` (content
  default). It starts closed. A closed valve is an explicit closed edge and splits fluid components.
  Opening merges components only when their F21 type pins are compatible (`None` is compatible with
  an unpinned/empty component; two different non-`None` types are not). Opening a valve between
  incompatible fluids is a **hard Rust refusal**: no node, metadata, volume, configuration or
  generation mutation occurs, and the client receives a normal refusal/forms refresh. There is no
  “recommended but allowed” mode and no optional unlock bypass.
- **Configuration storage:** valve open state, consumer priority and battery limits are authoritative
  Rust snapshot/journal state. Native metadata such as `valve_open`, `power_priority`,
  `charge_limit` and `discharge_limit` is a derived view/cache only, rebuilt after load and actual
  commits. Configuration is allowed exactly when the corresponding node passes its fixed F10 unlock
  rule; there is no separate optional unlock flag.
- **Priority:** 0 is highest and 255 lowest; default 128. On a deficit, Rust sheds consumers in
  descending numeric priority (255 first), with ascending `(x,y,z)` as the deterministic tie-break.
  It recomputes the powered set after each shed and never uses a floating-point satisfaction ratio as
  authority. Priority changes are validated as `u8`, journaled and applied to the next power solve.
- **Batteries:** each battery has independent `charge_limit` and `discharge_limit`, default 100 EU/
  tick each; the existing 10,000 EU capacity is a balance default. Valid configuration values are
  0 through 10,000 EU/tick (a labeled safety/balance bound), parsed with checked arithmetic and never
  silently clamped. Charging is limited by surplus, free capacity and that battery's charge limit;
  discharging is limited by deficit, stored charge and its discharge limit. Battery order is ascending
  position. Two default batteries can therefore transfer up to 200 EU/tick in aggregate; there is no
  network-wide 100 EU/tick cap. Battery discharge is storage flow, not newly produced EU.
- **Weather interface:** F25/11c owns the authoritative clock/sample, the new fixed `WeatherState`
  values `Clear=0`, `Overcast=1`, `Rain=2`, `Storm=3`, stateless `hash(world_seed, epoch)` draws,
  `epoch = game_time / WEATHER_EPOCH_S`, override expiry and all weather curves. Existing power/fluid
  enum values stay unchanged; wind alone adds logical `PowerNodeType::Wind = 5`. Current source stores
  `m_game_time` as `u32` whole seconds with a separate fractional `dtime` counter and returns it through `ServerEnvironment::getGameTime()`; re-verify
  those signatures before implementation. The thin adapter supplies that engine-persisted value as the
  `u64` `WorldClock.game_time` field without creating a second clock or changing the stock save or
  protocol. F14 persists no weather sample or derived per-node weather value.
- **Solar/wind production interface:** F25 has already added logical `PowerNodeType::Wind = 5` and
  computes current solar/wind production before the power solve using the exact fixed-point formulas
  and labeled base defaults in 11c (currently 30 EU/tick solar zenith and 40 EU/tick wind base).
  F14 consumes existing `FactorySim::power_production_at(pos)` and **planned F25**
  `FactorySim::weather_view()`; it does not reimplement the weather draw/curve or substitute static
  base-rate wind. Rust formspecs read those same current views. A consumed C++ formspec adapter uses
  **planned F25** caught read-only `factory_get_weather`, returning the
  same global F25 sample through 11c's compiler-confirmed transitional layout; invalid handles or
  poison return an explicit failure, never a neutral successful sample. No second query authority,
  per-node multiplier or new client packet is allowed.

### Ordered implementation steps

1. Replace legacy C++ power/fluid name classification with Rust node definitions. Add Valve=6 and
   consume F25's already-landed logical Wind=5 without renumbering existing values. Remove any
   remaining old static-wind registration path and derived per-node `weather_factor` storage/FFI
   through the F25 replacement, not through a second F14 wind implementation.
2. Implement F21-backed valve state and closed-edge connectivity. Default closed, validate compatible
   types before opening, and make incompatible opening a no-mutation refusal. Add the fixed F10
   unlock check and Rust snapshot/journal delta; native metadata is only a derived cache.
3. Implement type-scoped `PowerConfig` parsing/validation and the deterministic Rust power solver.
   Use each consumer's priority and each battery's own charge/discharge limit; reject wrong-type
   fields, remove the global priority argument discard and network-wide charge/discharge clamp.
   Record actual production, consumption and storage flow for later F17 aggregation without depending
   on F17.
4. Implement only the F25 consumer interface from 11c. Supply one engine-persisted `WorldClock`
   sample through the thin adapter; F25 retains weather draws, override expiry and curve ownership.
   Build formspec view models from existing `power_production_at(pos)` and **planned F25**
   `FactorySim::weather_view()` and, for a real C++ formspec consumer, **planned F25** caught
   read-only `factory_get_weather`; never show an unconnected base-rate wind value as current
   production or persist a derived per-node sample.
5. Add valve/power formspec handlers through F02. C++ checks distance/privileges/protection and
   invokes typed Rust allow/deny before any native apply; Rust rechecks fixed unlocks and valid ranges.
   Emit only stock formspec, chat, map and prediction-repair packets.
6. Persist authoritative Rust configuration and power/fluid simulation state through F08, rebuild
   derived native caches/connectivity after load, and run the full journal crash/recovery matrix.
   Delete obsolete C++ classification, mirrors and FFI/POD paths with call-site/test updates; migrate
   only saved IDs/layouts that actually change.

### Tests

- **Rust valve tests:** closed valves split components; compatible open valves merge; Water/Steam,
  Water/CrudeOil and other incompatible pins are refused with byte-identical state; empty/unpinned
  components, closed-after-open, removal and chunk reload behave deterministically. Verify fixed
  unlock enforcement and no optional bypass.
- **Rust power tests:** priority 0/128/255 ordering, ascending-position ties, deficit shedding and
  recovery; zero/maximum configured limits; two batteries each transferring 100 EU/tick (aggregate
  200), capacity/charge boundaries and no network-wide cap; battery discharge is not counted as new
  production. Verify wrong-type priority/limit fields and wrong-type formspec controls are rejected
  without mutation. Verify actual committed results rather than hints.
- **Rust weather/interface tests:** consume F25/11c fixtures for epoch boundaries, identical samples
  for the same `(world_seed,epoch)` after different prior states, independent stateless draws, solar
  day/night and changing wind output; F25 owns those draw/curve tests. Verify the new exact values
  `WeatherState::Clear=0`, `Overcast=1`, `Rain=2`, `Storm=3`; unchanged existing power values
  `Pole=0`, `Generator=1`, `Consumer=2`, `Storage=3`, `DynamicGenerator=4` and fluid values `Pipe=0`,
  `Pump=1`, `Tank=2`, `Boiler=3`, `Turbine=4`, `Refinery=5`; and logical `PowerNodeType::Wind=5`.
  Verify exact equality between Rust formspec views and the consumed `factory_get_weather` sample,
  explicit invalid-handle/poison failure, and no derived per-node weather field or persisted F14
  weather sample after serialize/restore.
- **Journal/CAS tests:** crash after baseline, prepare, each native database save, before commit
  append, during/uncertain commit append, after durable append before/during in-memory close, after
  post-commit close failure, checkpoint/truncation and during recovery while opening a valve or
  changing priority/battery limits. Append failure produces no in-memory configuration/power delta or
  publication; post-commit close failure recovers from the committed record without a blind re-append.
  Verify no partial fluid merge, duplicated EU, lost configuration or stale cache; backup/quarantine
  follows §0.3 exactly.
- **Real C++ adapter and stock-client tests:** place/configure valves and power nodes through real
  map/inventory/formspec paths; verify engine security, actual native metadata results, current
  solar/wind formspec values and normal map/HUD/formspec packets. Restart and reload chunks with an
  unmodified client and idle Lua; hostile submissions cannot open incompatible valves or inject
  priorities, limits, weather or EU totals.

### Edge cases, security, persistence and bandwidth

- Clients may request a valve/configuration change but never supply authoritative fluid type,
  connectivity, weather, priority results or EU production. Denials mutate nothing and trigger normal
  prediction repair; unvetted Factuanti inventory paths reject before `a->apply`.
- Native map/metadata stores remain engine storage; authoritative valve/power configuration and
  power/fluid simulation use Rust snapshot/journal. Derived metadata caches and connectivity are
  rebuilt, and ambiguous recovery follows §0.3 or quarantines rather than clamping values.
- Power solves and formspec views are coalesced per tick/change, not per player per node per packet.
  Valve/component rebuilds are bounded by the F21 connectivity limits; configuration formspecs use
  existing stock size limits, and all batch/journal/effect budgets remain those in §0.3 and F16.

### Dependencies

F02 secure formspec/commands, F08 persistence, F10 fixed unlocks, F21 typed fluid components/closed
edges and F25 global weather are mandatory. F03/F04 supply content and transaction integrity; F09
supplies real-client acceptance. F12 underground pipes and F11 fluid recipes are consumers of the
same F21 API, not alternative implementations. F17 consumes actual power statistics later; F25 does
not depend on F17.

### Done criteria

- [ ] Valve=6 starts closed, splits components, merges only compatible F21 types and refuses every
      incompatible opening with zero mutation; fixed F10 unlocks have no optional bypass.
- [ ] Consumer-only priority (default 128/deterministic shedding) and Storage-only independent
      charge/discharge limits (default 100 each) are Rust-owned, wrong-type fields are refused,
      secure formspecs persist valid changes, and the old network-wide cap/unused priority path is
      gone.
- [ ] F14 consumes F25's new fixed `WeatherState` values `Clear=0`, `Overcast=1`, `Rain=2`, `Storm=3`
      and logical `PowerNodeType::Wind=5`, with existing power/fluid discriminants unchanged, current
      production and engine-persisted clock/sample through the exact 11c interfaces; Rust views and
      any consumed C++ `factory_get_weather` readback match, with no competing F14 weather format,
      `PowerNode.weather_factor`, other derived per-node state or new packet.
- [ ] Rust, real C++ adapter, journal crash/recovery and unmodified-stock-client tests pass; obsolete
      C++ classification/mirrors/FFI are deleted with call-site/test updates and migration only for
      saved ID/layout changes.

---

## 6. F15 — Exploration mapgen, real emerge tests and limestone strata

**Priority:** P1. **Wave:** 2. **Roadmap dependencies:** F03, F07; F01/F09 provide placement and
real-client/emerge acceptance. F20 later extends the same registration adapter; oil, terrain
engineering, scanner and weather details are deliberately left to 11c.

### Objective and non-goals

Move exploration content definitions into Rust, register them declaratively with stock C++ mapgen
managers, and prove actual generated chunks rather than merely checking registration. Keep `flat`
as the deterministic automated-test mapgen, provide an opt-in richer production-world profile, and
replace limestone scatter with deterministic horizontal strata.

Non-goals: an unimplemented Rust mapgen-execution callback, a new C++ game-rules mapgen engine, two
active `mg_name` settings in one configuration scope, silent rewriting of existing chunks, oil-biome
implementation (F20), terrain engineering (F22), scanner behavior (F23), weather (F25), or any
client/protocol/Lua change.

### Current evidence versus target

- `games/factuanti/game.conf` currently contains one active `mg_name = flat`. `MapgenFlat` calls
  `placeAllOres` when ores are enabled, but the existing C++ test checks `OreManager` registration,
  not a real emerged chunk. Target: retain flat for deterministic tests and add real emerge
  acceptance for both the test profile and the richer production profile.
- `src/factuanti/ore_registration.cpp` contains `ORE_DEPOSITS[]`, `ORE_RAW_ITEMS[]`,
  `computeOrePurity`, `ensureOreMetadata`, `oreNameToRawItemName` and `registerOreDeposits`.
  Limestone is currently an `ORE_SCATTER` entry. These C++ tables/rules are legacy game logic and
  must move to Rust content/F07; C++ may only register the resulting definitions and store native
  metadata through approved adapters.
- `Server::init` currently calls `registerOreDeposits` during early content registration. Stock
  `EmergeManager::getWritableBiomeManager` rejects late biome registration, so registration must
  remain before node cross-reference resolution and mapgen initialization. No Rust mapgen callback
  is assumed or required.
- Current `src/mapgen/mg_ore.h` provides `OreManager::create` with `ORE_SCATTER`, `ORE_SHEET` and
  `ORE_STRATUM`; `src/mapgen/mg_biome.h` provides `BiomeManager::create(BIOMETYPE_NORMAL)`. These
  are the stock APIs to use after re-checking the current signatures. Existing chunks do not
  retroactively receive newly registered content.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/content/mapgen.rs` | **New authoritative Rust definitions:** biome/terrain definitions, ore shapes/depths/noise and limestone stratum bands; no mapgen execution callback |
| `factory_rust/src/content/ores.rs` / F07 | Shared `OreIdentity`, raw-item/purity identity and deterministic deposit-initialization operation shared by F07 extraction and F16 normal inspection; mapgen adapters register definitions only and never initialize counters |
| `factory_rust/src/content/items.rs`, `nodes.rs` | F03 unified IDs and Rust node/texture definitions for every generated node |
| `src/factuanti/biome_registration.cpp/.h` | **New F15-owned thin declarative adapter:** convert Rust definitions to stock `OreManager`/`BiomeManager`/obj-def registration calls; F20 extends these files |
| `src/factuanti/ore_registration.cpp/.h` | Remove `ORE_DEPOSITS[]` game rules and duplicate registration; retain only any still-needed native storage helper with updated call sites/tests |
| `src/server.cpp` | `Server::init` registration order and typed map-event forwarding; no biome/ore gameplay decisions |
| `games/factuanti/game.conf` | Keep exactly one active `mg_name = flat` for the automated/test default; documentation profiles are not additional active keys |
| `<world>/map_meta.txt` | Actual per-world engine setting; an opt-in production world uses one active `mg_name = valleys` override, not a second game.conf key |
| `src/test/test_factuanti.cpp`, `src/unittest/test_mapgen.cpp`, F09 | Real manager registration, fixed-seed emerge, deterministic strata and stock-client exploration tests |

### Data definitions and configuration scopes

New logical Rust definitions (not existing FFI PODs):

```rust
pub struct BiomeDefinition {
    pub name: String,
    pub top_node: String,
    pub filler_node: String,
    pub stone_node: String,
    pub water_node: String,
    pub river_water_node: String,
    // Declared noise/height/weight fields are pure content data.
}
pub struct OreDefinition {
    pub node_name: String,
    pub wherein_node: String,
    pub shape: OreShape,          // Scatter, Sheet, Stratum; no C++ rule table
    pub y_min: i16,
    pub y_max: i16,
    pub scarcity: u32,
    pub noise: Option<NoiseDefinition>,
}
pub struct LimestoneStratum {
    pub y_min: i16,
    pub y_max: i16,
    pub scarcity: u32,
}
```

- Rust validates unique names/IDs, known `wherein` nodes, nonempty/no-overlapping limestone bands,
  `y_min <= y_max`, positive scarcity and valid noise parameters before any registration call. F03
  owns item/node identity; F07 owns extraction/purity rules over the **native** finite metadata
  counters, which remain engine storage-of-record once initialized. Mapgen definitions and mirror
  rebuilds must not create a second deposit-counter authority or initialize absent metadata: absent
  ore/oil state remains `Uninitialized` with no authoritative amount until the shared locked F08
  inspection/extraction contract in §0.2 runs.
- Use two explicit limestone `ORE_STRATUM` definitions with `c_wherein = factuanti:stone`, initial
  bands **Y = -128..=-97** and **Y = -64..=-33**, and `clust_scarcity = 4` (one placement attempt in
  four per eligible node). These bands/scarcity are labeled balance defaults. Use no random scatter
  fallback and no implicit third limestone band. Other ore definitions retain their approved
  depths/shapes as Rust data; changing them requires a content/balance review, not a C++ edit.
- Register a normal Rust-defined biome whose stone/filler/water references resolve to Factuanti
  nodes. The thin adapter calls stock `BiomeManager::create(BIOMETYPE_NORMAL)` and
  `OreManager::create(ORE_STRATUM)`/other requested stock shapes, sets only declarative fields,
  queues node-name resolution and registers before mapgen initialization. It does not choose ore
  positions, purity, deposit amounts or gameplay outcomes.
- **Configuration scopes are distinct:** `game.conf` is the game default and keeps one active
  `mg_name = flat` for automated tests. An opt-in production world's actual `map_meta.txt` contains
  one active `mg_name = valleys` override only after the required biomes/ores pass real emerge
  acceptance. These are not two active keys in one file and no documentation example may be copied
  into a world as an additional active setting. Existing flat worlds remain flat unless an operator explicitly
  creates/regenerates a disposable world.

### Deterministic real-emerge acceptance

Use a checked-in fixed seed **`0x4641_4354_554e_5449`** and a fixed 3x3 mapchunk region centered on
`(0,0,0)` for the flat strata test. Do not select a random seed or retry until a favorable result.
The implementation must tune the declared content or fixed test region if this deterministic fixture
does not contain the required strata; a failed fixture is a failed acceptance test, not a flaky test
to hide.

1. Emerge through the real `EmergeManager`/server map path with the registered managers; do not call
   `OreManager` registration and call that generation proof.
2. Inspect only interior positions at least two nodes away from mapblock and mapchunk borders, and
   at least two nodes away from each stratum's Y boundaries. This avoids border-dependent assertions.
3. Assert at least one limestone node in each declared band and assert every inspected limestone node
   lies in one of the two declared bands. Do not assert hash-order-dependent exact counts. Sort
   `(position,node_id,purity)` before comparisons.
4. Generate the same fixed seed in two fresh test worlds and compare the sorted node results and
   expected deterministic purity. For each sampled deposit, invoke F07's shared locked initialization
   operation—the same operation called by F16 normal inspection, as an F15 test consumer without an
   F16 presentation dependency. Absent metadata starts `Uninitialized`; the operation derives
   identity/purity/max/remaining from deterministic content, the fixed world seed and position inside
   a locked F08 batch with **zero decrement**. The thin adapter CAS-applies/saves the canonical native
   postimage and returns actual readback; `factory_batch_commit_locked` verifies it, appends
   `committed` itself, then applies the prepared Rust delta and closes mirrors/generation. Concurrent
   first inspection/extraction users revalidate the native hash,
   so exactly one initialization succeeds and no double decrement occurs. Do not use the legacy C++
   purity function, a scanner or a mirror rebuild as an initializer; a scanner reports no
   authoritative amount while metadata is absent. Verify `factuanti:stone` is the actual `c_wherein`
   terrain node.
5. Repeat a representative real emerge with the opt-in `valleys` production profile and registered
   biomes. Assert representative terrain/biome nodes and the declared strata where stone exists; do
   not require every production chunk to contain every resource.
6. Test existing-world behavior explicitly: old chunks remain unchanged, and the documented
   regeneration procedure uses a new/disposable test world or an operator-confirmed backup/restore.
   Never silently delete user map data or duplicate deposits during migration.

### Ordered implementation steps

1. Create `content/mapgen.rs` and move biome/ore/stratum declarations into validated Rust data. Move
   purity/raw-item/deposit rules to their F07 Rust owners; remove the legacy C++ tables and prefix
   classification rather than leaving two sources of truth.
2. Add the thin `biome_registration.cpp/.h` adapter and wire it into `Server::init` before node
   resolution/mapgen initialization. Re-check current stock manager signatures and registration
   ownership; update `src/factuanti/CMakeLists.txt` and all call sites/tests.
3. Register the two limestone strata and the Rust-defined normal biome through stock APIs. Keep all
   other generation execution in stock C++; do not add a Rust mapgen callback or custom packet.
4. Keep `game.conf` flat and document the per-world `map_meta.txt` valleys profile separately. Add a
   test that reads the actual active settings and rejects duplicate/active conflicting `mg_name`
   entries in one scope.
5. Implement the fixed-seed real-emerge tests and deterministic sorted assertions above, including
   the locked F08 first-inspection initialization path with deterministic content/seed/position,
   zero decrement, canonical postimages and concurrent native-hash revalidation. Add a
   production-profile emerge test only after biome registration succeeds; registration-only tests are
   insufficient for done criteria.
6. Document/test existing-world regeneration and any required F08 saved-ID/layout migration. Remove
   obsolete C++ rules/FFI/mirrors and update phase checklists and the FFI reference to what remains.

### Tests

- **Rust definition tests:** every biome/ore/stratum reference resolves through F03; bands are
  nonoverlapping and ordered; scarcity/noise values are valid; serialization is deterministic; the
  exact two limestone bands and no-scatter rule are enforced. F07/F16 contract tests prove absent
  metadata remains `Uninitialized` with no authoritative amount for scanners/mirror rebuilds, first
  inspection initializes deterministically inside locked F08 with zero decrement, extraction
  initializes and decrements in one postimage, and concurrent first users revalidate the native hash
  so exactly one initialization succeeds without a second counter or double decrement.
- **Real C++ registration/emerge tests:** verify manager ownership and registration order, actual
  `c_wherein`, fixed-seed repeatability, both strata bands, interior-only assertions and production
  `valleys` biome generation. Run the same test twice in fresh worlds and compare sorted results,
  obtaining sampled purity through F07's shared locked initialization operation used by F16 normal
  inspection. Prove canonical F08 pre/postimages, helper-owned commit append/close, zero inspection
  decrement, atomic extraction initialize+decrement, and concurrent native-hash revalidation with
  exactly one initialization; scanners/mirror rebuilds remain no-init/no-amount. Do not use unordered
  container iteration as an expected order.
- **Persistence/migration tests:** restart and reload generated chunks without changing nodes or
  initialized counters; absent metadata remains `Uninitialized` with no authoritative amount after
  restart/mirror rebuild, while approved inspection/extraction initialization restores exactly once.
  Verify old chunks are not retroactively altered and any saved-ID/layout migration conserves existing
  deposits. For first inspection and extraction, crash after baseline, prepare, each map database save,
  before commit append, during/uncertain commit append, after durable append before/during in-memory
  close, after post-commit close failure, checkpoint/truncation and during recovery. Append failure
  proves no partial initialization, decrement or publication; post-commit close failure recovers from
  the committed record without a blind second append or duplicate initialization/decrement. Corrupt/
  newer saves follow §0.3 quarantine rather than regenerating over them.
- **Stock-client acceptance:** explore newly generated chunks with an unmodified client, observe
  Factuanti terrain/ores/limestone bands and normal mapblock packets, restart/reload, and confirm an
  existing flat world remains unchanged until an explicit disposable-world regeneration procedure.

### Edge cases, security, persistence and bandwidth

- Mapgen runs inside stock engine security and storage. Clients cannot submit biome IDs, ore
  positions, purity, deposit amounts or a mapgen callback. Rust content validation fails before
  registration on unknown references or duplicate definitions.
- Map nodes/terrain and native finite counters remain engine storage; Rust owns definitions and
  rules, with CAS/block-load reconciliation for engine-internal mutations. Absent ore/oil metadata
  stays `Uninitialized` with no authoritative amount for read-only scanners, presentation and mirror
  rebuilds. Only the shared locked F08 operation initializes it: F16 normal inspection with zero
  decrement, or F07/F21 extraction with initialize+decrement in one atomic postimage. Concurrent
  first users revalidate the native hash so exactly one initialization succeeds; no path double
  decrements or creates a second counter.
- Emerge tests use fixed bounded regions and sorted bounded result vectors. Production generation
  uses stock mapgen bandwidth/mapblock packets; no per-ore custom packet, unbounded scanner result or
  new client protocol is introduced. Journal caps apply only when a batch touches Factuanti state.

### Dependencies

F03 unified content and F07 deposit/purity authority are mandatory; F01/F09 provide real placement
and client/emerge harnesses. F20 extends the same declarative biome adapter for oil, F23 consumes
shared ore identities for scanner results, and F22 consumes gangue/concrete content; none is
implemented here. F16 supplies stage/art validation for generated ore nodes, not mapgen rules.

### Done criteria

- [ ] Rust owns validated mapgen/biome/ore/stratum definitions; C++ only performs declarative stock
      registration and native storage adaptation, with legacy `ORE_DEPOSITS[]` rules and call sites
      removed/updated.
- [ ] `game.conf` retains one active flat test setting; the richer valleys profile is an explicit
      per-world `map_meta.txt` choice with no duplicate active key and no silent existing-world rewrite.
- [ ] Limestone uses exactly the two declared horizontal `ORE_STRATUM` bands, not scatter; fixed-seed
      real emerge tests pass deterministically with interior-only, sorted, non-hash-order assertions.
- [ ] Absent ore/oil metadata remains `Uninitialized` with no authoritative amount for scanners and
      mirror rebuilds; first F16 **ore** inspection or F07 **ore** / F21 **oil-pump** extraction
      initializes deterministically in a locked F08 batch, inspection never decrements, extraction
      initializes+decrements atomically, and concurrent native-hash revalidation permits exactly one
      initialization. F16 has no oil inspection initializer in v1.
- [ ] Same-seed fresh-world generation/purity, production-biome emerge, restart/chunk reload and
      explicit existing-world regeneration tests pass through real C++ and stock-client paths.
- [ ] No unimplemented Rust mapgen callback, custom protocol/Lua path or unverified claim of C++/stock
      acceptance is present; migration occurs only for saved IDs/layouts that actually change.

---

## 7. F16 — Depletion, machine-state presentation, art, sound and particles

**Priority:** P2. **Wave:** 3. **Roadmap dependencies:** F01, F07 and F12 idempotence; F03/F04/
F08/F09 provide content, transaction, persistence and real-client acceptance support.

### Objective and non-goals

Present finite-deposit depletion, machine active/inactive state, deposit information, validated art,
and bounded stock sound/particle/map feedback. Rust owns stage rules, view models, static variant
identity and effect budgets. The thin C++ adapter applies approved ordinary-node CAS changes and
emits existing stock packets; it does not own extraction, machine registration or presentation rules.

Non-goals: a second authoritative ore counter, independent presentation persistence, C++ gameplay
hooks, re-registering machines during visual swaps, leaked node-name strings per transition, custom
entities/protocol/Lua, unbounded effects, or treating the already-present gangue PNG as missing.

### Current evidence versus target

- Legacy `FactoryBridge::applyMinerOreDepletion` replaces an ore with stone at zero; current
  `nodes.rs` gives uranium `light_source: 0`, and intermediate depletion textures/stages are absent.
  Legacy `ensureOreMetadata`/`updateMinerTarget` paths also initialize deposit fields during legacy
  interactions. F07 owns extraction and the native finite counter; F16 owns only the view stage and
  approved node presentation changes. Target read-only scanners/mirror rebuilds leave absent metadata
  `Uninitialized` with no authoritative amount; only approved locked F08 inspection/extraction
  initializes it.
- `sim/delta.rs` has `NodeChange = 3` and `NodeChangePayload { new_node_name: *const c_char }` with a
  comment allowing static/leaked allocations. `FactoryBridge::applyDelta` currently calls
  `Map::setNode`, raises modified state and dispatches a map-edit event under `m_applying_deltas`.
  Target: replace pointer/per-transition ownership with a static Rust registry and prove that the
  new adapter does not re-register machines or lose metadata.
- Current `Map::setNode` in `src/map.cpp` reaches `set_node_in_block`/`setNodeNoCheck` and does not
  explicitly remove node metadata. That is useful current evidence, not acceptance of the replacement
  adapter: metadata preservation, map packets and registration counts must be proven through the real
  CAS path.
- `factuanti_item_gangue.png` is present as an **untracked 16x16, 16-bit grayscale PNG** in
  `games/factuanti/textures/`. Engine decode and stock-client render have not been run. It is
  present-to-verify WIP: validate it, do not duplicate it and do not report it as missing.
- No Rust presentation view-model module, bounded effect scheduler, deposit formspec or complete
  texture/sound validation exists. The executed Rust and general C++ suites do not cover these real
  engine/client paths or asset decode/render.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/presentation.rs` | **New:** depletion/active view models, `NodeVariantRegistry`, static node names, effect budgets and deposit/machine view data |
| `factory_rust/src/content/ores.rs` / F07 | One shared `OreIdentity` mapping base/full, medium, low and exhausted identities plus the deterministic locked initialization operation shared with F16 inspection and F07/F21 extraction; native counter/extraction rules remain F07-owned |
| `factory_rust/src/content/node_defs.rs`, `nodes.rs` | Rust ordinary-node variant definitions, textures, `light_source`, zero factory groups on active variants and variant-to-base dig mapping |
| `factory_rust/src/sim/machine.rs`, `sim/mod.rs` | `MachineState`, generation-checked state/view results; no independent presentation counter or direct native mutation |
| `factory_rust/src/ui/formspec.rs` | Deposit identity plus explicit `Uninitialized` no-amount view before initialization; resource/purity/remaining/max/estimated-cycles only after the approved locked F08 inspection, with later views read-only, and machine-state view models |
| `factory_rust/src/sim/delta.rs`, `ffi.rs` | Replace pointer-style node-name transport with stable variant IDs, the `OnceLock` registry and **planned** `factory_node_name_for_variant_locked(id)` borrowed-name lookup; delete obsolete PODs/assertions with consumers |
| `src/factuanti/factory_bridge.cpp/.h` | Thin approved `Map::setNode` CAS/apply, metadata preservation, block dirty/map-packet coordination and stock sound/particle emission |
| `src/server.cpp`, `src/map.cpp` | Inspect real setNode/event/packet behavior; presentation swaps must not enter machine-placement registration |
| `games/factuanti/textures/`, `games/factuanti/sounds/` | Validate every referenced existing/new asset; retain and test the present gangue PNG rather than adding a duplicate |
| `src/test/test_factuanti.cpp`, F09 | Real metadata/setNode/registration/packet/decode/render and crash/recovery acceptance |

### Data formats and fixed presentation rules

#### Depletion stages

Use one Rust `OreIdentity` per resource. Absent native metadata maps to an explicit
**`Uninitialized`** deposit view with canonical identity but **no authoritative purity, max, remaining,
depletion stage or estimated cycles**; do not treat absence as `max == 0`. Read-only scanners and
mirror/block-load rebuilds preserve that state and never initialize it. Only an initialized native
metadata snapshot enters these exact integer rules, with multiplication performed in `u64`:

```text
initialized max == 0             -> invalid content/state; never divide or guess
remaining == 0                   -> Exhausted: factuanti:stone
remaining * 100 > max * 66       -> Full
otherwise remaining * 100 > max * 33
                                 -> Medium
otherwise remaining > 0          -> Low
```

Thus exactly 66% is **Medium**, exactly 33% is **Low**, 67% is Full, and zero is stone. Full uses the
existing base ore node to avoid unnecessary saved-ID changes; planned `<base>_medium` and
`<base>_low` ordinary nodes represent the other stages. The registry maps every variant back to the
same canonical `OreIdentity`, raw item and F07 deposit. At zero, the approved postimage replaces the
node with stone and removes only deposit-specific metadata fields; it never leaves a second active
counter or fabricates a new deposit.

**Uranium glow is required:** the existing uranium base/full node and every uranium medium/low stage
variant use **`light_source = 5`**. Final stone uses its normal zero light. Other ore variants keep
their explicitly registered light values. This is a fixed v1 art decision, not an optional item to
remove later.

The finite `ore_remaining`/`ore_max` counter remains native metadata storage-of-record once
initialized. Rust derives `DepletionStage` only from initialized native snapshots and includes native
pre/postimages only as transient §0.3 recovery data; it does not persist a second authoritative
counter in `factuanti_sim.dat` or the journal. Absent metadata remains `Uninitialized` with no
authoritative amount during ordinary recovery and block-load/mirror reconciliation, which never
initializes it. Initialization occurs only through the locked F08 inspection/extraction contract in
§0.2; initialized native metadata wins ordinary recovery.

#### Machine variants and static names

- Rust maps `Running` to the registered active variant and all non-running states to the base/
  inactive variant; formspec text separately distinguishes Idle, NoInput, OutputFull, NoPower and
  NoFluid. Presentation state is derived from actual Rust machine state and is not independently
  persisted.
- **Active variants have no `factory_*` groups.** Their variant-to-base dig/drop mapping is explicit
  Rust registry data, never a C++ substring guess. This prevents a visual swap from creating a second
  machine, power node, fluid node or logistics node.
- `NodeVariantRegistry` is a process-lifetime Rust `OnceLock` registry of stable variant IDs and
  owned node-name `String`s, initialized once from validated content before workers or adapters start.
  A transition carries only the variant ID, never a newly allocated string or pointer payload. At
  apply time, the thin adapter calls **planned** caught `factory_node_name_for_variant_locked(id)`;
  Rust returns a borrowed pointer into the immutable registry, C++ immediately copies it for
  `Map::setNode`, and neither side frees or retains that pointer. An unknown ID returns an explicit
  error, never null-as-success. The obsolete pointer POD/assertion and every pointer-bearing
  migration/alternative message path are deleted with their consumers; no per-transition allocation
  or string leak is permitted.
- The adapter applies only an approved `Map::setNode` CAS postimage, preserves the complete gameplay
  metadata/inventory/item-metadata preimage, marks the block modified and emits normal stock map
  updates through the engine's ordinary block-update path. It does **not** dispatch `MapEditEvent` or
  a placement `MEET_ADDNODE` for a presentation swap and does not call
  `add_machine`/power/fluid/logistics registration. An adapter test showing that a map-edit event is
  needed is an adapter defect to fix, not permission to re-register; acceptance must prove
  registration counts remain unchanged.

#### Deposit and effect view models

- Right-clicking a deposit uses F16's normal inspection, which calls F07's shared initialization
  operation. While native metadata is absent, the view is **`Uninitialized`** and shows canonical
  identity but no authoritative purity, `remaining/max` or estimated cycles. The first approved
  inspection is a mutating locked F08 batch under `EnvAutoLock` then the Rust lock: it derives
  identity/type, purity, max and remaining from deterministic content, world seed and position, and
  prepares canonical map pre/postimages and the complete Rust delta. The thin adapter CAS-applies/
  saves the native postimage and returns actual readback; the single `factory_batch_commit_locked`
  verifies it, appends `committed` itself, then applies the prepared Rust delta and closes
  mirrors/generation. Inspection initializes **without decrement**; only after the helper returns the
  actual committed result does the formspec display the initialized values, and subsequent views are
  read-only.
- F07 drill/manual extraction and F21 pump extraction use the same deterministic initialization
  contract, but initialize and decrement in the **same atomic postimage**. Every concurrent first
  user—inspection/inspection, inspection/extraction or extraction/extraction—revalidates the native
  hash under the same lock, so exactly one initialization succeeds; other users re-read/revalidate
  before further work, with no duplicate initialization or double decrement. Scanners, presentation
  caches and mirror/block-load rebuilds never initialize and report no authoritative amount while
  metadata is absent. Estimated cycles use F07's documented yield only after initialization, are
  labeled an estimate, and change only after an actual F07 extraction result returned by the single
  commit helper.
- Rust emits presentation effect descriptors inside generation-checked results. C++ only translates
  approved descriptors into existing sound, particle and map-update packets. Default caps per
  presentation flush are **8 sounds, 32 particles and 32 node updates**, with effect positions limited
  to a **32-node radius** around the source. These are balance defaults to measure through F09, not
  measured facts and not an F17 dependency. Deduplicate repeated state transitions and drop excess
  cosmetic effects without changing simulation state.
- Every `GameItem`/node texture reference and every obtainable item display name is enumerated
  dynamically. Referenced textures must exist, pass the engine image decoder and render in a stock
  client; missing/undecodable assets fail content acceptance rather than silently disappearing. Add
  and validate the medium/low/active textures and any sound assets through the same Rust content
  registration path. Specifically decode/render the existing gangue PNG before marking it accepted.

### Ordered implementation steps

1. Land F12's `add_machine` idempotence and native-mirror reconciliation first. Add the shared F07
   `OreIdentity` and static Rust variant registry, preserving existing base node IDs and defining
   explicit medium/low/active mappings and variant-to-base dig behavior.
2. Register the ordinary variant nodes and textures from Rust. Set uranium base/medium/low
   `light_source = 5`, set active-variant factory groups to zero, and validate every asset/display
   name, including the present gangue PNG.
3. Implement the exact integer depletion view stage and machine-state view models in
   `sim/presentation.rs`. Consume actual F07/F11 results; never decrement a counter or advance machine
   logic in the presentation module.
4. Replace pointer-style node-change transport with stable variant IDs and the `OnceLock` registry.
   Implement **planned** `factory_node_name_for_variant_locked(id)` with borrowed-name lifetime and
   explicit invalid-ID errors; C++ copies the name immediately. Implement the thin `Map::setNode` CAS
   adapter with canonical metadata pre/postimages, no placement event and normal stock map updates.
   Prove complete metadata equality for non-final/active swaps, the exact approved deposit-field diff
   at final exhaustion, and unchanged machine/power/fluid/logistics
   registration counts in a real C++ test.
5. Add the deposit formspec through F16 normal inspection calling F07's shared operation. Keep the
   absent view `Uninitialized`/no-amount; make the first approved inspection a locked F08 batch with
   deterministic content/world-seed/position inputs, canonical postimages, helper-owned commit/close
   and zero decrement. Revalidate concurrent first users by native hash so exactly one initialization
   succeeds, keep later views read-only, and keep scanners/mirror rebuilds no-init/no-amount. Add
   bounded sound/particle/map effect descriptors, register assets through Rust content and emit only
   stock packets; enforce the 8/32/32/radius-32 defaults and coalesce duplicate transitions.
6. Rebuild derived presentation after restart/chunk load without initializing absent deposits or
   inventing amounts, keep underlying native counters and Rust machine state in their §0.2 homes, and
   run journal crash/recovery tests for a swap concurrent with extraction/production, including
   commit-append failure and post-commit-close recovery without a second append. Delete legacy
   depletion/presentation hooks, leaked-string paths and dead FFI/PODs with call-site/test updates;
   migrate only saved IDs/layouts that change.

### Tests

- **Rust stage/registry tests:** for max 100 verify remaining 100/67 = Full, 66/34 = Medium, 33/1 =
  Low and 0 = Exhausted; repeat with odd/max-large values using `u64`, and reject max 0. Verify every
  base/variant maps to one `OreIdentity`, uranium variants all have light 5, active variants have no
  factory groups, variant-to-base dig mapping is exact, the `OnceLock` registry initializes once with
  immutable names, and unknown variant lookup returns an explicit error.
- **Rust view/effect tests:** every machine state maps to the correct active/inactive/text view;
  repeated identical transitions emit no duplicate effect; flushes never exceed 8 sounds/32
  particles/32 node updates/radius 32. Absent deposits remain `Uninitialized` with no authoritative
  amount for scanners, presentation and mirror rebuilds. Prove first F16 inspection initializes
  deterministic content/world-seed/position values inside locked F08 with zero decrement, F07/F21
  extraction initializes+decrements in one postimage, and inspection/inspection,
  inspection/extraction and extraction/extraction races revalidate the native hash so exactly one
  initialization succeeds with no double decrement. Later views are read-only and estimated cycles
  follow F07. Commit-append failure produces no initialization/publication; post-commit close failure
  recovers once from the committed record without another append. Statically audit that no transition
  allocates/leaks a node name.
- **Real C++ adapter tests:** capture canonical metadata/inventories before and after actual
  `Map::setNode` non-final stage and active/inactive swaps; assert byte-equivalent gameplay metadata,
  correct node ID/param fields, block dirty/map packets, uranium light and unchanged registration
  counts. For final exhaustion, assert the exact approved diff: stone plus removal of only the
  deposit-specific fields, with inventories and unrelated metadata byte-equivalent. Prove the
  borrowed registry name remains valid through the immediate C++ copy and an unknown variant ID
  causes no mutation. Inject pre-`prepared` CAS failure for no mutation and post-`prepared` failure
  for exact §0.3 recovery.
- **Real C++ deposit initialization tests:** start with genuinely absent native metadata and prove
  scanners/mirror rebuilds perform no writes and expose no authoritative amount. Race two first
  inspections and inspection versus F07/F21 extraction through real locked F08 batches; canonical
  native-hash revalidation permits exactly one initialization, inspection leaves `remaining == max`,
  and extraction applies initialization plus the documented decrement in one postimage. Verify the
  single helper checks actual readback, appends `committed` itself, then applies the delta/syncs
  mirrors/closes generation once and returns actual results, with no caller-side second close.
  Inject append uncertainty and post-commit close failure to prove no premature publication and no
  blind re-append.
- **Journal/recovery tests:** crash after baseline, prepare, each map/database save, before commit
  append, during/uncertain commit append, after durable append before/during in-memory close, after
  post-commit close failure, checkpoint/truncation and during recovery while first inspection
  initializes a deposit, extraction initializes/decrements or changes a stage, or a machine changes
  active state. Verify absent metadata remains `Uninitialized`/no-amount on mirror rebuild, exactly
  one initialization and no duplicate decrement, initialized native counters win ordinary recovery,
  no second counter, no duplicated items/machines/publication and no presentation-driven reset.
- **Asset and stock-client tests:** run the engine decoder over every referenced texture/sound and
  render every obtainable item/variant with an unmodified client, explicitly including gangue and
  uranium glow. Observe depletion 66/33 boundaries, final stone, machine swaps, deposit formspec and
  bounded effects through normal packets with Lua idle; no C++/stock result is claimed until executed.

### Edge cases, security, persistence and bandwidth

- Clients cannot submit a stage, variant ID, light level, remaining counter, machine registration or
  effect descriptor as authoritative data. Rust validates content and actual state; C++ retains engine
  security and emits only approved stock packets/prediction repair.
- Presentation is derived, not independently persisted. Absent deposits remain `Uninitialized` with
  no authoritative amount during scanner/presentation/mirror reads; only the locked F08 inspection or
  extraction contract initializes them, with inspection no-decrement and extraction atomic
  initialize+decrement. Initialized native finite counters/inventories follow native-wins ordinary
  recovery; Rust machine state follows snapshot/journal recovery. Ambiguous mismatches quarantine
  rather than resetting a deposit/machine, initializing during a rebuild, or clamping counts.
- Effect bursts and map updates are bounded/coalesced as above; formspecs are generated on demand.
  Journal images containing native counters are transient recovery data only and never become a
  second storage home.

### Dependencies

F01 real placement/map updates, F07 extraction/native deposit authority and F12 idempotence are
mandatory; F03/F04/F08/F09 supply registry, generation, persistence and acceptance. F18/F19 reuse the
static variant/effect interfaces for reactor/rocket feedback but do not own them. F17 statistics/HUD
alerts are separate and are not a prerequisite for F16's bounded presentation effects.

### Done criteria

- [ ] Exact 66/33 integer stages, final stone, one shared `OreIdentity`, required uranium
      `light_source = 5` on base/medium/low variants and initialized-native-counter-wins recovery all
      pass tests; absent metadata is never treated as zero.
- [ ] Absent ore/oil metadata remains `Uninitialized` with no authoritative amount for scanners and
      mirror rebuilds; first F16 **ore** inspection or F07 **ore** / F21 **oil-pump** extraction
      initializes deterministic content/world-seed/position values in locked F08, inspection has
      zero decrement, extraction initializes+decrements atomically, and concurrent native-hash
      revalidation allows exactly one initialization without double decrement. F16 has no oil
      inspection initializer in v1.
- [ ] Active variants have no factory groups; static Rust node names are never leaked per transition;
      real `Map::setNode` CAS non-final/active swaps preserve all gameplay metadata and do not
      re-register machines/power/fluid/logistics nodes; final exhaustion changes only the approved
      stone/deposit-field diff.
- [ ] Deposit/machine view models, validated textures/display names/sounds and bounded 8/32/32/
      radius-32 stock effects work through real C++ and unmodified-client tests; only the first
      approved F08 inspection initializes and later views are read-only; the present gangue PNG is
      validated, not duplicated or called missing.
- [ ] Journal crash/recovery and chunk-reload tests pass without a second counter or presentation-
      driven state reset; obsolete C++/pointer/FFI paths are deleted with call-site/test updates.

---

## 8. F17 — Production statistics, HUD alerts and privileged admin commands

**Priority:** P2. **Wave:** 3 (not wave 2). **Roadmap dependencies:** F02, F03, F08, with F09's
stock-client harness; complete before F19. F19 depends on F17, never the reverse. F10 does not
depend on F17.

### Objective and non-goals

Provide Rust-owned production statistics, bounded HUD alerts and exactly three privileged admin
commands: `/factuanti_stats`, `/factuanti_give` and `/factuanti_teleport`. F02 supplies only generic
engine command/authentication/packet adaptation. Each feature owns its own parser and handler; there
is no shared F17 dispatcher and no tech/scan/logistics/weather ownership cycle.

Non-goals: ownership of `/factuanti_tech` (F10), `/factuanti_scan` (F23), `/factuanti_logistics`
(F24), `/factuanti_weather` (F25), a new auth database or Lua shim, client/protocol changes, stats
counted from hints, or a C++ statistics/game-rules mirror.

### Current evidence versus target

- Current `FactorySim` has legacy `total_produced`, `total_eu_produced`, discovery/built counters and
  milestone checks, but no bounded production-statistics view, HUD alert scheduler or admin command
  handlers. Existing counters are updated from legacy worker/turbine paths, not a canonical actual-
  committed batch result.
- No `factuanti_admin` command implementation or feature-owned Rust command modules exist. F02 must
  provide generic engine adaptation only; it must not become a prerequisite dispatcher owned by F17.
- Native player inventories and position synchronization already exist in the engine. The target
  uses those storage/security/packet paths with Rust-approved requests and actual results, not a
  parallel player inventory or position save.
- The executed Rust and general C++ suites pass, but they do not exercise these command/auth/
  adapter paths or stock-client command scenarios. All acceptance below remains target work.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/stats.rs` | **New:** `ProductionStats`, actual-result aggregation, bounded views and HUD alert descriptors |
| `factory_rust/src/commands/stats.rs` | **New F17-owned** `/factuanti_stats` parser/descriptor/authorized view handler |
| `factory_rust/src/commands/give.rs` | **New F17-owned** `/factuanti_give` parser, F03 item validation and actual grant/leftover result |
| `factory_rust/src/commands/teleport.rs` | **New F17-owned** `/factuanti_teleport` parser, coordinate validation and position request |
| `factory_rust/src/sim/mod.rs`, `sim/cycle.rs`, `sim/transfer.rs` | Report only actual committed production/transfer/power results to stats in the same batch delta |
| `factory_rust/src/ui/formspec.rs`, `ui/hud.rs` | **New/extended Rust view models** for bounded stats and no-fuel/output-full/power-deficit alerts |
| `factory_rust/src/ffi.rs` | Generic typed command/view/result adaptation only; no stats POD or protected pre-auth response |
| `src/network/serverpackethandler.cpp` | Typed command/inventory/position entry points; preserve engine checks and pre-apply inventory veto |
| `src/server.cpp`, `src/server.h` | Actual `Server::checkPriv()` authentication and existing player-position synchronization such as `PlayerSAO::setPos`/`Server::SendMovePlayer` after re-verification |
| `src/factuanti/factory_bridge.cpp/.h` | Delete obsolete native parsers/stats mirrors/FFI; retain canonical native CAS/apply and stock packet adaptation |
| `src/test/test_factuanti.cpp`, F09 | Real privilege, inventory, position, stats persistence/crash and unmodified-client tests |

### Command and privilege contract

F17 owns only these commands, all requiring **`factuanti_admin`**:

| Command | Parsed v1 form | Behavior |
|---|---|---|
| `/factuanti_stats` | `/factuanti_stats [page]` | Bounded read-only production/network statistics; no mutation. |
| `/factuanti_give` | `/factuanti_give <player> <item_name> <count>` | Administrative grant with actual granted/refused-leftover reporting; count is 1–65535 (safety default). |
| `/factuanti_teleport` | `/factuanti_teleport <player> <x> <y> <z>` | Teleport an online named player through existing position synchronization; finite in-map coordinates only. |

`factuanti_admin` is provisioned by the operator in the existing `auth.txt` or equivalent SQLite auth
backend. Do not depend on stock Lua `/grant` for an unregistered custom privilege while game Lua is
idle, and do not add a Lua shim or second auth database.

Every command uses this exact sequence:

1. F02 forwards a typed command envelope containing the authenticated engine player identity and raw
   arguments. The feature-owned Rust parser validates syntax and returns only a descriptor containing
   the command, required access and parsed arguments; it returns no stats, inventory, position or
   other protected data at this stage.
2. C++ performs `Server::checkPriv()` and all applicable engine distance/protection/online-player
   checks, then returns actual allow/deny. Denial emits a bounded stock chat/refusal and mutates
   nothing. A client-claimed name or privilege is never trusted.
3. Only after engine authorization does Rust run the feature-owned handler, revalidate current state
   and build a read model or native request. Rust does not re-route other features' commands.
4. C++ applies only the approved canonical native CAS/postimage or emits the approved stock view/
   position packet and returns the actual result. Rust commits statistics/state only from actual
   committed results.

### Statistics and HUD data rules

New logical Rust data, not an FFI POD:

```rust
pub struct ProductionStats {
    pub items_produced: BTreeMap<u16, u64>,
    pub eu_produced: u64,
    pub eu_consumed: u64,
    pub machine_cycles: BTreeMap<u8, u64>, // validated MachineType discriminant
}
pub struct EngineStatsSnapshot {
    pub game_time: u64,          // converted from the engine's persisted u32 whole seconds by the thin adapter
    pub online_players: u32,     // current engine snapshot, not a saved counter
}
```

- Aggregate **actual committed results only**. Item production counts outputs created by committed
  recipes/reactor/refinery operations, not transfers, admin grants, hints or rolled-back work. EU
  produced counts actual generator/turbine/reactor production, not battery discharge; EU consumed
  counts actual committed consumer demand. Machine histograms count committed cycle completions by
  validated machine type, not worker ticks.
- F17 live transfer diagnostics consume only original-live helper-returned committed F12
  `TransferResult { intent_id, status, moved }` outcomes; recovery restores F17's own committed stats
  delta and never reconsumes recorded operations. F17 never allocates intent IDs, performs A/C replay
  validation, treats session allocation high-water A as durable state, or counts a hint/refusal/
  status-6 replay as a move. F08/F12 own durable C (`next_intent_id`) and the exact prepared/committed
  replay record, while F17 persists only its own statistics delta.
- Update stats in the same prepared/committed batch delta as the producing operation, including the
  complete Rust poststate and `next_intent_id`. A crash/recovery replay must not count the operation
  twice. Checked addition is required; counter overflow stops mutation read-only for recovery rather
  than wrapping or clamping.
- Build per-item views through F03's unified `sorted_entries()` and sparse ID space, never a dense
  array indexed by an untrusted ID. Bound formspec pages to 64 entries (UI default), sort by stable
  item ID/name and reject unknown IDs. Network/machine counts are bounded snapshots, not an
  unbounded dump.
- F19's victory view consumes F17's Rust view model for playtime, items produced, EU produced and
  player count. Current `ServerEnvironment` stores `m_game_time` as `u32` whole seconds and keeps a
  separate fractional `dtime` counter; `step` adds the integer part of that counter to `m_game_time`.
  After re-verifying the signatures, the thin adapter converts the engine-persisted value to `u64`
  for the view, so **`playtime_seconds = game_time`**; it must not divide by the 20 TPS simulation
  rate or create a second clock. Player count comes from the current engine snapshot, and neither
  value becomes a second authoritative persisted counter. Production counters themselves use Rust
  snapshot/journal storage.
- HUD alerts are Rust descriptors for **no fuel, output full and power deficit**, derived from actual
  committed machine/power state. Default rate limit: at most **one alert per player per 5 seconds**
  (balance value), with one bounded HUD line and deduplication by player/alert kind/source. The rate
  limiter is session-scoped presentation state, not authoritative save data; C++ emits only stock HUD
  packets. F16's particle/sound caps are independent and do not depend on F17.

### Admin mutation rules

- **Give:** resolve the exact item name through F03; reject unknown names, invalid counts and client-
  supplied metadata. Simulate the complete target player inventory using actual stack limits and
  canonical item metadata. Merge only into existing stacks with identical canonical item metadata;
  otherwise use empty slots, and never strip or overwrite metadata to make a grant fit. The grant is
  **all-or-nothing**: if the full request does not fit, return
  `granted = 0` and `refused_leftover = requested` with no native mutation; if it fits, grant the
  full request in stable slot order and return `granted = requested`, `refused_leftover = 0`.
  Thus `requested = granted + refused_leftover` always holds, no partial stack is truncated and the
  refused leftover is explicitly reported as not created rather than dropped, deleted, clamped or
  silently lost. A later admin command is a new request, not an automatic retry that could duplicate
  items. When give changes only the player inventory and no authoritative Rust state, it follows
  §5.1/§5.2's accepted player-only edit rule: typed Rust authorization, thin native CAS/apply with
  actual results, native-wins ordinary recovery and the engine player save—never a second Rust
  player-inventory mirror or save file. If it is grouped with authoritative Rust state, include only
  touched lists/slots/item IDs/counts/metadata in the §0.3 canonical player images and use one
  grouped player-database durable transaction for that batch.
- **Teleport:** require an online target and finite coordinates inside engine map limits; reject NaN,
  infinity and out-of-range values before mutation. Use the verified existing `PlayerSAO::setPos` /
  `Server::SendMovePlayer` synchronization path; do not add a packet, include position in the
  field-scoped player journal image or persist a second Rust player position. Return actual
  success/failure through bounded stock chat.
- Both commands serialize with any intersecting in-flight batch under `EnvAutoLock` then the Rust
  lock and revalidate current native state. Accepted player-only edits remain subject to the typed
  Rust veto beside `check_inv_access` before `a->apply`; unvetted Factuanti paths reject.

### Ordered implementation steps

1. Implement the three F17-owned Rust parsers/descriptors and the exact authorization sequence above.
   Register only generic typed command adaptation in F02; do not create a shared dispatcher or move
   F10/F23/F24/F25 handlers into F17.
2. Add `sim/stats.rs` and instrument every actual committed production/power result to update the
   complete stats delta in the same F08 batch. `factory_batch_commit_locked` verifies actual native
   readback against prepared hashes/results and durably appends `committed` itself; only after that
   success does it apply the prepared stats/Rust delta in memory, sync derived mirrors, close
   generation once when required, and return actual results for publication. The caller does not
   apply stats, append, sync mirrors or close generation separately. Remove legacy hint-based counter
   updates and obsolete native stats mirrors/FFI with call-site/test updates.
3. Build bounded Rust stats formspec/HUD view models using F03 sorted entries and current engine
   snapshots for playtime/player count. Implement the 5-second/one-line alert default with stock HUD
   packets only.
4. Implement give through canonical player-inventory snapshots/CAS/apply and actual granted/leftover
   results, using native-wins player-only persistence unless the same batch also commits Rust state;
   implement teleport through the verified existing position synchronization path. Keep engine
   authentication/security ahead of every protected response or mutation.
5. Persist production stats through `factuanti_sim.dat` plus `factuanti_journal.log`; do not create a
   stats-specific file, player-inventory mirror or second auth/save database. Run stats journal
   crash/recovery tests proving no double counting, give native-save/CAS crash tests proving no
   duplicated grant, and mixed-batch §0.3 tests when give touches Rust state; follow
   primary/backup/quarantine rules for corruption.
6. Add real C++ auth/adapter tests and F09 stock-client scenarios for admin and non-admin users,
   full inventories, invalid teleport coordinates, HUD bounds and restart. Complete F17 in wave 3
   before starting F19.

### Tests

- **Rust parser/auth tests:** exact syntax and bounds for all three commands; descriptors expose no
  protected data before engine authorization; unknown items/players, NaN/infinite/out-of-map
  coordinates and oversized pages/counts fail closed. Cross-check the command table against F10/F23/
  F24/F25 ownership and prove there is no F17 dispatcher or F10/F17 dependency cycle.
- **Rust stats tests:** hints, refused operations and uncommitted work add nothing; committed
  item/EU/cycle results add exactly once, including when §0.3 recovery rolls a prepared batch
  forward; transfers and battery discharge are not production; repeated journal recovery is
  idempotent; sparse IDs/order/page bounds and checked overflow behave explicitly. Commit-append
  failure/uncertainty adds no stats and publishes nothing; post-commit close failure recovers the
  committed stats delta once without a second append or duplicate publication.
- **Rust HUD/give tests:** all three alert kinds obey one-per-player/5-seconds and bounded text;
  exact-fit, full and insufficient inventories prove all-or-nothing grants, satisfy
  `requested = granted + refused_leftover`, preserve existing stacks/metadata and never create the
  refused leftover.
- **Real C++ adapter tests:** provision `factuanti_admin` in the real auth backend; prove
  `Server::checkPriv()` allows admin and denies non-admin before protected data/mutation; exercise
  actual player inventory CAS/readback against prepared hashes/results, helper-owned single commit
  append/close with no caller-side second append/mirror/generation close, engine player saves and any
  grouped player-database save required by a mixed Rust/native batch, plus existing position
  synchronization. Verify no Lua grant/shim, second auth DB, native stats parser or custom packet is
  used.
- **Journal/crash tests:** for production stats and any mixed Rust/native give batch, cover after
  baseline, prepare, each map/player database save, before commit append, during/uncertain commit
  append, after durable append before/during in-memory close, after post-commit close failure,
  checkpoint/truncation and during recovery. Separately crash the player-only give native-save/CAS
  path. Restart and verify exact counters, no double counting, no duplicated items or publication,
  no blind second commit append, and correct backup/quarantine behavior.
- **Stock-client acceptance:** admin stats/give/teleport and non-admin denial work with an unmodified
  client and idle Lua; HUD alerts remain bounded during a production fault storm; restart preserves
  stats and F19 can display real playtime/items/EU/player-count values.

### Edge cases, security, persistence and bandwidth

- Authentication and engine protection are never replaced by Rust. Rust parsers/handlers receive only
  typed, authenticated requests and revalidate current state; denied requests mutate nothing and
  receive bounded stock refusals/prediction repair.
- Native player inventories/positions remain engine storage; production stats use Rust snapshot/
  journal. Player-only edits follow native-wins ordinary recovery; §0.3 prepared/committed/backup/
  quarantine rules apply whenever a batch also commits authoritative Rust state. Corrupt stats never
  reset to zero or clamp counts over a newer save, and position is never added to canonical player
  inventory images.
- Stats pages, command responses and HUD text are bounded; no per-tick full-registry dump, custom
  stats packet or unbounded alert queue is allowed. Batch/journal limits and latency budgets remain
  §0.3's, and admin/milestone/shutdown batches close immediately as required there.

### Dependencies

F02 generic engine command/auth/packet adapter, F03 unified item registry/sorted entries and F08
snapshot/journal are the roadmap prerequisites; F09 proves the real path. Producers such as F11/F12/
F14/F18/F21 supply actual results when present but are not owned by F17. F10, F23 and F25 use F02
directly and do not depend on F17; F24 follows F12; F19 depends on completed wave-3 F17.

### Done criteria

- [ ] F17 is wave 3 and owns only stats/give/teleport, all requiring `factuanti_admin` through the
      real existing auth backend; the exact parser→engine auth→Rust handler→CAS/stock-packet sequence
      and no-dispatcher/no-F10-cycle rules pass tests.
- [ ] Stats aggregate actual committed results only, use bounded F03 views and Rust snapshot/journal
      persistence, and crash/recovery never double counts or resets/clamps corrupted state.
- [ ] HUD no-fuel/output-full/power-deficit alerts are bounded to one per player per 5 seconds by
      default; give reports actual granted/refused leftover without loss/duplication and teleport uses
      existing position synchronization with validated coordinates.
- [ ] Real C++ auth/adapter, journal crash and unmodified-stock-client tests pass; obsolete native
      parsers/stats mirrors/FFI are deleted with call-site/test updates and no protocol/Lua/auth-
      database change is introduced.

---

## 9. F18 — Multiblock framework and functional nuclear reactor

**Priority:** P1. **Wave:** 4. **Roadmap dependencies:** F01, F04, F08, F10, F11, F12, F15;
F02/F09 apply to interaction and acceptance. **No F17 dependency.**

### Objective and non-goals

Implement reusable Rust multiblock validation and a functional nuclear reactor using ordinary nodes,
native inventories and Rust power/transfer/batch rules. Validate structure after placement, removal,
controller removal and chunk reload; consume nuclear fuel, produce actual committed EU and return
depleted uranium.

Non-goals: a C++ multiblock/rules module, a reactor-state POD or second simulation, placeholder
milestone nodes, an overheat/cooling gameplay mechanic, custom entities/protocol/Lua, or an F17
prerequisite. Temperature is status/warning only in v1.

### Current evidence versus target

- No multiblock framework, reactor controller, reactor simulation or launch-pad implementation exists
  in current `nodes.rs`, `sim/` or `src/factuanti/`. `content/recipes.rs` already has uranium ore ->
  uranium-235 -> `nuclear_fuel` recipes, and `content/items.rs` verifies `nuclear_fuel = 82` and
  `depleted_uranium = 83`; there is no functional consumer of that fuel.
- The pre-F12 source `MachineType` ends at Purifier=9; F12 adds Inserter=10. The roadmap then reserves
  transitional `MachineType::Reactor = 11` for F18 without renumbering either value; this is not an
  external compatibility requirement.
- F10's current milestone table contains a placeholder reactor node name. The target F10 functional
  event sink fires only from actual committed reactor EU production, never from placing a node with a
  placeholder name.
- The approved phase 6c pattern (`factuanti-roadmap.md` §8.2) fixes the reactor pattern as **3x3x2 casing** with controller
  `factuanti:nuclear_reactor_core`, and the launch-pad pattern as **5x5x1 concrete foundation** with
  controller `factuanti:launch_pad_core`. It requires invalid structures to shut down immediately,
  full output to hold without fuel consumption, and temperature to remain display/warning state only.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/multiblock.rs` | **New Rust framework:** `MultiblockDefinition`, relative block patterns, canonical snapshot validation, structure revision and controller state |
| `factory_rust/src/sim/reactor.rs` | **New:** reactor status/progress/temperature, fuel/output cycle decisions, actual EU export and F10 functional event |
| `factory_rust/src/content/node_defs.rs`, `nodes.rs` | Rust reactor casing/core definitions, planned `factuanti:reactor_casing` and `factuanti:nuclear_reactor_core`, core `unlock_tier = 3`, native inventory/formspec data |
| `factory_rust/src/sim/machine.rs` | Add transitional `MachineType::Reactor = 11` only where the shared machine registry needs it; no C++ reactor rules |
| `factory_rust/src/sim/power.rs`, `sim/transfer.rs`, `sim/cycle.rs` | Extend the Rust-only grid with planned `additional_production_acceptance(pos)` and `commit_cycle_production(pos, offered_eu) -> PowerExportResult`; consume F12 canonical fuel/output transfers and F11 complete-capacity/commit decisions. F14 configuration is not a prerequisite; defaults apply until it lands |
| `factory_rust/src/sim/mod.rs`, `sim/batch.rs` / F08 | Structure-revision CAS preconditions, complete Rust reactor delta and `next_intent_id` in every committed batch |
| `factory_rust/src/ui/formspec.rs`, `sim/presentation.rs` | Fuel/spent-fuel/EU/temperature/status/warning views and bounded F16 effects |
| `src/server.cpp`, `src/factuanti/factory_bridge.cpp/.h` | Forward typed map events and provide canonical native node/inventory snapshots/CAS/apply only; no structure or reactor decisions |
| `src/factuanti/machine_inventory.cpp` | Idempotent native fuel/input/output metadata storage only |
| `src/test/test_factuanti.cpp`, F09 | Real structure/map/inventory/power/crash/reload and stock-client reactor acceptance |

### Pattern and state formats

New logical Rust data:

```rust
pub struct MultiblockDefinition {
    pub controller: String,
    pub controller_offset: BlockPos,
    pub blocks: Vec<RelativeBlock>, // expected canonical node ID and relative position
}
pub struct ReactorState {
    pub structure_revision: u64,
    pub status: ReactorStatus,
    pub progress: u32,
    pub temperature: u8,
    pub pending_cycle_eu: u64,       // 0 before ready; 100_000 only while ready-held; cleared on commit/reset
}
pub struct PowerExportResult {
    pub accepted_eu: u64,
    pub curtailed_eu: u64,
}
```

`ReactorStatus` includes `NoPowerAcceptance` for this generator-specific export hold; it is distinct
from a consumer machine's `NoPower` input state. The phase document specifies dimensions and controller
names but not a controller offset. V1 fixes
this deterministic convention rather than leaving implementation alternatives:

- **Reactor:** relative X/Z = 0..2 and Y = 0..1. The controller is at **(1,1,1)**, the center of the
  upper layer; the other 17 positions are `factuanti:reactor_casing`. The complete 3x3x2 pattern is
  required, with no extra replacement blocks inside it.
- **Launch pad (framework definition consumed by F19):** relative X/Z = 0..4 and Y = 0. The
  controller is at **(2,0,2)**; the other 24 positions are the unified `factuanti:concrete` node.
- Validation compares the current canonical native node snapshot against every relative position and
  computes a deterministic structure revision from sorted `(relative_position,node_id)` entries.
  Extra adjacent blocks outside the declared pattern do not invalidate it; missing/wrong/controller-
  removed blocks do. Rust revalidates on every relevant typed map event and block load. A saved
  “valid” flag is never trusted without current native revalidation.

### Reactor rules

- The core uses fixed F10 **`unlock_tier = 3`**. Fuel/input and spent-fuel/output native inventories
  are engine storage and native-wins during ordinary recovery; Rust owns reactor progress, status,
  temperature, structure revision and pending cycle state in snapshot/journal storage.
- V1 balance defaults are **200 ticks per fuel cycle** and a **100,000 EU offer at each successful
  ready-cycle commit** (equivalent to 500 EU/tick offered over that cycle). Actual accepted EU follows
  the acceptance/curtailment rule below and may be lower. These are explicitly **unmeasured v1 balance
  defaults**, not current measurements or playtesting evidence. One `nuclear_fuel` (ID 82) is consumed and one `depleted_uranium` (ID 83) is
  produced only at a successful ready-cycle commit.
- While valid and running, Rust advances progress and temperature in its temporary poststate. EU is
  **not exported piecemeal from worker hints**. Before ready, `pending_cycle_eu = 0`; reaching 200
  makes the cycle ready with `pending_cycle_eu = 100_000`. At ready commit, Rust revalidates current
  structure, native fuel, complete spent-fuel output capacity, F10 unlock and the connected Rust power
  port against the evolving batch poststate.
- The planned Rust-only `additional_production_acceptance(pos)` computes the v1 acceptance bound from
  the current network, treating one power-solve tick's EU/tick values as EU available for this atomic
  commit. The resulting `D + B - G` acceptance/curtailment rule is an **unmeasured v1 balance default**
  and accounting convention, not a measured physical model. With checked `u64` sums:
  `D` = all connected consumer demand before this offer (including currently shed demand, avoiding a
  circular powered-set calculation); `B` = the sum over batteries in ascending position of
  `min(capacity - charge, charge_limit)` (default limit 100 until F14 lands); `G` = other current
  generator production excluding this offer. Compute `S = checked_add(D, B)` and
  `A = if S > G { S - G } else { 0 }`; overflow stops mutation read-only, and `charge > capacity` is
  corrupt state requiring §0.3 recovery/quarantine, never a saturating clamp. No port or `A = 0`
  gives `NoPowerAcceptance`: hold progress at 200 and pending EU at 100,000, with no fuel consumption,
  spent output or export.
- With `A > 0`, `commit_cycle_production` returns `PowerExportResult { accepted_eu: min(100_000, A),
  curtailed_eu: 100_000 - accepted_eu }`, with checked invariant
  `accepted_eu + curtailed_eu = 100_000`. One atomic commit consumes exactly one fuel, creates exactly
  one depleted uranium, applies accepted EU to current demand and then batteries in ascending position
  under the Rust solver, and clears progress/pending EU. Curtailed EU is reported but never added to
  pending EU or queued for later duplication. Only `accepted_eu` counts for optional F17 stats and
  F10's nuclear milestone, which requires `accepted_eu > 0`. Reactor position/cycle/batch ID keys those
  progression/stats changes in the same prepared Rust delta; the helper verifies the actual
  `PowerExportResult`, durably appends, then applies reactor/progression/stats state exactly once.
  Returned results drive publication only, and committed-delta recovery is idempotent without a caller-
  side sink. Earlier reactor commits in the same batch update demand, production and battery charge in
  the temporary poststate before the next acceptance calculation, so two reactors cannot spend the same
  capacity.
- `NoFuel`/missing input shuts down, resets progress to 0 and clears pending cycle EU, with zero new
  exported EU. `OutputFull` at a ready cycle holds progress exactly at 200 and pending EU at 100,000
  without consuming fuel or exporting EU; freeing the complete output capacity permits one later
  actual commit after all revalidation. `NoPowerAcceptance` follows the same hold rule, and a subsequent
  missing-fuel revalidation clears both as above. Invalid structure at any time causes **immediate
  shutdown, zero EU export and progress/pending-EU reset**; no fuel is consumed by the invalid
  transition, and previously committed EU/statistics are never erased.
- Temperature increases by **1 per running tick**, capped at 100. Whenever the reactor is not running
  (idle, invalid, no fuel, no power acceptance or output hold), it decreases by **1 per tick** down to 0
  (balance default). Warning is displayed when temperature is **strictly above 80**. Temperature 100 has no
  gameplay effect: it does not shut down, damage, explode, reduce EU or consume extra fuel. There is
  no overheat mechanic in v1; a separate complete overheat/cooling design would require new approval.
- Structure revision is part of every reactor batch's CAS preconditions. If a component breaks before
  `prepared`, validation changes nothing; if it breaks or an adapter failure occurs after `prepared`,
  stop the whole batch and follow §0.3 exact roll-forward/quarantine recovery. Never export EU from a
  stale valid-structure hint and never use a post-prepared rollback branch.
- Fuel and output movement uses F11 batch decisions and F12 canonical transfers where a native
  inventory boundary is crossed. The reactor does not gain a direct inventory shortcut or a separate
  C++ power injection path.

### Ordered implementation steps

1. Add the Rust reactor/casing content and generic `sim/multiblock.rs` pattern validator with the
   explicit controller offsets above. Register ordinary nodes through the thin content adapter and
   set core `unlock_tier = 3`; add transitional Reactor=11 only to the shared Rust machine enum.
2. Forward typed placement/removal/controller/chunk-load snapshots to Rust. Validate the complete
   pattern, compute structure revision and activate only a currently valid controller. Any invalid
   transition immediately shuts down with zero EU export and resets progress/pending EU without erasing
   previously committed production; remove any placeholder build-milestone condition.
3. Implement `sim/reactor.rs` cycle/status/temperature rules and the exact ready-commit revalidation,
   `NoPowerAcceptance` hold and accepted-EU/curtailment rules above. Integrate F11 complete output capacity,
   F12 native fuel/output transfers and actual results from the existing Rust power port in one F08
   batch; do not add C++ reactor logic or a separate EU driver.
4. Add the Rust formspec for fuel, spent fuel, structure/status, actual accepted/curtailed/pending EU,
   temperature and above-80 warning. Use only bounded F16 presentation effects; temperature remains
   informational.
5. Include structure revision and the complete reactor Rust delta in the common
   `factory_batch_prepare_locked` record with `next_intent_id`. The thin adapter CAS-revalidates the
   structure and CAS-applies/saves approved native fuel/output postimages, then returns actual
   readback; call the single `factory_batch_commit_locked`: it verifies actual native readback against prepared hashes/results,
   durably appends `committed` itself, applies the prepared reactor delta in memory only after that
   success, syncs derived mirrors, closes generation once when required, and returns actual results
   for publication. The caller does no second append, delta application, mirror sync or generation
   close. Use `factory_batch_recover_locked` before new mutations at startup; append failure leaves
   `prepared` read-only with no in-memory mutation/publication, and post-commit close failure
   recovers from the committed record without re-appending. Revalidate after restart/chunk reload,
   run all crash points and preserve native inventories under ordinary native-wins recovery. Migrate
   only saved IDs/layouts that actually change.
6. Include F10's functional nuclear event and, when F17 is present in the integrated pack, its stats
   delta in the same prepared Rust poststate, keyed by reactor position/cycle/batch ID. The helper must
   verify actual `accepted_eu > 0` against that poststate before applying the committed progression/
   stats delta exactly once; callers never invoke the sink or update stats after return. Recovery
   restores the committed delta idempotently. Reactor operation and F18 acceptance do not depend on
   F17. Delete obsolete placeholder hooks/FFI/mirrors and update call sites/tests.

### Tests

- **Rust multiblock tests:** valid 3x3x2 and 5x5x1 patterns; every individual wrong/missing block;
  controller removal; extra outside blocks; deterministic revision ordering; placement/removal and
  chunk-reload revalidation. Prove a saved valid flag cannot activate an invalid current structure.
- **Rust reactor tests:** exact 200-tick/100,000-EU-offer **unmeasured v1 balance defaults** and checked
  `accepted_eu + curtailed_eu = 100_000`; pending EU is 0 before ready and 100,000 only while
  ready-held. One fuel -> one depleted uranium and actual accepted EU exactly once.
  No fuel, no port/zero `D + B - G` acceptance and full output consume/export nothing; output/
  no-acceptance holds are exactly progress 200/pending 100,000. Test `D + B - G` below/at/above zero,
  positive partial acceptance (for example 40,000 accepted + 60,000 curtailed), full acceptance,
  cleared progress/pending after commit, no later duplicate export, and two ready reactors in one
  batch revalidating the second acceptance against the first commit's temporary poststate. Invalid
  structure immediately gives zero EU export, resets progress/pending and preserves fuel/output and
  earlier committed EU. Test pre-`prepared` structure refusal with no
  mutation and post-`prepared` failure through exact §0.3 roll-forward/quarantine recovery. Inject
  commit-append failure/uncertainty and prove no reactor delta, EU, mirror/generation close or stock
  publication; inject post-commit close failure and prove committed-record recovery without another
  append or duplicate EU.
- **Journal/crash tests:** for fuel/output/EU/temperature/milestone batches, crash after baseline,
  prepare, each map/player database save, before commit append, during/uncertain commit append, after
  durable append before/during in-memory close, after post-commit close failure, checkpoint/
  truncation and during recovery. Append failure produces no reactor delta, EU, milestone or stock
  publication; post-commit close failure recovers from the committed record without a blind re-append.
  Verify exact roll-forward/quarantine, no duplicated fuel/depleted uranium/EU/milestone and no
  temperature/progress reset outside the approved committed delta.
- **Temperature tests:** +1 running tick, cap 100, -1 non-running tick, warning at 81 but not 80, and
  no shutdown/damage/EU penalty at 100. Verify there is no overheat transition in the state machine.
- **Milestone/stats tests:** placeholder placement, hints, uncommitted EU and zero-acceptance holds
  produce no progression/stats delta. For prepared `accepted_eu > 0`, prove an actual-result mismatch
  follows §0.3 without applying Rust delta; after actual-result verification and durable append, the
  helper applies F10's keyed nuclear milestone and optional F17 stats by exactly `accepted_eu` once.
  Helper return drives publication only. Test both prepared/no-committed roll-forward and direct
  existing-committed recovery: each restores the functional delta exactly once without caller-side sink
  invocation, helper re-close or blind append. Append failure produces no delta/event/publication;
  post-commit close failure produces no duplicate milestone/stats transition; curtailed EU is never
  counted and no network exactly-once claim is made.
- **Real C++ adapter tests:** build/break/reload real ordinary-node structures and native fuel/output
  inventories; verify canonical structure CAS preconditions, controller metadata preservation and
  byte-identical fuel/output after invalid-structure refusal, grouped map/player saves, actual
  readback verification against prepared hashes/results, one helper-owned commit append and
  mirror/generation close with no caller-side second close, actual power/transfer results and no C++
  structure/reactor rules. Inject failure after each database save, during/uncertain commit append,
  after durable append during close, and during recovery; prove no premature publication and no blind
  re-append.
- **Stock-client acceptance:** a survival player assembles and unlocks the reactor, observes fuel/
  accepted/curtailed/pending EU, depleted output and temperature/warning, breaks a casing block and
  sees immediate shutdown/zero EU export with fuel/output preserved, restarts and reloads chunks, and
  repeats recovery without duplicated fuel, EU or milestones using an unmodified client and idle Lua.

### Edge cases, security, persistence and bandwidth

- Clients cannot submit structure validity, revision, temperature, EU, fuel consumption or milestone
  completion. C++ retains distance/privilege/protection checks; Rust revalidates F10 unlock and every
  current native block/inventory before apply. Unvetted inventory paths reject before `a->apply`.
- Native map blocks/inventories are engine storage and native-wins in ordinary recovery; Rust reactor
  state uses §0.3 snapshot/journal recovery. Valid committed records never roll newer native state
  back; backup requires matching native baseline/no newer committed delta, otherwise quarantine.
- Pattern snapshots are fixed and small (18 reactor positions, 25 pad positions), and formspec/effect
  updates occur on actual state changes with F16 caps. Batch size, journal bytes, grouped durable
  saves and latency limits remain §0.3's; no per-tick custom reactor packet is added.

### Dependencies

F01 map interaction, F04 transaction/generation integrity, F08 persistence, F10 unlocks/milestone
sink, F11 recipe/capacity decisions, F12 transfers and F15 generated content are mandatory; F02/F09
provide secure interaction and acceptance. The existing Rust power-grid interface supplies EU
results; F14 configuration is not a prerequisite, and F16 supplies bounded presentation. F17 is not
a prerequisite; F19 reuses the multiblock framework and depends on F18.

### Done criteria

- [ ] Rust `sim/multiblock.rs` validates the exact reactor/pad patterns after every relevant map
      event and reload; no C++ multiblock/reactor rules or placeholder activation path remains.
- [ ] Invalid structure immediately shuts down with zero EU export, resets progress/pending EU and
      preserves fuel/output and earlier committed production; fuel exhaustion shuts down. Output full
      or no power acceptance holds at progress 200/pending 100,000 without consumption/export. Successful
      commits conserve fuel/spent output and export actual accepted EU exactly once; curtailed EU is
      reported, never pending, duplicated or counted.
- [ ] Grid acceptance uses the checked `D + B - G` rule, explicitly labeled an **unmeasured v1 balance
      default**, in the evolving batch poststate, including per-battery limits, multi-reactor
      revalidation and overflow/corrupt-charge refusal; no hidden EU queue or second power authority
      exists.
- [ ] Temperature follows the exact +1/-1/cap/warning rules and has no gameplay effect at 100; no
      overheat mechanic exists in objective, steps, tests or done criteria.
- [ ] F10's nuclear milestone and any integrated F17 stats change only from helper-verified actual
      `accepted_eu > 0` in the same committed Rust delta, exactly once across prepared and existing-
      committed recovery with no caller-side sink; native inventory recovery, Rust reactor
      snapshot/journal and all crash/CAS tests pass.
- [ ] Real C++ adapter and unmodified-stock-client reactor scenarios pass with Lua idle/protocol
      unchanged; obsolete paths are deleted with call-site/test updates and migration only for saved
      ID/layout changes.

---

## 10. F19 — Rocket assembly, countdown, launch and victory

**Priority:** P1. **Wave:** 4, after wave-3 F17 is complete. **Roadmap dependencies:** F08, F10,
F11, F12, F16, F17, F18, F21; F04/F09 apply as transaction and acceptance foundations. F10 does not
depend on F17; F19 does.

### Objective and non-goals

Implement a server-authoritative launch-pad rocket state machine using the exact ordered part/fuel
requirements, shared F12 transfers, persistent countdown/launch state, bounded stock feedback and a
Rust victory formspec backed by real F17 statistics. Reuse F18's Rust multiblock validation for the
5x5x1 concrete launch pad.

Non-goals: a remote Moon region, custom entity, ordinary-node ascent animation, dimension packet,
“new game” button, direct inventory shortcut, C++ rocket rules, a rocket-specific save file or any
client/protocol/Lua change. Chat plus bounded particles/sound is the complete v1 launch-feedback
implementation; node ascent is not an optional acceptance path.

### Current evidence versus target

- Rocket part items and simplified recipes exist in `content/items.rs`/`content/recipes.rs`, but no
  launch pad, assembly state machine, countdown, launch event or victory formspec exists. The phase
  document fixes the order and quantities reproduced below.
- F18 supplies the planned Rust multiblock framework and the launch-pad pattern definition; F12
  supplies canonical TransferIntent=11 with separate session A/durable C high-waters, identical
  prepared/committed `next_intent_id = C_prepared` and fresh-only post-restart reuse of never-prepared
  IDs; F16 supplies bounded stock effects; F17 supplies the actual statistics view required for
  victory. These are dependencies, not completed integrations in the current evidence snapshot.
- Roadmap §5 requires one F08 snapshot/journal persistence path. Rocket stage/fuel/countdown must not
  acquire a separate blob/file or a corruption fallback that resets committed assembly to stage 0.

### Files and symbols to inspect or change

| File | Existing symbols / planned target |
|---|---|
| `factory_rust/src/sim/rocket.rs` | **New:** pad-keyed `RocketState`, exact assembly validator, countdown/launch transitions, recovery invariants and functional launch event |
| `factory_rust/src/sim/multiblock.rs` | Reuse F18 `MultiblockDefinition` for the 5x5x1 concrete foundation and `factuanti:launch_pad_core` |
| `factory_rust/src/content/node_defs.rs`, `nodes.rs` | Rust launch-pad controller/foundation definitions, fixed F10 unlock tier 4, native assembly inventory and formspec data |
| `factory_rust/src/sim/transfer.rs` | Shared F12 intent validation/actual results for every part/fuel submission; no rocket-specific executor |
| `factory_rust/src/sim/mod.rs`, `sim/batch.rs` / F08 | Complete rocket Rust delta, native pad postimages and `next_intent_id` in every committed batch |
| `factory_rust/src/ui/formspec.rs` | Pad stage/missing-input/fuel/countdown view and Rust victory view using F17 statistics |
| `factory_rust/src/sim/presentation.rs` | Bounded ignition/liftoff particle/sound descriptors within F16 caps |
| `factory_rust/src/content/progression.rs` | F10 functional Moon sink delta included only from helper-verified actual committed launch; no caller-side sink invocation |
| `src/server.cpp`, `src/factuanti/factory_bridge.cpp/.h` | Typed map/inventory events, canonical native CAS/apply and stock chat/formspec/particle/sound/map packets only |
| `src/test/test_factuanti.cpp`, F09 | Real pad inventory/structure/CAS/packet/crash/recovery and full stock-client ending acceptance |

### Exact assembly and submission rules

`RocketState` is keyed by launch-pad controller position and contains at least:

```rust
pub struct RocketState {
    pub structure_revision: u64,
    pub stage: RocketStage,
    pub accepted_in_stage: u16,
    pub fuel_barrels: u16,
    pub countdown_ticks_remaining: u32,
    pub next_announcement_t: u8,       // 10 at countdown start, then 9..0; persisted with the remainder
    pub status: RocketStatus,
    pub launch_batch_id: Option<u64>,
}
```

The required order is fixed:

| Order | Required input | Quantity | Verified current item ID |
|---:|---|---:|---:|
| 1 | `rocket_structure` | 4 | 100 |
| 2 | `rocket_engine` | 2 | 101 |
| 3 | `rocket_tank` | 2 | 102 |
| 4 | `rocket_guidance` | 1 | 103 |
| 5 | `rocket_fairing` | 1 | 104 |
| Fuel | `rocket_fuel_barrel` | 10 | 91 |

- A submission is accepted only for the current required item and only up to the remaining quantity
  for that stage. Partial submissions accumulate in `accepted_in_stage`; reaching the exact quantity
  advances to the next stage in the same committed batch. Fuel is accepted only after stage 5 is
  complete. Any wrong-item, duplicate, out-of-order, excessive (`count > remaining`) or post-complete
  request is rejected before intent creation with no mutation; the server never clamps an excessive
  client count to make it valid. The client count is only an untrusted request, and the pre-apply veto
  rejects any client inventory action that would exceed the remainder.
- Only a validated request becomes a server-constructed F12 TransferIntent=11 with canonical slots,
  generation-checked batch, journal and actual native result. Status 0 credits the full requested
  count; status 2 may credit a partial actual `moved` count and leaves the leftover at source, with a
  later request required for the remainder. Statuses 1/3/4/5/6 and every zero-move result change no
  rocket assembly/fuel state. Status 6 is ID<C durable-C replay or duplicate-batch rejection;
  retirement includes issued expected refusals and excludes ONLY never-issued IDs, with the exact
  `C_prepared` persisted even for an all-refused nonempty batch. Rust increments assembly/fuel state
  only by actual `moved`, never by the requested count. Metadata-bearing submissions that cannot be preserved receive status 3
  with no mutation.
- The pad formspec is a Rust read model showing current stage, exact missing item/remaining quantity,
  fuel `fuel_barrels/10`, structure/status and countdown. It never accepts a stage number, countdown
  value, launch command or statistics value from the client.
- Only complete ordered assembly with all 10 fuel barrels committed enters `Ready` and then
  `Countdown`. V1 countdown default is **200 ticks (10 seconds at 20 TPS)**. Invalid/removed structure
  makes the pad inactive and pauses countdown without deleting committed parts/fuel or resetting the
  stage; countdown resumes from the persisted remainder only after current structure revalidation.

### Countdown, launch and victory

1. At countdown start, prepare `countdown_ticks_remaining = 200` and `next_announcement_t = 10` in
   one F08 batch. The thin adapter applies/saves any approved native postimages and returns actual
   readback (the native set may be empty); the single `factory_batch_commit_locked` verifies it,
   durably appends `committed` itself, then applies the prepared Rust delta, synchronizes mirrors,
   closes generation once when required and returns actual results. Only the original live helper
   return lets the caller emit bounded stock chat **T-10**; it performs no second append, delta
   application, mirror sync or generation close. Each subsequent 20-tick boundary uses the same path
   and decrements the remainder/announcement together: 180/T-9, 160/T-8, …, 20/T-1, and finally
   0/T-0. The simulation has exactly eleven announcement transitions including countdown start; the
   normal failure-free live path emits exactly eleven corresponding messages. Append failure publishes
   nothing, restart does not restart simulation transitions, and recovery suppresses automatic
   historical packet replay, so no network exactly-once/no-loss claim is made. Invalid structure pauses
   before the next decrement and resumes at the same persisted pair. Ignition/liftoff use only
   F16-capped stock particle/sound descriptors from the original live helper-returned actual committed
   launch result; no custom entity or node-ascent path exists in v1.
2. At T-0, one Rust launch batch revalidates structure, stage, fuel and native pad inventory and
   prepares the exact native pad postimages (including fuel/assembly consumption and clearing) plus
   the Rust launch delta. The thin adapter CAS-applies/saves those native postimages and returns
   actual readback. The single `factory_batch_commit_locked` verifies it against prepared
   hashes/results and durably appends `committed` itself; only after that success does it apply the
   prepared **Rust** delta in memory, setting `Launched`, recording the launch batch ID and updating
   Rust statistics/milestone state, then syncs mirrors and closes generation once when required.
   Native item consumption/clearing is durable before commit and is never a direct Rust inventory
   mutation. The functional launch/Moon/statistics transition exists only in that prepared Rust delta
   and is applied by the helper after actual-result verification and durable append; the caller never
   invokes F10's sink or mutates progression/statistics. Only the original live helper-returned actual
   result permits normal stock publication. A pre-`prepared` CAS/validation failure changes nothing;
   append failure/uncertainty leaves `prepared` read-only with no in-memory launch or publication; a
   post-commit close failure recovers from the committed record without a blind re-append or duplicate
   launch. Other post-`prepared` failures follow §0.3 roll-forward/quarantine recovery, with no
   rollback branch or partial launch. Recovery applies the same complete launch delta at most once:
   the helper finalizes it only when the committed record is missing; an existing valid committed
   record is recovered directly from current native state plus committed deltas, without helper
   re-close, append or automatic historical packet replay. The pad remains inactive after launch,
   preventing reuse/duplication.
3. F10's Moon completion and any launch-related F17 statistics are keyed by pad position/launch batch
   ID in the same prepared Rust launch delta applied by the helper exactly once; no caller-side sink
   exists. Only the original live helper-returned actual committed launch result requests F17's current
   statistics view and broadcasts a victory formspec to online players via stock packets showing
   **playtime, items produced, EU produced and current player count**. Recovery preserves the committed
   Launched/Moon/statistics state but does not automatically rebroadcast the historical victory
   formspec. There is no “new game” button, remote Moon, dimension change or custom entity.
4. Chat, particles, sounds and formspecs are bounded derived publication, not simulation authority.
   Append failure or uncertainty publishes nothing. Recovery from either branch suppresses automatic
   replay of historical rocket chat/effects/milestone/victory packets; a publication failure or crash
   can therefore lose a cosmetic packet, but never rolls back committed state or justifies a blind
   re-append/replay. Tests must not claim network exactly-once delivery. Item consumption, launch
   state, statistics and the Moon milestone functional transition remain exactly once across journal
   recovery.

### Persistence and corruption rules

- Rocket stage, accepted quantities, fuel, countdown remainder, `next_announcement_t`, status and
  launch batch ID are Rust-only state in **`<world>/factuanti_sim.dat` plus
  `<world>/factuanti_journal.log`**. Every committed batch contains the complete touched Rust delta
  and durable C (`next_intent_id`); every nonempty rocket intent batch prepares
  `next_intent_id = C_prepared` and its committed record repeats that exact value. In-flight intents,
  session allocation high-water A, the in-memory C cache and adapter replay caches have no independent
  persistent home; durable C is `next_intent_id`. After restart old intents are discarded; recovery
  restores exact IDs/results/C before allocation resumes, using the single helper only when the
  committed record is missing and direct current-native/committed-delta recovery otherwise, with no
  helper re-close or append in the latter. Recovered C seeds the fresh session A, and only a fresh
  post-restart intent may reuse an ID that never reached `prepared`. Native pad assembly inventory/
  metadata remains engine map storage with canonical field-scoped pre/postimages. Pad position plus
  launch batch ID keys the functional Moon/statistics delta for idempotent snapshot+journal recovery;
  no caller-side sink or automatic historical rocket-packet replay exists. There is no rocket-specific
  file or second save format.
- During ordinary recovery, native pad inventory wins physical item counts and the latest valid
  committed Rust record wins Rust-only stage/countdown state; derived views/mirrors are rebuilt. If
  valid committed deltas cannot reconcile the two without guessing, quarantine read-only. Never
  manufacture missing parts, delete newer native items, reset committed assembly to stage 0 or clamp
  counts.
- Recovery follows §0.3 literally: primary then a backup only when its native baseline matches and no
  newer valid committed delta exists; otherwise quarantine the world read-only and keep the pad
  inactive for recovery. For a prepared batch with **no valid committed record**, all-pre writes and
  saves all postimages, all-post leaves the already-durable native postimages unchanged, and mixed
  rolls forward only preimage-matching stores; in each case `factory_batch_commit_locked` verifies
  actual readback, appends the missing committed record itself, then applies the prepared Rust delta,
  synchronizes mirrors and closes generation once when required. Any neither/unreadable store
  quarantines. If a valid committed record already exists, including after a post-commit close failure,
  recovery uses current native pad state plus the latest committed Rust deltas and rebuilds derived
  views/mirrors/session generation **without calling the helper, appending or comparing against
  historical pad postimages**. The recovery caller never appends separately or blindly re-appends.
  Both branches restore the functional delta at most once and suppress automatic historical chat/
  effect/milestone/victory packet replay; no network exactly-once/no-loss claim is made. There is no
  aborted branch after `prepared`, at most one unresolved prepared record exists, and a valid committed
  record never rolls newer native state back to an old rocket postimage.

### Ordered implementation steps

1. Reuse F18's Rust multiblock validator for the explicit 5x5x1 pad pattern and add the Rust
   launch-pad controller/content with fixed F10 `unlock_tier = 4`. Validate structure on every map
   event and chunk load; invalid structure inactivates without deleting assembly state.
2. Implement `sim/rocket.rs` with the exact stage table, partial-quantity accounting and no-mutation
   rejection rules. Add the Rust pad formspec view before enabling any submission path.
3. Route every part/fuel submission through F12's shared canonical intent/batch/actual-result path:
   `factory_batch_prepare_locked` with `next_intent_id = C_prepared`; thin-adapter native
   CAS/apply/grouped-save/readback; then the single `factory_batch_commit_locked`. That helper verifies
   actual readback and transfer results against prepared hashes/results, appends `committed` itself,
   applies the prepared Rust rocket delta and F12 high-water update, performs internal transfer-result
   and full-native mirror synchronization, closes generation once when required, and returns actual
   results for publication. The caller does no second append, Rust-delta/high-water application,
   mirror sync or generation close. Apply F12's separate session A/durable C high-waters, exact status
   precedence and issued-ID retirement unchanged. Include
   native pad postimages and the complete Rust rocket delta in the same F08 prepared record; never
   add a direct inventory mutation, rocket-specific allocator, queue or transaction.
4. Implement the 200-tick countdown, eleven simulation announcement transitions and original-live-
   publication T-10..T-0 chat plus F16-bounded ignition/liftoff effects using stock packets only.
   Persist the remainder/announcement marker so restart does not restart or duplicate simulation
   transitions; recovery suppresses automatic historical packet replay and makes no network exactly-
   once/no-loss claim.
5. Implement the atomic T-0 launch with the exact sequence in "Countdown, launch and victory" step 2:
   Rust prepares native pad postimages plus the Rust launch delta; the thin adapter CAS-applies/saves
   and reads back native state; the single `factory_batch_commit_locked` verifies actual readback,
   durably appends `committed` itself, then applies the in-memory Rust launch delta (including Rust
   pad deactivation and the keyed F10 Moon/F17 statistics changes), synchronizes mirrors, closes
   generation once when required and returns actual results. The caller performs no second append,
   delta application, sink invocation, mirror sync or generation close; only the original live
   helper-returned result publishes the F17-backed victory formspec. Recovery restores the functional
   delta exactly once without automatic historical victory/packet replay. Append failure publishes
   nothing, and post-commit close failure recovers from the committed record without re-appending.
   Delete any placeholder launch/node/dimension path rather than leaving an alternative ending.
6. Add primary/backup/quarantine recovery and the full crash matrix for every assembly stage, fuel
   submission, countdown and launch. Test native/Rust mismatch handling and prove no stage-0 reset,
   item duplication, duplicate functional Moon/stats transition or automatic historical packet replay;
   do not claim network exactly-once/no-loss delivery. Migrate only saved IDs/layouts that actually
   change and update all call sites/tests when removing obsolete paths.

### Tests

- **Rust assembly tests:** every exact quantity and transition; partial submissions; wrong item,
  duplicate, out-of-order, excess and early fuel submissions with byte-identical prior state and no
  intent creation; status 0 full credit versus status 2 partial actual-`moved` credit with leftover at
  source; metadata status 3; complete assembly is required before countdown.
- **Rust countdown/launch tests:** exact `(200,T-10),(180,T-9),…,(20,T-1),(0,T-0)` simulation
  mapping and exactly eleven messages on the normal failure-free live path, with no duplicate/omitted
  transition or message. Restart at every stage/countdown/announcement value without restarting or
  duplicating simulation transitions or automatically replaying historical packets; test invalid-
  structure pause/resume at the same pair, T-0 CAS failure, exact-once functional launch/Moon/stats
  transitions and no post-launch reuse. Verify ignition/liftoff effects and victory publication occur
  only from the original live helper-returned actual committed launch and victory fields come from
  F17's real view, including current engine player count and derived playtime. Commit-append failure/
  uncertainty produces no countdown/launch/chat/victory publication or in-memory transition.
  Post-commit close failure uses direct committed-record recovery without helper re-close/append,
  duplicate functional launch/Moon/stats transitions or automatic historical chat/effect/victory
  replay; packet loss remains possible and no network exactly-once/no-loss claim is made.
- **Transfer/journal tests:** replayed/stale intents cannot submit parts twice. With new-save A=C=0,
  prove status 4 for ID>=A (including a never-issued ID), status 6 for ID<C or a duplicate batch ID,
  eligibility for [C,A), retirement of issued expected refusals, and retirement that excludes ONLY
  never-issued IDs. Prove fresh-only post-restart reuse of an ID that never reached `prepared`, and
  that a later committed ID retires an older issued in-flight submission. Crash after baseline,
  prepare, each map/player database save, before commit append, during/uncertain commit append, after
  durable append before/during in-memory close, after post-commit close failure, checkpoint/truncation
  and during recovery at every rocket stage. Verify identical prepared/committed
  `next_intent_id = C_prepared`, no in-flight intent or session-A resurrection, and exact
  IDs/results/C restoration before recovered C seeds fresh A and allocation resumes. Exercise both
  helper finalization for prepared/no-committed recovery and direct valid-committed recovery with no
  helper re-close, append or historical-postimage comparison; prove no premature publication, blind
  second append or duplicated parts/fuel/launch events.
- **Corruption tests:** primary failure with matching baseline/no newer delta restores the backup;
  newer committed delta or mismatched/neither/unreadable native store quarantines read-only with pad
  inactive. Explicitly assert that committed assembly never falls back to stage 0, empty progression,
  fresh state or clamped counts and that valid committed never rolls newer native state back.
- **Real C++ adapter tests:** actual pad structure/inventory/metadata CAS and readback against
  prepared hashes/results, grouped map/player saves, exactly one helper-owned commit append and
  mirror/generation close with no caller-side append, delta application or second close, stock
  chat/formspec/particle/sound/map packets and no custom entity/protocol path. Inject failure during
  native apply, during/uncertain commit append, after durable append during close, and during both
  recovery branches; verify no premature publication, partial launch, blind re-append, helper re-close
  for an existing committed record or duplicate registration.
- **Stock-client acceptance:** complete the documented survival path without admin items, assemble in
  the exact order, observe missing-input/fuel formspec values and T-10..T-0 feedback, restart during
  assembly/countdown, break/repair the pad, launch once and view real victory statistics with an
  unmodified client and idle Lua. Hostile submissions cannot skip stages, set countdown/launch state
  or duplicate items.

### Edge cases, security, persistence and bandwidth

- Clients cannot submit authoritative stage, quantity, fuel, structure revision, countdown, launch,
  milestone or stats values. C++ retains engine distance/privilege/protection checks; Rust revalidates
  F10 unlock, current structure, F12 intent and native inventory before every apply. Denials mutate
  nothing and use normal prediction repair/stock refusal.
- Native pad inventory and Rust rocket state have distinct §0.2 homes and must be reconciled only via
  valid committed deltas; ambiguity quarantines. No corruption path starts fresh, resets stage 0 or
  duplicates committed parts/fuel.
- Normal live chat is limited to the eleven countdown messages and recovery sends no automatic
  historical replay. Effects remain within F16's 8/32/32/radius-32 defaults, and formspecs are
  generated from current Rust views for original live publication or on demand. No network exactly-
  once/no-loss claim, per-tick rocket packet, remote dimension traffic, custom entity or unbounded
  victory/statistics dump is introduced; §0.3 batch/journal budgets still apply.

### Dependencies

F08 single persistence/journal, F10 unlocks/Moon sink, F11 part/fuel production, F12 canonical
transfers, F16 bounded presentation, completed wave-3 F17 statistics, F18 multiblock framework and
F21 fuel-production interface are mandatory; F04/F09 provide transaction and real-client acceptance.
F17 is complete before F19, while F10 remains independent of F17. Oil/refinery implementation details
remain linked to 11c rather than duplicated here.

### Done criteria

- [ ] The exact 4/2/2/1/1 part order and 10 barrel fuel requirement is enforced with partial-quantity
      accounting and no-mutation rejection of wrong/duplicate/out-of-order/excess submissions; every
      submission uses F12 TransferIntent=11, session A versus durable C (ID>=A invalid 4, ID<C or a
      duplicate batch ID status 6, [C,A) eligible), retirement of issued expected refusals excluding
      ONLY never-issued IDs, fresh-only post-restart reuse of never-prepared IDs, and identical
      prepared/committed `next_intent_id = C_prepared`, plus actual helper-returned results.
- [ ] Only complete ordered assembly starts the persisted 200-tick countdown and eleven simulation
      announcement transitions; normal failure-free live chat T-10..T-0 plus F16-bounded particles/
      sound is the sole v1 feedback path, with no Moon region, custom entity, node ascent, dimension
      packet, new-game button, automatic historical recovery replay or network exactly-once/no-loss
      claim.
- [ ] T-0 launch is atomic and its functional transition occurs exactly once in the helper-applied
      committed Rust delta; native fuel/assembly consumption/clearing is durable before commit, keyed
      F10 Moon/F17 statistics changes restore exactly once across both recovery branches, and only the
      original live helper result shows a Rust victory formspec with real F17 playtime/items/EU/
      player-count statistics. Recovery does not automatically rebroadcast historical victory packets.
- [ ] Rocket state uses only F08 snapshot+journal plus native pad storage; all crash/corruption tests
      prove backup/quarantine behavior, no stage-0 reset, no fresh/empty/clamped fallback, no valid-
      committed rollback of newer native state, no duplicate functional transition and no automatic
      historical packet replay.
- [ ] Real C++ adapter and full unmodified-stock-client survival/ending tests pass with Lua idle and
      protocol unchanged; obsolete paths are deleted with call-site/test updates and migration only
      for saved ID/layout changes.

---

## 11. Delivery waves and dependency checks

Waves order implementation; they do not defer tests, migration, persistence or real-client acceptance.
F09 expands continuously, and every stateful feature includes its own save/restore and journal crash
work in its done criteria.

| Wave | Required order for this guide | Objective exit evidence |
|---|---|---|
| 0 — foundation | F01–F05/F07 with F08 design and initial F09 scenarios | Real placement/digging, sparse IDs, stack/container conservation, generation safety and initial batch-latency measurements. |
| 1 — survival/persistence | F06, F08, F09 and **F10**, then **F11 item recipes + `FluidRequirement`** | A new player reaches steam EU without admin items; F10 owns `/factuanti_tech` through F02 with **no F17 dependency**; locked content is refused; restart/journal tests pass. |
| 2 — exploration/world systems | **F15**, then F20–F23/F25 in dependency order | Real deterministic emerge/strata; F21 owns the type-safe fluid API; F23/F25 use F02 directly and do not depend on F17; F24 waits for F12. |
| 3 — factory depth/operability | **F12–F14, F16, F17 and F24**, then remaining F11 fluid-consuming chains | F24 follows F12's shared transfer module; F14 follows F21/F25; fluid recipes follow F21; F17 owns only stats/give/teleport and is complete before F19; real transfer/presentation/command acceptance passes. |
| 4 — nuclear/space endgame | **F18 then F19**, after survival, persistence, production and oil paths are playable | Multiblocks/reactor work; ordered rocket assembly/countdown/launch persists; F10 nuclear/Moon milestones fire only from functional events; victory uses real F17 stats. |
| 5 — hardening/scale | Release panic containment, production journal/compaction, reproducible scale benchmarks and 72-hour soak | Executed evidence only. Do not claim 50K/20K, latency, recovery or soak targets from micro-benchmarks or the current 193/193 direct Rust tests. |

Dependency rules that must remain true after every edit:

- F10 → F02/F06/F08, not F17. F11 → F03/F04/F06/F10; fluid execution additionally waits for F21.
- F12 → F01/F02/F04/F08; its new nodes consume F10's already-landed fixed tier-1 unlock interface
  without a reverse dependency. F24 → F12 and reuses `sim/transfer.rs`, with no second executor/queue.
- F13 → F01/F02/F10/F11/F12. F14 → F02/F08/F10/F21/F25 and is their wave-3 consumer, not their
  prerequisite. F15 → F03/F07. F16 → F01/F07/F12 idempotence.
- F17 is **wave 3**, depends on F02/F03/F08 plus F09 acceptance and owns no other feature's command.
- F18 → F01/F04/F08/F10/F11/F12/F15 and has no F17 prerequisite. F19 → F08/F10/F11/F12/F16/F17/
  F18/F21, with F17 completed in wave 3 before F19 begins.

## 12. Out-of-scope world-system links and command ownership

The only detailed guide for F20–F25 is
[`factuanti-11c-implementation-world-systems.md`](factuanti-11c-implementation-world-systems.md).
This guide does not design the oil biome, terrain engineering, scanner algorithm, abstract logistic
network or weather implementation. References above are solely to consume their approved interfaces:
F11/F12/F14/F18/F19 consume fluid/fuel/weather/logistics contracts without duplicating them.

The command ownership/privilege table is normative and must not be routed through an F17 dispatcher:

| Command | Owner | Required access | Required behavior |
|---|---|---|---|
| `/factuanti_tech` | F10 | Every player | Read-only world/team milestone and unlock formspec. |
| `/factuanti_scan` | F23 | Every player possessing `factuanti:geological_scanner` in the **main inventory** | Bounded read-only scan sharing the item cooldown; wielding is required only for item use, not merely for command possession. |
| `/factuanti_stats` | F17 | `factuanti_admin` | Bounded production/network statistics; no mutation. |
| `/factuanti_logistics` | F24 | `factuanti_admin` | Read-only logistic diagnostics; never accepts arbitrary transfers. |
| `/factuanti_weather auto` | F25 | `factuanti_admin` | Cancel the override and resume deterministic global weather. |
| `/factuanti_weather <state> [duration_s]` | F25 | `factuanti_admin` | Set Clear/Overcast/Rain/Storm; default 300 s, allowed 1–3600 s, with mandatory persisted expiry. |
| `/factuanti_give` | F17 | `factuanti_admin` | Administrative item grant with explicit actual full-inventory leftover handling. |
| `/factuanti_teleport` | F17 | `factuanti_admin` | Administrative teleport through existing player-position synchronization. |

F02 supplies only generic engine command/auth/packet adaptation. F23 and F25 use it directly in wave
2; F24 follows F12 in wave 3; none requires F17 or a shared dispatcher. F25 alone owns global weather
state/override expiry, the new fixed `WeatherState` values `Clear=0`, `Overcast=1`, `Rain=2`,
`Storm=3`, and the stateless `hash(world_seed, epoch)` draws where
`epoch = game_time / WEATHER_EPOCH_S`; existing power/fluid enum values remain unchanged and wind is
logical `PowerNodeType::Wind = 5`. F14 only reads the current Rust weather/production view and
persists no `PowerNode.weather_factor` or other derived per-node weather state; a consumed C++
formspec adapter uses 11c's **planned** caught read-only `factory_get_weather` for the same sample.
F24 reuses F12's `sim/transfer.rs` validator, F03 unified identities/stack limits, canonical intent
IDs/slots/statuses and the exact §0.4/F12 precedence and A/C contract: new-save A=C=0, ID>=A invalid
4, ID<C or duplicate batch ID status 6, and [C,A) eligibility. It uses
`C_prepared = max(C_previous, checked(h + 1))`, retirement of issued expected refusals excluding ONLY
never-issued IDs, fresh-only post-restart reuse of never-prepared IDs, and identical
prepared/committed `next_intent_id = C_prepared` in every nonempty intent batch. It uses the same
generation-checked batch journal and original-live helper-returned or exact recorded committed
recovery results without accepting client-directed arbitrary transfers or reconsuming recovery work. It has no second ID allocator, replay
authority/queue or executor. F24 remains the separate world-shared nodemeta-chest network; it does
not replace, absorb or re-home F12's Rust-owned physical sorter/merger/splitter in-transit buffers,
whose configuration stays native.

F07 owns the shared deterministic deposit-initialization operation used by F16 normal inspection and
F07 extraction; F21 pump extraction consumes the same locked F08 contract linked in §0.2. Absent
ore/oil metadata remains `Uninitialized` with no authoritative amount for F23 scanners and mirror
rebuilds, which never initialize it. Inspection has zero decrement; extraction initializes and
decrements atomically, with concurrent native-hash revalidation permitting exactly one initialization.

## 13. Implementation maintenance and verification register

1. **Authority and freshness:** the approved `factuanti-roadmap.md` supersedes older
   C++-authoritative instructions. Re-read `factuanti-roadmap.md` (§6 contracts, §7 waves, §8
   acceptance) and the relevant guide section immediately before implementing or
   finishing a feature, then re-grep the actual Rust/C++ source. Current evidence is a snapshot, not
   a reason to preserve legacy game logic.
2. **Honest WIP status:** this audit ran the direct Rust suite (**193/193 passed**) and the current
   C++ `[factuanti]` suite (**36 cases**, 3 unexecuted, last recorded run 30/368). The F01
   node-classification registry now has a C++ consumer (the `Server::onMapEditEvent` reginfo
   dispatch), though the map-event path still lacks a direct unit test. Other dirty Rust/C++ files and the
   untracked gangue PNG are present-to-verify WIP, never completed integration. Do not mark
   journal recovery, every real adapter path, stock-client, scale, latency or 72-hour acceptance
   as verified without executed evidence.
3. **Replacement means deletion:** when Rust replaces a path, remove the obsolete C++ hook,
   classification table, mirror, FFI, POD and static assertion and update every call site/test in the
   same change. Do not leave dead paths for internal compatibility. Add a world migration only when
   saved IDs or save layouts change; hook/FFI removal alone does not require one.
4. **Internal ABI:** use vector-based Rust game data and only transitional bounded adapter payloads
   with real consumers. Treat expected POD sizes/offsets as compiler-confirmed expectations, never
   facts to hand-edit into assertions. Delete each temporary layout with its consumer and update the
   FFI reference to what actually exists.
5. **Cross-reference audit:** after every feature edit check command ownership and privileges; wave
   numbers; F17 wave 3/F19 dependency and absence of an F10/F17 cycle; F24 after F12; TransferIntent
   type 11 versus MinerExtractRequest type 10; all intent fields including both slots; statuses 0–6;
   exact precedence ID>=A status 4, ID<C/duplicate batch status 6, stale generation 5, other issued
   structural invalid 4, source changed 1, metadata skip 3, destination limited 2, applied 0;
   ascending-ID generation-checked batches with no side queue; and one adapter transaction per drained
   batch. For transfers verify new-save A=C=0, ID>=A invalid 4, ID<C or duplicate batch ID status 6,
   [C,A) eligibility, `C_prepared = max(C_previous, checked(h + 1))`, retirement of issued expected
   refusals excluding ONLY never-issued IDs, and fresh-only post-restart reuse of IDs that never
   reached `prepared`. Every nonempty intent batch prepares and commits the identical
   `next_intent_id = C_prepared`; every other committed batch carries durable C. Also check native
   storage homes/native-wins ordinary recovery and the complete §0.3 journal/recovery limits.
6. **Acceptance evidence:** every feature requires its listed Rust tests, real C++ adapter integration
   tests and stock-client scenario whenever placement, crafting, mapgen, inventories or presentation
   changes. Include crash points after baseline, prepare, each database save, before commit append,
   during/uncertain commit append, after durable append before/during in-memory close, after
   post-commit close failure, checkpoint/truncation and during recovery. Report scale and soak results
   separately and honestly.
7. **Concrete defaults are not measured facts:** water amounts, inserter/underground timing and draw,
   module list/tier/clipboard bound, battery configuration bounds, reactor cycle/EU, rocket countdown,
   mapgen bands/fixture and presentation caps are explicit v1 balance/test defaults in this guide.
   F18's `D + B - G` acceptance/curtailment accounting is specifically an **unmeasured v1 balance
   default**, not evidence of playtesting or measured balance. Changing any default requires an
   explicit content/roadmap decision; an implementing LLM must not silently choose an alternative.
8. **Single commit/close audit:** every normal commit and every prepared-with-no-valid-committed
   recovery uses `factory_batch_commit_locked` as the only commit/close helper. After any required
   native roll-forward, it verifies actual readback against prepared hashes/results, durably appends
   `committed` itself, then and only then applies the prepared Rust delta in memory, synchronizes
   derived mirrors, closes generation once if needed and returns actual results for stock publication.
   The caller never separately appends, applies the delta, synchronizes mirrors or closes generation.
   Append failure/uncertainty permits no in-memory mutation or publication and leaves prepared state
   read-only. An existing valid committed record, including after post-commit close failure, follows
   §0.3's direct recovery from current native state plus latest committed deltas without helper
   re-close, append or historical-postimage comparison; publication waits for recovery. Roadmap §8
   per-intent isolation is only pre-`prepared` temporary-poststate savepointing; there is no aborted
   branch after `prepared`.
9. **Current contract audit:** absent ore/oil metadata stays `Uninitialized`; scanners and mirror
   rebuilds perform no initialization and expose no authoritative amount. First approved F16
   inspection or F07/F21 extraction initializes deterministically inside the locked F08 batch;
   inspection decrements zero, extraction initializes and decrements atomically, and concurrent first
   users hash-revalidate so exactly one succeeds. F12/F08 retain and persist physical
   sorter/merger/splitter in-transit buffers as Rust-owned state with native configuration; F24's
   nodemeta-chest network remains separate. Weather uses only global F25 state with fixed
   Clear=0/Overcast=1/Rain=2/Storm=3, existing power/fluid discriminants unchanged and logical wind
   `PowerNodeType::Wind = 5`; no per-node `weather_factor` is persisted.

**End of the F10–F19 implementation guide.**
