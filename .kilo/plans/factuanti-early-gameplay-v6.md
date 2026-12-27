# Factuanti — Early-game slice: detailed remaining-work plan

**Status:** increments 0–3 LANDED (commit `0180bf249`) + the forest/tools wave (`dfb698403`)
+ the water wave (`ef4ef4af8`). The loop is content-complete and Tier-2-proven
(`survival_bootstrap` / `survival_automation`); `games/factuanti/SURVIVAL.md` is the
click-by-click guide. **This file is the single remaining-work list for the slice: one
acceptance increment (the human run) + four follow-ups + one open design decision.**
Uncommitted work in the tree: the **pastel texture wave** (all 108 textures regenerated at
32×32, see §9), **Follow-up A** (craft multiset collisions, see §2 — DONE, uncommitted),
the **stone gate** (§11 — DONE, uncommitted) and **Follow-up D** (driver wood-settle
accounting, §10 — landed and E2E-confirmed).

**Scope rule:** nothing here touches the stock client, the protocol, or Lua (11a F01/F09
rule). Deep progression (steam → rocket, WP7–WP9) and F11 recipe capacity are out of scope.

---

## 1. Increment 4 — Tier-3 human run (the acceptance)

The only remaining *acceptance* work: a human plays the shipped loop on a stock client.

**Steps:**
1. `make -j"$(nproc)"`, then `make factuanti-testworld` (fresh v6 world, port 30000).
2. Connect the stock client: `bin/factuanti --address 127.0.0.1 --port 30000 --name <player>`.
3. Play SURVIVAL.md §2 milestones M1–M5 (= §7 checklist stages 0–5): spawn → chop wood →
   craft the wooden pickaxe (3 wood) → mine coal/iron (ore gate) → craft the Tier-1
   bootstrap (27 stone) → generator → purifier → furnace → iron ingot → stretch: miner +
   belt → chest.
4. Stop the server with **Ctrl-C and let the shutdown complete** (see follow-up C for why).
5. Record the run: build/commit hash, world seed, session log, and any friction observed.

**Done:** stages 0–5 of SURVIVAL.md §7 played end-to-end without `/give`, creative, or
direct FFI; the run is recorded; every friction either fixed forward (§2) or filed as a
new follow-up in this file.

**Friction handling (fix-forward, do not revert):**

| Friction observed | Likely area | Action |
|---|---|---|
| Cannot find ore | No surface starter deposit (§5) | Note it; prospecting descent is the shipped design |
| World quarantined read-only on next boot | Unclean shutdown | Follow-up C; restart fresh, stop cleanly |
| A craft refuses / gives the wrong output | Craft multiset collision | Follow-up A |
| Machine/belt stacks capped at 99 | B3 `stack_max` | Follow-up B |
| Anything else | — | Reproduce with the Tier-2 driver first, then fix forward |

---

## 2. Follow-up A — craft input-multiset collisions (WP5-era recipes) — **DONE (uncommitted)**

**Problem:** the engine resolves shapeless crafts by LAST registration on a tie
(`src/craftdef.cpp:1044` `getCraftResult`), so two recipes sharing an input multiset make
the earlier one uncraftable. Two collision groups remained in
`factory_rust/src/content/crafts.rs`:
- `mixer` and `wind_turbine` both = `iron_plate ×3 + gear ×3 + circuit_board ×2`;
- `sorter`, `merger`, `splitter` all = `iron_plate ×2 + gear ×2 + circuit_board ×1`.

The existing test `early_game_recipes_have_unique_input_multisets` (crafts.rs:316) only
covered the 12 early-game recipes, so these collisions passed silently. These are tier-2
machines (gated behind M1): **not blocking the early game**, but they must be fixed before
the WP5/WP6 waves rely on them.

**Landed:**
1. The uniqueness test is now `all_crafts_have_unique_input_multisets` and walks the FULL
   craft table (it failed on `wind_turbine collides with mixer` before the fix — the
   reproduction).
2. Recipes retuned to unique multisets (Tier-1 bootstrap and the early-game set untouched,
   every recipe still ≤ 9 grid slots and registry-resolvable):
   - `wind_turbine`: `iron_plate ×3 + gear ×2 + circuit_board ×2 + wire ×1` (the wire ties
     its generator to the grid; one gear swapped, same 8-slot budget);
   - `merger`: `iron_plate ×3 + gear ×2 + circuit_board ×1` (wider housing);
   - `splitter`: `iron_plate ×2 + gear ×3 + circuit_board ×1` (diverter mechanism);
   - `mixer` and `sorter` keep their original multisets.
3. Gates: `cargo fmt` / `build --all-targets` / `clippy` / `test` (382 green) / `audit`
   clean; `factuanti`, `factuantiserver`, `factuanti_e2e_driver` relink clean.

**Done:** the full-table uniqueness test passes; `all_crafts_validate_and_fit_the_grid`
stays green; no recipe output changes hands on a tie anymore.

---

## 3. Follow-up B — B3 `stack_max` consistency (node-backed items)

**Problem:** node-backed items get a hardcoded `stack_max = 99`
(`src/factuanti/node_registration.cpp:240`, the `ITEM_NODE` path), while plain items take
`pod->stack_max` from the Rust registry (same file :289). The `NodeDefPod` already carries
`stack_max` (`factory_rust/src/nodes.rs:1330`), so the data exists — the node-item path
just ignores it. Does not block the early game (coal/ore/ingots are plain items at 999;
machines are placed one at a time), but belts/pipes/machines-as-items stack at 99
regardless of the registry.

**Steps:**
1. Content decision (user): the per-node `stack_max` source — default every node-backed
   item to 99 (status quo, just removes the hardcode) or set real values in the Rust
   registry (e.g. 999 for belts/pipes).
2. Forward `pod->stack_max` in the node-item registration path (mirror the plain-item
   clamp `std::min<uint32_t>(pod->stack_max, 0xFFFF)`); populate the field from the
   registry per the decision in step 1.
3. Keep `registry_covers_every_engine_node` and the pod-layout static asserts green.

**Done:** no hardcoded `99` remains in the node-item path; node-backed items stack at
their registry value; gates green (§6).

---

## 4. Follow-up C — unclean-shutdown quarantine + same-session journal recovery

**Problem (SURVIVAL.md §5.3–5.4):**
- A SIGTERM right after a session can leave the journal/snapshot pair out of sync; the
  next boot's recovery quarantines the world read-only (`QuarantineReason::JournalDamaged`,
  `factory_rust/src/sim/persistence/recovery.rs`) and every batch fails read-only.
- A drained batch that prepares but fails readback/CAS/save leaves its prepared record
  unresolved; the journal refuses further batches in the same session until restart
  (`factory_rust/src/sim/persistence/journal_file.cpp:467` `has_unresolved_prepared`).

Both are fail-closed by design; the Tier-2 harness is unaffected (fresh world per run).
They bite only the human run, which is why they are listed here. **This is persistence
work — coordinate with the WP1/WP3-T2 remainders (roadmap §5) so it is not implemented
twice.**

**Steps:**
1. Reproduce the SIGTERM quarantine with a scripted server kill, capture the recovery
   decision taken.
2. Land the recovery resync (journal/snapshot pair re-synchronised on boot instead of
   quarantining when the mismatch is unambiguous; ambiguous cases still quarantine —
   never guess, roadmap §6.1).
3. Land a same-session resolution path for an unresolved `prepared` record (roll forward
   or roll back through the §6.1 recovery table).

**Done:** a killed-then-restarted world recovers read-write when the state is
unambiguous; a failed batch no longer poisons the rest of the session; the F08 recovery
rows stay green.

---

## 5. Open design decision — surface-exposed starter deposit (needs the user)

SURVIVAL.md §5.1: ore scatter lives inside stone (coal y ∈ [-200, -5], iron y ∈
[-300, -10]); the bootstrap requires a prospecting descent, which makes the first minutes
slow. Options: (a) keep as shipped (intentional pacing), (b) scatter a small guaranteed
starter deposit near spawn, (c) expose a few ore nodes on the surface. **No code change
without an explicit decision** — this is balance/worldgen, not a bug.

---

## 6. Verification gates (every increment/follow-up)

- **Rust:** `cargo fmt`, `cargo build --all-targets`, `cargo clippy`, `cargo test`,
  `cargo audit` — zero warnings, all green (`factory_rust/`).
- **C++:** `factuantiserver` + `factuanti` + `factuanti_e2e_driver` build clean.
- **E2E:** `util/test_factuanti_e2e.sh` full run green — `spike`, `cycle`,
  `survival_bootstrap`, `survival_automation` (plus `f10_gates`, `steam_slice` as
  regression); runs recorded in `tests/factuanti_e2e_results.log`.

## 7. Suggested order

1. **Increment 4** (the human run) — it is the acceptance and may reorder the rest via
   observed friction.
2. ~~**Follow-up A** (craft collisions)~~ — **DONE (uncommitted)**, see §2.
3. **Follow-up B** (`stack_max`) — small, needs the one content decision.
4. **Follow-up C** (persistence recovery) — the biggest; schedule with WP1/WP3-T2.
5. **§5 starter deposit** — only if the user decides to change the pacing.
6. **Follow-up D** (E2E wood-conservation flake, §10) — blocks a fully green E2E gate;
   needs a user decision on who moves (driver accounting vs drop path).

## 8. Out of scope (do not pull in)

- F11 recipe capacity / vector recipes, the steam chain (boiler → turbine), F12–F25,
  multiblocks, reactor, rocket (steam-slice plan + roadmap WP7–WP9).
- The F07 remainders (node→stone transition, the two-miner test — blocked on the
  deposit-model decision), F16 visual stages.
- Any stock-client, protocol, or Lua change.

## 9. Pastel texture wave — DONE (uncommitted)

User-requested art pass: every texture in `games/factuanti/textures/` (108 files) was
regenerated in a pastel, living-world style at **32×32** (one notch up from the shipped
16×16 monochrome flats). Filenames, node/item wiring and alpha semantics are unchanged
(water/river keep their uniform alpha-150 liquid transparency; item icons keep transparent
backgrounds; sapling/pickaxe/charcoal keep their cut-out shapes). Terrain is mottled with
periodic value noise; ores are solid embedded chunks with seam rims; machines carry pastel
hues with per-face motifs (gauge, flywheel, fire door, drill, arm, blades…); items are
outlined pastel icons (ingots, plates, gears, coils, PCBs, powders, rocket parts…).
Verification: contact-sheet review + alpha/size checks; the C++ name references
(`tests/factuanti.cpp` water tiledef names) are untouched.

## 10. Follow-up D — E2E `survival-bootstrap` wood-conservation flake (harness accounting)

**Observed:** `util/test_factuanti_e2e.sh` fails `survival-bootstrap` with
`wood conservation broken: join=0 chopped=3 left=N consumed=3` (N = 1 or 2 across runs at
13:54 and 14:01). The driver counted wood only from the dig delta of each trunk dig
(`src/test/factuanti_e2e_driver.cpp` chop loop), but trunk drops also arrive LATE — the
ghost-dig path (stale mirror) removes real upper-trunk nodes whose wood lands after the
delta window and even after the pickaxe craft, so the conservation identity
`join + chopped == left + consumed` missed the late units.

**Pre-existing:** the same scenario failed at 13:12 with a different error and at 11:43
with a forest-hunt error, all before the texture/craft work; the forest wave (`dfb698403`)
is what exposed it. Nothing in the texture wave or Follow-up A touches wood drops or the
pickaxe recipe.

**Decision (user): fix the driver accounting.** Landed (uncommitted):
- new driver helper `settleWood(item, max_ms)`: pumps the connection until the item count
  stops changing for three consecutive pumps;
- the chop loop samples the wood count before each dig, settles after it, and counts the
  settled gain into `wood_chopped` (every wood unit stays tied to a counted dig), logging a
  `delta=` vs `settled=` line whenever the two disagree (observability for real dupes);
- fixed a pre-existing `-Wsign-compare` warning in `ensureHotbarSlot` (the file now
  compiles warning-free again, per the zero-warnings rule).

**Environment note (machine-local, not repo):** a nix-store GC pass deleted
`brotli-1.2.1-lib` mid-run, which broke the driver's transitive `libcurl → libbrotlienc`
load (`error while loading shared libraries: libbrotlienc.so.1`). `nix-store --realise`
restored the path; because the loader still resolves `libcurl.so.4` to a store path whose
RUNPATH lacks brotli, the harness is run on this machine through a shim that pins
`LD_LIBRARY_PATH` to the curl + brotli store dirs
(`FACTUANTI_DRIVER=/tmp/kilo/bin/factuanti_e2e_driver`). If the harness ever fails at
exec with a brotli load error, re-realise the brotli drv and re-run through the shim.

**Done:** the wood conservation identity holds across E2E runs (confirmed: the final
harness run records `survival-bootstrap PASS` with the settle accounting); the driver
file compiles warning-free again.

## 11. Stone gate — stone is no longer hand-diggable (DONE, uncommitted)

User design call (2026-12-27): «je ne veux pas que la pierre puisse être dig à la main».
The stone family joins the ore gate: `factuanti:stone` and `factuanti:cobble` carry
`dig_immediate = 0` (`factory_rust/src/nodes.rs`), so the bare hand is refused
("not diggable with tool", `src/tool.cpp` `getDigParams`) while the pickaxe opens them
(the nodes keep `group_cracky = 3`, which the pickaxe caps match). Terrain (dirt/grass/
sand), trees and machines stay hand-diggable.

- `ore_gate_and_tree_pods` now asserts the gated set = 8 deposits + stone + cobble and
  the hand-diggable set = everything else (382 tests green).
- E2E driver: every dig that can reach a gated node wields the pickaxe (new
  `pickaxeWield()` helper; `fireM0ByDigging` secures the tool before the descent shaft;
  automation grants it like its other Tier-2 inputs; steam slice wields the pickaxe M0
  already gave). Intentional bare-hand digs (trunk chopping, the ore-gate refusal
  proof) stay bare-hand.
- SURVIVAL.md M2 + Stage 1 + scope line updated: wood by hand, stone/ore with the
  pickaxe.
