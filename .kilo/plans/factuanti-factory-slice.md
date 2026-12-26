# Factuanti — Factory-slice plan (testable production loop)

**Status:** PROPOSED — for review. Not started.
**Goal:** reach a state where a player can run a server (v6 world) and test a
**factory slice** end-to-end: place machines, power them, feed inputs, observe
authoritative production, with conservation holding.

This plan unblocks the factory *production chain*. The world/mapgen, node
content, placement+prediction, formspecs, persistence core and the Tier-2 test
harness are already landed; what is missing is the part that makes machines
actually *produce* in a way the client observes and the journal persists.

---

## 1. Current state

**Works (landed):**
- v6 test world (`util/factuanti_testworld.sh` + `make factuanti-testworld`),
  throwaway, no junk; `lava_source`/`cobble` nodes + mapgen aliases.
- Node content registered natively (Rust): machines, belts, power, fluids,
  logistics, ores, terrain.
- F01 native placement + prediction (live-server gate landed).
- F02 formspec/command security + the typed Rust pre-apply veto.
- F08 persistence core (journal, snapshot, §6.1 recovery, crash-point suite).
- Tier-2 stock-protocol harness (`bin/factuanti_e2e_driver`): handshake, SRP,
  join, place, inventory actions, formspec open/submit, nodemeta observation.

**Blocked — the production chain.** A machine placed + fed + powered does not
complete an *observable, persisted* cycle. Three defects root this (below).

---

## 2. The three blockers (root cause → fix)

### B1 — Generator fuel is never persisted (F05)  ·  design-sensitive

**Root cause.** `FactorySim::update_coal_generators`
(`factory_rust/src/sim/mod.rs:786`) consumes fuel from the Rust machine mirror
every tick (`consume_fuel`) and produces EU, but emits **no delta/hint**. The
C++ adapter applies item moves **only through the drained batch** —
`DTP_INVENTORY_TAKE`/`PUT`/`MINER_EXTRACT_RESERVED` are explicit no-ops
(`src/factuanti/factory_bridge.cpp:254`, "the C++ adapter applies NO item-move
game rules"). So the native nodemeta fuel inventory never decreases; the ~2 Hz
native→Rust sync (`sync_machine_inventories`) then rolls the Rust mirror back to
the (unchanged) native state. Net effect: the generator has effectively infinite
fuel natively, the burn is invisible to the client and is never journaled.

**Fix.** Route the generator's fuel consumption through the same hint→batch
path as production/transfers: when `update_coal_generators` consumes fuel, emit
a typed hint that `runDrainedBatch` turns into a native fuel decrement (the
batch owns the native-wins mutation + the journal record, §6.1). 

**Design constraints (must respect).**
- No double-authority: the F07 deposit lesson — exactly one owner mutates the
  native store; the worker/hint never mirrors the mutation itself.
- The fuel decrement must be field-scoped (only the fuel slot), CAS-revalidated
  against its preimage at commit time, and journaled once.
- Decide the hint shape: reuse `OP_KIND_TRANSFER` (fuel main-list → generator
  input is already a transfer) or add a dedicated `OP_KIND_FUEL_BURN`. Reusing
  TRANSFER is smaller; a dedicated op is clearer. **Recommend TRANSFER** unless
  the per-tick rate needs a distinct path.
- Per-tick burn vs batch: the batch drains hints on the server step; the burn
  must not out-run the batch (cap per-tick consumption to what the batch can
  commit, or coalesce).

### B2 — Machine inventory changes are not observed by the client (F04/F02)

**Symptom.** The Tier-2 cycle driver observed machine input/output lists empty
(`gen_in=0`, `furn_in_ore=0`) even though the inventory moves landed
(player main decreased). So the authoritative machine state never reached the
client.

**Root cause (to confirm during implementation).** Two candidate paths, both
need checking:
1. `TOSERVER_INVENTORY_ACTION` (player drag → machine nodemeta list): the
   engine applies it natively, but machine *inventory-list* nodemeta changes may
   not raise the `TOCLIENT_NODEMETA_CHANGED` broadcast the way ordinary
   nodemeta string fields do.
2. The batch's native apply (`applyWrites`/`applyMetaWrites`,
   `src/factuanti/persistence.cpp`): after a committed cycle writes the output
   list, the nodemeta change may not be broadcast.

**Fix.** Ensure every authoritative machine-inventory mutation (inventory
action AND batch apply) broadcasts the nodemeta change to clients in range, so
the stock client (and the test driver) observe input/output lists. **First step
during implementation: reproduce with the driver + a nodemeta-trace to pin
which of the two paths drops the broadcast**, then fix at that point.

### B3 — `stack_max` mismatch (F03)  ·  simple

**Root cause.** Node-backed items register with `itemdef.stack_max = 99`
hardcoded (`src/factuanti/node_registration.cpp:161`), while the Rust registry
declares per-item limits (`factory_rust/src/content/items.rs`, e.g. 999). The
FFI `ItemDefPod` already carries `stack_max` (`factory_rust/src/types.rs:133`)
and plain items forward it (`node_registration.cpp:210`), but the node path
does not. A 500-coal move into a 1-slot generator input therefore stops at 99.

**Fix.** Make the Rust registry the single source of truth: add `stack_max` to
the Rust `NodeDef`/`NodeDefPod`, populate it from `items.rs`, and forward it in
`nodeRegisterCallback` (replace the hardcoded `99`). Keep the consistency test
(`registry_covers_every_engine_node`) green.

---

## 3. The factory slice (what "test the first third" means here)

A minimal but real production loop, all **mk1 / tier-1** content:

- `factuanti:generator_coal` — burns coal, feeds the power grid.
- `factuanti:furnace_mk1` — smelts `factuanti:iron_ore` → `factuanti:iron_ingot`
  (recipe 0, 60 ticks), needs power + input.
- `factuanti:belt_mk1` + `factuanti:chest` — transport + buffer (optional, for
  the "chest through a belt" row).

**The loop the player tests:** place a generator next to a furnace → feed coal
to the generator, iron ore to the furnace → the generator powers the furnace →
the furnace smelts ore → ingots appear in the furnace output → the player
collects them. Conservation: every input consumed equals an output produced;
nothing vanishes or duplicates.

This is exactly the Tier-2 `cycle` scenario's chain — which should complete
end-to-end (and the F09 rows flip to EXECUTED) once B1–B3 land.

---

## 4. Implementation order

1. **B3 stack_max** (simplest, unblocks capacity moves) — Rust registry →
   NodeDefPod → engine itemdef. Verify: a 500-coal move lands fully.
2. **B2 machine-inventory broadcast** — reproduce with the driver + nodemeta
   trace, pin the dropping path, fix the broadcast. Verify: the cycle driver
   sees `gen_in`/`furn_in`/`furn_out` change.
3. **B1 fuel through the batch** (design-sensitive) — emit the fuel hint, wire
   it into `runDrainedBatch`, respect the §6.1 invariants. Verify: the
   generator's native coal decreases + is journaled; no infinite fuel.
4. **Wire + verify the slice** — the Tier-2 `cycle` scenario completes; the F09
   production rows flip to EXECUTED.

Steps 1–2 are low-risk; step 3 is the careful one (batch/generation semantics).

---

## 5. Verification gates

- `cargo fmt` / `cargo build --all-targets` / `cargo clippy` / `cargo test`
  green (Rust), zero warnings.
- C++: rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + full
  suite green.
- Tier-2 harness (`util/test_factuanti_e2e.sh`): the `cycle` scenario records
  PASS with a completed production cycle (ingots produced, conservation held).
- Manual: `make factuanti-testworld` + connect → place generator+furnace → feed
  → observe production live.

---

## 6. Risks / open questions for review

- **B1 is design-sensitive** (batch/generation ownership, §6.1 invariants, the
  F07 no-double-authority lesson). The hint shape (TRANSFER vs a dedicated
  FUEL_BURN op) and the per-tick-vs-batch rate need a decision — flagged for
  your input before I code it.
- **B2's exact dropping path** is not yet pinned (two candidates) — the first
  implementation step is a reproduction/trace, not a blind fix.
- **Slice content completeness**: is mk1 (generator/furnace/miner/assembler +
  belt/chest) enough for a meaningful "first third", or do you want a specific
  slice (e.g. only generator→furnace→ingot, no belts)?
- **Scope**: B1–B3 are F03/F04/F05 *core* changes (not WP3 harness-only). They
  are the prerequisite for any testable factory, so they are in scope here —
  but confirm you want them landed under this effort vs. tracked as their own
  work packages.