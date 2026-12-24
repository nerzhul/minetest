# Factuanti — Approved Rust-first Roadmap (F01–F25)

**Status:** IN PROGRESS
**Scope authority:** approved features and architecture; no listed feature is claimed complete.
As of the 2026-12-24 audit the F01/F03/F05/F06 cores, the F04 step-1a TickGuard, the F10 rule
engine + tech-tree view, the F02 command transport and the F07 deposit rules have landed, and the
F08 persistence *foundation* (codecs/framing/sections/atomic replacement) is staged in the working
tree — all still uncommitted WIP, and no feature has completed its full real-adapter +
stock-client acceptance. Dirty working-tree additions are present-to-verify: complete their tests,
then retain them as transitional adapters or supersede them through the Rust-first design.
**Execution order:** the launchable, dependency-ranked work packages are in
`factuanti-12-prioritized-backlog.md`; this roadmap remains the scope/dependency authority.
**External constraint:** stock Luanti client, unchanged network protocol and packet layouts, no
game Lua mods.

## 1. Purpose and implementation guides

This roadmap consolidates the approved P0/P1/P2 gaps and world-system features into one
dependency-ordered plan. The detailed guides give current evidence, files and symbols, data
changes, numbered steps, tests and done criteria for every feature:

- [Foundation, persistence and stock-client verification](factuanti-11a-implementation-foundation.md): F01–F09.
- [Progression, content, factory depth and endgame](factuanti-11b-implementation-content.md): F10–F19.
- [Oil, terrain, scanner, logistics and weather](factuanti-11c-implementation-world-systems.md): F20–F25.

Current-state evidence is a snapshot, not a reason to preserve the existing implementation.
Re-grep before implementing. Dirty working-tree additions are present-to-verify: complete their
tests, then retain them as transitional adapters or supersede them through the Rust-first design.
Never run two implementations or authorities beside each other.

Existing phase documents retain status and acceptance criteria. Update them with the corresponding
implementation so that two checklists never disagree.

## 2. Non-negotiable external compatibility

1. An unmodified Luanti client must connect, render, interact and synchronize without a protocol
   fork, new opcode, changed packet layout or client mod.
2. Use existing nodes, formspecs, chat, HUD, sounds, particles, sky/cloud and map-update packets.
3. Lua remains idle. Interaction uses native engine adapters and Rust, not game Lua.
4. Existing worlds need a tested migration when saved IDs or save layouts change. Removing an
   internal FFI or C++ hook requires call-site/test updates, but does not itself require a world
   migration.
5. Every replacement must prove the real stock-client path. Direct Rust tests alone are not
   acceptance evidence for placement, crafting, mapgen, inventories or presentation.

## 3. Approved outcomes

The completed pack must provide:

1. A real survival path from manual mining and crafting to steam power without admin items.
2. Conservative item and resource handling: no duplication, truncation or silent loss.
3. Persistent machines, belts, networks, progression and all newly added state.
4. Server-enforced, world-shared progression and complete documented production chains.
5. Inserters, underground logistics, modules, copy/paste, valves and power configuration.
6. Richer exploration, real mapgen tests, limestone strata and a geological scanner.
7. A native oil-field biome with finite oil lakes, source-aware pumping and refining.
8. Productive uses for gangue in concrete, gravel, foundations and terrain engineering.
9. An abstract, server-authoritative logistic item network without robots or custom entities.
10. Deterministic global weather affecting wind and solar production through existing packets.
11. Functional multiblocks, nuclear power, rocket assembly, launch and victory.
12. Presentation, statistics, HUD alerts and privileged administration suitable for a playable game.

## 4. Rust-first architecture and runtime authority

The user explicitly allows Factuanti logic to be ported to Rust and obsolete Factuanti C++ paths
to be disconnected. The stock Luanti engine remains; replacing the engine or its wire protocol is
not required.

| Layer | Owns | Must not do |
|---|---|---|
| Stock C++ engine | Map/block storage, native inventories and metadata storage, authentication, distance/privilege/protection checks, mapgen execution, client packets and engine save files | Contain **any** Factuanti game rule or a second authoritative simulation |
| Rust `factory_core` | Item/node/recipe registries, simulation, deposits and purity, machines, belts, power, fluids, logistics, progression, scanner queries, terrain rules, weather, multiblocks, reactor, rocket, statistics and Factuanti save format | Bypass engine security or claim a native mutation succeeded without the adapter's actual result |
| Thin C++ Factuanti adapter | Register Rust content, forward typed player/map events, provide atomic native snapshots and compare-and-swap operations, apply approved changes, and emit stock packets from Rust view models | Make independent gameplay decisions or retain a parallel authoritative simulation |

When a Rust replacement lands, remove the superseded Factuanti C++ hook, classification table,
mirror and FFI, and update all call sites and tests in the same change. Add a world migration only
when saved IDs or save layouts change. Do not leave dead paths alive for internal “compatibility”.

### Player-edit veto

For every client-originated edit to a Factuanti `nodemeta` inventory,
`Server::handleCommand_InventoryAction` must call a typed Rust allow/deny query beside
`check_inv_access` and **before** `a->apply(...)`. The engine checks distance, privileges and
protection; Rust checks item/list/unlock/metadata rules. Denial applies nothing, increments no
counter and triggers the normal client prediction repair. If a newly discovered edit path cannot
be intercepted, reject it for Factuanti lists rather than allowing an unvetted mutation.

“Native-wins” applies only to edits that passed this veto and to native storage during ordinary
recovery. It does not mean that an illegal client edit is applied and later reverted.

### Transactions, batches and generations

- Rust owns Factuanti game state and rules. The engine owns security and native storage. Rust
  prepares commands; the adapter atomically revalidates expected native revisions, inputs, fluids
  and complete output capacity using compare-and-swap, then returns the actual result. Rust commits
  only that result.
- Use Rust synchronization for Rust-only state. Whenever a transaction crosses the adapter,
  acquire `EnvAutoLock` before the Rust simulation lock and keep one transaction scope across the
  native batch, actual result reporting and mirror synchronization. Separate lock/unlock calls are
  not a transaction.
- Use one adapter transaction per drained batch, not one global-lock transaction per machine.
  The initial bound is 256 operations or 8 MiB of journal data, whichever comes first; split a
  larger batch before preparation. Every entry in an already-drained batch remains a hint and is
  revalidated individually in a dry-run under the same locks. Expected `NoInput`/`OutputFull`/
  `NoFluid` outcomes are part of that computed poststate. A mismatch before `prepared` rejects the
  whole batch with no mutation. A mismatch after `prepared`, an adapter failure or uncertain
  durability stops mutation, leaves the record `prepared` and enters read-only mode; section 5.3
  then rolls forward exact preimage/postimage stores or quarantines. Never improvise a rollback.
- At commit, `NoInput` resets progress to 0. `OutputFull`/`NoFluid` hold progress exactly at
  `recipe.time_ticks` (ready to commit) without consuming inputs or fluids. Never clamp restored
  counts, truncate output or partially apply a cycle.
- Rust owns generation numbers. The adapter reports the enumerated visible mutations: adapter-
  applied changes, packet-handler edits and `MapEditEvent`-dispatched edits, including
  `TOSERVER_INVENTORY_ACTION`. Worker results and their deltas publish only for the current
  generation; stale results and deltas are discarded together. Undrained older entries are purged.
- Engine-internal mapgen, liquid-transform, falling-node and LBM mutations may bypass those hooks.
  Do not claim they are reported. CAS revalidation against current native state and block-load
  reconciliation are their safety net. Test a liquid/map mutation between hint and commit.

## 5. Storage homes and crash recovery

### 5.1 Single storage home per data class

| Data class | Storage-of-record | Rust role and ordinary recovery |
|---|---|---|
| Map nodes, terrain and engine liquids | Engine map save | Rust supplies definitions/view models; engine-internal changes are handled by CAS and block-load reconciliation. |
| Player inventories | Engine player save | Pre-apply Rust veto for Factuanti interactions; accepted edits are native-wins inputs. |
| Machine/chest native inventories | Engine map/metadata save | Rust owns transfer/production rules and derived mirrors, not a second inventory authority. Native values win ordinary recovery. |
| Finite ore/oil remaining counters in node metadata | Engine map/metadata save | Rust owns extraction/purity rules and derived caches only. Native metadata wins ordinary recovery; no second authoritative counter is persisted in the Rust snapshot/journal. Bounded transient journal images are recovery data only. |
| Chest configuration in nodemeta | Engine map/metadata save | Rust rebuilds its mirror from native config. |
| Machine progress, belts and physical sorter/merger/splitter buffers in transit, power/fluid simulation, progression, statistics, weather override, reactor/rocket state and `next_intent_id` | Rust `<world>/factuanti_sim.dat` snapshot plus `<world>/factuanti_journal.log` | Rust restores these from the latest valid committed snapshot plus committed journal deltas. Physical logistics configuration remains native nodemeta; only its in-transit items live here. |
| Derived connectivity, network IDs, mirror caches and adapter high-water marks | No independent home | Rebuild after load; never treat them as authoritative. |

Thus native-wins applies to **all** native-stored inventories and finite counters during ordinary
recovery, not only player edits. Rust-only work since the last committed snapshot/journal record
may be lost, but an ambiguous native/Rust mismatch is never guessed: it follows the journal
recovery below or enters read-only quarantine.

### 5.2 Write-ahead batch journal

Every production, extraction or transfer batch that changes native Factuanti state together with
authoritative Rust state uses a journal in the Factuanti persistent save. Accepted player-only
inventory edits use the pre-apply veto and native-wins rule; if they intersect an in-flight batch,
the same locks serialize them and the batch revalidates.

A **native store** is the smallest independently saveable/reloadable engine unit touched by the
batch. Its canonical form is field-scoped and versioned; hashes cover logical fields, never
compressed file bytes:

- **Map block:** block position as the record key; every node content ID, `param1` and `param2`;
  all gameplay-relevant node metadata key-values; inventory list names, slot indices, item IDs,
  counts and item metadata. Exclude lighting banks, timestamps, compression and unrelated entities.
- **Player:** player ID as the record key; only the touched inventory lists, slots, item IDs,
  counts and item metadata. Exclude position, breath, timestamps and other volatile fields.
  Apply and recovery write only these canonical fields, never a whole stale player file.

Each journal entry stores the canonical preimage/postimage and SHA-256 hashes, a monotonically
increasing `batch_id`, the generation, a complete Rust poststate delta sufficient to reconstruct
every touched Rust class from the previous committed snapshot, and `next_intent_id`. A prepared
record is hard-capped at 8 MiB; larger work is split before preparation. The 256-operation value
below is a correctness-test cap, not a production throughput target. Journal images are temporary
recovery data, not a second authoritative inventory or deposit counter.

Operations are collected as hints **outside** `EnvAutoLock` and the Rust simulation lock; the 50 ms
group window never holds those locks. The locks are acquired only for baseline verification,
dry-run/prepare, apply/save and commit, and every hint is revalidated there. A prepared record and
its commit marker together occupy at most 8 MiB, including headers.

1. **Establish a durable baseline:** under `EnvAutoLock` then the Rust simulation lock, compare
   each touched store's live canonical hash with the adapter's recorded last-durable hash. Skip
   the flush only when they are equal; otherwise durably save that store, including accepted
   unsaved edits, and reload or otherwise verify its durable canonical contents. Capture the
   resulting preimage hashes before any batch mutation. A crash before `prepared` needs no batch
   recovery; ordinary engine save semantics apply.
2. **Dry-run and prepare:** against that same locked snapshot, Rust revalidates every operation,
   computes the complete actual poststate (including expected refused/held outcomes) and
   atomically persists a `prepared` record containing the baseline images/hashes and Rust delta.
   A validation failure before this durable write leaves the previous committed state untouched.
3. **Apply and save native stores:** the adapter applies exactly the validated field-scoped
   postimages under the same lock scope and durably saves every affected store. Production uses
   one grouped durable transaction **per database** per batch: one for all touched map blocks and,
   when touched, one for player stores. Map and player databases are distinct; cross-database
   atomicity is not assumed and the mixed-preimage/postimage recovery table handles a crash between
   them. An engine save is acknowledged only after its durable write succeeds. Any apply mismatch or
   uncertain durability stops all mutation, leaves the record `prepared` and enters read-only mode;
   do not improvise a partial rollback.
4. **Commit and publish:** after every touched native postimage is durable and read back with the
   expected hash/actual result, `factory_batch_commit_locked` is the single commit/close helper.
   It first atomically persists the `committed` record itself for the same `batch_id`, referencing
   the prepared Rust delta by hash and repeating `next_intent_id`; the caller must not append a
   second record. Only after that durable success does it apply the prepared Rust delta to
   in-memory state, synchronize derived mirrors from verified native readback, close the generation
   once when required, and return actual results for stock-packet publication. The caller performs
   no second mirror/generation close and releases the locks only after publication. If the durable
   append fails or is uncertain, do not mutate in-memory state or publish results; leave `prepared`
   and enter read-only recovery. A post-commit close failure also enters read-only mode and recovers
   from the committed record rather than blindly appending again.

At most one unresolved `prepared` record can exist: startup recovery finishes before new mutations,
and the single lock scope excludes later batches while one is unresolved. Correctness tests start
with a 256-operation cap. Production may tune that operation cap upward, but never beyond the 8 MiB
prepared-record cap, and uses a maximum 50 ms group-commit window under continuous load. Milestone,
admin and shutdown close immediately. A snapshot checkpoint occurs at least every 60 seconds and
at the total-journal-byte threshold in section 5.3, synchronously between one commit and the next
prepare. `next_intent_id` is written in every committed batch.

The I/O budget is explicit: at 20 TPS, continuous production targets at most 20 durable batch
commits/s (50 ms grouping), p95 ordinary durable-batch latency below 10 ms and no persistence-
induced tick over 50 ms. Scheduled checkpoint/compaction latency is reported separately with a
p95 target below 50 ms; it is not hidden inside the ordinary-batch percentile, but it counts toward
the no-tick-over-50-ms limit. Fifty thousand machines at 20-tick cycles have a theoretical upper rate of 50,000
native cycles/s if every machine is active; actual operation rate and active fraction must be
measured, not assumed. The initial 256-op/full-rewrite/per-store-fsync implementation is a
correctness bring-up only and is not scale evidence. Before F08 scale acceptance, implement and
measure all three production requirements: skip already-durable baseline flushes, grouped engine
save transactions, and an append-only checksummed prepared/commit journal with periodic atomic
snapshot compaction instead of two full snapshot rewrites per batch. Wave 0/1 measurements set the
final operation/window configuration. These changes must preserve the recovery table exactly; if
the I/O budget or 20 TPS target is missed, the scale exit criterion fails rather than weakening
recovery.

### 5.3 Recovery algorithm

Start read-only and load the durable native stores plus the newest valid Rust snapshot and journal.
Once a `prepared` record exists, recovery either completes that exact batch or quarantines the
world; there is no ambiguous "mark it aborted" branch.

- **No unresolved prepared record:** load the latest valid committed snapshot, apply its committed
  journal deltas and load native stores. Native stores win their data classes and the Rust save
  wins Rust-only classes; rebuild derived state. Current native contents are expected to differ
  from old journal postimages after later valid play. Never roll native state back to a historical
  committed postimage.
- **Prepared, with no valid committed record for the same `batch_id`:** compare each touched
  durable native store's canonical hash with the prepared preimage and postimage hashes:

  | Durable stores | Recovery action |
  |---|---|
  | Every store matches its preimage | No batch write survived. Write every postimage, durably save all touched stores, then commit. |
  | Every store matches its postimage | The native apply is already durable. Persist only the committed journal record. |
  | Mixed preimage/postimage | Roll forward only the preimage-matching stores; leave postimage-matching stores unchanged, durably save, then commit. |
  | Any store matches neither or cannot be read | Quarantine the whole world read-only. Never overwrite, clamp or guess which work was lost. |

  After roll-forward, verify every touched store against its postimage hash. Recovery commits go
  through `factory_batch_commit_locked` in recovery mode: before invoking it, recovery rechecks
  that no valid committed record exists for that `batch_id`; the helper verifies readback and
  appends the missing `committed` record itself with the same Rust poststate and `next_intent_id`.
  The recovery caller never appends separately. Repeating recovery after an uncertain commit is
  idempotent because each store is accepted only as an exact preimage or postimage. An already
  valid committed record follows the next bullet and is never appended or closed again.
- **Valid committed record:** its existence proves all native postimages were durable before the
  commit. Use current native state (native-wins) and the Rust state reconstructed from the latest
  valid snapshot plus committed deltas; do not repair native stores from the old postimage. If the
  newest snapshot/journal is invalid, an older snapshot backup may be used only when its recorded
  native baseline still matches the durable native stores and no newer valid committed journal
  delta exists. Otherwise quarantine: falling back could erase newer Rust-only state.
- **Save corruption:** try the primary snapshot/journal, then a backup whose recorded native
  baseline still matches the durable native stores **and for which no newer valid committed
  journal delta exists**. If neither is valid, or a prepared store matches neither image,
  quarantine and enter read-only recovery. Never start fresh, empty
  progression or clamp counts over a corrupt or newer save. Only a legitimate new world with
  neither primary nor backup starts fresh.

Retention is bounded and testable. The production save consists of `<world>/factuanti_sim.dat`
(current snapshot plus at most one backup, each hard-capped at 32 MiB at the target scale) and
`<world>/factuanti_journal.log` (hard-capped at 16 MiB, including all headers and commit markers).
A prepared record plus its commit marker occupies at most 8 MiB. Checkpoint when **total journal
bytes** reach 8 MiB or at the 60-second close, synchronously after one batch commits and before the
next prepare; the next prepare waits for compaction. Thus a below-threshold journal can grow by at
most one 8 MiB pair to the 16 MiB cap, while a threshold-reaching journal is compacted before any
further append. Only after the new snapshot is durable may the journal be truncated through that
snapshot ID. A prepared record is never discarded before its commit or quarantine. Total Factuanti
persistence is therefore at most 80 MiB excluding native engine saves. Scheduled compaction uses
the separate p95 < 50 ms budget above and counts toward the no-tick-over-50-ms limit. Exceeding a
cap stops mutation read-only rather than truncating state; the 32 MiB snapshot cap must be measured
with 50K machines, 20K belts, 5K power nodes and 2K fluid nodes, and missing that cap fails scale
acceptance. A correctness-test single-file layout must enforce the equivalent bound of two 32 MiB
snapshots plus two 8 MiB records. Transient counter images never become a second storage-of-record.

Test crash points after the baseline flush, after prepare, during each native save, before and after
commit, during checkpoint/truncation and during recovery itself, for machine-to-machine transfers,
player extraction, deposit decrement/output, milestone delivery and restart. Recovery must never
duplicate items; any work not covered by a valid journal is explicitly reported rather than
silently reconstructed.

Rust writes the snapshot and journal directly with bounded little-endian serialization, checksums,
atomic snapshot replacement and durable journal appends. C++ supplies the world path, canonical
native-store snapshots and coordinates durable engine saves; it does not own a second Factuanti
save format.

## 6. Fixed gameplay and safety decisions

| Area | Decision |
|---|---|
| Progression | Unlocks and milestones are shared by the world/team in v1 and enforced server-side in Rust. |
| Recipes | Internal Rust recipes use vectors. Wave 1 also fixes the `FluidRequirement` data format. A 4x4 FFI payload is only transitional while an adapter requires it; F21 owns the type-safe fluid-network API in wave 2. |
| Deposits | One native-metadata storage-of-record counter per deposit, with Rust-owned extraction rules and derived caches only. Manual digging extracts 1 unit, preserves the node until zero and refuses before mutation when the full yield does not fit. |
| Deposit initialization | Absent required ore/oil fields remain explicitly `Uninitialized`; initialized zero is valid exhaustion, while partial/contradictory present fields are corrupt. Read-only scanners and mirror rebuilds never create metadata and report no authoritative amount for absent fields. For **ores**, the first approved F16 normal inspection or drill/manual extraction initializes purity/max/remaining from deterministic content, world seed and position inside the locked F08 batch: inspection does not decrement, extraction initializes and decrements atomically. For **oil**, v1 has no inspection initializer; the first approved F21 pump extraction initializes and decrements in one atomic postimage. Every refusal initializes nothing, and concurrent first users revalidate the native hash so exactly one initialization transition succeeds. |
| Depletion | Full above 66%, medium above 33% through 66%, low above 0% through 33%, stone at zero. One Rust `OreIdentity` maps base and stage nodes. |
| Fluids | Water, crude oil, steam and fuel never mix in one connected component. Fluid requirements are revalidated atomically at commit. |
| Logistics | F24 is one world-shared abstract network of `nodemeta` chests. F12 separately retains the existing physical sorter/merger/splitter buffers as Rust-owned in-transit state and persists them with F08; their configuration stays native. No robots, owner-less detached inventories or circuit-signal network. Removing physical buffers instead would require a tested conservation migration and is not the approved v1 path. |
| Weather | One global state derived in O(1) from `hash(world_seed, epoch)`, where `epoch = game_time / WEATHER_EPOCH_S` and `game_time` is engine-persisted. Independent stateless state/wind draws intentionally replace a previous-state transition matrix. Target `WeatherState` values are new: Clear = 0, Overcast = 1, Rain = 2, Storm = 3. Existing power/fluid enum values remain unchanged; wind adds logical `PowerNodeType` 5. No per-node `weather_factor`. |
| Terrain | Gangue is a construction/terrain resource. Landfill is all-or-nothing with precomputed targets/supply and pre-mutation refusal. Post-prepare failure follows section 5.3 roll-forward/quarantine, never an ad-hoc rollback. |
| Reactor | Invalid structure means immediate shutdown and zero EU. Temperature is status/warning only in v1. |
| Rocket | `rocket_fuel_barrel` items, server-authoritative assembly/countdown, bounded stock feedback and a victory formspec. No remote Moon or custom entity in v1. |
| Release panics | Use `panic = "unwind"` in release and catch at every `extern "C"` boundary. Wrap the rayon worker body in `catch_unwind` plus an RAII guard that always resets `tick_in_progress` and permits. Poisoned locks/invalid handles return explicit errors; deliberate FFI and worker panics are tested. |
| Mapgen | Rust supplies definitions; C++ only registers them with the stock `OreManager`/`BiomeManager`/obj-def APIs. No unimplemented Rust mapgen callback is assumed. Keep `flat` for deterministic tests and require real emerge tests. |
| Scope exclusions | No circuit-signal network, blueprints, custom client entity, train, robot or true separate dimension in this pack. |

## 7. Command ownership and privilege contract

F02 provides only the thin engine command/auth/packet adapter. Each feature owns its Rust command
handler, so there is no F10/F17 ownership cycle:

| Command | Owner | Required access | Behavior |
|---|---|---|---|
| `/factuanti_tech` | F10 | Every player | Read-only world/team milestone and unlock formspec. |
| `/factuanti_scan` | F23 | Every player possessing `factuanti:geological_scanner` in the main inventory | Bounded read-only scan, sharing the item cooldown; wielding is required only for item use. |
| `/factuanti_stats` | F17 | `factuanti_admin` | Bounded production and network statistics; no mutation. |
| `/factuanti_logistics` | F24 | `factuanti_admin` | Read-only logistic diagnostics; never accepts arbitrary transfers. |
| `/factuanti_weather auto` | F25 | `factuanti_admin` | Cancel the override and resume deterministic weather. |
| `/factuanti_weather <state> [duration_s]` | F25 | `factuanti_admin` | Set Clear/Overcast/Rain/Storm; default 300 s, allowed 1–3600 s, mandatory persisted expiry. |
| `/factuanti_give` | F17 | `factuanti_admin` | Administrative item grant with explicit full-inventory leftover handling. |
| `/factuanti_teleport` | F17 | `factuanti_admin` | Administrative teleport through existing player-position synchronization. |

The engine adapter checks `Server::checkPriv()` and emits stock packets; Rust owns parsing,
cooldowns, diagnostics and view models. Administrative commands are not part of survival
progression. `factuanti_admin` is provisioned by the operator in the existing auth backend
(`auth.txt` or equivalent SQLite tables). Do not depend on stock Lua `/grant` for an unregistered
custom privilege while game Lua is idle, and do not add a Lua shim or second auth database.

## 8. Transitional internal ABI and canonical transfer contract

Current numeric FFI assignments are transitional aids, not external compatibility requirements.
If a Rust replacement removes the C++ consumer, remove the obsolete POD, mirror, assertion and
FFI and update `factuanti-09-ffi-reference.md` to describe what actually exists.

| Transitional assignment | Current reserved value |
|---|---|
| `DeltaType::MinerExtractRequest` (F07) | 10 |
| `DeltaType::TransferIntent` (F12/F24) | 11 |
| Next unassigned delta type | 12 |
| `MachineType::Inserter` (F12) | 10 |
| `MachineType::Reactor` (F18) | 11 |
| `FluidNodeType::Valve` (F14) | 6 |
| `FluidNodeType::FuelFiller` (F21) | 7 |
| `PowerNodeType::Wind` (F25) | 5 |

F12 and F24 share one logical transfer model, whether encoded as Rust-native messages or a
temporary FFI POD:

- Intent fields: `intent_id: u64`, six `i16` position coordinates, `item_id: u16`, `count: u16`,
  `from_list`/`to_list: u8`, and `from_slot`/`to_slot: i16`. A slot of `-1` means first fitting
  slot for chest/logistics moves; a nonnegative slot is exact for inserters. Out-of-range slots
  are invalid.
- The result repeats `intent_id` and carries `status` plus actual `moved` count. Logical statuses:
  0 = applied, 1 = source changed, 2 = destination limited/full, 3 = metadata skip, 4 = invalid,
  5 = stale generation, 6 = duplicate/replayed intent. Partial moves leave the leftover at source.
- Rust allocates monotonic `u64` IDs from a session **allocation high-water** under the Rust lock;
  a new save starts with durable `next_intent_id = 0`, so the first ID is 0. The durable
  `next_intent_id` is the **completed/replay high-water**, not the allocation high-water. It is
  written in every committed batch and never decreases. During live play, an ID at or above the
  allocation high-water is invalid (4), an ID below the completed high-water or repeated in the
  batch is duplicate (6), and an issued ID in `[completed, allocation)` remains eligible after
  generation and native revalidation. Checked overflow refuses issuance read-only.
- Drain a bounded local batch (default 256), sort ascending IDs and retire issued IDs, including
  expected refusals but never never-issued IDs. Retiring highest issued ID `h` advances the
  completed high-water to `max(previous, h + 1)`; an older undrained ID below that new watermark
  subsequently receives duplicate (6) and must be regenerated as a fresh hint. Persist the exact
  prepared value in every nonempty intent batch and repeat the current value in every other
  committed batch. Expected per-intent refusals are isolated; a post-prepare mismatch follows
  section 5, never a per-intent or whole-batch ad-hoc rollback.
- In-flight messages and allocation/completed/adapter high-water caches are session-scoped and are
  not persisted. After restart they rebuild from recovered durable `next_intent_id`; old messages
  are discarded, never automatically replayed. An ID allocated but never included in `prepared`
  may be reused only as a fresh post-restart intent because no native apply was allowed. Once
  `prepared` exists, recovery commits its exact IDs/results/next ID before allocation resumes.
  Cross-restart idempotency rests on the journal, persisted completed high-water and native
  revalidation, not on disposable caches.
- Intents use the generation-checked result stream; no independent poll side queue is allowed.
  Use one adapter transaction per drained batch, report actual native results and synchronize
  mirrors/generation at batch close.
- Clients never submit an intent, ID, source, destination, slot or count directly.

`multi-dimensions.md` remains outside the stock-client constraint.

## 9. Feature register

Priority meanings: **P0** correctness/security/survival blocker; **P1** approved gameplay/content;
**P2** approved balance, presentation and operability.

| ID | Feature | Priority | Main dependencies | Guide |
|---|---|---|---|---|
| F01 | Native node placement and prediction | P0 | None | `11a` |
| F02 | Formspec/command security and version hardening | P0 | F01 for interaction tests | `11a` |
| F03 | Sparse item ID mapping and unified Rust registry | P0 | None | `11a` |
| F04 | Stack, container and tick-generation integrity | P0 | F03 | `11a` |
| F05 | Boiler registration and fueled coal generator | P0 | F01, F03 | `11a` |
| F06 | Native crafting and survival acquisition | P0 | F01, F03, F05 | `11a` |
| F07 | Deposit authority, manual digging and drill discovery | P0 | F03, F04 | `11a` |
| F08 | Versioned simulation persistence and batch journal | P0 | F03; design starts with F01/F07 | `11a` |
| F09 | Stock-client end-to-end test harness | P0 | Starts with F01; expands continuously | `11a` |
| F10 | Shared progression, tech tree and enforced unlocks | P1 | F02, F06, F08 | `11b` |
| F11 | Recipe capacity and complete production chains | P1 | F03, F04, F06, F10 | `11b` |
| F12 | Inserters and underground belts/pipes | P1 | F01, F02, F04, F08 | `11b` |
| F13 | Machine modules and copy/paste settings | P1 | F01, F02, F10, F11, F12 | `11b` |
| F14 | Valves, power configuration and energy balance | P1/P2 | F02, F08, F10, F21, F25 | `11b` |
| F15 | Exploration mapgen, emerge tests and limestone strata | P1 | F03, F07 | `11b` |
| F16 | Depletion, machine states, art and bounded effects | P2 | F01, F07, F12 idempotence | `11b` |
| F17 | Production statistics, HUD alerts and admin commands | P2 | F02, F03, F08 | `11b` |
| F18 | Multiblock framework and nuclear reactor | P1 | F01, F04, F08, F10, F11, F12, F15 | `11b` |
| F19 | Rocket assembly, launch and victory | P1 | F08, F10, F11, F12, F16, F17, F18, F21 | `11b` |
| F20 | Oil-field biome and real liquid nodes | P1 | F01, F03, F15 | `11c` |
| F21 | Oil pumping, finite reservoirs, safe networks and refining | P1 | F02, F04, F07, F08, F11 `FluidRequirement`, F20 | `11c` |
| F22 | Gangue-based terrain engineering | P1 | F01, F03, F04, F06, F08, F11 | `11c` |
| F23 | Geological scanner | P1 | F01, F02, F07; oil results require F20/F21 | `11c` |
| F24 | Abstract logistic item network | P1 | F01, F02, F03, F04, F08, F12 | `11c` |
| F25 | Global server weather | P1/P2 | F02, F08; existing solar/wind interfaces | `11c` |

Guide filenames: `11a` = `factuanti-11a-implementation-foundation.md`; `11b` =
`factuanti-11b-implementation-content.md`; `11c` =
`factuanti-11c-implementation-world-systems.md`.

## 10. Delivery waves

Waves describe ordering, not permission to defer tests, migration or persistence. F09 expands
continuously and every stateful feature includes save/restore work in its own done criteria.

### Wave 0 — Correctness and interaction foundation

Implement F01–F05 and F07, while designing F08 and building the first F09 scenarios.

- Stock-client placement/digging has correct prediction and exactly-once hooks.
- High item IDs round-trip through the real adapter.
- Full outputs cannot destroy inputs or truncate items; chests and belt transfers conserve items.
- Stale worker results and deltas cannot apply after an adapter-visible native mutation;
  engine-internal changes are caught by CAS revalidation.
- The boiler works through its real path and the coal generator cannot produce free power.
- Two miners cannot duplicate one deposit; manual digging follows the conservation rule.
- Hostile formspec and pre-apply inventory submissions are rejected.
- Measure batch latency at representative scale now; do not wait until wave 5 to discover that
  per-machine global locking cannot meet the targets.

### Wave 1 — Playable survival and persistence

Implement F06, F08, F09 and F10, then F11's item-based recipes and its `FluidRequirement` data
format. F10 owns `/factuanti_tech` through F02's adapter; it does not depend on F17.

- A new player reaches steam EU without `/give`, creative inventory or direct FFI calls.
- Locked crafts, placements and recipe selections are rejected server-side.
- Restart during production restores a consistent state without duplicate items or milestones.
- Journal prepare/apply/commit crash tests and migration pass.
- The stock-client harness covers mining, crafting, placement, belts, purification, boiler,
  turbine, inventories and restart.

### Wave 2 — Exploration and world systems

Implement F15, then F20–F23 and F25 in dependency order. F21 consumes F11's `FluidRequirement`
format and owns the type-safe fluid-network API. F23/F25 use F02's command adapter directly;
neither depends on F17. F24 waits for F12 in wave 3.

- Real chunks generate representative resources deterministically; limestone strata and
  existing-world regeneration behavior are tested.
- Oil-field biomes generate finite oil lakes while ordinary biomes retain water.
- Multiple pumps cannot duplicate oil and fluid types never mix.
- The refinery has a legitimate oil input and documented fuel output path.
- Gangue has a useful construction/terrain role.
- Scanner results are accurate, bounded, read-only and require the scanner item for command use.
- Weather changes wind/solar output deterministically and survives restart.

### Wave 3 — Factory depth and game operability

Implement F12–F14, F16, F17 and F24, then finish the remaining F11 chains. F24 follows F12's
shared transfer path; F14 follows F21/F25; fluid-consuming F11 recipes follow F21. F17 owns
stats/give/teleport and is complete before F19.

- Inserters and underground endpoints conserve items/fluids and stop safely when blocked.
- Modules and copied settings cannot bypass progression or duplicate metadata-bearing items.
- Valves and power controls are validated server-side and persist.
- Production chains match their documented ingredients and fluid requirements.
- Presentation uses ordinary node updates and bounded stock packets.
- Logistic transfers conserve items and reject stale or replayed intent IDs without duplication.
- Stats, HUD and admin commands have bounded lifetimes and privilege checks.

### Wave 4 — Nuclear and space endgame

Implement F18 and F19 after survival, persistence, production and oil paths are playable.

- Multiblocks activate, deactivate and revalidate correctly after reload.
- The reactor consumes nuclear fuel, produces EU and returns depleted uranium.
- Rocket parts and fuel are accepted only in order and persist across restart.
- Launch feedback uses existing packets and victory displays real statistics.
- Nuclear and Moon milestones fire only from functional in-game events.

### Wave 5 — Hardening and scale acceptance

Complete `factuanti-08-phase-7.md`: verify release FFI and worker panic containment, run
reproducible scale benchmarks, optimize only where measurements justify it and perform the
72-hour soak test. Do not claim the 50K/20K targets from micro-benchmarks alone.

## 11. Rules for the implementing LLM

1. Read the root `AGENTS.md`, the roadmap, the relevant feature section and every source file
   before editing.
2. Implement exactly one feature ID at a time. Do not rewrite adjacent subsystems opportunistically.
3. Keep repository code, tests, comments and documentation in English.
4. Put Factuanti game rules in Rust. Keep C++ limited to engine security/storage/packet adapters.
5. When replacing a C++ path, remove its obsolete hooks, mirrors and FFI in the same change;
   update internal references without changing the external protocol.
6. Add Rust tests for rules and C++ integration tests for real engine adapters. Add a stock-client
   scenario whenever player interaction, mapgen, inventories or presentation changes.
7. Include persistence, journal crash-point, migration and corrupted-save tests for every
   stateful feature.
8. Bound scan results, batch sizes, journal bytes, HUD elements, particles, sounds and map-update
   bursts. Measure batch latency early and often.
9. Do not mark a feature done from direct Rust calls alone when the real engine path differs.
10. Update the feature guide, phase checklist and overview together; remove implemented or stale
    material rather than leaving competing plans.
11. Do not commit, push, tag or perform other Git mutations without separate explicit permission.

## 12. Final acceptance for the approved pack

- [ ] Every F01–F25 guide has its done criteria satisfied and linked to executed test evidence.
- [ ] A stock-client player can progress from coal discovery to the rocket/victory ending without
      admin items.
- [ ] No miner, pump, inserter, underground endpoint or logistic transfer duplicates or destroys
      items under the documented edge cases, including journal crash recovery.
- [ ] All simulation and newly added world-system state survives restart and chunk reload.
- [ ] Oil and ordinary water lakes generate deterministically and remain distinct in pipes.
- [ ] Scanner, terrain engineering, logistics and weather match their approved behavior.
- [ ] Locked content and unvetted inventory edits are rejected by the server before mutation.
- [ ] Replaced C++ game-logic paths are removed, with no duplicate registration or authority.
- [ ] Rust tests, C++ adapter integration tests and stock-client acceptance scenarios pass.
- [ ] Scale and soak results are reported separately and honestly; no unexecuted target is marked
      as verified.

## 13. Related documents

- Phase 6 content: `factuanti-07-phase-6-content.md`
- Deposit work: `factuanti-07b-phase-6b-ores.md`
- Rocket work: `factuanti-07c-phase-6c-rocket.md`
- Hardening: `factuanti-08-phase-7.md`
- FFI reference: `factuanti-09-ffi-reference.md`
- Engine integration reference: `factuanti-10-code-reference.md`
- Project status and priorities: `factuanti-00-overview.md`
