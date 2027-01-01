# Factuanti — FFI Reference

**Status authority:** `factuanti-roadmap.md` §3–§5. This reference needs the E5 synchronization
pass — the debt now covers the F11 wave-1 + guidance/ownership surface, the 2026-12-30
inventory migration (A1–A3: routed inventory actions, the command-registry transport, the
`world_storage` FFI), the sounds ABI (`SoundSpecPod`) and the 2027-01-01 remediation surface
(persistence hardening exports, the `factory_add_machine` discriminant fix). Until that pass
lands, do not treat its age or omissions as evidence that an API is absent or current; inspect
`factory_rust/src/ffi.rs` and the C++ mirrors directly.

Source of truth for existing APIs: `factory_rust/src/ffi.rs` and its C++ mirrors in
`src/factuanti/factory_bridge.h`. Line counts are intentionally omitted because they drift.

Approved future internal ABI and transaction designs are specified by
`factuanti-roadmap.md` and guides
`factuanti-11a-implementation-foundation.md`, `factuanti-11b-implementation-content.md` and
`factuanti-11c-implementation-world-systems.md`. Those documents are plans, not evidence that
an API exists. Update this reference during each implementation; do not copy planned functions
into the current-API tables prematurely. Dirty working-tree additions are marked
present-to-verify.

The architecture is Rust-first: internal FFI/POD layouts are not external compatibility
requirements. A Rust replacement must remove the obsolete Factuanti C++ hook, mirror and FFI in
the same change, with call-site/test updates and a tested world migration only when saved IDs or
layouts change. Only the stock client/protocol and migrated world data constrain compatibility;
do not preserve dead ABI for its own sake.

## Conventions

1. `FactoryHandle` is opaque. Entry points validate null handles and the magic value, then lock
   the simulation mutex.
2. Returned Rust strings are valid only until the next related FFI call on the same thread.
   C++ must copy them immediately.
3. Output buffers are allocated and reused by the caller. Rust does not transfer ownership of
   temporary buffers to C++.
4. While an FFI path exists, shared structs use `#[repr(C)]` and contain POD data only. Update
   both language mirrors and the `static_assert` checks in `src/test/test_factuanti.cpp` together;
   remove them when the path is replaced.
5. Many entry points use `catch_unwind`; release uses `panic = "unwind"` (F04 step 1) with an
   audited `catch_unwind` at every FFI boundary and an RAII `TickGuard` + `catch_unwind` inside
   the worker body. Poisoned locks and invalid handles fail closed with explicit errors.

## Lifecycle, registration and ticking

| Function | Purpose |
|---|---|
| `factory_init()` | Create the simulation and return an opaque handle |
| `factory_destroy(handle)` | Destroy the handle |
| `factory_version_string()` | Return the core version string |
| `factory_register_nodes(callback)` | Emit every Rust node definition through a C++ callback |
| `factory_register_items(callback)` | Emit every Rust item definition through a C++ callback |
| `factory_register_crafts(callback)` | Emit every Rust recipe/craft definition through a C++ callback (the craft registry the C++ `CraftManager` mirrors) |
| `factory_set_world_seed(handle, seed)` | F07 first-use init: supply the world seed the drained batch feeds to `deposit_init_candidate` when a deposit is first extracted while still Uninitialized. Runtime-only (never persisted); until supplied, an Uninitialized deposit fails closed (refused) |
| `factory_request_tick(handle, dtime)` | Request an asynchronous simulation tick |
| `factory_tick_blocking(handle)` | Run a synchronous tick for tests |
| `factory_poll_deltas(handle, buffer, capacity)` | Drain deltas into caller-owned storage |

## Machines

| Function | Purpose |
|---|---|
| `factory_add_machine(handle, x, y, z, type)` | Add a machine and its power-grid node |
| `factory_remove_machine(handle, x, y, z)` | Remove a machine |
| `factory_set_recipe(handle, x, y, z, recipe_id)` | Select a compatible recipe |
| `factory_sync_machine_inventories(...)` | Replace Rust inventories from the C++ metadata view (read-path native→mirror sync) |
| `factory_sync_machine_inventories_locked(...)` | F04 step 12: the canonical GUARDED mirror reconciliation — same sync inside the batch scope (requires the active write transaction; fails fast otherwise). Never a second game-rules authority, never an independent generation bump |

**F04 step 12 (landed):** the per-machine inventory mutator family
(`factory_machine_put_input` / `factory_machine_take_output` / `factory_machine_count`)
is DELETED — direct mirror mutations outside the drained batch were a second
game-rules path. Machine inventory moves ride the batch (`OP_KIND_TRANSFER`,
native-wins) and the commit reconciles the mirrors from the actual native
poststate; an accepted recipe/config submit rides `OP_KIND_FORMSPEC_SUBMIT`
(see the drained-batch table). Tests seed/observe the mirrors through the
simulation directly or the batch boundary.

Current `machine_type` values:

| Value | Machine |
|---:|---|
| 0 | Miner |
| 1 | Furnace |
| 2 | Assembler |
| 3 | Generator |
| 4 | Electric furnace |
| 5 | Mixer |
| 6 | Refinery |
| 7 | Enricher |
| 8 | Boiler |
| 9 | Purifier |

The roadmap reserves future internal values `Inserter = 10` (F12) and `Reactor = 11` (F18);
they are not current entries until implemented and mirrored.

## Belts and logistics

| Function | Purpose |
|---|---|
| `factory_add_belt(handle, x, y, z, direction, speed)` | Add a belt |
| `factory_remove_belt(handle, x, y, z)` | Remove a belt |
| `factory_belt_count(handle)` | Return the belt count |
| `factory_add_logistics(handle, x, y, z, type, param2)` | Add a sorter, merger or splitter |
| `factory_remove_logistics(handle, x, y, z)` | Remove a logistics node |
| `factory_logistics_count(handle)` | Return the logistics node count |
| `factory_set_sorter_filter(...)` | Set PassAll, BlockList, AllowList or SortByType mode |
| `factory_set_sorter_mapping(...)` | Map an item ID to a sorter output |
| `factory_set_splitter_config(...)` | Set round-robin/priority mode and four priorities |

Logistics types are `0 = Sorter`, `1 = Merger`, `2 = Splitter`. Sorter modes are
`0 = PassAll`, `1 = BlockList`, `2 = AllowList`, `3 = SortByType`. Splitter modes are
`0 = RoundRobin`, `1 = Priority`.

## Power and fluids

| Function | Purpose |
|---|---|
| `factory_add_power_node(handle, x, y, z, type, production, demand, priority, capacity)` | Add a power node |
| `factory_remove_power_node(handle, x, y, z)` | Remove a power node |
| `factory_power_network_count(handle)` | Return the power network count |
| `factory_power_node_count(handle)` | Return the power node count |
| `factory_add_fluid_node(handle, x, y, z, type)` | Add a fluid node |
| `factory_remove_fluid_node(handle, x, y, z)` | Remove a fluid node |
| `factory_fluid_network_count(handle)` | Return the fluid network count |
| `factory_fluid_node_count(handle)` | Return the fluid node count |

Power types are `0 = Pole`, `1 = Generator`, `2 = Consumer`, `3 = Storage`,
`4 = DynamicGenerator`. Fluid types are `0 = Pipe`, `1 = Pump`, `2 = Tank`,
`3 = Boiler`, `4 = Turbine`, `5 = Refinery`. The roadmap reserves future internal values
`PowerNodeType::Wind = 5` (F25), `FluidNodeType::Valve = 6` (F14) and
`FluidNodeType::FuelFiller = 7` (F21); these are not current until implemented.

## Items and content events

| Function | Purpose |
|---|---|
| `factory_item_name(item_id)` | Return an item name or null for an unknown ID |
| `factory_item_count()` | Return the registry **entry count**; never use it as the sparse ID iteration bound |
| `factory_item_id_space()` | Return highest ID + 1; `buildItemMaps()` iterates this space and skips gaps. Verified by the executed C++ high/sparse-ID round-trip checks |
| `factory_set_time_of_day(handle, time)` | Drive dynamic solar generators with normalized time |
| `factory_note_ore_mined(handle, base_item_id)` | Record resource discovery for milestones |
| `factory_note_node_built(handle, node_name)` | Record a placed factory node for milestones |
| `factory_set_miner_target(handle, x, y, z, ore_item_id, ore_remaining, ore_purity)` | Set or clear a drill target |

Raw purity is encoded in distinct item IDs (`raw_<resource>_<grade>`), so `ItemStack` and belt
entries continue to carry only item ID and count. Use `factory_note_ore_mined` for discovery;
the older planned name `factory_notify_ore_discovered` is not the current API.

## Generic command transport (F02) + feature handlers

| Function | Purpose |
|---|---|
| `factory_dispatch_command(handle, command, args, peer_id, user_data, callback)` | Dispatch a `/factuanti_*` command to its registered Rust feature handler; deliver the response — an optional chat line and/or read-only formspec, each null when absent — through `callback`, which copies the strings before returning. Returns false on a null/invalid handle, null command or null callback. |
| `factory_command_required_priv(command, out, cap)` | F02 step 4 (landed): copy the privilege a command requires into `out` (NUL-terminated) and return its length (0 = an every-player or unknown command — no gate). The C++ transport enforces it with `Server::checkPriv()` BEFORE dispatch, so a priv-gated command rejects a lacking peer before any mutation |

`CommandResponseCallback` is `void (*)(void *user_data, const char *chat, const char *formspec,
const char *formname)`. The C++ `FactoryBridge::dispatchCommand` wraps it into a `CommandResult`
through a trampoline; `Server::handleChat` intercepts `/factuanti_tech` (the F10 step 7 read-only
progression view), enforces its declared privilege (`factory_command_required_priv` → every-player
for tech, so no gate today), dispatches it, stamps the returned formspec `formspec_version[1]` and
shows it via the stock `TOCLIENT_SHOW_FORMSPEC` path. The transport is generic — feature owners
register handlers in `factory_rust/src/command.rs` (`COMMAND_HANDLERS`); F02 owns no game rules and
there is no F17 dispatcher. A priv-gated command (F17 give/teleport, F23 scan, F24 logistics, F25
weather — later waves) declares its privilege in the registry and the transport enforces it before
dispatch.

## Ore deposits — Rust content authority (F07 steps 1–3 + guide steps 1–2)

`factory_rust/src/content/ores.rs` is the single authority for the deposit definitions, the
deterministic purity draw, the raw-item mapping, the conservative manual-dig plan, the fail-closed
`OreIdentity` resolver and the native deposit state/depletion classifier. These are
static content queries (no simulation handle). The C++ `ore_registration.cpp` is a thin
native-storage adapter: it registers the Rust definitions with the stock `OreManager`, reads and
writes the node metadata counter and applies the Rust plans.

| Function | Purpose |
|---|---|
| `factory_register_ore_deposits(callback)` | Emit each Rust deposit definition (`OreDepositPod`) to the C++ OreManager registration adapter; returns the count |
| `factory_compute_ore_purity(seed, x, y, z, name)` | Deterministic purity (25/50/75/100); unknown ore → 50. Byte-for-byte port of the former C++ hash (verified by known-answer vectors) |
| `factory_ore_raw_item_name(name, purity)` | Raw grade item name (null-terminated, null if unknown); valid until the next call on the same thread |
| `factory_plan_manual_dig(remaining, purity, name, inventory_fits)` | Conservative manual-dig plan (`OreDigPlanPod`: decision 0/1/2/3, new_remaining, exhausts) |
| `factory_ore_initial_amount(name)` | Deposit units when freshly generated (0 for an unknown ore) |
| `factory_ore_manual_dig_units()` | Deposit units withdrawn by one manual dig (tunable content constant, currently 1) |
| `factory_is_ore_node_name(name)` | Legacy prefix check (`factuanti:ore_*`); retained only for the conservative manual-dig guard — superseded by `factory_is_ore_identity` |
| `factory_is_ore_identity(name)` | The single fail-closed deposit-name authority (F07 step 1): true only for canonical base deposits (F16 visual stages once they land); unknown names fail closed |
| `factory_deposit_amount_state(ore_type, ore_purity, ore_max, ore_remaining)` | Classify the native deposit-counter state from the four raw metadata fields (each null = absent): 0 Uninitialized, 1 Initialized, 2 Invalid (corrupt — never completed, clamped or overwritten) |
| `factory_deposit_depletion(ore_type, ore_purity, ore_max, ore_remaining)` | Depletion tier of a native deposit: -1 no authoritative tier (uninitialized/corrupt), else 0 Stone, 1 Low, 2 Medium, 3 Full (u64 threshold math) |

POD ABI mirrors (`OreDepositPod` 32 bytes, `OreDigPlanPod` 12 bytes) are declared in
`ore_registration.h` and locked by `static_assert`s in `test_factuanti.cpp` plus the Rust
`pod_layout_matches_cpp_abi` test. The deposit-table order is content ABI: the purity hash mixes
the deposit index, so reordering re-grades uninitialized deposits.

## Node classification — wired into placement and the map-event adapter

| Function | Purpose |
|---|---|
| `factory_node_placeable(name)` | Return exact-name player placeability from `content::node_registry()`; false for unknown names |
| `factory_node_machine_type(name)` | Return the exact-name Rust machine type, or 255 for a non-machine/unknown name |
| `factory_node_registration_info(name)` | Return the full logical-registration info for a node (`NodeRegInfoPod`: machine/belt/power/fluid/logistics roles plus the belt-speed and power production/capacity content values). Role fields are 255 when absent; an unregistered name returns all-none/zero |

`factory_rust/src/content/node_defs.rs` covers all 37 current engine nodes and its registry
tests pass. `factory_node_placeable` is consumed by the native `INTERACT_PLACE` fallback
(`src/factuanti/placement.cpp`); `machineTypeFromNodeName` is a thin wrapper delegating to
`factory_node_machine_type`.

**F01 step 6 / F05 typed dispatch (landed):** `factory_node_registration_info` is the single
dispatch authority for `Server::onMapEditEvent`. Every role branch (machine / belt / power / fluid
/ logistics) dispatches on the Rust `NodeRegInfoPod` roles instead of C++ `factory_*` group
lookups, and forwards the Rust exact-name types and content values (belt speed, power
production/capacity) instead of C++ name substrings and hardcoded constants (solar 30, wind 40,
battery 10000, belt 8). The `param2` extraction and the forwarding calls (`onMachinePlaced` /
`onBeltPlaced` / `onPowerNodePlaced` / `onFluidNodePlaced` / `onLogisticsPlaced` /
`createMachineMetadata`) are unchanged. The swap is behaviour-preserving:
`engine_groups_match_registry_roles` proves the registry roles and the engine `factory_*` groups
agree for all 37 nodes, and the content values are locked by the `registration_info_*` tests +
the `NodeRegInfoPod` ABI `static_assert`.

Remaining F01/F05 work: the real packet-handler / batch/CAS / idempotent-registration proofs
(F04/F08/F09). The typed dispatch has landed, but the map-event path still has no direct unit test
(the `[factuanti]` suite is FFI-level), so its acceptance needs the F09 stock-client harness. The
ore branch's former `find("miner")` name-substring pre-filter is removed (the authoritative
`machineTypeFromNodeName == MTP_MINER` check is the only guard), so the map-event path no longer
classifies by name substring. Do not treat this as completed F01 integration.

## Formspecs

| Function | Purpose |
|---|---|
| `factory_get_node_formspec(handle, x, y, z, node_name)` | Build a node formspec or return null (generation FFI — kept) |
| `factory_handle_formspec_submit(handle, x, y, z, fields)` | LEGACY (test-only): apply submitted fields directly. The production submit path routes through the drained batch (`OP_KIND_FORMSPEC_SUBMIT`, F02 step 6); this FFI is slated for deletion with the legacy C++ submit/mirror path (F02 step 7) |
| `factory_sync_machine_inventories(...)` | Synchronize native inventory edits back to Rust |

**F02 step 6 (landed):** an accepted formspec/config submit routes through the
canonical drained batch. `Server::handleCommand_InventoryFields` serializes the
submitted fields and runs them as an `OP_KIND_FORMSPEC_SUBMIT` op through
`factory_batch_prepare_locked`/`commit_locked`: Rust strictly parses the known
fields (recipe `CHG:`/`DCL:`, logistics sorter/splitter config) and returns
either the complete poststate (the machine recipe rides the machine-record delta;
the logistics config is applied inside the commit's locked scope) or a refusal.
A refused submit (unknown key / malformed value / incompatible recipe / oversized
fields) has NO journal record and NO generation bump. Read-only session forms
(F02 step 3) reject every mutating field at the dispatch.

## Benchmarks

Existing entry points:

- `factory_benchmark_machines(count, ticks)`
- `factory_benchmark_belts(count, ticks)`
- `factory_benchmark_power(count)`
- `factory_benchmark_fluids(count, ticks)`
- `factory_benchmark_logistics(count, ticks)`

These are micro-benchmarks, not evidence for the Phase 7 scale targets.

## Delta ABI

Current `DeltaType` values are:

| Value | Delta |
|---:|---|
| 0 | `MachineStateChange` |
| 1 | `MachineProgress` |
| 2 | `CycleComplete` |
| 3 | `NodeChange` |
| 4 | `InventoryPut` (reserved — no longer emitted; F04 step 11) |
| 5 | `InventoryTake` (reserved — no longer emitted; F04 step 11) |
| 6 | `BeltVisualUpdate` |
| 7 | `FluidStateChange` |
| 8 | `TurbinePowerOutput` |
| 9 | `MilestoneReached` |
| 10 | `MinerExtractRequest` (RESERVED — never assigned; F07 drill extraction rides the drained-batch hint channel) |
| 11 | `TransferIntent` (F04 step 11 — CURRENT: a typed transfer intent, hint-only) |

**F04 step 11 (landed):** `TransferIntent = 11` is current. A native-crossing
item move (belt↔chest↔machine, logistics→native) rides a `TransferIntentPayload`
delta (`intent_id`, six i16 coords, `item_id`, `count`, `from_list`/`to_list`,
`from_slot`/`to_slot`; slot -1 = first fitting). The delta is HINT-ONLY — the C++
adapter collects it as an `OP_KIND_TRANSFER` drained-batch op and NEVER applies
the move natively (the old `applyInventory` C++ game rules + "lost"/"mismatch"
logs are deleted). `InventoryPut`/`InventoryTake` (4/5) are no longer emitted;
their values stay reserved for ABI stability. 12 is the next unassigned value.
`TransferIntentPayload` (32 bytes) fits the 32-byte `DeltaPayload` union;
`SimDeltaPod` stays 48 bytes (locked by the `static_assert`s in
`test_factuanti.cpp`).

`CyclePayload` and `CyclePayloadPod` carry four input slots and four output slots (F11
transitional boundary); unused slots have item ID and count zero. Fluid requirements are not part
of this payload; F11 plans a type-safe fluid boundary and F21 the wave-2 fluid-network API. This
is the current layout and does not change the network protocol.

## Persistence, batch boundary and veto (F08/F04/F02 — landed 2026-12-24)

Rust entry points in `factory_rust/src/ffi.rs`, C++ mirrors in
`src/factuanti/factory_persistence.h` (PODs) and `src/factuanti/factory_bridge.h` (veto), ABI
static_asserts in `src/test/test_factuanti.cpp`, adapter in `src/factuanti/persistence.cpp/h`.
Lock order: the simulation mutex first, the persistence mutex second; the provider/applier
callbacks run inside the locked scope and must not re-enter the FFI. Out-POD buffers point to
caller-owned memory; pointers inside raw-store PODs must remain valid until the calling FFI
function returns (member scratch, not stack).

| Function | Purpose |
|---|---|
| `factory_persistence_init(handle, world_path)` | Attach the Rust `PersistenceManager` to a world directory |
| `factory_persistence_recover(handle, origin, provider, user_data, out)` | Startup recovery: §6.1 decision engine; the Loaded plan is applied to the simulation inside the call |
| `factory_prepared_apply(handle, store_index, applier, user_data, out_hash)` | Apply one roll-forward store postimage; writes the expected postimage hash for readback |
| `factory_prepared_verify_store(handle, store_index, provider, user_data, out_match)` | Verify one touched store's live canonical hash against its recorded postimage |
| `factory_persistence_finish_prepared(handle)` | Truncate the non-durable tail + append the sole committed record + apply the Rust delta |
| `factory_persistence_save_snapshot(handle, out_id)` | Transactional snapshot write into `<world>/factuanti.db` (32 MiB cap; validated current → single-backup slot rotation) |
| `factory_persistence_maybe_checkpoint(handle)` | 60 s / 8 MiB checkpoint: snapshot + compacted journal with a fresh anchor |
| `factory_persistence_status(handle, out)` | Read-only flag, quarantine reason, retention bytes, high-waters |
| `factory_batch_prepare_locked(handle, ops, count, provider, user_data, out)` | Drained-batch prepare: dry-run, canonical pre/postimages, prepared record, apply plan; requires the active write transaction (status 7 otherwise) |
| `factory_batch_commit_locked(handle, batch_id)` | Sole commit/close: committed record + Rust delta + manifest/high-water advance; requires the active write transaction |
| `factory_write_transaction_begin(handle)` / `factory_write_transaction_end(handle)` | F04 `SimWriteTransaction` guard: open/close the per-thread owner-token write transaction (at most one active per handle; nested or cross-thread `begin` fails). The C++ RAII `SimWriteTransaction` (persistence.h) opens it after `EnvAutoLock` and closes it before release; every `_locked` mutation FFI fails fast without it |
| `factory_batch_verify_preimages_locked(handle, provider, user_data)` | Commit-time CAS revalidation: re-probes every touched store against its recorded preimage hash. 0 when all match, 7 (`PERSIST_STATUS_CAS_MISMATCH`) on the first divergent/unreadable store — the caller must stop (no apply, no commit) and leave the record prepared for §6.1 read-only recovery |
| `factory_canonical_store_hash(class, map_pod, player_pod, out_hash)` | Canonicalize a raw capture + domain-separated §4.4 hash (readback) |
| `factory_inventory_edit_veto_locked(handle, pod)` | F02 step 5 typed allow/deny for one NODEMETA list (output writes denied) |
| `factory_item_id_from_name(name)` | Registry id of an item name (0 unknown) — adapter capture path |
| `factory_transfer_result_locked(handle, out, cap)` | F04 step 11 (roadmap §6.4): drain the ACTUAL per-intent transfer results of the last durable commit inside the commit's locked scope. Returns the count filled; when the true count exceeds `cap` nothing is drained and the true count is returned (never truncated). A pure reporter — never a second generation owner, never a journal record. Returns 0 without a write transaction or an invalid handle |
| `factory_command_required_priv(command, out, cap)` | F02 step 4: copy the privilege a command requires into `out` (NUL-terminated) and return its length (0 = an every-player or unknown command — no gate). The C++ transport enforces it with `Server::checkPriv()` BEFORE dispatch, so a priv-gated command rejects a lacking peer before any mutation |

**Drained-batch op kinds (`FactoryBatchOpPod.kind`):** 1 = `OP_KIND_CYCLE_COMPLETE`,
2 = `OP_KIND_MANUAL_DIG`, 3 = `OP_KIND_MINER_EXTRACT`, 4 = `OP_KIND_TRANSFER`
(F04 step 11 — the transfer fields carry the `TransferIntent` contract; the
journal entry repeats the exact issued intent id + the ACTUAL `moved`),
5 = `OP_KIND_FORMSPEC_SUBMIT` (F02 step 6 — `fields`/`fields_len` carry the
serialized "key=value\n" submit; `x/y/z` the node). Transfer result statuses
(`OP_KIND_TRANSFER`): 0 applied, 1 source changed, 2 dest limited/full,
3 metadata skip, 4 invalid, 5 stale generation, 6 duplicate/replay — each carries
the ACTUAL `moved` (the remainder stays at source).

**Transfer intent ids (roadmap §6.4):** the session allocation high-water
(in-memory, rebuilt from the durable `next_intent_id` after restart) issues
monotonic u64 ids under the Rust lock; `intent_id = UINT64_MAX` asks the batch to
allocate. An explicit id at/above the allocation high-water is invalid (4); below
the completed high-water or repeated in-batch is a duplicate (6). Issued ids in
`[completed, allocation)` stay eligible after generation/native revalidation. The
durable completed/replay high-water (`next_intent_id`) is written in every
committed batch and never decreases; retiring the highest issued id `h` advances
it to `max(previous, h+1)`.

Key PODs: `FactoryBatchOpPod` (144→408 bytes: the F04 step 11 transfer fields
`intent_id`/`from_slot`/`to_slot`/`item_id`/`count`/`from_list`/`to_list`/
`to_x/y/z` + the F02 step 6 submit fields `fields_len`/`fields[256]`),
`FactoryInvWritePod`, `FactoryMetaWritePod` (a node-metadata write — the F07
deposit counter / dig-drop metadata), `FactoryPlayerWritePod` (a player-inventory
write — the F07 manual-dig yield), `FactoryStoreRefPod`, `FactoryBatchPrepareOutPod`,
`FactoryRecoverOutPod`, `FactoryPersistenceStatusPod`, `FactoryInventoryVetoPod`,
`FactoryTransferResultPod` (F04 step 11: `intent_id` u64 + `status` u32 + `moved`
u32 — the ACTUAL per-intent transfer result), the raw-store PODs
(`FactoryRawMapBlockPod`, `FactoryRawPlayerPod`,
`FactoryRawListPod`, `FactoryRawSlotPod`, `FactoryRawMetaPod`, `FactoryRawNodePod`)
and the `FactoryStoreProviderFn` / `FactoryStoreApplierFn` callbacks. Every POD
layout is locked by a Rust `static_assert` (types.rs / ffi.rs layout tests) and
the matching C++ `static_assert` in `src/test/test_factuanti.cpp`.

Store key conventions (adapter-level): map block store key = 12 bytes (3 × i32 LE block
coords); per-node nodemeta entries inside a block store use
`pos(12 bytes LE i32×3) || 0x00 || field-or-list name`.

## Engine world persistence — `factory_world_*` (plans 13/14, landed)

C ABI over the unified Rust `WorldStorage` engine (`<world>/world.sqlite`, one connection,
eight tables). Source of truth: `factory_rust/src/world_storage/ffi.rs` and the C++ mirror
`src/factuanti/factory_world_persistence.h`. The per-database API (map / players / auth /
mod-storage) masks the single-database unification. Status codes: 0 = ok, 1 = invalid,
2 = I/O error, -2 = absent (not an error), -3 = buffer too small (`*out_len` set to the
required size; retry with a larger buffer). The `WorldHandle` is opaque.

Memory contract: simple getters write into CALLER buffers; variable-length returns
(`FactoryWorldAuthEntry`, `FactoryWorldLoadedPlayer`, `FactoryWorldStringList`,
`FactoryWorldBlobList`, `FactoryWorldModEntryList`) are RUST-allocated and MUST be released
with the matching `factory_world_*_free` — never `delete`/`free`.

### Lifecycle

| Function | Purpose |
|---|---|
| `factory_world_open(savedir, synchronous)` | Open `<savedir>/world.sqlite` (null on failure); the combined schema (`CREATE TABLE IF NOT EXISTS` × 8) is applied idempotently on EVERY open, so a pre-created/partially seeded file is completed. `synchronous` mirrors the `sqlite_synchronous` setting |
| `factory_world_destroy(handle)` | Close + free a handle (null-safe) |

### Map (voxel blocks)

| Function | Purpose |
|---|---|
| `factory_world_map_save_block(handle, x, y, z, data, len)` | Write the serialized block bytes (`blocks` table, REPLACE) |
| `factory_world_map_load_block(handle, x, y, z, out, out_cap, out_len)` | Load into the caller buffer; -2 absent, -3 size (two-pass grow) |
| `factory_world_map_delete_block(handle, x, y, z)` | Delete; 0 removed, -2 absent |
| `factory_world_map_list_blocks(handle, xs, ys, zs, count_cap, out_count)` | Two-pass listing into caller-allocated parallel arrays (pass 1 with null arrays reads the total) |

### Mod storage (`entries`)

| Function | Purpose |
|---|---|
| `factory_world_modstorage_set(handle, modname, key, key_len, value, value_len)` | Write one byte-safe (key, value) BLOB pair |
| `factory_world_modstorage_get(handle, modname, key, key_len, out, out_cap, out_len)` | Read one value; -2 absent, -3 size |
| `factory_world_modstorage_has(handle, modname, key, key_len)` | 0 = exists, -2 = no |
| `factory_world_modstorage_remove(handle, modname, key, key_len)` | Remove one key; 0 removed, -2 absent |
| `factory_world_modstorage_remove_mod(handle, modname)` | Remove every key of a mod |
| `factory_world_modstorage_get_entries(handle, modname, out)` | All (key, value) pairs — Rust-owned `FactoryWorldModEntryList` |
| `factory_world_modstorage_free_entries(list)` | Free the entry list |
| `factory_world_modstorage_get_keys(handle, modname, out)` | All keys — Rust-owned `FactoryWorldBlobList` |
| `factory_world_modstorage_free_keys(list)` | Free the blob list |
| `factory_world_modstorage_list_mods(handle, out)` | Every mod name — Rust-owned `FactoryWorldStringList` |

### Auth (`auth`, `user_privileges`)

| Function | Purpose |
|---|---|
| `factory_world_auth_get(handle, name, out)` | Read one account + privileges into the caller's `FactoryWorldAuthEntry` (Rust-owned strings; -2 unknown) |
| `factory_world_auth_free(entry)` | Free the Rust-allocated strings/privileges (the struct memory is caller-owned) |
| `factory_world_auth_create(handle, input, out_id)` | Create an account from the caller-provided flat `FactoryWorldAuthInput`; the autoincrement id goes to `*out_id` |
| `factory_world_auth_save(handle, id, input)` | Update an account by id + rewrite its privileges |
| `factory_world_auth_delete(handle, name)` | Delete an account (privileges cascade); 0 removed, -2 absent |
| `factory_world_auth_list_names(handle, out)` | Account names, descending — Rust-owned `FactoryWorldStringList` |
| `factory_world_auth_reload(handle)` | No-op (interface parity; SQLite needs no reload) |

### Players (`player`, `player_metadata`, `player_inventories`, `player_inventory_items`)

| Function | Purpose |
|---|---|
| `factory_world_player_save(handle, player)` | Upsert from the caller-provided flat `FactoryWorldPlayer` (inventories + metadata replaced wholesale, one transaction) |
| `factory_world_player_remove(handle, name)` | Remove a player; 0 removed, -2 absent |
| `factory_world_player_list(handle, out)` | Player names — Rust-owned `FactoryWorldStringList` |
| `factory_world_player_load(handle, name, out)` | Load into the caller's `FactoryWorldLoadedPlayer` (all contents Rust-allocated; -2 absent) |
| `factory_world_player_load_free(player)` | Free a loaded player |

### PODs (`#[repr(C)]`, layout-locked)

Caller-provided: `FactoryWorldAuthInput` (name/password/last_login/priv_count/privs),
`FactoryWorldInventory` + `FactoryWorldPlayer` (flat player state; item bytes parallel
`item_slots`/`item_lens`). Rust-owned: `FactoryWorldBlob`, `FactoryWorldBlobList`,
`FactoryWorldModEntry`, `FactoryWorldModEntryList`, `FactoryWorldStringList`,
`FactoryWorldAuthEntry`, `FactoryWorldLoadedInventory`, `FactoryWorldLoadedPlayer`.

## Approved future work — not current API

Do not implement the older per-machine save or direct rocket-submit placeholders from previous
revisions. The approved designs are:

| Feature | Guide | Scope |
|---|---|---|
| F04/F07/F08 | `factuanti-11a-implementation-foundation.md` | Write transactions, generation boundaries, miner permit/grant and the versioned snapshot plus bounded journal |
| F11/F12/F17/F18/F19 | `factuanti-11b-implementation-content.md` | Recipe capacity, shared transfer intents, stats, reactor and rocket/victory interfaces |
| F20–F25 | `factuanti-11c-implementation-world-systems.md` | Oil, terrain, scanner, abstract logistics and global weather interfaces |

F10's progression rule engine (tier ceilings, rules U1/U2/U3/M1, the inert M5/M6 sinks) and its
enforcement FFI (`factory_node_unlocked_locked` / `factory_item_unlocked_locked`, mirrored by the
C++ bridge `nodeUnlocked` / `itemUnlocked`) have landed (commit `3054eed51`); the placement /
craft / recipe / inventory-edit gates consume them. The persistence FFI, the F02 inventory-edit
veto, the `SimWriteTransaction` discipline, the commit-time CAS revalidation and the drained-batch
live path (recipe machines; F07 miner extractions and F04 step 11 transfers run through
`OP_KIND_MINER_EXTRACT` / `OP_KIND_TRANSFER` — the eager cycle path is gone; F02 step 6 accepted
submits run through `OP_KIND_FORMSPEC_SUBMIT`) have landed (tabled above); the remaining
enforcement FFI (miner / manual-dig locked codecs, F17 stats) arrives with the WP2/WP4 remainders
and will be tabled here only when its Rust entry point, C++ mirror, POD assertions and tests land
together.

## Measurement fields (F04 step 13 / F08 metrics)

The drained-batch + persistence boundary is measured (not assumed) by the F08
metrics; the acceptance soak/scale targets (ordinary commit p95 < 10 ms,
checkpoint p95 < 50 ms, ≤ 20 commits/s) are WP10. The fields recorded per batch /
checkpoint:

- batch op count + the op-byte cap (the `FactoryBatchOpPod` array bound) and the
  journal prepared/committed record byte sizes;
- the group window (how many ops drain into ONE adapter transaction — one batch
  with many machines is ONE transaction, never one per machine);
- the baseline flush skip rate (ticks whose results were dropped stale on a
  generation bump);
- grouped saves per database (the per-database save grouping inside the commit);
- journal bytes (retention + quarantine high-waters from
  `factory_persistence_status`);
- ordinary-commit vs checkpoint latency and the persistence-induced tick time.

These are read from the F08 `factory_persistence_status` high-waters + the
benchmark/soak harness; the numbers themselves are WP10 acceptance evidence, not
current-API claims.

Add each new function to the current-API tables only when its Rust entry point, C++ mirror,
POD assertions and tests land together.
