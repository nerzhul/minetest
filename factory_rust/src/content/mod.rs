// Game item registry — phase 6: full registry in items.rs
// (sparse ids aligned with the coal -> rocket progression).
// Node classification registry (F01 step 1) in node_defs.rs.

pub mod crafts;
pub mod items;
pub mod node_defs;
pub mod ores;
pub mod progression;
pub mod quests;
pub mod recipes;

pub use items::ItemRegistry;
pub use node_defs::node_registry;

use std::sync::OnceLock;

static REGISTRY: OnceLock<ItemRegistry> = OnceLock::new();

/// Process-wide singleton registry — item ids are stable.
pub fn item_registry() -> &'static ItemRegistry {
    REGISTRY.get_or_init(ItemRegistry::load)
}
