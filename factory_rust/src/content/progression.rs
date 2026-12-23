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
}

pub struct MilestoneUnlocks {
    // Items unlocked by the milestone. Not consumed yet (recipes are not
    // gated); kept as the tech-tree definition.
    #[allow(dead_code)]
    pub items: &'static [u16],
    /// Message shown to the player (broadcast in chat by the C++).
    /// Stable null-terminated `CStr` (see message_cstrs()).
    pub message: &'static CStr,
}

/// Raw message texts (source of truth).
const MESSAGE_TEXTS: [&str; 7] = [
    "Coal found! You can now build steam power: \
     pump + pipes + boiler + steam turbine.",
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
    vec![
        Milestone {
            id: 0,
            name: "Coal Discovery",
            description: "Discover a coal deposit underground",
            condition: MilestoneCondition::DiscoverOre(2), // coal
            unlock: MilestoneUnlocks {
                items: &[10, 11, 12, 20, 21, 22, 23, 24, 25], // Tier 1 items
                message: msgs[0],
            },
        },
        Milestone {
            id: 1,
            name: "Steam Power",
            description: "Build a boiler and steam turbine",
            condition: MilestoneCondition::BuildMachine("factuanti:steam_turbine"),
            unlock: MilestoneUnlocks {
                items: &[26, 30, 31, 32, 33, 34], // steel, limestone, silica
                message: msgs[1],
            },
        },
        Milestone {
            id: 2,
            name: "Electrification",
            description: "Produce 10,000 EU total",
            condition: MilestoneCondition::ProducePower(10_000),
            unlock: MilestoneUnlocks {
                items: &[35, 36, 40, 41, 50, 51, 60, 61], // silicon, circuits, silver, solar
                message: msgs[2],
            },
        },
        Milestone {
            id: 3,
            name: "Renewable Energy",
            description: "Build a solar panel",
            condition: MilestoneCondition::BuildMachine("factuanti:solar_panel"),
            unlock: MilestoneUnlocks {
                items: &[70, 71, 72, 73, 74], // gold and advanced electronics
                message: msgs[3],
            },
        },
        Milestone {
            id: 4,
            name: "Advanced Electronics",
            description: "Produce a processor",
            condition: MilestoneCondition::ProduceItem(73, 1), // processor
            unlock: MilestoneUnlocks {
                items: &[80, 81, 82, 83, 90, 91], // uranium and oil
                message: msgs[4],
            },
        },
        Milestone {
            id: 5,
            name: "Nuclear Power",
            description: "Build a nuclear reactor",
            condition: MilestoneCondition::BuildMachine("factuanti:nuclear_reactor"),
            unlock: MilestoneUnlocks {
                items: &[100, 101, 102, 103, 104], // rocket parts
                message: msgs[5],
            },
        },
        Milestone {
            id: 6,
            name: "Moon Shot",
            description: "Launch the rocket",
            condition: MilestoneCondition::BuildMachine("factuanti:rocket_launched"),
            unlock: MilestoneUnlocks {
                items: &[],
                message: msgs[6],
            },
        },
    ]
}
