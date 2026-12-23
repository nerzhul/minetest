# Phase 6b — Remaining Deposit and Purification Work

**Status:** IN PROGRESS  
**Scope:** only missing behavior, integration fixes and acceptance tests. Implemented ore
registration, purity grades, raw variants, purification ratios and gangue recipes are not
repeated here. Sparse item ID mapping and boiler placement are tracked in Phase 6.

## P0 — Deposit correctness

### 6b.1 Single authority for remaining ore

Each miner currently keeps its own `miner_ore_remaining`, while C++ also decrements the shared
node metadata. Two miners on one deposit can therefore duplicate ore after the metadata reaches
zero.

Required outcome:

- Use one authoritative remaining counter per deposit position, or re-read/invalidate every
  attached miner when the shared deposit changes.
- Clear or stop all attached miners when the deposit becomes stone.
- Test two miners on one deposit, manual removal during extraction, and re-placement of an ore
  node under an existing miner.

References: `factory_rust/src/sim/machine.rs:89-100,356-400`,
`src/factuanti/factory_bridge.cpp:365-410,493-556`.

### 6b.2 Manual digging semantics

One manual dig currently removes the node and all of its metadata while yielding one raw item.
Define the intended rule explicitly:

- If manual digging is only a discovery action, prevent it from being an efficient way to
  destroy or duplicate a deposit and document the behavior.
- If manual extraction is intended, decrement the shared remaining amount and preserve the
  deposit until it is actually exhausted.

Add tests for the chosen rule and for discovery through every purity grade.

Reference: `src/factuanti/factory_bridge.cpp:761-850`.

### 6b.3 Count-aware output capacity

`MAX_STACK_SIZE` is 99 in Rust while item definitions allow 999. Output validation checks for a
slot, not enough room for the complete output count, and production saturates the stack.

Required outcome:

- Use the item registry's real stack limit consistently in Rust and C++.
- Reserve capacity for every input-independent output before starting or completing a cycle.
- Test nearly full concentrate and gangue stacks, including a recipe with two outputs.
- Ensure no input is consumed and no output is truncated when capacity is insufficient.

Reference: `factory_rust/src/sim/machine.rs:105-108,227-303`.

## P1 — Discovery, UI and visual state

### 6b.4 Discovery through drills

Manual digging reports the base resource to the milestone system; drill extraction does not.
Wire drill production into discovery if drills are intended to unlock progression, using the
base resource ID rather than the raw grade ID. Test a drill-only coal start.

References: `src/factuanti/factory_bridge.cpp:840-843`,
`factory_rust/src/ffi.rs:1307`, `factory_rust/src/sim/mod.rs:661-710`.

### 6b.5 Expose purity and remaining amount

Ore nodes currently have no formspec and no UI reads `ore_purity` or `ore_remaining`.

Implement a stock-client-compatible display, for example:

- a right-click deposit formspec with resource, purity, remaining/max and estimated cycles; or
- a scanner item/command that reports nearby deposits through formspec, HUD or chat.

Keep the authoritative values server-side. Add a test for lazy metadata initialization and for
values changing after extraction.

### 6b.6 Depletion and resource presentation

- Implement the planned visual stages above 66%, 33–66%, 1–33%, then stone at zero, using
  ordinary node variants/texture changes.
- Add the missing `factuanti_item_gangue.png` or point the item to an existing intentional
  texture.
- Implement the uranium glow or remove it from the target description. It is currently
  `light_source = 0`.
- Verify the changes through normal map-block update packets with a stock client.

## P1 — Mapgen acceptance and content decisions

### 6b.7 Real generation test

The current C++ test checks OreManager registration, not generated chunks. `MapgenFlat` does
call `placeAllOres` when `MG_ORES` is enabled, but this path needs an acceptance test.

Required outcome:

- Emerge a real chunk with the registered OreManager and assert that representative ores appear
  within their configured depth ranges.
- Generate the same seed twice and compare ore positions and purity.
- Verify that `factuanti:stone` is the actual `c_wherein` terrain node in the test world.

References: `src/test/test_factuanti.cpp:899-934`,
`src/mapgen/mapgen_flat.cpp:244-246`, `src/factuanti/ore_registration.cpp`.

### 6b.8 Terrain and deposit shapes

- Choose and document whether `flat` remains a test-only mapgen or a supported game mapgen.
  It is not itself proof that ores are missing, but it does not provide the intended exploration
  experience.
- Implement limestone as horizontal strata with suitable noise/ore-sheet parameters, or update
  the target design to scatter.
- Document that existing chunks do not retroactively receive newly registered ores and define
  the test-world regeneration or migration procedure.

## Exit criteria for the remaining Phase 6b work

- [ ] Two miners cannot duplicate a shared deposit, and all miners stop when it is exhausted.
- [ ] Manual digging follows the documented conservation rule.
- [ ] Full and nearly full output stacks never destroy input or truncate output.
- [ ] A drill-only player can discover coal and see its purity and remaining amount.
- [ ] Depletion visuals and the final stone transition work with a stock client.
- [ ] Gangue and uranium presentation match the documented art direction.
- [ ] A real emerge test verifies ore placement, depths and deterministic purity.
- [ ] Limestone shape and existing-world migration behavior are explicitly decided and tested.
