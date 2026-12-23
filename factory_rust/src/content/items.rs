// Registry of every game item, aligned with the coal -> rocket progression
// (phase 6).
//
// NOTE: the plan's "factuanti:stone" item is OMITTED — the terrain node
// factuanti:stone is already an item (auto ITEM_NODE), re-registering it
// under that name would collide. Items backed by nodes (solar_panel,
// battery) are in the registry (ids for recipes/dropdowns) but their C++
// registration is skipped — the node already auto-registers the ITEM_NODE
// of the same name.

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

pub struct ItemRegistry {
    items: Vec<GameItem>,
}

impl ItemRegistry {
    pub fn load() -> Self {
        let items = vec![
            // Tier 0: surface resources
            // (stone omitted — the factuanti:stone node is already an item)
            GameItem {
                id: 2,
                name: "factuanti:coal",
                display_name: "Coal",
                texture: "factuanti_item_coal.png",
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
            GameItem {
                id: 26,
                name: "factuanti:steel_ingot",
                display_name: "Steel Ingot",
                texture: "factuanti_item_steel_ingot.png",
                stack_max: 999,
                tier: 1,
            },
            // Tier 2: limestone and silica chains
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
            // Tier 2: renewable energy (node-backed items)
            GameItem {
                id: 60,
                name: "factuanti:solar_panel",
                display_name: "Solar Panel",
                texture: "factuanti_item_solar_panel.png",
                stack_max: 99,
                tier: 2,
            },
            GameItem {
                id: 61,
                name: "factuanti:battery",
                display_name: "Battery",
                texture: "factuanti_item_battery.png",
                stack_max: 99,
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
}

impl Default for ItemRegistry {
    fn default() -> Self {
        Self::load()
    }
}
