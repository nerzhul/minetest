// Snapshot section codecs (F08 §4.3): the canonical encoding of the Rust-owned
// simulation state sections. Section 5 (progression) captures the F10
// progression state — completed milestone IDs plus the production/discovery/
// built counters. The unlock ceiling is DERIVED from the completed milestones
// (rule M1) and never stored as a second authority.
//
// Each section codec is self-contained (canonical bytes + bounded decode with
// count prevalidation); the snapshot payload (§4.3) directories them by
// (section_id, version, offset, length). Staged ahead of the snapshot writer
// that assembles them from a live `FactorySim`.

use super::{LeReader, LeWriter, PersistenceError};

/// Progression section format version (§4.3 section 5).
pub const PROGRESSION_SECTION_VERSION: u32 = 1;

/// Generous writer cap for the (small, trusted) progression section; the reader
/// enforces the tight per-element bounds that matter when parsing untrusted
/// bytes.
const PROGRESSION_CAP: usize = 64 * 1024;

/// Reject a count that cannot fit in the remaining buffer given a minimum
/// per-element size, before allocating.
fn prevalidate_count(
    count: usize,
    min_element_bytes: usize,
    remaining: usize,
) -> Result<(), PersistenceError> {
    if min_element_bytes == 0 {
        return Ok(());
    }
    if count > remaining / min_element_bytes {
        return Err(PersistenceError::BadCount);
    }
    Ok(())
}

/// One player's quest/feat state (guidance plan §6-bis section 8).
#[derive(Clone, Debug)]
pub struct QuestRecord {
    pub player: String,
    pub held: u16,
    /// `(quest_id, pushed counter)`, sorted by quest_id on encode.
    pub pushed: Vec<(u16, u32)>,
    /// Completed feat ids, sorted on encode.
    pub completed: Vec<u16>,
}

/// One machine's ownership record (guidance plan §6-ter section 9).
#[derive(Clone, Debug)]
pub struct MachineOwnerRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub owner: String,
    /// `MachineAccess` as u8 (0 All, 1 Read, 2 Private).
    pub access: u8,
}

/// Section 9: machine ownership + access (additive; no section-1 migration).
pub struct MachineOwnersSection {
    pub machines: Vec<MachineOwnerRecord>,
}

pub const MACHINE_OWNERS_SECTION_VERSION: u32 = 1;
const MACHINE_OWNERS_CAP: usize = 64 * 1024;

impl MachineOwnersSection {
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut machines = self.machines.clone();
        machines.sort_by_key(|m| (m.x, m.y, m.z));
        let mut w = LeWriter::new(MACHINE_OWNERS_CAP);
        w.write_u32(MACHINE_OWNERS_SECTION_VERSION)?;
        let count = |n: usize| -> Result<u32, PersistenceError> {
            u32::try_from(n).map_err(|_| PersistenceError::BadCount)
        };
        w.write_u32(count(machines.len())?)?;
        for m in &machines {
            w.write_i16(m.x)?;
            w.write_i16(m.y)?;
            w.write_i16(m.z)?;
            w.write_u32(count(m.owner.len())?)?;
            w.write_bytes(m.owner.as_bytes())?;
            w.write_u8(m.access)?;
        }
        Ok(w.into_inner())
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != MACHINE_OWNERS_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(count, 4, r.remaining())?;
        let mut machines = Vec::with_capacity(count);
        for _ in 0..count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let name_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(name_len, 1, r.remaining())?;
            let owner = String::from_utf8(r.read_bytes(name_len)?.to_vec())
                .map_err(|_| PersistenceError::BadString)?;
            let access = r.read_u8()?;
            machines.push(MachineOwnerRecord {
                x,
                y,
                z,
                owner,
                access,
            });
        }
        Ok(Self { machines })
    }
}

/// Section 8: per-player quest/feat state (the mini engine's durable part).
pub struct QuestsSection {
    pub quests: Vec<QuestRecord>,
}

pub const QUESTS_SECTION_VERSION: u32 = 1;
const QUESTS_CAP: usize = 64 * 1024;

impl QuestsSection {
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut quests = self.quests.clone();
        quests.sort_by(|a, b| a.player.cmp(&b.player));
        let mut w = LeWriter::new(QUESTS_CAP);
        w.write_u32(QUESTS_SECTION_VERSION)?;
        let count = |n: usize| -> Result<u32, PersistenceError> {
            u32::try_from(n).map_err(|_| PersistenceError::BadCount)
        };
        w.write_u32(count(quests.len())?)?;
        for q in &quests {
            w.write_u32(count(q.player.len())?)?;
            w.write_bytes(q.player.as_bytes())?;
            w.write_u16(q.held)?;
            let mut pushed = q.pushed.clone();
            pushed.sort_by_key(|&(id, _)| id);
            w.write_u32(count(pushed.len())?)?;
            for &(id, value) in &pushed {
                w.write_u16(id)?;
                w.write_u32(value)?;
            }
            let mut completed = q.completed.clone();
            completed.sort_unstable();
            w.write_u32(count(completed.len())?)?;
            for &id in &completed {
                w.write_u16(id)?;
            }
        }
        Ok(w.into_inner())
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != QUESTS_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let quest_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(quest_count, 2, r.remaining())?;
        let mut quests = Vec::with_capacity(quest_count);
        for _ in 0..quest_count {
            let name_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(name_len, 1, r.remaining())?;
            let name_bytes = r.read_bytes(name_len)?;
            let player =
                String::from_utf8(name_bytes.to_vec()).map_err(|_| PersistenceError::BadString)?;
            let held = r.read_u16()?;
            let pushed_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(pushed_count, 6, r.remaining())?;
            let mut pushed = Vec::with_capacity(pushed_count);
            for _ in 0..pushed_count {
                let id = r.read_u16()?;
                let value = r.read_u32()?;
                pushed.push((id, value));
            }
            let completed_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(completed_count, 2, r.remaining())?;
            let mut completed = Vec::with_capacity(completed_count);
            for _ in 0..completed_count {
                completed.push(r.read_u16()?);
            }
            quests.push(QuestRecord {
                player,
                held,
                pushed,
                completed,
            });
        }
        Ok(Self { quests })
    }
}

/// The F10 progression section (§4.3 section 5). Collections are sorted into a
/// canonical order on encode so the bytes (and any hash) are deterministic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgressionSection {
    pub completed_milestones: Vec<u8>,
    pub discovered_ores: Vec<u16>,
    pub built_machines: Vec<String>,
    /// `(item_id, total produced)`, sorted by item_id on encode.
    pub total_produced: Vec<(u16, u64)>,
    pub total_eu_produced: u64,
}

impl ProgressionSection {
    /// Encode the progression section (§4.3 section 5), little-endian, with all
    /// collections in canonical sorted order.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut milestones = self.completed_milestones.clone();
        milestones.sort_unstable();
        let mut ores = self.discovered_ores.clone();
        ores.sort_unstable();
        let mut machines = self.built_machines.clone();
        machines.sort();
        let mut produced = self.total_produced.clone();
        produced.sort_by_key(|&(id, _)| id);

        let mut w = LeWriter::new(PROGRESSION_CAP);
        w.write_u32(PROGRESSION_SECTION_VERSION)?;

        let count = |n: usize| -> Result<u32, PersistenceError> {
            u32::try_from(n).map_err(|_| PersistenceError::BadCount)
        };

        w.write_u32(count(milestones.len())?)?;
        for &m in &milestones {
            w.write_u8(m)?;
        }
        w.write_u32(count(ores.len())?)?;
        for &o in &ores {
            w.write_u16(o)?;
        }
        w.write_u32(count(machines.len())?)?;
        for m in &machines {
            w.write_u32(count(m.len())?)?;
            w.write_bytes(m.as_bytes())?;
        }
        w.write_u32(count(produced.len())?)?;
        for &(id, total) in &produced {
            w.write_u16(id)?;
            w.write_u64(total)?;
        }
        w.write_u64(self.total_eu_produced)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the progression section (§4.3 section 5). Each counted
    /// list is prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != PROGRESSION_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }

        let milestone_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(milestone_count, 1, r.remaining())?;
        let mut completed_milestones = Vec::with_capacity(milestone_count);
        for _ in 0..milestone_count {
            completed_milestones.push(r.read_u8()?);
        }

        let ore_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(ore_count, 2, r.remaining())?;
        let mut discovered_ores = Vec::with_capacity(ore_count);
        for _ in 0..ore_count {
            discovered_ores.push(r.read_u16()?);
        }

        let machine_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(machine_count, 4, r.remaining())?;
        let mut built_machines = Vec::with_capacity(machine_count);
        for _ in 0..machine_count {
            let len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let raw = r.read_vec(len)?;
            let name = String::from_utf8(raw).map_err(|_| PersistenceError::BadHeader)?;
            built_machines.push(name);
        }

        let produced_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        // Each entry: item_id u16 + count u64 = 10 bytes.
        prevalidate_count(produced_count, 10, r.remaining())?;
        let mut total_produced = Vec::with_capacity(produced_count);
        for _ in 0..produced_count {
            let id = r.read_u16()?;
            let total = r.read_u64()?;
            total_produced.push((id, total));
        }

        let total_eu_produced = r.read_u64()?;

        Ok(Self {
            completed_milestones,
            discovered_ores,
            built_machines,
            total_produced,
            total_eu_produced,
        })
    }
}

// === Machines section (§4.3 section 1) ======================================
//
// The persistent state of every machine, in canonical (position-sorted) order.
// Power state (`has_power`, `power_draw`) is transient — recomputed by the
// power grid solver (section 3) — so it is not persisted here. `MachineRecord`
// is the canonical wire form of a machine's durable fields; the live
// `FactorySim` `Machine` maps to/from it in the snapshot writer.

/// One inventory slot in canonical wire form. The machines section v2
/// (inventory-rust-authority amendment A1 / plan Q6): slots carry the tool
/// wear so a worn stack survives container round-trips in the
/// Rust-authoritative store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SlotRecord {
    pub item_id: u16,
    pub count: u16,
    pub wear: u16,
}

/// Machines section format version (§4.3 section 1).
///
/// v2 (inventory-rust-authority A1): inventory slots carry `wear` (6 bytes
/// per slot instead of 4). The decoder is version-strict — a v1 store is
/// rejected, never silently upgraded: the game is in development and no
/// data migration exists or is planned (worlds start fresh).
pub const MACHINES_SECTION_VERSION: u32 = 2;

/// Fixed per-machine bytes: position (3×i16) + type(4) + state(4) + progress(4)
/// + recipe(2) + input(4×6) + output(4×6) + miner target (2+4+1).
const PER_MACHINE_BYTES: usize = 6 + 4 + 4 + 4 + 2 + 24 + 24 + 2 + 4 + 1;

/// A machine's durable state in canonical wire form (§4.3 section 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// `MachineType` discriminant.
    pub machine_type: u32,
    /// `MachineState` discriminant.
    pub state: u32,
    pub progress: u32,
    /// Selected recipe id; `u16::MAX` = none.
    pub recipe_id: u16,
    /// Input inventory: four slots (item id, count, wear).
    pub input: [SlotRecord; 4],
    /// Output inventory: four slots (item id, count, wear).
    pub output: [SlotRecord; 4],
    /// Miner target: raw item produced per cycle, 0 = no target.
    pub miner_target_item: u16,
    pub miner_ore_remaining: u32,
    pub miner_ore_purity: u8,
}

/// The machines section (§4.3 section 1): every machine's durable state,
/// canonically ordered by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MachinesSection {
    pub machines: Vec<MachineRecord>,
}

impl MachinesSection {
    /// Encode the machines section (§4.3 section 1), position-sorted.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut machines = self.machines.clone();
        machines.sort_by_key(|m| (m.x, m.y, m.z));

        let count = u32::try_from(machines.len()).map_err(|_| PersistenceError::BadCount)?;
        let per_machine = machines
            .len()
            .checked_mul(PER_MACHINE_BYTES)
            .ok_or(PersistenceError::Overflow)?;
        let total = 8usize // version(4) + count(4)
            .checked_add(per_machine)
            .ok_or(PersistenceError::Overflow)?;

        let mut w = LeWriter::new(total);
        w.write_u32(MACHINES_SECTION_VERSION)?;
        w.write_u32(count)?;
        for m in &machines {
            w.write_i16(m.x)?;
            w.write_i16(m.y)?;
            w.write_i16(m.z)?;
            w.write_u32(m.machine_type)?;
            w.write_u32(m.state)?;
            w.write_u32(m.progress)?;
            w.write_u16(m.recipe_id)?;
            for &slot in m.input.iter().chain(m.output.iter()) {
                w.write_u16(slot.item_id)?;
                w.write_u16(slot.count)?;
                w.write_u16(slot.wear)?;
            }
            w.write_u16(m.miner_target_item)?;
            w.write_u32(m.miner_ore_remaining)?;
            w.write_u8(m.miner_ore_purity)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the machines section (§4.3 section 1). The machine
    /// count is prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != MACHINES_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let machine_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(machine_count, PER_MACHINE_BYTES, r.remaining())?;
        let mut machines = Vec::with_capacity(machine_count);
        for _ in 0..machine_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let machine_type = r.read_u32()?;
            let state = r.read_u32()?;
            let progress = r.read_u32()?;
            let recipe_id = r.read_u16()?;
            let mut input = [SlotRecord::default(); 4];
            let mut output = [SlotRecord::default(); 4];
            for slot in input.iter_mut().chain(output.iter_mut()) {
                slot.item_id = r.read_u16()?;
                slot.count = r.read_u16()?;
                slot.wear = r.read_u16()?;
            }
            let miner_target_item = r.read_u16()?;
            let miner_ore_remaining = r.read_u32()?;
            let miner_ore_purity = r.read_u8()?;
            machines.push(MachineRecord {
                x,
                y,
                z,
                machine_type,
                state,
                progress,
                recipe_id,
                input,
                output,
                miner_target_item,
                miner_ore_remaining,
                miner_ore_purity,
            });
        }
        Ok(Self { machines })
    }
}

// === Containers section (§4.3 section 10) ===================================
//
// The Rust-authoritative container content (inventory-rust-authority plan,
// roadmap amendment A1): the lists and slots of every non-machine
// `has_inventory` node (`factuanti:chest` and friends). The native
// `NodeMetadata` inventories of these nodes are transport mirrors rebuilt
// from this section — never a second authority.
//
// No data migration exists or is planned (development-stage worlds start
// fresh): the section begins empty and containers are created when the node
// is placed.

/// Containers section format version (§4.3 section 10).
pub const CONTAINERS_SECTION_VERSION: u32 = 1;

/// One named list of a container in canonical wire form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerListRecord {
    pub name: String,
    pub slots: Vec<SlotRecord>,
}

/// A container's durable state in canonical wire form (§4.3 section 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub lists: Vec<ContainerListRecord>,
}

/// The containers section (§4.3 section 10): every container's authoritative
/// content, canonically ordered by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainersSection {
    pub containers: Vec<ContainerRecord>,
}

impl ContainersSection {
    /// Canonical per-container fixed bytes: position (3×i16) + list count.
    const MIN_CONTAINER_BYTES: usize = 6 + 4;
    /// Canonical per-list fixed bytes: name length + slot count.
    const MIN_LIST_BYTES: usize = 4 + 4;
    /// Canonical per-slot bytes: item id + count + wear (shared with the
    /// machines section v2).
    const SLOT_BYTES: usize = 6;

    /// Encode the containers section (§4.3 section 10), position-sorted.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut containers = self.containers.clone();
        containers.sort_by_key(|c| (c.x, c.y, c.z));

        let count = u32::try_from(containers.len()).map_err(|_| PersistenceError::BadCount)?;
        // Exact bound: every variable part is known from the data.
        let mut bound: usize = 8; // version(4) + count(4)
        for c in &containers {
            bound = bound
                .checked_add(Self::MIN_CONTAINER_BYTES)
                .ok_or(PersistenceError::Overflow)?;
            for l in &c.lists {
                let name_len =
                    u32::try_from(l.name.len()).map_err(|_| PersistenceError::Overflow)?;
                bound = bound
                    .checked_add(Self::MIN_LIST_BYTES)
                    .and_then(|n| n.checked_add(name_len as usize))
                    .and_then(|n| n.checked_add(l.slots.len().checked_mul(Self::SLOT_BYTES)?))
                    .ok_or(PersistenceError::Overflow)?;
            }
        }
        let mut w = LeWriter::new(bound);
        w.write_u32(CONTAINERS_SECTION_VERSION)?;
        w.write_u32(count)?;
        for c in &containers {
            w.write_i16(c.x)?;
            w.write_i16(c.y)?;
            w.write_i16(c.z)?;
            let list_count =
                u32::try_from(c.lists.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(list_count)?;
            for l in &c.lists {
                let name_len =
                    u32::try_from(l.name.len()).map_err(|_| PersistenceError::Overflow)?;
                w.write_u32(name_len)?;
                w.write_bytes(l.name.as_bytes())?;
                let slot_count =
                    u32::try_from(l.slots.len()).map_err(|_| PersistenceError::BadCount)?;
                w.write_u32(slot_count)?;
                for s in &l.slots {
                    w.write_u16(s.item_id)?;
                    w.write_u16(s.count)?;
                    w.write_u16(s.wear)?;
                }
            }
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the containers section (§4.3 section 10). Every
    /// variable count is prevalidated against the remaining buffer before
    /// allocation (an absurd value is a `BadCount`, never an OOM).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != CONTAINERS_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let container_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(container_count, Self::MIN_CONTAINER_BYTES, r.remaining())?;
        let mut containers = Vec::with_capacity(container_count);
        for _ in 0..container_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let list_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(list_count, Self::MIN_LIST_BYTES, r.remaining())?;
            let mut lists = Vec::with_capacity(list_count);
            for _ in 0..list_count {
                let name_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                if name_len > r.remaining() {
                    return Err(PersistenceError::BadCount);
                }
                let name = String::from_utf8(r.read_bytes(name_len)?.to_vec())
                    .map_err(|_| PersistenceError::BadString)?;
                let slot_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                prevalidate_count(slot_count, Self::SLOT_BYTES, r.remaining())?;
                let mut slots = Vec::with_capacity(slot_count);
                for _ in 0..slot_count {
                    let item_id = r.read_u16()?;
                    let count = r.read_u16()?;
                    let wear = r.read_u16()?;
                    slots.push(SlotRecord {
                        item_id,
                        count,
                        wear,
                    });
                }
                lists.push(ContainerListRecord { name, slots });
            }
            containers.push(ContainerRecord { x, y, z, lists });
        }
        Ok(Self { containers })
    }
}

// === Player inventories section (§4.3 section 11) ============================
//
// The Rust-authoritative player inventories (inventory-rust-authority plan,
// Increment 2 / roadmap amendment A2): every player's lists and slots in the
// `factuanti.db` simulation store (Q3 default home). The engine's
// `RemotePlayer::inventory` is the transport mirror — `SendInventory`
// serializes from it and the SAO/Lua surface reads/writes it through the
// adapter FFI; this section is what survives the restart.
//
// No data migration exists or is planned (development-stage worlds start
// fresh): the section begins empty and the 2b load-path hook seeds a player's
// store from the native inventory once (bootstrap — the create entry refuses
// to overwrite an existing store).

/// Player inventories section format version (§4.3 section 11).
pub const PLAYER_INVENTORIES_SECTION_VERSION: u32 = 1;

/// One named list of a player inventory in canonical wire form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerListRecord {
    pub name: String,
    pub slots: Vec<SlotRecord>,
}

/// A player's durable inventory state in canonical wire form (§4.3 section
/// 11). The player key is the canonical player name (the same scheme the
/// guidance/ownership FFI keys on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInventoryRecord {
    pub player_key: String,
    pub lists: Vec<PlayerListRecord>,
}

/// The player inventories section (§4.3 section 11): every player's
/// authoritative content, canonically ordered by player key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerInventoriesSection {
    pub players: Vec<PlayerInventoryRecord>,
}

impl PlayerInventoriesSection {
    /// Canonical per-player fixed bytes: key length + list count.
    const MIN_PLAYER_BYTES: usize = 4 + 4;
    /// Canonical per-list fixed bytes: name length + slot count.
    const MIN_LIST_BYTES: usize = 4 + 4;
    /// Canonical per-slot bytes: item id + count + wear (shared with the
    /// machines and containers sections).
    const SLOT_BYTES: usize = 6;

    /// Encode the player inventories section (§4.3 section 11), sorted by
    /// player key.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut players = self.players.clone();
        players.sort_by(|a, b| a.player_key.cmp(&b.player_key));

        let count = u32::try_from(players.len()).map_err(|_| PersistenceError::BadCount)?;
        // Exact bound: every variable part is known from the data.
        let mut bound: usize = 8; // version(4) + count(4)
        for p in &players {
            let key_len =
                u32::try_from(p.player_key.len()).map_err(|_| PersistenceError::Overflow)?;
            bound = bound
                .checked_add(Self::MIN_PLAYER_BYTES)
                .and_then(|n| n.checked_add(key_len as usize))
                .ok_or(PersistenceError::Overflow)?;
            for l in &p.lists {
                let name_len =
                    u32::try_from(l.name.len()).map_err(|_| PersistenceError::Overflow)?;
                bound = bound
                    .checked_add(Self::MIN_LIST_BYTES)
                    .and_then(|n| n.checked_add(name_len as usize))
                    .and_then(|n| n.checked_add(l.slots.len().checked_mul(Self::SLOT_BYTES)?))
                    .ok_or(PersistenceError::Overflow)?;
            }
        }
        let mut w = LeWriter::new(bound);
        w.write_u32(PLAYER_INVENTORIES_SECTION_VERSION)?;
        w.write_u32(count)?;
        for p in &players {
            let key_len =
                u32::try_from(p.player_key.len()).map_err(|_| PersistenceError::Overflow)?;
            w.write_u32(key_len)?;
            w.write_bytes(p.player_key.as_bytes())?;
            let list_count =
                u32::try_from(p.lists.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(list_count)?;
            for l in &p.lists {
                let name_len =
                    u32::try_from(l.name.len()).map_err(|_| PersistenceError::Overflow)?;
                w.write_u32(name_len)?;
                w.write_bytes(l.name.as_bytes())?;
                let slot_count =
                    u32::try_from(l.slots.len()).map_err(|_| PersistenceError::BadCount)?;
                w.write_u32(slot_count)?;
                for s in &l.slots {
                    w.write_u16(s.item_id)?;
                    w.write_u16(s.count)?;
                    w.write_u16(s.wear)?;
                }
            }
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the player inventories section (§4.3 section 11).
    /// Every variable count is prevalidated against the remaining buffer
    /// before allocation (an absurd value is a `BadCount`, never an OOM).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != PLAYER_INVENTORIES_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let player_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(player_count, Self::MIN_PLAYER_BYTES, r.remaining())?;
        let mut players = Vec::with_capacity(player_count);
        for _ in 0..player_count {
            let key_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            if key_len > r.remaining() {
                return Err(PersistenceError::BadCount);
            }
            let player_key = String::from_utf8(r.read_bytes(key_len)?.to_vec())
                .map_err(|_| PersistenceError::BadString)?;
            let list_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(list_count, Self::MIN_LIST_BYTES, r.remaining())?;
            let mut lists = Vec::with_capacity(list_count);
            for _ in 0..list_count {
                let name_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                if name_len > r.remaining() {
                    return Err(PersistenceError::BadCount);
                }
                let name = String::from_utf8(r.read_bytes(name_len)?.to_vec())
                    .map_err(|_| PersistenceError::BadString)?;
                let slot_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                prevalidate_count(slot_count, Self::SLOT_BYTES, r.remaining())?;
                let mut slots = Vec::with_capacity(slot_count);
                for _ in 0..slot_count {
                    let item_id = r.read_u16()?;
                    let cnt = r.read_u16()?;
                    let wear = r.read_u16()?;
                    slots.push(SlotRecord {
                        item_id,
                        count: cnt,
                        wear,
                    });
                }
                lists.push(PlayerListRecord { name, slots });
            }
            players.push(PlayerInventoryRecord { player_key, lists });
        }
        Ok(Self { players })
    }
}

// === Belts + physical logistics section (§4.3 section 2) ====================
//
// Belts and the physical sorter/merger/splitter in-transit buffers. Physical
// logistics CONFIGURATION (sorter filter mode / allowed items, splitter
// priorities) and output directions stay native (derived from node param2 /
// metadata); only the Rust-owned in-transit state is persisted here.

/// Belts+logistics section format version (§4.3 section 2).
pub const BELTS_LOGISTICS_SECTION_VERSION: u32 = 1;

/// Bytes per in-transit item: item_id(2) + count(2) + progress(1).
const BELT_ITEM_BYTES: usize = 5;
/// Bytes per belt excluding its item list: pos(6) + direction(1) + speed(1) +
/// capacity(1) + item_count(4).
const BELT_FIXED_BYTES: usize = 6 + 1 + 1 + 1 + 4;
/// Bytes per logistics node excluding its buffer: pos(6) + type(1) + speed(1)
/// + rr_counter(1) + buffer_count(4).
const LOGISTICS_FIXED_BYTES: usize = 6 + 1 + 1 + 1 + 4;

/// An item in transit on a belt or logistics buffer (§4.3 section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeltItemRecord {
    pub item_id: u16,
    pub count: u16,
    /// Position along the belt: 0 (input) to 255 (output).
    pub progress: u8,
}

/// A belt's durable state (§4.3 section 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeltRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// `BeltDirection` discriminant.
    pub direction: u8,
    /// Items on the belt, most-advanced first (canonical order preserved).
    pub items: Vec<BeltItemRecord>,
    pub speed: u8,
    pub capacity: u8,
}

/// A logistics node's Rust-owned in-transit state (§4.3 section 2). The
/// physical configuration (sorter/splitter) and output directions stay native.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogisticsRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// `LogisticsType` discriminant.
    pub logistics_type: u8,
    /// Items pending processing (the in-transit buffer).
    pub buffer: Vec<BeltItemRecord>,
    pub rr_counter: u8,
    pub speed: u8,
}

/// The belts + physical logistics section (§4.3 section 2): every belt and
/// logistics node's in-transit state, canonically ordered by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BeltsLogisticsSection {
    pub belts: Vec<BeltRecord>,
    pub logistics: Vec<LogisticsRecord>,
}

fn write_belt_items(w: &mut LeWriter, items: &[BeltItemRecord]) -> Result<(), PersistenceError> {
    let count = u32::try_from(items.len()).map_err(|_| PersistenceError::BadCount)?;
    w.write_u32(count)?;
    for item in items {
        w.write_u16(item.item_id)?;
        w.write_u16(item.count)?;
        w.write_u8(item.progress)?;
    }
    Ok(())
}

fn read_belt_items(r: &mut LeReader) -> Result<Vec<BeltItemRecord>, PersistenceError> {
    let count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
    prevalidate_count(count, BELT_ITEM_BYTES, r.remaining())?;
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let item_id = r.read_u16()?;
        let cnt = r.read_u16()?;
        let progress = r.read_u8()?;
        items.push(BeltItemRecord {
            item_id,
            count: cnt,
            progress,
        });
    }
    Ok(items)
}

impl BeltsLogisticsSection {
    /// Encode the belts + logistics section (§4.3 section 2), position-sorted.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut belts = self.belts.clone();
        belts.sort_by_key(|b| (b.x, b.y, b.z));
        let mut logistics = self.logistics.clone();
        logistics.sort_by_key(|l| (l.x, l.y, l.z));

        // Exact upper bound: version + belt_count + logistics_count, then each
        // belt/node's fixed bytes plus its item list.
        let mut bound: usize = 4 + 4 + 4;
        for belt in &belts {
            let items_bytes = belt
                .items
                .len()
                .checked_mul(BELT_ITEM_BYTES)
                .ok_or(PersistenceError::Overflow)?;
            bound = bound
                .checked_add(BELT_FIXED_BYTES)
                .and_then(|b| b.checked_add(items_bytes))
                .ok_or(PersistenceError::Overflow)?;
        }
        for node in &logistics {
            let buffer_bytes = node
                .buffer
                .len()
                .checked_mul(BELT_ITEM_BYTES)
                .ok_or(PersistenceError::Overflow)?;
            bound = bound
                .checked_add(LOGISTICS_FIXED_BYTES)
                .and_then(|b| b.checked_add(buffer_bytes))
                .ok_or(PersistenceError::Overflow)?;
        }

        let mut w = LeWriter::new(bound);
        w.write_u32(BELTS_LOGISTICS_SECTION_VERSION)?;
        w.write_u32(u32::try_from(belts.len()).map_err(|_| PersistenceError::BadCount)?)?;
        for belt in &belts {
            w.write_i16(belt.x)?;
            w.write_i16(belt.y)?;
            w.write_i16(belt.z)?;
            w.write_u8(belt.direction)?;
            w.write_u8(belt.speed)?;
            w.write_u8(belt.capacity)?;
            write_belt_items(&mut w, &belt.items)?;
        }
        w.write_u32(u32::try_from(logistics.len()).map_err(|_| PersistenceError::BadCount)?)?;
        for node in &logistics {
            w.write_i16(node.x)?;
            w.write_i16(node.y)?;
            w.write_i16(node.z)?;
            w.write_u8(node.logistics_type)?;
            w.write_u8(node.speed)?;
            w.write_u8(node.rr_counter)?;
            write_belt_items(&mut w, &node.buffer)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the belts + logistics section (§4.3 section 2). Counts
    /// are prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != BELTS_LOGISTICS_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let belt_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(belt_count, BELT_FIXED_BYTES, r.remaining())?;
        let mut belts = Vec::with_capacity(belt_count);
        for _ in 0..belt_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let direction = r.read_u8()?;
            let speed = r.read_u8()?;
            let capacity = r.read_u8()?;
            let items = read_belt_items(&mut r)?;
            belts.push(BeltRecord {
                x,
                y,
                z,
                direction,
                items,
                speed,
                capacity,
            });
        }
        let logistics_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(logistics_count, LOGISTICS_FIXED_BYTES, r.remaining())?;
        let mut logistics = Vec::with_capacity(logistics_count);
        for _ in 0..logistics_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let logistics_type = r.read_u8()?;
            let speed = r.read_u8()?;
            let rr_counter = r.read_u8()?;
            let buffer = read_belt_items(&mut r)?;
            logistics.push(LogisticsRecord {
                x,
                y,
                z,
                logistics_type,
                buffer,
                rr_counter,
                speed,
            });
        }
        Ok(Self { belts, logistics })
    }
}

// === Fluid section (§4.3 section 4) =========================================
//
// Fluid simulation state: the fluid type, volume and (boiler) temperature of
// each fluid node. The native node type (pipe/pump/tank/boiler/turbine/
// refinery), capacity, pump rate and EU-per-steam are configuration derived
// from the placed node; only the Rust-owned fluid contents are persisted.
// Network "port state" is connectivity-derived and recomputed, so it is not a
// separate persistent field.

/// Fluid section format version (§4.3 section 4).
pub const FLUID_SECTION_VERSION: u32 = 1;

/// Bytes per fluid node: position (3×i16) + fluid_type(1) + volume(4) +
/// temperature(1).
const FLUID_NODE_BYTES: usize = 6 + 1 + 4 + 1;

/// A fluid node's Rust-owned contents (§4.3 section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FluidRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// `FluidType` discriminant.
    pub fluid_type: u8,
    /// Current volume in discrete units.
    pub volume: u32,
    /// Boiler temperature (0-100); 0 for non-boilers.
    pub temperature: u8,
}

/// The fluid section (§4.3 section 4): every fluid node's contents,
/// canonically ordered by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FluidSection {
    pub nodes: Vec<FluidRecord>,
}

impl FluidSection {
    /// Encode the fluid section (§4.3 section 4), position-sorted.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut nodes = self.nodes.clone();
        nodes.sort_by_key(|n| (n.x, n.y, n.z));

        let count = u32::try_from(nodes.len()).map_err(|_| PersistenceError::BadCount)?;
        let per_node = nodes
            .len()
            .checked_mul(FLUID_NODE_BYTES)
            .ok_or(PersistenceError::Overflow)?;
        let total = 8usize // version(4) + count(4)
            .checked_add(per_node)
            .ok_or(PersistenceError::Overflow)?;

        let mut w = LeWriter::new(total);
        w.write_u32(FLUID_SECTION_VERSION)?;
        w.write_u32(count)?;
        for node in &nodes {
            w.write_i16(node.x)?;
            w.write_i16(node.y)?;
            w.write_i16(node.z)?;
            w.write_u8(node.fluid_type)?;
            w.write_u32(node.volume)?;
            w.write_u8(node.temperature)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the fluid section (§4.3 section 4). The node count is
    /// prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != FLUID_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let node_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(node_count, FLUID_NODE_BYTES, r.remaining())?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let fluid_type = r.read_u8()?;
            let volume = r.read_u32()?;
            let temperature = r.read_u8()?;
            nodes.push(FluidRecord {
                x,
                y,
                z,
                fluid_type,
                volume,
                temperature,
            });
        }
        Ok(Self { nodes })
    }
}

// === Power section (§4.3 section 3) =========================================
//
// The power grid's Rust-owned simulation state: each node's current charge.
// Battery charge is the only persistent per-node power state — network
// connectivity is derived from node positions, and generator/solar production
// is configuration recomputed each tick — so connectivity and production are
// rebuilt, never stored as a second authority.

/// Power section format version (§4.3 section 3).
pub const POWER_SECTION_VERSION: u32 = 1;

/// Bytes per power node: position (3×i16) + node_type(1) + charge(4).
const POWER_NODE_BYTES: usize = 6 + 1 + 4;

/// A power node's Rust-owned state (§4.3 section 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerRecord {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// `PowerNodeType` discriminant.
    pub node_type: u8,
    /// Current charge (meaningful for `Storage` batteries; 0 otherwise).
    pub charge: u32,
}

/// The power section (§4.3 section 3): every power node's charge, canonically
/// ordered by position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PowerSection {
    pub nodes: Vec<PowerRecord>,
}

impl PowerSection {
    /// Encode the power section (§4.3 section 3), position-sorted.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut nodes = self.nodes.clone();
        nodes.sort_by_key(|n| (n.x, n.y, n.z));

        let count = u32::try_from(nodes.len()).map_err(|_| PersistenceError::BadCount)?;
        let per_node = nodes
            .len()
            .checked_mul(POWER_NODE_BYTES)
            .ok_or(PersistenceError::Overflow)?;
        let total = 8usize // version(4) + count(4)
            .checked_add(per_node)
            .ok_or(PersistenceError::Overflow)?;

        let mut w = LeWriter::new(total);
        w.write_u32(POWER_SECTION_VERSION)?;
        w.write_u32(count)?;
        for node in &nodes {
            w.write_i16(node.x)?;
            w.write_i16(node.y)?;
            w.write_i16(node.z)?;
            w.write_u8(node.node_type)?;
            w.write_u32(node.charge)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the power section (§4.3 section 3). The node count is
    /// prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != POWER_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let node_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(node_count, POWER_NODE_BYTES, r.remaining())?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let x = r.read_i16()?;
            let y = r.read_i16()?;
            let z = r.read_i16()?;
            let node_type = r.read_u8()?;
            let charge = r.read_u32()?;
            nodes.push(PowerRecord {
                x,
                y,
                z,
                node_type,
                charge,
            });
        }
        Ok(Self { nodes })
    }
}

// === Statistics section (§4.3 section 6) =====================================
//
// F17 production statistics — the SOLE statistics home. Cumulative production
// counters, cycle counts and EU totals. HUD/alert/session views (section 13,
// reserved) are transient and never persisted here; node counts, queue depths
// and latencies are runtime observability (FactoryStats), not durable state.

/// Statistics section format version (§4.3 section 6).
pub const STATISTICS_SECTION_VERSION: u32 = 1;

/// Bytes per produced/consumed counter entry: item_id(2) + total(8).
const STATS_COUNTER_BYTES: usize = 10;

/// The F17 production statistics section (§4.3 section 6). Collections are
/// sorted into canonical order on encode so the bytes (and any hash) are
/// deterministic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatisticsSection {
    /// Total completed production cycles across all machines.
    pub cycles_completed: u64,
    /// `(item_id, total produced)`, sorted by item_id on encode.
    pub produced: Vec<(u16, u64)>,
    /// `(item_id, total consumed)`, sorted by item_id on encode.
    pub consumed: Vec<(u16, u64)>,
    /// Total EU produced (generators, turbines, reactors).
    pub eu_produced: u64,
    /// Total EU consumed (machines, modules).
    pub eu_consumed: u64,
    /// Total machine-ticks spent in the Running state.
    pub machine_ticks: u64,
}

impl StatisticsSection {
    /// Encode the statistics section (§4.3 section 6), little-endian, with all
    /// collections in canonical sorted order.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut produced = self.produced.clone();
        produced.sort_by_key(|&(id, _)| id);
        let mut consumed = self.consumed.clone();
        consumed.sort_by_key(|&(id, _)| id);

        let mut w = LeWriter::new(STATISTICS_CAP);
        w.write_u32(STATISTICS_SECTION_VERSION)?;
        w.write_u64(self.cycles_completed)?;

        let count = |n: usize| -> Result<u32, PersistenceError> {
            u32::try_from(n).map_err(|_| PersistenceError::BadCount)
        };
        w.write_u32(count(produced.len())?)?;
        for &(id, total) in &produced {
            w.write_u16(id)?;
            w.write_u64(total)?;
        }
        w.write_u32(count(consumed.len())?)?;
        for &(id, total) in &consumed {
            w.write_u16(id)?;
            w.write_u64(total)?;
        }
        w.write_u64(self.eu_produced)?;
        w.write_u64(self.eu_consumed)?;
        w.write_u64(self.machine_ticks)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the statistics section (§4.3 section 6). Each counted
    /// list is prevalidated against the remaining buffer before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != STATISTICS_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let cycles_completed = r.read_u64()?;

        let produced_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(produced_count, STATS_COUNTER_BYTES, r.remaining())?;
        let mut produced = Vec::with_capacity(produced_count);
        for _ in 0..produced_count {
            let id = r.read_u16()?;
            let total = r.read_u64()?;
            produced.push((id, total));
        }

        let consumed_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(consumed_count, STATS_COUNTER_BYTES, r.remaining())?;
        let mut consumed = Vec::with_capacity(consumed_count);
        for _ in 0..consumed_count {
            let id = r.read_u16()?;
            let total = r.read_u64()?;
            consumed.push((id, total));
        }

        let eu_produced = r.read_u64()?;
        let eu_consumed = r.read_u64()?;
        let machine_ticks = r.read_u64()?;

        Ok(Self {
            cycles_completed,
            produced,
            consumed,
            eu_produced,
            eu_consumed,
            machine_ticks,
        })
    }
}

// === Next-intent-ID section (§4.3 section 7) =================================
//
// The durable completed/replay high-water `next_intent_id` (roadmap §6.4).
// This is NOT the session allocation high-water: it never decreases and is
// written in the snapshot and every committed batch. In-flight messages and
// allocation caches are session-scoped and rebuilt after restart.

/// Next-intent-ID section format version (§4.3 section 7).
pub const NEXT_INTENT_SECTION_VERSION: u32 = 1;

/// The durable `next_intent_id` section (§4.3 section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NextIntentIdSection {
    /// Durable completed/replay high-water; new saves start at 0.
    pub next_intent_id: u64,
}

impl NextIntentIdSection {
    /// Encode the next-intent-ID section (§4.3 section 7), little-endian.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut w = LeWriter::new(16);
        w.write_u32(NEXT_INTENT_SECTION_VERSION)?;
        w.write_u64(self.next_intent_id)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the next-intent-ID section (§4.3 section 7).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != NEXT_INTENT_SECTION_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let next_intent_id = r.read_u64()?;
        Ok(Self { next_intent_id })
    }
}

/// Generous writer cap for the statistics section; the reader enforces the
/// tight per-element bounds that matter when parsing untrusted bytes.
const STATISTICS_CAP: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progression_round_trip_and_canonical_sorting() {
        let section = ProgressionSection {
            completed_milestones: vec![3, 0, 2],
            discovered_ores: vec![10, 2],
            built_machines: vec![
                "factuanti:steam_turbine".to_string(),
                "factuanti:boiler".to_string(),
            ],
            total_produced: vec![(20, 5), (10, 100)],
            total_eu_produced: 12_345,
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = ProgressionSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical (sorted) order on the wire.
        assert_eq!(decoded.completed_milestones, vec![0, 2, 3]);
        assert_eq!(decoded.discovered_ores, vec![2, 10]);
        assert_eq!(
            decoded.built_machines,
            vec!["factuanti:boiler", "factuanti:steam_turbine"]
        );
        assert_eq!(decoded.total_produced, vec![(10, 100), (20, 5)]);
        assert_eq!(decoded.total_eu_produced, 12_345);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn empty_progression_round_trips() {
        let section = ProgressionSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = ProgressionSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn progression_rejects_bad_version() {
        let mut bytes = ProgressionSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            ProgressionSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn progression_rejects_absurd_count() {
        // A header claiming a huge milestone count against an empty buffer.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&PROGRESSION_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            ProgressionSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn progression_rejects_truncated() {
        let section = ProgressionSection {
            completed_milestones: vec![0, 1],
            ..Default::default()
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(ProgressionSection::from_canonical_bytes(truncated).is_err());
    }

    fn machine_record(x: i16, y: i16, z: i16) -> MachineRecord {
        MachineRecord {
            x,
            y,
            z,
            machine_type: 1, // Furnace
            state: 1,        // Running
            progress: 30,
            recipe_id: 0,
            input: [
                SlotRecord {
                    item_id: 10,
                    count: 99,
                    wear: 0,
                },
                SlotRecord::default(),
                SlotRecord::default(),
                SlotRecord::default(),
            ],
            output: [
                SlotRecord {
                    item_id: 20,
                    count: 5,
                    wear: 7,
                },
                SlotRecord::default(),
                SlotRecord::default(),
                SlotRecord::default(),
            ],
            miner_target_item: 0,
            miner_ore_remaining: 0,
            miner_ore_purity: 0,
        }
    }

    #[test]
    fn machines_round_trip_and_position_sorting() {
        let section = MachinesSection {
            machines: vec![
                machine_record(5, 10, -20),
                machine_record(0, 0, 0),
                machine_record(-3, 64, 7),
            ],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = MachinesSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical position order.
        assert_eq!(decoded.machines[0].x, -3);
        assert_eq!(decoded.machines[1].x, 0);
        assert_eq!(decoded.machines[2].x, 5);
        // Durable fields survive (inventories, progress, miner target).
        assert_eq!(decoded.machines[2].progress, 30);
        assert_eq!(
            decoded.machines[2].input[0],
            SlotRecord {
                item_id: 10,
                count: 99,
                wear: 0
            }
        );
        // Wear survives the round-trip (MACHINES section v2).
        assert_eq!(
            decoded.machines[2].output[0],
            SlotRecord {
                item_id: 20,
                count: 5,
                wear: 7
            }
        );
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn machines_empty_round_trips() {
        let section = MachinesSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = MachinesSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn machines_rejects_bad_version() {
        let mut bytes = MachinesSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            MachinesSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn machines_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MACHINES_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            MachinesSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn machines_rejects_truncated() {
        let section = MachinesSection {
            machines: vec![machine_record(1, 2, 3)],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(MachinesSection::from_canonical_bytes(truncated).is_err());
    }

    fn container_record(x: i16, y: i16, z: i16) -> ContainerRecord {
        ContainerRecord {
            x,
            y,
            z,
            lists: vec![
                ContainerListRecord {
                    name: "input".to_string(),
                    slots: vec![
                        SlotRecord {
                            item_id: 2,
                            count: 99,
                            wear: 0,
                        },
                        SlotRecord::default(),
                    ],
                },
                ContainerListRecord {
                    name: "output".to_string(),
                    slots: vec![SlotRecord {
                        item_id: 3,
                        count: 1,
                        wear: 300,
                    }],
                },
            ],
        }
    }

    #[test]
    fn containers_round_trip_and_position_sorting() {
        let section = ContainersSection {
            containers: vec![
                container_record(5, 10, -20),
                container_record(0, 0, 0),
                container_record(-3, 64, 7),
            ],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = ContainersSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical position order.
        assert_eq!(decoded.containers[0].x, -3);
        assert_eq!(decoded.containers[1].x, 0);
        assert_eq!(decoded.containers[2].x, 5);
        // List names, order and slot content survive (wear included).
        assert_eq!(decoded.containers[2].lists.len(), 2);
        assert_eq!(decoded.containers[2].lists[0].name, "input");
        assert_eq!(
            decoded.containers[2].lists[0].slots[0],
            SlotRecord {
                item_id: 2,
                count: 99,
                wear: 0
            }
        );
        assert_eq!(decoded.containers[2].lists[1].name, "output");
        assert_eq!(
            decoded.containers[2].lists[1].slots[0],
            SlotRecord {
                item_id: 3,
                count: 1,
                wear: 300
            }
        );
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn containers_empty_round_trips() {
        let section = ContainersSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = ContainersSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn containers_rejects_bad_version() {
        let mut bytes = ContainersSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            ContainersSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn containers_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&CONTAINERS_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            ContainersSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn containers_rejects_truncated() {
        let section = ContainersSection {
            containers: vec![container_record(1, 2, 3)],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(ContainersSection::from_canonical_bytes(truncated).is_err());
    }

    #[test]
    fn containers_rejects_invalid_utf8_name() {
        // Encode a record, then corrupt the stored list name to invalid
        // UTF-8 (layout-independent: scan for the name bytes).
        let section = ContainersSection {
            containers: vec![container_record(1, 2, 3)],
        };
        let mut bytes = section.canonical_bytes().unwrap();
        let pos = bytes
            .windows(5)
            .position(|w| w == b"input")
            .expect("name present");
        bytes[pos] = 0xFF;
        assert_eq!(
            ContainersSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadString)
        );
    }

    fn player_record(key: &str) -> PlayerInventoryRecord {
        PlayerInventoryRecord {
            player_key: key.to_string(),
            lists: vec![
                PlayerListRecord {
                    name: "main".to_string(),
                    slots: vec![
                        SlotRecord {
                            item_id: 2,
                            count: 3,
                            wear: 0,
                        },
                        SlotRecord {
                            item_id: 0,
                            count: 0,
                            wear: 7,
                        },
                    ],
                },
                PlayerListRecord {
                    name: "craft".to_string(),
                    slots: vec![],
                },
            ],
        }
    }

    #[test]
    fn player_inventories_round_trip_and_key_sorting() {
        let section = PlayerInventoriesSection {
            players: vec![
                player_record("zoe"),
                player_record("alice"),
                player_record("bob"),
            ],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = PlayerInventoriesSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical player-key order.
        assert_eq!(decoded.players[0].player_key, "alice");
        assert_eq!(decoded.players[1].player_key, "bob");
        assert_eq!(decoded.players[2].player_key, "zoe");
        // List names, order and slot content survive (wear included — the
        // second slot is empty with a stale wear value preserved verbatim).
        let alice = &decoded.players[0];
        assert_eq!(alice.lists.len(), 2);
        assert_eq!(alice.lists[0].name, "main");
        assert_eq!(alice.lists[0].slots.len(), 2);
        assert_eq!(
            alice.lists[0].slots[0],
            SlotRecord {
                item_id: 2,
                count: 3,
                wear: 0
            }
        );
        assert_eq!(
            alice.lists[0].slots[1],
            SlotRecord {
                item_id: 0,
                count: 0,
                wear: 7
            }
        );
        assert_eq!(alice.lists[1].name, "craft");
        assert_eq!(alice.lists[1].slots.len(), 0);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn player_inventories_empty_round_trips() {
        let section = PlayerInventoriesSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = PlayerInventoriesSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn player_inventories_rejects_bad_version() {
        let mut bytes = PlayerInventoriesSection::default()
            .canonical_bytes()
            .unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            PlayerInventoriesSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn player_inventories_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&PLAYER_INVENTORIES_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            PlayerInventoriesSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn player_inventories_rejects_truncated() {
        let section = PlayerInventoriesSection {
            players: vec![player_record("alice")],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(PlayerInventoriesSection::from_canonical_bytes(truncated).is_err());
    }

    #[test]
    fn player_inventories_rejects_invalid_utf8_key() {
        // Encode a record, then corrupt the stored player key to invalid
        // UTF-8 (layout-independent: scan for the key bytes).
        let section = PlayerInventoriesSection {
            players: vec![player_record("alice")],
        };
        let mut bytes = section.canonical_bytes().unwrap();
        let pos = bytes
            .windows(5)
            .position(|w| w == b"alice")
            .expect("key present");
        bytes[pos] = 0xFF;
        assert_eq!(
            PlayerInventoriesSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadString)
        );
    }

    fn belt_item(id: u16, count: u16, progress: u8) -> BeltItemRecord {
        BeltItemRecord {
            item_id: id,
            count,
            progress,
        }
    }

    fn belt_record(x: i16) -> BeltRecord {
        BeltRecord {
            x,
            y: 0,
            z: 0,
            direction: 1,
            speed: 100,
            capacity: 4,
            items: vec![belt_item(10, 1, 200), belt_item(11, 1, 100)],
        }
    }

    fn logistics_record(x: i16) -> LogisticsRecord {
        LogisticsRecord {
            x,
            y: 0,
            z: 0,
            logistics_type: 0,
            speed: 1,
            rr_counter: 2,
            buffer: vec![belt_item(20, 3, 50)],
        }
    }

    #[test]
    fn belts_logistics_round_trip_and_sorting() {
        let section = BeltsLogisticsSection {
            belts: vec![belt_record(5), belt_record(0), belt_record(-2)],
            logistics: vec![logistics_record(3), logistics_record(-1)],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = BeltsLogisticsSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical position order for both collections.
        assert_eq!(decoded.belts[0].x, -2);
        assert_eq!(decoded.belts[1].x, 0);
        assert_eq!(decoded.belts[2].x, 5);
        assert_eq!(decoded.logistics[0].x, -1);
        assert_eq!(decoded.logistics[1].x, 3);
        // In-transit items survive.
        assert_eq!(
            decoded.belts[2].items,
            vec![belt_item(10, 1, 200), belt_item(11, 1, 100)]
        );
        assert_eq!(decoded.logistics[1].buffer[0], belt_item(20, 3, 50));
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn belts_logistics_empty_round_trips() {
        let section = BeltsLogisticsSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = BeltsLogisticsSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn belts_logistics_rejects_bad_version() {
        let mut bytes = BeltsLogisticsSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            BeltsLogisticsSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn belts_logistics_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&BELTS_LOGISTICS_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            BeltsLogisticsSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn belts_logistics_rejects_truncated() {
        let section = BeltsLogisticsSection {
            belts: vec![belt_record(1)],
            logistics: vec![],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(BeltsLogisticsSection::from_canonical_bytes(truncated).is_err());
    }

    fn fluid_record(x: i16, fluid_type: u8, volume: u32, temperature: u8) -> FluidRecord {
        FluidRecord {
            x,
            y: 0,
            z: 0,
            fluid_type,
            volume,
            temperature,
        }
    }

    #[test]
    fn fluid_round_trip_and_position_sorting() {
        let section = FluidSection {
            nodes: vec![
                fluid_record(5, 1, 100, 0), // water in a tank
                fluid_record(0, 2, 50, 80), // steam in a boiler
                fluid_record(-2, 1, 10, 0),
            ],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = FluidSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical position order.
        assert_eq!(decoded.nodes[0].x, -2);
        assert_eq!(decoded.nodes[1].x, 0);
        assert_eq!(decoded.nodes[2].x, 5);
        // Fluid contents survive.
        assert_eq!(decoded.nodes[1].fluid_type, 2);
        assert_eq!(decoded.nodes[1].volume, 50);
        assert_eq!(decoded.nodes[1].temperature, 80);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn fluid_empty_round_trips() {
        let section = FluidSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = FluidSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn fluid_rejects_bad_version() {
        let mut bytes = FluidSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            FluidSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn fluid_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&FLUID_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            FluidSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn fluid_rejects_truncated() {
        let section = FluidSection {
            nodes: vec![fluid_record(1, 1, 10, 0)],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(FluidSection::from_canonical_bytes(truncated).is_err());
    }

    fn power_record(x: i16, node_type: u8, charge: u32) -> PowerRecord {
        PowerRecord {
            x,
            y: 0,
            z: 0,
            node_type,
            charge,
        }
    }

    #[test]
    fn power_round_trip_and_position_sorting() {
        let section = PowerSection {
            nodes: vec![
                power_record(5, 3, 800), // battery, charged
                power_record(0, 0, 0),   // pole
                power_record(-2, 3, 250),
            ],
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = PowerSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical position order.
        assert_eq!(decoded.nodes[0].x, -2);
        assert_eq!(decoded.nodes[1].x, 0);
        assert_eq!(decoded.nodes[2].x, 5);
        // Charges survive.
        assert_eq!(decoded.nodes[2].charge, 800);
        assert_eq!(decoded.nodes[0].charge, 250);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn power_empty_round_trips() {
        let section = PowerSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = PowerSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn power_rejects_bad_version() {
        let mut bytes = PowerSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            PowerSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn power_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&POWER_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            PowerSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn power_rejects_truncated() {
        let section = PowerSection {
            nodes: vec![power_record(1, 3, 100)],
        };
        let bytes = section.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(PowerSection::from_canonical_bytes(truncated).is_err());
    }

    fn statistics_sample() -> StatisticsSection {
        StatisticsSection {
            cycles_completed: 4242,
            produced: vec![(20, 7), (10, 500)],
            consumed: vec![(11, 900)],
            eu_produced: 99_000,
            eu_consumed: 12_345,
            machine_ticks: 777,
        }
    }

    #[test]
    fn statistics_round_trip_and_canonical_sorting() {
        let section = statistics_sample();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = StatisticsSection::from_canonical_bytes(&bytes).unwrap();
        // Canonical (sorted) order on the wire.
        assert_eq!(decoded.produced, vec![(10, 500), (20, 7)]);
        assert_eq!(decoded.cycles_completed, 4242);
        assert_eq!(decoded.eu_produced, 99_000);
        assert_eq!(decoded.eu_consumed, 12_345);
        assert_eq!(decoded.machine_ticks, 777);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn statistics_empty_round_trips() {
        let section = StatisticsSection::default();
        let bytes = section.canonical_bytes().unwrap();
        let decoded = StatisticsSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, section);
    }

    #[test]
    fn statistics_rejects_bad_version() {
        let mut bytes = StatisticsSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            StatisticsSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn statistics_rejects_absurd_count() {
        // version(4) + cycles(8) + a huge produced count against a short buffer.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&STATISTICS_SECTION_VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            StatisticsSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn next_intent_round_trip() {
        let section = NextIntentIdSection {
            next_intent_id: u64::MAX - 1,
        };
        let bytes = section.canonical_bytes().unwrap();
        let decoded = NextIntentIdSection::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.next_intent_id, u64::MAX - 1);
        // A new save starts at the durable zero high-water.
        let fresh = NextIntentIdSection::default();
        assert_eq!(fresh.next_intent_id, 0);
        assert_eq!(
            NextIntentIdSection::from_canonical_bytes(&fresh.canonical_bytes().unwrap())
                .unwrap()
                .next_intent_id,
            0
        );
    }

    #[test]
    fn next_intent_rejects_bad_version_and_truncation() {
        let mut bytes = NextIntentIdSection::default().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            NextIntentIdSection::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
        let truncated = &NextIntentIdSection::default().canonical_bytes().unwrap()[..4];
        assert!(NextIntentIdSection::from_canonical_bytes(truncated).is_err());
    }
}
