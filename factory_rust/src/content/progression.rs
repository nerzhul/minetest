// Progression milestones (phase 6) — aligned with the coal -> rocket vision.
//
// Item ids referenced in unlocks use the content/items.rs registry (phase
// 6). Tracking (discoveries, production, EU, machines built) lives in
// FactorySim; check_milestones() pushes MilestoneReached deltas that the C++
// broadcasts in chat.
//
// NOTE: messages are stable `&'static CStr` (CString::leak in a OnceLock) —
// the delta payload carries a null-terminated C pointer (String::as_ptr() is
// NOT null-terminated).

use std::ffi::{CStr, CString};
use std::sync::OnceLock;

pub struct Milestone {
    pub id: u8,
    // Reserved for a future tech-tree UI; only `id`, `condition` and
    // `unlock.message` are consumed today (the C++ broadcasts the message).
    #[allow(dead_code)]
    pub name: &'static str,
    #[allow(dead_code)]
    pub description: &'static str,

    pub condition: MilestoneCondition,

    pub unlock: MilestoneUnlocks,
}

#[derive(Clone, Copy)]
pub enum MilestoneCondition {
    /// The player discovered an ore type (mined >= 1).
    DiscoverOre(u16), // ore item_id
    /// The player produced a cumulative amount of an item.
    ProduceItem(u16, u32), // item_id, amount
    /// The player produced a cumulative total of EU.
    ProducePower(u64),
    /// The player built a node type.
    BuildMachine(&'static str), // node name
    /// F10 functional sink (guide 11b): F18 reports actual committed reactor
    /// EU production. Never matches the current event tracking, so it stays
    /// inert until F18 lands — no placeholder reactor node is referenced.
    ReactorPower,
    /// F10 functional sink: F19 reports actual committed rocket launch. Inert
    /// until F19 lands — no placeholder rocket node is referenced.
    RocketLaunched,
}

pub struct MilestoneUnlocks {
    /// Highest item tier this milestone unlocks (rule U1). The progression
    /// ceiling is the maximum `unlocks_up_to_tier` over completed milestones
    /// (rule M1 makes completion order irrelevant). Replaces the former
    /// per-item unlock list, which named only concentrate ids and would have
    /// permanently locked every raw ore (guide 11b §0.5).
    pub unlocks_up_to_tier: u8,
    /// Message shown to the player (broadcast in chat by the C++).
    /// Stable null-terminated `CStr` (see message_cstrs()).
    pub message: &'static CStr,
}

/// Raw message texts (source of truth).
const MESSAGE_TEXTS: [&str; 7] = [
    "Coal found! Tier 1 unlocked: furnace, purifier and coal generator. \
     Steam power unlocks at tier 2 — produce 10,000 EU to electrify the grid.",
    "Steam power online! Electric machines unlocked. \
     Explore deeper for limestone and silica.",
    "Grid stabilized! Solar panels and batteries unlocked. \
     Silver deposits detected at medium depth.",
    "Solar power online! Gold deposits detected deep underground. \
     Advanced electronics unlocked.",
    "Processing power achieved! Uranium deposits detected \
     at extreme depth. Nuclear era approaching.",
    "Nuclear power online! Rocket parts unlocked. \
     Build the launch pad and assemble the rocket.",
    "LIFTOFF! We have reached the Moon. \
     Mission accomplished!",
];

static MESSAGE_CSTRS: OnceLock<Vec<&'static CStr>> = OnceLock::new();

/// Stable null-terminated messages for FFI deltas — CString::leak
/// (7 small strings, live for the whole process).
fn message_cstrs() -> &'static [&'static CStr] {
    MESSAGE_CSTRS.get_or_init(|| {
        MESSAGE_TEXTS
            .iter()
            .map(|t| {
                let cstr = CString::new(*t)
                    .expect("milestone message contains NUL")
                    .into_boxed_c_str();
                // leak -> stable address for the whole process lifetime
                // (FFI deltas carry pointers).
                Box::leak(cstr) as &'static CStr
            })
            .collect()
    })
}

pub fn load_milestones() -> Vec<Milestone> {
    let msgs = message_cstrs();
    // Ceiling table (guide 11b §F10): each milestone raises the progression
    // ceiling to `unlocks_up_to_tier`. The ceiling is the max over completed
    // milestones, so completion order is irrelevant (rule M1).
    vec![
        Milestone {
            id: 0,
            name: "Coal Discovery",
            description: "Discover a coal deposit underground",
            condition: MilestoneCondition::DiscoverOre(2), // coal
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 1, // tier 1: iron/copper/limestone + raw ores
                message: msgs[0],
            },
        },
        Milestone {
            id: 1,
            name: "Steam Power",
            description: "Build a boiler and steam turbine",
            condition: MilestoneCondition::BuildMachine("factuanti:steam_turbine"),
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 2,
                message: msgs[1],
            },
        },
        Milestone {
            id: 2,
            name: "Electrification",
            description: "Produce 10,000 EU total",
            condition: MilestoneCondition::ProducePower(10_000),
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 2,
                message: msgs[2],
            },
        },
        Milestone {
            id: 3,
            name: "Renewable Energy",
            description: "Build a solar panel",
            condition: MilestoneCondition::BuildMachine("factuanti:solar_panel"),
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 3,
                message: msgs[3],
            },
        },
        Milestone {
            id: 4,
            name: "Advanced Electronics",
            description: "Produce a processor",
            condition: MilestoneCondition::ProduceItem(73, 1), // processor
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 3,
                message: msgs[4],
            },
        },
        Milestone {
            id: 5,
            name: "Nuclear Power",
            description: "Reactor EU online (F18 functional sink)",
            // F10: inert functional sink — F18 reports actual committed reactor
            // EU production. No placeholder reactor node is referenced.
            condition: MilestoneCondition::ReactorPower,
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 4,
                message: msgs[5],
            },
        },
        Milestone {
            id: 6,
            name: "Moon Shot",
            description: "Rocket launched (F19 functional sink)",
            // F10: inert functional sink — F19 reports actual committed rocket
            // launch. No placeholder rocket node is referenced.
            condition: MilestoneCondition::RocketLaunched,
            unlock: MilestoneUnlocks {
                unlocks_up_to_tier: 4,
                message: msgs[6],
            },
        },
    ]
}

// === Progression rules (F10, guide 11b) =====================================
//
// Pure functions over the ceiling + content tiers: the single Rust rule engine
// for unlocks (rules U1/U2/U3). ENFORCED (F10): the C++ adapter refuses locked
// placements (factory_node_unlocked_locked), crafts (factory_item_unlocked_locked
// beside the engine's own recipe match) and recipe selections (set_machine_recipe
// + the formspec submit revalidation) before any mutation — these rules are the
// single source of truth; no C++ unlock parser or table exists.

/// The progression ceiling: the maximum `unlocks_up_to_tier` over completed
/// milestones (0 if none). The maximum makes completion order irrelevant
/// (rule M1) — completing M3 before M1 still yields ceiling 3.
pub fn tech_ceiling(completed: &std::collections::HashSet<u8>) -> u8 {
    load_milestones()
        .iter()
        .filter(|m| completed.contains(&m.id))
        .map(|m| m.unlock.unlocks_up_to_tier)
        .max()
        .unwrap_or(0)
}

/// Rule U1: an item is unlocked iff its tier is 0 (always available) or
/// `<= ceiling`. The tier is resolved through the F03 unified registry, never a
/// local map. An unknown id fails closed (locked).
pub fn item_unlocked(item_id: u16, ceiling: u8) -> bool {
    match crate::content::item_registry().get(item_id) {
        Some(item) => item.tier == 0 || item.tier <= ceiling,
        None => false,
    }
}

/// Rule U3: a node is placeable iff its `unlock_tier` is 0 (always placeable)
/// or `<= ceiling`.
pub fn node_placeable(unlock_tier: u8, ceiling: u8) -> bool {
    unlock_tier == 0 || unlock_tier <= ceiling
}

/// Rule U2 (item part): a recipe is unlocked iff every used item input/output
/// is unlocked (rule U1). Fluid requirements (water/steam once their pump/
/// boiler is unlocked) are the caller's concern — the F11 fluid network carries
/// them; this covers the item slots only.
pub fn recipe_items_unlocked(item_ids: &[u16], ceiling: u8) -> bool {
    item_ids.iter().all(|&id| item_unlocked(id, ceiling))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(ids: &[u8]) -> std::collections::HashSet<u8> {
        ids.iter().copied().collect()
    }

    #[test]
    fn tech_ceiling_is_max_and_order_independent() {
        // No milestones -> ceiling 0.
        assert_eq!(tech_ceiling(&completed(&[])), 0);
        // M0 raises the ceiling to 1.
        assert_eq!(tech_ceiling(&completed(&[0])), 1);
        // The ceiling is the MAX over completed milestones (rule M1 makes the
        // completion order irrelevant).
        assert_eq!(tech_ceiling(&completed(&[0, 1])), 2);
        assert_eq!(tech_ceiling(&completed(&[1, 2])), 2);
        // Out-of-order: M3 alone (ceiling 3) wins even without M0-M2.
        assert_eq!(tech_ceiling(&completed(&[3])), 3);
        assert_eq!(tech_ceiling(&completed(&[0, 1, 2, 3, 4])), 3);
        // M5/M6 would raise it to 4, but they are inert sinks in F10; this
        // checks the ceiling math for a synthetically completed sink.
        assert_eq!(tech_ceiling(&completed(&[5])), 4);
    }

    #[test]
    fn rule_u1_item_unlocked_tier_boundaries() {
        // coal (2) is tier 0 -> always unlocked, even at ceiling 0.
        assert!(item_unlocked(2, 0));
        // iron_ore (10) is tier 1 -> locked at ceiling 0, unlocked at >= 1.
        assert!(!item_unlocked(10, 0));
        assert!(item_unlocked(10, 1));
        assert!(item_unlocked(10, 4));
        // An unknown id fails closed (locked), never a fabricated unlock.
        assert!(!item_unlocked(60000, 4));
    }

    #[test]
    fn rule_u1_node_backed_item_tiers_mirror_nodes() {
        // A node-backed item's unified-registry tier MUST mirror the node's
        // unlock_tier: the F10 rule-U2 gates (the craft veto beside the
        // engine recipe match, and recipe selection) resolve a node item
        // through this registry, so a hardcoded tier 0 would make every
        // machine craftable at ceiling 0 (the f10-gates spike caught exactly
        // that: a locked furnace_mk1 craft succeeded).
        // chest (320) is a tier-0 node -> always unlocked.
        assert!(item_unlocked(320, 0));
        // furnace_mk1 (301), steam_turbine (316) and boiler (309) are tier-1
        // nodes -> locked at ceiling 0, unlocked at >= 1.
        assert!(!item_unlocked(301, 0));
        assert!(item_unlocked(301, 1));
        assert!(!item_unlocked(316, 0));
        assert!(item_unlocked(316, 1));
        assert!(!item_unlocked(309, 0));
        assert!(item_unlocked(309, 1));
    }

    #[test]
    fn steel_and_furnace_mk2_are_tier2_gated() {
        // Owner decision (session 4): steel + furnace_mk2 moved from tier 1
        // to tier 2; every steel-consuming recipe/craft re-gates through
        // U1/U2 (the steam_turbine craft needs steel×2, so M1 is reachable
        // only at ceiling 2 — M2 stays doable with the tier-1 coal generator
        // and rule M1 makes the completion order irrelevant).
        let items = crate::content::item_registry();
        let steel = items.name_to_id("factuanti:steel_ingot");
        assert_ne!(steel, 0);
        assert!(!item_unlocked(steel, 1));
        assert!(item_unlocked(steel, 2));
        // The mk2 node item mirrors the node's unlock_tier (rules U1/U3).
        let mk2 = items.name_to_id("factuanti:furnace_mk2");
        assert_ne!(mk2, 0);
        assert!(!item_unlocked(mk2, 1));
        assert!(item_unlocked(mk2, 2));
        let node = crate::content::node_registry()
            .all()
            .iter()
            .find(|n| n.name == "factuanti:furnace_mk2")
            .expect("furnace_mk2 node");
        assert!(!node_placeable(node.unlock_tier, 1));
        assert!(node_placeable(node.unlock_tier, 2));
        let iron = items.name_to_id("factuanti:iron_ingot");
        let coal = items.name_to_id("factuanti:coal");
        assert!(!recipe_items_unlocked(&[iron, coal, steel], 1));
        assert!(recipe_items_unlocked(&[iron, coal, steel], 2));
    }

    #[test]
    fn rule_u3_node_placeable_tier_boundaries() {
        // Tier 0 is always placeable.
        assert!(node_placeable(0, 0));
        // Tier N is placeable iff N <= ceiling.
        assert!(!node_placeable(1, 0));
        assert!(node_placeable(1, 1));
        assert!(!node_placeable(2, 1));
        assert!(node_placeable(2, 2));
    }

    #[test]
    fn rule_u2_recipe_items_unlocked() {
        // coal (tier 0) + iron_ore (tier 1): locked at ceiling 0, open at >= 1.
        assert!(!recipe_items_unlocked(&[2, 10], 0));
        assert!(recipe_items_unlocked(&[2, 10], 1));
        // An empty recipe (no item slots) is trivially unlocked.
        assert!(recipe_items_unlocked(&[], 0));
    }

    #[test]
    fn milestone_ids_ceilings_and_sinks_are_stable() {
        let ms = load_milestones();
        assert_eq!(ms.len(), 7, "milestone IDs 0-6 stay stable");
        let ceilings: Vec<u8> = ms.iter().map(|m| m.unlock.unlocks_up_to_tier).collect();
        // Guide 11b ceiling table: M0=1, M1=2, M2=2, M3=3, M4=3, M5=4, M6=4.
        assert_eq!(ceilings, vec![1, 2, 2, 3, 3, 4, 4]);
        // M5/M6 are inert functional sinks — no placeholder node conditions.
        assert!(matches!(ms[5].condition, MilestoneCondition::ReactorPower));
        assert!(matches!(
            ms[6].condition,
            MilestoneCondition::RocketLaunched
        ));
    }
}
