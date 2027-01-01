// Node and item definitions for the factuanti game.
//
// Strings are stored in a thread-local to guarantee their lifetime for the
// whole registration FFI call: the C++ copies the data during the callbacks,
// and the pointers stay alive until the next call to
// get_node_definitions()/get_item_definitions().

use crate::types::*;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::raw::c_char;
use std::sync::OnceLock;

thread_local! {
    static STRING_STORAGE: std::cell::RefCell<Vec<CString>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn store_string(s: &str) -> *const c_char {
    STRING_STORAGE.with(|storage| {
        let mut s_ref = storage.borrow_mut();
        s_ref.push(CString::new(s).expect("node string contains a NUL byte"));
        s_ref.last().unwrap().as_ptr()
    })
}

fn tile(texture: &str) -> TileDefPod {
    TileDefPod {
        texture: store_string(texture),
        animation_frames: 1,
        animation_length: 0.0,
    }
}

#[allow(dead_code)]
fn empty_tile() -> TileDefPod {
    TileDefPod {
        texture: std::ptr::null(),
        animation_frames: 1,
        animation_length: 0.0,
    }
}

// --- Sounds wave: the material sound palette --------------------------------
//
// Assets: games/factuanti/sounds/ (synthesized — see games/factuanti/SOUNDS.md). The
// engine plays them from ContentFeatures.sound_dig/sound_dug/sound_footstep
// and the node item's ItemDefinition.sound_place/sound_place_failed; the
// names cross the bridge through the SoundSpecPod tail of NodeDefPod.
//
// Playback gains: dig sounds re-trigger every dig-animation cycle (~0.286 s,
// src/client/camera.cpp) and footsteps fire per view-bob step, so both are
// trimmed; break/place sounds are one-shots near unity. The three player
// feedback sounds (player_jump/damage/falling_damage) carry their own gain —
// hardcoded 0.5 in src/client/sound_maker.cpp.

const GAIN_DIG: f32 = 0.55;
const GAIN_DUG: f32 = 0.9;
const GAIN_STEP: f32 = 0.4;
const GAIN_PLACE: f32 = 0.75;
const GAIN_PLACE_FAILED: f32 = 0.7;

/// The sound set of one material family. An empty `step` means no footstep
/// sound (the engine then stays silent while walking on the node).
struct MatSounds {
    dig: &'static str,
    dug: &'static str,
    step: &'static str,
    place: &'static str,
}

const MAT_DIRT: MatSounds = MatSounds {
    dig: "dirt",
    dug: "dirt",
    step: "dirt",
    place: "stone",
};
const MAT_SAND: MatSounds = MatSounds {
    dig: "sand",
    dug: "sand",
    step: "sand",
    place: "stone",
};
const MAT_STONE: MatSounds = MatSounds {
    dig: "stone",
    dug: "stone",
    step: "stone",
    place: "stone",
};
const MAT_WOOD: MatSounds = MatSounds {
    dig: "wood",
    dug: "wood",
    step: "wood",
    place: "wood",
};
const MAT_LEAVES: MatSounds = MatSounds {
    dig: "leaves",
    dug: "leaves",
    step: "leaves",
    place: "wood",
};
const MAT_METAL: MatSounds = MatSounds {
    dig: "metal",
    dug: "metal",
    step: "metal",
    place: "metal",
};
const MAT_MACHINE: MatSounds = MatSounds {
    dig: "machine",
    dug: "machine",
    step: "metal",
    place: "metal",
};

/// Material family per node name (None = no sound set: the liquids —
/// diggable = false — and anything not listed). The guard test at the bottom
/// of this file rejects a diggable node missing from this table, so new
/// nodes cannot ship silent.
fn sound_material(name: &str) -> Option<MatSounds> {
    let mat = match name {
        // Terrain
        "factuanti:dirt" | "factuanti:dirt_with_grass" => MAT_DIRT,
        "factuanti:sand" => MAT_SAND,
        "factuanti:stone"
        | "factuanti:cobble"
        | "factuanti:ore_limestone"
        | "factuanti:ore_silica"
        | "factuanti:ore_coal" => MAT_STONE,
        // Forest
        "factuanti:tree_trunk" => MAT_WOOD,
        "factuanti:tree_leaves" | "factuanti:tree_sapling" => MAT_LEAVES,
        // Ore deposits (pickaxe-on-rock ring)
        "factuanti:ore_iron"
        | "factuanti:ore_copper"
        | "factuanti:ore_silver"
        | "factuanti:ore_gold"
        | "factuanti:ore_uranium" => MAT_METAL,
        // Factory machines and logistics
        "factuanti:miner_mk1"
        | "factuanti:furnace_mk1"
        | "factuanti:furnace_mk2"
        | "factuanti:assembler_mk1"
        | "factuanti:belt_mk1"
        | "factuanti:power_pole"
        | "factuanti:generator_coal"
        | "factuanti:chest"
        | "factuanti:pipe"
        | "factuanti:pump"
        | "factuanti:tank"
        | "factuanti:boiler"
        | "factuanti:steam_turbine"
        | "factuanti:sorter"
        | "factuanti:merger"
        | "factuanti:splitter"
        | "factuanti:electric_furnace"
        | "factuanti:mixer"
        | "factuanti:refinery"
        | "factuanti:enricher"
        | "factuanti:purifier_mk1"
        | "factuanti:solar_panel"
        | "factuanti:wind_turbine"
        | "factuanti:battery" => MAT_MACHINE,
        // Liquids: silent by design — the waters are not diggable, the lava
        // source is a static mapgen placeholder with no material sound; no
        // footstep in water in v1.
        _ => return None,
    };
    Some(mat)
}

fn snd(name: &str, gain: f32) -> SoundSpecPod {
    SoundSpecPod {
        name: store_string(name),
        gain,
        pitch: 1.0,
    }
}

/// Fills the sound specs of every node that has a material family. Called at
/// the end of `get_node_definitions` — the string pointers live in the same
/// thread-local storage as the tiles/descriptions (valid for the whole FFI
/// registration call).
fn assign_sounds(defs: &mut [NodeDefPod]) {
    for pod in defs.iter_mut() {
        let name = c_ptr_to_string(pod.name);
        let Some(m) = sound_material(&name) else {
            continue;
        };
        pod.sound_dig = snd(&format!("factuanti_dig_{}", m.dig), GAIN_DIG);
        pod.sound_dug = snd(&format!("factuanti_dug_{}", m.dug), GAIN_DUG);
        if !m.step.is_empty() {
            pod.sound_footstep = snd(&format!("factuanti_step_{}", m.step), GAIN_STEP);
        }
        pod.sound_place = snd(&format!("factuanti_place_{}", m.place), GAIN_PLACE);
        pod.sound_place_failed = snd("factuanti_place_failed", GAIN_PLACE_FAILED);
    }
}

/// Returns all the game's node definitions.
///
/// The pointers in the returned structs are valid until the next call to
/// this function (thread-local storage).
pub fn get_node_definitions() -> Vec<NodeDefPod> {
    let mut defs = vec![
        // Machines
        NodeDefPod {
            name: store_string("factuanti:miner_mk1"),
            description: store_string("Miner MK1"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_miner_top.png"),    // +Y (dessus)
                tile("factuanti_miner_bottom.png"), // -Y (dessous)
                tile("factuanti_miner_side.png"),   // +X
                tile("factuanti_miner_side.png"),   // -X
                tile("factuanti_miner_side.png"),   // +Z
                tile("factuanti_miner_side.png"),   // -Z
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 0,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Recipe-machine inventory sizes are 4/4, matching the sim's durable
        // machine-inventory model (`Machine.input`/`output` are fixed
        // [ItemStack; 4], and the snapshot format stores input(4×4) +
        // output(4×4), sections.rs). The drained-batch cycle writes the full
        // poststate (all 4 slots per list), so a registered list smaller than
        // 4 would drop the overflow slots natively and break the readback
        // hash. The player-facing formspec grid renders these sizes, so the
        // view matches the actual behaviour. Fuel-slot machines (generator,
        // boiler), the output-only miner (F07 writes output only) and the
        // chest (field-scoped transfers) keep their tuned sizes.
        NodeDefPod {
            name: store_string("factuanti:furnace_mk1"),
            description: store_string("Furnace MK1"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_furnace_top.png"),
                tile("factuanti_furnace_bottom.png"),
                tile("factuanti_furnace_side.png"),
                tile("factuanti_furnace_side.png"),
                tile("factuanti_furnace_front.png"),
                tile("factuanti_furnace_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 1,
            inventory_output_size: 1,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:furnace_mk2"),
            description: store_string("Furnace MK2"),
            drawtype: NodeDrawType::Normal,
            // MK2 reuses the MK1 textures until dedicated art lands.
            tiles: [
                tile("factuanti_furnace_top.png"),
                tile("factuanti_furnace_bottom.png"),
                tile("factuanti_furnace_side.png"),
                tile("factuanti_furnace_side.png"),
                tile("factuanti_furnace_front.png"),
                tile("factuanti_furnace_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 2,
            inventory_output_size: 1,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:assembler_mk1"),
            description: store_string("Assembler MK1"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_assembler_top.png"),
                tile("factuanti_assembler_bottom.png"),
                tile("factuanti_assembler_side.png"),
                tile("factuanti_assembler_side.png"),
                tile("factuanti_assembler_side.png"),
                tile("factuanti_assembler_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Belts
        NodeDefPod {
            name: store_string("factuanti:belt_mk1"),
            description: store_string("Conveyor Belt MK1"),
            drawtype: NodeDrawType::Nodebox,
            tiles: [
                tile("factuanti_belt.png"),
                tile("factuanti_belt.png"),
                tile("factuanti_belt.png"),
                tile("factuanti_belt.png"),
                tile("factuanti_belt.png"),
                tile("factuanti_belt.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 1,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Electricity
        NodeDefPod {
            name: store_string("factuanti:power_pole"),
            description: store_string("Power Pole"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_pole_top.png"),
                tile("factuanti_pole_bottom.png"),
                tile("factuanti_pole_side.png"),
                tile("factuanti_pole_side.png"),
                tile("factuanti_pole_side.png"),
                tile("factuanti_pole_side.png"),
            ],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 1,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:generator_coal"),
            description: store_string("Coal Generator"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_gen_top.png"),
                tile("factuanti_gen_bottom.png"),
                tile("factuanti_gen_side.png"),
                tile("factuanti_gen_side.png"),
                tile("factuanti_gen_front.png"),
                tile("factuanti_gen_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 1,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 1,
            inventory_output_size: 0,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Storage
        NodeDefPod {
            name: store_string("factuanti:chest"),
            description: store_string("Factory Chest"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_chest_top.png"),
                tile("factuanti_chest_top.png"),
                tile("factuanti_chest_side.png"),
                tile("factuanti_chest_side.png"),
                tile("factuanti_chest_front.png"),
                tile("factuanti_chest_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 8,
            inventory_output_size: 8,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Natural resource
        NodeDefPod {
            name: store_string("factuanti:ore_iron"),
            description: store_string("Iron Ore"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_ore_iron.png"),
                tile("factuanti_ore_iron.png"),
                tile("factuanti_ore_iron.png"),
                tile("factuanti_ore_iron.png"),
                tile("factuanti_ore_iron.png"),
                tile("factuanti_ore_iron.png"),
            ],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 10,
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        // Minimal terrain (for mapgen — phases 0-3)
        //
        // The mapgen consumes the "mapgen_*" aliases (see
        // registerContentAliases on the C++ side). These nodes are basic
        // placeholders; full terrain content comes in phase 6.
        NodeDefPod {
            name: store_string("factuanti:stone"),
            description: store_string("Stone"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_stone.png"); 6],
            dig_immediate: 0,
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            ..NodeDefPod::default()
        },
        // Cobble: solid stone variant — the mapgen dungeon wall node
        // (mapgen_cobble). Mirrors stone (Normal, cracky 3, no item drop).
        NodeDefPod {
            name: store_string("factuanti:cobble"),
            description: store_string("Cobble"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_cobble.png"); 6],
            // Mirrors the stone gate: the stone family is pickaxe-only.
            dig_immediate: 0,
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            ..NodeDefPod::default()
        },
        // Lava: static liquid placeholder for mapgen caves
        // (mapgen_lava_source) — like water_source (Liquid drawtype, no fluid
        // simulation in phases 0-3) but glows (light_source) as real lava does.
        NodeDefPod {
            name: store_string("factuanti:lava_source"),
            description: store_string("Lava"),
            drawtype: NodeDrawType::Liquid,
            tiles: [tile("factuanti_lava.png"); 6],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            light_source: 10,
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
            drop_item_id: 0,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:dirt"),
            description: store_string("Dirt"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_dirt.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 0,
            group_crumbly: 3,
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
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:dirt_with_grass"),
            description: store_string("Dirt with Grass"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_dirt_with_grass.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 0,
            group_crumbly: 2,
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
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:sand"),
            description: store_string("Sand"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_sand.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 0,
            group_crumbly: 2,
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
            ..NodeDefPod::default()
        },
        // Water: real liquids (water wave). The engine liquid simulation
        // (servermap.cpp transformLiquidsLocal + reflowscan.cpp, run every
        // `liquid_update` second) spreads the sources into adjacent air and
        // drops them into caves; liquid_move_physics gives the swim physics
        // and the post-effect tint gives the blue underwater view
        // (ClientMap::renderPostFx). Still not diggable (base-Luanti
        // semantics): the flow simulation never reopens the dig path.
        NodeDefPod {
            name: store_string("factuanti:water_source"),
            description: store_string("Water"),
            // Not diggable (base-Luanti semantics): digging a liquid source
            // hung the stock client (liquid mesh rebuild on source removal);
            // the native dig gate refuses water instead, hand nor tool.
            diggable: false,
            dig_immediate: 0,
            drawtype: NodeDrawType::Liquid,
            tiles: [tile("factuanti_water.png"); 6],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            // Sunlight descends through the water column (the underwater
            // view is lit, not black under the tint).
            sunlight_propagates: true,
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
            drop_item_id: 0,
            liquid_type: LiquidTypePod::Source,
            liquid_move_physics: true,
            liquid_alternative_flowing: store_string("factuanti:water_flowing"),
            liquid_alternative_source: store_string("factuanti:water_source"),
            // Luanti water values (games/minetest_game default): viscosity 1
            // (near-instant propagation), renewable (infinite water: a new
            // source is created between two existing ones), range = engine
            // default, and the Luanti underwater tint {a=103, r=30, g=60,
            // b=90}.
            liquid_viscosity: 1,
            liquid_renewable: true,
            liquid_range: 0,
            post_effect_color: 0x671E3C5A,
            ..NodeDefPod::default()
        },
        // Flowing water: the liquid simulation's spread form (param2 carries
        // the level + the flow-down bit). Shared texture family with the
        // source; the special tiles feed the liquid mesh (top + side — the
        // top face is drawn without backface culling on the C++ side so the
        // surface is visible from below, the underwater view). Not diggable,
        // like the source.
        NodeDefPod {
            name: store_string("factuanti:water_flowing"),
            description: store_string("Flowing Water"),
            diggable: false,
            dig_immediate: 0,
            drawtype: NodeDrawType::FloweringLiquid,
            tiles: [tile("factuanti_water.png"); 6],
            tiles_special: [tile("factuanti_water.png"), tile("factuanti_water.png")],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            sunlight_propagates: true,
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
            drop_item_id: 0,
            liquid_type: LiquidTypePod::Flowing,
            liquid_move_physics: true,
            liquid_alternative_flowing: store_string("factuanti:water_flowing"),
            liquid_alternative_source: store_string("factuanti:water_source"),
            liquid_viscosity: 1,
            liquid_renewable: true,
            liquid_range: 0,
            post_effect_color: 0x671E3C5A,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:river_water_source"),
            description: store_string("River Water"),
            // Not diggable, like water_source (above).
            diggable: false,
            dig_immediate: 0,
            drawtype: NodeDrawType::Liquid,
            tiles: [tile("factuanti_river_water.png"); 6],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            sunlight_propagates: true,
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
            drop_item_id: 0,
            liquid_type: LiquidTypePod::Source,
            liquid_move_physics: true,
            // Luanti river semantics (games/minetest_game): its OWN flowing
            // node (the renewal rule reads the FLOWING node's renewable
            // flag, so a shared flowing node would regenerate river sources
            // and leak the lake species), NOT renewable (no source
            // regeneration between two river sources) and range 2 (rivers
            // spread one node sideways, never flood the banks).
            liquid_alternative_flowing: store_string("factuanti:river_water_flowing"),
            liquid_alternative_source: store_string("factuanti:river_water_source"),
            liquid_viscosity: 1,
            liquid_renewable: false,
            liquid_range: 2,
            // Luanti river tint {a=103, r=30, g=76, b=90}.
            post_effect_color: 0x671E4C5A,
            ..NodeDefPod::default()
        },
        // Flowing river water: the river species' spread form, mirroring
        // water_flowing with the river texture family and the Luanti river
        // values (not renewable, range 2).
        NodeDefPod {
            name: store_string("factuanti:river_water_flowing"),
            description: store_string("Flowing River Water"),
            diggable: false,
            dig_immediate: 0,
            drawtype: NodeDrawType::FloweringLiquid,
            tiles: [tile("factuanti_river_water.png"); 6],
            tiles_special: [
                tile("factuanti_river_water.png"),
                tile("factuanti_river_water.png"),
            ],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            sunlight_propagates: true,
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
            drop_item_id: 0,
            liquid_type: LiquidTypePod::Flowing,
            liquid_move_physics: true,
            liquid_alternative_flowing: store_string("factuanti:river_water_flowing"),
            liquid_alternative_source: store_string("factuanti:river_water_source"),
            liquid_viscosity: 1,
            liquid_renewable: false,
            liquid_range: 2,
            post_effect_color: 0x671E4C5A,
            ..NodeDefPod::default()
        },
        // Fluids (phase 4b)
        //
        // NOTE: contrary to the plan, pump and turbine do NOT carry
        // factory_machine/factory_power in phase 4b — their behaviour lives
        // entirely in FluidGridManager, and the pump->EU / turbine->EU
        // wiring is a phase 6 TODO (acknowledged by the plan's pitfalls).
        NodeDefPod {
            name: store_string("factuanti:pipe"),
            description: store_string("Pipe"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_pipe.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 1,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:pump"),
            description: store_string("Water Pump"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_pump_top.png"),
                tile("factuanti_pump_bottom.png"),
                tile("factuanti_pump_side.png"),
                tile("factuanti_pump_side.png"),
                tile("factuanti_pump_side.png"),
                tile("factuanti_pump_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 1,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:tank"),
            description: store_string("Fluid Tank"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_tank.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 1,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: true, // level gauge (phase 5)
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:boiler"),
            description: store_string("Steam Boiler"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_boiler_top.png"),
                tile("factuanti_boiler_bottom.png"),
                tile("factuanti_boiler_side.png"),
                tile("factuanti_boiler_side.png"),
                tile("factuanti_boiler_front.png"),
                tile("factuanti_boiler_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 1,
            group_factory_logistics: 0,
            has_inventory: true, // coal (consumption wired in phase 6)
            inventory_input_size: 2,
            inventory_output_size: 0,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:steam_turbine"),
            description: store_string("Steam Turbine"),
            drawtype: NodeDrawType::Normal,
            tiles: [
                tile("factuanti_turbine_top.png"),
                tile("factuanti_turbine_bottom.png"),
                tile("factuanti_turbine_side.png"),
                tile("factuanti_turbine_side.png"),
                tile("factuanti_turbine_side.png"),
                tile("factuanti_turbine_side.png"),
            ],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 1,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Advanced logistics (phase 5b)
        //
        // Direction: param2 (CPT2_FACEDIR) = front face (main output).
        // Items ENTER from any side (belts pointing at the node or machine
        // ejection) — documented permissive model (the plan limited inputs
        // to the back; see the implementation notes in sim/logistics.rs).
        // Sorter/splitter outputs: [front, left, right].
        NodeDefPod {
            name: store_string("factuanti:sorter"),
            description: store_string("Item Sorter"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_sorter.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 1,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: true, // filter configuration (phase 5b)
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:merger"),
            description: store_string("Belt Merger"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_merger.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 1,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false, // no configuration
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:splitter"),
            description: store_string("Belt Splitter"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_splitter.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 1,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: true, // priority configuration (phase 5b)
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Resource deposits (phase 6)
        //
        // is_ground_content=true: generated by the mapgen (phase 6b).
        // drop_item_id: the ore item (content/items.rs registry). Actual
        // deposit generation + drill extraction are phase 6b — here:
        // definitions + manual mining (drops).
        //
        // Ore gate (forest & tools wave): EVERY deposit carries
        // dig_immediate = 0 — the bare hand cannot mine ore (the engine
        // getDigParams falls through to the wielded tool's group caps); a
        // wooden pickaxe (or better) opens the gate. Terrain keeps the
        // dig_immediate = 2 default (hand-mineable bootstrap).
        NodeDefPod {
            name: store_string("factuanti:ore_coal"),
            description: store_string("Coal Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_coal.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 2,  // coal
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_copper"),
            description: store_string("Copper Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_copper.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 11, // copper_ore
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_limestone"),
            description: store_string("Limestone Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_limestone.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 12, // limestone
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_silica"),
            description: store_string("Silica Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_silica.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 33, // silica
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_silver"),
            description: store_string("Silver Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_silver.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 50, // silver_ore
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_gold"),
            description: store_string("Gold Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_gold.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 70, // gold_ore
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:ore_uranium"),
            description: store_string("Uranium Deposit"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_ore_uranium.png"); 6],
            is_ground_content: true,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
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
            drop_item_id: 80, // uranium_ore
            dig_immediate: 0, // ore gate: pickaxe required
            ..NodeDefPod::default()
        },
        // Phase 6 machines
        NodeDefPod {
            name: store_string("factuanti:electric_furnace"),
            description: store_string("Electric Furnace"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_electric_furnace.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:mixer"),
            description: store_string("Mixer"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_mixer.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:refinery"),
            description: store_string("Refinery"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_refinery.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:enricher"),
            description: store_string("Uranium Enricher"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_enricher.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4,
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Phase 6b: raw ore purifier — separates the useful concentrate
        // from crushed gangue (recipes: 4 raw -> concentrate + gangue).
        // Unlocked at Tier 1, before the metal recipes. NOTE: placeholder
        // texture (factuanti_mixer.png) — the dedicated texture comes with
        // the art pack.
        NodeDefPod {
            name: store_string("factuanti:purifier_mk1"),
            description: store_string("Ore Purifier"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_mixer.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 1,
            group_factory_belt: 0,
            group_factory_power: 0,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: true,
            inventory_input_size: 4,
            inventory_output_size: 4, // concentrate + gangue (separate slots)
            has_formspec: true,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Renewable energy (phase 6)
        //
        // solar_panel: dynamic generator (production = base x day/night
        // cycle, FFI factory_set_time_of_day). wind_turbine: static
        // generator 40 EU/tick (no weather system — implementation note).
        // battery: storage (Storage node type of the power grid, capacity
        // 10 000 EU, 100 EU/tick max).
        NodeDefPod {
            name: store_string("factuanti:solar_panel"),
            description: store_string("Solar Panel"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_solar_panel.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 1,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:wind_turbine"),
            description: store_string("Wind Turbine"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_wind_turbine.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: true,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 1,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:battery"),
            description: store_string("Battery"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_battery.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 3,
            group_crumbly: 0,
            group_factory_machine: 0,
            group_factory_belt: 0,
            group_factory_power: 1,
            group_factory_fluid: 0,
            group_factory_logistics: 0,
            has_inventory: false,
            inventory_input_size: 0,
            inventory_output_size: 0,
            has_formspec: false,
            drop_item_id: -1,
            ..NodeDefPod::default()
        },
        // Forest & tools wave: trees. The v6 mapgen treegen places them
        // through the mapgen_tree / mapgen_leaves / mapgen_apple aliases
        // (registerContentAliases on the C++ side); the sapling is the
        // player-placeable replant. Hand-diggable (dig_immediate = 2 —
        // wood is the bootstrap resource, no tool required).
        NodeDefPod {
            name: store_string("factuanti:tree_trunk"),
            description: store_string("Tree Trunk"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_tree_trunk.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 2,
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
            drop_item_id: 5,          // wood
            drop_chance_item_id: 321, // sapling
            drop_chance_percent: 15,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:tree_leaves"),
            description: store_string("Tree Leaves"),
            drawtype: NodeDrawType::Normal,
            tiles: [tile("factuanti_tree_leaves.png"); 6],
            is_ground_content: false,
            walkable: true,
            light_propagates: false,
            light_source: 0,
            group_cracky: 1,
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
            drop_item_id: 0,          // nothing (the sapling chance is the yield)
            drop_chance_item_id: 321, // sapling
            drop_chance_percent: 10,
            ..NodeDefPod::default()
        },
        NodeDefPod {
            name: store_string("factuanti:tree_sapling"),
            description: store_string("Tree Sapling"),
            drawtype: NodeDrawType::Plantlike,
            tiles: [tile("factuanti_tree_sapling.png"); 6],
            is_ground_content: false,
            walkable: false,
            light_propagates: true,
            light_source: 0,
            group_cracky: 1,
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
            drop_item_id: -1, // the sapling itself
            ..NodeDefPod::default()
        },
    ];
    assign_sounds(&mut defs);
    defs
}

/// Returns all the game's item definitions.
///
/// The numeric `item_id`s used by the simulation (Rust registry, see
/// content/) correspond to the order below, starting at 1:
/// 1 = iron_ore_item, 2 = iron_ingot, 3 = iron_plate, 4 = gear, 5 = coal.
pub fn get_item_definitions() -> Vec<ItemDefPod> {
    // F03 step 3: disjoint registration — emit PLAIN items only. Node-backed
    // items are registered as ITEM_NODE by get_node_definitions, so C++ never
    // registers an ItemDefinition twice. A registry entry whose name is a
    // known node is node-backed and is skipped here.
    let registry = crate::content::items::ItemRegistry::load();
    let node_registry = crate::content::node_registry();
    let mut defs = Vec::with_capacity(registry.len());
    for item in registry.all() {
        if node_registry.get(item.name).is_some() {
            continue; // node-backed: registered via the node path
        }
        // Forest & tools wave: the pickaxes carry the engine tool
        // capabilities (item_type = 1 → ITEM_TOOL on the C++ side, which
        // builds the ToolCapabilities from these fields).
        let tool = crate::content::items::tool_spec(item.name);
        // Tooltip description: display name on the first line, lore below
        // when the item has one (the tooltip renders multi-line).
        let lore = crate::content::items::item_lore(item.name);
        let description = if lore.is_empty() {
            item.display_name.to_string()
        } else {
            format!("{}\n{}", item.display_name, lore)
        };
        defs.push(ItemDefPod {
            name: store_string(item.name),
            description: store_string(&description),
            inventory_image: store_string(item.texture),
            stack_max: item.stack_max,
            item_type: if tool.is_some() { 1 } else { 0 },
            tool_maxlevel: tool.map_or(0, |t| t.maxlevel),
            tool_uses: tool.map_or(0, |t| t.uses),
            tool_punch_interval: tool.map_or(0.0, |t| t.punch_interval),
            tool_dig_times: tool.map_or([0.0; 5], |t| t.dig_times),
        });
    }
    defs
}
// Factuanti info per node (phase 5: formspec generation)
//
// Owned copy of the useful NodeDefPod fields, indexed by name — formspec
// generation (ui/formspec.rs) queries this info without depending on the
// thread-local pointer storage.

/// Factuanti info of a node (description + inventories + formspec).
#[derive(Clone, Debug)]
pub struct NodeFactuantiInfo {
    pub description: String,
    pub has_inventory: bool,
    pub inventory_input_size: u32,
    pub inventory_output_size: u32,
    pub has_formspec: bool,
}

static NODE_INFO: OnceLock<HashMap<String, NodeFactuantiInfo>> = OnceLock::new();

fn c_ptr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY (documented FFI invariant): the NodeDefPod pointers target the
    // thread-local storage, valid for the whole get_node_definitions() call
    // — we copy immediately.
    unsafe { std::ffi::CStr::from_ptr(p) }
        .to_string_lossy()
        .into_owned()
}

fn node_info_map() -> &'static HashMap<String, NodeFactuantiInfo> {
    NODE_INFO.get_or_init(|| {
        let mut map = HashMap::new();
        for def in get_node_definitions() {
            let name = c_ptr_to_string(def.name);
            map.insert(
                name.clone(),
                NodeFactuantiInfo {
                    description: c_ptr_to_string(def.description),
                    has_inventory: def.has_inventory,
                    inventory_input_size: def.inventory_input_size,
                    inventory_output_size: def.inventory_output_size,
                    has_formspec: def.has_formspec,
                },
            );
        }
        map
    })
}

/// Factuanti info of a node by its name (None if unknown).
pub fn node_info(name: &str) -> Option<&'static NodeFactuantiInfo> {
    node_info_map().get(name)
}

#[cfg(test)]
mod sounds_tests {
    use super::*;

    /// Sounds wave contract: every diggable node carries the full material
    /// sound set (dig + break + place, plus a footstep sound when walkable);
    /// the liquids (diggable = false) stay silent. A new node missing from
    /// the sound_material table fails here instead of shipping silent.
    #[test]
    fn diggable_nodes_have_sounds() {
        let defs = get_node_definitions();
        let mut checked = 0;
        for def in &defs {
            // Liquid-drawtype nodes stay silent by design — the waters are
            // not diggable, and the lava source (a static mapgen placeholder
            // that keeps the diggable default) has no material sound either.
            if def.drawtype == NodeDrawType::Liquid
                || def.drawtype == NodeDrawType::FloweringLiquid
                || !def.diggable
            {
                continue;
            }
            let name = c_ptr_to_string(def.name);
            assert!(!def.sound_dig.name.is_null(), "{name}: missing dig sound");
            assert!(!def.sound_dug.name.is_null(), "{name}: missing break sound");
            assert!(
                !def.sound_place.name.is_null(),
                "{name}: missing place sound"
            );
            if def.walkable {
                assert!(
                    !def.sound_footstep.name.is_null(),
                    "{name}: walkable node missing footstep sound"
                );
            }
            checked += 1;
        }
        // Sanity: the table covers the game's diggable content (44 nodes,
        // the 5 liquid-drawtype nodes excluded).
        assert!(checked >= 35, "too few diggable nodes checked: {checked}");
    }
}

#[cfg(test)]
mod inventory_fit_tests {
    use super::*;
    use crate::content::node_defs::node_registry;
    use crate::sim::RecipeRegistry;
    use std::collections::HashMap;
    use std::ffi::CStr;

    /// T6: every machine node's native inventory must be able to hold the
    /// recipes of its machine type (distinct inputs/outputs). The sim model
    /// always has 4 slots; a smaller native list makes recipes silently
    /// inexecutable (furnace_mk1 had 1 input slot vs the 2-input steel
    /// recipe).
    #[test]
    fn machine_node_inventories_fit_their_recipes() {
        let recipes = RecipeRegistry::new();
        let mut need_in: HashMap<u8, usize> = HashMap::new();
        let mut need_out: HashMap<u8, usize> = HashMap::new();
        for r in recipes.all() {
            let key = r.machine_type as u8;
            let distinct = |slots: &[crate::sim::RecipeSlot]| {
                slots
                    .iter()
                    .filter(|s| s.is_used())
                    .map(|s| s.item)
                    .collect::<std::collections::HashSet<_>>()
                    .len()
            };
            let di = distinct(&r.inputs);
            let dout = distinct(&r.outputs);
            need_in
                .entry(key)
                .and_modify(|e| *e = (*e).max(di))
                .or_insert(di);
            need_out
                .entry(key)
                .and_modify(|e| *e = (*e).max(dout))
                .or_insert(dout);
        }

        let mut failures = Vec::new();
        for pod in get_node_definitions() {
            let name = unsafe { CStr::from_ptr(pod.name) }.to_str().unwrap();
            let Some(mt) = node_registry().machine_type(name) else {
                continue;
            };
            let key = mt as u8;
            let ni = need_in.get(&key).copied().unwrap_or(0);
            let no = need_out.get(&key).copied().unwrap_or(0);
            if (pod.inventory_input_size as usize) < ni {
                failures.push(format!(
                    "{name} ({mt:?}): input slots {} < recipe needs {ni}",
                    pod.inventory_input_size
                ));
            }
            if (pod.inventory_output_size as usize) < no {
                failures.push(format!(
                    "{name} ({mt:?}): output slots {} < recipe needs {no}",
                    pod.inventory_output_size
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "machine nodes too small for their recipes:\n{}",
            failures.join("\n")
        );
    }
}
