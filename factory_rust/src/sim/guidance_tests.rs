// Guidance / quest-engine tests (guidance plan G0/Q0): completions, pull
// sources, idempotence, phase transitions, persistence round-trip and the
// fail-closed content contract.

use super::guidance;
use super::machine::{MachineAccess, MachineType};
use super::quests::QuestEvent;
use super::BlockPos;
use super::FactorySim;
use crate::content::quests::{load_quests, validate, QuestDef, QuestKind, QuestLoadError};

fn make_sim() -> FactorySim {
    FactorySim::new(4)
}

fn item_id(name: &str) -> u16 {
    crate::content::item_registry().name_to_id(name)
}

#[test]
fn quest_completes_on_pushed_dig_and_is_idempotent() {
    let mut sim = make_sim();
    sim.guidance_join("alice");
    let trunk = "factuanti:tree_trunk";
    let newly = sim.quest_event(
        "alice",
        &QuestEvent::NodeDug {
            node: trunk.to_string(),
        },
    );
    assert_eq!(newly, vec![0], "the first trunk completes «Premier bois»");
    let state = sim.quest_book().unwrap().state("alice").unwrap();
    assert_eq!(state.pushed.get(&0), Some(&1));
    let again = sim.quest_event(
        "alice",
        &QuestEvent::NodeDug {
            node: trunk.to_string(),
        },
    );
    assert!(again.is_empty(), "a completed feat never re-completes");
    let state = sim.quest_book().unwrap().state("alice").unwrap();
    assert_eq!(state.pushed.get(&0), Some(&2), "the counter keeps counting");
    assert!(state.completed.contains(&0));
}

#[test]
fn quest_pulls_produced_milestones_and_discovered_ores() {
    let mut sim = make_sim();
    sim.guidance_join("bob");
    // Production pull: steel produced => «Premier acier».
    sim.total_produced
        .insert(item_id("factuanti:steel_ingot"), 1);
    let newly = sim.quest_event("bob", &QuestEvent::HandSwap { item: 0 });
    assert!(newly.contains(&4), "steel production completes the feat");
    // Milestone pull: M1 completed => «Vapeur (M1)».
    sim.completed_milestones.insert(1);
    let newly = sim.quest_event("bob", &QuestEvent::HandSwap { item: 0 });
    assert!(newly.contains(&12), "milestone pull completes the feat");
    // NodeDug rides the bridge push (F07 chokepoint): a coal-ore dig
    // completes «Premier charbon».
    let newly = sim.quest_event(
        "bob",
        &QuestEvent::NodeDug {
            node: "factuanti:ore_coal".to_string(),
        },
    );
    assert!(newly.contains(&2), "the coal-ore dig completes the feat");
}

#[test]
fn quest_inventory_snapshot_is_not_cumulative() {
    let mut sim = make_sim();
    sim.guidance_join("carol");
    let stone = item_id("factuanti:stone");
    let newly = sim.quest_event(
        "carol",
        &QuestEvent::Inventory {
            item: stone,
            count: 27,
        },
    );
    assert!(newly.contains(&13), "27 stone completes «27 pierres»");
    // A smaller snapshot overwrites the counter but cannot un-complete.
    sim.quest_event(
        "carol",
        &QuestEvent::Inventory {
            item: stone,
            count: 10,
        },
    );
    let state = sim.quest_book().unwrap().state("carol").unwrap();
    assert_eq!(state.pushed.get(&13), Some(&10));
    assert!(state.completed.contains(&13));
}

#[test]
fn hand_swap_tracks_the_held_item() {
    let mut sim = make_sim();
    sim.guidance_join("dave");
    let pick = item_id("factuanti:pickaxe_wood");
    sim.quest_event("dave", &QuestEvent::HandSwap { item: pick });
    let state = sim.quest_book().unwrap().state("dave").unwrap();
    assert_eq!(state.held, pick);
}

#[test]
fn guidance_phases_advance_only_on_milestones() {
    let mut completed = std::collections::HashSet::new();
    assert_eq!(guidance::phase_of(&completed), 0);
    completed.insert(0); // M0 coal discovery
    assert_eq!(guidance::phase_of(&completed), 1);
    completed.insert(1); // M1 steam power
    assert_eq!(guidance::phase_of(&completed), 2);
    completed.insert(3); // M3 solar
    assert_eq!(guidance::phase_of(&completed), 3);
    completed.insert(4); // M4 advanced
    assert_eq!(guidance::phase_of(&completed), 4);
    // Rule M1: order independence — M2 (id 2) changes nothing.
    completed.insert(2);
    assert_eq!(guidance::phase_of(&completed), 4);
}

#[test]
fn guidance_view_tracks_objective_progress() {
    let mut sim = make_sim();
    sim.guidance_join("erin");
    let view0 = sim.guidance_view("erin");
    assert_eq!(view0.phase, 0);
    assert_eq!(view0.obj_done, 0);
    assert_eq!(view0.obj_total, 3, "P0 has three objectives");
    // Complete the two P0 feats: progress moves.
    sim.quest_event(
        "erin",
        &QuestEvent::NodeDug {
            node: "factuanti:tree_trunk".to_string(),
        },
    );
    sim.quest_event(
        "erin",
        &QuestEvent::NodeDug {
            node: "factuanti:stone".to_string(),
        },
    );
    let view1 = sim.guidance_view("erin");
    assert_eq!(view1.obj_done, 2);
    // M0 fires: the phase advances and P0 objectives reset to the new phase.
    sim.completed_milestones.insert(0);
    let view2 = sim.guidance_view("erin");
    assert_eq!(view2.phase, 1);
    assert_eq!(view2.obj_total, 4, "P1 has four objectives");
    assert_eq!(view2.obj_done, 0);
}

#[test]
fn quest_state_survives_the_persistence_round_trip() {
    let mut sim = make_sim();
    sim.guidance_join("frank");
    sim.quest_event(
        "frank",
        &QuestEvent::NodeDug {
            node: "factuanti:tree_trunk".to_string(),
        },
    );
    sim.quest_event("frank", &QuestEvent::HandSwap { item: 7 });
    let sections = sim.capture_persistence_sections().expect("capture");
    let bytes = sections
        .iter()
        .find(|s| s.section_id == 8)
        .expect("section 8 (quests) captured")
        .bytes
        .clone();
    let decoded = crate::sim::persistence::sections::QuestsSection::from_canonical_bytes(&bytes)
        .expect("decode");
    assert_eq!(decoded.quests.len(), 1);
    let record = &decoded.quests[0];
    assert_eq!(record.player, "frank");
    assert_eq!(record.held, 7);
    assert!(record.completed.contains(&0));
    assert!(record.pushed.contains(&(0, 1)));

    // Restore into a fresh sim and check the state comes back.
    let mut fresh = make_sim();
    fresh
        .restore_persistence_sections(&sections)
        .expect("restore");
    let state = fresh.quest_book().unwrap().state("frank").unwrap();
    assert_eq!(state.held, 7);
    assert!(state.completed.contains(&0));
}

#[test]
fn quest_content_fails_closed() {
    // The shipped table loads.
    assert!(load_quests().is_ok());
    // Unknown node name.
    let bad = QuestDef {
        id: 99,
        title: "t",
        description: "d",
        kind: QuestKind::NodeDug("factuanti:not_a_node"),
        target: 1,
    };
    assert!(validate(&bad).is_err());
    // Unknown item id.
    let bad = QuestDef {
        id: 99,
        title: "t",
        description: "d",
        kind: QuestKind::ItemProduced(65000),
        target: 1,
    };
    assert!(validate(&bad).is_err());
    // Unknown milestone.
    let bad = QuestDef {
        id: 99,
        title: "t",
        description: "d",
        kind: QuestKind::Milestone(200),
        target: 1,
    };
    assert!(validate(&bad).is_err());
    // Zero target.
    let bad = QuestDef {
        id: 99,
        title: "t",
        description: "d",
        kind: QuestKind::NodeDug("factuanti:stone"),
        target: 0,
    };
    assert!(validate(&bad).is_err());
    // The error carries the reason.
    let err: QuestLoadError = validate(&bad).expect_err("zero target fails");
    assert!(err.message.contains("zero target"));
}

#[test]
fn machine_owner_access_and_formspec_gating() {
    let mut sim = make_sim();
    let pos = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(pos, MachineType::Furnace);
    // Default: unowned, access All — anyone views and operates.
    assert_eq!(sim.machines.get(&pos).unwrap().access, MachineAccess::All);
    assert!(sim.machine_access_allows_view(pos, "anyone"));
    assert!(sim.machine_access_allows_modify(pos, "anyone"));
    // Owner + Private: only the owner views/operates.
    sim.set_machine_owner(pos, "alice");
    sim.set_machine_access(pos, MachineAccess::Private);
    assert!(sim.machine_access_allows_view(pos, "alice"));
    assert!(!sim.machine_access_allows_view(pos, "bob"));
    assert!(!sim.machine_access_allows_modify(pos, "bob"));
    // Read: everyone views, only the owner operates.
    sim.set_machine_access(pos, MachineAccess::Read);
    assert!(sim.machine_access_allows_view(pos, "bob"));
    assert!(!sim.machine_access_allows_modify(pos, "bob"));
    // Formspec gating: Private hides from non-owners; Read is labels-only.
    let node = "factuanti:furnace_mk1";
    sim.set_machine_access(pos, MachineAccess::Private);
    assert!(crate::ui::formspec::build_node_formspec_for(&sim, pos, node, "bob").is_none());
    let alice_full =
        crate::ui::formspec::build_node_formspec_for(&sim, pos, node, "alice").unwrap();
    assert!(
        alice_full.contains("access_list"),
        "owner sees the controls"
    );
    sim.set_machine_access(pos, MachineAccess::Read);
    let bob_read = crate::ui::formspec::build_node_formspec_for(&sim, pos, node, "bob").unwrap();
    assert!(
        !bob_read.contains("recipe_list"),
        "read view is labels-only"
    );
    assert!(
        !bob_read.contains("list["),
        "read view has no operable lists"
    );
    sim.set_machine_access(pos, MachineAccess::All);
    let bob_full = crate::ui::formspec::build_node_formspec_for(&sim, pos, node, "bob").unwrap();
    assert!(bob_full.contains("recipe_list"));
    assert!(
        !bob_full.contains("access_list"),
        "non-owner sees no controls"
    );
}

#[test]
fn machine_owner_survives_the_persistence_round_trip() {
    let mut sim = make_sim();
    let pos = BlockPos { x: 3, y: 1, z: -2 };
    sim.add_machine(pos, MachineType::Furnace);
    sim.set_machine_owner(pos, "alice");
    sim.set_machine_access(pos, MachineAccess::Read);
    let sections = sim.capture_persistence_sections().expect("capture");
    let mut fresh = make_sim();
    fresh.add_machine(pos, MachineType::Furnace);
    fresh
        .restore_persistence_sections(&sections)
        .expect("restore");
    assert_eq!(fresh.machine_owner(pos), "alice");
    assert_eq!(
        fresh.machines.get(&pos).unwrap().access,
        MachineAccess::Read
    );
}

#[test]
fn production_credit_attributes_to_the_machine_owner() {
    let mut sim = make_sim();
    sim.quest_join_player("alice");
    sim.quest_join_player("bob");
    let pos = BlockPos { x: 0, y: 0, z: 0 };
    sim.add_machine(pos, MachineType::Furnace);
    sim.set_machine_owner(pos, "alice");
    // The steel furnace recipe produces steel_ingot (unlocked first: the
    // steel recipe sits above the ceiling-0 baseline).
    sim.unlock_all_progression();
    let steel = item_id("factuanti:steel_ingot");
    let recipe = sim
        .recipes()
        .all()
        .iter()
        .find(|r| {
            r.machine_type == MachineType::Furnace && r.outputs.iter().any(|o| o.item == steel)
        })
        .expect("steel furnace recipe");
    sim.set_machine_recipe(pos, recipe.id);
    let machine = sim.machines.get_mut(&pos).expect("machine");
    machine.has_power = true;
    // Produce one steel: the owner is credited, not the bystander.
    sim.total_produced.insert(steel, 1);
    let queued = sim.credit_production();
    assert!(queued > 0);
    let completions = sim.quest_drain_completions();
    assert!(completions.iter().any(|(p, _)| p == "alice"));
    assert!(!completions.iter().any(|(p, _)| p == "bob"));
    // Unowned machine: every joined player is credited.
    sim.set_machine_owner(pos, "");
    sim.total_produced
        .insert(item_id("factuanti:iron_ingot"), 1);
    sim.credit_production();
    let completions = sim.quest_drain_completions();
    assert!(completions.iter().any(|(p, _)| p == "alice"));
    assert!(completions.iter().any(|(p, _)| p == "bob"));
}
