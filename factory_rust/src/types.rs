// POD structures shared C++/Rust for node and item definitions. These
// structs MUST stay #[repr(C)] and contain only POD types.
//
// NOTE: the POD enum values are the C++/Rust bridge's internal ABI; they do
// NOT match the order of the real C++ enums (NodeDrawType, ItemType) — the
// conversion is done on the C++ side (node_registration.cpp).

use std::os::raw::c_char;

/// Node drawtype (POD ABI — see node_registration.h on the C++ side).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NodeDrawType {
    Airlike = 0,
    Liquid = 1,
    FloweringLiquid = 2,
    Glasslike = 3,
    GlasslikeFramed = 4,
    Allfaces = 5,
    AllfacesOptional = 6,
    Torchlike = 7,
    Signlike = 8,
    Plantlike = 9,
    Fencelike = 10,
    Raillike = 11,
    Nodebox = 12,
    Normal = 13,
    Firelike = 14,
    Mesh = 15,
    PlantlikeRooted = 16,
}

/// A tile texture. Simplified mirror of TileDef.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TileDefPod {
    /// Texture name (e.g. "factuanti_miner_top.png"). Null = no texture.
    pub texture: *const c_char,
    /// Animation: number of frames vertically. 1 = no animation.
    pub animation_frames: u16,
    /// Duration of one frame in seconds.
    pub animation_length: f32,
}

/// POD definition of a node, passed from Rust to C++.
///
/// # Safety
/// All `*const c_char` pointers must point to valid null-terminated strings
/// for the whole duration of the FFI call. The C++ MUST copy the strings
/// before returning.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NodeDefPod {
    /// Unique node name (e.g. "factuanti:miner_mk1"). Required.
    pub name: *const c_char,

    /// Description shown in tooltips.
    pub description: *const c_char,

    /// Node drawtype.
    pub drawtype: NodeDrawType,

    /// Textures for the 6 faces: +Y, -Y, +X, -X, +Z, -Z. Same order as
    /// TileDef tiledef[6] in ContentFeatures.
    pub tiles: [TileDefPod; 6],

    /// Is the node a "ground content" (for mapgen)?
    pub is_ground_content: bool,

    /// Is the node walkable?
    pub walkable: bool,

    /// Does the node propagate light?
    pub light_propagates: bool,

    /// Amount of light emitted (0-15).
    pub light_source: u8,

    /// "cracky" group: mining hardness. 0 = unbreakable.
    pub group_cracky: i16,

    /// "crumbly" group.
    pub group_crumbly: i16,

    /// "factory_machine" group: 1 if it is a factory machine.
    pub group_factory_machine: i16,

    /// "factory_belt" group: 1 if it is a belt.
    pub group_factory_belt: i16,

    /// "factory_power" group: 1 if it is a power node.
    pub group_factory_power: i16,

    /// "factory_fluid" group: 1 if it is a fluid node (phase 4b).
    pub group_factory_fluid: i16,

    /// "factory_logistics" group: 1 if it is a logistics node (sorter,
    /// merger, splitter — phase 5b).
    pub group_factory_logistics: i16,

    /// Does the node have an inventory? (chest, machine...)
    pub has_inventory: bool,

    /// Size of the "input" inventory (0 if no inventory).
    pub inventory_input_size: u32,

    /// Size of the "output" inventory.
    pub inventory_output_size: u32,

    /// Does the node have a use formspec (right click)?
    pub has_formspec: bool,

    /// Item rendered when the node is mined (phase 6 — engine-side mining):
    /// -1 = the node itself (node item), 0 = nothing, >0 = item_id from the
    /// simulation registry.
    pub drop_item_id: i16,
}

/// Item (non-node): ingots, plates, gears, etc.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ItemDefPod {
    /// Unique name (e.g. "factuanti:iron_plate"). Required.
    pub name: *const c_char,

    pub description: *const c_char,

    /// Inventory texture.
    pub inventory_image: *const c_char,

    /// Max stack size.
    pub stack_max: u32,

    /// Type: 0 = normal item (craft), 1 = tool, 2 = module.
    pub item_type: u8,
}

/// Transitional startup registration boundary for player crafts (F06).
/// A shapeless craft with a single input type; the C++ adapter expands it
/// into `input_count` per-slot recipe entries (Luanti shapeless crafting
/// matches per slot, max 9 = the 3×3 grid). Generalize when shaped or
/// multi-input crafts are added.
#[repr(C)]
pub struct CraftDefPod {
    /// Output item/node name (null-terminated).
    pub output: *const c_char,
    /// Input item/node name (null-terminated).
    pub input: *const c_char,
    /// Output count.
    pub output_count: u16,
    /// Number of input slots (each holds one `input` item); ≤ 9.
    pub input_count: u16,
}
