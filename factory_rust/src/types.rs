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

/// One input item of a multi-input shapeless craft (F06/6.5): a name plus the
/// number of per-slot entries it contributes.
///
/// # Safety
/// `name` must be a valid null-terminated string for the duration of the
/// registration callback; the C++ copies it before returning.
#[repr(C)]
pub struct CraftInputPod {
    /// Input item/node name (null-terminated).
    pub name: *const c_char,
    /// Number of per-slot entries for this input. The sum of the counts across
    /// all inputs of a craft must be ≤ 9 (the 3×3 player grid).
    pub count: u16,
}

/// Transitional startup registration boundary for player crafts (F06/6.5).
/// A shapeless craft with one or more input types; the C++ adapter expands
/// each `inputs[i]` into `inputs[i].count` per-slot recipe entries (Luanti
/// shapeless crafting matches per slot, total ≤ 9 = the 3×3 grid). The arrays
/// and strings are owned by the Rust caller and stay valid for the synchronous
/// registration callback.
///
/// # Safety
/// `output` must be a valid null-terminated string and `inputs` must point to
/// an array of `input_count` `CraftInputPod` elements (each with a valid
/// null-terminated `name`), all for the duration of the registration callback;
/// the C++ copies them before returning.
#[repr(C)]
pub struct CraftDefPod {
    /// Output item/node name (null-terminated).
    pub output: *const c_char,
    /// Array of `input_count` input descriptors.
    pub inputs: *const CraftInputPod,
    /// Output count.
    pub output_count: u16,
    /// Number of distinct input types.
    pub input_count: u16,
}

/// Ore deposit definition emitted to the C++ OreManager registration adapter
/// (F07 step 3). Rust owns the deposit content; C++ only registers it with the
/// stock `OreManager` and stores the native metadata counter.
///
/// # Safety
/// `node_name` must be a valid null-terminated string for the duration of the
/// registration callback; the C++ copies it before returning.
#[repr(C)]
pub struct OreDepositPod {
    /// Exact node name (e.g. "factuanti:ore_coal").
    pub node_name: *const c_char,
    /// Minimum generation Y (inclusive).
    pub y_min: i16,
    /// Maximum generation Y (inclusive).
    pub y_max: i16,
    /// OreScatter cluster scarcity.
    pub clust_scarcity: u32,
    /// OreScatter nodes per cluster.
    pub clust_num_ores: i16,
    /// OreScatter cluster edge length.
    pub clust_size: i16,
    /// Deposit units when freshly generated.
    pub initial_amount: u32,
    /// Draw weights of the four purity grades (impure/normal/rich/pure).
    pub purity_weights: [u8; 4],
}

/// Result of planning a conservative manual dig (F07/6b.2), returned as a POD.
/// `decision` maps to the C++ `FactuantiOreDigDecision` enum:
/// 0 = NotAnOre, 1 = Extract, 2 = RefuseInventoryFull, 3 = RefusedEmpty. The
/// raw drop item name is fetched separately via `factory_ore_raw_item_name`
/// (string lifetime), so this POD stays pure scalar data.
#[repr(C)]
pub struct OreDigPlanPod {
    /// Decision code (see above).
    pub decision: u8,
    /// Counter after the dig (Extract only).
    pub new_remaining: i32,
    /// `new_remaining == 0` -> the node becomes stone.
    pub exhausts: bool,
}

/// Logical registration info for a node (F01 step 6 / F05), returned as a POD
/// by `factory_node_registration_info`. Mirrors `content::node_defs::NodeRegInfo`.
/// Role fields use 255 as the "none" sentinel (matching
/// `factory_node_machine_type`); the C++ map-event adapter forwards these
/// instead of deriving power/fluid/logistics types from name substrings or
/// hardcoding the belt-speed / power production / capacity content values.
#[repr(C)]
pub struct NodeRegInfoPod {
    /// MachineType value, or 255 when the node is not a machine.
    pub machine_type: u8,
    /// True when the node is a belt (param2 carries the travel direction).
    pub is_belt: bool,
    /// Belt transport speed (content value; 0 for a non-belt).
    pub belt_speed: u8,
    /// PowerNodeType value, or 255 when the node is not a power node.
    pub power_type: u8,
    /// Base power production (EU/tick) for a generator power node.
    pub power_production: u32,
    /// Storage capacity (EU) for a battery power node.
    pub power_capacity: u32,
    /// FluidNodeType value, or 255 when the node is not a fluid node.
    pub fluid_type: u8,
    /// LogisticsType value, or 255 when the node is not a logistics node.
    pub logistics_type: u8,
}
