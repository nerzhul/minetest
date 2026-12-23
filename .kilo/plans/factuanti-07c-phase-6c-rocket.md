# Phase 6c — Remaining Multiblock and Rocket Work

**Status:** TO DO  
**Prerequisites:** playable Phase 6 survival path and early Phase 7 persistence.

**Implementation authority:** roadmap F18/F19 and the detailed F18/F19 sections in
`factuanti-11b-implementation-content.md` own the implementation. F08 in
`factuanti-11a-implementation-foundation.md` owns the single persistence/recovery format.
This phase file retains the target content and acceptance criteria; it does not define a
second rocket or reactor transaction path.

Rocket part items and their initial recipes already exist in `content/items.rs` and
`content/recipes.rs`; their simplified costs are tracked in Phase 6 and are not repeated here.
No multiblock, reactor, launch pad, rocket state machine or victory flow is implemented.

## 6c.1 Multiblock framework

Create the multiblock rules and validation in Rust (for example
`factory_rust/src/sim/multiblock.rs`) plus the required Rust node definitions. C++ is limited to
forwarding map-edit events and applying approved native node/inventory changes; do not add a
second C++ multiblock rules engine.

Required behavior:

- A Rust controller state owns logic, inventory rules and formspec view model; component nodes
  provide structure and the engine stores their native state.
- Detect structures after relevant node placement and removal.
- Activate only when the complete pattern is valid; deactivate when any component is removed.
- Persist controller state and revalidate it after chunk reload.
- Use ordinary nodes and map updates only; no client or protocol change.

Target structures:

| Structure | Pattern | Controller |
|---|---|---|
| Nuclear reactor | 3×3×2 casing | `factuanti:nuclear_reactor_core` |
| Launch pad | 5×5×1 concrete foundation | `factuanti:launch_pad_core` |

Tests must cover valid and invalid patterns, broken components, controller removal and reload.

## 6c.2 Functional nuclear reactor

Complete the current uranium chain instead of only registering an enricher and fuel-rod recipe.

- Consume `nuclear_fuel` and produce EU through the existing power-grid interface.
- Produce `depleted_uranium` as the spent-fuel output.
- Expose fuel input, spent-fuel output, EU production, temperature/status and warnings in a
  formspec.
- An invalid structure causes immediate shutdown and zero EU. Fuel exhaustion also shuts down;
  a full output holds without consuming fuel. Temperature is display/warning state only in v1;
  reaching its cap does not shut down or damage the reactor.
- Trigger the nuclear milestone from the real functional reactor, not from a placeholder node
  name that cannot currently be placed.

Particles and sound may use the existing stock packets, but they are secondary to the simulation.
Detailed rules and tests: F18 in guide 11b.

## 6c.3 Launch pad and rocket assembly

Create `factory_rust/src/sim/rocket.rs` with a server-authoritative state machine and persistent
state stored by launch-pad position.

Target assembly:

| Stage | Required input | Quantity |
|---|---|---:|
| 1 | `rocket_structure` | 4 |
| 2 | `rocket_engine` | 2 |
| 3 | `rocket_tank` | 2 |
| 4 | `rocket_guidance` | 1 |
| 5 | `rocket_fairing` | 1 |
| Fuel | `rocket_fuel_barrel` | 10 |

Required behavior:

- Accept only the correct next part and reject duplicate or out-of-order submissions.
- Show current stage, missing input and fuel level in the launch-pad formspec.
- Submit parts and fuel through the shared F12 `TransferIntent = 11` path; do not add a
  direct inventory-mutation shortcut. Expose read-only rocket state to the formspec through
  the F19 interface.
- Do not require a custom client entity or an ordinary-node ascent animation in v1.
- Save and restore stage, fuel and countdown state through the F08 snapshot/journal save.
  Corruption restores a baseline-matched backup or enters quarantine/read-only recovery; it never
  resets committed assembly to stage zero.

## 6c.4 Countdown, launch and victory

Use only existing stock-client mechanisms:

- Chat messages for T-10 through T-0.
- Bounded existing particle and sound packets for ignition and liftoff feedback, within F16's
  per-step caps.
- A Rust-generated victory formspec with real F17 statistics, including playtime, items
  produced, EU produced and player count.

The victory screen has no “new game” button. Trigger the Moon milestone exactly once from the
real launch event. The v1 ending is the victory formspec: no remote Moon region, custom entity,
node-ascent animation or `TOCLIENT_SET_DIMENSION` protocol work is required. See F19 in guide
11b for the exact state machine and tests.

## Exit criteria

- [ ] Reactor and launch-pad patterns activate, deactivate and reload correctly.
- [ ] The reactor consumes fuel, produces EU and returns depleted uranium.
- [ ] Rocket parts and fuel are accepted only in the intended order and persist across restart.
- [ ] The launch-pad formspec shows accurate assembly and fuel state.
- [ ] Countdown messages, particles and sounds use existing stock packets.
- [ ] The victory formspec shows real server-side statistics.
- [ ] Nuclear and Moon milestones fire only from their functional in-game events.
- [ ] A stock-client player can complete the documented path from coal discovery to the v1
      launch/victory ending without admin items.
