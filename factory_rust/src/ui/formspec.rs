// Formspec generation for factory nodes (phase 5).
//
// Luanti formspecs are strings in the format:
//   size[W,H] label[X,Y;text] list[<source>;<listname>;X,Y;W,H;] ...
//
// NOTE (difference from the plan): node lists use the `nodemeta:<pos>`
// source (upstream chests.lua style) and not `context` — `context` only
// resolves via the client's showNodeFormspec path, not via
// TOCLIENT_SHOW_FORMSPEC (SendShowFormspecMessage) which we use. With
// `nodemeta:`, player<->machine drag & drop is applied NATIVELY by the
// engine (TOSERVER_INVENTORY_ACTION -> node metadata), without Lua or an
// extra hook.

use crate::content;
use crate::nodes::{node_info, NodeFactuantiInfo};
use crate::sim::fuel_heat;
use crate::sim::{BlockPos, FactorySim, FluidType, Machine, MachineState, MachineType};

/// Escapes a string for inclusion in a formspec.
/// The characters \, [, ], ; and , must be escaped.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(';', "\\;")
        .replace(',', "\\,")
}

fn state_text(state: MachineState) -> &'static str {
    match state {
        MachineState::Idle => "Idle",
        MachineState::Running => "Running",
        MachineState::NoInput => "No Input",
        MachineState::OutputFull => "Output Full",
        MachineState::NoPower => "No Power!",
    }
}

fn fluid_type_text(t: FluidType) -> &'static str {
    match t {
        FluidType::None => "—",
        FluidType::Water => "Water",
        FluidType::Steam => "Steam",
        FluidType::CrudeOil => "Crude Oil",
        FluidType::Fuel => "Fuel",
    }
}

/// Grid dimensions (columns, rows) for `size` slots.
fn grid_dims(size: u32) -> (u32, u32) {
    if size == 0 {
        return (1, 1);
    }
    let w = size.min(4);
    let h = size.div_ceil(w);
    (w, h)
}

fn pos_str(pos: BlockPos) -> String {
    format!("{},{},{}", pos.x, pos.y, pos.z)
}

/// Entry point: formspec of the node at `pos` (name known via the C++).
/// Returns None if the node has no formspec (or is unknown).
#[cfg(test)]
pub fn build_node_formspec(sim: &FactorySim, pos: BlockPos, node_name: &str) -> Option<String> {
    build_node_formspec_for(sim, pos, node_name, "")
}

/// Access-aware node formspec (guidance plan §6-ter): the acting `player`
/// gates what the machine formspec shows — `Private` hides it from non-owners
/// (None), `Read` renders a labels-only variant, and only the owner sees the
/// access controls. Non-machine nodes ignore the player.
pub fn build_node_formspec_for(
    sim: &FactorySim,
    pos: BlockPos,
    node_name: &str,
    player: &str,
) -> Option<String> {
    let info: &NodeFactuantiInfo = node_info(node_name)?;
    if !info.has_formspec {
        return None;
    }

    // Machine of the simulation?
    if let Some(machine) = sim.get_machine(pos) {
        if !sim.machine_access_allows_view(pos, player) {
            return None;
        }
        let read_only = !sim.machine_access_allows_modify(pos, player);
        let show_owner_controls = !machine.owner.is_empty() && machine.owner == player;
        return Some(build_machine_formspec(
            sim,
            machine,
            pos,
            info,
            read_only,
            show_owner_controls,
        ));
    }

    // Logistics node (phase 5b): configuration formspec. (The merger has
    // no formspec — has_formspec=false, filtered above.)
    if let Some(node) = sim.get_logistics(pos) {
        return match node.logistics_type {
            crate::sim::LogisticsType::Sorter => Some(build_sorter_formspec(node, pos, info)),
            crate::sim::LogisticsType::Splitter => Some(build_splitter_formspec(node, pos, info)),
            crate::sim::LogisticsType::Merger => None,
        };
    }

    // Fluid node?
    if let Some((fluid, volume, capacity)) = sim.fluid_state_at(pos) {
        return Some(build_fluid_formspec(info, pos, fluid, volume, capacity));
    }

    // Simple container (chest, ...) — the node metadata is the only storage
    // (no associated Rust simulation).
    Some(build_container_formspec(info, pos))
}

/// The join/refresh guidance guide form (guidance plan G1): title, phase,
/// objectives with ✓/· progress, the completed-feats recap and a single
/// "Got it!" button (formspec button syntax is NAME;LABEL).
pub fn build_guide_formspec(sim: &FactorySim, player: &str) -> Option<String> {
    let view = sim.guidance_view(player);
    let completed = sim.quest_book_completed(player);
    let mut fs = String::new();
    fs.push_str("size[9,10]");
    // Textured panel coherent with the game universe (game media is sent to
    // the client automatically; `background` stretches the texture behind
    // the labels and the button).
    fs.push_str("background[0,0;9,10;factuanti_ui_guide_panel.png]");
    // Pastel-family styling: cream labels on the dusty panel, soft slate
    // button (formspec v1 has no per-element color, only style selectors).
    fs.push_str("style[label;textcolor=#F2EDE4]");
    fs.push_str("style[button;textcolor=#FFFFFF;bgcolor=#4A5568]");
    fs.push_str("label[0,0.45;Factuanti — progression guide]");
    fs.push_str(&format!(
        "label[0,1.5;{}]",
        crate::sim::guidance::phase_name(view.phase)
    ));
    // Soft parchment strip BEHIND the objective rows (image elements draw
    // before the labels that follow them — z-order is element order).
    let obj_count = crate::sim::guidance::PHASE_OBJECTIVES[view.phase as usize].len();
    fs.push_str(&format!(
        "image[0.2,2.45;8.6,{};factuanti_ui_objectives_bg.png]",
        0.5 * obj_count as f32 + 0.30
    ));
    fs.push_str("label[0.4,2.1;Phase objectives:]");
    let mut y = 2.6f32;
    for obj in crate::sim::guidance::PHASE_OBJECTIVES[view.phase as usize] {
        let done = match obj.done {
            crate::sim::guidance::ObjectiveDone::Quest(id) => completed.contains(&id),
            crate::sim::guidance::ObjectiveDone::Milestone(id) => sim.is_milestone_completed(id),
        };
        // NOTE: no ']' inside label text — the client parses the text up to
        // the FIRST ']', so a bracketed prefix would truncate it.
        fs.push_str(&format!(
            "label[0,{};{} {}]",
            y,
            if done { "✓" } else { "·" },
            crate::sim::guidance::objective_display_text(sim, obj)
        ));
        y += 0.5;
    }
    fs.push_str("label[0.4,5.6;Feats:]");
    y = 6.1;
    if completed.is_empty() {
        fs.push_str("image[0.2,5.95;8.6,0.6;factuanti_ui_objectives_bg.png]");
        fs.push_str("label[0.4,6.0;(none yet)]");
    } else {
        let feat_rows = completed.len().min(4);
        fs.push_str(&format!(
            "image[0.2,5.95;8.6,{};factuanti_ui_objectives_bg.png]",
            0.5 * feat_rows as f32 + 0.30
        ));
        for id in &completed {
            if y >= 8.5 {
                break;
            }
            let title = sim
                .quest_defs()
                .iter()
                .find(|d| d.id == *id)
                .map(|d| d.title)
                .unwrap_or("?");
            fs.push_str(&format!("label[0,{};- {}]", y, title));
            y += 0.5;
        }
    }
    fs.push_str("button[3,8.9;3,0.8;gotit;Got it!]");
    Some(fs)
}

/// Read-only progression view (F10 step 7): the milestone tech tree and the
/// current ceiling. Reached by the `/factuanti_tech` command through the F02
/// generic command transport (`command.rs` → `factory_dispatch_command`); it
/// emits only `label`s — no `button`, `list` or other field — so a client
/// cannot submit progression state through it. The milestone `name`/`description`
/// content (reserved for this UI) is consumed here; the ceiling comes from the
/// F10 rule engine via `FactorySim`.
pub fn build_tech_tree_formspec(sim: &FactorySim) -> String {
    use crate::content::progression::load_milestones;
    let milestones = load_milestones();
    let ceiling = sim.tech_ceiling();

    // One two-line block per milestone: "<mark> <name> — unlocks tier N", then
    // the description. The milestone count is content-stable, so the rows are
    // laid out at a fixed pitch.
    let row_h = 0.9f32;
    let height = 1.0 + row_h * milestones.len() as f32;
    let mut fs = format!("size[9,{height:.2}]label[0,0;Progression — tech ceiling {ceiling}]");
    let mut y = 0.7f32;
    for m in &milestones {
        let mark = if sim.is_milestone_completed(m.id) {
            "✓"
        } else {
            "·"
        };
        let name = escape(m.name);
        let tier = m.unlock.unlocks_up_to_tier;
        let desc = escape(m.description);
        let desc_y = y + 0.4;
        fs.push_str(&format!(
            "label[0,{y:.2};{mark} {name} — unlocks tier {tier}]"
        ));
        fs.push_str(&format!("label[0.4,{desc_y:.2};{desc}]"));
        y += row_h;
    }
    fs
}

/// Formspec of a machine (furnace, miner, assembler) or a generator.
fn access_text(access: crate::sim::MachineAccess) -> &'static str {
    match access {
        crate::sim::MachineAccess::All => "All (modify)",
        crate::sim::MachineAccess::Read => "Read (view only)",
        crate::sim::MachineAccess::Private => "Private (owner only)",
    }
}

/// Progress-bar fill width over the 8-unit track, as a smooth float string.
/// The fraction (clamped to 0..=1) is scaled to the track width and formatted
/// with sub-integer precision, trailing zeros trimmed (4.000 -> "4",
/// 4.133 -> "4.133"), so the bar moves continuously between refreshes instead
/// of stepping in whole units. The integer `pct` label stays for readable text.
fn progress_fill_width(fraction: f64) -> String {
    let width = fraction.clamp(0.0, 1.0) * 8.0;
    let s = format!("{:.3}", width);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn build_machine_formspec(
    sim: &FactorySim,
    machine: &Machine,
    pos: BlockPos,
    info: &NodeFactuantiInfo,
    read_only: bool,
    show_owner_controls: bool,
) -> String {
    let p = pos_str(pos);
    let recipe = if machine.recipe_id != u16::MAX {
        sim.recipes().get(machine.recipe_id)
    } else {
        None
    };

    // Read-only view (access `Read` or non-owner): labels only — no operable
    // field (no list, no textlist, no button) can be submitted through it.
    if read_only {
        let mut fs = String::new();
        fs.push_str("size[9,6]");
        fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
        fs.push_str(&format!(
            "label[0,0.4;State: {}]",
            state_text(machine.state)
        ));
        fs.push_str(&format!(
            "label[4.5,0.4;Power: {} EU/t]",
            machine.power_draw
        ));
        if let Some(r) = recipe {
            let pct = (machine.progress * 100)
                .checked_div(r.time_ticks)
                .map_or(0, |v| v.min(100));
            fs.push_str(&format!("label[0,0.8;Progress: {}%]", pct));
        }
        fs.push_str(&format!(
            "label[0,1.2;Access: {}]",
            access_text(machine.access)
        ));
        return fs;
    }

    if machine.machine_type == MachineType::Generator {
        return build_generator_formspec(sim, info, pos);
    }

    let mut fs = String::new();
    fs.push_str("size[9,12]");
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
    fs.push_str(&format!(
        "label[0,0.4;State: {}]",
        state_text(machine.state)
    ));
    fs.push_str(&format!(
        "label[4.5,0.4;Power: {} EU/t]",
        machine.power_draw
    ));

    // Progress bar: an integer percent label plus a smooth float fill across
    // the 8-unit track (sub-step motion between refreshes).
    if let Some(r) = recipe {
        let pct = (machine.progress * 100)
            .checked_div(r.time_ticks)
            .map_or(0, |v| v.min(100));
        fs.push_str(&format!("label[0,0.8;Progress: {}%]", pct));
        fs.push_str("box[0,1.1;8,0.3;#334455]");
        let fraction = if r.time_ticks > 0 {
            f64::from(machine.progress.min(r.time_ticks)) / f64::from(r.time_ticks)
        } else {
            0.0
        };
        if fraction > 0.0 {
            fs.push_str(&format!(
                "box[0,1.1;{},0.3;#44ff44]",
                progress_fill_width(fraction)
            ));
        }
    }

    // Owner-only access controls (guidance plan §6-ter).
    if show_owner_controls {
        fs.push_str(&format!(
            "label[0,5.9;Access: {}]",
            access_text(machine.access)
        ));
        fs.push_str(&format!(
            "textlist[0,6.2;8,1;access_list;{}]",
            ["All (modify)", "Read (view only)", "Private (owner only)"].join(",")
        ));
    }

    // Machine inventories — nodemeta lists (native drag & drop: the engine
    // applies the changes to the server node metadata).
    let (iw, ih) = grid_dims(info.inventory_input_size);
    let (ow, oh) = grid_dims(info.inventory_output_size);
    if info.has_inventory {
        fs.push_str("label[0,1.6;Input:]");
        fs.push_str(&format!("list[nodemeta:{};input;0,1.9;{},{};]", p, iw, ih));
        fs.push_str("label[4.5,1.6;Output:]");
        fs.push_str(&format!(
            "list[nodemeta:{};output;4.5,1.9;{},{};]",
            p, ow, oh
        ));
    }

    // Recipe selection (textlist: the "CHG:<idx>" field is sent on a row
    // click — applied immediately server-side).
    let available: Vec<_> = sim
        .recipes()
        .all()
        .iter()
        .filter(|r| r.machine_type == machine.machine_type)
        .filter(|r| sim.is_recipe_unlocked(r.id))
        .collect();
    if machine.machine_type == MachineType::Purifier {
        // Game design: the purifier auto-detects its recipe from the input
        // ore — there is no manual recipe selection. Incoherent input (mixed
        // ores, pure ore, or non-ore) blocks it instead of running.
        fs.push_str("label[0,3.4;Recipe: auto-detected from the input ore]");
        fs.push_str("label[0,3.9;Mixed or non-purifiable input blocks the machine.]");
    } else if !available.is_empty() {
        fs.push_str("label[0,3.4;Recipe:]");
        let mut items = Vec::new();
        for r in &available {
            // Phase 6b: up to 2 inputs and 2 outputs per recipe
            // (purification: concentrate + gangue).
            let fmt_slot = |item: u16, count: u16| -> String {
                let name = content::item_registry().id_to_name(item);
                if count > 1 {
                    format!("{}x {}", count, name)
                } else {
                    name.to_string()
                }
            };
            let mut in_parts = Vec::new();
            for inp in r.inputs.iter() {
                if inp.is_used() {
                    in_parts.push(fmt_slot(inp.item, inp.count));
                }
            }
            let mut out_parts = Vec::new();
            for out in r.outputs.iter() {
                if out.is_used() {
                    out_parts.push(fmt_slot(out.item, out.count));
                }
            }
            // Locked recipes are hidden (game design: the list shows what
            // the player can craft). The server resolves CHG:<idx> against
            // the SAME unlocked-only list (parse_machine_recipe_submit), so
            // the row indices stay consistent on both sides.
            // Duration reads as a per-minute rate (1200 ticks = 1 minute).
            let rate = (1200 + r.time_ticks / 2)
                .checked_div(r.time_ticks)
                .unwrap_or(0);
            items.push(escape(&format!(
                "{} -> {} ({}/min)",
                in_parts.join(" + "),
                out_parts.join(" + "),
                rate
            )));
        }
        fs.push_str(&format!(
            "textlist[0,3.7;8,2;recipe_list;{}]",
            items.join(",")
        ));
        // The button is decorative: the selection already applies on the
        // row click (recipe_list field). Kept for the plan's UX.
        fs.push_str("button[0,6.0;8,0.8;set_recipe;Set Recipe]");
    }

    // Player inventory
    fs.push_str("label[0,7.2;Inventory:]");
    fs.push_str("list[current_player;main;0,7.5;8,4;]");

    fs
}

/// Formspec of a generator: production + fuel slot.
fn build_generator_formspec(sim: &FactorySim, info: &NodeFactuantiInfo, pos: BlockPos) -> String {
    let p = pos_str(pos);
    let production = sim.power_production_at(pos);

    let mut fs = String::new();
    fs.push_str("size[9,8]");
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
    fs.push_str(&format!("label[0,0.5;Production: {} EU/tick]", production));
    if info.inventory_input_size > 0 {
        let (fw, fh) = grid_dims(info.inventory_input_size);
        // Burn rate (game design 2026-12-30): the fuel's joule value and
        // the paced consumption rate at the current production, so the
        // player can place fuel against the grid deficit.
        fs.push_str(&format!(
            "label[0,1.0;{}]",
            fuel_burn_label(sim, pos, production)
        ));
        // Burn-progress bar (game design 2026-12-30): the accumulator's fill
        // toward the next fuel unit — the current consumption, re-arming each
        // time a unit burns. Track always; the amber fill only while the
        // generator is actually producing (a deficit drives the burn).
        fs.push_str("box[0,1.4;8,0.3;#334455]");
        if production > 0 {
            if let Some(unit_eu) = current_fuel_joules(sim, pos) {
                let acc = u64::from(sim.gen_burn_accumulator(pos));
                let fraction = if unit_eu > 0 {
                    (acc.min(u64::from(unit_eu)) as f64) / (unit_eu as f64)
                } else {
                    0.0
                };
                if fraction > 0.0 {
                    fs.push_str(&format!(
                        "box[0,1.4;{},0.3;#ffaa33]",
                        progress_fill_width(fraction)
                    ));
                }
            }
        }
        fs.push_str(&format!("list[nodemeta:{};input;0,1.8;{},{};]", p, fw, fh));
        fs.push_str("label[0,3.0;Inventory:]");
        fs.push_str("list[current_player;main;0,3.3;8,4;]");
    } else {
        fs.push_str("label[0,1.4;Inventory:]");
        fs.push_str("list[current_player;main;0,1.7;8,4;]");
    }

    fs
}

/// Fuel label of the generator formspec: the first fuel in the slot with
/// its joule value and the paced consumption rate at the current production
/// (1 unit per ceil(joules / production) ticks).
fn fuel_burn_label(sim: &FactorySim, pos: BlockPos, production: u32) -> String {
    let Some(machine) = sim.get_machine(pos) else {
        return "Fuel: (no machine)".to_string();
    };
    let Some(stack) = machine
        .input
        .iter()
        .find(|s| s.item_id != 0 && s.count != 0 && fuel_heat(s.item_id) != 0)
    else {
        return "Fuel: (empty)".to_string();
    };
    let name = crate::content::item_registry()
        .id_to_name(stack.item_id)
        .to_string();
    let unit_eu = crate::sim::fuel_joules(stack.item_id);
    let ticks = unit_eu.div_ceil(production.max(1));
    format!("Fuel: 1x {} = {} J — 1 per {} ticks", name, unit_eu, ticks)
}

/// The joule value of the generator's current fuel (the first fuel stack in
/// the input), or `None` when the slot holds no fuel. Used by the burn-progress
/// bar to scale the accumulator fill toward the next unit.
fn current_fuel_joules(sim: &FactorySim, pos: BlockPos) -> Option<u32> {
    let machine = sim.get_machine(pos)?;
    let stack = machine
        .input
        .iter()
        .find(|s| s.item_id != 0 && s.count != 0 && fuel_heat(s.item_id) != 0)?;
    Some(crate::sim::fuel_joules(stack.item_id))
}

/// Formspec of a fluid node: level gauge (+ fuel slot for the boiler).
fn build_fluid_formspec(
    info: &NodeFactuantiInfo,
    pos: BlockPos,
    fluid: FluidType,
    volume: u32,
    capacity: u32,
) -> String {
    let p = pos_str(pos);
    let pct = (volume * 100)
        .checked_div(capacity)
        .map_or(0, |v| v.min(100));

    let mut fs = String::new();
    let is_boiler = info.description.contains("Boiler");
    fs.push_str(if is_boiler { "size[9,9]" } else { "size[9,8]" });
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
    fs.push_str(&format!("label[0,0.5;Fluid: {}]", fluid_type_text(fluid)));
    fs.push_str(&format!(
        "label[0,0.9;Level: {}% ({}/{})]",
        pct, volume, capacity
    ));
    // Gauge: an integer percent label plus a smooth float fill across the track.
    fs.push_str("box[0,1.2;8,0.3;#334455]");
    let fraction = if capacity > 0 {
        f64::from(volume.min(capacity)) / f64::from(capacity)
    } else {
        0.0
    };
    if fraction > 0.0 {
        fs.push_str(&format!(
            "box[0,1.2;{},0.3;#44ccff]",
            progress_fill_width(fraction)
        ));
    }

    if is_boiler && info.inventory_input_size > 0 {
        // Boiler: fuel slot (coal — consumption wired in phase 6, see the
        // known pitfalls of the 4b plan).
        let (fw, fh) = grid_dims(info.inventory_input_size);
        fs.push_str("label[0,1.8;Fuel:]");
        fs.push_str(&format!("list[nodemeta:{};input;0,2.1;{},{};]", p, fw, fh));
        fs.push_str("label[0,3.4;Inventory:]");
        fs.push_str("list[current_player;main;0,3.7;8,4;]");
    } else {
        fs.push_str("label[0,1.8;Inventory:]");
        fs.push_str("list[current_player;main;0,2.1;8,4;]");
    }

    fs
}

/// Formspec of a simple container (chest): input/output lists of the node
/// metadata + player inventory. No Rust simulation.
fn build_container_formspec(info: &NodeFactuantiInfo, pos: BlockPos) -> String {
    let p = pos_str(pos);

    let mut fs = String::new();
    fs.push_str("size[9,9]");
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));

    let mut y = 0.5f32;
    if info.inventory_input_size > 0 {
        let (w, h) = grid_dims(info.inventory_input_size);
        fs.push_str("label[0,");
        fs.push_str(&y.to_string());
        fs.push_str(";Input:]");
        fs.push_str(&format!(
            "list[nodemeta:{};input;0,{};{},{};]",
            p,
            y + 0.3,
            w,
            h
        ));
        y += 0.3 + h as f32 + 0.6;
    }
    if info.inventory_output_size > 0 {
        let (w, h) = grid_dims(info.inventory_output_size);
        fs.push_str("label[0,");
        fs.push_str(&y.to_string());
        fs.push_str(";Output:]");
        fs.push_str(&format!(
            "list[nodemeta:{};output;0,{};{},{};]",
            p,
            y + 0.3,
            w,
            h
        ));
        y += 0.3 + h as f32 + 0.6;
    }
    fs.push_str("label[0,");
    fs.push_str(&y.to_string());
    fs.push_str(";Inventory:]");
    fs.push_str(&format!("list[current_player;main;0,{};8,4;]", y + 0.3));

    fs
}

// Logistics configuration formspecs (phase 5b)

/// Item list for the configuration dropdowns: "None" then the registry
/// names (pretty: prefix removed, _ -> space). The dropdowns use index mode
/// (sent value = 1-based selection): 1 = None, k >= 2 maps through
/// ItemRegistry::dropdown_selection_to_id (sorted registry order).
fn item_dropdown_items() -> String {
    let registry = content::item_registry();
    let mut items = String::from("None");
    // F03 §4: iterate the real registry entries sorted by id — not a dense
    // `1..len` range, which showed empty gap entries and omitted every
    // sparse high id (raw ores, gangue, oil, rocket). Selection k>1 maps to
    // sorted_entries()[k-2] (see apply_logistics_config).
    for entry in registry.sorted_entries() {
        let pretty = entry
            .name
            .strip_prefix("factuanti:")
            .unwrap_or(entry.name)
            .replace('_', " ");
        items.push(',');
        items.push_str(&escape(&pretty));
    }
    items
}

/// Sorter configuration formspec: filtering mode, filter items (Block/Allow
/// List) and sort mapping (Sort By Type).
fn build_sorter_formspec(
    node: &crate::sim::LogisticsNode,
    pos: BlockPos,
    info: &NodeFactuantiInfo,
) -> String {
    use crate::sim::{LogisticsType, SorterMode};

    let _ = LogisticsType::Sorter;
    let p = pos_str(pos);
    let items = item_dropdown_items();

    let (mode, allowed, mapping) = match &node.sorter_config {
        Some(c) => (c.mode, c.allowed_items.clone(), c.output_mapping.clone()),
        None => (
            SorterMode::PassAll,
            Vec::new(),
            std::collections::HashMap::new(),
        ),
    };

    // Initial dropdown selection (1-based index): the same sorted-position
    // mapping the submit path uses (ItemRegistry::dropdown_index_of).
    let mode_init = mode as u8 + 1;
    let registry = content::item_registry();
    let filter_init = |k: usize| -> u32 {
        allowed
            .get(k)
            .and_then(|id| registry.dropdown_index_of(*id))
            .unwrap_or(1)
    };
    let out_init = |k: u8| -> u32 {
        mapping
            .iter()
            .find(|(_, out)| **out == k)
            .and_then(|(item, _)| registry.dropdown_index_of(*item))
            .unwrap_or(1)
    };

    let mut fs = String::new();
    fs.push_str("size[9,9]");
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
    fs.push_str("label[0,0.5;Mode:]");
    fs.push_str(&format!(
        "dropdown[0,0.8;4,0.5;sorter_mode;Pass All,Block List,Allow List,Sort By Type;{};true]",
        mode_init
    ));
    fs.push_str("label[0,1.6;Filter items (Block/Allow List):]");
    fs.push_str(&format!(
        "dropdown[0,1.9;4,0.5;filter0;{};{};true]",
        items,
        filter_init(0)
    ));
    fs.push_str(&format!(
        "dropdown[4.4,1.9;4,0.5;filter1;{};{};true]",
        items,
        filter_init(1)
    ));
    fs.push_str(&format!(
        "dropdown[0,2.5;4,0.5;filter2;{};{};true]",
        items,
        filter_init(2)
    ));
    fs.push_str(&format!(
        "dropdown[4.4,2.5;4,0.5;filter3;{};{};true]",
        items,
        filter_init(3)
    ));
    fs.push_str("label[0,3.4;Sort by type: out0=front out1=left out2=right]");
    fs.push_str(&format!(
        "dropdown[0,3.9;8,0.5;sort_out0;{};{};true]",
        items,
        out_init(0)
    ));
    fs.push_str(&format!(
        "dropdown[0,4.5;8,0.5;sort_out1;{};{};true]",
        items,
        out_init(1)
    ));
    fs.push_str(&format!(
        "dropdown[0,5.1;8,0.5;sort_out2;{};{};true]",
        items,
        out_init(2)
    ));
    fs.push_str("button[0,6.0;8,0.8;apply_config;Apply]");

    fs
}

/// Splitter configuration formspec: mode (round-robin / priority) and
/// output priorities (0 = high).
fn build_splitter_formspec(
    node: &crate::sim::LogisticsNode,
    pos: BlockPos,
    info: &NodeFactuantiInfo,
) -> String {
    use crate::sim::SplitterMode;

    let p = pos_str(pos);
    const PRIO_STEPS: [u8; 5] = [0, 64, 128, 192, 255];

    let (mode, priorities) = match &node.splitter_config {
        Some(c) => (c.mode, c.priorities),
        None => (SplitterMode::RoundRobin, [128u8; 4]),
    };

    let mode_init = mode as u8 + 1;
    let prio_init = |k: usize| -> u8 {
        PRIO_STEPS
            .iter()
            .position(|&s| s == priorities[k])
            .map(|i| i as u8 + 1)
            .unwrap_or(3)
    };

    let mut fs = String::new();
    fs.push_str("size[9,8]");
    fs.push_str(&format!("label[0,0;{} ({})]", escape(&info.description), p));
    fs.push_str("label[0,0.5;Mode:]");
    fs.push_str(&format!(
        "dropdown[0,0.8;4,0.5;splitter_mode;Round Robin,Priority;{};true]",
        mode_init
    ));
    fs.push_str("label[0,1.6;Output priorities (0 = high, 255 = low):]");
    for (k, y) in [(0usize, 1.9f32), (1, 2.5), (2, 3.1)] {
        fs.push_str(&format!(
            "dropdown[0,{};8,0.5;prio{};0,64,128,192,255;{};true]",
            y,
            k,
            prio_init(k)
        ));
    }
    fs.push_str("button[0,4.2;8,0.8;apply_config;Apply]");

    fs
}
// Tests (phase 5)

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::fluid::FluidNodeType;
    use crate::sim::power::PowerNodeType;
    use crate::sim::FactorySim;
    use crate::sim::ItemStack;

    fn bp(x: i16, y: i16, z: i16) -> BlockPos {
        BlockPos { x, y, z }
    }

    /// The smooth progress-bar fill: integer fractions trim to clean whole
    /// numbers, sub-integer fractions keep three decimals (continuous motion
    /// between refreshes), and out-of-range fractions clamp to the track ends.
    #[test]
    fn progress_fill_width_is_smooth_and_clamped() {
        assert_eq!(progress_fill_width(0.5), "4");
        assert_eq!(progress_fill_width(0.25), "2");
        assert_eq!(progress_fill_width(1.0), "8");
        assert_eq!(progress_fill_width(31.0 / 60.0), "4.133");
        assert_eq!(progress_fill_width(0.1), "0.8");
        // Clamped to the track ends.
        assert_eq!(progress_fill_width(1.5), "8");
        assert_eq!(progress_fill_width(-0.5), "0");
    }

    #[test]
    fn formspec_requires_formspec_node() {
        let sim = FactorySim::new(2);
        // Unknown node
        assert!(build_node_formspec(&sim, bp(0, 0, 0), "factuanti:unknown").is_none());
        // Node without formspec (ores, belts)
        assert!(build_node_formspec(&sim, bp(0, 0, 0), "factuanti:ore_iron").is_none());
        assert!(build_node_formspec(&sim, bp(0, 0, 0), "factuanti:belt_mk1").is_none());
        assert!(build_node_formspec(&sim, bp(0, 0, 0), "factuanti:pipe").is_none());
    }

    #[test]
    fn formspec_machine_content() {
        let mut sim = FactorySim::new(2);
        // F10: mechanics tests exercise unlocked content.
        sim.unlock_all_progression();
        let pos = bp(10, 5, -20);
        sim.add_machine(pos, MachineType::Furnace);
        // Power (generator at the machine position)
        sim.add_power_node(pos, PowerNodeType::Generator, 100, 0, 128, 0);
        sim.set_machine_recipe(pos, 0);
        sim.machine_put_input(
            pos,
            ItemStack {
                item_id: 10,
                count: 99,
                wear: 0,
            },
            0,
        );

        // 30 ticks -> 50% progress (60 cycle)
        for _ in 0..30 {
            sim.tick_blocking();
        }

        let fs = build_node_formspec(&sim, pos, "factuanti:furnace_mk1").unwrap();
        assert!(fs.contains("size["), "size: {}", fs);
        assert!(fs.contains("Furnace MK1 (10,5,-20)"), "title: {}", fs);
        assert!(fs.contains("State: Running"), "state: {}", fs);
        assert!(fs.contains("Progress: 50%"), "progress: {}", fs);
        assert!(fs.contains("Power: 50 EU/t"), "power: {}", fs);
        assert!(fs.contains("box[0,1.1;4,0.3;#44ff44]"), "50% bar: {}", fs);
        // nodemeta lists (native engine drag & drop) — the mk1 furnace is
        // a 1x1 machine: single-slot input and output grids.
        assert!(
            fs.contains("list[nodemeta:10,5,-20;input;0,1.9;1,1;]"),
            "input: {}",
            fs
        );
        assert!(
            fs.contains("list[nodemeta:10,5,-20;output;4.5,1.9;1,1;]"),
            "output: {}",
            fs
        );
        // Recipe textlist (names from the item registry)
        assert!(
            fs.contains("textlist[0,3.7;8,2;recipe_list;"),
            "textlist: {}",
            fs
        );
        assert!(
            fs.contains("factuanti:iron_ore -> factuanti:iron_ingot (20/min)"),
            "recipe: {}",
            fs
        );
        // Locked recipes are hidden; nothing carries the old marker.
        assert!(!fs.contains("[locked]"), "locked marker: {}", fs);
        assert!(
            fs.contains("button[0,6.0;8,0.8;set_recipe;Set Recipe]"),
            "button: {}",
            fs
        );
        // Player inventory
        assert!(
            fs.contains("list[current_player;main;0,7.5;8,4;]"),
            "player: {}",
            fs
        );
    }

    #[test]
    fn formspec_machine_hides_locked_recipes() {
        let mut sim = FactorySim::new(2);
        // No progression unlock: only the tier-0 furnace recipes show.
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Furnace);
        let fs = build_node_formspec(&sim, pos, "factuanti:furnace_mk1").unwrap();
        assert!(!fs.contains("[locked]"), "locked marker: {}", fs);
        assert!(!fs.contains("silver_ore"), "locked recipe shown: {}", fs);
    }

    #[test]
    fn formspec_machine_nopower_state() {
        let mut sim = FactorySim::new(2);
        sim.unlock_all_progression();
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Furnace);
        // A furnace that WANTS to run (recipe + input) with no power source
        // shows NoPower. An idle machine (no recipe) draws no demand at all
        // and shows Idle — see idle_machine_does_not_draw_grid_power in the
        // sim tests.
        let ore = sim.recipes.get(0).expect("recipe 0").inputs[0].item;
        assert!(sim.set_machine_recipe(pos, 0));
        sim.machine_put_input(
            pos,
            ItemStack {
                item_id: ore,
                count: 1,
                wear: 0,
            },
            0,
        );
        sim.tick_blocking();
        let fs = build_node_formspec(&sim, pos, "factuanti:furnace_mk1").unwrap();
        assert!(fs.contains("State: No Power!"), "state: {}", fs);
    }

    #[test]
    fn formspec_generator_shows_the_burn_rate() {
        let mut sim = FactorySim::new(2);
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Generator);
        // A 25 EU/tick deficit -> 500 J fuel consumed once per 20 ticks.
        sim.add_power_node(bp(1, 0, 0), PowerNodeType::Consumer, 0, 25, 128, 0);
        sim.machine_put_input(
            pos,
            ItemStack {
                item_id: 2, // purified coal (4 heat = 500 J)
                count: 1,
                wear: 0,
            },
            0,
        );
        // 10 ticks: the accumulator holds 250 of the coal's 500 J (no burn yet).
        for _ in 0..10 {
            sim.tick_blocking();
        }
        let fs = build_node_formspec(&sim, pos, "factuanti:generator_coal").unwrap();
        assert!(fs.contains("J — 1 per 20 ticks"), "burn rate: {}", fs);
        // The burn-progress bar tracks the accumulator: 250/500 J = 50% ->
        // width 4 of the 8-wide track.
        assert!(
            fs.contains("box[0,1.4;8,0.3;#334455]"),
            "burn bar track: {}",
            fs
        );
        assert!(
            fs.contains("box[0,1.4;4,0.3;#ffaa33]"),
            "burn bar fill 50%: {}",
            fs
        );
    }

    #[test]
    fn formspec_generator_burn_bar_idle_no_fill() {
        let mut sim = FactorySim::new(2);
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Generator);
        // No consumer -> no deficit -> production 0 -> the burn bar shows no
        // fill even though the slot holds fuel: the bar reflects the current
        // consumption, which is zero while the generator is idle.
        sim.machine_put_input(
            pos,
            ItemStack {
                item_id: 2,
                count: 5,
                wear: 0,
            },
            0,
        );
        sim.tick_blocking();
        let fs = build_node_formspec(&sim, pos, "factuanti:generator_coal").unwrap();
        assert!(
            fs.contains("box[0,1.4;8,0.3;#334455]"),
            "burn bar track still present: {}",
            fs
        );
        assert!(
            !fs.contains("#ffaa33"),
            "idle generator shows no burn fill: {}",
            fs
        );
    }

    #[test]
    fn formspec_generator() {
        let mut sim = FactorySim::new(2);
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Generator);
        // A consumer on the network: the demand-gated burn only fires while
        // the grid is in deficit.
        sim.add_power_node(bp(1, 0, 0), PowerNodeType::Consumer, 0, 100, 128, 0);
        // F05/6.4: production is fuel-driven (starts at zero). Fuel it with
        // coal and tick so the formspec shows the actual produced output.
        sim.machine_put_input(
            pos,
            ItemStack {
                item_id: 2, // purified coal (4 heat -> 100 EU/tick)
                count: 10,
                wear: 0,
            },
            0,
        );
        sim.tick_blocking();
        let fs = build_node_formspec(&sim, pos, "factuanti:generator_coal").unwrap();
        assert!(fs.contains("Coal Generator (0,0,0)"), "title: {}", fs);
        assert!(fs.contains("Production: 100 EU/tick"), "production: {}", fs);
        assert!(fs.contains("Fuel:"), "fuel: {}", fs);
        assert!(
            fs.contains("list[nodemeta:0,0,0;input;0,1.8;1,1;]"),
            "slot: {}",
            fs
        );
        // No recipe or progress for a generator
        assert!(!fs.contains("textlist"), "recipe: {}", fs);
    }

    #[test]
    fn formspec_chest_container() {
        let sim = FactorySim::new(2);
        let pos = bp(3, 0, 3);
        let fs = build_node_formspec(&sim, pos, "factuanti:chest").unwrap();
        assert!(fs.contains("Factory Chest (3,0,3)"), "title: {}", fs);
        // Chest: 8+8 slots -> 4x2 grids
        assert!(
            fs.contains("list[nodemeta:3,0,3;input;0,0.8;4,2;]"),
            "input: {}",
            fs
        );
        assert!(fs.contains("list[nodemeta:3,0,3;output;"), "output: {}", fs);
        assert!(fs.contains("list[current_player;main;"), "player: {}", fs);
    }

    #[test]
    fn formspec_fluid_tank() {
        let mut sim = FactorySim::new(2);
        // Pump + tank: water spreads by equalisation
        sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Pump);
        sim.add_fluid_node(bp(1, 0, 0), FluidNodeType::Tank);
        for _ in 0..10 {
            sim.tick_blocking();
        }
        let fs = build_node_formspec(&sim, bp(1, 0, 0), "factuanti:tank").unwrap();
        assert!(fs.contains("Fluid Tank (1,0,0)"), "title: {}", fs);
        assert!(fs.contains("Fluid: Water"), "fluid: {}", fs);
        assert!(fs.contains("Level:"), "level: {}", fs);
        // No fuel slot for a tank
        assert!(!fs.contains("Fuel:"), "fuel: {}", fs);
    }

    #[test]
    fn formspec_boiler_has_fuel_slot() {
        let mut sim = FactorySim::new(2);
        sim.add_fluid_node(bp(0, 0, 0), FluidNodeType::Boiler);
        let fs = build_node_formspec(&sim, bp(0, 0, 0), "factuanti:boiler").unwrap();
        assert!(fs.contains("Steam Boiler (0,0,0)"), "title: {}", fs);
        assert!(fs.contains("Fuel:"), "fuel: {}", fs);
        assert!(fs.contains("list[nodemeta:0,0,0;input;"), "slot: {}", fs);
    }

    #[test]
    fn apply_recipe_index_mapping() {
        let mut sim = FactorySim::new(2);
        // F10: mechanics tests exercise unlocked content.
        sim.unlock_all_progression();
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Furnace);

        // Recipes available for a furnace: 0 (ore->ingot), 1 (ingot->plate)
        // Phase 6: the furnace has many recipes (0-6, 16, 19)
        assert!(sim.apply_recipe_index(pos, 0));
        assert_eq!(sim.get_machine(pos).unwrap().recipe_id, 0);
        assert!(sim.apply_recipe_index(pos, 1));
        assert_eq!(sim.get_machine(pos).unwrap().recipe_id, 1);
        assert!(sim.apply_recipe_index(pos, 2));
        assert_eq!(sim.get_machine(pos).unwrap().recipe_id, 2);
        // Index out of list
        assert!(!sim.apply_recipe_index(pos, 999));
        assert_eq!(sim.get_machine(pos).unwrap().recipe_id, 2);
        // Unknown machine
        assert!(!sim.apply_recipe_index(bp(9, 9, 9), 0));
    }

    #[test]
    fn seed_machine_inventories_replaces_state() {
        let mut sim = FactorySim::new(2);
        let pos = bp(0, 0, 0);
        sim.add_machine(pos, MachineType::Furnace);

        // Sync from the C++ view (node metadata)
        let input = [ItemStack {
            item_id: 1,
            count: 10,
            wear: 0,
        }];
        let output = [ItemStack {
            item_id: 2,
            count: 3,
            wear: 0,
        }];
        assert!(sim.seed_machine_inventories(pos, &input, &output));
        let m = sim.get_machine(pos).unwrap();
        assert_eq!(m.input[0].item_id, 1);
        assert_eq!(m.input[0].count, 10);
        assert_eq!(m.output[0].item_id, 2);
        assert_eq!(m.output[0].count, 3);
        // Slots beyond the provided slice: emptied
        assert!(m.input[1].is_empty());

        // Empty sync -> everything emptied
        assert!(sim.seed_machine_inventories(pos, &[], &[]));
        let m = sim.get_machine(pos).unwrap();
        assert!(m.input.iter().all(|s| s.is_empty()));
        assert!(m.output.iter().all(|s| s.is_empty()));

        // Unknown machine -> false
        assert!(!sim.seed_machine_inventories(bp(9, 9, 9), &input, &output));
    }

    #[test]
    fn formspec_escapes_special_chars() {
        // The title/description go through escape() — direct test
        assert_eq!(escape("a[b]c;d,e\\f"), "a\\[b\\]c\\;d\\,e\\\\f");
    }

    // === F10 tech-tree view (step 7): read-only progression formspec.

    #[test]
    fn tech_tree_formspec_fresh_world_is_locked() {
        let sim = FactorySim::new(2);
        let fs = build_tech_tree_formspec(&sim);
        // Fresh world: ceiling 0, every milestone pending.
        assert!(fs.contains("tech ceiling 0"), "ceiling: {}", fs);
        assert!(fs.contains("size["), "size: {}", fs);
        // All seven milestone names are listed.
        for name in [
            "Coal Discovery",
            "Steam Power",
            "Electrification",
            "Renewable Energy",
            "Advanced Electronics",
            "Nuclear Power",
            "Moon Shot",
        ] {
            assert!(fs.contains(name), "missing milestone {name}: {}", fs);
        }
        assert!(fs.contains("· Coal Discovery"), "M0 pending: {}", fs);
        assert!(
            !fs.contains('✓'),
            "no milestone is completed in a fresh world: {}",
            fs
        );
        // Each milestone states the tier it unlocks (M0=1 .. M5/M6=4).
        assert!(fs.contains("unlocks tier 1"), "M0 tier: {}", fs);
        assert!(fs.contains("unlocks tier 4"), "M5/M6 tier: {}", fs);
    }

    #[test]
    fn tech_tree_formspec_tracks_milestone_completion() {
        let mut sim = FactorySim::new(2);
        // Mine coal (base id 2) -> M0 DiscoverOre(2) -> ceiling 1.
        // check_milestones runs inside poll_deltas, so drain deltas after the
        // tick for the milestone to register.
        sim.note_ore_mined(2);
        sim.tick_blocking();
        let mut buffer = vec![crate::sim::delta::SimDelta::dummy(); 64];
        let _ = sim.poll_deltas(&mut buffer);
        let fs = build_tech_tree_formspec(&sim);
        assert!(fs.contains("tech ceiling 1"), "ceiling rose: {}", fs);
        assert!(fs.contains("✓ Coal Discovery"), "M0 completed: {}", fs);
        // Later milestones stay pending.
        assert!(fs.contains("· Steam Power"), "M1 still pending: {}", fs);
        assert!(fs.contains("· Moon Shot"), "M6 still pending: {}", fs);
    }

    #[test]
    fn tech_tree_formspec_is_read_only() {
        let sim = FactorySim::new(2);
        let fs = build_tech_tree_formspec(&sim);
        // A read-only view emits no mutating controls: no buttons, lists,
        // textlists, fields or dropdowns a client could submit progression
        // state through.
        for forbidden in ["button[", "list[", "textlist[", "field[", "dropdown["] {
            assert!(
                !fs.contains(forbidden),
                "read-only view must not contain {forbidden}: {}",
                fs
            );
        }
    }

    #[test]
    fn formspec_guide_styles_have_no_trailing_semicolon() {
        let sim = FactorySim::new(2);
        let fs = build_guide_formspec(&sim, "p").unwrap();
        // The client's style parser splits the element on ';' — a trailing
        // semicolon yields an empty token and a "Property missing value"
        // error (and the style is not applied). The exact strings below only
        // match when no trailing ';' is emitted.
        assert!(
            fs.contains("style[label;textcolor=#F2EDE4]"),
            "label style: {}",
            fs
        );
        assert!(
            fs.contains("style[button;textcolor=#FFFFFF;bgcolor=#4A5568]"),
            "button style: {}",
            fs
        );
    }

    /// Extracts the selected index of a dropdown field from a formspec
    /// string: `dropdown[...;field;items;selected;true]`.
    fn dropdown_selected_index(fs: &str, field: &str) -> u32 {
        let key = format!(";{field};");
        let start = fs.find(&key).expect("dropdown field present") + key.len();
        let rest = &fs[start..];
        let end = rest.find(";true]").expect("dropdown terminator");
        rest[..end]
            .rsplit(';')
            .next()
            .expect("selected index")
            .parse()
            .expect("numeric index")
    }

    /// T5: the sorter dropdown initial selection must use the same
    /// sorted-position mapping as the submit path. The old id-based init
    /// (`(id + 1) as u8`) corrupted the configuration on open + Apply and
    /// truncated ids >= 256.
    #[test]
    fn sorter_dropdown_init_matches_submit_mapping() {
        use crate::sim::{LogisticsType, SorterMode};

        let mut sim = FactorySim::new(2);
        let pos = bp(3, 0, 0);
        sim.add_logistics(pos, LogisticsType::Sorter, 0);
        // A sparse high id: its sorted position is NOT id + 1.
        let sparse_id = 200u16; // factuanti:raw_coal_impure
        sim.get_logistics_mut(pos)
            .unwrap()
            .set_sorter_filter(SorterMode::BlockList, vec![sparse_id]);

        let fs = build_node_formspec(&sim, pos, "factuanti:sorter").expect("sorter formspec");
        let init = dropdown_selected_index(&fs, "filter0");

        let registry = crate::content::item_registry();
        let sorted = registry.sorted_entries();
        let expected = sorted
            .iter()
            .position(|e| e.id == sparse_id)
            .map(|i| i as u32 + 2)
            .expect("item present in registry");
        assert_eq!(
            init, expected,
            "init selection must be the sorted-position index the submit path maps back"
        );

        // Round-trip through the submit mapping (sorted_entries()[n-2]).
        let back = sorted.get(init as usize - 2).map(|e| e.id);
        assert_eq!(back, Some(sparse_id));
    }
}
