// Game item registry — phase 6: full registry in items.rs
// (sparse ids aligned with the coal -> rocket progression).

pub mod items;
pub mod progression;
pub mod recipes;

pub use items::ItemRegistry;

use std::sync::OnceLock;

static REGISTRY: OnceLock<ItemRegistry> = OnceLock::new();

/// Process-wide singleton registry — item ids are stable.
pub fn item_registry() -> &'static ItemRegistry {
    REGISTRY.get_or_init(ItemRegistry::load)
}
