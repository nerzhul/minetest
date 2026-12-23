// Player crafts (F06) — the survival acquisition path.
//
// Tier-1 stone bootstrap from the F06 guide. The player crafting grid is 3×3
// (9 slots) and Luanti's shapeless crafting matches PER SLOT: the
// CRAFT_HASH_TYPE_COUNT hash counts filled slots and CraftDefinitionShapeless
// strips per-entry counts (see src/craftdef.cpp). A "stone × N" craft is
// therefore N per-slot entries and N must be ≤ 9. The guide's generator_coal
// (×10) and purifier_mk1 (×12) exceed the grid and are capped at the grid
// maximum (×9); the counts are explicitly tunable balance values, not fixed
// registration evidence.
//
// Each craft is shapeless with a single input type (the bootstrap). Shaped /
// multi-input crafts extend the registration boundary when content needs them.

use crate::content::node_defs::node_registry;

/// Maximum number of input slots a shapeless craft can use (3×3 grid).
pub const MAX_CRAFT_INPUTS: u16 = 9;

/// A player craft definition (shapeless, single input type).
#[derive(Clone, Debug)]
pub struct CraftDef {
    /// Output item/node name.
    pub output: String,
    /// Output count (1 for the Tier-1 bootstrap).
    pub output_count: u16,
    /// Input item/node name (single type for the bootstrap).
    pub input: String,
    /// Number of input slots; each holds one `input` item. Must be ≤ 9.
    pub input_count: u16,
}

/// Build the approved Tier-1 craft set (stone bootstrap).
pub fn load_all_crafts() -> Vec<CraftDef> {
    // (output, input_count) — the input is stone for the whole bootstrap.
    const TIER1: [(&str, u16); 4] = [
        ("factuanti:furnace_mk1", 8),
        ("factuanti:chest", 8),
        // Guide values ×10 / ×12 are infeasible in the 3×3 grid; capped at
        // the grid maximum so the survival path stays reachable.
        ("factuanti:generator_coal", 9),
        ("factuanti:purifier_mk1", 9),
    ];
    TIER1
        .iter()
        .map(|&(output, count)| CraftDef {
            output: output.to_string(),
            output_count: 1,
            input: "factuanti:stone".to_string(),
            input_count: count,
        })
        .collect()
}

/// Validate every craft before any registration call: input and output must
/// resolve to a known node and the input count must fit the 3×3 grid. Returns
/// the first error found so invalid content never reaches the engine.
pub fn validate_crafts(crafts: &[CraftDef]) -> Result<(), String> {
    let registry = node_registry();
    for craft in crafts {
        if registry.get(&craft.input).is_none() {
            return Err(format!("craft input is not a known node: {}", craft.input));
        }
        if registry.get(&craft.output).is_none() {
            return Err(format!(
                "craft output is not a known node: {}",
                craft.output
            ));
        }
        if craft.input_count == 0 || craft.input_count > MAX_CRAFT_INPUTS {
            return Err(format!(
                "craft input count {} out of grid bounds (1..={})",
                craft.input_count, MAX_CRAFT_INPUTS
            ));
        }
        if craft.output_count == 0 {
            return Err(format!("craft output count is zero: {}", craft.output));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier1_crafts_validate() {
        let crafts = load_all_crafts();
        assert_eq!(crafts.len(), 4);
        validate_crafts(&crafts).expect("Tier-1 crafts must validate");
        for craft in &crafts {
            assert_eq!(craft.input, "factuanti:stone");
            assert!(craft.input_count >= 1);
            assert!(craft.input_count <= MAX_CRAFT_INPUTS);
            assert_eq!(craft.output_count, 1);
        }
    }

    #[test]
    fn validate_rejects_unknown_and_overbound() {
        let mut crafts = load_all_crafts();
        crafts[0].input = "factuanti:not_a_node".to_string();
        assert!(validate_crafts(&crafts).is_err());

        let mut crafts = load_all_crafts();
        crafts[0].output = "factuanti:not_a_node".to_string();
        assert!(validate_crafts(&crafts).is_err());

        let mut crafts = load_all_crafts();
        crafts[0].input_count = MAX_CRAFT_INPUTS + 1; // exceeds the 3×3 grid
        assert!(validate_crafts(&crafts).is_err());
    }
}
