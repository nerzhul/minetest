# Phase 7 — Remaining Hardening and Performance Work

**Status:** PARTIAL  
**Scope:** only remaining work. Existing FFI `catch_unwind` call sites, small benchmarks,
generation guards, output-full handling and network-split tests are not repeated here.

## 7.1 Persistence

Native inventories and ore metadata are saved by Luanti, but Rust machine progress, recipes,
miner targets, belts, logistics, network charge and progression counters are not restored.

### Required state

- Machines: progress, selected recipe, state, power state and miner target/remaining data.
- Belts: direction, speed and items in transit, including raw purity grades.
- Logistics: buffers, sorter filters/mappings and splitter configuration.
- Power: battery charge, generator state and dynamic generator membership.
- Fluids: type, volume, temperature and network membership.
- Progression: completed milestones, discovered resources, built nodes and production totals.
- Phase 6c state when introduced: multiblock validity, rocket stage, fuel and countdown.

### Implementation direction

Use a hybrid approach:

1. Store per-node state in `NodeMetadata` and restore it when a block loads.
2. Store global belts/networks/logistics/progression in a versioned blob such as
   `world/factuanti_sim.dat`.
3. Define save ordering, atomic replacement, format versioning and migration behavior.
4. Rebuild derived network connectivity from restored nodes instead of trusting stale cache IDs.

Acceptance tests must cover restart during a recipe cycle, chunk unload/reload, battery charge,
raw ore grades, sorter configuration and prevention of duplicate milestone messages.

## 7.2 FFI panic strategy and robustness

`ffi.rs` already contains 38 `catch_unwind` sites, but release uses `panic = "abort"`; in that
profile a panic aborts the process instead of being caught.

Required decision and work:

- Either enable unwinding in release so the existing guards can contain Rust panics, or keep
  abort and document/test the actual crash-containment strategy without claiming that
  `catch_unwind` protects release builds.
- Audit every `extern "C"` entry point, including trivial item/count functions and future
  rocket/persistence APIs.
- Test mutex poisoning, invalid handles, invalid buffer capacities and a deliberate Rust panic
  in a test profile.
- Keep the C++ POD mirrors and `static_assert` checks synchronized with every delta change.

Reference: `factory_rust/Cargo.toml:13-22`, `factory_rust/src/ffi.rs`.

## 7.3 Scale benchmarks and optimization

Existing micro-benchmarks do not prove the production target. Measure before optimizing:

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
| Rust memory | < 500 MB |

Profile first, then apply only the optimizations justified by measurements:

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
| 100K+ power nodes | Placement/removal does not freeze the server |
| Multiple miners on one deposit | Shared remaining amount cannot be duplicated |
| Save-format migration | Old worlds load with explicit defaults or a tested migration |

## 7.5 Observability

Add a `FactoryStats` snapshot and `factory_get_stats` FFI covering:

- Machine, belt, logistics, power and fluid node counts.
- Delta queue depth, emitted/applied/dropped deltas and tick duration.
- Async tick backlog and stale-result count.
- Persistence size and last save duration when available.

Expose a read-only `/factuanti_stats` command through the existing server chat-command path and
log periodic summaries. No client modification is needed.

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
- [ ] The scale targets are measured with reproducible benchmarks.
- [ ] Stats are available through FFI, logs and `/factuanti_stats`.
- [ ] The 72-hour soak test passes without corruption, crash or unbounded resource growth.
