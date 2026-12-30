// POD structures shared C++/Rust for node and item definitions. These
// structs MUST stay #[repr(C)] and contain only POD types.
//
// NOTE: the POD enum values are the C++/Rust bridge's internal ABI; they do
// NOT match the order of the real C++ enums (NodeDrawType, ItemType) — the
// conversion is done on the C++ side (node_registration.cpp).

use std::os::raw::c_char;
use std::os::raw::c_void;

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

/// Liquid type (POD ABI — see node_registration.h on the C++ side). The
/// values mirror the engine `LiquidType` enum order (LIQUID_NONE=0,
/// LIQUID_FLOWING=1, LIQUID_SOURCE=2); the conversion is still explicit on
/// the C++ side, like the drawtype ABI.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LiquidTypePod {
    None = 0,
    Flowing = 1,
    Source = 2,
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

/// Sound playback spec (sounds wave). Mirrors the engine `SoundSpec`
/// (src/sound_spec.h): name = the media file basename without extension
/// (null/"" = unset — the engine default applies), gain/pitch scale playback.
/// The C++ bridge copies the name during the registration callback and
/// serializes name/gain/pitch/fade to the client with the node/item defs.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SoundSpecPod {
    pub name: *const c_char,
    pub gain: f32,
    pub pitch: f32,
}

impl Default for SoundSpecPod {
    fn default() -> Self {
        SoundSpecPod {
            name: std::ptr::null(),
            gain: 1.0,
            pitch: 1.0,
        }
    }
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

    /// Bare-hand dig gate (forest & tools wave): the engine `dig_immediate`
    /// group. 2 = hand-diggable (0.5 s, the ContentFeatures default — every
    /// node except the ore deposits); 0 = NOT hand-diggable: the engine
    /// `getDigParams` falls through to the wielded tool's group caps, so an
    /// ore deposit (dig_immediate = 0) requires a pickaxe.
    pub dig_immediate: i16,

    /// Chance drop #2 rolled on every dig (tree trunk/leaves → sapling):
    /// simulation item id. -1 or 0 = no chance drop.
    pub drop_chance_item_id: i16,

    /// Chance-drop percentage (0-100) for `drop_chance_item_id`.
    pub drop_chance_percent: u8,

    /// `ContentFeatures.diggable` — the native "not diggable at all" switch
    /// (the liquids carry false: like base Luanti, water is not diggable by
    /// hand nor tool; every other node stays true).
    pub diggable: bool,

    // === Water wave: the engine liquid simulation ===========================
    //
    // These fields key the stock liquid tick (servermap.cpp
    // transformLiquidsLocal + reflowscan.cpp, run every `liquid_update`
    // second): a LIQUID_SOURCE spreads into adjacent floodable nodes as its
    // LIQUID_FLOWING alternative, flowing nodes decay/renew by level (param2)
    // and the source<->flowing alternatives must be wired BOTH ways or the
    // spread/renewal rules misbehave.
    /// Special tiles for flowing liquids: [top, side] — the liquid mesh
    /// consumes CF_SPECIAL_COUNT slots 0-1 (the top face must be visible
    /// from below: the underwater view). Null/empty = unset. Only flowing
    /// liquids use these; sources render from `tiles`.
    pub tiles_special: [TileDefPod; 2],

    /// Name of the flowing alternative (null/"" = unset). Resolved to a
    /// content id by `NodeDefManager::resolveCrossrefs()` after registration
    /// (Server::init runs it right after the registration; the e2e fixture
    /// replicates it).
    pub liquid_alternative_flowing: *const c_char,

    /// Name of the source alternative (null/"" = unset), resolved the same
    /// way. A source's flowing alternative must name a LIQUID_FLOWING node
    /// whose own source alternative points back — the pair is symmetric.
    pub liquid_alternative_source: *const c_char,

    /// `ContentFeatures.liquid_type` (LiquidTypePod ABI): keys the liquid
    /// simulation. LIQUID_NONE (the default) keeps a node a static block —
    /// what every non-liquid Factuanti node carries.
    pub liquid_type: LiquidTypePod,

    /// `ContentFeatures.liquid_move_physics` — movement inside the node is
    /// liquid-like (the client swim physics, localplayer.cpp `in_liquid`).
    /// True for every liquid.
    pub liquid_move_physics: bool,

    /// `ContentFeatures.liquid_viscosity` (0 = the ContentFeatures default;
    /// Luanti water uses 1 — near-instant propagation).
    pub liquid_viscosity: u8,

    /// `ContentFeatures.liquid_renewable` — a new source is created between
    /// two existing ones (infinite water). NOTE: the renewal rule reads the
    /// FLOWING node's flag (servermap.cpp), so a non-renewable species
    /// (rivers: no source regeneration, no bank flooding) needs its own
    /// flowing node carrying false.
    pub liquid_renewable: bool,

    /// `ContentFeatures.liquid_range` — how far the liquid spreads before
    /// the level drops below the flow threshold (0 = the ContentFeatures
    /// default, LIQUID_LEVEL_MAX+1; Luanti river water uses 2 so rivers
    /// never overflow their banks).
    pub liquid_range: u8,

    /// Underwater post-effect tint (`ClientMap::renderPostFx`: a full-screen
    /// rectangle drawn while the camera is inside the node): packed ARGB8
    /// (a<<24 | r<<16 | g<<8 | b); 0 = disabled. Luanti water:
    /// {a=103, r=30, g=60, b=90} = 0x671E3C5A. This is the "blue underwater
    /// view" — the liquid-mesh alpha alone reads near-black over an unlit
    /// cave background.
    pub post_effect_color: u32,

    /// `ContentFeatures.sunlight_propagates` — sunlight descends THROUGH the
    /// node (mapgen propagateSunlight stops at the first node that does not
    /// propagate). True for the liquids: without it the sun never reaches
    /// the underwater view and the swim view reads black under the tint.
    pub sunlight_propagates: bool,

    // === Sounds wave: the material sound palette ============================
    //
    // Assigned per node by `assign_sounds` in nodes.rs (name → material
    // table); the C++ bridge maps them onto ContentFeatures.sound_* and the
    // node item's ItemDefinition.sound_place*. Null names = unset (the
    // engine defaults apply). See games/factuanti/SOUNDS.md.
    /// `ContentFeatures.sound_dig` — the repeated punch sound while mining.
    pub sound_dig: SoundSpecPod,

    /// `ContentFeatures.sound_dug` — played once when the node breaks.
    pub sound_dug: SoundSpecPod,

    /// `ContentFeatures.sound_footstep` — walking on the node.
    pub sound_footstep: SoundSpecPod,

    /// `ItemDefinition.sound_place` of the node's item — placement thud.
    pub sound_place: SoundSpecPod,

    /// `ItemDefinition.sound_place_failed` — refused-placement bonk.
    pub sound_place_failed: SoundSpecPod,
}

/// Default pod values: the hand-diggable default (`dig_immediate = 2`, the
/// ContentFeatures constructor default) and "no drop" sentinels. The node
/// initializers in nodes.rs use `..NodeDefPod::default()` so only the fields
/// they care about stay explicit.
impl Default for NodeDefPod {
    fn default() -> Self {
        NodeDefPod {
            name: std::ptr::null(),
            description: std::ptr::null(),
            drawtype: NodeDrawType::Normal,
            tiles: [TileDefPod::default(); 6],
            is_ground_content: false,
            walkable: false,
            light_propagates: false,
            light_source: 0,
            group_cracky: 0,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            dig_immediate: 2,
            drop_chance_item_id: -1,
            drop_chance_percent: 0,
            diggable: true,
            // Water wave: the liquid defaults mirror the ContentFeatures
            // constructor (LIQUID_NONE, no physics, viscosity 0, renewable,
            // range 0 = "engine default" mapped to LIQUID_LEVEL_MAX+1 on the
            // C++ side, no tint) so every non-liquid pod is unchanged.
            tiles_special: [TileDefPod::default(); 2],
            liquid_type: LiquidTypePod::None,
            liquid_move_physics: false,
            liquid_alternative_flowing: std::ptr::null(),
            liquid_alternative_source: std::ptr::null(),
            liquid_viscosity: 0,
            liquid_renewable: true,
            liquid_range: 0,
            post_effect_color: 0,
            sunlight_propagates: false,
            // Sounds wave: unset by default — assign_sounds() fills the
            // palette per material; the guard test rejects a diggable node
            // left without sounds.
            sound_dig: SoundSpecPod::default(),
            sound_dug: SoundSpecPod::default(),
            sound_footstep: SoundSpecPod::default(),
            sound_place: SoundSpecPod::default(),
            sound_place_failed: SoundSpecPod::default(),
        }
    }
}

impl Default for TileDefPod {
    fn default() -> Self {
        TileDefPod {
            texture: std::ptr::null(),
            animation_frames: 1,
            animation_length: 0.0,
        }
    }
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

    /// Tool group-cap level (pickaxe tier — forest & tools wave). The engine
    /// `getDigParams` computes leveldiff = maxlevel - node level (0 for
    /// Factuanti nodes): a cap with maxlevel >= 0 makes the node diggable,
    /// and leveldiff > 1 divides the dig time. 0 = not a tool.
    pub tool_maxlevel: u8,

    /// Durability: digs before the tool breaks (wear per dig follows the
    /// engine formula 65536 / (uses * 3^leveldiff)). 0 = infinite.
    pub tool_uses: u16,

    /// `full_punch_interval` (seconds).
    pub tool_punch_interval: f32,

    /// Dig time (seconds) per node group rating — index = rating (0..=4).
    /// Applied to BOTH the "cracky" and the "dig_immediate" group caps (the
    /// terrain nodes keep dig_immediate = 2, so the cap shortens hand digging
    /// too; the ore deposits carry dig_immediate = 0 and resolve through
    /// "cracky" only).
    pub tool_dig_times: [f32; 5],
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
    /// True when the node owns native inventory lists (F04 step 10). The
    /// C++ map-event adapter gates its ONE generic container-metadata
    /// storage call on this signal, independent of engine groups —
    /// `factuanti:chest` carries no factory group but must still get its
    /// real 8+8 lists.
    pub has_inventory: bool,
}

// === F08/F04 persistence and drained-batch PODs =============================
//
// The FFI surface for the F08 persistence lifecycle and the F04/F08 drained
// batch boundary (guide 11a §0.3). All variable-length data crosses as
// pointer+length pairs owned by the CALLER and valid only during the
// synchronous call; results that must outlive a call use fixed-size inline
// fields or subsequent guarded calls (no dangling pointers).

/// A raw map node in engine index order (§4.4): content id + param1/param2.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawNodePod {
    pub content_id: u32,
    pub param1: u8,
    pub param2: u8,
    pub _pad: u8,
}

/// One raw node-metadata key/value field (§4.4).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawMetaPod {
    pub key: *const u8,
    pub key_len: u32,
    pub value: *const u8,
    pub value_len: u32,
}

/// One raw inventory slot (§4.4): index + item id + count. Item metadata is
/// empty in the WP1 batch path (cycle operations never write item metadata).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawSlotPod {
    pub slot_index: u32,
    pub item_id: u32,
    pub count: u32,
    pub _pad: u32,
}

/// One raw inventory list (§4.4). `list_size` is the full list size (layout
/// change detection for player stores); `slots` carries the (touched for
/// players / all for map blocks) slots.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawListPod {
    pub name: *const u8,
    pub name_len: u32,
    pub list_size: u32,
    pub slot_count: u32,
    pub slots: *const FactoryRawSlotPod,
}

/// Raw engine fields of a map block store (§4.4): the block's nodes in
/// deterministic engine index order, gameplay metadata and inventory lists.
/// Per-node nodemeta fields use the adapter's key convention
/// `pos(12 bytes LE i32×3) || 0x00 || field/list name` so one block store
/// carries every node's metadata unambiguously. All pointers are C++-owned
/// and valid only during the synchronous call.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawMapBlockPod {
    pub nodes: *const FactoryRawNodePod,
    pub node_count: u32,
    pub metadata: *const FactoryRawMetaPod,
    pub metadata_count: u32,
    pub lists: *const FactoryRawListPod,
    pub list_count: u32,
}

/// Raw engine fields of a touched player store (§4.4): only the touched
/// lists and slots (untouched slot contents never enter a hash).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRawPlayerPod {
    pub lists: *const FactoryRawListPod,
    pub list_count: u32,
}

/// The store provider callback (F08 recovery probe / readback capture): C++
/// fills `out_map` (store_class 0) or `out_player` (store_class 1) with the
/// raw engine fields of the store (class, key). Returns 1 when the store is
/// readable, 0 when unreadable/absent. `user_data` is the caller's context
/// pointer. Pointers in the out PODs are C++-owned and must remain valid
/// until the calling FFI function returns (member scratch, not stack).
pub type FactoryStoreProviderFn = unsafe extern "C" fn(
    store_class: u32,
    key: *const u8,
    key_len: u32,
    out_map: *mut FactoryRawMapBlockPod,
    out_player: *mut FactoryRawPlayerPod,
    user_data: *mut c_void,
) -> u8;

/// The store applier callback (prepared-batch roll-forward): Rust decodes the
/// store's canonical postimage and hands the raw engine fields to C++ during
/// the call; C++ applies the field-scoped postimage to the engine. Returns 1
/// applied, 0 failed. `user_data` is the caller's context pointer.
pub type FactoryStoreApplierFn = unsafe extern "C" fn(
    store_class: u32,
    key: *const u8,
    key_len: u32,
    map_block: *const FactoryRawMapBlockPod,
    player: *const FactoryRawPlayerPod,
    user_data: *mut c_void,
) -> u8;

/// One drained-batch hint (F04/F08 §0.3), collected OUTSIDE the locks.
/// `kind` 1 = RecipeCycleOperation (a machine cycle completed), 2 =
/// ManualDigOperation (F07: a player manual dig), 3 = MinerExtractOperation
/// (F07: a drill extraction), 4 = OP_KIND_TRANSFER (F04 step 11: a typed
/// transfer intent), 5 = OP_KIND_FORMSPEC_SUBMIT (F02 step 6: an accepted
/// formspec/config submit). Positions are the machine/deposit block
/// positions; for a transfer `x/y/z` is the SOURCE endpoint and
/// `to_x/to_y/to_z` the destination; for a submit `x/y/z` is the submitted
/// node. The `player_key`/`ore_name` fields carry the ManualDig operation's
/// digger identity and dug deposit node name (zero for every other kind).
///
/// F04 step 11 (OP_KIND_TRANSFER): the transfer fields carry the
/// `TransferIntent` contract (roadmap §6.4) — `item_id`/`count` the moved
/// stack, `from_list`/`to_list` the native list selector (0 = "input",
/// 1 = "output"), `from_slot`/`to_slot` (-1 = first fitting slot, >= 0 =
/// exact, out-of-range invalid) and `intent_id` (`u64::MAX` = the batch
/// allocates the monotonic id from the session allocation high-water; an
/// explicit id is validated: at/above the allocation high-water → invalid
/// (4), below the completed high-water or repeated in the batch → duplicate
/// (6)). The Rust-only endpoints (belt items, logistics buffers) ignore the
/// list/slot fields.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryBatchOpPod {
    pub kind: u32,
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub _pad: u16,
    /// F07 manual dig: the canonical player store key length (the player
    /// name, UTF-8); 0 for every other kind. A key of 0 (or longer than the
    /// buffer) fails the dig closed.
    pub player_key_len: u32,
    /// F07 manual dig: the canonical player store key (the player name).
    pub player_key: [u8; 64],
    /// F07 manual dig: the dug ore deposit node name length; 0 for every
    /// other kind.
    pub ore_name_len: u32,
    /// F07 manual dig: the dug ore deposit node name (e.g.
    /// "factuanti:ore_iron"). Rust validates it through the single
    /// `OreIdentity` authority (fail closed on an unknown/truncated name).
    pub ore_name: [u8; 32],
    // F04 step 11 transfer fields (OP_KIND_TRANSFER only; zero for the
    // other kinds). Field order is part of the ABI — the C++ mirror
    // (factory_persistence.h) must match, and the layout static_asserts in
    // test_factuanti.cpp lock both sides.
    pub from_slot: i16,
    pub to_slot: i16,
    pub item_id: u16,
    pub count: u16,
    pub from_list: u8,
    pub to_list: u8,
    pub _pad2: u16,
    pub to_x: i16,
    pub to_y: i16,
    pub to_z: i16,
    pub _pad3: u16,
    /// Transfer intent id: `TRANSFER_INTENT_UNASSIGNED` (u64::MAX) asks the
    /// batch to allocate; an explicit id is validated against the
    /// allocation/completed high-waters.
    pub intent_id: u64,
    // F02 step 6 submit fields (OP_KIND_FORMSPEC_SUBMIT only; zero for the
    // other kinds). `fields` carries the serialized "key=value\n" formspec
    // fields of the accepted submit; `x/y/z` the node position. Rust strictly
    // parses the KNOWN fields and returns the complete poststate or a
    // refusal; a refused submit produces no journal record and no generation
    // bump. An oversized submit (fields_len beyond the buffer) fails closed.
    pub fields_len: u32,
    pub fields: [u8; 256],
}

impl Default for FactoryBatchOpPod {
    fn default() -> Self {
        Self {
            kind: 0,
            x: 0,
            y: 0,
            z: 0,
            _pad: 0,
            player_key_len: 0,
            player_key: [0u8; 64],
            ore_name_len: 0,
            ore_name: [0u8; 32],
            from_slot: 0,
            to_slot: 0,
            item_id: 0,
            count: 0,
            from_list: 0,
            to_list: 0,
            _pad2: 0,
            to_x: 0,
            to_y: 0,
            to_z: 0,
            _pad3: 0,
            // The safe default: a zeroed op that reaches the transfer path
            // asks for allocation instead of claiming intent id 0.
            intent_id: crate::sim::delta::TRANSFER_INTENT_UNASSIGNED,
            fields_len: 0,
            fields: [0u8; 256],
        }
    }
}

/// F04 step 11: one ACTUAL transfer result of the committed batch, reported
/// by `factory_transfer_result_locked` inside the commit's locked scope
/// (roadmap §6.4). `status` carries the per-intent outcome (0 applied,
/// 1 source changed, 2 dest limited/full, 3 metadata skip, 4 invalid,
/// 5 stale generation, 6 duplicate/replay) and `moved` the actual count the
/// native lists absorbed — the remainder stayed at the source. This is a
/// pure reporter: never a second generation owner, never a journal record.
/// C++ mirror: `FactoryTransferResultPod` (factory_persistence.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryTransferResultPod {
    pub intent_id: u64,
    pub status: u32,
    pub moved: u32,
}

/// One native PLAYER inventory write of the approved poststate (F07 manual
/// dig): the full slot value for (list, slot) of the player identified by
/// `player_key`. `list_name` is NUL-terminated ("main"); the C++ sets the
/// player stack to exactly this value (the native-wins apply pattern shared
/// with `FactoryInvWritePod`). `player_key` is the canonical player store key
/// (the player name, UTF-8).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryPlayerWritePod {
    /// The canonical player store key length (the player name).
    pub player_key_len: u32,
    /// The canonical player store key (the player name, UTF-8).
    pub player_key: [u8; 64],
    /// NUL-terminated destination list name ("main").
    pub list_name: [u8; 16],
    pub slot_index: u32,
    pub item_id: u32,
    pub count: u32,
    pub _pad: u32,
}

/// One native inventory write of the approved poststate: the full slot value
/// for (list, slot) of the machine at (x, y, z). `list_name` is NUL-terminated
/// ("input"/"output"); the C++ sets the nodemeta stack to exactly this value.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryInvWritePod {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub _pad: i16,
    pub list_name: [u8; 16],
    pub slot_index: u32,
    pub item_id: u32,
    pub count: u32,
}

/// One native node-metadata field write of the approved poststate (F07): set
/// the nodemeta field `key` at (x, y, z) to the NUL-terminated `value`. Used
/// for the deposit `ore_remaining` counter and — since first-use
/// initialization — the `ore_type` identity string (e.g. "factuanti:ore_iron",
/// 18 chars), so `value` is sized for the longest deposit field (reusable for
/// F21 oil fields). `key`/`value` are NUL-terminated; `value_len` is the value
/// byte length (excluding the NUL) so the applier never reads past the intended
/// bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryMetaWritePod {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub _pad: i16,
    pub key: [u8; 16],
    pub value: [u8; 32],
    pub value_len: u32,
    pub _pad2: u32,
}

/// One touched native store of a prepared batch (readback verification):
/// the store identity plus the domain-separated postimage hash (§4.4) to
/// verify after apply + grouped durable save. Map block keys are 12 bytes
/// (3 × i32 LE block coordinates); player keys are the canonical player id
/// (the player name, up to 64 bytes — the buffer must hold a full player name
/// so the readback verification can re-capture the player store).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryStoreRefPod {
    pub store_class: u32,
    pub key: [u8; 64],
    pub key_len: u32,
    pub postimage_hash: [u8; 32],
}

/// The prepare result (F08 §4.6): status + batch identity + the approved
/// native apply plan. `stores`/`writes` point to C++-owned buffers of
/// `stores_cap`/`writes_cap` entries; Rust fills at most the capacity and
/// reports the true counts. A count above capacity is a typed refusal
/// (status 3), never a truncation.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryBatchPrepareOutPod {
    /// 0 ok, 1 refused (no operation applied), 2 read-only, 3 cap exceeded,
    /// 4 invalid operation, 5 persistence not initialized.
    pub status: u32,
    pub batch_id: u64,
    /// The prepared record's trailer hash (referenced by the commit).
    pub prepared_hash: [u8; 32],
    pub store_count: u32,
    pub write_count: u32,
    pub stores: *mut FactoryStoreRefPod,
    pub stores_cap: u32,
    pub writes: *mut FactoryInvWritePod,
    pub writes_cap: u32,
    /// F07: native node-metadata writes of the approved poststate (the deposit
    /// `ore_remaining` counter). Caller-owned `meta_writes` buffer of
    /// `meta_writes_cap` entries; Rust fills at most the capacity.
    pub meta_writes: *mut FactoryMetaWritePod,
    pub meta_write_count: u32,
    pub meta_writes_cap: u32,
    /// F07 manual dig: native PLAYER inventory writes of the approved
    /// poststate (the 1-unit yield placed in the digger's "main" list).
    /// Caller-owned `player_writes` buffer of `player_writes_cap` entries;
    /// Rust fills at most the capacity.
    pub player_writes: *mut FactoryPlayerWritePod,
    pub player_write_count: u32,
    pub player_writes_cap: u32,
    /// F07 manual dig: the decision of the batch's `OP_KIND_MANUAL_DIG` op.
    /// 0 = no manual dig / not applicable (or a corrupt deposit), 1 = Extract,
    /// 2 = RefusedInventoryFull, 3 = RefusedEmpty. The C++ dig handler uses
    /// this for the refusal chat + prediction fixup.
    pub manual_dig_decision: u32,
    /// 1 when the manual dig exhausted the deposit (initialized zero counter).
    pub manual_dig_exhausted: u32,
}

/// The recovery result (F08 §6.1): scalars only — the Loaded path is applied
/// to the simulation inside the call, and the Prepared path is driven by
/// subsequent guarded calls (no cross-call pointers).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryRecoverOutPod {
    /// 0 fresh, 1 loaded, 2 prepared, 3 quarantined.
    pub plan: u32,
    /// QuarantineReason discriminant (plan == 3).
    pub quarantine_reason: u32,
    /// 0 roll-forward, 1 commit-only (plan == 2).
    pub prepared_resolution: u32,
    /// Roll-forward store count (plan == 2).
    pub prepared_store_count: u32,
    /// Every touched store to verify before the sole commit append
    /// (plan == 2; `factory_prepared_verify_store` indexes them).
    pub verification_store_count: u32,
    /// The journal valid prefix (plan == 2).
    pub journal_valid_bytes: u64,
    pub next_intent_id: u64,
    pub committed_through_batch: u64,
    /// Restore report counters (plan == 1; diagnostics for the adapter log).
    pub machines_applied: u32,
    pub machines_created: u32,
    pub belts_applied: u32,
    pub belts_created: u32,
    pub logistics_applied: u32,
    pub power_applied: u32,
    pub fluid_applied: u32,
    pub progression_applied: u8,
    pub _pad: [u8; 7],
}

/// The persistence status (diagnostics/logging; F17 stats subset).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryPersistenceStatusPod {
    pub read_only: u8,
    pub quarantine_reason: u32,
    pub retention_bytes: u64,
    pub next_intent_id: u64,
    pub committed_through_batch: u64,
    pub initialized: u8,
    pub _pad: [u8; 3],
}

#[cfg(test)]
mod persistence_pod_layout_tests {
    //! ABI guards: the C++ mirrors in `src/factuanti/factory_persistence.h`
    //! must match these layouts byte-for-byte (the C++ static_asserts pin the
    //! same values; a change breaks one side immediately — by design).
    use super::*;

    #[test]
    fn raw_store_pod_layout() {
        assert_eq!(std::mem::size_of::<FactoryRawNodePod>(), 8);
        assert_eq!(std::mem::align_of::<FactoryRawNodePod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryRawMetaPod>(), 32);
        assert_eq!(std::mem::align_of::<FactoryRawMetaPod>(), 8);
        assert_eq!(std::mem::size_of::<FactoryRawSlotPod>(), 16);
        assert_eq!(std::mem::align_of::<FactoryRawSlotPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryRawListPod>(), 32);
        assert_eq!(std::mem::align_of::<FactoryRawListPod>(), 8);
        assert_eq!(std::mem::size_of::<FactoryRawMapBlockPod>(), 48);
        assert_eq!(std::mem::align_of::<FactoryRawMapBlockPod>(), 8);
        assert_eq!(std::mem::size_of::<FactoryRawPlayerPod>(), 16);
        assert_eq!(std::mem::align_of::<FactoryRawPlayerPod>(), 8);
    }

    #[test]
    fn batch_pod_layout() {
        // F02 step 6: the formspec-submit fields buffer (256 bytes + length)
        // grew the op POD from 144 to 408 bytes.
        assert_eq!(std::mem::size_of::<FactoryBatchOpPod>(), 408);
        assert_eq!(std::mem::align_of::<FactoryBatchOpPod>(), 8);
        assert_eq!(std::mem::size_of::<FactoryInvWritePod>(), 36);
        assert_eq!(std::mem::align_of::<FactoryInvWritePod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryMetaWritePod>(), 64);
        assert_eq!(std::mem::align_of::<FactoryMetaWritePod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryPlayerWritePod>(), 100);
        assert_eq!(std::mem::align_of::<FactoryPlayerWritePod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryStoreRefPod>(), 104);
        assert_eq!(std::mem::align_of::<FactoryStoreRefPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryBatchPrepareOutPod>(), 128);
        assert_eq!(std::mem::align_of::<FactoryBatchPrepareOutPod>(), 8);
        // F04 step 11: the transfer result reporter POD.
        assert_eq!(std::mem::size_of::<FactoryTransferResultPod>(), 16);
        assert_eq!(std::mem::align_of::<FactoryTransferResultPod>(), 8);
    }

    #[test]
    fn recovery_pod_layout() {
        assert_eq!(std::mem::size_of::<FactoryRecoverOutPod>(), 88);
        assert_eq!(std::mem::align_of::<FactoryRecoverOutPod>(), 8);
        assert_eq!(std::mem::size_of::<FactoryPersistenceStatusPod>(), 40);
        assert_eq!(std::mem::align_of::<FactoryPersistenceStatusPod>(), 8);
    }

    #[test]
    fn container_pod_layout() {
        // Inventory-rust-authority Increment 1c: the container FFI family.
        assert_eq!(std::mem::size_of::<FactoryContainerSlotPod>(), 12);
        assert_eq!(std::mem::align_of::<FactoryContainerSlotPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryContainerInfoPod>(), 12);
        assert_eq!(std::mem::align_of::<FactoryContainerInfoPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryContainerListSpecPod>(), 8);
        assert_eq!(std::mem::align_of::<FactoryContainerListSpecPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryContainerActionPod>(), 32);
        assert_eq!(std::mem::align_of::<FactoryContainerActionPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryContainerActionResultPod>(), 20);
        assert_eq!(std::mem::align_of::<FactoryContainerActionResultPod>(), 4);
        // The C++-facing constants pin the sim-side contract (no drift).
        assert_eq!(
            FACTUANTI_CONTAINER_ACTION_TAKE,
            crate::sim::ContainerAction::TAKE
        );
        assert_eq!(
            FACTUANTI_CONTAINER_ACTION_PUT,
            crate::sim::ContainerAction::PUT
        );
        assert_eq!(
            FACTUANTI_CONTAINER_ACTION_MOVE,
            crate::sim::ContainerAction::MOVE
        );
        assert_eq!(
            FACTUANTI_CONTAINER_STATUS_APPLIED,
            crate::sim::ContainerActionResult::APPLIED
        );
        assert_eq!(
            FACTUANTI_CONTAINER_STATUS_REFUSED,
            crate::sim::ContainerActionResult::REFUSED
        );
        assert_eq!(
            FACTUANTI_CONTAINER_STATUS_INVALID,
            crate::sim::ContainerActionResult::INVALID
        );
    }

    #[test]
    fn player_pod_layout() {
        // Inventory-rust-authority Increment 2a: the player inventory FFI
        // family.
        assert_eq!(std::mem::size_of::<FactoryPlayerActionPod>(), 56);
        assert_eq!(std::mem::align_of::<FactoryPlayerActionPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryPlayerActionResultPod>(), 24);
        assert_eq!(std::mem::align_of::<FactoryPlayerActionResultPod>(), 4);
        assert_eq!(std::mem::size_of::<FactoryPlayerListSpecPod>(), 20);
        assert_eq!(std::mem::align_of::<FactoryPlayerListSpecPod>(), 4);
        // The C++-facing constants pin the sim-side contract (no drift).
        assert_eq!(
            FACTUANTI_PLAYER_ACTION_TAKE,
            crate::sim::PlayerInventoryAction::TAKE
        );
        assert_eq!(
            FACTUANTI_PLAYER_ACTION_PUT,
            crate::sim::PlayerInventoryAction::PUT
        );
        assert_eq!(
            FACTUANTI_PLAYER_ACTION_MOVE,
            crate::sim::PlayerInventoryAction::MOVE
        );
        assert_eq!(
            FACTUANTI_PLAYER_STATUS_APPLIED,
            crate::sim::PlayerActionResult::APPLIED
        );
        assert_eq!(
            FACTUANTI_PLAYER_STATUS_REFUSED,
            crate::sim::PlayerActionResult::REFUSED
        );
        assert_eq!(
            FACTUANTI_PLAYER_STATUS_INVALID,
            crate::sim::PlayerActionResult::INVALID
        );
        // Increment 2b-iii: the player craft FFI pod + status contract.
        assert_eq!(std::mem::size_of::<FactoryPlayerCraftResultPod>(), 24);
        assert_eq!(std::mem::align_of::<FactoryPlayerCraftResultPod>(), 4);
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_MATCHED,
            crate::sim::craft_status::MATCHED
        );
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_NO_MATCH,
            crate::sim::craft_status::NO_MATCH
        );
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_APPLIED,
            crate::sim::craft_status::APPLIED
        );
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_REFUSED_NO_MATCH,
            crate::sim::craft_status::REFUSED_NO_MATCH
        );
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_REFUSED_RESULT_FULL,
            crate::sim::craft_status::REFUSED_RESULT_FULL
        );
        assert_eq!(
            FACTUANTI_CRAFT_STATUS_REFUSED_NO_INVENTORY,
            crate::sim::craft_status::REFUSED_NO_INVENTORY
        );
    }
}

/// The typed inventory-edit veto query (F02 step 5): one NODEMETA list of a
/// client inventory action. `role` 0 = the list is the action's SOURCE (take
/// from), 1 = DESTINATION (put into).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryInventoryVetoPod {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub _pad: i16,
    /// NUL-terminated list name ("input"/"output").
    pub list_name: [u8; 16],
    pub role: u32,
    pub item_id: u16,
    pub count: u16,
    pub _pad2: u32,
}

// === Container content FFI family (inventory-rust-authority Increment 1c) ===
//
// The Rust store is the SOLE authority for container content (roadmap
// amendment A1): machine input/output lists and the non-machine
// `has_inventory` nodes (`factuanti:chest`). The native `NodeMetadata`
// inventories are transport mirrors rebuilt from these PODs. Every field is
// ABI-mirrored C++-side in `factory_bridge.h` — keep both in lockstep (the
// C++ `static_assert`s and `container_pod_layout` pin the sizes).

/// Container action codes (`FactoryContainerActionPod::action`).
/// The consumer is the C++ side (`factory_bridge.h` mirrors them); the Rust
/// side pins the values against the sim constants in `container_pod_layout`.
#[allow(dead_code)] // C++-contract mirror, pinned by the cross-check test
pub const FACTUANTI_CONTAINER_ACTION_TAKE: u32 = 0;
/// Player-side source → container (the C++ supplies the source stack).
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CONTAINER_ACTION_PUT: u32 = 1;
/// Container list → container list.
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CONTAINER_ACTION_MOVE: u32 = 2;

/// Container apply result statuses (`FactoryContainerActionResultPod::status`).
/// `APPLIED` may carry a partial `moved` (the capacity rule); `REFUSED` means
/// the addressed container/list/slot does not exist; `INVALID` means the
/// action itself is malformed (unknown code, zero count, incompatible exact
/// slot, item id outside the registry domain).
#[allow(dead_code)] // C++-contract mirrors, pinned by the cross-check test
pub const FACTUANTI_CONTAINER_STATUS_APPLIED: u32 = 0;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CONTAINER_STATUS_REFUSED: u32 = 1;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CONTAINER_STATUS_INVALID: u32 = 2;

/// One authoritative container slot as read from the Rust store. The mirror
/// rebuild maps `item_id` to the native item name through `factory_item_name`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryContainerSlotPod {
    pub item_id: u32,
    pub count: u32,
    pub wear: u32,
}

/// Container list layout in STORE order: the list count and the sizes, index
/// 0 = "input", 1 = "output" (the native convention — the same selector the
/// batch transfer fields use). The domain is at most two lists (the node
/// registry's `inventory_input_size`/`inventory_output_size`); a machine reads
/// as its fixed sim-side `[ItemStack; 4]` lists (4/4) — the native registry
/// size may be smaller (the coal generator's 1-slot fuel list), and the
/// caller reads with the NATIVE list size.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryContainerInfoPod {
    pub list_count: u32,
    pub sizes: [u32; 2],
}

/// One list spec of the container-create entry: `list_index` (0 = "input",
/// 1 = "output") and its `size` in slots (1..=65535; 0 refuses — a container
/// without lists is not a container).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryContainerListSpecPod {
    pub list_index: u32,
    pub size: u32,
}

/// A player action against a Rust-authoritative container (Increment 1f).
/// The transfer-field contract follows `FactoryBatchOpPod`: `from_list` /
/// `to_list` select the container lists (0 = "input", 1 = "output");
/// `from_slot` / `to_slot` are -1 = first fitting/empty slot (merge rule),
/// >= 0 = exact slot (out-of-range refuses, never clamps).
///
/// - `TAKE`: container slot → player (the player store stays native until
///   Increment 2; the C++ applies `moved` on the native side). `from_slot`
///   must be exact (>= 0).
/// - `PUT`: player → container. `from_list` must be -1 (the player side);
///   `item_id`/`count`/`wear` carry the source stack (the C++ reads it from
///   the native player store); `to_slot` -1 = merge/first-empty, >= 0 exact.
/// - `MOVE`: container → container. Both sides addressed; the move is atomic
///   (only what fits at the destination leaves the source).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryContainerActionPod {
    pub action: u32,
    pub from_list: i32,
    pub from_slot: i32,
    pub to_list: i32,
    pub to_slot: i32,
    /// PUT: the source stack identity (from the native player store).
    pub item_id: u32,
    pub count: u32,
    pub wear: u32,
}

/// The result of a container action apply. `moved` is the ACTUAL moved count
/// (never the request); `leftover` is the PUT amount that did not fit (the
/// C++ returns it to the player's native store); `moved_item_id`/
/// `moved_wear` identify what left the container (TAKE/MOVE).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryContainerActionResultPod {
    pub status: u32,
    pub moved: u32,
    pub moved_item_id: u32,
    pub moved_wear: u32,
    pub leftover: u32,
}

// === Player inventory FFI family (inventory-rust-authority Increment 2a) =====
//
// The Rust store is the SOLE authority for player inventory content (roadmap
// amendment A2): the engine's `RemotePlayer::inventory` is the transport
// mirror. The C++ ABI mirrors land in `factory_bridge.h` with the 2b wiring;
// the `static_assert`s in test_factuanti.cpp and `player_pod_layout` pin both
// sides.

/// Player action codes (`FactoryPlayerActionPod::action`).
/// `TAKE`: extract from the player list (the caller re-inserts the stack
/// elsewhere — a container take under one transaction — or drops it).
#[allow(dead_code)] // C++-contract mirror, pinned by the cross-check test
pub const FACTUANTI_PLAYER_ACTION_TAKE: u32 = 0;
/// `PUT`: insert the external source stack into the player list.
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_PLAYER_ACTION_PUT: u32 = 1;
/// `MOVE`: move within the player's lists (atomic).
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_PLAYER_ACTION_MOVE: u32 = 2;

/// Player action result statuses (`FactoryPlayerActionResultPod::status`).
/// `APPLIED` may carry a partial `moved` (the capacity rule); `REFUSED` means
/// the addressed player/list/slot does not exist; `INVALID` means the action
/// itself is malformed (unknown code, zero/oversized count, registry-unknown
/// PUT item, incompatible addressing).
#[allow(dead_code)] // C++-contract mirrors, pinned by the cross-check test
pub const FACTUANTI_PLAYER_STATUS_APPLIED: u32 = 0;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_PLAYER_STATUS_REFUSED: u32 = 1;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_PLAYER_STATUS_INVALID: u32 = 2;

/// One player action against the authoritative player inventory (Increment
/// 2b). The lists are addressed BY NAME (NUL-terminated, the engine's
/// dynamic list names — `main`, `craft`, `craftpreview`, `craftresult`,
/// detached lists); a buffer that is not NUL-terminated within its 16 bytes
/// fails closed (INVALID). A slot of -1 is the merge/first-empty rule, >= 0
/// is exact (out-of-range refuses, never clamps).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryPlayerActionPod {
    pub action: u32,
    pub from_list: [u8; 16],
    pub from_slot: i32,
    pub to_list: [u8; 16],
    pub to_slot: i32,
    /// PUT: the external source stack identity.
    pub item_id: u32,
    pub count: u32,
    pub wear: u32,
}

/// The result of a player action apply (the FFI maps it from
/// `PlayerActionResult`). `moved` is the ACTUAL moved count; `leftover` is
/// the PUT amount that did not fit; `moved_item_id`/`moved_wear` identify
/// what left the source (TAKE/MOVE); `swapped` is 1 when the MOVE executed
/// the engine's exact-slot swap rule (the FULL stacks were exchanged —
/// `moved` then carries the full source stack count), 0 otherwise.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryPlayerActionResultPod {
    pub status: u32,
    pub moved: u32,
    pub moved_item_id: u32,
    pub moved_wear: u32,
    pub leftover: u32,
    pub swapped: u32,
}

/// One list spec of the player-inventory create bootstrap: the list `name`
/// (NUL-terminated, 16 bytes) and its `size` in slots (1..=65535; 0 refuses —
/// a player inventory without lists is not an inventory).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryPlayerListSpecPod {
    pub name: [u8; 16],
    pub size: u32,
}

/// Player craft result statuses (`FactoryPlayerCraftResultPod::status`).
/// These mirror `sim::player_inventory::craft_status` exactly (the FFI passes
/// the status through) — the cross-check test pins both sides. `MATCHED`/
/// `NO_MATCH` are the predict (read-only) outcomes; `APPLIED`/`REFUSED_*`
/// are the apply (one craft iteration) outcomes.
#[allow(dead_code)] // C++-contract mirrors, pinned by the cross-check test
pub const FACTUANTI_CRAFT_STATUS_MATCHED: u32 = 1;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CRAFT_STATUS_NO_MATCH: u32 = 2;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CRAFT_STATUS_APPLIED: u32 = 3;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CRAFT_STATUS_REFUSED_NO_MATCH: u32 = 4;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CRAFT_STATUS_REFUSED_RESULT_FULL: u32 = 5;
#[allow(dead_code)] // C++-contract mirror
pub const FACTUANTI_CRAFT_STATUS_REFUSED_NO_INVENTORY: u32 = 6;

/// The result of a player craft predict/apply (the FFI maps it from
/// `CraftOutcome`, Increment 2b-iii). `output_item_id`/`output_count` are the
/// matched recipe's output identity (`output_wear` is always 0 — a fresh
/// craft); `crafted` is 1 when an apply iteration executed; `replacement_count`
/// is always 0 (the Factuanti craft registry defines no replacement items).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FactoryPlayerCraftResultPod {
    pub status: u32,
    pub crafted: u32,
    pub output_item_id: u32,
    pub output_count: u32,
    pub output_wear: u32,
    pub replacement_count: u32,
}
