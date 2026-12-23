# Phase 7 — Remaining Hardening and Performance Work

**Status:** PARTIAL  
**Scope:** only remaining work. Existing FFI `catch_unwind` call sites, small benchmarks,
generation guards, output-full handling and network-split tests are not repeated here.

**Implementation authority:** `factuanti-11-approved-roadmap.md` and guides 11a/11b/11c own
the detailed implementation. F08 (guide 11a) owns persistence and recovery, F02 owns formspec
hardening, and F17 (guide 11b) owns stats/HUD/admin commands. This phase retains the release,
scale and soak acceptance work without creating parallel designs.

## 7.1 Persistence

Roadmap section 5 and F08 own the normative storage homes and write-ahead batch-journal algorithm.
Do not implement a variant here. In summary:

- Engine map/player saves are the storage-of-record for map nodes, player inventories,
  machine/chest native inventories, chest config and finite ore/oil metadata counters. Rust owns
  the game rules and derived mirrors, not a second counter or inventory authority.
- The Rust snapshot plus committed journal deltas own machine progress, belts and physical
  sorter/merger/splitter buffers in transit, power/fluid simulation, progression, statistics,
  weather override, reactor/rocket state and `next_intent_id`. Physical logistics configuration
  remains native nodemeta.
- Derived connectivity, network IDs, mirror caches and adapter high-water marks are rebuilt.

### Implementation direction

1. Rust writes the versioned, checksummed save directly. Production uses
   `<world>/factuanti_sim.dat` (current 32 MiB-capped snapshot plus one backup) and
   `<world>/factuanti_journal.log` (16 MiB-capped append-only prepared/commit records); a
   single-file rewrite layout is acceptable only for correctness bring-up with equivalent bounds.
2. Each production/extraction/transfer batch follows roadmap section 5 exactly: skip a baseline
   flush only when the live canonical hash equals the recorded durable hash, otherwise flush and
   verify it; dry-run under lock; durably write `prepared` with canonical preimage/postimage
   hashes before mutation; apply field-scoped postimages and durably save them in one grouped
   transaction per database (map blocks separately from player stores); then durably write the
   `committed` record. Cross-database atomicity is not assumed; mixed-store recovery handles it.
   The 256-operation cap is for correctness tests; production tuning keeps each prepared record
   plus commit marker within 8 MiB and uses a 50 ms group window collected outside the locks.
   Milestone, admin and shutdown close immediately. Checkpoints occur at least every 60 seconds
   and synchronously between batches when total journal bytes reach 8 MiB, before the next prepare;
   `next_intent_id` is included in every committed batch.
3. Ordinary recovery uses native-wins for every native-stored data class and the latest valid
   snapshot plus committed journal deltas for Rust-only state. A prepared interrupted batch is
   rolled forward idempotently only after each durable store matches its recorded preimage or
   postimage; mixed stores are completed individually and any other hash quarantines the world. A
   valid committed record never rolls newer native state back. A backup is used only when its
   recorded native baseline still matches durable native stores and no newer valid committed
   delta exists; otherwise quarantine read-only. Compaction/truncation occurs only after the new
   snapshot is durable. Ambiguous mismatches are never clamped or silently reset.
4. Define format migration explicitly; every stateful feature adds its section and crash tests in
   the same change.

Acceptance tests must cover restart during a recipe cycle, chunk unload/reload, battery charge,
raw ore grades, sorter configuration, native/Rust divergence, crashes after the baseline flush,
after prepare, during each native save, before/after commit, during checkpoint/truncation and
during recovery itself, corrupt primary/backup and prevention of duplicate items or milestone
messages. Exact steps: F08 in guide 11a and roadmap section 5.

## 7.2 FFI panic strategy and input robustness

`ffi.rs` already contains 38 `catch_unwind` sites, but release uses `panic = "abort"`; in that
profile a panic aborts the process instead of being caught.

F02 owns formspec distance/privilege revalidation, session tracking and client-announced
`formspec_version` handling, including its hostile tests. Do not implement a second formspec
security path here.

Required work:

- Enable `panic = "unwind"` in release so the existing guards can contain Rust panics. Audit and
  test every boundary; never claim that `catch_unwind` contains panics while release uses abort.
- Audit every `extern "C"` entry point, including trivial item/count functions and future
  rocket/persistence APIs.
- Wrap the rayon worker body in `catch_unwind` and an RAII guard that always resets
  `tick_in_progress` and tick permits on every exit path.
- Test mutex poisoning, invalid handles, invalid buffer capacities, a deliberate FFI panic and a
  deliberate worker panic; prove that the next tick is accepted after worker unwinding.
- While an FFI adapter remains, keep its C++ POD mirrors and `static_assert` checks synchronized;
  when Rust replaces the path, remove the obsolete mirror/FFI instead of preserving dead ABI.
- Run F02's hostile tests for stale form names, submission after walking away or teleporting,
  oversized fields and forged recipe/configuration values as part of release acceptance.

References: `factory_rust/Cargo.toml:13-22`, `factory_rust/src/ffi.rs`,
`src/network/serverpackethandler.cpp` (`handleCommand_InventoryFields`).

## 7.3 Scale benchmarks and optimization

Existing micro-benchmarks do not prove the production target. Measure batched adapter latency at
representative scale in waves 0/1 and after each batching change, not only in wave 5. Measure
before optimizing:

| Metric | Target |
|---|---:|
| Active machines | 50,000 |
| Active belts | 20,000 |
| Power nodes | 5,000 |
| Fluid nodes | 2,000 |
| Connected players | 10 |
| Server TPS | 20 |
| Rust tick | < 20 ms |
| C++ delta application | < 10 ms |
| Durable batch commits under continuous load | <= 20/s with 50 ms grouping |
| Ordinary durable batch latency | p95 < 10 ms |
| Scheduled checkpoint/compaction | p95 < 50 ms; no persistence-induced tick > 50 ms |
| Factuanti snapshot / journal | <= 32 MiB each snapshot / <= 16 MiB journal; checkpoint at 8 MiB total journal bytes |
| Rust memory | < 500 MB |

Profile first, then apply only the optimizations justified by measurements. The append-only
journal, per-database grouped engine save transactions and already-durable baseline skip are
required production work before scale acceptance, not optional micro-optimizations. Publish actual native-touching
operation rates and active-machine fractions; the theoretical 50K-machine/20-tick upper rate is
50,000 cycles/s and must not be hidden by an unmeasured average.

- SoA or indexed storage for cache locality.
- Chunk-batched deltas and suppression of progress deltas for unobserved machines.
- Reduced tick rate for unloaded or remote chunks, with explicit catch-up rules.
- Incremental connectivity for power and fluid networks instead of full BFS reconstruction.

Publish benchmark commands, world configuration and results so changes are comparable.

## 7.4 Remaining edge-case acceptance

| Case | Required behavior |
|---|---|
| Crash during a tick or save | Restart restores a consistent, versioned state |
| Disconnect with a formspec open | No crash, stale refresh or leaked tracking entry |
| Chunk unload with active machines | State is saved before unload and restored on load |
| Belt loop | Detection without unbounded queue growth or server freeze |
| 100K+ power nodes (beyond-target stress case) | Placement/removal remains bounded and does not freeze the server; report separately from the 5K target |
| Multiple miners on one deposit | Shared remaining amount cannot be duplicated |
| Save-format migration | Old worlds load through a tested migration; unsupported/corrupt state follows backup/quarantine recovery, never silent defaults or clamping |

## 7.5 Observability

F17 owns the detailed `FactoryStats` snapshot, `factory_get_stats` FFI, bounded HUD alerts and
command implementations. The statistics cover:

- Machine, belt, logistics, power and fluid node counts.
- Delta queue depth, emitted/applied/dropped deltas and tick duration.
- Async tick backlog and stale-result count.
- Persistence size and last save duration when available.

Expose read-only `/factuanti_stats` through the existing native server chat-command path behind
`factuanti_admin`, and log periodic bounded summaries. F10 owns tech, F23 owns scan (which also
requires the scanner item), F24 owns logistics diagnostics and F25 owns weather; F17 owns only
stats/give/teleport. This avoids an F10/F17 dependency cycle. No client modification or second
authorization database is needed.

## 7.6 Soak test

Run the target world for 72 hours with automated placement/removal, production, chunk unload,
player disconnects and periodic restarts.

- [ ] TPS remains at least 18 on average.
- [ ] Memory and delta queues remain bounded.
- [ ] No save corruption, duplicated items or duplicated milestones occur.
- [ ] Restored machines, belts, networks and progression match the pre-restart state.
- [ ] Stock clients can connect and play throughout the test.

## Exit criteria for the remaining Phase 7 work

- [ ] All required simulation state survives restart and chunk reload.
- [ ] The release panic strategy is explicit, documented and tested.
- [ ] Formspec submissions revalidate distance/privileges and reject the hostile test cases.
- [ ] The scale targets are measured with reproducible benchmarks.
- [ ] Stats are available through FFI, logs and privilege-checked `/factuanti_stats`.
- [ ] The 72-hour soak test passes without corruption, crash or unbounded resource growth.
