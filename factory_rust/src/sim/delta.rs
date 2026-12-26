// Deltas: state changes produced by the Rust simulation, to be applied on
// the C++ side to the map and inventories.

use super::machine::MachineState;
use super::BlockPos;

/// Delta type.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DeltaType {
    /// The machine changed state (Idle, Running, NoInput...).
    MachineStateChange = 0,
    /// The machine progress advanced.
    MachineProgress = 1,
    /// A production cycle completed: consume inputs, produce outputs.
    CycleComplete = 2,
    /// The node must change visually (e.g. furnace active/inactive).
    NodeChange = 3,
    /// An item must be added to a node inventory.
    InventoryPut = 4,
    /// An item must be removed from a node inventory.
    InventoryTake = 5,
    /// (Phase 3) Item positions on a belt, for client rendering.
    BeltVisualUpdate = 6,
    /// (Phase 4b) State change of a fluid node (type, level).
    FluidStateChange = 7,
    /// (Phase 4b) EU produced by turbines (logging / phase 6 integration).
    TurbinePowerOutput = 8,
    /// (Phase 6) Progression milestone reached — message to broadcast.
    MilestoneReached = 9,
    /// RESERVED (roadmap §6.7): MinerExtractRequest. Never assigned to
    /// another delta type — F07 drill extraction rides the drained-batch
    /// hint channel instead.
    #[doc(hidden)]
    MinerExtractRequestReserved = 10,
    /// (F04 step 11 / roadmap §6.7 reserved slot 11) A typed transfer intent:
    /// the worker resolved a transfer whose native side (machine input/output
    /// list or chest list) must be validated and applied inside the drained
    /// batch. The delta is hint-only — the C++ adapter collects it as an
    /// `OP_KIND_TRANSFER` batch op; it never applies the move natively.
    TransferIntent = 11,
    /// F05 (B1): a coal-generator energy burn. The generator consumed fuel from
    /// its input inventory this tick (mirror projection); the delta is
    /// hint-only — the C++ adapter collects it as an `OP_KIND_ENERGY_BURN`
    /// batch op and the drained batch owns the authoritative native fuel
    /// decrement (field-scoped, CAS-revalidated, journaled once). The worker
    /// never mutates the native store; the ~2 Hz native→mirror sync alone
    /// would otherwise roll the burn back (infinite fuel).
    EnergyBurn = 12,
}

/// Delta payload. POD union.
///
/// NOTE (C++ ABI): only the active field is read — the other union fields
/// are unsafe reads on the C++ side (see factory_bridge.h).
/// Sentinel for an unassigned transfer intent id: the worker collects hints
/// OUTSIDE the locks and never allocates, so every worker-built intent carries
/// this sentinel; the drained batch allocates the monotonic u64 id from the
/// session allocation high-water under the Rust lock (roadmap §6.4). An
/// explicit (non-sentinel) id is validated by the batch: at/above the
/// allocation high-water → invalid (4); below the completed high-water or
/// repeated in the batch → duplicate (6).
pub const TRANSFER_INTENT_UNASSIGNED: u64 = u64::MAX;

/// The typed transfer intent payload (F04 step 11 / roadmap §6.4). One logical
/// move of `count` items of `item_id` from the source endpoint to the
/// destination endpoint. `from_list`/`to_list` select the native list
/// (0 = "input", 1 = "output"); slots use -1 = first fitting slot and >= 0 =
/// exact slot (out-of-range is invalid). For Rust-only endpoints (belt items,
/// logistics buffers) the list/slot fields are ignored — only the native side
/// (machine input/output list, chest list) is validated and written by the
/// batch; the Rust-only side is reconciled through the batch Rust delta.
/// C++ mirror: `TransferIntentPayloadPod` (factory_bridge.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TransferIntentPayload {
    /// Session allocation sentinel (`TRANSFER_INTENT_UNASSIGNED`) or an
    /// explicit intent id.
    pub intent_id: u64,
    /// Source endpoint position (a machine owning the native source list, or
    /// a belt/logistics node whose Rust state holds the item).
    pub from_x: i16,
    pub from_y: i16,
    pub from_z: i16,
    /// Destination endpoint position (a machine/chest owning the native
    /// destination list, or a belt/logistics node).
    pub to_x: i16,
    pub to_y: i16,
    pub to_z: i16,
    pub item_id: u16,
    pub count: u16,
    /// 0 = "input", 1 = "output" (native list selector; ignored for Rust-only
    /// endpoints).
    pub from_list: u8,
    pub to_list: u8,
    /// -1 = first fitting slot, >= 0 = exact slot (out-of-range invalid).
    pub from_slot: i16,
    pub to_slot: i16,
    pub _pad: u16,
}

/// The typed energy-burn hint payload (F05/B1). One logical burn of `count`
/// items of `item_id` from the `slot` of the generator's native "input"
/// list. The drained batch validates the native slot against its preimage
/// (native-wins) and owns the authoritative decrement + journal record; the
/// hint itself never mutates the native store. C++ mirror:
/// `EnergyBurnPayloadPod` (factory_bridge.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EnergyBurnPayload {
    pub item_id: u16,
    pub count: u16,
    /// The source slot of the generator's "input" list (>= 0).
    pub slot: i16,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union DeltaPayload {
    pub state_change: StateChangePayload,
    pub progress: ProgressPayload,
    pub cycle: CyclePayload,
    pub node_change: NodeChangePayload,
    pub inventory: InventoryPayload,
    pub belt_visual: BeltVisualPayload,
    pub fluid_state: FluidStatePayload,
    pub turbine_power: TurbinePowerPayload,
    pub milestone: MilestonePayload,
    pub transfer: TransferIntentPayload,
    pub energy_burn: EnergyBurnPayload,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StateChangePayload {
    pub new_state: MachineState,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ProgressPayload {
    pub new_progress: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CyclePayload {
    // Phase 6b: bounded inputs/outputs (purification: concentrate + gangue
    // in the same cycle). F11: expanded to 4 inputs / 4 outputs so multi-input
    // chains (solar: glass + silver + copper) fit the fixed FFI boundary.
    // item 0 / count 0 = unused slot. C++ mirror: CyclePayloadPod
    // (factory_bridge.h) — size static_assert in test_factuanti.cpp.
    pub input_item_0: u16,
    pub input_count_0: u16,
    pub input_item_1: u16,
    pub input_count_1: u16,
    pub input_item_2: u16,
    pub input_count_2: u16,
    pub input_item_3: u16,
    pub input_count_3: u16,
    pub output_item_0: u16,
    pub output_count_0: u16,
    pub output_item_1: u16,
    pub output_count_1: u16,
    pub output_item_2: u16,
    pub output_count_2: u16,
    pub output_item_3: u16,
    pub output_count_3: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NodeChangePayload {
    /// Name of the new node (pointer to a C string, owned by Rust).
    pub new_node_name: *const std::os::raw::c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct InventoryPayload {
    pub item_id: u16,
    pub count: u16,
    /// 0 = input, 1 = output.
    pub inventory_type: u8,
    pub slot: u8,
}

// Phase 3: belts

/// Belt direction. param2 convention (CPT2_FACEDIR):
/// 0=North(-Z), 1=East(+X), 2=South(+Z), 3=West(-X), 4=Up(+Y), 5=Down(-Y).
/// NOTE: texture/param2 visual alignment is cosmetic (phase 4); here only
/// the offset/target_pos coherence matters for transport.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BeltDirection {
    North = 0,
    East = 1,
    South = 2,
    West = 3,
    Up = 4,
    Down = 5,
}

/// An item on a belt.
#[derive(Clone, Copy, Debug)]
pub struct BeltItem {
    pub item_id: u16,
    pub count: u16,
    /// Position along the belt: 0 (input) to 255 (output).
    pub progress: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BeltVisualPayload {
    /// Number of items on the belt (0-4).
    pub item_count: u8,
    /// item_id of the first item (for the texture — phase 4).
    pub first_item_id: u16,
}

// Phase 4b: fluids

/// Payload of a fluid node state change.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FluidStatePayload {
    /// Fluid type (0=None, 1=Water, 2=Steam, 3=CrudeOil, 4=Fuel).
    pub fluid_type: u8,
    /// Fill level (0-100).
    pub fill_percent: u8,
}

/// Payload of a turbine's EU production.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TurbinePowerPayload {
    /// EU produced this tick (all turbines combined).
    pub eu_produced: u32,
}

/// Payload of a reached milestone (phase 6).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MilestonePayload {
    pub milestone_id: u8,
    /// Message to broadcast to players (static Rust string — valid
    /// forever; the C++ copies it immediately).
    pub message: *const std::os::raw::c_char,
}

/// A simulation delta.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SimDelta {
    pub delta_type: DeltaType,
    pub pos: BlockPos,
    pub payload: DeltaPayload,
}

// SAFETY (documented invariant): pointer payloads (NodeChange) are never
// built inside rayon tasks — they only produce POD payloads
// (state/progress/cycle/inventory/belt). If a task ever must produce a
// NodeChange, the pointer must target a static allocation (leaked/static),
// never thread-local memory. Transport via SegQueue between pool and main
// threads respects this invariant.
unsafe impl Send for SimDelta {}

impl SimDelta {
    /// Initialized delta (state_change payload) — useful for allocating
    /// test/FFI buffers without UB (unions have no Default).
    pub fn dummy() -> Self {
        Self {
            delta_type: DeltaType::MachineStateChange,
            pos: BlockPos { x: 0, y: 0, z: 0 },
            payload: DeltaPayload {
                state_change: StateChangePayload {
                    new_state: MachineState::Idle,
                },
            },
        }
    }

    pub fn machine_state(pos: BlockPos, new_state: MachineState) -> Self {
        Self {
            delta_type: DeltaType::MachineStateChange,
            pos,
            payload: DeltaPayload {
                state_change: StateChangePayload { new_state },
            },
        }
    }

    pub fn machine_progress(pos: BlockPos, new_progress: u32) -> Self {
        Self {
            delta_type: DeltaType::MachineProgress,
            pos,
            payload: DeltaPayload {
                progress: ProgressPayload { new_progress },
            },
        }
    }

    pub fn cycle_complete(
        pos: BlockPos,
        inputs: [(u16, u16); 4],
        outputs: [(u16, u16); 4],
    ) -> Self {
        Self {
            delta_type: DeltaType::CycleComplete,
            pos,
            payload: DeltaPayload {
                cycle: CyclePayload {
                    input_item_0: inputs[0].0,
                    input_count_0: inputs[0].1,
                    input_item_1: inputs[1].0,
                    input_count_1: inputs[1].1,
                    input_item_2: inputs[2].0,
                    input_count_2: inputs[2].1,
                    input_item_3: inputs[3].0,
                    input_count_3: inputs[3].1,
                    output_item_0: outputs[0].0,
                    output_count_0: outputs[0].1,
                    output_item_1: outputs[1].0,
                    output_count_1: outputs[1].1,
                    output_item_2: outputs[2].0,
                    output_count_2: outputs[2].1,
                    output_item_3: outputs[3].0,
                    output_count_3: outputs[3].1,
                },
            },
        }
    }

    pub fn inventory_put(
        pos: BlockPos,
        item_id: u16,
        count: u16,
        inventory_type: u8,
        slot: u8,
    ) -> Self {
        Self {
            delta_type: DeltaType::InventoryPut,
            pos,
            payload: DeltaPayload {
                inventory: InventoryPayload {
                    item_id,
                    count,
                    inventory_type,
                    slot,
                },
            },
        }
    }

    pub fn inventory_take(
        pos: BlockPos,
        item_id: u16,
        count: u16,
        inventory_type: u8,
        slot: u8,
    ) -> Self {
        Self {
            delta_type: DeltaType::InventoryTake,
            pos,
            payload: DeltaPayload {
                inventory: InventoryPayload {
                    item_id,
                    count,
                    inventory_type,
                    slot,
                },
            },
        }
    }

    pub fn belt_visual_update(pos: BlockPos, item_count: u8, first_item_id: u16) -> Self {
        Self {
            delta_type: DeltaType::BeltVisualUpdate,
            pos,
            payload: DeltaPayload {
                belt_visual: BeltVisualPayload {
                    item_count,
                    first_item_id,
                },
            },
        }
    }

    pub fn fluid_state_change(pos: BlockPos, fluid_type: u8, fill_percent: u8) -> Self {
        Self {
            delta_type: DeltaType::FluidStateChange,
            pos,
            payload: DeltaPayload {
                fluid_state: FluidStatePayload {
                    fluid_type,
                    fill_percent,
                },
            },
        }
    }

    pub fn turbine_power_output(pos: BlockPos, eu_produced: u32) -> Self {
        Self {
            delta_type: DeltaType::TurbinePowerOutput,
            pos,
            payload: DeltaPayload {
                turbine_power: TurbinePowerPayload { eu_produced },
            },
        }
    }

    pub fn milestone_reached(milestone_id: u8, message: *const std::os::raw::c_char) -> Self {
        Self {
            delta_type: DeltaType::MilestoneReached,
            pos: BlockPos { x: 0, y: 0, z: 0 }, // global message, no position
            payload: DeltaPayload {
                milestone: MilestonePayload {
                    milestone_id,
                    message,
                },
            },
        }
    }

    /// F04 step 11: a typed transfer intent. `pos` carries the SOURCE endpoint
    /// (the payload repeats both endpoints for the batch). The intent id is
    /// the allocation sentinel — the drained batch allocates the real id.
    #[allow(clippy::too_many_arguments)]
    pub fn transfer_intent(
        from: BlockPos,
        to: BlockPos,
        item_id: u16,
        count: u16,
        from_list: u8,
        to_list: u8,
        from_slot: i16,
        to_slot: i16,
    ) -> Self {
        Self {
            delta_type: DeltaType::TransferIntent,
            pos: from,
            payload: DeltaPayload {
                transfer: TransferIntentPayload {
                    intent_id: TRANSFER_INTENT_UNASSIGNED,
                    from_x: from.x,
                    from_y: from.y,
                    from_z: from.z,
                    to_x: to.x,
                    to_y: to.y,
                    to_z: to.z,
                    item_id,
                    count,
                    from_list,
                    to_list,
                    from_slot,
                    to_slot,
                    _pad: 0,
                },
            },
        }
    }

    /// F05/B1: a coal-generator energy-burn hint. `pos` is the generator; the
    /// payload names the native "input" slot, item and count to burn. The
    /// drained batch owns the authoritative native decrement (native-wins,
    /// field-scoped, journaled once); this hint never mutates the native
    /// store itself.
    pub fn energy_burn(pos: BlockPos, slot: i16, item_id: u16, count: u16) -> Self {
        Self {
            delta_type: DeltaType::EnergyBurn,
            pos,
            payload: DeltaPayload {
                energy_burn: EnergyBurnPayload {
                    item_id,
                    count,
                    slot,
                    _pad: 0,
                },
            },
        }
    }
}
