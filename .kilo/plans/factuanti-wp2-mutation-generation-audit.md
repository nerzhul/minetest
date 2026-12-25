# WP2 — Mutation / generation audit (F04 step 9)

**Scope:** one row per Factuanti native-mutation type. Each row names its typed
hint, its actual-result path, and its SINGLE Rust generation owner. The F04
invariant: a native mutation never has a second authoritative counter/mirror and
never bumps the generation twice; a rejected/no-op mutation does not bump at all.

**Generation owner rule:** the Rust `FactorySim` generation is the single
invalidation authority. A main-thread mutation that can race an in-flight worker
tick (whose snapshot + `has_power` are frozen at generation G) bumps the
generation so the stale tick's results/deltas are dropped together
(`apply_results` generation gate + `bump_generation` delta-queue purge). Engine
internal map/liquid mutation (outside the Factuanti worker) is reconciled by the
commit-time CAS (`factory_batch_verify_preimages_locked`) + block-load
reconciliation, never by a false "notification" claim.

## Mutation rows

| Mutation | Typed hint / path | Actual-result path | Single Rust generation owner |
|---|---|---|---|
| Machine / belt / chest / power / fluid **placement** (map event) | `Server::onMapEditEvent` → `FactoryBridge` lifecycle hooks (`onMachinePlaced`/`onBeltPlaced`/`onPowerNodePlaced`/`onFluidNodePlaced`/`onLogisticsPlaced`) + the ONE generic `storeNodeContainerMetadata` (F04 step 10) | native nodemeta (idempotent) + Rust registration | `add_machine`/`add_belt`/`add_power_node`/`add_fluid_node`/`add_logistics` each `bump_generation()` — **fixed this WP:** power/fluid registration now bumps (F04 step 9 gap) |
| **Removal** (dig / replacement) | `onMapEditEvent` REMOVENODE → `remove_machine`/`remove_belt`/`remove_power_node`/`remove_fluid_node` | native removal + Rust deregistration | the `remove_*` methods `bump_generation()` only when the node existed (a no-op removal does NOT bump) |
| **Transfer** (belt↔chest↔machine, logistics→native) | `DeltaType::TransferIntent` (slot 11) → `OP_KIND_TRANSFER` drained-batch op | `factory_transfer_result_locked` (intent id + status + ACTUAL moved) inside the commit's locked scope | the drained batch is the single mutation boundary; the commit applies the native move + reconciles the machine mirrors from the actual native poststate (F04 step 11 / increment 1.2). No C++ item-movement rules remain (`applyInventory` deleted) |
| **Cycle / miner extract / manual dig** | `DTP_CYCLE_COMPLETE` / miner / dig hints → `OP_KIND_CYCLE_COMPLETE` / `OP_KIND_MINER_EXTRACT` / `OP_KIND_MANUAL_DIG` drained-batch ops | the committed batch record + `factory_machine_take_output`-style mirror reads (test-only) | the drained batch prepare→commit; native deposit counter is read through the provider (native-wins), the mirror is reconciled from the batch-final native counter |
| **Formspec / config submit** (recipe `CHG:`/`DCL:`, logistics sorter/splitter) | serialized fields → `OP_KIND_FORMSPEC_SUBMIT` drained-batch op (F02 step 6) | the committed batch record; a refused submit has NO journal record and NO generation bump | the drained batch; the machine recipe rides the machine-record delta, the logistics config is applied inside the commit's locked scope. The legacy C++ submit handler is gone from the production path |
| **Player inventory edit** (Move/Drop/Craft, `TOSERVER_INVENTORY_ACTION`) | pre-apply typed veto `factory_inventory_edit_veto_locked` beside `check_inv_access`, BEFORE `a->apply` | the engine applies the native change (native-wins); NO fabricated Rust delta | the engine's native apply is the mutation; the Factuanti veto is allow/deny only (it never mutates). The Rust mirror is reconciled native→mirror by `factory_sync_machine_inventories[_locked]` (read-path), never a second authority |
| **Non-ore dig drop** (player digs a non-ore node) | placement fallback `tryNativeNodePlacement` | native player-inventory write | **REMAINING GAP:** the dig drop currently lives in the C++ placement path with an explicit "lost" log when the player inventory is full (F01). Moving it inside the typed drained-batch boundary (no out-of-batch "lost" log) is a separate F01/placement increment — tracked, not silent. |
| **F08 reconcile / migration** | journal replay + snapshot restore | `factory_persistence_recover` / `finish_prepared` | recovery replays the committed batch delta once (`note_intents_completed`, `restore_persistence_sections`); the prepared-record hash + store preimages gate it (CAS) |
| **F16 ore inspection / visual stages** | (F16-owned, later wave) | (F16-owned) | F16 registers its own mutation rows when it lands — not part of WP2 |

## Fixes landed in this WP (the gaps the rows expose)

1. **Power/fluid registration generation owner** (`sim/mod.rs`): `add_power_node`,
   `remove_power_node`, `add_fluid_node`, `remove_fluid_node` now `bump_generation()`
   (a no-op removal does not). Locked by `power_fluid_registration_bumps_generation`.
   Before this fix, placing/removing a power node or fluid node could leave an
   in-flight tick's stale `has_power` snapshot applied over the new grid.
2. **Belt/chest transfer generation owner** (increment 1.2): the drained batch
   (`OP_KIND_TRANSFER`) is the single mutation boundary; `applyInventory`'s
   silent "lost"/"mismatch" C++ game rules are deleted.
3. **Accepted-submit boundary** (increment 2.2): `OP_KIND_FORMSPEC_SUBMIT` routes
   accepted recipe/config submits through prepare→commit; a refused submit has no
   journal record and no generation bump.
4. **`_locked` mirror reconciliation** (increment 2.1): `factory_sync_machine_inventories_locked`
   is the canonical guarded name for the commit-scope mirror reconciliation.

## Verification

- `power_fluid_registration_bumps_generation` (Rust): every power/fluid
  registration bumps; a no-op removal does not.
- The transfer batch conservation tests (`transfer_batch_*`, Rust FFI): every
  transfer reports an ACTUAL result; conservation holds under full/partial/
  missing-destination cases.
- `write_transaction_invalid_handles_fail` / `write_transaction_cross_thread_locked_call_fails`
  / `poisoned_sim_lock_fails_fast` (Rust FFI): the guard discipline fails closed.
- Full gates: `cargo fmt/build --all-targets/clippy/test/audit` (zero warnings) +
  `factuantiserver --run-tests` (`[factuanti]` + `[factuanti_e2e]` + full suite).