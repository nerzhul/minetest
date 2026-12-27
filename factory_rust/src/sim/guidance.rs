// Phase guidance: the player-facing "fil conducteur" (guidance plan §2-§4).
//
// Phases map onto the existing progression milestones (single source of
// truth, rule M1: completion order irrelevant). A phase advances ONLY on
// milestone completion — no manual button, no chat bypass (F10 enforcement
// consistency). Objectives are verifiable items of the current phase, each
// backed by a feat id or a milestone id; the guidance view is per player and
// feeds the join guide form, the top-right phase HUD and the recap list.

use std::collections::HashSet;

/// What completes one objective.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectiveDone {
    /// A feat id (quest book completion set).
    Quest(u16),
    /// A milestone id (completed-milestone set).
    Milestone(u8),
}

/// One objective of a phase.
#[derive(Clone, Copy, Debug)]
pub struct PhaseObjective {
    pub text: &'static str,
    pub done: ObjectiveDone,
}

/// Phase objectives, indexed by phase (0 = survival … 5 = later waves).
pub const PHASE_OBJECTIVES: [&[PhaseObjective]; 6] = [
    // P0 — Survival: wood, stone, the pickaxe gate.
    &[
        PhaseObjective {
            text: "Chop wood (trunk by hand)",
            done: ObjectiveDone::Quest(0),
        },
        PhaseObjective {
            text: "Mine stone (pickaxe gate)",
            done: ObjectiveDone::Quest(1),
        },
        PhaseObjective {
            text: "Descend and discover coal (M0)",
            done: ObjectiveDone::Milestone(0),
        },
    ],
    // P1 — Coal & Tier-1 (entered by M0).
    &[
        PhaseObjective {
            text: "Mine coal (M0)",
            done: ObjectiveDone::Quest(2),
        },
        PhaseObjective {
            text: "Place a generator and a furnace",
            done: ObjectiveDone::Quest(5),
        },
        PhaseObjective {
            text: "Smelt a first ingot",
            done: ObjectiveDone::Quest(3),
        },
        PhaseObjective {
            text: "Smelt steel (iron + coal)",
            done: ObjectiveDone::Quest(4),
        },
    ],
    // P2 — Steam (entered by M1).
    &[PhaseObjective {
        text: "Build the steam turbine",
        done: ObjectiveDone::Quest(7),
    }],
    // P3 — Solar & electronics (entered by M3).
    &[
        PhaseObjective {
            text: "Produce a circuit board",
            done: ObjectiveDone::Quest(8),
        },
        PhaseObjective {
            text: "Place a solar panel (M3)",
            done: ObjectiveDone::Quest(9),
        },
    ],
    // P4 — Advanced & nuclear (entered by M4).
    &[PhaseObjective {
        text: "Produce a processor (M4)",
        done: ObjectiveDone::Quest(10),
    }],
    // P5 — Rocket: F18/F19 sinks are later waves; honest empty phase.
    &[],
];

/// The phase of a completed-milestone set (rule M1: order-independent).
pub fn phase_of(completed: &HashSet<u8>) -> u8 {
    if !completed.contains(&0) {
        return 0; // M0 Coal Discovery
    }
    if !completed.contains(&1) {
        return 1; // M1 Steam Power
    }
    if !completed.contains(&3) {
        return 2; // M3 Renewable Energy (solar)
    }
    if !completed.contains(&4) {
        return 3; // M4 Advanced Electronics
    }
    if completed.contains(&5) || completed.contains(&6) {
        return 5; // reactor / rocket sinks (later waves)
    }
    4
}

/// The guidance view of one player: phase + objective progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuidanceView {
    pub phase: u8,
    pub obj_done: u32,
    pub obj_total: u32,
}

/// Evaluate the guidance view for a player: phase from the milestone set,
/// objectives from the feat completion set / milestone set.
pub fn guidance_view(
    phase: u8,
    completed_quests: &[u16],
    completed_milestones: &HashSet<u8>,
) -> GuidanceView {
    let objectives = PHASE_OBJECTIVES[phase as usize];
    let obj_done = objectives
        .iter()
        .filter(|o| match o.done {
            ObjectiveDone::Quest(id) => completed_quests.contains(&id),
            ObjectiveDone::Milestone(id) => completed_milestones.contains(&id),
        })
        .count() as u32;
    GuidanceView {
        phase,
        obj_done,
        obj_total: objectives.len() as u32,
    }
}
