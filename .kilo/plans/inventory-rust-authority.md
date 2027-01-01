# Plan — Inventory Authority Migration to Rust

**Status: COMPLETE — all three increments landed and verified (2026-12-30).**
The migration closed the H2 duplicate-authority debt by construction: the Rust
store is now the single decider for inventory content. This file is the compact
record — final architecture, binding contracts, decisions, open items. The
step-by-step execution logs were removed; the history lives in the git log.
Companion: `factuanti-roadmap.md` §7 (binding contracts — amendments A1–A3
landed in its text). Refresh 2027-01-01 (post-remediation sessions 1–4): the
architecture is unchanged; verification numbers updated in §4 and the live
`f11_chains` PASS (session 4) adds stock-protocol driver evidence for the
meta-formspec submit path (§5 item 8).

---

## 1. Final architecture

**Authority.** The Rust simulation store (`factuanti.db` + journal) owns and
persists inventory content:

- Factuanti container inventories — machine `input`/`output` lists and
  `factuanti:chest` (8+8) lists (`MACHINES`/`CONTAINERS` sections).
- Player inventories — `main`/`craft`/`craftpreview`/`craftresult` per player
  (`PLAYER_INVENTORIES` section, keyed by canonical player name). Detached
  inventories stay engine-owned (native apply + safety-net sync).

**Transport mirrors.** The native `NodeMetadata` inventories and
`RemotePlayer::inventory` are derived mirrors, rebuilt idempotently from Rust
state after every committed batch and every routed action
(`rebuildContainerMirror`/`rebuildPlayerMirror`, placement/removal hooks).
Formspec packing, dig drops, persistence and `SendInventory` read the mirrors.
A mirror divergence is a bug to fix, never a state to merge back.

**Mutation paths.** Every inventory mutation routes through the store:

- Routed packet actions (`Server::routedInventoryAction`): player
  Move/PUT/TAKE/Drop/Craft — including the engine's exact-slot SWAP rule (the
  Rust MOVE mirrors it internally; the result POD carries a `swapped` flag so
  the routing can repair the prediction the client cannot make) — and
  container-side drops.
- Drained batch ops (transfer/cycle-complete/miner-extract/energy-burn/
  manual-dig): validated against the sim store; the CONTAINERS + MACHINES
  deltas carry the poststates; container data classes take no native-preimage
  CAS (store images cover the native-wins classes only).
- Builtin pickup bridge: `core.item_pickup` → `core.add_item_to_player` →
  `Server::adapterAddItem` — the add adapter is the surviving one; the
  remove/replace adapters died with the Lua surface.
- Chat commands `/give`, `/giveme`, `/pulverize`, `/clearinv` through the
  generic Rust command registry transport (`factory_rust/src/command.rs`),
  dispatched under `SimWriteTransaction` discipline with two-phase target
  bootstrap where needed.
- Write-through sync (`syncPlayerInventoryToStore`) covers the native mutation
  sites the routing does not: tool wear, node placement, batch yields,
  non-routed or fallback packet applies.

**Fail-closed.** Null/uninitialized handles refuse inventory operations; the
lazy bootstrap refuses unrepresentable players (registry-unknown items,
oversized stacks); the guard `SimWriteTransaction` token gates every write;
ambiguous corrupt state quarantines read-only. No data migration: worlds start
fresh, the authority stores begin empty.

**Lua surface: removed.** The InvRef bindings + module registration, the
object inventory/wield readers and `set_wielded_item`, the nodemeta
`get_inventory`, the ItemStack mutators and the player/detached gating +
notification dispatch are all gone. `clear` survives (the drop-ack protocol:
the builtin `item_drop` clears the stack copy and the C++ orchestrator reads
the count back to size the Rust TAKE); the non-mutating ItemStack readers and
the nodemeta dispatch (node-def callbacks, engine plumbing — not a mod
surface) survive by design. Builtins work natively; stock games are removed.

**Boundaries (non-goals, permanent).** `ItemStack` stays in C++ (the engine's
value type — representation, not management); the stock client and the wire
protocol are unmodified; node metadata, mapgen, lighting and protection
semantics stay stock-engine-owned.

## 2. Binding contracts (landed)

Roadmap §7.3 amendments — all three approved (user "execute the whole plan"
directive, 2026-12-29) and landed:

- **A1** — Factuanti container content: native-wins → **Rust authority**; the
  native node-meta inventories become transport mirrors.
- **A2** — Player inventories → **Rust authority**; `RemotePlayer::inventory`
  becomes a transport mirror; the Lua `allow_*`/`on_*` callbacks lose gating
  authority.
- **A3** — the Lua inventory API surface is removed; builtins that depended on
  it are re-implemented natively/Rust-backed; inventory-touching chat commands
  move to the Rust command registry through a generic table-driven transport.

Mirror rule: derived, idempotently rebuilt from the authority after each
committed batch, read-only for the engine.

## 3. Decisions (recorded at execution)

- **Q1** Approved: amendments A1/A2/A3.
- **Q2** Stock games (`minetest_game`, `devtest`): **removed** from the build
  (CMake registration, CI workflows, the devtest util test cluster); the
  ISSUE_TEMPLATE upstream links stay (issue-routing pointers, not build refs).
- **Q3** Player-inventory store home: the simulation store (`factuanti.db`).
- **Q4** Increment 2 proceeded as sequential sub-steps (2a → 2b-i…iv); the
  dual-path window closed within the working tree at each verified state.
- **Q5** Lua `allow_*`/`on_*` gating died at 2b; the API itself at 3c.
- **Q6** The slot POD carries `wear: u16`; arbitrary `meta` strings deferred
  (open item). `MACHINES_SECTION_VERSION` bumped 1→2 (version-strict decoder;
  fresh worlds, no migration).
- **Q7** Builtin Lua inventory calls routed through thin Rust-backed adapters
  until 3b/3c removed the surface.
- **Q8** The generic chat-command transport landed as Increment 3 step 3a.

## 4. Verification (2026-12-30; refreshed 2027-01-01)

- Rust: `cargo fmt`/`build --all-targets`/`clippy` zero warnings, **485/485
  tests** (2026-12-30) → **549/549 tests** debug + release (2027-01-01,
  post-remediation sessions 1–4), `cargo audit` rc=0.
- C++: `factuantiserver`/`factuanti`/`factuanti_e2e_driver` build with zero
  warnings (rebuilt 2027-01-01).
- Catch2 (2027-01-01): `[factuanti]` 51 cases 42/9 and `[factuanti_e2e]`
  19 cases 9/10 — the documented F11 recipe-drift baseline family; the
  `[factuanti]` failure count grew by one after the T6 steel-recipe move
  (furnace row indices shifted) — owner content-vs-tests decision pending
  (§5 item 1, remediation plan §2.2).
- Live e2e (2027-01-01): **`f11_chains` PASS** (146 s, milestones
  M0,M2,M1,M3) — recipe submits rode `TOSERVER_NODEMETA_FIELDS` end-to-end
  through the stock-protocol driver (§5 item 8 evidence); `spike` + `cycle`
  PASS (session 3).

## 5. Open items and follow-ups

1. **F11 recipe drift** — the Catch2 baseline failures and the `f11_chains`
   recipe-switch stalls share the recipe-id/row-shift root cause; fixing the
   stale expectations needs a user decision (content vs tests). Status
   2027-01-01: the `[factuanti]` failure count grew by one after the T6
   steel-recipe move (furnace row indices shifted); `f11_chains` itself
   PASSes live (session 4) with the executed rows. Tracked in remediation
   plan §2.2 and roadmap matrix row 3 (S1).
2. **Load-time mirror rebuild** has no clean engine hook (blocks load lazily);
   the crash-window divergence (a dig reads a stale mirror until the position's
   next mutation) is accepted at development stage — the SIM store is what
   survives restart (proven by the restart-survival row).
3. **Rollback** does not cover Rust-owned content yet (routed container ops
   are not recorded; the Lua undo path is gone with the API). A rollback
   integration through the store is future work.
4. **Dead builtins** (`node_dig`, `handle_node_drops`, `do_item_eat`,
   `item_place*`): unreachable in the fork and referencing removed APIs —
   harmless dead references; removal is deferred cosmetic debt.
5. **Slot `meta` strings** (Q6 deferral) — revisit if content needs them.
6. **Chest-through-belt driver row** — the belt SOURCE branch needs a
   tick-driven sim or a new seed FFI (the furnace→chest row + the Rust
   transfer rows cover the mechanism).
7. **tier0 stone conservation** uses the per-dig 350 ms settle window and has
   been observed to flake once (a late yield escaping the window); the wood
   accounting already uses the immune observed-gain totals.
8. **Machine/container formspec open (meta-formspec)** — landed 2026-12-30
   after the root-cause diagnosis: the stock client sends INTERACT_PLACE for
   every node right-click (INTERACT_USE only fires for `usable` items, which
   the native registry never sets), so the server-side USE path was
   unreachable from the real client since phase 5. The fix uses the stock
   chest mechanism (rule §2.1 — no client change): the server writes the
   Rust-built form into the node meta (`formspec` string — placement, owner
   hook, and post-commit refresh, change-only); the client opens it on
   right-click (sneak bypasses → placement); field submits ride
   TOSERVER_NODEMETA_FIELDS, routed through the same canonical drained batch
   (F02 step 6 security: priv, distance, Rust access gate). Evidence: the
   cycle row submits the recipe via NODEMETA_FIELDS end-to-end + the C++
   meta-formspec test + the live `f11_chains` PASS (2027-01-01, session 4:
   CHG submits through the stock-protocol driver on mk1/mk2/assembler).
   Open: manual human-client confirmation of the stock open path; sync-cost
   tuning if a running machine's meta refresh (commit cadence) proves heavy.