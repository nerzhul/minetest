# WP4 — Locked manual-dig codec: implementation plan

**Feature:** F07 manual digging (guide 11a steps 9–11).
**Status:** PLANNED — the next WP4 increment after first-use init (landed: `8aaaf97ce`,
`c7da70105`, `79f134ced`).
**Priority:** P0 — replaces a confirmed conservation bug (guide 11a line 828: today's manual dig
removes the node/metadata before adding the raw item and can log a full-inventory leftover as lost).

## 1. Objective

Route manual digging through the locked drained batch (F04) so Rust is the single authority for the
dig decision — full-inventory preflight, the 1-unit yield, first-use initialization, depletion and
discovery — while the engine keeps ownership of the player's actual items. Delete the C++ legacy
manual-dig path.

## 2. Architecture decision: inventory ownership

**Decision: Rust owns the dig DECISION; the engine owns inventory STORAGE. No ownership transfer.**

- The player's items stay engine-native (`PlayerSAO::Inventory`): the single source of truth for
  persistence (player DB), client display, crafting and every non-factory system.
- Rust owns the dig *decision*: read the inventory snapshot through the provider, simulate the entire
  1-unit yield (F03 limits, Rust-approved destination lists), preflight (`fits` /
  `RefusedInventoryFull`), the first-use `DepositInitCandidate`, depletion and discovery.
- The batch emits typed postimages (player output + deposit metadata) that C++ applies atomically
  under the batch CAS — the same native-wins pattern already used for maps/deposits
  (`applyMetaWrites` / `applyWrites`).

**Why not move inventory storage to Rust:** it would create a dual inventory authority (engine + a
Rust shadow) requiring a full engine→Rust sync of every inventory change (craft, drops, pickup,
commands) — reintroducing the dual-authority conservation risk F07/F04 eliminate for deposits, plus
a massive engine rewrite. The guide's split (Rust decides, engine stores, batch applies) is the
correct native-wins design and is what unblocks the codec.

## 3. Current state

- **Manual dig (C++ legacy, `factory_bridge.cpp:659-698`):** `ensureOreMetadata` init → read
  remaining/purity → C++ `roomForItem` preflight (**main list only**) → `factory_plan_manual_dig` →
  `metaSetInt` decrement → `addItem` to the player. Bug (guide 828): node/metadata removed before the
  item is added; a full-inventory leftover can be logged as lost.
- **Batch:** `OP_KIND_CYCLE_COMPLETE` + `OP_KIND_MINER_EXTRACT`. Writes are block-position-based
  (`FactoryInvWritePod`: x/y/z + list + slot). `PlayerStore`/`PlayerList` exist but are
  touched-lists-only (readback verification), not a full inventory. First-use init +
  `deposit_init_candidate` are landed.

## 4. Gaps (net-new machinery)

1. **Full player-inventory snapshot** — the preflight needs the digger's COMPLETE inventory (every
   list/slot), not the touched-only `PlayerStore`.
2. **Player-targeted write path** — `FactoryInvWritePod` is block-based; player writes need a
   player-identified postimage (player + list + slot + item) that C++ applies to `Inventory`.
3. **`OP_KIND_MANUAL_DIG` + `dry_run_manual_dig`** — new op kind + dry-run rule.
4. **C++ capture / apply / feedback** — player snapshot capture, postimage application, refusal chat
   + prediction fixup.

## 5. Sub-steps

### Step 1 — Player-inventory machinery (Rust + FFI + C++ capture)
- Provider serves the digger's COMPLETE player inventory snapshot (every list/slot, F03 limits) — a
  full-snapshot POD or a full-mode of the existing player capture.
- Rust rule `simulate_manual_dig_yield(inventory, drop_item, yield=1) -> bool` (does the complete
  inventory accept the whole yield?). Pure + unit-tested.
- Player-targeted write POD (e.g. `FactoryPlayerWritePod`: player id/name + list + slot_index +
  item_id + count) for the output postimage.
- C++: capture the digger's complete `Inventory` into the snapshot the provider serves.

### Step 2 — `OP_KIND_MANUAL_DIG` + `dry_run_manual_dig` (Rust)
- New op kind carrying the digger identity + the dug position.
- `dry_run_manual_dig`: classify the deposit (initialized / Uninitialized / corrupt); if
  Uninitialized derive the `DepositInitCandidate` (first-use, attempt-local); simulate the yield
  (preflight); compute the plan (`Extract` / `RefusedInventoryFull` / `RefusedEmpty` — only an
  initialized zero counter is empty); emit the postimage (player output + deposit metadata,
  `remaining = max - 1` on first use else `remaining - 1`). Reuse `deposit_init_candidate`,
  `plan_manual_dig` and the drill `OreYield` (exactly 1 base unit).

### Step 3 — Batch prepare/commit integration (Rust)
- prepare: the `OP_KIND_MANUAL_DIG` branch (preflight, first-use init, plan, player + deposit
  postimages).
- commit: apply the player postimage + deposit metadata; DiscoverOre; clear miners targeting an
  initialized-zero deposit (`factory_clear_miners_targeting_locked`).
- Refusals (`RefusedInventoryFull` / `RefusedEmpty`): no mutation, no initialization, node kept, no
  discovery, no candidate persistence.

### Step 4 — C++ adapter migration
- Route the dig through `factory_batch_prepare_locked` / `factory_batch_commit_locked` under
  `SimWriteTransaction`.
- Apply the player postimage to `PlayerSAO::Inventory` (a player-apply path parallel to
  `applyWrites`).
- Refusal feedback: English chat `Inventory full — ore deposit left unchanged.` +
  `SendInventory(player, true)` + authoritative node/metadata fixup with `prediction_success = false`
  (no world drop, no decrement). Successful kept-node digging uses the same false/fixup rule when the
  client predicted removal.
- Retire the legacy manual-dig `ensureOreMetadata` path (the batch is now the deposit authority).

### Step 5 — Tests (guide §6 tests 3–5, 7)
- Full-inventory refusal (absent AND initialized metadata): `RefusedInventoryFull`, node kept, no
  init/decrement/discovery, chat + fixup; the absent case stays absent (never zero/initialized).
- Successful first manual dig: init + `remaining = max - 1` + player output atomically; a later dig
  decrements the actual counter without resetting.
- `RefusedEmpty` only for an initialized zero; `Uninitialized` is not empty.
- Crash/recovery at each save point: initialization + decrement never partially exposed.

## 6. Verification

- Rust: `cargo test` + `fmt --check` + `clippy --all-targets` + `build --all-targets` (zero warnings)
  + `cargo audit`.
- C++: rebuild `factuantiserver`; `[factuanti]` + `[factuanti_e2e]` + full suite (64/63/1).

## 7. Out of scope / dependencies

- F16 ore inspection (a later wave; inspection is also a first-use initializer but F16-owned).
- Oil / pump extraction (F21).
- node→stone transition (F07 step 7) — needs engine content ids; a separate increment. (Clearing
  miners on an initialized-zero deposit IS included in step 3 for the manual-dig exhaustion path.)
- The literal two-distinct-miners conservation test — blocked on the deposit-model decision
  (`deposit_pos = miner_pos − Y` is injective), tracked separately.