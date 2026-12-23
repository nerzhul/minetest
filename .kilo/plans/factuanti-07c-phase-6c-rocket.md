# Phase 6c — Remaining Multiblock and Rocket Work

**Status:** TO DO  
**Prerequisites:** playable Phase 6 survival path and early Phase 7 persistence.

Rocket part items and their initial recipes already exist in `content/items.rs` and
`content/recipes.rs`; their simplified costs are tracked in Phase 6 and are not repeated here.
No multiblock, reactor, launch pad, rocket state machine or victory flow is implemented.

## 6c.1 Multiblock framework

Create `src/factuanti/multiblock.cpp` and the required Rust node definitions.

Required behavior:

- A controller node owns logic, inventory and formspec; component nodes provide structure.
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
- Add overheating or invalid-structure behavior and tests for fuel exhaustion and full outputs.
- Trigger the nuclear milestone from the real functional reactor, not from a placeholder node
  name that cannot currently be placed.

Particles and sound may use the existing stock packets, but they are secondary to the simulation.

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
- Add `factory_rocket_submit_part` and `factory_rocket_get_stage` FFI functions.
- Represent visual stages with ordinary nodes; do not require a custom client entity.
- Save and restore stage, fuel and countdown state.

## 6c.4 Countdown, launch and victory

Use existing stock-client mechanisms:

- Chat messages for T-10 through T-0.
- Existing particle and sound packets for ignition and liftoff feedback.
- Ordinary node changes for a simple rocket-ascent animation, or a explicitly limited
  message/particle launch if node animation is deferred.
- A Rust-generated victory formspec with playtime, items produced, EU produced and player count.

The victory screen must not offer “new game” unless that action is actually implemented.
Trigger the Moon milestone from the real launch/arrival event.

A true separate dimension is outside the current stock-client constraint. For the first version,
either end with the victory formspec or implement a remote Moon region in the same map using
existing teleport, map and per-player sky mechanisms. Do not use the proposed
`TOCLIENT_SET_DIMENSION` design without a separate protocol/client decision.

## Exit criteria

- [ ] Reactor and launch-pad patterns activate, deactivate and reload correctly.
- [ ] The reactor consumes fuel, produces EU and returns depleted uranium.
- [ ] Rocket parts and fuel are accepted only in the intended order and persist across restart.
- [ ] The launch-pad formspec shows accurate assembly and fuel state.
- [ ] Countdown messages, particles and sounds use existing stock packets.
- [ ] The victory formspec shows real server-side statistics.
- [ ] Nuclear and Moon milestones fire only from their functional in-game events.
- [ ] A stock-client player can complete the documented path from coal discovery to the chosen
      Moon ending without admin items.
