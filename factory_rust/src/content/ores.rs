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

/// DiscoverOre base resource item id per ore node — the canonical BASE
/// resource (never a raw grade or a visual stage), exactly the value the C++
/// node registration carries as `drop_item_id` for manual-dig discovery. The
/// drill batch records discovery through this same authority (guide 11a F07
/// step 8). Keyed by the same eight canonical node names as the tables above.
const ORE_BASE_RESOURCE_ITEMS: [(&str, u16); 8] = [
    ("factuanti:ore_coal", 2),
    ("factuanti:ore_iron", 10),
    ("factuanti:ore_copper", 11),
    ("factuanti:ore_limestone", 12),
    ("factuanti:ore_silica", 33),
    ("factuanti:ore_silver", 50),
    ("factuanti:ore_gold", 70),
    ("factuanti:ore_uranium", 80),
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

/// The deterministic first-use initialization candidate of a deposit (guide
/// 11a F07 step 3): the grade and capacity a freshly generated deposit takes,
/// derived from content + the world seed + the node position ONLY. The
/// candidate is attempt-local, non-authoritative and unpersisted — the locked
/// batch commits it atomically (identity + purity + max + remaining) on the
/// first approved extraction/inspection, and every refusal discards it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepositInitCandidate {
    /// The drawn grade (25/50/75/100), from `compute_ore_purity`.
    pub purity: u8,
    /// The capacity of a freshly generated deposit (the content
    /// `initial_amount`); `ore_remaining` starts at this value.
    pub max: u32,
}

/// Derive the first-use init candidate for the deposit `ore_name` at
/// (x, y, z) under `seed`. Deterministic: the same seed/position/ore always
/// yields the same candidate, so concurrent first users agree on the identity
/// they would commit. FAILS CLOSED: an unknown ore yields `None` (never a
/// guessed grade or capacity).
pub fn deposit_init_candidate(
    seed: u64,
    x: i16,
    y: i16,
    z: i16,
    ore_name: &str,
) -> Option<DepositInitCandidate> {
    let (_, def) = find_ore_deposit(ore_name)?;
    Some(DepositInitCandidate {
        purity: compute_ore_purity(seed, x, y, z, ore_name),
        max: def.initial_amount,
    })
}

/// Resolve a mined item id back to its ore deposit node name. The drill's
/// target item is the item the deposit under it yields (the C++
/// `updateMinerTarget` sets it from the node below): a raw grade variant for
/// an impure/normal/rich deposit, or the concentrate for a pure one. The
/// drained batch recovers the deposit identity from the miner target when the
/// native metadata is not yet initialized (first-use init, guide 11a F07 step
/// 3). FAILS CLOSED: an id that is neither a registered raw grade item
/// (`{raw_base}_{grade}`) nor a deposit's concentrate yields `None` — never a
/// guessed ore.
pub fn ore_node_from_raw_item(item_id: u16) -> Option<&'static str> {
    let name = crate::content::item_registry().id_to_name(item_id);
    if !name.is_empty() {
        // The raw item name is "{raw_item_base}_{grade}" (grade ∈ impure/
        // normal/rich/pure); match the ore whose raw_item_base is the exact
        // prefix.
        for (node, raw_base) in ORE_RAW_ITEMS.iter() {
            for grade in ["impure", "normal", "rich", "pure"] {
                if name == format!("{raw_base}_{grade}") {
                    return Some(node);
                }
            }
        }
    }
    // A pure deposit yields its concentrate (the canonical base resource)
    // directly, so the drill's target item can BE the concentrate. Map it back
    // so first-use init recovers the deposit identity from the miner target.
    for &(node, base_item) in ORE_BASE_RESOURCE_ITEMS.iter() {
        if base_item == item_id {
            return Some(node);
        }
    }
    None
}

/// Deposit units withdrawn by a single manual dig (tunable content constant).
pub const MANUAL_DIG_UNITS: i32 = 1;

/// Deposit units a drill withdraws per completed mining cycle (F07). The drill
/// produces one raw grade item of its target per base unit, exactly as a
/// manual dig produces one — the single drill/manual base-unit conversion the
/// guide's `OreYield` owns. Both count base units of the deposit counter.
pub const DRILL_YIELD_UNITS: u32 = 1;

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

// === F07 step 1: the single OreIdentity resolver =============================
//
// One fail-closed resolver for every Factuanti deposit node. Drilling, manual
// digging, purity, depletion, discovery, scanner queries and deposit
// presentation all resolve through `parse_ore_identity`; the former C++
// prefix check and the separate exact-name guesses are retired in favour of
// this single authority (guide 11a F07 §F07 step 1).
//
// Today only the eight canonical base deposits exist. F16 adds the approved
// visual-stage node names as explicit entries mapping to the same base
// identity; until then every resolved identity is `OreStage::Base`.

/// The visual stage of a deposit node. `Base` is the canonical generated ore;
/// F16 will add the approved discovery/visual stages (each maps back to its
/// canonical base + raw-item identity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OreStage {
    Base,
}

/// The resolved identity of a deposit node: its canonical base node, the raw
/// item base the grade suffix is appended to, the DiscoverOre base resource
/// item, and the visual stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OreIdentity {
    /// Canonical base deposit node, e.g. "factuanti:ore_iron".
    pub canonical_base_node: &'static str,
    /// Raw item base, e.g. "factuanti:raw_iron_ore" (the grade suffix is
    /// appended by the caller, exactly as before).
    pub raw_item_base: &'static str,
    /// The DiscoverOre canonical BASE resource item id (never a raw grade or
    /// a visual stage) — the value the drill batch and manual dig record
    /// discovery with (guide 11a F07 step 8).
    pub base_resource_item: u16,
    /// The visual stage this node represents.
    pub stage: OreStage,
}

/// Resolve a node name to its `OreIdentity`. FAILS CLOSED: an unknown name
/// (not a canonical base deposit, and — once F16 lands — not an approved
/// visual stage) yields `None`; callers must refuse rather than guess. This
/// is the single deposit-name authority replacing the prefix check.
pub fn parse_ore_identity(node_name: &str) -> Option<OreIdentity> {
    // A canonical base deposit: it must carry both a deposit definition (the
    // purity/magnitude data) and a raw-item base. Both tables are keyed by the
    // exact node name, so an unknown or partial name fails closed.
    let (_, def) = find_ore_deposit(node_name)?;
    let (_, raw_item_base) = ORE_RAW_ITEMS.iter().find(|(node, _)| *node == node_name)?;
    // The DiscoverOre base resource item is part of the same identity; a base
    // deposit without it would be a content bug, so it fails closed too.
    let (_, base_resource_item) = ORE_BASE_RESOURCE_ITEMS
        .iter()
        .find(|(node, _)| *node == node_name)?;
    Some(OreIdentity {
        canonical_base_node: def.node_name,
        raw_item_base,
        base_resource_item: *base_resource_item,
        stage: OreStage::Base,
    })
}

/// True when `node_name` resolves to a known deposit identity (base today,
/// visual stages once F16 lands). This replaces the former prefix check at
/// every call site that only needed "is this a deposit node".
pub fn is_ore_identity(node_name: &str) -> bool {
    parse_ore_identity(node_name).is_some()
}

/// Item a deposit yields at `purity`, e.g. "factuanti:ore_iron" + 50 ->
/// "factuanti:raw_iron_ore_normal". A pure deposit (100 %) yields its
/// concentrate directly ("factuanti:iron_ore") — the raw-pure grade is never
/// produced, so a pure deposit skips the purifier. None when the ore is
/// unknown. Resolves through the single `OreIdentity` authority.
pub fn raw_item_name(ore_name: &str, purity: u8) -> Option<String> {
    let identity = parse_ore_identity(ore_name)?;
    // Pure deposit: ready to use. The mined item is the concentrate (the
    // canonical base resource — the same item the purifier refines the lower
    // grades into), never a raw-pure grade.
    if purity >= 100 {
        let name = crate::content::item_registry().id_to_name(identity.base_resource_item);
        // Fail closed: a base resource without a registered name is a content
        // bug — never fall back to a guessed grade item.
        return if name.is_empty() {
            None
        } else {
            Some(name.to_string())
        };
    }
    let grade = if purity >= 75 {
        "rich"
    } else if purity >= 50 {
        "normal"
    } else {
        "impure"
    };
    Some(format!("{}_{}", identity.raw_item_base, grade))
}

// === F07 step 2: the native deposit counter state model ======================
//
// The native metadata is the finite-counter storage of record once a deposit
// is initialized. Its four required fields are `ore_type` (canonical base ore
// identity), `ore_purity` (25/50/75/100), `ore_max` and `ore_remaining`.
// `DepositAmount` is derived from the PRESENCE and VALIDITY of those fields:
//
//   - all required fields absent          -> Uninitialized (first inspection /
//                                            extraction initializes atomically);
//   - all present and valid               -> Initialized (native-wins counter);
//   - any partial, unknown, contradictory,
//     zero-max or remaining>max set       -> Invalid (corrupt: quarantine path,
//                                            never completed, clamped or
//                                            overwritten).
//
// Absence is NOT `remaining = 0`, and invalid present data is never treated as
// absent (guide 11a F07 §F07).

/// The initialization state of a native ore deposit counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepositAmount {
    /// All required fields absent: never initialized.
    Uninitialized,
    /// All required fields present and valid: the native counter is the
    /// storage of record.
    Initialized {
        /// Deposit grade (25/50/75/100).
        purity: u8,
        /// Capacity of the deposit when initialized.
        max: u32,
        /// Units still in the deposit (never greater than `max`).
        remaining: u32,
    },
    /// Partial, unknown, contradictory, zero-max or remaining>max: corrupt.
    /// The quarantine path owns this; it is never completed or clamped.
    Invalid,
}

/// Derive the `DepositAmount` from the four raw native metadata field values.
/// Each argument is the field's stored string, or `None` when the key is
/// absent from the node metadata. FAILS CLOSED: any partial set (some fields
/// present, some absent) or any present-but-invalid value (unknown `ore_type`,
/// purity outside 25/50/75/100, zero `ore_max`, or `ore_remaining` greater
/// than `ore_max`) yields `DepositAmount::Invalid` — never a guess, clamp or
/// completion.
pub fn deposit_amount_from_metadata(
    ore_type: Option<&str>,
    ore_purity: Option<&str>,
    ore_max: Option<&str>,
    ore_remaining: Option<&str>,
) -> DepositAmount {
    // All four absent: a genuinely uninitialized deposit.
    if ore_type.is_none() && ore_purity.is_none() && ore_max.is_none() && ore_remaining.is_none() {
        return DepositAmount::Uninitialized;
    }
    // Any field present requires ALL four present; a partial set is corrupt.
    let (Some(type_s), Some(purity_s), Some(max_s), Some(remaining_s)) =
        (ore_type, ore_purity, ore_max, ore_remaining)
    else {
        return DepositAmount::Invalid;
    };
    // ore_type must resolve through the single identity authority.
    if parse_ore_identity(type_s).is_none() {
        return DepositAmount::Invalid;
    }
    // Purity must be one of the four grades.
    let purity: u8 = match purity_s.parse() {
        Ok(v) if v == 25 || v == 50 || v == 75 || v == 100 => v,
        _ => return DepositAmount::Invalid,
    };
    // Max must be positive (a zero-max deposit is corrupt, not empty).
    let max: u32 = match max_s.parse() {
        Ok(v) if v > 0 => v,
        _ => return DepositAmount::Invalid,
    };
    // Remaining must be present, numeric and never exceed max.
    let remaining: u32 = match remaining_s.parse() {
        Ok(v) if v <= max => v,
        _ => return DepositAmount::Invalid,
    };
    DepositAmount::Initialized {
        purity,
        max,
        remaining,
    }
}

/// The depletion tier of an initialized deposit, used by presentation and by
/// the extraction rules to reason about how much is left. Derived with the
/// roadmap thresholds under `u64` arithmetic (guide 11a F07 step 2):
///
///   - `Full`   when `remaining * 100 > ore_max * 66`;
///   - `Medium` when above 33% and at most 66%;
///   - `Low`    when nonzero and at most 33%;
///   - `Stone`  at an initialized zero counter.
///
/// An `Uninitialized` deposit has no authoritative amount (and an `Invalid`
/// one is corrupt), so neither yields a tier — `deposit_depletion` returns
/// `None` for both. `Uninitialized` is never mistaken for `Stone`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepositDepletion {
    Full,
    Medium,
    Low,
    Stone,
}

/// The depletion tier of a deposit, or `None` when it has no authoritative
/// amount (uninitialized or corrupt). Pure rule: no native mutation.
pub fn deposit_depletion(amount: DepositAmount) -> Option<DepositDepletion> {
    let (max, remaining) = match amount {
        DepositAmount::Initialized { max, remaining, .. } => (max, remaining),
        DepositAmount::Uninitialized | DepositAmount::Invalid => return None,
    };
    if remaining == 0 {
        return Some(DepositDepletion::Stone);
    }
    // u64 arithmetic: remaining * 100 and max * 66/33 must not overflow for
    // the full u32 range of a native counter.
    let r = u64::from(remaining);
    let m = u64::from(max);
    if r * 100 > m * 66 {
        Some(DepositDepletion::Full)
    } else if r * 100 > m * 33 {
        Some(DepositDepletion::Medium)
    } else {
        Some(DepositDepletion::Low)
    }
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
    fn deposit_init_candidate_is_deterministic_and_content_bound() {
        // F07 step 3: the first-use candidate is deterministic (content + seed
        // + position only), so concurrent first users agree on what to commit.
        let pos = (100i16, -50i16, 200i16);
        let c1 = deposit_init_candidate(12345, pos.0, pos.1, pos.2, "factuanti:ore_iron")
            .expect("iron must resolve");
        let c2 = deposit_init_candidate(12345, pos.0, pos.1, pos.2, "factuanti:ore_iron")
            .expect("iron must resolve");
        assert_eq!(
            c1, c2,
            "same seed/position/ore must give the same candidate"
        );

        // max is the content initial_amount for that ore.
        assert_eq!(c1.max, 3000, "iron initial_amount is 3000");
        // purity is a valid grade matching compute_ore_purity.
        assert_eq!(
            c1.purity,
            compute_ore_purity(12345, pos.0, pos.1, pos.2, "factuanti:ore_iron")
        );
        assert!(matches!(c1.purity, 25 | 50 | 75 | 100));

        // Different positions may draw different grades (the hash varies).
        // Fail closed on an unknown ore (never a guessed grade/capacity).
        assert!(deposit_init_candidate(12345, 0, 0, 0, "factuanti:ore_unknown").is_none());
    }

    #[test]
    fn ore_node_from_raw_item_round_trips_every_grade() {
        // Every raw grade item resolves back to its ore deposit node; a
        // non-raw id (base resource, gap, unknown) fails closed.
        for (node, raw_base) in ORE_RAW_ITEMS.iter() {
            for grade in ["impure", "normal", "rich", "pure"] {
                let name = format!("{raw_base}_{grade}");
                let id = crate::content::item_registry().name_to_id(&name);
                assert_ne!(id, 0, "{name} must be a registered item");
                assert_eq!(
                    ore_node_from_raw_item(id),
                    Some(*node),
                    "{name} must resolve back to {node:?}"
                );
            }
        }
        // A base resource id (factuanti:iron_ore = 10) is a pure deposit's
        // concentrate: it maps back to its deposit (the drill targets the
        // concentrate for a pure one). Unknown ids fail closed.
        assert_eq!(ore_node_from_raw_item(10), Some("factuanti:ore_iron"));
        assert_eq!(ore_node_from_raw_item(0), None);
        assert_eq!(ore_node_from_raw_item(65535), None);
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
        // A pure deposit yields its concentrate directly (never raw-pure).
        assert_eq!(
            raw_item_name("factuanti:ore_iron", 100),
            Some("factuanti:iron_ore".to_string())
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
            raw_item_name("factuanti:ore_coal", 100),
            Some("factuanti:coal".to_string())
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

        // Exhaustion: the last unit withdraws and the node becomes stone. A
        // pure deposit drops its concentrate directly (never raw-pure).
        let plan = plan_manual_dig(1, 100, "factuanti:ore_uranium", true);
        assert_eq!(plan.decision, OreDigDecision::Extract);
        assert_eq!(plan.new_remaining, 0);
        assert!(plan.exhausts);
        assert_eq!(plan.drop_name, Some("factuanti:uranium_ore".to_string()));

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
    fn ore_identity_resolves_every_base_node() {
        // F07 step 1: every canonical base deposit resolves through the single
        // OreIdentity authority to its own base node, its raw-item base, its
        // DiscoverOre base resource item and the Base stage.
        let expected: [(&str, &str, u16); 8] = [
            ("factuanti:ore_coal", "factuanti:raw_coal", 2),
            ("factuanti:ore_iron", "factuanti:raw_iron_ore", 10),
            ("factuanti:ore_copper", "factuanti:raw_copper_ore", 11),
            ("factuanti:ore_limestone", "factuanti:raw_limestone", 12),
            ("factuanti:ore_silica", "factuanti:raw_silica", 33),
            ("factuanti:ore_silver", "factuanti:raw_silver_ore", 50),
            ("factuanti:ore_gold", "factuanti:raw_gold_ore", 70),
            ("factuanti:ore_uranium", "factuanti:raw_uranium_ore", 80),
        ];
        for (node, raw_base, base_item) in expected {
            let id = parse_ore_identity(node).unwrap_or_else(|| panic!("{} must resolve", node));
            assert_eq!(id.canonical_base_node, node);
            assert_eq!(id.raw_item_base, raw_base);
            // The DiscoverOre base resource id matches the C++ node
            // registration `drop_item_id` for the same ore (the manual-dig
            // discovery authority).
            assert_eq!(id.base_resource_item, base_item);
            assert_eq!(id.stage, OreStage::Base);
            assert!(is_ore_identity(node));
        }
    }

    #[test]
    fn ore_identity_fails_closed_on_unknown_names() {
        // The resolver is the single deposit-name authority: an unknown,
        // prefix-only or non-deposit name yields None (never a guess).
        assert!(parse_ore_identity("factuanti:ore_").is_none()); // prefix only
        assert!(parse_ore_identity("factuanti:ore_future").is_none()); // not a base
        assert!(parse_ore_identity("factuanti:stone").is_none());
        assert!(parse_ore_identity("").is_none());
        assert!(parse_ore_identity("default:stone").is_none());
        assert!(!is_ore_identity("factuanti:ore_unknown"));
        // A name that is a raw item, not a deposit node, is not an identity.
        assert!(parse_ore_identity("factuanti:raw_iron_ore").is_none());
    }

    #[test]
    fn ore_identity_is_consistent_with_legacy_prefix_check() {
        // For the eight base nodes the new exact resolver and the old prefix
        // check agree; the resolver is strictly tighter (it rejects names that
        // merely start with the prefix but are not real deposits).
        for (node, _) in [
            ("factuanti:ore_coal", ""),
            ("factuanti:ore_iron", ""),
            ("factuanti:ore_uranium", ""),
        ] {
            assert_eq!(is_ore_identity(node), is_ore_node_name(node));
        }
        // A prefix-shaped but unknown name: the old check said yes, the new
        // resolver correctly says no.
        assert!(is_ore_node_name("factuanti:ore_notreal"));
        assert!(!is_ore_identity("factuanti:ore_notreal"));
    }

    #[test]
    fn raw_item_name_routes_through_ore_identity() {
        // The raw-item mapping is unchanged, but now resolved via OreIdentity.
        assert_eq!(
            raw_item_name("factuanti:ore_iron", 50),
            Some("factuanti:raw_iron_ore_normal".to_string())
        );
        assert_eq!(raw_item_name("factuanti:ore_notreal", 50), None);
    }

    #[test]
    fn deposit_amount_all_absent_is_uninitialized() {
        // A genuinely uninitialized deposit: every required field absent.
        assert_eq!(
            deposit_amount_from_metadata(None, None, None, None),
            DepositAmount::Uninitialized
        );
    }

    #[test]
    fn deposit_amount_all_valid_is_initialized() {
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("50"),
                Some("3000"),
                Some("2500")
            ),
            DepositAmount::Initialized {
                purity: 50,
                max: 3000,
                remaining: 2500
            }
        );
        // Boundary: remaining == max (full) and remaining == 0 (initialized but
        // exhausted) are both valid Initialized states — 0 is NOT "absent".
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_coal"),
                Some("100"),
                Some("5000"),
                Some("5000")
            ),
            DepositAmount::Initialized {
                purity: 100,
                max: 5000,
                remaining: 5000
            }
        );
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_uranium"),
                Some("25"),
                Some("500"),
                Some("0")
            ),
            DepositAmount::Initialized {
                purity: 25,
                max: 500,
                remaining: 0
            }
        );
    }

    #[test]
    fn deposit_amount_partial_set_is_invalid() {
        // Any partial set (some present, some absent) is corrupt, never
        // completed or treated as absent.
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                None,
                Some("3000"),
                Some("10")
            ),
            DepositAmount::Invalid
        );
        assert_eq!(
            deposit_amount_from_metadata(None, Some("50"), Some("3000"), Some("10")),
            DepositAmount::Invalid
        );
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("50"),
                Some("3000"),
                None
            ),
            DepositAmount::Invalid
        );
    }

    #[test]
    fn deposit_amount_invalid_values_are_invalid() {
        // Unknown ore_type: does not resolve through the identity authority.
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_notreal"),
                Some("50"),
                Some("100"),
                Some("10")
            ),
            DepositAmount::Invalid
        );
        // Purity outside the four grades.
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("33"),
                Some("100"),
                Some("10")
            ),
            DepositAmount::Invalid
        );
        // Zero max is corrupt (not "empty").
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("50"),
                Some("0"),
                Some("0")
            ),
            DepositAmount::Invalid
        );
        // remaining > max is contradictory.
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("50"),
                Some("100"),
                Some("101")
            ),
            DepositAmount::Invalid
        );
        // Non-numeric values.
        assert_eq!(
            deposit_amount_from_metadata(
                Some("factuanti:ore_iron"),
                Some("fifty"),
                Some("100"),
                Some("10")
            ),
            DepositAmount::Invalid
        );
    }

    #[test]
    fn deposit_depletion_uninitialized_and_invalid_have_no_tier() {
        // An uninitialized deposit has no authoritative amount (never mistaken
        // for Stone); a corrupt one is not authoritative either.
        assert_eq!(deposit_depletion(DepositAmount::Uninitialized), None);
        assert_eq!(deposit_depletion(DepositAmount::Invalid), None);
    }

    #[test]
    fn deposit_depletion_thresholds_and_boundaries() {
        let tier = |max: u32, remaining: u32| {
            deposit_depletion(DepositAmount::Initialized {
                purity: 50,
                max,
                remaining,
            })
        };
        // Initialized zero is Stone (exhausted), not "low".
        assert_eq!(tier(100, 0), Some(DepositDepletion::Stone));
        // At most 33% -> Low. 33/100 == 33% exactly is still Low ("at most").
        assert_eq!(tier(100, 33), Some(DepositDepletion::Low));
        assert_eq!(tier(100, 1), Some(DepositDepletion::Low));
        // Above 33% and at most 66% -> Medium. 34/100 -> Medium; 66/100 ==
        // 66% exactly is still Medium ("at most 66%").
        assert_eq!(tier(100, 34), Some(DepositDepletion::Medium));
        assert_eq!(tier(100, 66), Some(DepositDepletion::Medium));
        // Above 66% -> Full. 67/100 -> Full.
        assert_eq!(tier(100, 67), Some(DepositDepletion::Full));
        assert_eq!(tier(100, 100), Some(DepositDepletion::Full));
    }

    #[test]
    fn deposit_depletion_uses_u64_arithmetic_without_overflow() {
        // A full-range native counter must not overflow the threshold math.
        // remaining == max (both u32::MAX) is Full: max*66 and remaining*100
        // are computed in u64.
        let full = deposit_depletion(DepositAmount::Initialized {
            purity: 100,
            max: u32::MAX,
            remaining: u32::MAX,
        });
        assert_eq!(full, Some(DepositDepletion::Full));
        // A tiny max with a large remaining still classifies without wrapping.
        let big = deposit_depletion(DepositAmount::Initialized {
            purity: 50,
            max: 1,
            remaining: u32::MAX,
        });
        assert_eq!(big, Some(DepositDepletion::Full));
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
