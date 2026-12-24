// Ore deposit content and rules (F07 steps 1-3).
//
// This module is the single Rust authority for Factuanti ore deposits: the
// deposit definitions (mapgen + content), the deterministic purity draw, the
// raw-item mapping and the conservative manual-dig / drill-yield rules. The
// C++ side is reduced to a thin native-storage adapter: it registers the
// definitions with the stock OreManager, reads/writes the node metadata
// counter and applies the plans computed here.
//
// The deterministic purity hash below is a byte-for-byte port of the former
// C++ `computeOrePurity` (same constants, same deposit-index mixing). The
// ORE_DEPOSITS order is therefore part of the content ABI: changing it (or
// the hash) changes which grade an uninitialized deposit draws, so any future
// change must be deliberate and migration-aware.

/// One ore deposit definition (mapgen placement + content amounts).
#[derive(Clone, Copy, Debug)]
pub struct OreDepositDef {
    /// Exact node name, e.g. "factuanti:ore_coal".
    pub node_name: &'static str,
    /// Minimum generation Y (inclusive).
    pub y_min: i16,
    /// Maximum generation Y (inclusive).
    pub y_max: i16,
    /// OreScatter: a cluster appears with a 1-in-clust_scarcity chance per
    /// node.
    pub clust_scarcity: u32,
    /// OreScatter: number of ore nodes per cluster.
    pub clust_num_ores: i16,
    /// OreScatter: cluster edge length (clust_size^3 cube).
    pub clust_size: i16,
    /// Deposit units when freshly generated.
    pub initial_amount: u32,
    /// Draw weights of the four purity grades (impure/normal/rich/pure).
    pub purity_weights: [u8; 4],
}

/// The eight Factuanti deposits.
///
/// ORDER MATTERS: the deterministic purity hash mixes the deposit's index in
/// this table (ported exactly from the former C++ `ORE_DEPOSITS` array). Do
/// not reorder or insert without a deliberate migration.
pub const ORE_DEPOSITS: [OreDepositDef; 8] = [
    OreDepositDef {
        node_name: "factuanti:ore_coal",
        y_min: -200,
        y_max: -5,
        clust_scarcity: 384,
        clust_num_ores: 12,
        clust_size: 12,
        initial_amount: 5000,
        purity_weights: [40, 35, 20, 5],
    },
    OreDepositDef {
        node_name: "factuanti:ore_iron",
        y_min: -300,
        y_max: -10,
        clust_scarcity: 512,
        clust_num_ores: 10,
        clust_size: 10,
        initial_amount: 3000,
        purity_weights: [35, 40, 20, 5],
    },
    OreDepositDef {
        node_name: "factuanti:ore_copper",
        y_min: -300,
        y_max: -20,
        clust_scarcity: 640,
        clust_num_ores: 8,
        clust_size: 8,
        initial_amount: 1000,
        purity_weights: [35, 40, 20, 5],
    },
    OreDepositDef {
        node_name: "factuanti:ore_limestone",
        y_min: -150,
        y_max: -30,
        clust_scarcity: 512,
        clust_num_ores: 16,
        clust_size: 16,
        initial_amount: 1000,
        purity_weights: [30, 40, 25, 5],
    },
    OreDepositDef {
        node_name: "factuanti:ore_silica",
        y_min: -200,
        y_max: -40,
        clust_scarcity: 768,
        clust_num_ores: 6,
        clust_size: 6,
        initial_amount: 1000,
        purity_weights: [30, 40, 25, 5],
    },
    OreDepositDef {
        node_name: "factuanti:ore_silver",
        y_min: -500,
        y_max: -100,
        clust_scarcity: 1536,
        clust_num_ores: 5,
        clust_size: 5,
        initial_amount: 1000,
        purity_weights: [25, 35, 30, 10],
    },
    OreDepositDef {
        node_name: "factuanti:ore_gold",
        y_min: -800,
        y_max: -200,
        clust_scarcity: 3072,
        clust_num_ores: 4,
        clust_size: 4,
        initial_amount: 800,
        purity_weights: [20, 30, 35, 15],
    },
    OreDepositDef {
        node_name: "factuanti:ore_uranium",
        y_min: -1500,
        y_max: -500,
        clust_scarcity: 6144,
        clust_num_ores: 3,
        clust_size: 3,
        initial_amount: 500,
        purity_weights: [15, 30, 35, 20],
    },
];

/// Raw item base per ore node (the grade suffix is appended by
/// `raw_item_name`). Mirrors the former C++ `ORE_RAW_ITEMS`.
const ORE_RAW_ITEMS: [(&str, &str); 8] = [
    ("factuanti:ore_coal", "factuanti:raw_coal"),
    ("factuanti:ore_iron", "factuanti:raw_iron_ore"),
    ("factuanti:ore_copper", "factuanti:raw_copper_ore"),
    ("factuanti:ore_limestone", "factuanti:raw_limestone"),
    ("factuanti:ore_silica", "factuanti:raw_silica"),
    ("factuanti:ore_silver", "factuanti:raw_silver_ore"),
    ("factuanti:ore_gold", "factuanti:raw_gold_ore"),
    ("factuanti:ore_uranium", "factuanti:raw_uranium_ore"),
];

/// Find a deposit definition by exact node name, returning its index (the
/// purity hash mixes the index) and the definition.
pub fn find_ore_deposit(ore_name: &str) -> Option<(usize, &'static OreDepositDef)> {
    ORE_DEPOSITS
        .iter()
        .enumerate()
        .find(|(_, def)| def.node_name == ore_name)
}

/// True when the node name is a Factuanti ore deposit. Prefix check matching
/// the former C++ `isOreNodeName`: at least one character after the
/// "factuanti:ore_" prefix. Exact-name resolution (the F07 `OreIdentity`)
/// is a later step that also maps base and visual-stage nodes.
pub fn is_ore_node_name(name: &str) -> bool {
    const PREFIX: &str = "factuanti:ore_";
    name.len() > PREFIX.len() && name.starts_with(PREFIX)
}

/// splitmix64-style finalizer: spreads the low bits of the accumulated hash.
fn mix_finalize(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51AFD7ED558CCD);
    h ^= h >> 33;
    h
}

/// Deterministic deposit purity (25/50/75/100 %) from the world seed, the
/// node position and the ore type. Two generations of the same world produce
/// the same deposits — the server RNG must never be used here.
///
/// This is a byte-for-byte port of the former C++ `computeOrePurity` (same
/// constants, same deposit-index mixing, same u64 wrapping). Unknown ore
/// falls back to the normal grade (50).
pub fn compute_ore_purity(seed: u64, x: i16, y: i16, z: i16, ore_name: &str) -> u8 {
    let Some((index, def)) = find_ore_deposit(ore_name) else {
        return 50;
    };

    let mut h = seed;
    h = (h ^ (x as u32 as u64)).wrapping_mul(0x9E3779B97F4A7C15);
    h = (h ^ (y as u32 as u64)).wrapping_mul(0xBF58476D1CE4E5B9);
    h = (h ^ (z as u32 as u64)).wrapping_mul(0x94D049BB133111EB);
    h = (h ^ (index as u64)).wrapping_mul(0xD6E8FEB86659FD93);
    h = mix_finalize(h);

    let total: u32 = def.purity_weights.iter().map(|&w| w as u32).sum();
    if total == 0 {
        return 50;
    }
    let roll = (h % u64::from(total)) as u32;
    let mut accumulated = 0u32;
    for (grade, &weight) in def.purity_weights.iter().enumerate() {
        accumulated += u32::from(weight);
        if roll < accumulated {
            return (25 * (grade as u32 + 1)) as u8;
        }
    }
    50 // unreachable: weights always sum to more than zero
}

/// Raw item matching a deposit and its purity, e.g. "factuanti:ore_iron" +
/// 50 -> "factuanti:raw_iron_ore_normal". None when the ore is unknown.
pub fn raw_item_name(ore_name: &str, purity: u8) -> Option<String> {
    let grade = if purity >= 100 {
        "pure"
    } else if purity >= 75 {
        "rich"
    } else if purity >= 50 {
        "normal"
    } else {
        "impure"
    };

    ORE_RAW_ITEMS
        .iter()
        .find(|(node, _)| *node == ore_name)
        .map(|(_, base)| format!("{}_{}", base, grade))
}

/// Deposit units withdrawn by a single manual dig (tunable content constant).
pub const MANUAL_DIG_UNITS: i32 = 1;

/// Outcome of planning a conservative manual dig of an ore deposit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OreDigDecision {
    /// Not a deposit node; the caller keeps the default dig.
    NotAnOre,
    /// Decrement the counter and give the raw item.
    Extract,
    /// The full yield does not fit; refuse before mutation.
    RefuseInventoryFull,
    /// Counter at initialized zero (or no raw mapping); refuse before mutation.
    RefusedEmpty,
}

/// Pure plan for a manual dig. Never touches the map or the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OreDigPlan {
    pub decision: OreDigDecision,
    /// Raw grade item to give (Extract only).
    pub drop_name: Option<String>,
    /// Counter after the dig (Extract only).
    pub new_remaining: i32,
    /// `new_remaining == 0` -> the node becomes stone.
    pub exhausts: bool,
}

impl Default for OreDigPlan {
    fn default() -> Self {
        OreDigPlan {
            decision: OreDigDecision::NotAnOre,
            drop_name: None,
            new_remaining: 0,
            exhausts: false,
        }
    }
}

/// Plan a conservative manual dig. `remaining` is the current native
/// ore_remaining counter, `purity` the deposit grade (25/50/75/100) and
/// `inventory_fits` whether the player main inventory can accept the full
/// MANUAL_DIG_UNITS yield.
///
/// Conservation rule: refuse the whole dig before any mutation when the
/// complete yield does not fit. Never drop a leftover, never decrement first.
pub fn plan_manual_dig(
    remaining: i32,
    purity: u8,
    ore_name: &str,
    inventory_fits: bool,
) -> OreDigPlan {
    let mut plan = OreDigPlan::default();

    // Only deposit nodes use the conservative extraction path; every other
    // Factuanti node keeps the default remove-and-drop dig.
    if !is_ore_node_name(ore_name) {
        plan.decision = OreDigDecision::NotAnOre;
        return plan;
    }

    // An initialized-zero counter is exhausted. Absent metadata is handled by
    // the caller (it initializes the deposit before planning), so a
    // non-positive remaining here means "nothing left to extract".
    if remaining <= 0 {
        plan.decision = OreDigDecision::RefusedEmpty;
        return plan;
    }

    match raw_item_name(ore_name, purity) {
        Some(name) => plan.drop_name = Some(name),
        None => {
            // A deposit without a raw-item mapping (e.g. a future visual-stage
            // node) cannot yield anything: refuse without mutating rather than
            // guessing a drop.
            plan.decision = OreDigDecision::RefusedEmpty;
            return plan;
        }
    }

    if !inventory_fits {
        plan.decision = OreDigDecision::RefuseInventoryFull;
        return plan;
    }

    plan.decision = OreDigDecision::Extract;
    plan.new_remaining = remaining - MANUAL_DIG_UNITS;
    plan.exhausts = plan.new_remaining == 0;
    plan
}

/// Deposit units when freshly generated (for native metadata initialization).
/// None for an unknown ore.
pub fn initial_amount(ore_name: &str) -> Option<u32> {
    find_ore_deposit(ore_name).map(|(_, def)| def.initial_amount)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purity_is_deterministic_and_valid() {
        let pos = (100i16, -50i16, 200i16);
        let p1 = compute_ore_purity(12345, pos.0, pos.1, pos.2, "factuanti:ore_iron");
        let p2 = compute_ore_purity(12345, pos.0, pos.1, pos.2, "factuanti:ore_iron");
        assert_eq!(p1, p2, "same seed/position/ore must give the same grade");
        assert!(
            p1 == 25 || p1 == 50 || p1 == 75 || p1 == 100,
            "grade must be one of 25/50/75/100, got {}",
            p1
        );

        // The hash must not be constant: at least one neighbouring position
        // draws a different grade.
        let mut any_different = false;
        for x in 0..64i16 {
            if compute_ore_purity(12345, x, pos.1, pos.2, "factuanti:ore_iron") != p1 {
                any_different = true;
                break;
            }
        }
        assert!(any_different, "the purity hash must vary with position");

        // Unknown ore falls back to the normal grade.
        assert_eq!(
            compute_ore_purity(1, pos.0, pos.1, pos.2, "factuanti:ore_unknown"),
            50
        );
    }

    #[test]
    fn purity_matches_known_answer() {
        // Known-answer vectors extracted from the former C++ `computeOrePurity`
        // (the ground truth before the Rust migration). These guard against an
        // accidental change to the hash constants or the deposit-index mixing,
        // which would silently re-grade existing deposits.
        let cases: [(u64, i16, i16, i16, &str, u8); 4] = [
            (12345, 100, -50, 200, "factuanti:ore_iron", 25),
            (0, 0, 0, 0, "factuanti:ore_coal", 25),
            (999, -1500, 7, 3000, "factuanti:ore_uranium", 25),
            (42, 12, -34, 56, "factuanti:ore_gold", 75),
        ];
        for (seed, x, y, z, ore, expected) in cases {
            assert_eq!(
                compute_ore_purity(seed, x, y, z, ore),
                expected,
                "purity mismatch for {} seed={} pos=({},{},{})",
                ore,
                seed,
                x,
                y,
                z
            );
        }
    }

    #[test]
    fn purity_spans_every_grade_across_positions() {
        // A faithful hash + weight table must reach all four grades for a
        // deposit swept across many positions. This catches a hash that
        // collapses to a single grade (which the determinism test alone would
        // not). Coal weights {40,35,20,5} favour impure but still reach pure.
        let mut seen = [false; 4];
        for x in 0..4000i16 {
            let p = compute_ore_purity(7777, x, -5, 300, "factuanti:ore_coal");
            assert!(p == 25 || p == 50 || p == 75 || p == 100);
            let grade = (p / 25) as usize - 1;
            seen[grade] = true;
        }
        assert!(
            seen.iter().all(|&s| s),
            "expected all four purity grades across positions, got {:?}",
            seen
        );
    }

    #[test]
    fn raw_item_name_maps_every_grade() {
        assert_eq!(
            raw_item_name("factuanti:ore_iron", 50),
            Some("factuanti:raw_iron_ore_normal".to_string())
        );
        assert_eq!(
            raw_item_name("factuanti:ore_iron", 100),
            Some("factuanti:raw_iron_ore_pure".to_string())
        );
        assert_eq!(
            raw_item_name("factuanti:ore_iron", 75),
            Some("factuanti:raw_iron_ore_rich".to_string())
        );
        assert_eq!(
            raw_item_name("factuanti:ore_coal", 25),
            Some("factuanti:raw_coal_impure".to_string())
        );
        assert_eq!(
            raw_item_name("factuanti:ore_uranium", 75),
            Some("factuanti:raw_uranium_ore_rich".to_string())
        );
        assert_eq!(raw_item_name("factuanti:ore_unknown", 50), None);
    }

    #[test]
    fn is_ore_node_name_matches_prefix_rule() {
        assert!(is_ore_node_name("factuanti:ore_iron"));
        assert!(is_ore_node_name("factuanti:ore_coal"));
        assert!(!is_ore_node_name("factuanti:stone"));
        assert!(!is_ore_node_name("factuanti:ore_")); // prefix only, no suffix
        assert!(!is_ore_node_name(""));
    }

    #[test]
    fn plan_manual_dig_conservation_rules() {
        // Non-deposit node: default dig.
        assert_eq!(
            plan_manual_dig(100, 50, "factuanti:stone", true).decision,
            OreDigDecision::NotAnOre
        );

        // Initialized-zero counter: exhausted, refuse.
        let plan = plan_manual_dig(0, 50, "factuanti:ore_coal", true);
        assert_eq!(plan.decision, OreDigDecision::RefusedEmpty);
        assert!(!plan.exhausts);

        // Full yield does not fit: refuse before any mutation.
        let plan = plan_manual_dig(100, 50, "factuanti:ore_coal", false);
        assert_eq!(plan.decision, OreDigDecision::RefuseInventoryFull);
        assert_eq!(plan.new_remaining, 0);
        assert!(!plan.exhausts);

        // Partial extraction: one unit withdrawn, node kept, correct grade.
        let plan = plan_manual_dig(100, 75, "factuanti:ore_iron", true);
        assert_eq!(plan.decision, OreDigDecision::Extract);
        assert_eq!(plan.new_remaining, 99);
        assert!(!plan.exhausts);
        assert_eq!(
            plan.drop_name,
            Some("factuanti:raw_iron_ore_rich".to_string())
        );

        // Exhaustion: the last unit withdraws and the node becomes stone.
        let plan = plan_manual_dig(1, 100, "factuanti:ore_uranium", true);
        assert_eq!(plan.decision, OreDigDecision::Extract);
        assert_eq!(plan.new_remaining, 0);
        assert!(plan.exhausts);
        assert_eq!(
            plan.drop_name,
            Some("factuanti:raw_uranium_ore_pure".to_string())
        );

        // A deposit without a raw mapping is refused, not guessed.
        assert_eq!(
            plan_manual_dig(10, 50, "factuanti:ore_future", true).decision,
            OreDigDecision::RefusedEmpty
        );
    }

    #[test]
    fn manual_dig_units_is_one() {
        assert_eq!(MANUAL_DIG_UNITS, 1);
    }

    #[test]
    fn initial_amount_known_and_unknown() {
        assert_eq!(initial_amount("factuanti:ore_coal"), Some(5000));
        assert_eq!(initial_amount("factuanti:ore_uranium"), Some(500));
        assert_eq!(initial_amount("factuanti:ore_unknown"), None);
    }

    #[test]
    fn deposit_table_is_complete_and_ordered() {
        // The purity hash mixes the table index, so the order is content ABI.
        assert_eq!(ORE_DEPOSITS.len(), 8);
        let names: [&str; 8] = [
            "factuanti:ore_coal",
            "factuanti:ore_iron",
            "factuanti:ore_copper",
            "factuanti:ore_limestone",
            "factuanti:ore_silica",
            "factuanti:ore_silver",
            "factuanti:ore_gold",
            "factuanti:ore_uranium",
        ];
        for (i, def) in ORE_DEPOSITS.iter().enumerate() {
            assert_eq!(def.node_name, names[i]);
        }
    }

    #[test]
    fn pod_layout_matches_cpp_abi() {
        // The C++ mirrors of these PODs (ore_registration.h) carry matching
        // static_asserts; these sizes guard against a layout drift that would
        // silently misread fields across the FFI boundary.
        use crate::types::{OreDepositPod, OreDigPlanPod};
        assert_eq!(std::mem::size_of::<OreDepositPod>(), 32);
        assert_eq!(std::mem::size_of::<OreDigPlanPod>(), 12);
        assert_eq!(std::mem::align_of::<OreDepositPod>(), 8);
        assert_eq!(std::mem::align_of::<OreDigPlanPod>(), 4);
    }
}
