// Player crafts (F06 / 6.5) — the survival acquisition path.
//
// Crafts are shapeless. Luanti matches shapeless recipes PER SLOT: the
// CRAFT_HASH_TYPE_COUNT/item-names hash and CraftDefinitionShapeless::check
// require the number of filled grid slots to equal the recipe length exactly,
// matched as a multiset (see src/craftdef.cpp). A "(name, count)" input pair
// is therefore `count` per-slot entries, and the TOTAL across all pairs must
// fit the 3×3 player grid (≤ 9). The guide's Tier-1 generator_coal (×10) and
// purifier_mk1 (×12) exceed the grid and are capped at the maximum (×9); the
// counts are explicitly tunable balance values, not fixed registration
// evidence (F06 non-goal: "final balance").
//
// Multi-input shapeless crafts (more than one input type) extend the former
// single-input boundary: the C++ adapter expands every pair into per-slot
// recipe entries. Node-backed machines and plain items both resolve through
// the F03 unified item registry — never a second C++ name table.

use crate::content::item_registry;

/// Maximum total input slots a shapeless craft can use (3×3 grid).
pub const MAX_CRAFT_INPUTS: u16 = 9;

/// A player craft definition (shapeless, possibly multi-input).
#[derive(Clone, Debug)]
pub struct CraftDef {
    /// Output item/node name.
    pub output: String,
    /// Output count.
    pub output_count: u16,
    /// Input items as `(name, count)` pairs. Each pair consumes `count`
    /// per-slot entries; the sum across all pairs must be ≤ MAX_CRAFT_INPUTS.
    pub inputs: Vec<(String, u16)>,
}

/// Build one craft from a compact literal table entry.
fn craft(output: &str, output_count: u16, inputs: &[(&str, u16)]) -> CraftDef {
    CraftDef {
        output: output.to_string(),
        output_count,
        inputs: inputs
            .iter()
            .map(|&(name, count)| (name.to_string(), count))
            .collect(),
    }
}

/// Build the approved player-craft set: the Tier-1 stone bootstrap, the
/// component hand-crafts, and every progression machine (6.5). Inputs resolve
/// through the unified item registry; counts are tunable balance and each
/// craft fits the 3×3 grid.
pub fn load_all_crafts() -> Vec<CraftDef> {
    vec![
        // --- Tier-1 stone bootstrap (F06). Guide ×10/×12 capped at the grid. ---
        // The engine resolves shapeless recipes by LAST registration when two
        // recipes share an input multiset (CraftDefManager::getCraftResult
        // walks the hash collisions back-to-front at equal priority), so every
        // recipe needs a UNIQUE input multiset or the earlier one is
        // uncraftable. The guide's ×8/×8 and ×9/×9 pairs collided; the counts
        // below are tuned unique (chest is the simplest container, the
        // purifier sits on the first-ingot critical path, the generator stays
        // the grid-max power source).
        craft("factuanti:furnace_mk1", 1, &[("factuanti:stone", 8)]),
        craft("factuanti:chest", 1, &[("factuanti:stone", 4)]),
        craft("factuanti:generator_coal", 1, &[("factuanti:stone", 9)]),
        craft("factuanti:purifier_mk1", 1, &[("factuanti:stone", 6)]),
        // --- Forest & tools wave: the pickaxe progression. The wooden
        // pickaxe is the bootstrap tool (wood is hand-chopped from tree
        // trunks — no machine, no prior tool); it opens the ore gate (every
        // deposit requires a pickaxe). Stone/iron scale from the terrain and
        // smelting chains; unique input multisets (the engine resolves a
        // shapeless tie by last registration — see above). ---
        craft("factuanti:pickaxe_wood", 1, &[("factuanti:wood", 3)]),
        craft(
            "factuanti:pickaxe_stone",
            1,
            &[("factuanti:stone", 3), ("factuanti:wood", 2)],
        ),
        craft(
            "factuanti:pickaxe_iron",
            1,
            &[("factuanti:iron_ingot", 3), ("factuanti:wood", 2)],
        ),
        // --- Component hand-crafts (break the assembler<->electronics cycle:
        // gear/wire come from plates, never from a machine output). ---
        craft("factuanti:gear", 2, &[("factuanti:iron_plate", 1)]),
        craft("factuanti:wire", 2, &[("factuanti:copper_plate", 1)]),
        // --- Steam/iron era: tier-1 materials only, NO electronics. The first
        // assembler must be craftable before any circuit board exists. ---
        craft(
            "factuanti:miner_mk1",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 3),
                ("factuanti:copper_plate", 2),
            ],
        ),
        craft(
            "factuanti:belt_mk1",
            2,
            &[("factuanti:iron_plate", 1), ("factuanti:gear", 1)],
        ),
        craft(
            "factuanti:boiler",
            1,
            &[("factuanti:iron_plate", 4), ("factuanti:gear", 3)],
        ),
        craft(
            "factuanti:pump",
            1,
            &[
                ("factuanti:iron_plate", 2),
                ("factuanti:gear", 2),
                ("factuanti:copper_plate", 2),
            ],
        ),
        // Unique multiset: the hand-craft gear owns iron_plate×1; the pipe
        // costs two plates (same last-registered-wins ambiguity as the
        // Tier-1 pairs above).
        craft("factuanti:pipe", 2, &[("factuanti:iron_plate", 2)]),
        craft(
            "factuanti:steam_turbine",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 3),
                ("factuanti:steel_ingot", 2),
            ],
        ),
        craft(
            "factuanti:power_pole",
            1,
            &[("factuanti:iron_plate", 1), ("factuanti:wire", 3)],
        ),
        craft(
            "factuanti:tank",
            1,
            &[("factuanti:iron_plate", 4), ("factuanti:gear", 1)],
        ),
        // --- Electricity era: tier-2 materials. circuit_board/glass are
        // machine (assembler/furnace) outputs per F11, consumed here only. ---
        craft(
            "factuanti:electric_furnace",
            1,
            &[
                ("factuanti:iron_plate", 4),
                ("factuanti:gear", 2),
                ("factuanti:glass", 2),
            ],
        ),
        craft(
            "factuanti:assembler_mk1",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 3),
                ("factuanti:copper_plate", 2),
                ("factuanti:wire", 1),
            ],
        ),
        craft(
            "factuanti:mixer",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 3),
                ("factuanti:circuit_board", 2),
            ],
        ),
        craft(
            "factuanti:battery",
            1,
            &[
                ("factuanti:iron_plate", 2),
                ("factuanti:copper_plate", 5),
                ("factuanti:circuit_board", 1),
            ],
        ),
        // WP5-era collisions, fixed by giving each machine a distinguishing
        // ingredient (the engine hands a shared multiset to the LAST
        // registration only): the wind turbine swaps one gear for the wire
        // that ties its generator to the grid; the logistics trio shares a
        // base multiset (plate2+gear2+board1), the merger pays for its wider
        // housing with an extra plate, the splitter for its diverter
        // mechanism with an extra gear.
        craft(
            "factuanti:wind_turbine",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 2),
                ("factuanti:circuit_board", 2),
                ("factuanti:wire", 1),
            ],
        ),
        craft(
            "factuanti:sorter",
            1,
            &[
                ("factuanti:iron_plate", 2),
                ("factuanti:gear", 2),
                ("factuanti:circuit_board", 1),
            ],
        ),
        craft(
            "factuanti:merger",
            1,
            &[
                ("factuanti:iron_plate", 3),
                ("factuanti:gear", 2),
                ("factuanti:circuit_board", 1),
            ],
        ),
        craft(
            "factuanti:splitter",
            1,
            &[
                ("factuanti:iron_plate", 2),
                ("factuanti:gear", 3),
                ("factuanti:circuit_board", 1),
            ],
        ),
        // --- Oil/nuclear era: tier-3 materials (steel, processor). ---
        craft(
            "factuanti:refinery",
            1,
            &[
                ("factuanti:steel_ingot", 3),
                ("factuanti:copper_plate", 2),
                ("factuanti:circuit_board", 2),
                ("factuanti:processor", 1),
            ],
        ),
        craft(
            "factuanti:enricher",
            1,
            &[
                ("factuanti:steel_ingot", 3),
                ("factuanti:circuit_board", 3),
                ("factuanti:copper_plate", 2),
                ("factuanti:processor", 1),
            ],
        ),
    ]
}

/// Total input slots a craft consumes (the sum of its per-item counts).
fn input_slots(craft: &CraftDef) -> u32 {
    craft.inputs.iter().map(|&(_, count)| count as u32).sum()
}

/// Validate every craft before any registration call: input and output must
/// resolve through the F03 unified item registry (node-backed machines and
/// plain items alike), every count must be positive, the total must fit the
/// 3×3 grid, and no output may be registered twice. Returns the first error
/// so invalid content never reaches the engine.
pub fn validate_crafts(crafts: &[CraftDef]) -> Result<(), String> {
    let items = item_registry();
    let mut seen_outputs = std::collections::HashSet::new();
    for craft in crafts {
        if items.get_by_name(&craft.output).is_none() {
            return Err(format!(
                "craft output is not a known item/node: {}",
                craft.output
            ));
        }
        if craft.output_count == 0 {
            return Err(format!("craft output count is zero: {}", craft.output));
        }
        if craft.inputs.is_empty() {
            return Err(format!("craft '{}' has no inputs", craft.output));
        }
        for (name, count) in &craft.inputs {
            if items.get_by_name(name).is_none() {
                return Err(format!(
                    "craft input '{}' of '{}' is not a known item/node",
                    name, craft.output
                ));
            }
            if *count == 0 {
                return Err(format!(
                    "craft input '{}' of '{}' has a zero count",
                    name, craft.output
                ));
            }
        }
        let slots = input_slots(craft);
        if slots > MAX_CRAFT_INPUTS as u32 {
            return Err(format!(
                "craft '{}' needs {} input slots, exceeds the 3x3 grid ({})",
                craft.output, slots, MAX_CRAFT_INPUTS
            ));
        }
        if !seen_outputs.insert(craft.output.clone()) {
            return Err(format!("duplicate craft output: {}", craft.output));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tier1_bootstrap_is_stone_single_input() {
        let crafts = load_all_crafts();
        // The four bootstrap crafts are unchanged: single-input stone.
        for name in [
            "factuanti:furnace_mk1",
            "factuanti:chest",
            "factuanti:generator_coal",
            "factuanti:purifier_mk1",
        ] {
            let c = crafts.iter().find(|c| c.output == name).expect(name);
            assert_eq!(c.inputs.len(), 1, "{name} is single-input stone");
            assert_eq!(c.inputs[0].0, "factuanti:stone");
            assert!(c.inputs[0].1 >= 1 && c.inputs[0].1 <= MAX_CRAFT_INPUTS);
        }
    }

    #[test]
    fn all_crafts_have_unique_input_multisets() {
        // The engine resolves shapeless recipes by LAST registration when two
        // recipes share an input multiset (CraftDefManager::getCraftResult
        // walks the hash collisions back-to-front at equal priority), so an
        // ambiguous pair makes the earlier recipe uncraftable through the
        // craft grid. The whole table must own a unique multiset: the
        // early-game acquisition set AND the tier-2/tier-3 machines alike.
        let crafts = load_all_crafts();
        let mut seen: Vec<(Vec<(String, u16)>, String)> = Vec::new();
        for c in &crafts {
            let mut sig = c.inputs.clone();
            sig.sort();
            for (other_sig, other_name) in &seen {
                assert_ne!(
                    &sig, other_sig,
                    "{} collides with {other_name} (same input multiset)",
                    c.output
                );
            }
            seen.push((sig, c.output.clone()));
        }
    }

    #[test]
    fn all_crafts_validate_and_fit_the_grid() {
        let crafts = load_all_crafts();
        validate_crafts(&crafts).expect("the full craft set must validate");
        for c in &crafts {
            let slots = input_slots(c);
            assert!(
                slots >= 1 && slots <= MAX_CRAFT_INPUTS as u32,
                "{}: {} slots out of grid bounds",
                c.output,
                slots
            );
            assert!(c.output_count >= 1, "{}: zero output count", c.output);
        }
        // Every machine required by the progression is craftable.
        for machine in [
            "factuanti:miner_mk1",
            "factuanti:boiler",
            "factuanti:pump",
            "factuanti:pipe",
            "factuanti:steam_turbine",
            "factuanti:assembler_mk1",
            "factuanti:electric_furnace",
            "factuanti:mixer",
            "factuanti:refinery",
            "factuanti:enricher",
            "factuanti:battery",
            "factuanti:wind_turbine",
        ] {
            assert!(
                crafts.iter().any(|c| c.output == machine),
                "missing craft for progression machine {machine}"
            );
        }
    }

    #[test]
    fn validate_rejects_bad_content() {
        // Unknown output.
        let mut crafts = load_all_crafts();
        crafts[0].output = "factuanti:not_a_node".to_string();
        assert!(validate_crafts(&crafts).is_err());

        // Unknown input.
        let mut crafts = load_all_crafts();
        crafts[0].inputs[0].0 = "factuanti:not_a_node".to_string();
        assert!(validate_crafts(&crafts).is_err());

        // Over the 3x3 grid.
        let mut crafts = load_all_crafts();
        crafts.push(craft(
            "factuanti:tank",
            1,
            &[("factuanti:iron_plate", 10)], // duplicate output + over grid
        ));
        assert!(validate_crafts(&crafts).is_err());

        // Zero count.
        let mut crafts = load_all_crafts();
        crafts[0].inputs[0].1 = 0;
        assert!(validate_crafts(&crafts).is_err());

        // No inputs.
        let mut crafts = load_all_crafts();
        crafts[0].inputs.clear();
        assert!(validate_crafts(&crafts).is_err());

        // Duplicate output.
        let mut crafts = load_all_crafts();
        crafts.push(craft("factuanti:chest", 1, &[("factuanti:stone", 4)]));
        assert!(validate_crafts(&crafts).is_err());
    }

    /// The acquisition graph (player-craft outputs and the inputs that are
    /// themselves player-craft outputs) must be acyclic. Inputs that are not
    /// craft outputs (plates, glass, circuit boards, processors) are raw or
    /// machine-made leaves (F07/F11) and cannot close a player-craft cycle.
    #[test]
    fn acquisition_graph_has_no_circular_dependency() {
        let crafts = load_all_crafts();
        let craftable: HashSet<&str> = crafts.iter().map(|c| c.output.as_str()).collect();

        fn reaches_cycle(
            node: &str,
            craftable: &HashSet<&str>,
            crafts: &[CraftDef],
            visiting: &mut HashSet<String>,
            done: &mut HashSet<String>,
        ) -> bool {
            if done.contains(node) {
                return false;
            }
            if !visiting.insert(node.to_string()) {
                return true; // back edge -> cycle
            }
            if let Some(c) = crafts.iter().find(|c| c.output == node) {
                for (input, _) in &c.inputs {
                    if craftable.contains(input.as_str())
                        && reaches_cycle(input, craftable, crafts, visiting, done)
                    {
                        visiting.remove(node);
                        return true;
                    }
                }
            }
            visiting.remove(node);
            done.insert(node.to_string());
            false
        }

        let mut visiting = HashSet::new();
        let mut done = HashSet::new();
        for c in &crafts {
            assert!(
                !reaches_cycle(
                    c.output.as_str(),
                    &craftable,
                    &crafts,
                    &mut visiting,
                    &mut done
                ),
                "circular dependency in the acquisition graph at {}",
                c.output
            );
        }
    }

    /// The first assembler is the cycle-breaking linchpin: it must be built
    /// from tier-1 materials only. Electronic components (circuit board,
    /// processor, advanced circuit) are ASSEMBLER machine outputs (F11), so
    /// requiring any of them here would close an acquisition cycle.
    #[test]
    fn bootstrap_assembler_does_not_require_electronics() {
        let crafts = load_all_crafts();
        let assembler = crafts
            .iter()
            .find(|c| c.output == "factuanti:assembler_mk1")
            .expect("assembler_mk1 craft");
        let inputs: Vec<&str> = assembler.inputs.iter().map(|(n, _)| n.as_str()).collect();
        assert!(!inputs.contains(&"factuanti:circuit_board"));
        assert!(!inputs.contains(&"factuanti:processor"));
        assert!(!inputs.contains(&"factuanti:advanced_circuit"));
    }

    /// The C++ mirror (craft_registration.h CraftDefPod/CraftInputPod) carries
    /// matching static_asserts; this guards against a layout drift that would
    /// silently misread fields across the FFI boundary.
    #[test]
    fn craft_pod_layout() {
        use crate::types::{CraftDefPod, CraftInputPod};
        assert_eq!(std::mem::size_of::<CraftInputPod>(), 16);
        assert_eq!(std::mem::align_of::<CraftInputPod>(), 8);
        assert_eq!(std::mem::size_of::<CraftDefPod>(), 24);
        assert_eq!(std::mem::align_of::<CraftDefPod>(), 8);
    }
}
