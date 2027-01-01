// Power grid simulation — phase 4.
//
// Network detection by BFS 6-connectivity (full rebuild on each
// place/break — O(n), acceptable for thousands of nodes; an incremental
// union-find would come in a later phase). Production/consumption solver +
// load-shedding by priority on deficit. Batteries (Storage): automatic
// charge/discharge of surplus/deficit.

use super::BlockPos;
use std::collections::{HashMap, HashSet};

/// Generator production (EU/tick) — phase 4 plan value.
pub const GENERATOR_PRODUCTION_EU: u32 = 100;

/// Default load-shedding priority (0 = high, 255 = low). The priority
/// configuration UI comes in phase 5.
pub const DEFAULT_PRIORITY: u8 = 128;

/// Power node type.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerNodeType {
    /// Pole/cable: conducts electricity, produces and consumes nothing.
    Pole = 0,
    /// Generator: produces energy.
    Generator = 1,
    /// Consuming machine.
    Consumer = 2,
    /// Battery: stores and returns.
    Storage = 3,
    /// Dynamic generator (phase 6: solar — production recomputed every
    /// tick from the day/night cycle).
    DynamicGenerator = 4,
}

/// Max charge/discharge per tick of a network with batteries (phase 6 —
/// plan ratio: "Max charge/discharge 100 EU/tick").
pub const CHARGE_RATE_PER_TICK: u32 = 100;

/// A node in the power grid.
#[derive(Clone, Copy, Debug)]
pub struct PowerNode {
    pub pos: BlockPos,
    pub node_type: PowerNodeType,
    /// Production in EU/tick (for generators). For a DYNAMIC generator
    /// (solar), this is the CURRENT production (base x day/night cycle) —
    /// the base is in base_production.
    pub production: u32,
    /// Consumption in EU/tick (for consumers).
    pub demand: u32,
    /// Load-shedding priority: 0 = high (never shed), 255 = low (shed
    /// first). The solver currently uses a global DEFAULT_PRIORITY; the
    /// per-node priority is reserved for the phase 5+ configuration UI.
    #[allow(dead_code)]
    pub priority: u8,
    /// For batteries: current charge.
    pub charge: u32,
    /// For batteries: max capacity.
    pub capacity: u32,
    /// Dynamic generator (phase 6: solar — production recomputed every
    /// tick from the day/night cycle).
    pub is_dynamic: bool,
    /// Base production of a dynamic generator (at zenith).
    pub base_production: u32,
}

impl PowerNode {
    pub fn new_pole(pos: BlockPos) -> Self {
        Self {
            pos,
            node_type: PowerNodeType::Pole,
            production: 0,
            demand: 0,
            priority: DEFAULT_PRIORITY,
            charge: 0,
            capacity: 0,
            is_dynamic: false,
            base_production: 0,
        }
    }

    pub fn new_generator(pos: BlockPos, production: u32) -> Self {
        Self {
            pos,
            node_type: PowerNodeType::Generator,
            production,
            demand: 0,
            priority: DEFAULT_PRIORITY,
            charge: 0,
            capacity: 0,
            is_dynamic: false,
            base_production: 0,
        }
    }

    /// Dynamic generator (phase 6): production = base x daily factor,
    /// recomputed every tick (solar).
    pub fn new_dynamic_generator(pos: BlockPos, base_production: u32) -> Self {
        Self {
            pos,
            node_type: PowerNodeType::Generator,
            production: base_production,
            demand: 0,
            priority: DEFAULT_PRIORITY,
            charge: 0,
            capacity: 0,
            is_dynamic: true,
            base_production,
        }
    }

    pub fn new_consumer(pos: BlockPos, demand: u32) -> Self {
        Self {
            pos,
            node_type: PowerNodeType::Consumer,
            production: 0,
            demand,
            priority: DEFAULT_PRIORITY,
            charge: 0,
            capacity: 0,
            is_dynamic: false,
            base_production: 0,
        }
    }

    pub fn new_storage(pos: BlockPos, capacity: u32) -> Self {
        Self {
            pos,
            node_type: PowerNodeType::Storage,
            production: 0,
            demand: 0,
            priority: DEFAULT_PRIORITY,
            charge: 0,
            capacity,
            is_dynamic: false,
            base_production: 0,
        }
    }
}

/// A connected power network.
#[derive(Clone, Debug)]
pub struct PowerNetwork {
    // Network identifier (the manager keys networks by it); not read
    // separately.
    #[allow(dead_code)]
    pub id: u32,
    /// Positions of all nodes in the network.
    pub members: HashSet<BlockPos>,
    /// Total production per tick.
    pub total_production: u32,
    /// Total demand per tick.
    pub total_demand: u32,
    /// Satisfaction ratio: 0.0 to 1.0.
    pub satisfaction: f32,
    /// Total available storage.
    pub total_storage: u32,
    /// Current total battery charge.
    pub total_charge: u32,
}

impl PowerNetwork {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            members: HashSet::new(),
            total_production: 0,
            total_demand: 0,
            satisfaction: 1.0,
            total_storage: 0,
            total_charge: 0,
        }
    }

    /// Recomputes the totals from the member nodes.
    pub fn recompute(&mut self, nodes: &HashMap<BlockPos, PowerNode>) {
        self.total_production = 0;
        self.total_demand = 0;
        self.total_storage = 0;
        self.total_charge = 0;

        for pos in &self.members {
            if let Some(node) = nodes.get(pos) {
                self.total_production += node.production;
                self.total_demand += node.demand;
                if node.node_type == PowerNodeType::Storage {
                    self.total_storage += node.capacity;
                    self.total_charge += node.charge;
                }
            }
        }

        if self.total_demand == 0 {
            self.satisfaction = 1.0;
        } else {
            // Satisfaction must reflect the power deliverable THIS tick:
            // production plus what the batteries can actually discharge
            // (capped by CHARGE_RATE_PER_TICK), never their stored stock.
            let available = self.total_production + self.total_charge.min(CHARGE_RATE_PER_TICK);
            self.satisfaction = if available >= self.total_demand {
                1.0
            } else {
                available as f32 / self.total_demand as f32
            };
        }
    }

    /// Determines whether a consumer with this priority is powered.
    pub fn is_powered(&self, priority: u8) -> bool {
        if self.satisfaction >= 1.0 {
            return true;
        }
        // Load-shedding by priority: low priorities (high value) are cut
        // first.
        let cutoff = (self.satisfaction * 255.0) as u8;
        priority <= cutoff
    }
}

/// 6-direction connectivity offsets.
const NEIGHBOR_OFFSETS: [[i16; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// Manager of all power networks.
#[derive(Clone, Debug)]
pub struct PowerGridManager {
    /// All power nodes by position.
    nodes: HashMap<BlockPos, PowerNode>,

    /// Networks indexed by id.
    networks: HashMap<u32, PowerNetwork>,

    /// position -> network_id mapping.
    pos_to_network: HashMap<BlockPos, u32>,

    /// Next available network id.
    next_network_id: u32,
}

impl PowerGridManager {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            networks: HashMap::new(),
            pos_to_network: HashMap::new(),
            next_network_id: 1,
        }
    }

    /// Adds a power node. Rebuilds the networks.
    pub fn add_node(&mut self, node: PowerNode) {
        let pos = node.pos;
        self.nodes.insert(pos, node);
        self.rebuild_all_networks();
    }

    /// Adds several nodes at once (a single rebuild).
    pub fn add_nodes(&mut self, nodes: impl IntoIterator<Item = PowerNode>) {
        for node in nodes {
            self.nodes.insert(node.pos, node);
        }
        self.rebuild_all_networks();
    }

    /// Removes a power node. May split a network in two.
    pub fn remove_node(&mut self, pos: BlockPos) -> Option<PowerNode> {
        let node = self.nodes.remove(&pos);
        if node.is_some() {
            self.pos_to_network.remove(&pos);
            self.rebuild_all_networks();
        }
        node
    }

    /// Explicit rebuild (benchmarks/tests).
    pub fn rebuild(&mut self) {
        self.rebuild_all_networks();
    }

    /// Rebuilds all networks from scratch (global BFS).
    ///
    /// Complexity: O(n) where n = number of power nodes. Acceptable for
    /// thousands of nodes. For tens of thousands, move to an incremental
    /// union-find.
    fn rebuild_all_networks(&mut self) {
        self.networks.clear();
        self.pos_to_network.clear();
        self.next_network_id = 1;

        let positions: Vec<BlockPos> = self.nodes.keys().copied().collect();
        let mut visited: HashSet<BlockPos> = HashSet::new();

        for start_pos in &positions {
            if visited.contains(start_pos) {
                continue;
            }

            let network_id = self.next_network_id;
            self.next_network_id += 1;

            let mut network = PowerNetwork::new(network_id);
            let mut queue = vec![*start_pos];

            while let Some(pos) = queue.pop() {
                if visited.contains(&pos) {
                    continue;
                }
                visited.insert(pos);
                network.members.insert(pos);
                self.pos_to_network.insert(pos, network_id);

                // Check the 6 neighbours
                for offset in NEIGHBOR_OFFSETS {
                    let neighbor = BlockPos {
                        x: pos.x.wrapping_add(offset[0]),
                        y: pos.y.wrapping_add(offset[1]),
                        z: pos.z.wrapping_add(offset[2]),
                    };
                    if self.nodes.contains_key(&neighbor) && !visited.contains(&neighbor) {
                        queue.push(neighbor);
                    }
                }
            }

            network.recompute(&self.nodes);
            self.networks.insert(network_id, network);
        }
    }

    /// Returns the network a position belongs to.
    pub fn get_network(&self, pos: BlockPos) -> Option<&PowerNetwork> {
        let net_id = self.pos_to_network.get(&pos)?;
        self.networks.get(net_id)
    }

    /// Power node at a position (tests/debug/future FFI).
    /// Iterate all power nodes (F08 section 3 capture).
    pub fn nodes(&self) -> impl Iterator<Item = &PowerNode> {
        self.nodes.values()
    }

    pub fn get_node(&self, pos: BlockPos) -> Option<&PowerNode> {
        self.nodes.get(&pos)
    }

    pub fn get_node_mut(&mut self, pos: BlockPos) -> Option<&mut PowerNode> {
        self.nodes.get_mut(&pos)
    }

    /// Checks whether a machine at this position is powered.
    pub fn is_machine_powered(&self, pos: BlockPos, priority: u8) -> bool {
        match self.get_network(pos) {
            Some(network) => network.is_powered(priority),
            None => false,
        }
    }

    /// Recompute every network's totals (production/demand/storage) after
    /// external edits to node fields — no battery charge/discharge side
    /// effects. `tick` folds this into its own pass; the generators read the
    /// totals in between, so demand synced from machine intent must be
    /// visible within the same tick.
    pub fn recompute_totals(&mut self) {
        for network in self.networks.values_mut() {
            network.recompute(&self.nodes);
        }
    }

    /// Network tick: updates battery charges/discharges.
    pub fn tick(&mut self) {
        let network_ids: Vec<u32> = self.networks.keys().copied().collect();
        for net_id in network_ids {
            // Recompute first (battery charges may have moved)
            if let Some(network) = self.networks.get_mut(&net_id) {
                network.recompute(&self.nodes);
            }
            let (surplus, deficit) = {
                let network = match self.networks.get(&net_id) {
                    Some(n) => n,
                    None => continue,
                };
                if network.total_production > network.total_demand {
                    (network.total_production - network.total_demand, 0)
                } else if network.total_production < network.total_demand {
                    (0, network.total_demand - network.total_production)
                } else {
                    (0, 0)
                }
            };

            if surplus > 0 {
                self.distribute_charge(net_id, surplus);
            } else if deficit > 0 {
                self.distribute_discharge(net_id, deficit);
            }
        }
    }

    fn distribute_charge(&mut self, network_id: u32, amount: u32) {
        // Per-tick cap (phase 6) — beyond that, the surplus is not stored
        // (like unrequested generators).
        let amount = amount.min(CHARGE_RATE_PER_TICK);
        let members: Vec<BlockPos> = self
            .networks
            .get(&network_id)
            .map(|n| n.members.iter().copied().collect())
            .unwrap_or_default();

        let mut remaining = amount;
        for pos in members {
            if remaining == 0 {
                break;
            }
            if let Some(node) = self.nodes.get_mut(&pos) {
                if node.node_type == PowerNodeType::Storage {
                    let space = node.capacity.saturating_sub(node.charge);
                    let to_add = space.min(remaining);
                    node.charge += to_add;
                    remaining -= to_add;
                }
            }
        }
    }

    fn distribute_discharge(&mut self, network_id: u32, amount: u32) {
        // Per-tick cap (phase 6).
        let amount = amount.min(CHARGE_RATE_PER_TICK);
        let members: Vec<BlockPos> = self
            .networks
            .get(&network_id)
            .map(|n| n.members.iter().copied().collect())
            .unwrap_or_default();

        let mut remaining = amount;
        for pos in members {
            if remaining == 0 {
                break;
            }
            if let Some(node) = self.nodes.get_mut(&pos) {
                if node.node_type == PowerNodeType::Storage {
                    let to_take = node.charge.min(remaining);
                    node.charge -= to_take;
                    remaining -= to_take;
                }
            }
        }
    }

    /// Updates a node's production (dynamic generators — phase 6: solar
    /// recomputed from the day/night cycle). Networks are recomputed at the
    /// next tick().
    pub fn set_node_production(&mut self, pos: BlockPos, production: u32) {
        if let Some(node) = self.nodes.get_mut(&pos) {
            node.production = production;
        }
    }

    pub fn network_count(&self) -> usize {
        self.networks.len()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

impl Default for PowerGridManager {
    fn default() -> Self {
        Self::new()
    }
}
