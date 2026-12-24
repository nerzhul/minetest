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

**Rust-first ore migration (F07 steps 1–3, landed):** the deposit *content and rules* now live
in Rust `factory_rust/src/content/ores.rs` — the eight deposit definitions, the deterministic
purity hash (a byte-for-byte port of the former C++ algorithm, verified by known-answer vectors
extracted from the real C++ code), the raw-item mapping and the conservative manual-dig planner.
C++ `ore_registration.cpp` is reduced to a thin native-storage adapter: it registers the Rust
definitions with the stock `OreManager`, reads/writes the node metadata counter and applies the
Rust-computed plans through the `factory_ore_*` / `factory_register_ore_deposits` FFI. The former
C++ `ORE_DEPOSITS`/`ORE_RAW_ITEMS` tables, `computeOrePurity`, `oreNameToRawItemName` and the
manual-dig planner are gone from C++; `isOreNodeName`/`computeOrePurity`/`oreNameToRawItemName`
remain only as thin delegating wrappers. The full F07 `OreIdentity` resolver (base + visual-stage
nodes, scanner queries) is a later step — the prefix classification is preserved for now.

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

**Status:** the native-metadata counter is already the storage-of-record and the C++ adapter is
the only native decrementer for drills. This increment added exhaustion clearing and discovery:
`applyMinerOreDepletion` now clears the drill target when the deposit reaches stone (so the
derived mirror stops at zero and cannot keep producing), and manual digging re-syncs any drill
above the deposit it depletes (preventing a drill from over-extracting a hand-mined deposit).
The remaining work is the full F07 target: remove the Rust per-miner authoritative decrement
(derived cache only), add the locked batch/CAS boundary (F04) and the journal (F08), and the
shared `OreIdentity` resolver. The atomic CAS / batch-journal machinery cannot land before
F04/F08; the conservation rules, exhaustion clearing and discovery land now.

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

**Status (this increment):** conservative manual digging is implemented. `planOreManualDig`
(`ore_registration.cpp`) is the pure, unit-tested decision rule (one `MANUAL_DIG_UNITS` unit per
dig, node kept until zero, full-inventory refusal before mutation); `digFactuantiNode`
(`factory_bridge.cpp`) applies it, gives the raw grade item, records discovery with the base
resource id, replaces the node with stone at zero, re-syncs any drill above, and the dig packet
handler sends the `Inventory full — ore deposit left unchanged.` system chat plus an inventory
resync on refusal. Covered by the `planOreManualDig` Catch2 case. Remaining: the locked
batch/CAS preflight (F04/F08) and the stock-client integration scenario (F09).

Reference: `src/factuanti/factory_bridge.cpp` (`digFactuantiNode`); detailed steps: F07 in
guide 11a.

### 6b.3 Count-aware output capacity

Registry-based `stack_limit()` and count-aware output reservation
(`find_output_slot`, `produce_to_output`, multi-output `reserved`) are committed and covered by
direct Rust tests (`purifier_count_aware_no_truncation`, `furnace_output_full_state`,
`purifier_output_full_preserves_input`).

**Status (this increment):** the unknown-id `MAX_STACK_SIZE = 99` fallback is **removed**.
`stack_limit()` now returns the registry ceiling, or `0` (reject) for an id the content never
registered — never a fabricated limit (F03 §5). The belt→machine input merge
(`insert_into_machine_input`) and `machine_put_input` use the same registry ceiling and reject
unknown ids (fail closed). A regression guard (`all_recipe_items_are_registered`) proves every
recipe slot references a registered item, which is what makes the fallback removal safe. Covered
by `stack_limit_unknown_id_is_zero`, `machine_put_input_rejects_unknown_id`,
`belt_merge_uses_registry_limit_not_hardcoded_99`. Remaining: the F08 batch-lock revalidation of
the reservation and the real bridge/stock-client integration coverage (F09).

Required outcome:

- ~~Remove the unknown-id `MAX_STACK_SIZE` fallback; every limit must come from the F03 unified
  registry (F03/F04 done criteria).~~ **Done** (this increment).
- Reserve capacity for every input-independent output both before starting and when completing a
  cycle; revalidate under the F08 batch lock so a concurrent native edit cannot invalidate it.
  (Reservation landed; the F08 batch-lock revalidation remains.)
- Keep the nearly full concentrate and gangue tests, including a recipe with two outputs, and add
  real bridge/stock-client coverage.
- Ensure no input is consumed and no output is truncated when capacity is insufficient.

Reference: `factory_rust/src/sim/machine.rs` (`stack_limit`, `find_output_slot`, `tick_process`),
`factory_rust/src/sim/belt.rs` (`insert_into_machine_input`), `factory_rust/src/sim/mod.rs`
(`machine_put_input`).

## P1 — Discovery, UI and visual state

### 6b.4 Discovery through drills

Manual digging reports the base resource to the milestone system; drill extraction does not.
F07 wires every successful drill grant into discovery using the base resource ID rather than
the raw grade ID, through the same `OreIdentity` resolver as manual digging and the scanner.
A denied grant or exhausted deposit reports nothing. Test a drill-only coal start.

**Status (this increment):** implemented. `applyMinerOreDepletion`
(`factory_bridge.cpp`) now records discovery with the deposit's base resource id on every
successful drill extraction (idempotent `noteOreMined`, so the milestone fires once), and never
on refusal or the exhausted deposit. The Rust-side contracts it composes
(`factory_note_ore_mined` → DiscoverOre milestone, `factory_set_miner_target(...,0,0,0)` →
miner stop) are already covered by the executed FFI tests. Remaining: the drill-only coal-start
stock-client scenario (F09) and the shared `OreIdentity` resolver (F07 full target).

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
`Uninitialized` for read-only scanners and mirror rebuilds, which report no authoritative amount
and never write them; initialized zero is valid exhaustion, while partial or contradictory present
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
- Validate the committed `factuanti_item_gangue.png` through the engine decoder and a
  stock-client render; do not add a duplicate texture or report it as missing.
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

- [x] Registry-based `stack_limit()` and count-aware output reservation are committed with
      direct Rust tests for full outputs and a two-output purifier recipe.
- [x] Manual digging follows the documented conservation rule: `planOreManualDig` extracts
      exactly one unit, keeps the node until zero and refuses a full-inventory yield before any
      mutation; `digFactuantiNode` applies it, gives the raw grade, records discovery by base
      resource id, replaces the node with stone at zero and re-syncs any drill above. Unit-tested
      by the `planOreManualDig` Catch2 case. (Locked batch/CAS preflight: F04/F08; stock-client
      scenario: F09.)
- [ ] Drill discovery is wired and unit-contract-tested but not yet stock-client accepted:
      `applyMinerOreDepletion` records discovery with the base resource id on every successful
      extraction (the `factory_note_ore_mined` → DiscoverOre contract is already covered by the
      executed FFI tests) and clears the drill when the deposit becomes stone. The drill-only
      coal-start player scenario and the purity/remaining display (6b.5) land with F09/F16.
- [ ] Two miners cannot duplicate a shared deposit, and all miners stop when it is exhausted
      (exhaustion clearing landed; the shared-counter / CAS model and the two-miner test land
      with F04/F07 full target).
- [x] The unknown-id stack-limit fallback is removed: `stack_limit()` returns the registry
      ceiling or 0 (reject), the belt merge and `machine_put_input` use it and reject unknown ids,
      and `all_recipe_items_are_registered` guards the precondition (Rust tests landed).
- [ ] Full and nearly full output stacks never destroy input or truncate output through the
      real bridge/stock-client path (F09); the F08 batch-lock revalidation of the reservation
      remains.
- [ ] A drill-only player can see its purity and remaining amount (6b.5 UI).
- [ ] Depletion visuals and the final stone transition work with a stock client (6b.6/F16).
- [ ] Gangue and uranium presentation match the documented art direction (6b.6/F16).
- [ ] A real emerge test verifies ore placement, depths and deterministic purity (6b.7/F15).
- [ ] Limestone strata and the documented existing-world regeneration behavior are tested
      (6b.8/F15).
- [ ] Scanner results are bounded and read-only; gangue terrain engineering conserves items
      (F23/F22).