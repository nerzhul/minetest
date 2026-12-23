# Phase 6b — Remaining Deposit and Purification Work

**Status:** IN PROGRESS  
**Scope:** only missing behavior, integration fixes and acceptance tests. Implemented ore
registration, purity grades, raw variants, purification ratios and gangue recipes are not
repeated here. Sparse item ID mapping and boiler placement are tracked in Phase 6.

**Implementation authority:** roadmap F03/F04/F07/F15/F16/F22/F23 and the detailed guides
`factuanti-11a-implementation-foundation.md`, `factuanti-11b-implementation-content.md` and
`factuanti-11c-implementation-world-systems.md` supersede the alternatives below. In
particular, F07 owns the single deposit counter and conservative digging, F15 owns real
mapgen/strata, F16 owns presentation and F23 owns the scanner. This phase file retains the
acceptance checklist, not a second implementation design.

## P0 — Deposit correctness

### 6b.1 Single authority for remaining ore

Each miner currently keeps its own `miner_ore_remaining`, while C++ also decrements the shared
node metadata. Two miners on one deposit can therefore duplicate ore after the metadata reaches
zero.

Required outcome:

- Use one native-metadata storage-of-record remaining counter per deposit position and one
  Rust-owned extraction rule path. Rust holds derived caches only; a thin adapter applies atomic
  compare-and-swap operations and returns actual results, with no independent C++ decrement rule
  or second authoritative counter in the Rust snapshot/journal; bounded transient journal images
  are recovery data only.
- Clear or stop all attached miners when the deposit becomes stone.
- Test two miners on one deposit, manual removal during extraction, and re-placement of an ore
  node under an existing miner.

References: `factory_rust/src/sim/machine.rs` (`miner_target_item`, `tick_miner`),
`src/factuanti/factory_bridge.cpp` (`applyMinerOreDepletion`, `updateMinerTarget`, `onOreRemoved`).

### 6b.2 Manual digging semantics

The approved rule is conservative manual extraction, not deposit destruction. One manual dig
withdraws exactly one deposit unit (`MANUAL_DIG_UNITS = 1`, tunable content), yields one raw
item of the deposit's purity grade and records discovery with the base resource ID. F07 and
roadmap section 5 own the single counter home, atomic decrement and crash recovery; this phase
does not define a second counter. The ore node remains in place until the counter reaches zero;
only then is it replaced by stone and all attached miners are cleared.

If the player inventory cannot accept the complete yield, refuse the dig before any mutation:
send a chat notice, keep the node and metadata unchanged and correct the client prediction.
Never drop a leftover on the ground and never decrement first.

Add tests for full-inventory refusal, partial extraction, exhaustion, interleaving with a
drill, and discovery through every purity grade.

Reference: `src/factuanti/factory_bridge.cpp` (`digFactuantiNode`); detailed steps: F07 in
guide 11a.

### 6b.3 Count-aware output capacity

Dirty WIP adds registry-based `stack_limit()` and count-aware output reservation, plus direct Rust
tests for full outputs and a two-output purifier recipe. The 71/71 Rust suite and the general
26-case C++ suite pass, but the new full-output cases are direct Rust tests: the real C++
inventory/bridge path and cycle-completion revalidation for these capacity edges have not been
integration-tested here. Treat this as present-to-verify WIP, not as a reason to recreate the change.

Required outcome:

- Verify and finish using the item registry's real stack limit consistently in Rust and C++.
- Reserve capacity for every input-independent output both before starting and when completing a
  cycle; revalidate under the F08 batch lock so a concurrent native edit cannot invalidate it.
- Keep the nearly full concentrate and gangue tests, including a recipe with two outputs, and add
  real bridge/stock-client coverage.
- Ensure no input is consumed and no output is truncated when capacity is insufficient.

Reference: `factory_rust/src/sim/machine.rs` (`MAX_STACK_SIZE`, `find_output_slot`,
`tick_process`).

## P1 — Discovery, UI and visual state

### 6b.4 Discovery through drills

Manual digging reports the base resource to the milestone system; drill extraction does not.
F07 wires every successful drill grant into discovery using the base resource ID rather than
the raw grade ID, through the same `OreIdentity` resolver as manual digging and the scanner.
A denied grant or exhausted deposit reports nothing. Test a drill-only coal start.

References: `src/factuanti/factory_bridge.cpp` (`applyCycleComplete`,
`applyMinerOreDepletion`, `noteOreMined`), `factory_rust/src/ffi.rs`
(`factory_note_ore_mined`), `factory_rust/src/sim/mod.rs` (`note_ore_mined`,
`check_milestones`).

### 6b.5 Expose purity and remaining amount

Ore nodes currently have no formspec and no UI reads `ore_purity` or `ore_remaining`.

The approved UI has two consumers of the same server-side values:

- F16 adds a right-click deposit formspec with resource, purity, remaining/max and estimated
  cycles, using the shared `OreIdentity` resolver for base and depletion-stage nodes.
- F23 adds the bounded geological scanner item and `/factuanti_scan` command for nearby
  deposits. Scanning is read-only and never initializes or writes deposit metadata.

Keep the authoritative values server-side. Absent required fields remain explicitly
`Uninitialized` for read-only scanners and mirror rebuilds, which report no authoritative amount and
never write them; initialized zero is valid exhaustion, while partial or contradictory present
fields are corrupt rather than absent.
The first approved normal inspection (F16) or extraction (drill/manual dig) initializes purity,
max and remaining from deterministic content, world seed and position inside the locked F08 batch.
Inspection initializes without decrement; extraction initializes and decrements in the same atomic
postimage. Concurrent first users revalidate the native hash so exactly one initialization succeeds.
Test first inspection, first drill/manual extraction, two miners on absent metadata, read-only
scanner behavior and values changing after extraction.

### 6b.6 Depletion and resource presentation

- Implement the visual stages with exact boundaries: full when remaining/max > 66%, medium when
  33% < ratio <= 66%, low when 0 < ratio <= 33%, then stone at zero, using ordinary node
  variants/texture changes.
- Validate the already-present untracked `factuanti_item_gangue.png` through the engine
  decoder and a stock-client render; do not add a duplicate texture or report it as missing.
- Implement the approved uranium glow with `light_source = 5` on the base/full and medium/low
  variants; final stone keeps normal zero light. It is currently `light_source = 0`.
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

References: `src/test/test_factuanti.cpp` (`registerOreDeposits` TEST_CASE),
`src/mapgen/mapgen_flat.cpp` (`MapgenFlat::makeChunk`, `placeAllOres`),
`src/factuanti/ore_registration.cpp` (`registerOreDeposits`).

### 6b.8 Terrain and deposit shapes

- `flat` remains the deterministic test mapgen, not the production exploration experience.
  F15 owns the richer Rust biome/terrain definitions, with only stock-engine registration
  adapters in C++, and its real emerge tests.
- Implement limestone as horizontal strata with suitable noise/ore-sheet parameters; scatter is
  no longer an open alternative.
- Existing chunks do not retroactively receive newly registered ores or biomes. F15 documents
  and tests the test-world regeneration procedure; no silent migration or duplicate deposit is
  implied.
- F22 defines the productive gangue uses (concrete aggregate, gravel, foundations and
  all-or-nothing landfill), and F20/F21 define the separate finite oil-lake path.

## Exit criteria for the remaining Phase 6b work

- [ ] Two miners cannot duplicate a shared deposit, and all miners stop when it is exhausted.
- [ ] Manual digging follows the documented conservation rule.
- [ ] Full and nearly full output stacks never destroy input or truncate output.
- [ ] A drill-only player can discover coal and see its purity and remaining amount.
- [ ] Depletion visuals and the final stone transition work with a stock client.
- [ ] Gangue and uranium presentation match the documented art direction.
- [ ] A real emerge test verifies ore placement, depths and deterministic purity.
- [ ] Limestone strata and the documented existing-world regeneration behavior are tested.
- [ ] Scanner results are bounded and read-only; gangue terrain engineering conserves items.
