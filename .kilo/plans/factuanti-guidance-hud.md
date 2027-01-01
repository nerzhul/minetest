# Factuanti — Phase Guidance & HUD design (G workstream)

**Reference only:** current status, priorities and remaining work live in
`factuanti-roadmap.md` §3–§5; this file has no independent backlog. The Rust core, C++ wiring and
player guide landed in `8166861e6`, `98faf93dc` and `0fda5e8c3`. FFI repair and content-rich
verification are tracked as T0.0–T0.3 and E4 in the roadmap. Where this design and the code
differ, the code and roadmap win.

**Update 2027-01-01 (session-4 tier move):** steel_ingot + furnace_mk2 moved to tier 2 by owner
decision, so the P1 « Smelt steel » objective is gated behind **M2** — in survival M2
(Electrification, 10k EU from a tier-1 generator powering a machine) now fires **before** M1,
because the steam_turbine craft needs tier-2 steel. The ceiling math (max over completed
milestones) is unaffected — no deadlock. Rewording the objective/message is roadmap **E6**
(owner decision); the phase table below is annotated accordingly.

**Goal:** give the player a visible thread from spawn to rocket using only stock-client formspecs,
chat and HUD packets. Rust owns every piece of guidance state; there is no client change, protocol
change or game Lua.

---

## 1. Protocol capabilities used

| Capability | Use | Honest limit |
|---|---|---|
| `TOCLIENT_SHOW_FORMSPEC` + inventory-fields submit | Join guide, objectives, feat recap, Guide/Hide buttons | A formspec is modal until closed; phase changes must not replace an open machine form |
| `TOCLIENT_HUD_ADD/REMOVE/CHANGE/SET_FLAGS` | Held-item image and top-right phase/progress text | Text is static until the server pushes an update |
| `TOCLIENT_HUD_SET_PARAM` | Server-configured hotbar/HUD parameters | No client-side quest logic |
| `TOSERVER_PLAYERITEM` | Learn the wielded slot for the held-item HUD | Server mirror may lag one packet |
| Chat messages | Milestone and feat announcements | Bounded, event-driven messages only |

A statbar progress atlas is optional later game-media work, not part of the Tier 0 gate.

## 2. Phase model

Phases derive from the existing Rust milestone set; completion order does not matter. A phase
advances only on milestone completion, never on a manual button or chat command.

| Phase | Entered by | Objectives | Exit |
|---|---|---|---|
| P0 Survival | join | Chop wood → craft the wooden pickaxe → mine stone with it → discover coal | M0 |
| P1 Coal & Tier-1 | M0 | Mine coal; place generator and furnace; smelt a first ingot; smelt steel *(gated behind M2 since the 2027-01-01 tier move — steel is tier 2; roadmap E6)* | M1 *(in survival M2 fires first — the turbine craft needs tier-2 steel)* |
| P2 Steam | M1 | Pump + pipes + boiler; fuel the boiler; build the steam turbine; supply grid EU | M3 |
| P3 Solar & electronics | M3 | Produce a circuit board; place a solar panel | M4 |
| P4 Advanced & nuclear | M4 | Produce a processor; later uranium/nuclear content | F18/F27/F19 sinks |
| P5 Rocket | later waves | No objectives yet — honest later-wave placeholder | F19 launch (not implemented) |

The Tier 0 acceptance boundary is exactly P0 through M0. Tier-1 machines are deliberately absent
from P0 because F10 locks them at ceiling 0. Objective-to-feat mappings must cover every stated
objective; the roadmap tracks the current pickaxe and generator/furnace mapping fixes.

## 3. Rust ownership and FFI boundary

- `factory_rust/src/sim/guidance.rs` owns the phase table, per-player view and objective progress.
- `factory_rust/src/content/quests.rs` owns the fail-closed feat table; `sim/quests.rs` owns
  counters, completion idempotence and per-player state.
- Quest and machine-owner state have dedicated persistence handling; restore must be idempotent.
- The C++ bridge consumes guidance/quest deltas and calls native formspec, chat and HUD senders.
  It does not own a second phase or quest authority.
- Every FFI string must be explicitly NUL-terminated or length-aware, and every returned
  pod/buffer must have a documented owner and bounded lifetime. T0.0 repaired the guide,
  recap and completion-list violations of that contract (2026-12-28); the session-2 FFI
  hardening pass extended the same discipline to every extern entry.

## 4. What the player sees

- **Join guide (`factuanti:guide`):** current phase, ordered objectives with completion markers,
  completed-feat recap, and Guide/Hide buttons. Closing with Esc must not resend and trap the
  player in the form.
- **Held-item HUD:** wielded item texture/name, refreshed on hand swap and relevant inventory
  changes.
- **Phase HUD:** text-only `Phase N — done/total`, refreshed when the guidance view changes.
- **Feat delivery:** one concise chat line per newly completed feat plus the guide-form recap.
- **Phase delivery:** milestone chat plus HUD update; do not resend a modal guide over an open
  machine formspec.

## 5. Mini quest/feat engine

A feat is a counter over one existing gameplay event source plus a completion set. There are no
quest graphs, timers, dialogue trees or reward economies.

- Content rows contain a stable id, title, description, objective kind and positive target.
  Unknown ids/names, zero targets and duplicate ids are load errors.
- Event sources are node dig, node placement, item craft, machine production, inventory snapshot,
  hand swap and milestone completion. New event kinds extend the same Rust enum and fail-closed
  table; no source bypasses the quest engine.
- Completion is idempotent across replay and reload. Delivery is chat plus recap; feats do not
  block phase progression.
- Initial content covers first wood, stone, coal, pickaxe, ingot, steel, generator, furnace,
  turbine, circuit board, solar panel and processor. Later content appends rows rather than
  creating a parallel quest system.

## 6. Machine ownership and access

- **Owner = placer**, recorded at placement confirmation and persisted with machine state.
- Others receive one of three access levels selected by the owner: `All` (operate, default),
  `Read` (labels only; operating submits refused) or `Private` (no formspec).
- Rust decides access; the C++ adapter presents the appropriate formspec and refuses unauthorized
  submits before mutation. Native protection still gates dig/place.
- Production feats credit the machine owner; an unowned machine uses the documented joined-player
  fallback. E4 verifies the implemented attribution and restart behavior.

## 7. Verification boundary

The roadmap owns the verification increments: exact FFI strings and ownership (T0.0), P0 objective
mapping and refusal feedback (T0.1), the dedicated Tier 0 stock-protocol scenario (T0.3), and the
remaining phase-change/quest/ownership rows (E4). Optional statbar media remains unprioritized.
