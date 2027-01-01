// Node classification registry (F01 step 1 — Rust-first foundation).
//
// Rust is the single authority for Factuanti node classification: exact full
// name -> logical role (machine / belt / power / fluid / logistics / ore /
// terrain / container), placeability and param2 (facedir) semantics.
//
// This supersedes the C++ substring classification (`machineTypeFromNodeName`)
// and the group/name branching inside `Server::onMapEditEvent`. Those C++
// paths are removed in a later F01 increment, once the native placement
// adapter consumes this registry; until then the C++ path remains the active
// one. This file is the replacement foundation — verified exhaustive by
// tests, not yet wired.
//
// A node may hold several roles: the boiler is both a machine (fuel inventory
// consumed by tick_boilers) and a fluid node (water -> steam); generator_coal
// is both a machine and a power generator.

use crate::sim::{FluidNodeType, LogisticsType, MachineType, PowerNodeType};
use std::sync::OnceLock;

/// Logical classification + placement semantics of one Factuanti node.
//
// F01 step 1 foundation: the role fields (belt/power/fluid/logistics/ore/
// terrain/container/param2_facedir) and `is_factory` are consumed by the
// native placement adapter and the onMapEditEvent classification rewiring in
// the next F01 increment; `machine_type`/`is_placeable`/`get` are already
// consumed through the F01 FFI. The allow is transitional and is removed
// once those consumers land.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeDef {
    /// Exact full node name (e.g. "factuanti:miner_mk1").
    pub name: &'static str,
    /// Machine role, if any.
    pub machine: Option<MachineType>,
    /// Belt role: carries items, param2 holds the travel direction.
    pub belt: bool,
    /// Belt transport speed (items/tick equivalent). Content value; 0 for a
    /// non-belt. Owned by Rust so the C++ map-event adapter forwards it
    /// instead of hardcoding it (F01 step 6 / F05).
    pub belt_speed: u8,
    /// Power-node role, if any.
    pub power: Option<PowerNodeType>,
    /// Base power production (EU/tick) for a generator power node (solar at
    /// zenith, wind average). 0 for non-generators. Content value owned by
    /// Rust (F01 step 6 / F05).
    pub power_production: u32,
    /// Storage capacity (EU) for a battery power node. 0 for non-storage.
    /// Content value owned by Rust (F01 step 6 / F05).
    pub power_capacity: u32,
    /// Fluid-node role, if any.
    pub fluid: Option<FluidNodeType>,
    /// Logistics role, if any.
    pub logistics: Option<LogisticsType>,
    /// Ore-deposit node: mapgen-generated, mined by the player, carries a
    /// purity/remaining deposit (phase 6b).
    pub ore: bool,
    /// Plain terrain node: mapgen-only, no factory role.
    pub terrain: bool,
    /// Plant node (forest & tools wave): mapgen-placed like terrain, but
    /// player-placeable from the hand (the tree sapling — the only role
    /// that is placeable without a factory/container role).
    pub plant: bool,
    /// Container node: chest-like native inventory.
    pub container: bool,
    /// True when the node owns native inventory lists (machine input/output,
    /// chest input/output). The C++ map-event adapter gates its single
    /// generic container-metadata storage call on this signal (F04 step 10),
    /// independent of the engine groups — `factuanti:chest` carries no
    /// factory group but must still get its real 8+8 lists. Locked against
    /// the engine `NodeDefPod.has_inventory` by
    /// `engine_inventory_flags_match_registry_roles`.
    pub has_inventory: bool,
    /// True when a player places this node from the hand (crafted factory and
    /// container nodes). Terrain and ore are mapgen-placed, not player-
    /// placeable in survival.
    pub placeable: bool,
    /// F10 progression tier (rule U3): a player-placeable node requires
    /// `unlock_tier <= ceiling` to place, where the ceiling is the maximum
    /// `unlocks_up_to_tier` over completed milestones (0 in a fresh world).
    /// Tier 0 is always placeable. Only meaningful for placeable nodes; ore
    /// and terrain are mapgen-placed and keep the default 0. Content/balance
    /// value (guide 11b §F10); staged for the placement-enforcement wiring.
    #[allow(dead_code)] // F10: staged for enforcement (consumed by tests today).
    pub unlock_tier: u8,
    /// True when param2 (& 0x07) carries a facedir/direction (belts and
    /// logistics nodes orient; machines and static nodes do not today).
    pub param2_facedir: bool,
    /// Native item stack limit — the single source for both the engine
    /// node-item registration and the derived unified registry entry (F03).
    pub stack_max: u32,
    /// F03 unified-registry simulation id for an obtainable node-backed item.
    /// None for a non-obtainable node (ore deposits drop raw items; water/
    /// dirt terrain is mapgen-only). Explicit allocation, never positional.
    pub item_ref: Option<u16>,
}

impl NodeDef {
    const fn new(name: &'static str) -> NodeDef {
        NodeDef {
            name,
            machine: None,
            belt: false,
            belt_speed: 0,
            power: None,
            power_production: 0,
            power_capacity: 0,
            fluid: None,
            logistics: None,
            ore: false,
            terrain: false,
            plant: false,
            container: false,
            has_inventory: false,
            placeable: false,
            unlock_tier: 0,
            param2_facedir: false,
            // F03: every node has a native item stack limit (engine
            // registration); 99 matches the current C++ node-item limit.
            stack_max: 99,
            item_ref: None,
        }
    }

    /// True when the node has at least one factory role (machine/belt/power/
    /// fluid/logistics) — the set the C++ `onMapEditEvent` registers.
    /// Consumed by the classification rewiring (next F01 increment); used by
    /// tests today.
    #[allow(dead_code)]
    pub fn is_factory(&self) -> bool {
        self.machine.is_some()
            || self.belt
            || self.power.is_some()
            || self.fluid.is_some()
            || self.logistics.is_some()
    }
}

/// The Factuanti node registry: exact-name classification, the single future
/// authority for placement and logical registration (F01).
// `all`/`len` are consumed by the exhaustiveness tests and the upcoming
// classification rewiring; transitional allow, removed once wired.
#[allow(dead_code)]
pub struct NodeRegistry {
    nodes: Vec<NodeDef>,
}

static NODE_REGISTRY: OnceLock<NodeRegistry> = OnceLock::new();

/// Process-wide singleton registry.
pub fn node_registry() -> &'static NodeRegistry {
    NODE_REGISTRY.get_or_init(NodeRegistry::load)
}

impl NodeRegistry {
    fn load() -> Self {
        // Helper constructors keep the 37-entry table readable.
        fn machine(name: &'static str, m: MachineType) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.machine = Some(m);
            d.placeable = true;
            // Every machine owns native input/output lists (F04 step 10);
            // locked against the engine NodeDefPod by the inventory-flag test.
            d.has_inventory = true;
            d
        }
        fn belt(name: &'static str, speed: u8) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.belt = true;
            d.belt_speed = speed;
            d.placeable = true;
            d.param2_facedir = true;
            d
        }
        fn power(name: &'static str, p: PowerNodeType, production: u32, capacity: u32) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.power = Some(p);
            d.power_production = production;
            d.power_capacity = capacity;
            d.placeable = true;
            d
        }
        fn fluid(name: &'static str, f: FluidNodeType) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.fluid = Some(f);
            d.placeable = true;
            d
        }
        fn logistics(name: &'static str, l: LogisticsType) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.logistics = Some(l);
            d.placeable = true;
            d.param2_facedir = true;
            d
        }
        fn ore(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.ore = true;
            d
        }
        fn terrain(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.terrain = true;
            d
        }
        fn plant(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.plant = true;
            d.placeable = true;
            d
        }
        fn container(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.container = true;
            d.placeable = true;
            // The chest is the conservation case (F04 step 10): no factory
            // group, but real native input/output lists.
            d.has_inventory = true;
            d
        }

        let mut nodes = vec![
            // Machines.
            machine("factuanti:miner_mk1", MachineType::Miner),
            machine("factuanti:furnace_mk1", MachineType::Furnace),
            machine("factuanti:furnace_mk2", MachineType::FurnaceMk2),
            machine("factuanti:assembler_mk1", MachineType::Assembler),
            machine("factuanti:electric_furnace", MachineType::ElectricFurnace),
            machine("factuanti:mixer", MachineType::Mixer),
            machine("factuanti:refinery", MachineType::Refinery),
            machine("factuanti:enricher", MachineType::Enricher),
            machine("factuanti:purifier_mk1", MachineType::Purifier),
            // generator_coal: machine AND power generator.
            {
                let mut d = machine("factuanti:generator_coal", MachineType::Generator);
                d.power = Some(PowerNodeType::Generator);
                d
            },
            // boiler: machine (fuel) AND fluid node (water -> steam).
            {
                let mut d = machine("factuanti:boiler", MachineType::Boiler);
                d.fluid = Some(FluidNodeType::Boiler);
                d
            },
            // Belts.
            belt("factuanti:belt_mk1", 8),
            // Power nodes. Production/capacity are the content values the C++
            // map-event adapter used to hardcode (solar 30 EU/tick at zenith,
            // wind 40 average, battery 10000 EU); they now live here so the
            // adapter forwards Rust's values (F01 step 6 / F05).
            power("factuanti:power_pole", PowerNodeType::Pole, 0, 0),
            power(
                "factuanti:solar_panel",
                PowerNodeType::DynamicGenerator,
                30,
                0,
            ),
            power("factuanti:wind_turbine", PowerNodeType::Generator, 40, 0),
            power("factuanti:battery", PowerNodeType::Storage, 0, 10000),
            // Fluid nodes.
            fluid("factuanti:pipe", FluidNodeType::Pipe),
            fluid("factuanti:pump", FluidNodeType::Pump),
            fluid("factuanti:tank", FluidNodeType::Tank),
            fluid("factuanti:steam_turbine", FluidNodeType::Turbine),
            // Logistics nodes (param2 = front face).
            logistics("factuanti:sorter", LogisticsType::Sorter),
            logistics("factuanti:merger", LogisticsType::Merger),
            logistics("factuanti:splitter", LogisticsType::Splitter),
            // Ore deposits (mapgen-placed, mined; not player-placeable).
            ore("factuanti:ore_iron"),
            ore("factuanti:ore_coal"),
            ore("factuanti:ore_copper"),
            ore("factuanti:ore_limestone"),
            ore("factuanti:ore_silica"),
            ore("factuanti:ore_silver"),
            ore("factuanti:ore_gold"),
            ore("factuanti:ore_uranium"),
            // Terrain (mapgen-only).
            terrain("factuanti:stone"),
            terrain("factuanti:dirt"),
            terrain("factuanti:dirt_with_grass"),
            terrain("factuanti:sand"),
            terrain("factuanti:water_source"),
            // Water wave: the liquid simulation's flowing forms (placed by
            // the engine tick, never by mapgen or the player — the terrain
            // role is the closest classification: no factory role, not
            // placeable).
            terrain("factuanti:water_flowing"),
            terrain("factuanti:river_water_source"),
            terrain("factuanti:river_water_flowing"),
            // v6/terrain mapgen support: dungeon wall + cave liquid.
            terrain("factuanti:cobble"),
            terrain("factuanti:lava_source"),
            // Forest & tools wave: trees. The trunk and the leaves are
            // mapgen-placed (v6 treegen through the mapgen_tree /
            // mapgen_leaves aliases) and not player-placeable; the sapling
            // is the player-placeable replant (plant role).
            terrain("factuanti:tree_trunk"),
            terrain("factuanti:tree_leaves"),
            plant("factuanti:tree_sapling"),
            // Container.
            container("factuanti:chest"),
        ];

        // F03 explicit allocation: simulation IDs for obtainable node-backed
        // items. Preserved (already published): stone=3, solar_panel=60,
        // battery=61. New obtainable factory nodes take 300+ (never derived
        // from position). Non-obtainable nodes keep item_ref=None: ore
        // deposits (mined for raw-item drops, ids 200-259) and water/dirt
        // terrain (mapgen-only).
        const NODE_ITEM_IDS: &[(&str, u16)] = &[
            ("factuanti:stone", 3),
            ("factuanti:solar_panel", 60),
            ("factuanti:battery", 61),
            ("factuanti:miner_mk1", 300),
            ("factuanti:furnace_mk1", 301),
            ("factuanti:assembler_mk1", 302),
            ("factuanti:electric_furnace", 303),
            ("factuanti:mixer", 304),
            ("factuanti:refinery", 305),
            ("factuanti:enricher", 306),
            ("factuanti:purifier_mk1", 307),
            ("factuanti:generator_coal", 308),
            ("factuanti:boiler", 309),
            ("factuanti:belt_mk1", 310),
            ("factuanti:power_pole", 311),
            ("factuanti:wind_turbine", 312),
            ("factuanti:pipe", 313),
            ("factuanti:pump", 314),
            ("factuanti:tank", 315),
            ("factuanti:steam_turbine", 316),
            ("factuanti:sorter", 317),
            ("factuanti:merger", 318),
            ("factuanti:splitter", 319),
            ("factuanti:chest", 320),
            ("factuanti:tree_sapling", 321),
            // Sand: a dig drop like stone (the terrain default `drop_item_id
            // = -1` drops the node itself), so it IS obtainable and belongs
            // in the unified registry — otherwise a player holding sand has
            // an item the player store cannot represent (the write-through
            // skips the list and the routed move reads a stale slot). The
            // "mapgen-only" exclusion above covers water/dirt, not sand.
            ("factuanti:sand", 322),
            ("factuanti:furnace_mk2", 323),
        ];
        for (name, id) in NODE_ITEM_IDS {
            if let Some(d) = nodes.iter_mut().find(|n| n.name == *name) {
                d.item_ref = Some(*id);
            }
        }

        // F10 progression tiers (guide 11b §F10, rule U3) for the 24
        // player-placeable nodes. Tier 0 = always placeable (passive basics);
        // higher tiers gate behind the milestone ceiling. Ore/terrain are
        // mapgen-placed and keep the default 0 (U3 never gates them).
        const NODE_UNLOCK_TIERS: &[(&str, u8)] = &[
            // Tier 0 — passive basics, no power or progress required.
            ("factuanti:chest", 0),
            ("factuanti:belt_mk1", 0),
            ("factuanti:power_pole", 0),
            ("factuanti:tree_sapling", 0),
            // Tier 1 — steam/iron era (unlocked by M0 coal discovery).
            ("factuanti:generator_coal", 1),
            ("factuanti:steam_turbine", 1),
            ("factuanti:furnace_mk1", 1),
            ("factuanti:purifier_mk1", 1),
            ("factuanti:miner_mk1", 1),
            ("factuanti:boiler", 1),
            ("factuanti:pump", 1),
            ("factuanti:pipe", 1),
            ("factuanti:tank", 1),
            // Tier 2 — steel/electricity/solar/construction era (M2/M3).
            ("factuanti:solar_panel", 2),
            ("factuanti:wind_turbine", 2),
            ("factuanti:battery", 2),
            ("factuanti:furnace_mk2", 2),
            ("factuanti:electric_furnace", 2),
            ("factuanti:assembler_mk1", 2),
            ("factuanti:mixer", 2),
            ("factuanti:sorter", 2),
            ("factuanti:merger", 2),
            ("factuanti:splitter", 2),
            // Tier 3 — oil/nuclear era (M4). Reactor core (F18) and the
            // rocket parts/launch pad (F19) are not present yet.
            ("factuanti:refinery", 3),
            ("factuanti:enricher", 3),
        ];
        for (name, tier) in NODE_UNLOCK_TIERS {
            if let Some(d) = nodes.iter_mut().find(|n| n.name == *name) {
                d.unlock_tier = *tier;
            }
        }

        NodeRegistry { nodes }
    }

    // Consumed by the exhaustiveness tests and the classification rewiring
    // (next F01 increment); transitional allow.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[allow(dead_code)]
    pub fn all(&self) -> &[NodeDef] {
        &self.nodes
    }

    /// Exact-name lookup. None for an unregistered name (a content error if
    /// that name carries factory groups — see the exhaustiveness test).
    pub fn get(&self, name: &str) -> Option<&NodeDef> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// Placeability by exact name (false for unknown nodes).
    pub fn is_placeable(&self, name: &str) -> bool {
        self.get(name).is_some_and(|n| n.placeable)
    }

    /// Machine role by exact name (the replacement for the C++ substring
    /// `machineTypeFromNodeName`). None when the node is not a machine.
    pub fn machine_type(&self, name: &str) -> Option<MachineType> {
        self.get(name).and_then(|n| n.machine)
    }

    /// Full logical-registration info for a node (F01 step 6 / F05): the
    /// roles and content values the C++ map-event adapter registers with the
    /// simulation when a node is placed. Exact-name, single source of truth —
    /// it replaces the C++ name-substring type derivation and the hardcoded
    /// power/belt content values. None for an unregistered name.
    pub fn registration_info(&self, name: &str) -> Option<NodeRegInfo> {
        let n = self.get(name)?;
        Some(NodeRegInfo {
            machine: n.machine,
            belt: n.belt,
            belt_speed: n.belt_speed,
            power: n.power,
            power_production: n.power_production,
            power_capacity: n.power_capacity,
            fluid: n.fluid,
            logistics: n.logistics,
            has_inventory: n.has_inventory,
        })
    }
}

/// Logical-registration view of a node (F01 step 6 / F05), consumed by the
/// C++ map-event adapter through `factory_node_registration_info`. Holds the
/// factory roles and the content values (belt speed, power production/capacity)
/// that were previously hardcoded in C++.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeRegInfo {
    pub machine: Option<MachineType>,
    pub belt: bool,
    pub belt_speed: u8,
    pub power: Option<PowerNodeType>,
    pub power_production: u32,
    pub power_capacity: u32,
    pub fluid: Option<FluidNodeType>,
    pub logistics: Option<LogisticsType>,
    /// True when the node owns native inventory lists (F04 step 10): the
    /// C++ map-event adapter gates its single generic container-metadata
    /// storage call on this, independent of engine groups.
    pub has_inventory: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every node the engine knows (nodes.rs, the source of truth) must be
    /// registered here by exact name — no unknown fallthrough, no duplicate,
    /// no omission. NodeDefPod.name is a stable heap CString pointer (see
    /// store_string: the CString heap buffer does not move when the holding
    /// Vec grows), so reading it here is a true coverage check.
    #[test]
    fn registry_covers_every_engine_node() {
        let reg = node_registry();
        let defs = crate::nodes::get_node_definitions();
        let mut engine_names: Vec<String> = defs
            .iter()
            .map(|d| {
                unsafe { std::ffi::CStr::from_ptr(d.name) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        engine_names.sort();

        let mut reg_names: Vec<String> = reg.all().iter().map(|n| n.name.to_string()).collect();
        reg_names.sort();

        assert_eq!(
            engine_names, reg_names,
            "registry must match the engine node set exactly"
        );

        let before = reg_names.len();
        reg_names.dedup();
        assert_eq!(reg_names.len(), before, "no duplicate node names");
        for name in &reg_names {
            assert!(name.starts_with("factuanti:"), "unnamespaced node: {name}");
        }
    }

    /// The engine node groups (`nodes.rs` `group_factory_*`, read by C++ node
    /// registration and machine_inventory) and the registry roles
    /// (`node_defs.rs`, behind `registration_info`) are two representations of
    /// the same logical roles. They must not diverge, or the F01 step 6 typed
    /// dispatch (which reads `registration_info`) would disagree with the
    /// group-based paths. This locks the two tables together.
    #[test]
    fn engine_groups_match_registry_roles() {
        let reg = node_registry();
        for pod in crate::nodes::get_node_definitions() {
            let name = unsafe { std::ffi::CStr::from_ptr(pod.name) }
                .to_string_lossy()
                .into_owned();
            let Some(def) = reg.get(&name) else {
                continue; // name coverage: registry_covers_every_engine_node
            };
            assert_eq!(
                pod.group_factory_machine > 0,
                def.machine.is_some(),
                "{name}: machine group"
            );
            assert_eq!(pod.group_factory_belt > 0, def.belt, "{name}: belt group");
            assert_eq!(
                pod.group_factory_power > 0,
                def.power.is_some(),
                "{name}: power group"
            );
            assert_eq!(
                pod.group_factory_fluid > 0,
                def.fluid.is_some(),
                "{name}: fluid group"
            );
            assert_eq!(
                pod.group_factory_logistics > 0,
                def.logistics.is_some(),
                "{name}: logistics group"
            );
        }
    }

    /// F04 step 10: the engine `NodeDefPod.has_inventory` flag (consumed by
    /// the C++ `createMachineMetadata` list sizes) and the registry
    /// `has_inventory` signal (consumed by the C++ generic container-storage
    /// gate through `factory_node_registration_info`) are two representations
    /// of the same fact. They must not diverge, or a node could get lists but
    /// never be gated for metadata storage (the chest conservation bug).
    #[test]
    fn engine_inventory_flags_match_registry_roles() {
        let reg = node_registry();
        let mut inventory_nodes = 0;
        for pod in crate::nodes::get_node_definitions() {
            let name = unsafe { std::ffi::CStr::from_ptr(pod.name) }
                .to_string_lossy()
                .into_owned();
            let Some(def) = reg.get(&name) else {
                continue; // name coverage: registry_covers_every_engine_node
            };
            assert_eq!(
                pod.has_inventory, def.has_inventory,
                "{name}: engine pod vs registry has_inventory"
            );
            if def.has_inventory {
                inventory_nodes += 1;
            }
        }
        // The chest is the regression case: no factory group, real 8+8 lists.
        let chest = reg.registration_info("factuanti:chest").unwrap();
        assert!(chest.has_inventory, "chest must own native lists");
        assert!(chest.machine.is_none(), "chest carries no machine role");
        // Every inventory node must also be a machine or a container — the
        // signal never leaks onto belts, power, fluid, logistics, ore or
        // terrain nodes.
        for n in reg.all() {
            if n.has_inventory {
                assert!(
                    n.machine.is_some() || n.container,
                    "{} has_inventory without a machine/container role",
                    n.name
                );
            }
        }
        assert!(inventory_nodes >= 11, "expected the 10 machines + chest");
    }

    /// Factory-role nodes are exactly the placeable, factory-classified set;
    /// terrain and ore are not player-placeable. Plants (the sapling) are
    /// placeable without a factory role.
    #[test]
    fn roles_and_placeability() {
        let reg = node_registry();
        // Every factory node is placeable; terrain/ore are not.
        for n in reg.all() {
            if n.is_factory() || n.container {
                assert!(n.placeable, "{} should be placeable", n.name);
            }
            if n.terrain || n.ore {
                assert!(!n.placeable, "{} should not be player-placeable", n.name);
                assert!(
                    !n.is_factory(),
                    "{} terrain/ore must not be factory",
                    n.name
                );
            }
            // The plant role: placeable, no factory role, no inventory.
            if n.plant {
                assert!(n.placeable, "{} plant should be placeable", n.name);
                assert!(!n.is_factory(), "{} plant must not be factory", n.name);
                assert!(!n.has_inventory, "{} plant owns no lists", n.name);
            }
        }
        // Forest & tools wave: the trees.
        let trunk = reg.get("factuanti:tree_trunk").unwrap();
        assert!(trunk.terrain && !trunk.placeable);
        let leaves = reg.get("factuanti:tree_leaves").unwrap();
        assert!(leaves.terrain && !leaves.placeable);
        let sapling = reg.get("factuanti:tree_sapling").unwrap();
        assert!(sapling.plant && sapling.placeable);
        assert_eq!(sapling.item_ref, Some(321));
        // Spot-check the multi-role nodes.
        let boiler = reg.get("factuanti:boiler").unwrap();
        assert_eq!(boiler.machine, Some(MachineType::Boiler));
        assert_eq!(boiler.fluid, Some(FluidNodeType::Boiler));
        let gen = reg.get("factuanti:generator_coal").unwrap();
        assert_eq!(gen.machine, Some(MachineType::Generator));
        assert_eq!(gen.power, Some(PowerNodeType::Generator));
        // Belts and logistics orient via param2; machines do not (today).
        assert!(reg.get("factuanti:belt_mk1").unwrap().param2_facedir);
        assert!(reg.get("factuanti:sorter").unwrap().param2_facedir);
        assert!(!reg.get("factuanti:furnace_mk1").unwrap().param2_facedir);
    }

    /// machine_type() is the exact-name replacement for the C++ substring
    /// classifier — it must never guess from a substring.
    #[test]
    fn machine_type_is_exact_not_substring() {
        let reg = node_registry();
        assert_eq!(
            reg.machine_type("factuanti:furnace_mk1"),
            Some(MachineType::Furnace)
        );
        assert_eq!(
            reg.machine_type("factuanti:purifier_mk1"),
            Some(MachineType::Purifier)
        );
        // A non-machine node returns None even if its name contains a
        // machine-ish substring (the old C++ substring bug class).
        assert_eq!(reg.machine_type("factuanti:steam_turbine"), None);
        assert_eq!(reg.machine_type("factuanti:unknown_node"), None);
    }

    // === registration_info (F01 step 6 / F05): the values the C++ map-event
    // adapter used to hardcode or derive from name substrings. These lock the
    // exact content so the surgical C++ rewiring is behaviour-preserving.

    #[test]
    fn registration_info_power_values() {
        let reg = node_registry();
        // Solar: DynamicGenerator, 30 EU/tick at zenith (the old C++ constant).
        let solar = reg.registration_info("factuanti:solar_panel").unwrap();
        assert_eq!(solar.power, Some(PowerNodeType::DynamicGenerator));
        assert_eq!(solar.power_production, 30);
        assert_eq!(solar.power_capacity, 0);
        // Wind: static Generator, 40 EU/tick average.
        let wind = reg.registration_info("factuanti:wind_turbine").unwrap();
        assert_eq!(wind.power, Some(PowerNodeType::Generator));
        assert_eq!(wind.power_production, 40);
        // Battery: Storage, 10000 EU.
        let battery = reg.registration_info("factuanti:battery").unwrap();
        assert_eq!(battery.power, Some(PowerNodeType::Storage));
        assert_eq!(battery.power_capacity, 10000);
        // Pole: conducts, no production/capacity.
        let pole = reg.registration_info("factuanti:power_pole").unwrap();
        assert_eq!(pole.power, Some(PowerNodeType::Pole));
        assert_eq!(pole.power_production, 0);
        assert_eq!(pole.power_capacity, 0);
    }

    #[test]
    fn registration_info_belt_speed() {
        let reg = node_registry();
        let belt = reg.registration_info("factuanti:belt_mk1").unwrap();
        assert!(belt.belt);
        assert_eq!(belt.belt_speed, 8, "belt_mk1 speed (the old C++ constant)");
    }

    #[test]
    fn registration_info_fluid_and_logistics_types() {
        let reg = node_registry();
        assert_eq!(
            reg.registration_info("factuanti:pump").unwrap().fluid,
            Some(FluidNodeType::Pump)
        );
        assert_eq!(
            reg.registration_info("factuanti:tank").unwrap().fluid,
            Some(FluidNodeType::Tank)
        );
        assert_eq!(
            reg.registration_info("factuanti:steam_turbine")
                .unwrap()
                .fluid,
            Some(FluidNodeType::Turbine)
        );
        assert_eq!(
            reg.registration_info("factuanti:pipe").unwrap().fluid,
            Some(FluidNodeType::Pipe)
        );
        // Boiler is machine AND fluid node (dual role).
        let boiler = reg.registration_info("factuanti:boiler").unwrap();
        assert_eq!(boiler.machine, Some(MachineType::Boiler));
        assert_eq!(boiler.fluid, Some(FluidNodeType::Boiler));
        // Logistics types.
        assert_eq!(
            reg.registration_info("factuanti:sorter").unwrap().logistics,
            Some(LogisticsType::Sorter)
        );
        assert_eq!(
            reg.registration_info("factuanti:merger").unwrap().logistics,
            Some(LogisticsType::Merger)
        );
        assert_eq!(
            reg.registration_info("factuanti:splitter")
                .unwrap()
                .logistics,
            Some(LogisticsType::Splitter)
        );
    }

    #[test]
    fn registration_info_unknown_is_none() {
        let reg = node_registry();
        assert!(reg.registration_info("factuanti:unknown_node").is_none());
    }

    #[test]
    fn node_reg_info_pod_layout() {
        // The C++ mirror (factory_bridge.h NodeRegInfoPod) carries matching
        // static_asserts; this guards against a layout drift that would
        // silently misread fields across the FFI boundary.
        use crate::types::NodeRegInfoPod;
        assert_eq!(std::mem::size_of::<NodeRegInfoPod>(), 16);
        assert_eq!(std::mem::align_of::<NodeRegInfoPod>(), 4);
    }

    /// Forest & tools wave: the NodeDefPod dig-gate / chance-drop fields and
    /// the ItemDefPod tool fields. The C++ mirrors (node_registration.h)
    /// carry matching static_asserts; this guards the FFI layout.
    /// Water wave: the pod grew the liquid fields (tiles_special +
    /// liquid_* + post_effect_color) after `diggable` — 224 bytes.
    #[test]
    fn dig_pod_layout() {
        use crate::types::{ItemDefPod, NodeDefPod, SoundSpecPod};
        assert_eq!(std::mem::size_of::<NodeDefPod>(), 304);
        assert_eq!(std::mem::align_of::<NodeDefPod>(), 8);
        // Sounds wave: the sound specs appended after `sunlight_propagates`.
        assert_eq!(std::mem::size_of::<SoundSpecPod>(), 16);
        assert_eq!(std::mem::align_of::<SoundSpecPod>(), 8);
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sound_dig),
            224,
            "ABI: NodeDefPod::sound_dig (sounds wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sound_dug),
            240,
            "ABI: NodeDefPod::sound_dug (sounds wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sound_footstep),
            256,
            "ABI: NodeDefPod::sound_footstep (sounds wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sound_place),
            272,
            "ABI: NodeDefPod::sound_place (sounds wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sound_place_failed),
            288,
            "ABI: NodeDefPod::sound_place_failed (sounds wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, drop_item_id),
            150,
            "ABI: NodeDefPod::drop_item_id (phase 6)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, dig_immediate),
            152,
            "ABI: NodeDefPod::dig_immediate"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, drop_chance_item_id),
            154,
            "ABI: NodeDefPod::drop_chance_item_id"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, drop_chance_percent),
            156,
            "ABI: NodeDefPod::drop_chance_percent"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, diggable),
            157,
            "ABI: NodeDefPod::diggable"
        );
        // Water wave: the liquid fields appended after `diggable`.
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, tiles_special),
            160,
            "ABI: NodeDefPod::tiles_special (water wave)"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_alternative_flowing),
            192,
            "ABI: NodeDefPod::liquid_alternative_flowing"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_alternative_source),
            200,
            "ABI: NodeDefPod::liquid_alternative_source"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_type),
            208,
            "ABI: NodeDefPod::liquid_type"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_move_physics),
            209,
            "ABI: NodeDefPod::liquid_move_physics"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_viscosity),
            210,
            "ABI: NodeDefPod::liquid_viscosity"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_renewable),
            211,
            "ABI: NodeDefPod::liquid_renewable"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, liquid_range),
            212,
            "ABI: NodeDefPod::liquid_range"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, post_effect_color),
            216,
            "ABI: NodeDefPod::post_effect_color"
        );
        assert_eq!(
            std::mem::offset_of!(NodeDefPod, sunlight_propagates),
            220,
            "ABI: NodeDefPod::sunlight_propagates (water lighting wave)"
        );
        assert_eq!(std::mem::size_of::<ItemDefPod>(), 56);
        assert_eq!(std::mem::align_of::<ItemDefPod>(), 8);
        assert_eq!(std::mem::offset_of!(ItemDefPod, item_type), 28);
        assert_eq!(std::mem::offset_of!(ItemDefPod, tool_maxlevel), 29);
        assert_eq!(std::mem::offset_of!(ItemDefPod, tool_uses), 30);
        assert_eq!(std::mem::offset_of!(ItemDefPod, tool_punch_interval), 32);
        assert_eq!(std::mem::offset_of!(ItemDefPod, tool_dig_times), 36);
    }

    /// Forest & tools wave: the engine pods carry the ore gate (every
    /// deposit dig_immediate = 0 — a pickaxe is required), the stone gate
    /// (stone and cobble dig_immediate = 0 — the same pickaxe requirement,
    /// user design call: the bare hand never touches stone), the liquids are
    /// not diggable at all (base-Luanti semantics) and the tree content
    /// (trunk drops wood + a sapling chance, leaves drop a sapling chance,
    /// the sapling drops itself). Terrain, trees and machines keep the
    /// hand-diggable default (dig_immediate = 2).
    #[test]
    fn ore_gate_and_tree_pods() {
        let mut ore_count = 0;
        let mut stone_gated = 0;
        for pod in crate::nodes::get_node_definitions() {
            let name = unsafe { std::ffi::CStr::from_ptr(pod.name) }
                .to_string_lossy()
                .into_owned();
            let gated_stone = name == "factuanti:stone" || name == "factuanti:cobble";
            if gated_stone {
                stone_gated += 1;
            }
            if name.starts_with("factuanti:ore_") || gated_stone {
                if name.starts_with("factuanti:ore_") {
                    ore_count += 1;
                }
                assert_eq!(
                    pod.dig_immediate, 0,
                    "{name}: the pickaxe gate (deposits + stone family)"
                );
            } else if name == "factuanti:water_source"
                || name == "factuanti:water_flowing"
                || name == "factuanti:river_water_source"
                || name == "factuanti:river_water_flowing"
            {
                // The liquids: not diggable at all (diggable = false and no
                // dig_immediate gate — digging a source hung the client).
                assert!(!pod.diggable, "{name}: water is not diggable");
                assert_eq!(pod.dig_immediate, 0, "{name}: no hand-dig group either");
            } else {
                assert!(pod.diggable, "{name}: diggable by default");
                assert_eq!(
                    pod.dig_immediate, 2,
                    "{name}: terrain, trees and machines stay hand-diggable"
                );
            }
        }
        assert_eq!(ore_count, 8, "all eight deposits are gated");
        assert_eq!(stone_gated, 2, "stone and cobble are gated");

        let find = |name: &str| {
            crate::nodes::get_node_definitions()
                .into_iter()
                .find(|p| unsafe { std::ffi::CStr::from_ptr(p.name) }.to_string_lossy() == name)
                .unwrap_or_else(|| panic!("{name} missing from the engine pods"))
        };
        let trunk = find("factuanti:tree_trunk");
        assert_eq!(trunk.drop_item_id, 5, "trunk drops wood");
        assert_eq!(trunk.drop_chance_item_id, 321, "trunk can drop a sapling");
        assert!(trunk.drop_chance_percent > 0);
        let leaves = find("factuanti:tree_leaves");
        assert_eq!(leaves.drop_item_id, 0, "leaves drop nothing direct");
        assert_eq!(leaves.drop_chance_item_id, 321);
        let sapling = find("factuanti:tree_sapling");
        assert_eq!(sapling.drop_item_id, -1, "the sapling drops itself");
        assert_eq!(sapling.drop_chance_item_id, -1, "no chance drop");
    }

    /// Water wave: the four water pods are real liquids — the engine liquid
    /// simulation (servermap.cpp transformLiquidsLocal) keys on exactly
    /// these fields. The invariants locked here are the ones the flow logic
    /// reads: the symmetric source<->flowing alternative wiring (the renewal
    /// rule resolves the flowing node's own source alternative), the Luanti
    /// viscosity, the lake/river renewable+range split (the renewal rule
    /// reads the FLOWING node's flag, hence the dedicated river flowing
    /// node), the swim physics and the underwater tint.
    #[test]
    fn water_liquid_pods() {
        use crate::types::LiquidTypePod;

        let find = |name: &str| -> crate::types::NodeDefPod {
            crate::nodes::get_node_definitions()
                .into_iter()
                .find(|p| unsafe { std::ffi::CStr::from_ptr(p.name) }.to_string_lossy() == name)
                .unwrap_or_else(|| panic!("{name} missing from the engine pods"))
        };
        let cname = |p: *const std::os::raw::c_char| -> String {
            if p.is_null() {
                String::new()
            } else {
                unsafe { std::ffi::CStr::from_ptr(p) }
                    .to_string_lossy()
                    .into_owned()
            }
        };

        // The lake species: source + flowing, wired both ways.
        let src = find("factuanti:water_source");
        assert_eq!(src.liquid_type, LiquidTypePod::Source);
        assert_eq!(
            cname(src.liquid_alternative_flowing),
            "factuanti:water_flowing"
        );
        assert_eq!(
            cname(src.liquid_alternative_source),
            "factuanti:water_source"
        );
        let flow = find("factuanti:water_flowing");
        assert_eq!(flow.liquid_type, LiquidTypePod::Flowing);
        assert_eq!(flow.drawtype, crate::types::NodeDrawType::FloweringLiquid);
        assert_eq!(
            cname(flow.liquid_alternative_flowing),
            "factuanti:water_flowing"
        );
        assert_eq!(
            cname(flow.liquid_alternative_source),
            "factuanti:water_source"
        );
        // The lake spreads freely (engine-default range) and renews
        // (infinite water between two sources).
        assert!(src.liquid_renewable && flow.liquid_renewable);
        assert_eq!(src.liquid_range, 0);
        assert_eq!(flow.liquid_range, 0);

        // The river species: its OWN flowing node (the renewal rule reads
        // the flowing node's renewable flag — a shared flowing node would
        // regenerate river sources and leak the lake species), not
        // renewable, range 2 (never floods the banks).
        let rsrc = find("factuanti:river_water_source");
        assert_eq!(rsrc.liquid_type, LiquidTypePod::Source);
        assert_eq!(
            cname(rsrc.liquid_alternative_flowing),
            "factuanti:river_water_flowing"
        );
        assert_eq!(
            cname(rsrc.liquid_alternative_source),
            "factuanti:river_water_source"
        );
        let rflow = find("factuanti:river_water_flowing");
        assert_eq!(rflow.liquid_type, LiquidTypePod::Flowing);
        assert_eq!(
            cname(rflow.liquid_alternative_flowing),
            "factuanti:river_water_flowing"
        );
        assert_eq!(
            cname(rflow.liquid_alternative_source),
            "factuanti:river_water_source"
        );
        assert!(!rsrc.liquid_renewable && !rflow.liquid_renewable);
        assert_eq!(rsrc.liquid_range, 2);
        assert_eq!(rflow.liquid_range, 2);

        // Every water node: swim physics, Luanti viscosity 1, the Luanti
        // underwater tint, light propagation in BOTH directions (the pod
        // carries sunlight_propagates so the sun reaches the underwater
        // column; light_propagates lets the column light its neighbours),
        // and the flowing pods carry the liquid-mesh special tiles (top +
        // side) while the sources do not.
        for (name, pod) in [
            ("factuanti:water_source", &src),
            ("factuanti:water_flowing", &flow),
            ("factuanti:river_water_source", &rsrc),
            ("factuanti:river_water_flowing", &rflow),
        ] {
            assert!(pod.liquid_move_physics, "{name}: swim physics");
            assert_eq!(pod.liquid_viscosity, 1, "{name}: Luanti water viscosity");
            assert_ne!(pod.post_effect_color, 0, "{name}: underwater tint");
            let expect_color = if name.contains("river") {
                0x671E4C5A
            } else {
                0x671E3C5A
            };
            assert_eq!(pod.post_effect_color, expect_color, "{name}: Luanti tint");
            assert!(pod.sunlight_propagates, "{name}: sun reaches the column");
            assert!(pod.light_propagates, "{name}: light leaves the column");
        }
        for flow_pod in [&flow, &rflow] {
            assert!(
                !flow_pod.tiles_special[0].texture.is_null(),
                "flowing pod needs the liquid-mesh top tile"
            );
            assert!(
                !flow_pod.tiles_special[1].texture.is_null(),
                "flowing pod needs the liquid-mesh side tile"
            );
        }
        assert!(
            src.tiles_special[0].texture.is_null(),
            "source needs no special tile"
        );
        assert!(
            rsrc.tiles_special[0].texture.is_null(),
            "source needs no special tile"
        );

        // A non-liquid node stays LIQUID_NONE (the pod default).
        let stone = find("factuanti:stone");
        assert_eq!(stone.liquid_type, LiquidTypePod::None);
        assert!(!stone.liquid_move_physics);
        assert_eq!(stone.post_effect_color, 0);
    }

    // === F10 progression tiers (rule U3): the unlock_tier content values for
    // the 24 player-placeable nodes. These lock the approved balance mapping
    // (guide 11b §F10) so a later change cannot silently re-gate content.

    /// The full approved mapping (name -> unlock_tier) for every placeable
    /// node. Mirrors `NODE_UNLOCK_TIERS` in `load()`; kept separate so the
    /// stability test compares the built registry against an independent
    /// copy of the intended content.
    fn expected_unlock_tiers() -> Vec<(&'static str, u8)> {
        vec![
            // Tier 0 — passive basics, no power or progress required.
            ("factuanti:chest", 0),
            ("factuanti:belt_mk1", 0),
            ("factuanti:power_pole", 0),
            ("factuanti:tree_sapling", 0),
            // Tier 1 — steam/iron era (unlocked by M0 coal discovery).
            ("factuanti:generator_coal", 1),
            ("factuanti:steam_turbine", 1),
            ("factuanti:furnace_mk1", 1),
            ("factuanti:purifier_mk1", 1),
            ("factuanti:miner_mk1", 1),
            ("factuanti:boiler", 1),
            ("factuanti:pump", 1),
            ("factuanti:pipe", 1),
            ("factuanti:tank", 1),
            // Tier 2 — steel/electricity/solar/construction era (M2/M3).
            ("factuanti:solar_panel", 2),
            ("factuanti:wind_turbine", 2),
            ("factuanti:battery", 2),
            ("factuanti:furnace_mk2", 2),
            ("factuanti:electric_furnace", 2),
            ("factuanti:assembler_mk1", 2),
            ("factuanti:mixer", 2),
            ("factuanti:sorter", 2),
            ("factuanti:merger", 2),
            ("factuanti:splitter", 2),
            // Tier 3 — oil/nuclear era (M4).
            ("factuanti:refinery", 3),
            ("factuanti:enricher", 3),
        ]
    }

    #[test]
    fn node_unlock_tier_table_is_stable() {
        let reg = node_registry();
        let expected = expected_unlock_tiers();

        // Every placeable node carries exactly its approved tier, and the
        // placeable set has no extra/missing member.
        let mut placeable: Vec<(&str, u8)> = reg
            .all()
            .iter()
            .filter(|n| n.placeable)
            .map(|n| (n.name, n.unlock_tier))
            .collect();
        placeable.sort();
        let mut expected = expected;
        expected.sort();
        assert_eq!(
            placeable, expected,
            "placeable node unlock tiers must match the approved F10 mapping"
        );

        // Non-placeable nodes (ore deposits, terrain) are mapgen-placed; U3
        // never gates them, so they keep the default tier 0.
        for n in reg.all() {
            if !n.placeable {
                assert_eq!(
                    n.unlock_tier, 0,
                    "{} is mapgen-only, its tier must stay 0",
                    n.name
                );
            }
        }
    }

    #[test]
    fn node_unlock_tiers_are_bounded_and_on_placeable_nodes() {
        let reg = node_registry();
        // M5/M6 raise the ceiling to 4, the highest tier any node may use.
        const MAX_CEILING: u8 = 4;
        for n in reg.all() {
            assert!(
                n.unlock_tier <= MAX_CEILING,
                "{}: unlock_tier {} exceeds the max milestone ceiling {}",
                n.name,
                n.unlock_tier,
                MAX_CEILING
            );
            if n.unlock_tier > 0 {
                assert!(
                    n.placeable,
                    "{}: a non-zero tier implies a player-placeable node",
                    n.name
                );
            }
        }
    }

    #[test]
    fn node_placeable_respects_unlock_tier() {
        use crate::content::progression::node_placeable;
        let reg = node_registry();
        let chest = reg.get("factuanti:chest").unwrap();
        let turbine = reg.get("factuanti:steam_turbine").unwrap();
        let solar = reg.get("factuanti:solar_panel").unwrap();
        let refinery = reg.get("factuanti:refinery").unwrap();

        // Fresh world (ceiling 0): only tier-0 nodes are placeable.
        assert!(
            node_placeable(chest.unlock_tier, 0),
            "tier 0 is always placeable"
        );
        assert!(
            !node_placeable(turbine.unlock_tier, 0),
            "tier 1 is locked at ceiling 0"
        );
        assert!(
            !node_placeable(solar.unlock_tier, 0),
            "tier 2 is locked at ceiling 0"
        );
        // After M0 (ceiling 1): tier <= 1 placeable. M1 builds the turbine.
        assert!(
            node_placeable(turbine.unlock_tier, 1),
            "M1 turbine must be reachable at ceiling 1"
        );
        assert!(
            !node_placeable(solar.unlock_tier, 1),
            "tier 2 is still locked at ceiling 1"
        );
        // After M3 (ceiling 2): tier <= 2 placeable. M3 builds the solar panel.
        assert!(
            node_placeable(solar.unlock_tier, 2),
            "M3 solar panel must be reachable at ceiling 2"
        );
        assert!(
            !node_placeable(refinery.unlock_tier, 2),
            "tier 3 is locked at ceiling 2"
        );
        // After M4 (ceiling 3): tier <= 3 placeable.
        assert!(
            node_placeable(refinery.unlock_tier, 3),
            "tier 3 is reachable at ceiling 3"
        );
    }
}
