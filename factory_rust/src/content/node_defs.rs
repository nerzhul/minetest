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
    /// Power-node role, if any.
    pub power: Option<PowerNodeType>,
    /// Fluid-node role, if any.
    pub fluid: Option<FluidNodeType>,
    /// Logistics role, if any.
    pub logistics: Option<LogisticsType>,
    /// Ore-deposit node: mapgen-generated, mined by the player, carries a
    /// purity/remaining deposit (phase 6b).
    pub ore: bool,
    /// Plain terrain node: mapgen-only, no factory role.
    pub terrain: bool,
    /// Container node: chest-like native inventory.
    pub container: bool,
    /// True when a player places this node from the hand (crafted factory and
    /// container nodes). Terrain and ore are mapgen-placed, not player-
    /// placeable in survival.
    pub placeable: bool,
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
            power: None,
            fluid: None,
            logistics: None,
            ore: false,
            terrain: false,
            container: false,
            placeable: false,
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
            d
        }
        fn belt(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.belt = true;
            d.placeable = true;
            d.param2_facedir = true;
            d
        }
        fn power(name: &'static str, p: PowerNodeType) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.power = Some(p);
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
        fn container(name: &'static str) -> NodeDef {
            let mut d = NodeDef::new(name);
            d.container = true;
            d.placeable = true;
            d
        }

        let mut nodes = vec![
            // Machines.
            machine("factuanti:miner_mk1", MachineType::Miner),
            machine("factuanti:furnace_mk1", MachineType::Furnace),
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
            belt("factuanti:belt_mk1"),
            // Power nodes.
            power("factuanti:power_pole", PowerNodeType::Pole),
            power("factuanti:solar_panel", PowerNodeType::DynamicGenerator),
            power("factuanti:wind_turbine", PowerNodeType::Generator),
            power("factuanti:battery", PowerNodeType::Storage),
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
            terrain("factuanti:river_water_source"),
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
        ];
        for (name, id) in NODE_ITEM_IDS {
            if let Some(d) = nodes.iter_mut().find(|n| n.name == *name) {
                d.item_ref = Some(*id);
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

    /// Factory-role nodes are exactly the placeable, factory-classified set;
    /// terrain and ore are not player-placeable.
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
        }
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
}
