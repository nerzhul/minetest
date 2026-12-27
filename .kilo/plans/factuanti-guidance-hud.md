# Factuanti — Phase Guidance & HUD wave ("fil conducteur")

**Status:** approved (user go, 2026-12-27). **G0 + Q0 + G1 + Q1 + Q2 + G3 LANDED
(uncommitted):** the Rust
core — `content/quests.rs` (fail-closed table, 14 feats), `sim/quests.rs` (QuestBook,
QuestEvent, sync), `sim/guidance.rs` (phases + objectives), persistence sections 8/9
(`SECTION_QUESTS` per-player state, `SECTION_MACHINE_OWNERS` owner+access), FFI
surface (`factory_quest_event`, `factory_guidance_join/state/objective_list`,
`factory_quest_completed_list`, `factory_quest_held`, `factory_machine_set_owner/
access`, `factory_machine_owner`, `factory_get_node_formspec_for`,
`factory_credit_production`, `factory_quest_drain_completions`),
`sim/guidance_tests.rs` (11 tests). **G1/Q1/Q2 (C++ wiring):** bridge owner queue +
dig/credit/completions API + join/guidance/guide-form API; Server join hook
(quest join + guide formspec + the two HUDs), step hook (completion chat +
production credit + guidance poll), hand-swap held-HUD refresh, player-aware
formspec open/refresh/submit (access enforcement + reserved `player=` actor line),
guide-form buttons. **G3:** `SURVIVAL.md` §5. **G2 partial:** the spike records the
`guidance-smoke` line (guide form on join + 2 HUD adds); the dedicated completion/
phase-change rows ride the next harness pass. Gates: cargo 0 warnings / 403 tests /
audit clean; C++ 0 new warnings; harness pending final confirmation.

**Goal:** give the player a visible thread from spawn to rocket: a guide screen at
start, a main HUD showing the item in hand, a top-right phase/progress HUD, and an
explicit server-owned definition of how a phase advances. The Rust engine owns every
piece of guidance state; the stock client only renders what the Minetest protocol
already understands — no client change, no protocol change, no Lua (project rule).

---

## 1. Protocol inventory (verified in code, 2026-12-27)

What the stock client already understands, with sources:

| Capability | What the client renders | Source |
|---|---|---|
| `TOCLIENT_HUD_ADD/REMOVE/CHANGE/SET_FLAGS` via `Server::SendHUDAdd/Remove/Change/SendHUDSetFlags` | HudElement types: `image`, `text`, `statbar`, `inventory`, `waypoint`, `image_waypoint`, `compass`, `minimap`, `hotbar`; stats POS/NAME/SCALE/TEXT/NUMBER/ITEM/DIR/ALIGN/OFFSET/WORLD_POS/SIZE/Z_INDEX/TEXT2/STYLE/HIDEABLE | `src/server.cpp` (SendHUDAdd …), `src/hud_element.h` (`es_HudElementType`) |
| `TOCLIENT_HUD_SET_PARAM` (`HUD_PARAM_HOTBAR_ITEMCOUNT/IMAGE/SELECTED_IMAGE`) | server-configured hotbar count + atlas | `src/hud_element.h`, `src/server.cpp` SendHUDSetParam |
| `TOCLIENT_SHOW_FORMSPEC` + `TOSERVER_INVENTORY_FIELDS` submit | guide screen, labels, buttons (native formspec) | `src/server.cpp:2001`, existing formspec submit routing |
| `TOSERVER_PLAYERITEM` (0x37) | server learns the wielded slot → the held stack natively | `src/network/serverpackethandler.cpp:846`, `player.h:254 m_wield_index` |
| chat messages | milestone/phase announcements (already shipped) | existing |

Honest limits (what the client does NOT do): no client-side quest logic; HUD text is
static unless the server pushes CHANGE/SET_PARAM; `statbar` needs a texture sheet in
the game media (text-only HUD avoids new media); a formspec is modal until closed
(Esc). Every UI piece below is therefore server-pushed state.

## 2. Phase model (single source of truth: Rust progression)

Phases map onto the existing milestones (`sim/progression.rs`, rule M1: completion
order irrelevant) and the tech ceiling:

| Phase | Entered by | Objectives (verifiable, event-tracked) | Exit |
|---|---|---|---|
| P0 Survival | join | chop wood; mine stone (pickaxe gate); craft the wooden pickaxe + Tier-1 bootstrap | M0 (coal discovery) |
| P1 Coal & Tier-1 | M0 | mine coal ore; place generator + furnace; purify + smelt iron | M1 (build steam turbine) |
| P2 Steam | M1 | pump + pipes + boiler; fuel the boiler; build the steam turbine; grid EU | M3 (build solar panel) |
| P3 Solar & electronics | M3 | solar chain (glass/silver/copper); wafer → circuit board; place solar panel | M4 (produce processor) |
| P4 Advanced & nuclear | M4 | processor + advanced circuits; gold chain; uranium chain (enricher) | F18/F19 sinks (later waves) |
| P5 Rocket | — | honest note: reactor/rocket sinks (F18/F19) are not implemented in this slice; guidance stops at P4 with a "later wave" label |

**Transition rule (explicit):** a phase advances ONLY on milestone completion
(`check_milestones`, server-side). No manual phase button, no chat bypass — consistent
with F10 enforcement. Objectives recompute on every relevant event (dig results F07,
craft/produce commits F04, builds, milestone polls, recipe unlocks); a phase change
emits: chat message (existing) + HUD update + guide-form refresh + an FFI delta to the
bridge.

## 3. Rust engine ownership

- New `factory_rust/src/sim/guidance.rs`: per-player `GuidanceState { phase,
  objectives[], progress }`; `recompute()` over the event sources above; FFI pods
  (`factory_guidance_*`) mirroring the existing pod pattern (id, phase, objective
  texts, progress fraction, held item id). The mini quest/feat engine (§7) lives in
  `sim/quests.rs` beside it and feeds the same guidance state.
- C++ bridge (`factory_bridge` + server hooks): consumes guidance deltas and calls the
  native senders: `SendHUDAdd` (held-item HUD + phase HUD ids), `SendHUDSetParam` /
  `SendHUDChange` for updates, the native formspec sender for the guide on join and on
  phase change. HUD ids tracked per player, removed on leave.
- Held-item HUD: the bridge resolves `m_wield_index` → inventory stack → item id on
  `TOSERVER_PLAYERITEM` and inventory changes, then pushes the HUD update (server-
  authoritative mirror; one-packet lag acceptable).

## 4. What the player sees

- **Join guide screen** (formspec `factuanti:guide`, shown once on join, closable):
  title, phase table with the current phase highlighted, current objectives as labels,
  progress as text, buttons: "Guide" (reopen), "Objectifs" (recap), "Masquer" (hide
  HUDs until the next phase change).
- **Main HUD (item in hand)**: `HUD_ELEM_IMAGE` with the ITEM stat above the hotbar:
  the held item's texture + name/count as text; updated on hand swap and inventory
  changes.
- **Top-right phase HUD**: `HUD_ELEM_TEXT` (text-only first: no new game media):
  "Phase 2 — Steam · turbine 1/4"; updated via SET_PARAM on guidance events; the
  `hideable` flag lets the player hide it.
- Optional follow-up (needs game media): `statbar` variants with a progress atlas in
  `games/factuanti/textures/`.

## 5. Increments & gates

- **G0** DONE (uncommitted): guidance.rs + FFI + phase table + Rust tests (phase
  advances only on milestone events; objective completion on dig/craft/produce/build).
- **G1** DONE (uncommitted): bridge wiring — join guide formspec + the two HUDs +
  held-item sync + machine owner/access (§6-ter); the guide form is join-time +
  Guide-button ONLY (a phase-change resend would replace a machine formspec the
  player has open mid-scenario — the phase HUD text carries the progress);
  C++ builds with zero new warnings.
- **G2** harness rows: the driver asserts `SHOW_FORMSPEC(factuanti:guide)` on join,
  `TOCLIENT_HUD_ADD` ids for both HUDs, and the phase-change chat + HUD update after a
  scripted M0; recorded in `tests/factuanti_e2e_results.log`.
- **G3** `SURVIVAL.md` guidance section + human-run checklist rows.
- **Q0** DONE (uncommitted): mini quest/feat engine (`sim/quests.rs` +
  `content/quests.rs` fail-closed table + persistence section 8) with Rust tests
  (counter completion, idempotent reload, unknown ids fail closed, persistence
  round-trip).
- **Q1** wiring of the three core sources through the single choke point: node
  placement (F01/F03 confirmations), node dig (F07 dig results), production (F04
  craft/produce commits) → `quests::on_event`; C++ builds with zero new warnings.
- **Q2** delivery: completion chat message + guide-form recap list (native).
- **Q3** harness row: scripted dig / placement / production flip feats and the driver
  asserts the completion chat line + the recap list; recorded in the results log.

Gates per increment: `cargo fmt/build/clippy/test/audit` + C++ build + harness.

## 6-bis. Mini quest/feat engine (simple, feedable — added on user request)

**Scope discipline: really simple.** A feat is a counter over one existing gameplay
event source plus a completion set. No quest graphs, no timers, no dialogue, no
rewards economy — completions announce themselves (chat + recap), and the guidance
module stays the single consumer of the state.

- **Content** (`factory_rust/src/content/quests.rs`): a static fail-closed table like
  recipes (`content/recipes.rs` pattern): `QuestDef { id: u16, title, description,
  kind: ObjectiveKind, target: u32 }`; unknown item ids / zero targets / duplicate ids
  are load errors. About ten feats for the current slice: first wood, first stone with
  the pickaxe, first coal, first smelted ingot, first steel, first generator running,
  first steam turbine built, first solar panel built, first circuit board, first
  processor. New gameplay events later = new `ObjectiveKind` variants appended to the
  same table format (the enum is the extension point).
- **Kinds fed by what already exists today**: `NodeDug(content, n)` (F07 dig results),
  `ItemCrafted(item, n)` / `ItemProduced(item, n)` (F04 craft/produce commits),
  `MachineBuilt(node, n)` (F01/F03 placement confirmations), `Milestone(id)` (F10
  polls), `ItemCount(item, n)` (inventory snapshots on change). Each kind maps to an
  event the bridge ALREADY receives as a delta — no new plumbing for the first table.
- **Wiring (explicit, user-requested)**: the three core gameplay sources are wired
  into the quest/feat engine through ONE choke point — the bridge delta consumer calls
  `quests::on_event(QuestEvent::…)` for: (a) **node placement** (F01/F03 placement
  confirmations → `NodePlaced`), (b) **node dig** (F07 dig results with content +
  yield → `NodeDug`), (c) **production** (F04 craft/produce commits → `ItemProduced` /
  `ItemCrafted`). Guidance reads the same state; feats and objectives never own
  separate bookkeeping.
- **Extension point (feed more later)**: `QuestEvent` is an open Rust enum; adding a
  gameplay event later = new variant + mapping in `on_event` + optional content rows
  in the same fail-closed table. Unknown kinds in content are load errors; no event
  source bypasses the choke point.
- **Engine** (`sim/quests.rs`): per-player `QuestState { counters[id], completed[] }`;
  `on_event(event)` bumps counters; `target reached && !completed` → complete (id
  appended, delta emitted). Idempotent: replaying the same event twice never double-
  completes (completion set guards).
- **Persistence**: the completed set + counters live in the native per-player meta
  (`factuanti_quests`, comma-joined ids + `count:id` pairs) — persisted by the engine
  itself, loaded at join, so feats survive restarts without touching the F08 journal.
- **Delivery**: completion emits a chat message (native, same path as milestone
  messages) + a guidance delta; the guide formspec gains an "Hauts faits" recap list
  (completed feats with their titles) via the native formspec path. The top-right
  phase HUD stays phase-only (feats are a separate, non-blocking layer).
- **Honest limits**: counters only (no conditional chains); per-player only (no
  server-wide firsts); recap list capped at the table size; no UI beyond chat + the
  existing guide form.

## 6-ter. Machine ownership + access (DECIDED by user, 2026-12-27 — G1 scope)

- **Owner = the placer.** `Machine` gains `owner: String` (player name; empty =
  unowned), set at the F01/F03 placement confirmation (the bridge knows the placer) and
  persisted in the machine record (persistence section 1).
- **Access levels, not player lists.** The owner sets, from the machine formspec, an
  access level for OTHERS: `All` (modify — default, backward-compatible: anyone can
  operate), `Read` (others see the formspec but operating submits are refused),
  `Private` (others get no formspec at all). Enum `MachineAccess { All, Read, Private }`
  on `Machine`, persisted with the record. No per-player ACL list.
- **Enforcement (fail-closed, Rust-owned).** `factory_get_node_formspec` gains the
  acting player and returns the private/read variant accordingly; the formspec submit
  op carries the acting player and the submit path refuses operating fields for
  non-owners below modify access. Native protection still gates dig/place.
- **Production-feat attribution:** credit the machine **owner**; unowned machine
  (empty owner) falls back to every joined player (§6-ter old option a).

## 7. Open questions (defaults proposed)

1. Guide form on join: show once, closable, reopen via button/phase change — default.
2. Phase HUD: text-only first (no new media) — default; statbar as follow-up.
3. Held-item HUD position: above the hotbar — default.