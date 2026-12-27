// Mini quest / feat ("hauts fait") engine — really simple, feedable.
//
// A feat is a counter over ONE event source plus a completion set (the
// guidance plan §6-bis): no quest graphs, no timers, no dialogue. Completions
// announce themselves (the bridge queues a chat line + a guide-form refresh
// through the same pending-queue pattern as milestone messages); the guidance
// module stays the single consumer of the state.
//
// Feed sources (the extension point): bridge-pushed events (node dig, node
// placement, craft, inventory snapshot, hand swap) through `quest_event`, plus
// the sim pull counters the engine already tracks (produced items, built
// machines, discovered ores, completed milestones). Adding gameplay later =
// new `QuestKind` variant + table rows in `content/quests.rs`, never a
// separate system.

use std::collections::{HashMap, HashSet};

use crate::content::quests::{load_quests, QuestDef, QuestKind};

/// A bridge-pushed gameplay event (the three core sources + inventory/hand).
#[derive(Clone, Debug)]
pub enum QuestEvent {
    /// A node was dug (F07 dig result, by node name).
    NodeDug { node: String },
    /// A node was placed (F01/F03 placement confirmation, by node name).
    NodePlaced { node: String },
    /// An item was crafted through the engine craft grid.
    ItemCrafted { item: u16, count: u32 },
    /// An inventory snapshot: the player holds `count` of `item`.
    Inventory { item: u16, count: u32 },
    /// The wielded stack changed (hand swap).
    HandSwap { item: u16 },
}

/// Read-only sim counters the sync pulls from (already tracked by the sim).
pub struct QuestPullSources<'a> {
    pub produced: &'a HashMap<u16, u64>,
    pub built_machines: &'a HashSet<String>,
    pub completed_milestones: &'a HashSet<u8>,
}

/// Per-player quest state: pushed counters, the completion set, the held item.
#[derive(Clone, Debug, Default)]
pub struct QuestState {
    /// Counters fed by bridge-pushed events (quest id → progress).
    pub pushed: HashMap<u16, u32>,
    /// Completed feat ids (the completion set — idempotence guard).
    pub completed: HashSet<u16>,
    /// The currently held item id (0 = none), fed by hand-swap events.
    pub held: u16,
}

/// The quest book: the fail-closed table + per-player state.
pub struct QuestBook {
    defs: Vec<QuestDef>,
    players: HashMap<String, QuestState>,
}

impl QuestBook {
    /// Fail-closed construction: a content-load error panics with the explicit
    /// reason (the server refuses to start on broken quest content).
    pub fn new() -> Self {
        let defs = load_quests()
            .unwrap_or_else(|e| panic!("factuanti quest content failed closed: {}", e.message));
        Self {
            defs,
            players: HashMap::new(),
        }
    }

    pub fn defs(&self) -> &[QuestDef] {
        &self.defs
    }

    /// Register a player (idempotent).
    pub fn join(&mut self, player: &str) {
        self.players.entry(player.to_string()).or_default();
    }

    pub fn state(&self, player: &str) -> Option<&QuestState> {
        self.players.get(player)
    }

    /// Push a bridge-pushed event into the player's counters.
    pub fn push_event(&mut self, player: &str, event: &QuestEvent) {
        let state = self.players.entry(player.to_string()).or_default();
        match event {
            QuestEvent::NodeDug { node } | QuestEvent::NodePlaced { node } => {
                let place = matches!(event, QuestEvent::NodePlaced { .. });
                for def in &self.defs {
                    let matches = match (&def.kind, place) {
                        (QuestKind::NodeDug(n), false) | (QuestKind::NodePlaced(n), true) => {
                            *n == node.as_str()
                        }
                        _ => false,
                    };
                    if matches {
                        *state.pushed.entry(def.id).or_default() += 1;
                    }
                }
            }
            QuestEvent::ItemCrafted { item, count } => {
                for def in &self.defs {
                    if let QuestKind::ItemCrafted(id) = def.kind {
                        if id == *item {
                            *state.pushed.entry(def.id).or_default() += *count;
                        }
                    }
                }
            }
            QuestEvent::Inventory { item, count } => {
                // Snapshot semantics: the counter is the held count, not a
                // cumulative sum (an ItemCount feat reads the snapshot).
                for def in &self.defs {
                    if let QuestKind::ItemCount(id) = def.kind {
                        if id == *item {
                            state.pushed.insert(def.id, *count);
                        }
                    }
                }
            }
            QuestEvent::HandSwap { item } => {
                state.held = *item;
            }
        }
    }

    /// Evaluate every def against pushed counters + the sim pull sources;
    /// returns the ids newly completed this call (idempotent: a completed id
    /// never re-completes).
    pub fn sync(&mut self, player: &str, sources: &QuestPullSources) -> Vec<u16> {
        let state = self.players.entry(player.to_string()).or_default();
        let mut newly = Vec::new();
        for def in &self.defs {
            if state.completed.contains(&def.id) {
                continue;
            }
            let progress = match def.kind {
                // NodeDug / NodePlaced / ItemCrafted / ItemCount ride the
                // bridge-pushed counters (the F07 dig, F01/F03 placement and
                // craft chokepoints); the sim pull counters feed only the
                // production / built-machine / milestone kinds.
                QuestKind::NodeDug(_)
                | QuestKind::NodePlaced(_)
                | QuestKind::ItemCrafted(_)
                | QuestKind::ItemCount(_) => state.pushed.get(&def.id).copied().unwrap_or(0),
                QuestKind::ItemProduced(item) => {
                    sources.produced.get(&item).copied().unwrap_or(0) as u32
                }
                QuestKind::Milestone(id) => {
                    if sources.completed_milestones.contains(&id) {
                        1
                    } else {
                        0
                    }
                }
            };
            // NodePlaced also reads the built-machine pull counter (machines
            // are tracked there); the bridge push covers non-machine nodes.
            let progress = if let QuestKind::NodePlaced(name) = def.kind {
                progress.max(if sources.built_machines.contains(name) {
                    1
                } else {
                    0
                })
            } else {
                progress
            };
            if progress >= def.target {
                state.completed.insert(def.id);
                newly.push(def.id);
            }
        }
        newly
    }

    /// Every player's state (persistence capture).
    pub fn players(&self) -> impl Iterator<Item = (&str, &QuestState)> {
        self.players
            .iter()
            .map(|(name, state)| (name.as_str(), state))
    }

    /// Insert a restored player state (persistence restore).
    pub fn insert_state(&mut self, player: &str, state: QuestState) {
        self.players.insert(player.to_string(), state);
    }

    /// The completed ids of a player (guide-form recap list).
    pub fn completed(&self, player: &str) -> Vec<u16> {
        match self.players.get(player) {
            Some(state) => {
                let mut ids: Vec<u16> = state.completed.iter().copied().collect();
                ids.sort_unstable();
                ids
            }
            None => Vec::new(),
        }
    }
}

impl Default for QuestBook {
    fn default() -> Self {
        Self::new()
    }
}
