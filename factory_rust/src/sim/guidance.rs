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
    // P0 — Survival: wood, the pickaxe craft, the stone gate, the first coal.
    // The order is binding (roadmap decision 2026-12-28): wood -> wooden
    // pickaxe -> stone -> coal/M0. The pickaxe objective precedes "Mine
    // stone" because the stone gate requires the pickaxe; the craft-backed
    // objectives carry no baked-in recipe hint — `objective_display_text`
    // sources it from the craft table so the guide never drifts.
    &[
        PhaseObjective {
            text: "Chop wood — punch a tree trunk by hand",
            done: ObjectiveDone::Quest(0),
        },
        PhaseObjective {
            text: "Craft a wooden pickaxe",
            done: ObjectiveDone::Quest(11),
        },
        PhaseObjective {
            text: "Mine stone — equip the pickaxe, mine a stone block",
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
            text: "Craft a furnace",
            done: ObjectiveDone::Quest(14),
        },
        PhaseObjective {
            text: "Craft a purifier",
            done: ObjectiveDone::Quest(16),
        },
        PhaseObjective {
            text: "Purify ore -> concentrate + gangue in the purifier",
            done: ObjectiveDone::Quest(17),
        },
        PhaseObjective {
            text: "Craft a generator",
            done: ObjectiveDone::Quest(15),
        },
        PhaseObjective {
            text: "Place a generator — then drag coal into its input to power the grid",
            done: ObjectiveDone::Quest(5),
        },
        PhaseObjective {
            text: "Smelt a first ingot — furnace: concentrate + coal fuel",
            done: ObjectiveDone::Quest(3),
        },
        PhaseObjective {
            text: "Smelt steel — iron + coal in the mk2 furnace (tier 2)",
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

/// The human-readable name of a phase index (guide form + phase HUD).
pub fn phase_name(phase: u8) -> &'static str {
    const NAMES: [&str; 6] = [
        "Phase 0 — Survival",
        "Phase 1 — Coal & Tier-1",
        "Phase 2 — Steam",
        "Phase 3 — Solar & electronics",
        "Phase 4 — Advanced & nuclear",
        "Phase 5 — Rocket (later waves)",
    ];
    NAMES[if phase < 6 { phase as usize } else { 5 }]
}

/// The same names as NUL-terminated static byte strings: the FFI boundary
/// MUST hand over terminated strings (`str::as_ptr` does not guarantee a
/// terminator and the C++ side would read into adjacent memory).
pub fn phase_name_cstr(phase: u8) -> &'static [u8] {
    const NAMES: [&[u8]; 6] = [
        b"Phase 0 \xe2\x80\x94 Survival\0",
        b"Phase 1 \xe2\x80\x94 Coal & Tier-1\0",
        b"Phase 2 \xe2\x80\x94 Steam\0",
        b"Phase 3 \xe2\x80\x94 Solar & electronics\0",
        b"Phase 4 \xe2\x80\x94 Advanced & nuclear\0",
        b"Phase 5 \xe2\x80\x94 Rocket (later waves)\0",
    ];
    NAMES[if phase < 6 { phase as usize } else { 5 }]
}

/// Refusal-feedback reason codes (T0.1): the values the C++ bridge passes to
/// `factory_refusal_feedback`. Rust owns the text and the once-per-session
/// dedup; the bridge only presents the returned chat line.
pub const REFUSAL_PICKAXE_REQUIRED: u8 = 0;
pub const REFUSAL_LOCKED: u8 = 1;
pub const REFUSAL_INVENTORY_VETO: u8 = 2;

/// The refusal-feedback chat texts as NUL-terminated static byte strings (the
/// FFI boundary must hand over terminated strings). An unknown reason maps to
/// the empty slice, which `FactorySim::refusal_feedback` treats as fail-closed.
pub fn refusal_text_cstr(reason: u8) -> &'static [u8] {
    match reason {
        REFUSAL_PICKAXE_REQUIRED => {
            b"Pickaxe required \xe2\x80\x94 bare hands cannot mine stone or ore.\0"
        }
        REFUSAL_LOCKED => {
            b"Locked until M0 (Coal Discovery) \xe2\x80\x94 the ceiling lifts with your first coal.\0"
        }
        REFUSAL_INVENTORY_VETO => {
            b"Inventory edit refused \xe2\x80\x94 machine output lists are read-only.\0"
        }
        _ => b"",
    }
}

/// Pretty item name for the player-facing guide: the `factuanti:` namespace
/// prefix removed and `_` -> space (the same convention as the logistics
/// dropdowns). Item names are `[a-z0-9_]`, so the result is formspec-safe
/// (no `]`, `;` or `,`).
fn pretty_item_name(name: &str) -> String {
    name.strip_prefix("factuanti:")
        .unwrap_or(name)
        .replace('_', " ")
        .to_string()
}

/// The display text of an objective: craft-backed objectives carry their
/// recipe summary (inputs + counts) straight from the shipped player-craft
/// table — the same source the engine registers the craft-grid recipes from —
/// so the guide never drifts from the balance ("3x wood at the craft grid
/// (I)"), whatever the static objective text says. Player crafts are NOT in
/// the machine-recipe registry, so the craft table is the only correct
/// source for them.
pub fn objective_display_text(sim: &super::FactorySim, obj: &PhaseObjective) -> String {
    let ObjectiveDone::Quest(id) = obj.done else {
        return obj.text.to_string();
    };
    let Some(def) = sim.quest_defs().iter().find(|d| d.id == id) else {
        return obj.text.to_string();
    };
    let crate::content::quests::QuestKind::ItemCrafted(item) = def.kind else {
        return obj.text.to_string();
    };
    let item_name = crate::content::item_registry().id_to_name(item);
    let Some(craft) = crate::content::crafts::load_all_crafts()
        .into_iter()
        .find(|c| c.output == item_name)
    else {
        return obj.text.to_string();
    };
    let parts: Vec<String> = craft
        .inputs
        .iter()
        .map(|(name, count)| format!("{}x {}", count, pretty_item_name(name)))
        .collect();
    if parts.is_empty() {
        return obj.text.to_string();
    }
    format!("{} — {} at the craft grid (I)", obj.text, parts.join(" + "))
}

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
