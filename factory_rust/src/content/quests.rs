// Quest / feat ("hauts fait") content table — fail-closed, like recipes.
//
// A feat is a counter over ONE event source plus a completion set (the mini
// engine in `sim/quests.rs`): no quest graphs, no timers, no dialogue. The
// table below is the whole content surface; later gameplay feeds new rows and
// new `QuestKind` variants (the extension point), never a separate system.
//
// Names resolve through the F03 unified registries at load: unknown item or
// node names, zero targets and duplicate ids are load errors — the engine
// refuses to start on broken quest content instead of running a degraded
// table (same contract as `content/recipes.rs`).

use super::item_registry;
use super::node_defs::node_registry;

/// What a feat counts. Each variant maps to an event source the engine
/// already has (bridge-pushed dig/place/craft/inventory/hand events, or the
/// sim pull counters: produced items, built machines, discovered ores,
/// completed milestones).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestKind {
    /// A node was dug (bridge-pushed F07 dig result, by node name).
    NodeDug(&'static str),
    /// A node was placed (bridge-pushed F01/F03 placement, by node name).
    NodePlaced(&'static str),
    /// An item was crafted through the engine craft grid (item id).
    ItemCrafted(u16),
    /// An item was produced by a machine cycle (sim pull: total_produced).
    ItemProduced(u16),
    /// The player holds at least N of an item (bridge-pushed inventory
    /// snapshot / hand events).
    ItemCount(u16),
    /// A progression milestone completed (sim pull: completed_milestones).
    Milestone(u8),
}

/// One feat definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestDef {
    pub id: u16,
    pub title: &'static str,
    pub description: &'static str,
    pub kind: QuestKind,
    pub target: u32,
}

/// A content-load failure (fail-closed: the load never degrades).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestLoadError {
    pub message: String,
}

fn item_id(name: &str) -> Result<u16, QuestLoadError> {
    let id = item_registry().name_to_id(name);
    if id == 0 {
        return Err(QuestLoadError {
            message: format!("unknown quest item: {name}"),
        });
    }
    Ok(id)
}

fn check_node(name: &str) -> Result<(), QuestLoadError> {
    if node_registry().get(name).is_none() {
        return Err(QuestLoadError {
            message: format!("unknown quest node: {name}"),
        });
    }
    Ok(())
}

fn check_milestone(id: u8) -> Result<(), QuestLoadError> {
    if !super::progression::load_milestones()
        .iter()
        .any(|m| m.id == id)
    {
        return Err(QuestLoadError {
            message: format!("unknown quest milestone: {id}"),
        });
    }
    Ok(())
}

/// Validate one def (names resolve, target positive) — fail closed.
pub(crate) fn validate(def: &QuestDef) -> Result<(), QuestLoadError> {
    if def.target == 0 {
        return Err(QuestLoadError {
            message: format!("quest {}: zero target", def.id),
        });
    }
    match def.kind {
        QuestKind::NodeDug(name) | QuestKind::NodePlaced(name) => check_node(name),
        QuestKind::ItemCrafted(id) | QuestKind::ItemProduced(id) | QuestKind::ItemCount(id) => {
            // The id must exist in the registry (fail-closed on unknown ids).
            if item_registry().id_to_name(id).is_empty() {
                return Err(QuestLoadError {
                    message: format!("quest {}: unknown item id {}", def.id, id),
                });
            }
            Ok(())
        }
        QuestKind::Milestone(id) => check_milestone(id),
    }
}

/// The feat table (registration order = published id order).
pub fn load_quests() -> Result<Vec<QuestDef>, QuestLoadError> {
    let defs = vec![
        QuestDef {
            id: 0,
            title: "First wood",
            description: "Chop a tree trunk by hand.",
            kind: QuestKind::NodeDug("factuanti:tree_trunk"),
            target: 1,
        },
        QuestDef {
            id: 1,
            title: "First stone",
            description: "Mine stone with the pickaxe to open the gate.",
            kind: QuestKind::NodeDug("factuanti:stone"),
            target: 1,
        },
        QuestDef {
            id: 2,
            title: "First coal",
            description: "Descend and mine a coal deposit (M0).",
            kind: QuestKind::NodeDug("factuanti:ore_coal"),
            target: 1,
        },
        QuestDef {
            id: 3,
            title: "First ingot",
            description: "Smelt iron ore in a furnace.",
            kind: QuestKind::ItemProduced(item_id("factuanti:iron_ingot")?),
            target: 1,
        },
        QuestDef {
            id: 4,
            title: "First steel",
            description: "Smelt iron + coal into steel.",
            kind: QuestKind::ItemProduced(item_id("factuanti:steel_ingot")?),
            target: 1,
        },
        QuestDef {
            id: 5,
            title: "First generator",
            description: "Place a coal generator.",
            kind: QuestKind::NodePlaced("factuanti:generator_coal"),
            target: 1,
        },
        QuestDef {
            id: 6,
            title: "First furnace",
            description: "Place an MK1 furnace.",
            kind: QuestKind::NodePlaced("factuanti:furnace_mk1"),
            target: 1,
        },
        QuestDef {
            id: 7,
            title: "First turbine",
            description: "Build a steam turbine (M1).",
            kind: QuestKind::NodePlaced("factuanti:steam_turbine"),
            target: 1,
        },
        QuestDef {
            id: 8,
            title: "First circuit",
            description: "Produce a circuit board at the assembler.",
            kind: QuestKind::ItemProduced(item_id("factuanti:circuit_board")?),
            target: 1,
        },
        QuestDef {
            id: 9,
            title: "First solar panel",
            description: "Produce and place a solar panel (M3).",
            kind: QuestKind::NodePlaced("factuanti:solar_panel"),
            target: 1,
        },
        QuestDef {
            id: 10,
            title: "First processor",
            description: "Produce a processor (M4).",
            kind: QuestKind::ItemProduced(item_id("factuanti:processor")?),
            target: 1,
        },
        QuestDef {
            id: 11,
            title: "Wooden pickaxe",
            description: "Craft a wooden pickaxe at the craft grid.",
            kind: QuestKind::ItemCrafted(item_id("factuanti:pickaxe_wood")?),
            target: 1,
        },
        QuestDef {
            id: 12,
            title: "Steam power (M1)",
            description: "Reach the steam power milestone.",
            kind: QuestKind::Milestone(1),
            target: 1,
        },
        QuestDef {
            id: 13,
            title: "27 stone",
            description: "Stock 27 stone for the Tier-1 bootstrap.",
            kind: QuestKind::ItemCount(item_id("factuanti:stone")?),
            target: 27,
        },
        QuestDef {
            id: 14,
            title: "First furnace",
            description: "Craft a furnace at the craft grid (8 stone).",
            kind: QuestKind::ItemCrafted(item_id("factuanti:furnace_mk1")?),
            target: 1,
        },
        QuestDef {
            id: 15,
            title: "First generator",
            description: "Craft a generator at the craft grid (9 stone).",
            kind: QuestKind::ItemCrafted(item_id("factuanti:generator_coal")?),
            target: 1,
        },
        QuestDef {
            id: 16,
            title: "First purifier",
            description: "Craft a purifier at the craft grid (6 stone).",
            kind: QuestKind::ItemCrafted(item_id("factuanti:purifier_mk1")?),
            target: 1,
        },
        QuestDef {
            id: 17,
            title: "First concentrate",
            description:
                "Run the purifier: 4 raw ore become the metal concentrate the furnace smelts.",
            kind: QuestKind::ItemProduced(item_id("factuanti:iron_ore")?),
            target: 1,
        },
    ];
    for def in &defs {
        validate(def)?;
    }
    let mut seen = std::collections::HashSet::new();
    for def in &defs {
        if !seen.insert(def.id) {
            return Err(QuestLoadError {
                message: format!("duplicate quest id {}", def.id),
            });
        }
    }
    Ok(defs)
}
