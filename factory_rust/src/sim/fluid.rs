// Fluid simulation — phase 4b: pipes, pumps, tanks, boilers, turbines.
//
// DISCRETE per-tick model (no continuous CFD): each node has an integer
// volume; each tick, pumps/boilers/turbines act, then levels equalise
// between connected nodes (communicating vessels).
//
// DEVIATIONS FROM THE PLAN (documented):
// - Adapted to the BlockPos struct (the plan used arrays).
// - The fluid tick is SYNCHRONOUS on the main thread (inside request_tick,
//   before the machine snapshot): light O(n), no async snapshot/results
//   needed for fluids in phase 4b.
// - Boiler coal and turbine EU injection into the power grid: handled in
//   FactorySim (phase 6), not here.

use super::delta::SimDelta;
use super::BlockPos;
use std::collections::{HashMap, HashSet};

/// Fluid type.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FluidType {
    None = 0,
    Water = 1,
    Steam = 2,
    // Reserved for the refinery (phase 6b+): not constructed yet.
    #[allow(dead_code)]
    CrudeOil = 3,
    #[allow(dead_code)]
    Fuel = 4,
}

/// Fluid node type.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FluidNodeType {
    Pipe = 0,     // transports, limited capacity
    Pump = 1,     // extracts from a source, pushes into the network
    Tank = 2,     // stores a large quantity
    Boiler = 3,   // water + coal -> steam
    Turbine = 4,  // steam -> EU
    Refinery = 5, // crude oil -> fuel (phase 6)
}

/// Pump extraction rate (units/tick).
pub const PUMP_RATE: u32 = 5;

/// Default tank capacity (units).
pub const TANK_CAPACITY: u32 = 1000;

/// Boiler boiling temperature threshold.
pub const BOIL_TEMPERATURE: u8 = 100;

/// Max equalisation speed per node per tick (units).
pub const EQUALIZE_STEP: i32 = 10;

/// A node in the fluid network.
#[derive(Clone, Copy, Debug)]
pub struct FluidNode {
    pub pos: BlockPos,
    pub node_type: FluidNodeType,

    /// Fluid contained in this node.
    pub fluid_type: FluidType,
    /// Current volume (in discrete units).
    pub volume: u32,
    /// Max capacity of this node.
    pub capacity: u32,

    /// For pumps: extraction rate per tick.
    pub pump_rate: u32,
    /// For boilers: current temperature (0-100).
    pub temperature: u8,
    /// For turbines: EU produced per unit of steam.
    pub eu_per_steam: u32,
}

impl FluidNode {
    pub fn new_pipe(pos: BlockPos) -> Self {
        Self {
            pos,
            node_type: FluidNodeType::Pipe,
            fluid_type: FluidType::None,
            volume: 0,
            capacity: 100,
            pump_rate: 0,
            temperature: 0,
            eu_per_steam: 0,
        }
    }

    pub fn new_pump(pos: BlockPos, rate: u32) -> Self {
        Self {
            pos,
            node_type: FluidNodeType::Pump,
            fluid_type: FluidType::Water,
            volume: 0,
            capacity: 100,
            pump_rate: rate,
            temperature: 0,
            eu_per_steam: 0,
        }
    }

    pub fn new_tank(pos: BlockPos, capacity: u32) -> Self {
        Self {
            pos,
            node_type: FluidNodeType::Tank,
            fluid_type: FluidType::None,
            volume: 0,
            capacity,
            pump_rate: 0,
            temperature: 0,
            eu_per_steam: 0,
        }
    }

    pub fn new_boiler(pos: BlockPos) -> Self {
        Self {
            pos,
            node_type: FluidNodeType::Boiler,
            fluid_type: FluidType::Water,
            volume: 0,
            capacity: 500,
            pump_rate: 0,
            temperature: 0,
            eu_per_steam: 0,
        }
    }

    pub fn new_turbine(pos: BlockPos) -> Self {
        Self {
            pos,
            node_type: FluidNodeType::Turbine,
            // An empty turbine carries NO fluid: it must not drain the
            // network's water as "steam" (the increment-0 spike caught
            // exactly that — the initial Steam label made a fresh turbine
            // eat water for EU until it drained to zero, flipped to None,
            // adopted Water and died). Steam arrives as a NETWORK state:
            // the consumption check pairs the own label with
            // network_carries_steam.
            fluid_type: FluidType::None,
            volume: 0,
            capacity: 200,
            pump_rate: 0,
            temperature: 0,
            eu_per_steam: 5, // 5 EU per unit of steam
        }
    }

    /// Fill percentage (0-100).
    pub fn fill_percent(&self) -> u8 {
        if self.capacity == 0 {
            return 0;
        }
        ((self.volume as u64 * 100) / self.capacity as u64) as u8
    }
}

/// A connected fluid network.
#[derive(Clone, Debug)]
pub struct FluidNetwork {
    // Network identifier (keyed in the manager); not read yet.
    #[allow(dead_code)]
    pub id: u32,
    pub members: HashSet<BlockPos>,
    /// Fluid type in this network (a network transports only one fluid).
    pub fluid_type: FluidType,
    /// Total volume in the network.
    pub total_volume: u32,
    /// Total capacity of the network.
    pub total_capacity: u32,
}

impl FluidNetwork {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            members: HashSet::new(),
            fluid_type: FluidType::None,
            total_volume: 0,
            total_capacity: 0,
        }
    }

    pub fn recompute(&mut self, nodes: &HashMap<BlockPos, FluidNode>) {
        self.total_volume = 0;
        self.total_capacity = 0;
        self.fluid_type = FluidType::None;

        for pos in &self.members {
            if let Some(node) = nodes.get(pos) {
                self.total_volume += node.volume;
                self.total_capacity += node.capacity;
                // The fluid type is determined by the first non-empty node
                if self.fluid_type == FluidType::None && node.fluid_type != FluidType::None {
                    self.fluid_type = node.fluid_type;
                }
            }
        }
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

/// Manager of all fluid networks.
#[derive(Clone, Debug)]
pub struct FluidGridManager {
    nodes: HashMap<BlockPos, FluidNode>,
    networks: HashMap<u32, FluidNetwork>,
    pos_to_network: HashMap<BlockPos, u32>,
    next_network_id: u32,
}

impl FluidGridManager {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            networks: HashMap::new(),
            pos_to_network: HashMap::new(),
            next_network_id: 1,
        }
    }

    pub fn add_node(&mut self, node: FluidNode) {
        let pos = node.pos;
        self.nodes.insert(pos, node);
        self.rebuild_all_networks();
    }

    /// Adds several nodes at once (a single rebuild).
    pub fn add_nodes(&mut self, nodes: impl IntoIterator<Item = FluidNode>) {
        for node in nodes {
            self.nodes.insert(node.pos, node);
        }
        self.rebuild_all_networks();
    }

    pub fn remove_node(&mut self, pos: BlockPos) -> Option<FluidNode> {
        let node = self.nodes.remove(&pos);
        if node.is_some() {
            self.pos_to_network.remove(&pos);
            self.rebuild_all_networks();
        }
        node
    }

    /// Rebuilds all networks (BFS, identical to the power grid).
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

            let mut network = FluidNetwork::new(network_id);
            let mut queue = vec![*start_pos];

            while let Some(pos) = queue.pop() {
                if visited.contains(&pos) {
                    continue;
                }
                visited.insert(pos);
                network.members.insert(pos);
                self.pos_to_network.insert(pos, network_id);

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

    /// Fluid tick: pumps, turbines, equalisation.
    ///
    /// NOTE (phase 6): boiler coal burning was MOVED to
    /// FactorySim::tick_boilers — it needs access to the machines (the
    /// boiler's coal inventory, also registered as a machine). The manager
    /// only handles pumps/turbines/equalisation now.
    ///
    /// Returns the (position, EU) PER TURBINE — FactorySim injects the
    /// production into the power grid (generator node at each turbine
    /// position, phase 6).
    ///
    /// F04 step 12: the fluid deltas are COLLECTED into `deltas` (not pushed
    /// to the public queue) — FactorySim routes them through the TickResults
    /// generation-gated boundary, so a stale fluid tick never publishes.
    pub fn tick(&mut self, deltas: &mut Vec<SimDelta>) -> Vec<(BlockPos, u32)> {
        let mut turbine_eu: Vec<(BlockPos, u32)> = Vec::new();

        // 1. Pumps: extract water (infinite source in phase 4b) and inject
        //    it into the network.
        let pump_positions: Vec<BlockPos> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.node_type == FluidNodeType::Pump)
            .map(|(p, _)| *p)
            .collect();

        for pos in pump_positions {
            if let Some(node) = self.nodes.get_mut(&pos) {
                if node.volume + node.pump_rate <= node.capacity {
                    node.volume += node.pump_rate;
                    node.fluid_type = FluidType::Water;
                }
            }
        }

        // 2. Turbines: consume steam and produce EU.
        let turbine_positions: Vec<BlockPos> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.node_type == FluidNodeType::Turbine)
            .map(|(p, _)| *p)
            .collect();

        for pos in turbine_positions {
            // Steam arrives as a NETWORK state: the boiler boils its own
            // node while equalisation spreads the volume — the turbine
            // consumes while its network carries steam (its own label may
            // lag the boil by a tick). Computed before the mutable borrow.
            let steam_available = {
                let own_steam = self
                    .nodes
                    .get(&pos)
                    .map(|n| n.fluid_type == FluidType::Steam)
                    .unwrap_or(false);
                own_steam || self.network_carries_steam(pos)
            };
            if let Some(node) = self.nodes.get_mut(&pos) {
                if steam_available && node.volume > 0 {
                    let steam_consumed = node.volume.min(5); // 5 units/tick max
                    node.volume -= steam_consumed;
                    let eu = steam_consumed * node.eu_per_steam;
                    turbine_eu.push((pos, eu));

                    if node.volume == 0 {
                        node.fluid_type = FluidType::None;
                    }

                    deltas.push(SimDelta::fluid_state_change(
                        pos,
                        node.fluid_type as u8,
                        node.fill_percent(),
                    ));
                }
            }
        }

        // 3. Passive flow: equalise levels between connected nodes
        //    (communicating vessels).
        self.equalize_networks(deltas);

        turbine_eu
    }

    /// True when any member of `pos`'s network carries Steam. The boiler
    /// boils its own node (type → Steam) while equalisation spreads the
    /// volume — a turbine downstream consumes while the NETWORK carries
    /// steam, even when its own label still reads Water (the boil is
    /// recent and the adoption lags a tick).
    fn network_carries_steam(&self, pos: BlockPos) -> bool {
        let Some(&net_id) = self.pos_to_network.get(&pos) else {
            return false;
        };
        let Some(network) = self.networks.get(&net_id) else {
            return false;
        };
        for &member in &network.members {
            if let Some(node) = self.nodes.get(&member) {
                if node.fluid_type == FluidType::Steam {
                    return true;
                }
            }
        }
        false
    }

    /// Equalises fluid levels in each network (communicating vessels).
    fn equalize_networks(&mut self, deltas: &mut Vec<SimDelta>) {
        let network_ids: Vec<u32> = self.networks.keys().copied().collect();

        for net_id in network_ids {
            let mut members: Vec<BlockPos> = match self.networks.get(&net_id) {
                Some(n) => n.members.iter().copied().collect(),
                None => continue,
            };
            // Deterministic order: the greedy matching below depends on it.
            members.sort_by_key(|p| (p.x, p.y, p.z));

            if members.len() < 2 {
                continue;
            }

            // Dominant fluid type of the network — STEAM OUTRANKS WATER:
            // the boiler's boil must out-rank the pump's water so the
            // None-type receivers adopt steam while the boiler boils (the
            // turbine's own check — network_carries_steam — sees it too).
            let mut dominant_type: Option<FluidType> = None;
            for p in &members {
                if let Some(node) = self.nodes.get(p) {
                    if node.fluid_type == FluidType::Steam {
                        dominant_type = Some(FluidType::Steam);
                        break;
                    }
                    if node.fluid_type == FluidType::Water && dominant_type.is_none() {
                        dominant_type = Some(FluidType::Water);
                    }
                }
            }

            // Compute the target level (mean weighted by capacity)
            let total_volume: u32 = members
                .iter()
                .filter_map(|p| self.nodes.get(p))
                .map(|n| n.volume)
                .sum();
            let total_capacity: u32 = members
                .iter()
                .filter_map(|p| self.nodes.get(p))
                .map(|n| n.capacity)
                .sum();

            if total_capacity == 0 {
                continue;
            }

            // Zero-sum redistribution: donors give and receivers take against
            // integer per-node targets, and the moved total is min(give, want).
            // The old per-node clamped adjustment broke the zero-sum property
            // and minted (or destroyed) fluid on asymmetric networks.
            let mut donors: Vec<(BlockPos, u32)> = Vec::new();
            let mut receivers: Vec<(BlockPos, u32)> = Vec::new();
            for pos in &members {
                let Some(node) = self.nodes.get(pos) else {
                    continue;
                };
                let target =
                    (total_volume as u64 * node.capacity as u64 / total_capacity as u64) as u32;
                if node.volume > target {
                    donors.push((*pos, (node.volume - target).min(EQUALIZE_STEP as u32)));
                } else if node.volume < target {
                    receivers.push((*pos, (target - node.volume).min(EQUALIZE_STEP as u32)));
                }
            }
            let give: u32 = donors.iter().map(|d| d.1).sum();
            let want: u32 = receivers.iter().map(|r| r.1).sum();
            let mut remaining = give.min(want);

            // Greedy matching in sorted order: deterministic and conservative.
            let mut changed: Vec<BlockPos> = Vec::new();
            let (mut di, mut ri) = (0usize, 0usize);
            let mut donor_left = donors.first().map(|d| d.1).unwrap_or(0);
            let mut recv_left = receivers.first().map(|r| r.1).unwrap_or(0);
            while remaining > 0 && di < donors.len() && ri < receivers.len() {
                let amount = remaining.min(donor_left).min(recv_left);
                if amount > 0 {
                    let (from, to) = (donors[di].0, receivers[ri].0);
                    if let Some(node) = self.nodes.get_mut(&from) {
                        node.volume -= amount;
                    }
                    if let Some(node) = self.nodes.get_mut(&to) {
                        node.volume += amount;
                        // Type propagation: a node receiving fluid with no
                        // known type adopts the network's dominant type.
                        if node.fluid_type == FluidType::None {
                            if let Some(dt) = dominant_type {
                                node.fluid_type = dt;
                            }
                        }
                    }
                    changed.push(from);
                    changed.push(to);
                    remaining -= amount;
                    donor_left -= amount;
                    recv_left -= amount;
                }
                if donor_left == 0 {
                    di += 1;
                    donor_left = donors.get(di).map(|d| d.1).unwrap_or(0);
                }
                if recv_left == 0 {
                    ri += 1;
                    recv_left = receivers.get(ri).map(|r| r.1).unwrap_or(0);
                }
            }
            changed.sort_by_key(|p| (p.x, p.y, p.z));
            changed.dedup();
            for pos in changed {
                if let Some(node) = self.nodes.get(&pos) {
                    deltas.push(SimDelta::fluid_state_change(
                        pos,
                        node.fluid_type as u8,
                        node.fill_percent(),
                    ));
                }
            }
        }
    }

    /// Iterate all fluid nodes (F08 section 4 capture).
    pub fn nodes(&self) -> impl Iterator<Item = &FluidNode> {
        self.nodes.values()
    }

    pub fn get_node(&self, pos: BlockPos) -> Option<&FluidNode> {
        self.nodes.get(&pos)
    }

    pub fn get_node_mut(&mut self, pos: BlockPos) -> Option<&mut FluidNode> {
        self.nodes.get_mut(&pos)
    }

    /// Network of a node (debug accessor; keeps pos_to_network live).
    #[allow(dead_code)]
    pub fn get_network_of(&self, pos: BlockPos) -> Option<u32> {
        self.pos_to_network.get(&pos).copied()
    }

    pub fn network_count(&self) -> usize {
        self.networks.len()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

impl Default for FluidGridManager {
    fn default() -> Self {
        Self::new()
    }
}
