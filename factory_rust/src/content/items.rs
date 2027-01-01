// Registry of every game item, aligned with the coal -> rocket progression
// (phase 6).
//
// NOTE: items backed by nodes (stone, solar_panel, battery) are in the
// registry so their names resolve for recipes and dropdowns, but their C++
// registration is skipped — the node already auto-registers an ITEM_NODE of
// the same name (see node_registration.cpp). Stone was originally omitted;
// it is now included (F03) because the concrete chain consumes stone as
// aggregate.

/// A game item.
#[derive(Clone, Debug)]
pub struct GameItem {
    pub id: u16,
    pub name: &'static str,
    pub display_name: &'static str,
    pub texture: &'static str,
    pub stack_max: u32,
    // Progression tier; not consumed yet (recipes are not tier-gated).
    #[allow(dead_code)]
    pub tier: u8,
}

/// Tool capabilities of a pickaxe (forest & tools wave). The engine
/// `getDigParams` maps these to dig time and wear:
/// - leveldiff = maxlevel - node level (0 for Factuanti nodes); a group cap
///   with maxlevel >= leveldiff makes the node diggable, and leveldiff > 1
///   divides the dig time (the tier speed-up).
/// - wear per dig = 65536 / (uses * 3^leveldiff) (the engine formula); a
///   tool that overflows its wear is removed.
/// - `dig_times` feeds BOTH the "cracky" cap (the ore deposits, rating 3)
///   and the "dig_immediate" cap (the terrain nodes, rating 2 — the cap
///   shortens the 0.5 s hand dig too).
#[derive(Clone, Copy, Debug)]
pub struct ToolSpec {
    pub maxlevel: u8,
    pub uses: u16,
    pub punch_interval: f32,
    /// Dig time (seconds) per node group rating — index = rating (0..=4).
    pub dig_times: [f32; 5],
}

/// The tool spec of an item name (None for a plain item). The single source
/// for the C++ ToolCapabilities build (nodes.rs get_item_definitions).
/// Per-item lore line (game design 2026-12-30): the inventory tooltip
/// renders the item definition's description, multi-line — the registration
/// composes `display_name + "\n" + lore` so the tooltip shows the name on
/// the first line and the description below. Empty lore keeps the plain
/// display name. Fuel lines take their joule value from the sim's fuel
/// table — a hardcoded number drifts on every rebalance (the 2026-12-31 x5
/// rebalance left all seven fuel lores 5x off).
pub fn item_lore(name: &str) -> std::borrow::Cow<'static, str> {
    use std::borrow::Cow;
    match name {
        "factuanti:coal" => fuel_lore(
            name,
            "purified coal concentrate, the generator's dense fuel.",
        ),
        "factuanti:wood" => fuel_lore(
            name,
            "raw wood, hand-chopped fuel and the first pickaxe material.",
        ),
        "factuanti:charcoal" => fuel_lore(name, "refined wood fuel, furnace-ready."),
        "factuanti:raw_coal_impure" => {
            fuel_lore(name, "impure-grade raw coal; purify it into concentrate.")
        }
        "factuanti:raw_coal_normal" => {
            fuel_lore(name, "normal-grade raw coal; purify it into concentrate.")
        }
        "factuanti:raw_coal_rich" => {
            fuel_lore(name, "rich-grade raw coal; purify it into concentrate.")
        }
        "factuanti:raw_coal_pure" => {
            fuel_lore(name, "pure-grade raw coal; purify it into concentrate.")
        }
        "factuanti:stone" => Cow::Borrowed("Basic building and machine block."),
        "factuanti:raw_iron_ore_impure" => {
            Cow::Borrowed("Impure-grade raw iron ore — purify it before smelting.")
        }
        "factuanti:iron_ore" => {
            Cow::Borrowed("Purified iron concentrate — the furnace smelts it into ingots.")
        }
        _ => Cow::Borrowed(""),
    }
}

/// A fuel lore line whose joule value comes from the sim's fuel table (the
/// single source of truth for burn values).
fn fuel_lore(name: &str, flavor: &'static str) -> std::borrow::Cow<'static, str> {
    let id = crate::content::item_registry().name_to_id(name);
    std::borrow::Cow::Owned(format!(
        "Fuel ({} J) — {flavor}",
        crate::sim::fuel_joules(id)
    ))
}

pub fn tool_spec(name: &str) -> Option<ToolSpec> {
    match name {
        // Wood: leveldiff 1 (no division) — 0.45 s terrain (vs 0.5 hand),
        // 0.9 s ore; 300 uses (900 effective digs at leveldiff 1: a tool
        // lasts a whole early-game session, then breaks).
        "factuanti:pickaxe_wood" => Some(ToolSpec {
            maxlevel: 1,
            uses: 300,
            punch_interval: 0.6,
            dig_times: [0.0, 1.2, 0.45, 0.9, 0.9],
        }),
        // Stone: leveldiff 2 (times / 2) — 0.3 s terrain, 0.6 s ore.
        "factuanti:pickaxe_stone" => Some(ToolSpec {
            maxlevel: 2,
            uses: 600,
            punch_interval: 0.6,
            dig_times: [0.0, 1.2, 0.6, 1.2, 1.2],
        }),
        // Iron: leveldiff 3 (times / 3) — 0.2 s terrain, 0.4 s ore.
        "factuanti:pickaxe_iron" => Some(ToolSpec {
            maxlevel: 3,
            uses: 1500,
            punch_interval: 0.6,
            dig_times: [0.0, 1.2, 0.6, 1.2, 1.2],
        }),
        _ => None,
    }
}

pub struct ItemRegistry {
    items: Vec<GameItem>,
}

impl ItemRegistry {
    pub fn load() -> Self {
        let mut items = vec![
            // Tier 0: surface resources
            GameItem {
                id: 2,
                name: "factuanti:coal",
                display_name: "Coal",
                texture: "factuanti_item_coal.png",
                stack_max: 999,
                tier: 0,
            },
            // Forest & tools wave: wood (hand-chopped from tree trunks —
            // the fuel/feedstock and the first pickaxe material), the
            // pickaxe progression (wood → stone → iron; the wooden pickaxe
            // is the bootstrap tool that opens the ore gate) and charcoal
            // (the refined wood fuel, furnace recipe).
            GameItem {
                id: 5,
                name: "factuanti:wood",
                display_name: "Wood",
                texture: "factuanti_item_wood.png",
                stack_max: 999,
                tier: 0,
            },
            GameItem {
                id: 6,
                name: "factuanti:pickaxe_wood",
                display_name: "Wooden Pickaxe",
                texture: "factuanti_item_pickaxe_wood.png",
                stack_max: 1,
                tier: 0,
            },
            GameItem {
                id: 7,
                name: "factuanti:pickaxe_stone",
                display_name: "Stone Pickaxe",
                texture: "factuanti_item_pickaxe_stone.png",
                stack_max: 1,
                tier: 0,
            },
            GameItem {
                id: 8,
                name: "factuanti:pickaxe_iron",
                display_name: "Iron Pickaxe",
                texture: "factuanti_item_pickaxe_iron.png",
                stack_max: 1,
                // Tier 1: the iron ingot input is an M0 (coal) product.
                tier: 1,
            },
            GameItem {
                id: 9,
                name: "factuanti:charcoal",
                display_name: "Charcoal",
                texture: "factuanti_item_charcoal.png",
                stack_max: 999,
                tier: 0,
            },
            // Tier 1: basic ores
            GameItem {
                id: 10,
                name: "factuanti:iron_ore",
                display_name: "Iron Ore",
                texture: "factuanti_item_iron_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 11,
                name: "factuanti:copper_ore",
                display_name: "Copper Ore",
                texture: "factuanti_item_copper_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 12,
                name: "factuanti:limestone",
                display_name: "Limestone",
                texture: "factuanti_item_limestone.png",
                stack_max: 999,
                tier: 1,
            },
            // Tier 1: first ingots and components
            GameItem {
                id: 20,
                name: "factuanti:iron_ingot",
                display_name: "Iron Ingot",
                texture: "factuanti_item_iron_ingot.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 21,
                name: "factuanti:copper_ingot",
                display_name: "Copper Ingot",
                texture: "factuanti_item_copper_ingot.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 22,
                name: "factuanti:iron_plate",
                display_name: "Iron Plate",
                texture: "factuanti_item_iron_plate.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 23,
                name: "factuanti:copper_plate",
                display_name: "Copper Plate",
                texture: "factuanti_item_copper_plate.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 24,
                name: "factuanti:gear",
                display_name: "Gear",
                texture: "factuanti_item_gear.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 25,
                name: "factuanti:wire",
                display_name: "Copper Wire",
                texture: "factuanti_item_wire.png",
                stack_max: 999,
                tier: 1,
            },
            // Tier 2: steel, limestone and silica chains
            GameItem {
                id: 26,
                name: "factuanti:steel_ingot",
                display_name: "Steel Ingot",
                texture: "factuanti_item_steel_ingot.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 30,
                name: "factuanti:lime",
                display_name: "Lime",
                texture: "factuanti_item_lime.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 31,
                name: "factuanti:cement",
                display_name: "Cement",
                texture: "factuanti_item_cement.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 32,
                name: "factuanti:concrete",
                display_name: "Concrete",
                texture: "factuanti_item_concrete.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 33,
                name: "factuanti:silica",
                display_name: "Silica",
                texture: "factuanti_item_silica.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 34,
                name: "factuanti:glass",
                display_name: "Glass",
                texture: "factuanti_item_glass.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 35,
                name: "factuanti:silicon",
                display_name: "Silicon",
                texture: "factuanti_item_silicon.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 36,
                name: "factuanti:wafer",
                display_name: "Silicon Wafer",
                texture: "factuanti_item_wafer.png",
                stack_max: 999,
                tier: 2,
            },
            // Tier 2: basic electronics
            GameItem {
                id: 40,
                name: "factuanti:circuit_board",
                display_name: "Circuit Board",
                texture: "factuanti_item_circuit.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 41,
                name: "factuanti:electric_motor",
                display_name: "Electric Motor",
                texture: "factuanti_item_motor.png",
                stack_max: 999,
                tier: 2,
            },
            // Tier 2: precious metals
            GameItem {
                id: 50,
                name: "factuanti:silver_ore",
                display_name: "Silver Ore",
                texture: "factuanti_item_silver_ore.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 51,
                name: "factuanti:silver_ingot",
                display_name: "Silver Ingot",
                texture: "factuanti_item_silver_ingot.png",
                stack_max: 999,
                tier: 2,
            },
            // Tier 3: gold and advanced electronics
            GameItem {
                id: 70,
                name: "factuanti:gold_ore",
                display_name: "Gold Ore",
                texture: "factuanti_item_gold_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 71,
                name: "factuanti:gold_ingot",
                display_name: "Gold Ingot",
                texture: "factuanti_item_gold_ingot.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 72,
                name: "factuanti:gold_wire",
                display_name: "Gold Wire",
                texture: "factuanti_item_gold_wire.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 73,
                name: "factuanti:processor",
                display_name: "Processor",
                texture: "factuanti_item_processor.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 74,
                name: "factuanti:advanced_circuit",
                display_name: "Advanced Circuit",
                texture: "factuanti_item_adv_circuit.png",
                stack_max: 999,
                tier: 3,
            },
            // Tier 3: nuclear
            GameItem {
                id: 80,
                name: "factuanti:uranium_ore",
                display_name: "Uranium Ore",
                texture: "factuanti_item_uranium_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 81,
                name: "factuanti:uranium_235",
                display_name: "Uranium-235",
                texture: "factuanti_item_u235.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 82,
                name: "factuanti:nuclear_fuel",
                display_name: "Nuclear Fuel Rod",
                texture: "factuanti_item_fuel_rod.png",
                stack_max: 99,
                tier: 3,
            },
            GameItem {
                id: 83,
                name: "factuanti:depleted_uranium",
                display_name: "Depleted Uranium",
                texture: "factuanti_item_depleted_u.png",
                stack_max: 999,
                tier: 3,
            },
            // Tier 3: oil and fuel
            GameItem {
                id: 90,
                name: "factuanti:crude_oil_barrel",
                display_name: "Crude Oil",
                texture: "factuanti_item_oil.png",
                stack_max: 99,
                tier: 3,
            },
            GameItem {
                id: 91,
                name: "factuanti:rocket_fuel_barrel",
                display_name: "Rocket Fuel",
                texture: "factuanti_item_rocket_fuel.png",
                stack_max: 99,
                tier: 3,
            },
            // Tier 4: rocket parts (assembled in phase 6c)
            GameItem {
                id: 100,
                name: "factuanti:rocket_structure",
                display_name: "Rocket Structure",
                texture: "factuanti_item_rocket_struct.png",
                stack_max: 9,
                tier: 4,
            },
            GameItem {
                id: 101,
                name: "factuanti:rocket_engine",
                display_name: "Rocket Engine",
                texture: "factuanti_item_rocket_engine.png",
                stack_max: 9,
                tier: 4,
            },
            GameItem {
                id: 102,
                name: "factuanti:rocket_tank",
                display_name: "Rocket Fuel Tank",
                texture: "factuanti_item_rocket_tank.png",
                stack_max: 9,
                tier: 4,
            },
            GameItem {
                id: 103,
                name: "factuanti:rocket_guidance",
                display_name: "Guidance System",
                texture: "factuanti_item_guidance.png",
                stack_max: 9,
                tier: 4,
            },
            GameItem {
                id: 104,
                name: "factuanti:rocket_fairing",
                display_name: "Payload Fairing",
                texture: "factuanti_item_fairing.png",
                stack_max: 9,
                tier: 4,
            },
            // Phase 6b: raw ore by purity grade + gangue
            //
            // Deposits carry a purity (meta ore_purity: 25/50/75/100 %) —
            // manual mining and drills extract the matching raw variant
            // (`factuanti:raw_<resource>_<grade>`). The existing `*_ore`
            // items now denote the purified CONCENTRATE (smelting recipes)
            // — see content/recipes.rs for the purification recipes.
            //
            // id scheme: raw_id = 200 + resource*8 + grade
            //   resources: coal=0, iron=1, copper=2, limestone=3,
            //              silica=4, silver=5, gold=6, uranium=7
            //   grades:    impure=0, normal=1, rich=2, pure=3
            // Gangue (crushed sterile rock, concrete aggregate) is 260.
            GameItem {
                id: 200,
                name: "factuanti:raw_coal_impure",
                display_name: "Raw Coal (Impure)",
                texture: "factuanti_item_coal.png",
                stack_max: 999,
                tier: 0,
            },
            GameItem {
                id: 201,
                name: "factuanti:raw_coal_normal",
                display_name: "Raw Coal (Normal)",
                texture: "factuanti_item_coal.png",
                stack_max: 999,
                tier: 0,
            },
            GameItem {
                id: 202,
                name: "factuanti:raw_coal_rich",
                display_name: "Raw Coal (Rich)",
                texture: "factuanti_item_coal.png",
                stack_max: 999,
                tier: 0,
            },
            GameItem {
                id: 203,
                name: "factuanti:raw_coal_pure",
                display_name: "Raw Coal (Pure)",
                texture: "factuanti_item_coal.png",
                stack_max: 999,
                tier: 0,
            },
            GameItem {
                id: 208,
                name: "factuanti:raw_iron_ore_impure",
                display_name: "Raw Iron Ore (Impure)",
                texture: "factuanti_item_iron_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 209,
                name: "factuanti:raw_iron_ore_normal",
                display_name: "Raw Iron Ore (Normal)",
                texture: "factuanti_item_iron_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 210,
                name: "factuanti:raw_iron_ore_rich",
                display_name: "Raw Iron Ore (Rich)",
                texture: "factuanti_item_iron_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 211,
                name: "factuanti:raw_iron_ore_pure",
                display_name: "Raw Iron Ore (Pure)",
                texture: "factuanti_item_iron_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 216,
                name: "factuanti:raw_copper_ore_impure",
                display_name: "Raw Copper Ore (Impure)",
                texture: "factuanti_item_copper_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 217,
                name: "factuanti:raw_copper_ore_normal",
                display_name: "Raw Copper Ore (Normal)",
                texture: "factuanti_item_copper_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 218,
                name: "factuanti:raw_copper_ore_rich",
                display_name: "Raw Copper Ore (Rich)",
                texture: "factuanti_item_copper_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 219,
                name: "factuanti:raw_copper_ore_pure",
                display_name: "Raw Copper Ore (Pure)",
                texture: "factuanti_item_copper_ore.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 224,
                name: "factuanti:raw_limestone_impure",
                display_name: "Raw Limestone (Impure)",
                texture: "factuanti_item_limestone.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 225,
                name: "factuanti:raw_limestone_normal",
                display_name: "Raw Limestone (Normal)",
                texture: "factuanti_item_limestone.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 226,
                name: "factuanti:raw_limestone_rich",
                display_name: "Raw Limestone (Rich)",
                texture: "factuanti_item_limestone.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 227,
                name: "factuanti:raw_limestone_pure",
                display_name: "Raw Limestone (Pure)",
                texture: "factuanti_item_limestone.png",
                stack_max: 999,
                tier: 1,
            },
            GameItem {
                id: 232,
                name: "factuanti:raw_silica_impure",
                display_name: "Raw Silica (Impure)",
                texture: "factuanti_item_silica.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 233,
                name: "factuanti:raw_silica_normal",
                display_name: "Raw Silica (Normal)",
                texture: "factuanti_item_silica.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 234,
                name: "factuanti:raw_silica_rich",
                display_name: "Raw Silica (Rich)",
                texture: "factuanti_item_silica.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 235,
                name: "factuanti:raw_silica_pure",
                display_name: "Raw Silica (Pure)",
                texture: "factuanti_item_silica.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 240,
                name: "factuanti:raw_silver_ore_impure",
                display_name: "Raw Silver Ore (Impure)",
                texture: "factuanti_item_silver_ore.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 241,
                name: "factuanti:raw_silver_ore_normal",
                display_name: "Raw Silver Ore (Normal)",
                texture: "factuanti_item_silver_ore.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 242,
                name: "factuanti:raw_silver_ore_rich",
                display_name: "Raw Silver Ore (Rich)",
                texture: "factuanti_item_silver_ore.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 243,
                name: "factuanti:raw_silver_ore_pure",
                display_name: "Raw Silver Ore (Pure)",
                texture: "factuanti_item_silver_ore.png",
                stack_max: 999,
                tier: 2,
            },
            GameItem {
                id: 248,
                name: "factuanti:raw_gold_ore_impure",
                display_name: "Raw Gold Ore (Impure)",
                texture: "factuanti_item_gold_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 249,
                name: "factuanti:raw_gold_ore_normal",
                display_name: "Raw Gold Ore (Normal)",
                texture: "factuanti_item_gold_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 250,
                name: "factuanti:raw_gold_ore_rich",
                display_name: "Raw Gold Ore (Rich)",
                texture: "factuanti_item_gold_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 251,
                name: "factuanti:raw_gold_ore_pure",
                display_name: "Raw Gold Ore (Pure)",
                texture: "factuanti_item_gold_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 256,
                name: "factuanti:raw_uranium_ore_impure",
                display_name: "Raw Uranium Ore (Impure)",
                texture: "factuanti_item_uranium_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 257,
                name: "factuanti:raw_uranium_ore_normal",
                display_name: "Raw Uranium Ore (Normal)",
                texture: "factuanti_item_uranium_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 258,
                name: "factuanti:raw_uranium_ore_rich",
                display_name: "Raw Uranium Ore (Rich)",
                texture: "factuanti_item_uranium_ore.png",
                stack_max: 999,
                tier: 3,
            },
            GameItem {
                id: 259,
                name: "factuanti:raw_uranium_ore_pure",
                display_name: "Raw Uranium Ore (Pure)",
                texture: "factuanti_item_uranium_ore.png",
                stack_max: 999,
                tier: 3,
            },
            // Crushed gangue: sterile rock separated from the useful ore by
            // crushing/washing. Concrete aggregate (1 cement + 2 gangue +
            // water -> 2 concrete) and construction gravel.
            GameItem {
                id: 260,
                name: "factuanti:gangue",
                display_name: "Crushed Gangue",
                texture: "factuanti_item_gangue.png",
                stack_max: 999,
                tier: 1,
            },
        ];

        // F03: derive node-backed entries from the node registry (the single
        // source of truth for obtainable node items). display_name/texture are
        // unused for node-backed items — C++ skips their item registration
        // (the node auto-registers the ITEM_NODE) and dropdowns render
        // `name`. The authoritative fields (id, name, stack_max, and the
        // progression `tier`) come from NodeDef: the tier MUST mirror the
        // node's `unlock_tier`, because the F10 rule-U2 gates (the craft veto
        // beside the engine recipe match, and recipe selection) resolve a
        // node-backed item through this registry — a hardcoded tier 0 would
        // mark every machine craftable at ceiling 0 (the f10-gates spike).
        // Non-obtainable nodes (item_ref None) are absent.
        for node in super::node_registry().all() {
            if let Some(id) = node.item_ref {
                items.push(GameItem {
                    id,
                    name: node.name,
                    display_name: node.name,
                    texture: "",
                    stack_max: node.stack_max,
                    tier: node.unlock_tier,
                });
            }
        }

        Self { items }
    }

    pub fn get(&self, id: u16) -> Option<&GameItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn get_by_name(&self, name: &str) -> Option<&GameItem> {
        self.items.iter().find(|i| i.name == name)
    }

    pub fn id_to_name(&self, id: u16) -> &str {
        self.get(id).map(|i| i.name).unwrap_or("")
    }

    pub fn name_to_id(&self, name: &str) -> u16 {
        self.get_by_name(name).map(|i| i.id).unwrap_or(0)
    }

    pub fn all(&self) -> &[GameItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn id_space(&self) -> u32 {
        self.items
            .iter()
            .map(|i| i.id)
            .max()
            .map(|max| max as u32 + 1)
            .unwrap_or(0)
    }

    /// Single stack-limit source for an item id (F03). `None` marks an
    /// unknown/gap id — callers must reject it and never fall back to a
    /// fabricated limit (F03 §5). Valid limits are 1..=65535.
    pub fn stack_max_of(&self, id: u16) -> Option<u32> {
        self.get(id).map(|i| i.stack_max)
    }

    /// Registry entries sorted by id — the single ordering shared by item
    /// dropdowns and their selection→id mapping (F03 §4). Dropdown
    /// selection 1 is "None"; selection k>1 maps to `sorted_entries()[k-2]`.
    /// Iterating real entries (not a dense `1..len` range) is what keeps
    /// sparse high ids (raw ores, gangue, oil, rocket) selectable.
    pub fn sorted_entries(&self) -> Vec<&GameItem> {
        let mut entries: Vec<&GameItem> = self.items.iter().collect();
        entries.sort_by_key(|i| i.id);
        entries
    }

    /// Dropdown selection (1-based, 1 = None) -> item id, through the
    /// registry sorted order. Single source of truth shared by the
    /// formspec builder and the submit parser (F03 §4).
    pub fn dropdown_selection_to_id(&self, selection: u32) -> Option<u16> {
        if selection < 2 {
            return None;
        }
        self.sorted_entries()
            .get(selection as usize - 2)
            .map(|e| e.id)
    }

    /// Item id -> dropdown selection (1-based, 1 = None). Inverse of
    /// [`ItemRegistry::dropdown_selection_to_id`]; `None` when the id is
    /// absent from the registry.
    pub fn dropdown_index_of(&self, item_id: u16) -> Option<u32> {
        self.sorted_entries()
            .iter()
            .position(|e| e.id == item_id)
            .map(|i| i as u32 + 2)
    }
}

impl Default for ItemRegistry {
    fn default() -> Self {
        Self::load()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F03 §6: every unified entry round-trips to a valid nonzero stack
    /// limit, and unknown/gap ids are rejected (None) — never a fabricated
    /// fallback limit.
    #[test]
    fn stack_max_of_matches_every_entry_and_rejects_unknowns() {
        let reg = ItemRegistry::load();
        // Every registered entry: limit matches the registry and is in range.
        for item in reg.all() {
            let limit = reg.stack_max_of(item.id);
            assert_eq!(
                limit,
                Some(item.stack_max),
                "limit mismatch for {}",
                item.name
            );
            let l = limit.unwrap();
            assert!(
                (1..=65535).contains(&l),
                "limit out of range for {}",
                item.name
            );
        }
        // Node-backed items (solar_panel=60, battery=61) and sparse raw/gangue
        // ids all resolve.
        assert!(reg.stack_max_of(60).is_some());
        assert!(reg.stack_max_of(61).is_some());
        assert!(reg.stack_max_of(201).is_some()); // raw_coal_normal
        assert!(reg.stack_max_of(260).is_some()); // gangue
                                                  // Unknown ids return None — id 0 is the reserved "empty" sentinel,
                                                  // not a real item; 65535 is past the id space.
        assert!(reg.stack_max_of(0).is_none());
        assert!(reg.stack_max_of(65535).is_none());
    }

    /// Inventory-rust-authority 2e: the name<->id mapping is a bijection over
    /// the registry — every entry resolves back to its own id through both
    /// directions, the lookup APIs agree on the same entry, and no entry
    /// occupies the reserved "unknown" sentinel (0, what `name_to_id` returns
    /// for a miss). A duplicate name would break the forward direction here.
    #[test]
    fn every_entry_round_trips_name_and_id() {
        let reg = ItemRegistry::load();
        for item in reg.all() {
            assert_ne!(item.id, 0, "id 0 is the reserved unknown sentinel");
            assert!(!item.name.is_empty(), "entry id {} has no name", item.id);
            // name -> id resolves to this entry's id...
            assert_eq!(
                reg.name_to_id(item.name),
                item.id,
                "name lookup for {}",
                item.name
            );
            // ...and id -> name resolves back to this entry's name.
            assert_eq!(
                reg.id_to_name(item.id),
                item.name,
                "id lookup for {}",
                item.id
            );
            // The two lookup APIs agree on the same entry.
            assert_eq!(reg.get(item.id).map(|g| g.name), Some(item.name));
            assert_eq!(reg.get_by_name(item.name).map(|g| g.id), Some(item.id));
        }
        // Unknown names/ids resolve to the sentinel — never to a real entry.
        assert_eq!(reg.name_to_id("factuanti:definitely_not_an_item"), 0);
        assert_eq!(reg.id_to_name(65535), "");
    }

    /// F03 §4: the dropdown ordering is the registry sorted by id — it must
    /// include every real entry (no gap placeholders) and the sparse high
    /// ids a dense `1..len` iteration would have omitted.
    #[test]
    fn sorted_entries_is_sorted_and_covers_sparse_ids() {
        let reg = ItemRegistry::load();
        let entries = reg.sorted_entries();
        // Sorted by id, ascending.
        for w in entries.windows(2) {
            assert!(
                w[0].id < w[1].id,
                "not sorted: {} then {}",
                w[0].id,
                w[1].id
            );
        }
        // One entry per registry item, every one named (no gap placeholders).
        assert_eq!(entries.len(), reg.len());
        for e in &entries {
            assert!(!e.name.is_empty(), "empty-named entry id {}", e.id);
        }
        // Sparse high ids present (raw grade + gangue) — the dense bug dropped
        // everything past the entry count.
        assert!(
            entries.iter().any(|e| e.id == 201),
            "raw_coal_normal missing"
        );
        assert!(entries.iter().any(|e| e.id == 260), "gangue missing");
    }

    /// F03 steps 1-2: obtainable node-backed items are derived from the node
    /// registry with their allocated ids; non-obtainable nodes are absent and
    /// no id is duplicated across the unified registry.
    #[test]
    fn node_backed_entries_derived_from_registry() {
        let reg = ItemRegistry::load();
        // Preserved published ids.
        assert_eq!(reg.name_to_id("factuanti:stone"), 3);
        assert_eq!(reg.name_to_id("factuanti:solar_panel"), 60);
        assert_eq!(reg.name_to_id("factuanti:battery"), 61);
        // Newly allocated factory nodes (300+).
        assert_eq!(reg.name_to_id("factuanti:miner_mk1"), 300);
        assert_eq!(reg.name_to_id("factuanti:belt_mk1"), 310);
        assert_eq!(reg.name_to_id("factuanti:chest"), 320);
        // Sand: a dig drop (the terrain default drops the node itself), so
        // it is obtainable and derives with its allocated id + node limit.
        assert_eq!(reg.name_to_id("factuanti:sand"), 322);
        assert_eq!(reg.stack_max_of(322), Some(99));
        // Derived entries carry the node stack limit.
        assert_eq!(reg.stack_max_of(300), Some(99));
        assert_eq!(reg.stack_max_of(320), Some(99));
        // Non-obtainable nodes are absent (ore deposits drop raw items;
        // water/dirt terrain is mapgen-only).
        assert_eq!(reg.name_to_id("factuanti:ore_iron"), 0);
        assert_eq!(reg.name_to_id("factuanti:water_source"), 0);
        assert_eq!(reg.name_to_id("factuanti:dirt"), 0);
        // No duplicate ids in the unified registry.
        let mut ids: Vec<u16> = reg.all().iter().map(|i| i.id).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "duplicate registry ids");
    }

    /// Forest & tools wave: the wood/pickaxe/charcoal entries and their tool
    /// capabilities. The wooden pickaxe and its wood inputs are tier 0 (the
    /// bootstrap is craftable at ceiling 0); the iron pickaxe is tier 1 (its
    /// iron_ingot input is an M0 product).
    #[test]
    fn forest_tool_items_and_tool_specs() {
        let reg = ItemRegistry::load();
        assert_eq!(reg.name_to_id("factuanti:wood"), 5);
        assert_eq!(reg.name_to_id("factuanti:pickaxe_wood"), 6);
        assert_eq!(reg.name_to_id("factuanti:pickaxe_stone"), 7);
        assert_eq!(reg.name_to_id("factuanti:pickaxe_iron"), 8);
        assert_eq!(reg.name_to_id("factuanti:charcoal"), 9);
        // The sapling (node-backed, forest wave) resolves too.
        assert_eq!(reg.name_to_id("factuanti:tree_sapling"), 321);

        let wood = reg.get_by_name("factuanti:wood").unwrap();
        assert_eq!(wood.tier, 0);
        assert_eq!(wood.stack_max, 999);
        for (name, tier) in [
            ("factuanti:pickaxe_wood", 0u8),
            ("factuanti:pickaxe_stone", 0),
            ("factuanti:pickaxe_iron", 1),
        ] {
            let item = reg.get_by_name(name).unwrap();
            assert_eq!(item.tier, tier, "{name} tier");
            assert_eq!(item.stack_max, 1, "{name} does not stack");
            assert!(tool_spec(name).is_some(), "{name} carries tool caps");
        }
        // Plain items carry no tool spec.
        assert!(tool_spec("factuanti:wood").is_none());
        assert!(tool_spec("factuanti:coal").is_none());
        // The tool specs: the tier ladder (leveldiff 1/2/3) and finite
        // durability on every pickaxe.
        let wood_spec = tool_spec("factuanti:pickaxe_wood").unwrap();
        assert_eq!(wood_spec.maxlevel, 1);
        assert!(wood_spec.uses > 0);
        assert!(wood_spec.dig_times[3] > 0.0, "ore dig time set");
        let iron_spec = tool_spec("factuanti:pickaxe_iron").unwrap();
        assert_eq!(iron_spec.maxlevel, 3);
        assert!(iron_spec.uses > wood_spec.uses, "iron lasts longer");

        // Rule U1 (F10): the bootstrap chain is craftable at ceiling 0 —
        // wood (5), the wooden pickaxe (6) and the stone pickaxe (7) are
        // tier 0; the iron pickaxe (8) needs ceiling >= 1 (M0).
        use crate::content::progression::item_unlocked;
        assert!(item_unlocked(5, 0), "wood unlocked at ceiling 0");
        assert!(item_unlocked(6, 0), "wooden pickaxe unlocked at ceiling 0");
        assert!(item_unlocked(7, 0), "stone pickaxe unlocked at ceiling 0");
        assert!(!item_unlocked(8, 0), "iron pickaxe locked at ceiling 0");
        assert!(item_unlocked(8, 1), "iron pickaxe unlocked at ceiling 1");
    }
}
