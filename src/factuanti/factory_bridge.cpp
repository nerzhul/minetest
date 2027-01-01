#include "factory_bridge.h"

#include "environment.h"
#include "factuanti/machine_inventory.h"
#include "factuanti/formspec_bridge.h"
#include "factuanti/node_registration.h"
#include "factuanti/ore_registration.h"
#include "factuanti/persistence.h"
#include "gamedef.h"
#include "inventory.h"
#include "inventorymanager.h"
#include "itemdef.h"
#include "log.h"
#include "map.h"
#include "mapblock.h"
#include "mapnode.h"
#include "modifiedstate.h"
#include "nodedef.h"
#include "nodemetadata.h"
#include "server/player_sao.h"
#include "serverenvironment.h"
#include "servermap.h"
#include "util/string.h"

#include <cstring>
#include <random>
#include <stdexcept>

namespace factuanti {

// Correspondance nom de node → type de machine (phase 6 : machines
// étendues ; registre explicite côté Rust en phase 6+).
// NOTE : "electric_furnace" contient "furnace" — l'ordre des tests
// compte (electric_furnace AVANT furnace).
uint8_t machineTypeFromNodeName(const std::string &name)
{
	// F01: delegate to the Rust NodeRegistry — the single classification
	// authority. Exact full-name matching replaces the previous
	// order-dependent substring matching (which had to test
	// "electric_furnace" before "furnace"). The registry returns the
	// MachineType value (0-10), or 255 for a non-machine/unknown node.
	return factory_node_machine_type(name.c_str());
}

FactoryBridge::FactoryBridge()
{
	infostream << "Factuanti: initializing Rust factory core..." << std::endl;
	m_handle = factory_init();
	if (!m_handle) {
		errorstream << "Factuanti: factory_init() returned null!" << std::endl;
		return;
	}
	m_delta_buffer = std::make_unique<SimDeltaPod[]>(m_delta_buffer_capacity);
	infostream << "Factuanti: Rust core initialized: "
			<< factory_version_string() << std::endl;
	buildItemMaps();
}

FactoryBridge::~FactoryBridge()
{
	if (m_handle) {
		factory_destroy(m_handle);
		m_handle = nullptr;
	}
}

void FactoryBridge::buildItemMaps()
{
	m_item_id_to_name.clear();
	m_item_name_to_id.clear();
	// Iterate the full ID space (sparse ids: raw ore 200-259, gangue 260),
	// skipping empty entries — factory_item_count() would truncate high ids.
	const u32 count = factory_item_id_space();
	for (u32 id = 0; id < count; id++) {
		const char *name = factory_item_name(static_cast<uint16_t>(id));
		if (!name || !name[0])
			continue; // empty id slot
		m_item_id_to_name[id] = name;
		m_item_name_to_id[name] = static_cast<uint16_t>(id);
	}
	infostream << "Factuanti: item map built (" << m_item_id_to_name.size()
			<< " items over an id space of " << count << ")" << std::endl;
}

std::string FactoryBridge::getRustVersion() const
{
	const char *s = factory_version_string();
	return s ? std::string(s) : std::string("unknown");
}

std::string FactoryBridge::itemIdToName(uint16_t item_id) const
{
	auto it = m_item_id_to_name.find(item_id);
	return it != m_item_id_to_name.end() ? it->second : std::string();
}

uint16_t FactoryBridge::itemNameToId(const std::string &name) const
{
	auto it = m_item_name_to_id.find(name);
	return it != m_item_name_to_id.end() ? it->second : 0;
}

// === Simulation ============================================================

void FactoryBridge::requestTick(float dtime)
{
	if (!m_handle)
		return;
	factory_request_tick(m_handle, dtime);
}

void FactoryBridge::pollAndApplyDeltas(ServerEnvironment *env)
{
	if (!m_handle || !env)
		return;

	// Retry pending machine-owner assignments until the Rust machine record
	// exists (placement confirmation may precede the map-edit registration).
	drainPendingMachineOwners();

	// F04 drained-batch live path: start each poll with a fresh hint set. The
	// Server drains these into runDrainedBatch right after this call; clearing
	// here also bounds the set if no persistence adapter drains it.
	m_pending_cycle_positions.clear();
	m_pending_miner_positions.clear();

	const u32 count = factory_poll_deltas(m_handle, m_delta_buffer.get(),
			m_delta_buffer_capacity);
	if (count == 0)
		return;

	m_applying_deltas = true;
	for (u32 i = 0; i < count; i++) {
		try {
			applyDelta(m_delta_buffer[i], env);
		} catch (const std::exception &e) {
			// Un delta défectueux ne doit pas tuer le thread serveur.
			errorstream << "Factuanti: delta application failed: "
					<< e.what() << std::endl;
		}
	}
	m_applying_deltas = false;
}

std::vector<v3s16> FactoryBridge::drainCyclePositions()
{
	// Move the collected hints out (the Server runs them through the durable
	// batch); the member is left empty for the next poll.
	std::vector<v3s16> positions;
	positions.swap(m_pending_cycle_positions);
	return positions;
}

std::vector<v3s16> FactoryBridge::drainMinerPositions()
{
	// F07: move the collected drill-extraction hints out (the Server runs them
	// through the durable batch as OP_KIND_MINER_EXTRACT); the member is left
	// empty for the next poll.
	std::vector<v3s16> positions;
	positions.swap(m_pending_miner_positions);
	return positions;
}

std::vector<TransferIntentPayloadPod> FactoryBridge::drainTransferIntents()
{
	// F04 step 11: move the collected typed transfer intents out (the Server
	// runs them through the durable batch as OP_KIND_TRANSFER ops; the batch
	// owns the native validation + the approved move + the ACTUAL result).
	std::vector<TransferIntentPayloadPod> intents;
	intents.swap(m_pending_transfers);
	return intents;
}

std::vector<EnergyBurnHint> FactoryBridge::drainEnergyBurns()
{
	// F05/B1: move the collected energy-burn hints out (the Server runs them
	// through the durable batch as OP_KIND_ENERGY_BURN ops; the batch owns the
	// authoritative native fuel decrement + the journal record).
	std::vector<EnergyBurnHint> burns;
	burns.swap(m_pending_energy_burns);
	return burns;
}

void applyNodeChangeDelta(Map &map, IGameDef *gamedef, v3s16 pos,
		const std::string &name)
{
	const NodeDefManager *nodedef = gamedef->getNodeDefManager();
	const content_t id = nodedef->getId(name);
	if (id == CONTENT_IGNORE) {
		warningstream << "Factuanti: NODE_CHANGE to unknown node '"
				<< name << "'" << std::endl;
		return;
	}
	map.setNode(pos, MapNode(id));
	// Persistence + client sync. The event re-enters onMapEditEvent but is
	// ignored there (m_applying_deltas == true), so the Factuanti hooks do
	// not double-run.
	if (MapBlock *block = map.getBlockNoCreateNoEx(getNodeBlockPos(pos)))
		block->raiseModified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_NODE);
	// F04 step 10: delta-driven placement suppresses the map-event hooks,
	// so the ONE generic container storage must run explicitly here — a
	// NODE_CHANGE-placed chest gets the same real lists as a player-placed
	// one. The helper is idempotent and Rust-gated (has_inventory only).
	storeNodeContainerMetadata(map, pos, name,
			gamedef->getItemDefManager());
	MapEditEvent event;
	event.type = MEET_ADDNODE;
	event.setPositionModified(pos);
	event.n = MapNode(id);
	map.dispatchEvent(event);
}

void FactoryBridge::applyDelta(const SimDeltaPod &delta,
		ServerEnvironment *env)
{
	ServerMap &map = env->getServerMap();
	const v3s16 pos(delta.pos.x, delta.pos.y, delta.pos.z);

	switch (delta.delta_type) {
	case DTP_MACHINE_STATE_CHANGE: {
		// État visible pour les formspecs (phase 5). Pas d'événement ni de
		// dirty flag : mis à jour à chaque tick, la source de vérité est
		// côté Rust (pas de persistance en phase 2).
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (meta) {
			const StateChangePayloadPod &p = delta.payload.state_change;
			meta->setString("factory_state", itos(p.new_state));
		}
		break;
	}
	case DTP_MACHINE_PROGRESS: {
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (meta) {
			const ProgressPayloadPod &p = delta.payload.progress;
			meta->setString("factory_progress", itos((s32)p.new_progress));
		}
		break;
	}
	case DTP_CYCLE_COMPLETE: {
		// F04/F07 hint-only workers: a cycle completion — recipe machine or
		// drill alike — is collected as a drained-batch hint; the durable batch
		// (runDrainedBatch) owns the authoritative native+Rust mutation. Drills
		// go to the miner hint list (drained as OP_KIND_MINER_EXTRACT): the
		// batch owns the native deposit decrement + output (native-wins), so
		// the worker never mirrors the cycle and the dual-authority decrement
		// that let two drills duplicate a deposit is gone.
		const NodeDefManager *nodedef =
				env->getGameDef()->getNodeDefManager();
		const std::string name = nodedef->get(map.getNode(pos)).name;
		if (machineTypeFromNodeName(name) == MTP_MINER) {
			m_pending_miner_positions.push_back(pos);
		} else {
			m_pending_cycle_positions.push_back(pos);
		}
		break;
	}
	case DTP_NODE_CHANGE: {
		const char *name = delta.payload.node_change.new_node_name;
		if (!name || !name[0])
			break;
		applyNodeChangeDelta(map, env->getGameDef(), pos, name);
		// Meta-formspec (the stock right-click mechanism): a delta-placed
		// node gets its Rust-built form in the node meta too.
		factuanti::refreshNodeFormspecMeta(m_handle, map, pos,
				env->getGameDef()->getNodeDefManager(),
				env->getGameDef()->getItemDefManager());
		// Container lifecycle (inventory-rust-authority Increment 1d): a
		// delta-placed non-machine container node gets its Rust-
		// authoritative store like a player-placed one — the map-event
		// hooks are suppressed while the deltas apply. Machines keep
		// their inventories in the sim `Machine` arrays (the method
		// skips them: no registration inventory signal).
		if (m_handle) {
			const NodeRegInfoPod reginfo =
					factory_node_registration_info(name);
			if (reginfo.has_inventory && reginfo.machine_type == 255) {
				onContainerNodePlaced(pos, name);
			}
		}
		break;
	}
	// F04 step 11: DTP_INVENTORY_PUT/TAKE are no longer emitted — every
	// native-crossing item move rides a typed DTP_TRANSFER_INTENT hint into
	// the drained batch (OP_KIND_TRANSFER). The delta-type values stay
	// reserved for ABI stability; the C++ adapter applies NO item-move game
	// rules (the old applyInventory path is deleted). Explicit no-op cases
	// keep the switch exhaustive (-Wswitch).
	case DTP_INVENTORY_PUT:
	case DTP_INVENTORY_TAKE:
	case DTP_MINER_EXTRACT_RESERVED:
		break;
	case DTP_BELT_VISUAL_UPDATE: {
		// Phase 3 : représentation visuelle simple — le nombre d'items
		// est stocké dans la meta du node (la texture du belt pourra
		// être changée en fonction, phase 4). La meta est créée à la
		// volée (un belt neuf n'en a pas) et un événement de changement
		// n'est émis que lorsque le compte change — le client (et les
		// scenarii Tier-2) peuvent ainsi observer l'occupation du belt.
		const BeltVisualPayloadPod &p = delta.payload.belt_visual;
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (!meta) {
			meta = new NodeMetadata(
					env->getGameDef()->getItemDefManager());
			map.setNodeMetadata(pos, meta);
		}
		const std::string items = itos(p.item_count);
		if (meta->getString("belt_items") != items) {
			meta->setString("belt_items", items);
			MapEditEvent event;
			event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
			event.setPositionModified(pos);
			map.dispatchEvent(event);
		}
		meta->setString("belt_first_item", itos(p.first_item_id));
		break;
	}
	case DTP_FLUID_STATE_CHANGE: {
		// Phase 4b : type de fluide + niveau de remplissage dans la meta
		// du node (jauge lisible par les formspecs phase 5 et le client).
		// Pas d'événement/dirty flag : l'état des fluides vit dans le
		// core Rust (pas de persistance phase 4b).
		const FluidStatePayloadPod &p = delta.payload.fluid_state;
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (meta) {
			meta->setString("fluid_type", itos(p.fluid_type));
			meta->setString("fluid_level", itos(p.fill_percent));
		}
		break;
	}
	case DTP_TURBINE_POWER_OUTPUT: {
		// Phase 4b : les EU des turbines sont maintenant injectés dans le
		// power grid côté Rust (phase 6) — on loggue encore la production.
		const TurbinePowerPayloadPod &p = delta.payload.turbine_power;
		infostream << "Factuanti: turbines produced " << p.eu_produced
				<< " EU this tick" << std::endl;
		break;
	}
	case DTP_MILESTONE_REACHED: {
		// Phase 6 : jalon atteint — le message est mis en attente ; le
		// Server le diffuse en chat (SendChatMessage broadcast) après
		// pollAndApplyDeltas (le bridge n'a pas accès au Server).
		const MilestonePayloadPod &p = delta.payload.milestone;
		if (p.message)
			m_pending_milestone_messages.emplace_back(p.message);
		break;
	}
	case DTP_TRANSFER_INTENT: {
		// F04 step 11: a typed transfer intent — hint-only. The Server drains
		// these into runDrainedBatch as OP_KIND_TRANSFER ops; the batch owns
		// the native validation (source/dest lists against their preimages),
		// the approved move (field-scoped postimages) and the ACTUAL
		// per-intent result. The C++ adapter NEVER applies an item move
		// natively (the old applyInventory game rules are gone — no silent
		// return, no "lost"/"mismatch" log). Capped: a stuck frontier
		// re-emits its intent every tick while the item waits at source;
		// dropping the oldest hint never loses an item (re-hinted next tick).
		if (m_pending_transfers.size() >= MAX_PENDING_TRANSFERS)
			m_pending_transfers.erase(m_pending_transfers.begin());
		m_pending_transfers.push_back(delta.payload.transfer);
		break;
	}
	case DTP_ENERGY_BURN: {
		// F05/B1: a fueled machine's energy-burn hint (coal generator per-tick
		// re-projection, boiler per boil) — hint-only. The Server drains these
		// into runDrainedBatch as OP_KIND_ENERGY_BURN ops; the batch owns the
		// authoritative native fuel decrement (field-scoped, CAS-revalidated,
		// journaled once; native-wins). The C++ adapter NEVER applies the burn
		// natively — the worker's mirror projection alone would be rolled back
		// by the ~2 Hz native→mirror sync (the infinite-fuel bug). Capped like
		// the transfer hints: a source that keeps re-projecting a burn the
		// batch has not committed yet can never grow without bound (the oldest
		// hints are dropped, re-projected next tick).
		if (m_pending_energy_burns.size() >= MAX_PENDING_ENERGY_BURNS)
			m_pending_energy_burns.erase(m_pending_energy_burns.begin());
		const EnergyBurnPayloadPod &eb = delta.payload.energy_burn;
		EnergyBurnHint hint;
		hint.pos = v3s16(delta.pos.x, delta.pos.y, delta.pos.z);
		hint.slot = eb.slot;
		hint.item_id = eb.item_id;
		hint.count = eb.count;
		m_pending_energy_burns.push_back(hint);
		break;
	}
	}
}

// === Lifecycle des machines (hooks onMapEditEvent) =========================

void FactoryBridge::notifyMachinePlacedBy(v3s16 pos,
		const std::string &player)
{
	if (!m_handle || player.empty())
		return;
	m_pending_machine_owners.emplace_back(pos, player);
	drainPendingMachineOwners();
}

void FactoryBridge::drainPendingMachineOwners()
{
	if (!m_handle)
		return;
	for (auto it = m_pending_machine_owners.begin();
			it != m_pending_machine_owners.end();) {
		if (factory_machine_set_owner(m_handle, it->first.X, it->first.Y,
				it->first.Z, it->second.c_str())) {
			it = m_pending_machine_owners.erase(it);
		} else {
			++it;
		}
	}
}

void FactoryBridge::notifyCraft(const std::string &player,
		const std::string &item, uint32_t count)
{
	if (!m_handle || player.empty())
		return;
	factory_quest_event(m_handle, player.c_str(), 2, itemNameToId(item),
			"", count);
}

void FactoryBridge::notifyHandSwap(const std::string &player,
		uint16_t item_id)
{
	if (!m_handle || player.empty())
		return;
	factory_quest_event(m_handle, player.c_str(), 4, item_id, "", 0);
}

void FactoryBridge::notifyInventorySnapshot(const std::string &player,
		const std::string &item, uint32_t count)
{
	if (!m_handle || player.empty())
		return;
	factory_quest_event(m_handle, player.c_str(), 3, itemNameToId(item),
			"", count);
}

void FactoryBridge::notifyDig(const std::string &player,
		const std::string &node_name)
{
	if (!m_handle || player.empty() || node_name.empty())
		return;
	// kind 0 = node dug (the Rust side queues completions for the drain).
	factory_quest_event(m_handle, player.c_str(), 0, 0, node_name.c_str(), 0);
}

void FactoryBridge::notifyProductionCommit()
{
	if (!m_handle)
		return;
	factory_credit_production(m_handle);
}

std::vector<FactoryBridge::QuestCompletion>
FactoryBridge::drainQuestCompletions()
{
	std::vector<QuestCompletion> out;
	if (!m_handle)
		return out;
	const QuestCompletionPod *pod = factory_quest_drain_completions(m_handle);
	if (!pod)
		return out;
	out.reserve(pod->count);
	for (uint32_t i = 0; i < pod->count; i++) {
		QuestCompletion qc;
		qc.player = pod->players[i] ? pod->players[i] : "";
		qc.quest_id = pod->ids[i];
		qc.title = pod->titles[i] ? pod->titles[i] : "";
		out.push_back(std::move(qc));
	}
	return out;
}

void FactoryBridge::notifyPlayerJoin(const std::string &player)
{
	if (!m_handle || player.empty())
		return;
	factory_guidance_join(m_handle, player.c_str());
}

FactoryBridge::GuidanceView FactoryBridge::getGuidance(
		const std::string &player) const
{
	GuidanceView view{0, 0, 0};
	if (!m_handle || player.empty())
		return view;
	const GuidanceStatePod pod =
			factory_guidance_state(m_handle, player.c_str());
	view.phase = pod.phase;
	view.obj_done = pod.obj_done;
	view.obj_total = pod.obj_total;
	return view;
}

std::string FactoryBridge::phaseName(uint8_t phase) const
{
	const char *name = factory_phase_name(phase);
	return name ? std::string(name) : std::string();
}

std::vector<std::pair<std::string, bool>> FactoryBridge::guidanceObjectives(
		const std::string &player) const
{
	std::vector<std::pair<std::string, bool>> out;
	if (!m_handle || player.empty())
		return out;
	const ObjectiveListPod *pod =
			factory_guidance_objective_list(m_handle, player.c_str());
	if (!pod)
		return out;
	for (uint32_t i = 0; i < pod->count; i++) {
		const char *text = pod->texts[i] ? pod->texts[i] : "";
		out.emplace_back(text, pod->done[i] != 0);
	}
	return out;
}

std::string FactoryBridge::refusalFeedback(const std::string &player,
		uint8_t reason) const
{
	if (!m_handle || player.empty())
		return "";
	// Rust owns the text and the once-per-session dedup; null = nothing to
	// send (unknown reason or already delivered). The pointer is a static
	// NUL-terminated string: copy it before returning.
	const char *text = factory_refusal_feedback(m_handle, player.c_str(), reason);
	return text ? std::string(text) : std::string();
}

uint8_t FactoryBridge::guideFormSubmit(const std::string &player,
		const std::string &fields) const
{
	if (!m_handle)
		return 0;
	return factory_guide_form_submit(m_handle, player.c_str(),
			fields.c_str());
}

std::string FactoryBridge::buildGuideFormspec(
		const std::string &player) const
{
	if (!m_handle || player.empty())
		return "";
	// The guide form is gameplay UI content: Rust builds the string.
	const char *fs = factory_build_guide_formspec(m_handle,
			player.c_str());
	return fs ? std::string(fs) : std::string();
}

void FactoryBridge::onMachinePlaced(v3s16 pos, uint8_t machine_type)
{
	if (!m_handle)
		return;
	factory_add_machine(m_handle, pos.X, pos.Y, pos.Z, machine_type);
	infostream << "Factuanti: machine added to simulation at (" << pos.X
			<< "," << pos.Y << "," << pos.Z << ") type=" << (int)machine_type
			<< std::endl;
}

void FactoryBridge::onMachineRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	// Le Rust ignore silencieusement les positions qui ne sont pas des
	// machines (l'événement MEET_REMOVENODE ne porte pas le node).
	factory_remove_machine(m_handle, pos.X, pos.Y, pos.Z);
	verbosestream << "Factuanti: machine removal requested at (" << pos.X
			<< "," << pos.Y << "," << pos.Z << ")" << std::endl;
}

// Phase 6b : (re)cible la foreuse posée en `pos`. Lit le node en dessous ;
// s'il s'agit d'un gisement, initialise sa meta (pureté déterministe) et
// transmet au core Rust la variante brute correspondant à la pureté, les
// unités restantes et la pureté. Sans gisement : cible effacée (item 0), la
// foreuse s'arrête.
void FactoryBridge::updateMinerTarget(ServerEnvironment *env, v3s16 pos)
{
	if (!m_handle || !env)
		return;

	ServerMap &map = env->getServerMap();
	const NodeDefManager *nodedef = env->getGameDef()->getNodeDefManager();

	const v3s16 below(pos.X, pos.Y - 1, pos.Z);
	const std::string ore_name = nodedef->get(map.getNode(below)).name;

	uint16_t ore_item_id = 0;
	uint32_t remaining = 0;
	uint8_t purity = 50;

	if (isOreNodeName(ore_name)) {
		// F07: first-use init is the drained batch's job now —
		// ensureOreMetadata is retired from the drill path. Compute the
		// deterministic purity and capacity from content + world seed so the
		// drill is operable before any native init; prefer the actual
		// initialized counter when the deposit already carries one (e.g. a
		// prior manual dig).
		purity = computeOrePurity(map.getSeed(), below, ore_name);
		remaining = factory_ore_initial_amount(ore_name.c_str());
		if (NodeMetadata *meta = map.getNodeMetadata(below)) {
			if (meta->contains("ore_remaining")) {
				remaining = (uint32_t)metaGetInt(*meta, "ore_remaining");
			}
			if (meta->contains("ore_purity")) {
				purity = (uint8_t)metaGetInt(*meta, "ore_purity");
			}
		}
		ore_item_id = itemNameToId(oreNameToRawItemName(ore_name, purity));
	}

	factory_set_miner_target(m_handle, pos.X, pos.Y, pos.Z,
			ore_item_id, remaining, purity);
	infostream << "Factuanti: miner at (" << pos.X << "," << pos.Y << ","
			<< pos.Z << ") target ore item=" << ore_item_id
			<< " remaining=" << remaining << " purity=" << (int)purity
			<< std::endl;
}

// Phase 6b : un node de gisement a été retiré (miné par le joueur). Si une
// foreuse est posée au-dessus, sa cible pointe vers un node disparu — on
// efface la cible (la foreuse s'arrête) plutôt que de laisser la simulation
// extraire d'un gisement inexistant.
void FactoryBridge::onOreRemoved(ServerEnvironment *env, v3s16 ore_pos)
{
	if (!m_handle || !env)
		return;

	ServerMap &map = env->getServerMap();
	const NodeDefManager *nodedef = env->getGameDef()->getNodeDefManager();

	const v3s16 above(ore_pos.X, ore_pos.Y + 1, ore_pos.Z);
	const std::string above_name = nodedef->get(map.getNode(above)).name;
	if (above_name.find("miner") == std::string::npos)
		return;
	if (machineTypeFromNodeName(above_name) != MTP_MINER)
		return;

	factory_set_miner_target(m_handle, above.X, above.Y, above.Z,
			0, 0, 0);
	verbosestream << "Factuanti: ore removed under miner at (" << above.X
			<< "," << above.Y << "," << above.Z << ") — target cleared"
			<< std::endl;
}

void FactoryBridge::onBeltPlaced(v3s16 pos, uint8_t direction, uint8_t speed)
{
	if (!m_handle)
		return;
	factory_add_belt(m_handle, pos.X, pos.Y, pos.Z, direction, speed);
	verbosestream << "Factuanti: belt added to simulation at (" << pos.X
			<< "," << pos.Y << "," << pos.Z << ") dir=" << (int)direction
			<< " speed=" << (int)speed << std::endl;
}

void FactoryBridge::onBeltRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	// Le Rust ignore silencieusement les positions qui ne sont pas des
	// belts (l'événement MEET_REMOVENODE ne porte pas le node).
	factory_remove_belt(m_handle, pos.X, pos.Y, pos.Z);
}

void FactoryBridge::onPowerNodePlaced(v3s16 pos, uint8_t node_type,
		uint32_t production, uint32_t demand, uint8_t priority,
		uint32_t capacity)
{
	if (!m_handle)
		return;
	factory_add_power_node(m_handle, pos.X, pos.Y, pos.Z, node_type,
			production, demand, priority, capacity);
	verbosestream << "Factuanti: power node added at (" << pos.X << ","
			<< pos.Y << "," << pos.Z << ") type=" << (int)node_type
			<< std::endl;
}

void FactoryBridge::onPowerNodeRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	// Le Rust ignore silencieusement les positions sans node électrique.
	factory_remove_power_node(m_handle, pos.X, pos.Y, pos.Z);
}

void FactoryBridge::onFluidNodePlaced(v3s16 pos, uint8_t node_type)
{
	if (!m_handle)
		return;
	factory_add_fluid_node(m_handle, pos.X, pos.Y, pos.Z, node_type);
	verbosestream << "Factuanti: fluid node added at (" << pos.X << ","
			<< pos.Y << "," << pos.Z << ") type=" << (int)node_type
			<< std::endl;
}

void FactoryBridge::onFluidNodeRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	// Le Rust ignore silencieusement les positions sans node de fluide.
	factory_remove_fluid_node(m_handle, pos.X, pos.Y, pos.Z);
}

void FactoryBridge::onLogisticsPlaced(v3s16 pos, uint8_t logistics_type,
		uint8_t param2)
{
	if (!m_handle)
		return;
	factory_add_logistics(m_handle, pos.X, pos.Y, pos.Z, logistics_type,
			param2);
	verbosestream << "Factuanti: logistics node added at (" << pos.X << ","
			<< pos.Y << "," << pos.Z << ") type=" << (int)logistics_type
			<< " param2=" << (int)param2 << std::endl;
}

void FactoryBridge::onLogisticsRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	// Le Rust ignore silencieusement les positions sans node logistique.
	factory_remove_logistics(m_handle, pos.X, pos.Y, pos.Z);
}

uint32_t FactoryBridge::getBeltCount() const
{
	if (!m_handle)
		return 0;
	return factory_belt_count(m_handle);
}

uint32_t FactoryBridge::getPowerNetworkCount() const
{
	if (!m_handle)
		return 0;
	return factory_power_network_count(m_handle);
}

uint32_t FactoryBridge::getPowerNodeCount() const
{
	if (!m_handle)
		return 0;
	return factory_power_node_count(m_handle);
}

uint32_t FactoryBridge::getFluidNetworkCount() const
{
	if (!m_handle)
		return 0;
	return factory_fluid_network_count(m_handle);
}

uint32_t FactoryBridge::getFluidNodeCount() const
{
	if (!m_handle)
		return 0;
	return factory_fluid_node_count(m_handle);
}

uint32_t FactoryBridge::getLogisticsCount() const
{
	if (!m_handle)
		return 0;
	return factory_logistics_count(m_handle);
}

// === API machines (phase 5) =================================================

bool FactoryBridge::setMachineRecipe(v3s16 pos, uint16_t recipe_id)
{
	if (!m_handle)
		return false;
	return factory_set_recipe(m_handle, pos.X, pos.Y, pos.Z, recipe_id);
}

// F04 step 12: machinePutInput / machineTakeOutput are DELETED — the
// per-machine inventory mutators were a direct mirror path outside the
// drained batch. Machine inventory moves ride OP_KIND_TRANSFER and the
// commit reconciles the mirrors.

double FactoryBridge::benchmarkMachines(uint32_t count, uint32_t ticks)
{
	return factory_benchmark_machines(count, ticks);
}

double FactoryBridge::benchmarkBelts(uint32_t count, uint32_t ticks)
{
	return factory_benchmark_belts(count, ticks);
}

double FactoryBridge::benchmarkPower(uint32_t count)
{
	return factory_benchmark_power(count);
}

double FactoryBridge::benchmarkFluids(uint32_t count, uint32_t ticks)
{
	return factory_benchmark_fluids(count, ticks);
}

// === Phase 6 : contenu ======================================================

void FactoryBridge::setTimeOfDay(float time_of_day)
{
	if (!m_handle)
		return;
	factory_set_time_of_day(m_handle, time_of_day);
}

void FactoryBridge::noteOreMined(uint16_t ore_item_id)
{
	if (!m_handle)
		return;
	factory_note_ore_mined(m_handle, ore_item_id);
}

void FactoryBridge::noteNodeBuilt(const std::string &node_name)
{
	if (!m_handle)
		return;
	factory_note_node_built(m_handle, node_name.c_str());
}

bool FactoryBridge::nodeUnlocked(const std::string &node_name) const
{
	if (!m_handle)
		return false; // fail closed on the Factuanti surface
	return factory_node_unlocked_locked(m_handle, node_name.c_str()) != 0;
}

bool FactoryBridge::itemUnlocked(const std::string &item_name) const
{
	if (!m_handle)
		return false; // fail closed on the Factuanti surface
	return factory_item_unlocked_locked(m_handle, item_name.c_str()) != 0;
}

std::vector<std::string> FactoryBridge::drainMilestoneMessages()
{
	std::vector<std::string> messages;
	messages.swap(m_pending_milestone_messages);
	return messages;
}

// === Engine-side default digging (phase 6 / F07) ============================

FactuantiDigResult digFactuantiNode(ServerEnvironment *env, PlayerSAO *digger,
		v3s16 pos, FactoryBridge *bridge,
		NativePersistenceAdapter *persistence)
{
	if (!env || !digger)
		return FactuantiDigResult::NotFactuanti;

	ServerMap &map = env->getServerMap();

	// Is this a Factuanti node? (info registered from Rust)
	MapNode node = map.getNode(pos);
	const NodeDefManager *ndef = env->getGameDef()->getNodeDefManager();
	const std::string name = ndef->get(node).name;
	const NodeFactuantiInfo *info = getNodeFactuantiInfo(name);
	if (!info)
		return FactuantiDigResult::NotFactuanti; // non-Factuanti: unchanged

	const IItemDefManager *itemdef = env->getGameDef()->getItemDefManager();

	// --- Forest & tools wave: the engine dig rules gate Factuanti nodes -----
	// getDigParams decides diggability from the node groups (the ore
	// deposits carry dig_immediate = 0) and the wielded tool's group caps;
	// a dig that is not diggable with the tool NOR the bare hand is refused
	// before any mutation — the ore gate (pickaxe required) is authoritative
	// on this native path in every mode (the multiplayer anti-cheat path
	// already refuses such digs before the call). The engine wear formula
	// (DigParams.wear) is applied to the wielded tool on success only.
	ItemStack selected_item, hand_item;
	const ItemStack tool_item =
			digger->getWieldedItem(&selected_item, &hand_item);
	const ToolCapabilities &toolcap =
			tool_item.getToolCapabilities(itemdef, &hand_item);
	DigParams dig_params = getDigParams(ndef->get(node).groups,
			&toolcap, tool_item.wear);
	if (!dig_params.diggable) {
		// The engine fallback: the bare hand.
		dig_params = getDigParams(ndef->get(node).groups,
				&hand_item.getToolCapabilities(itemdef));
	}
	if (!dig_params.diggable) {
		infostream << "Factuanti: dig refused — " << name << " at ("
				<< pos.X << "," << pos.Y << "," << pos.Z
				<< ") is not diggable with the wielded tool" << std::endl;
		return FactuantiDigResult::RefusedNotDiggable;
	}
	// Tool wear: the wielded pickaxe loses durability per successful dig;
	// a tool that overflows its wear is removed by ItemStack::addWear.
	auto apply_tool_wear = [&]() {
		if (dig_params.wear > 0 && !selected_item.empty()) {
			if (selected_item.addWear(
					static_cast<s32>(dig_params.wear), itemdef))
				digger->setWieldedItem(selected_item);
		}
	};
	// Write-through (inventory-rust-authority Increment 2b, amendment A2):
	// a successful dig mutated the player's native inventory (the batch
	// player yield, the dig drops, the tool wear) — push the player's
	// lists into the Rust store so the authority never goes stale behind
	// the native write (no-op when the player has no store).
	auto write_through_player = [&]() {
		if (bridge && bridge->isInitialized()) {
			factuanti::pushPlayerListsToStore(bridge->getHandle(),
					digger->getInventory(), digger->getGUID());
		}
	};

	// --- Ore deposits: the locked drained batch is the single authority -----
	// F07: the manual dig routes through `factory_batch_prepare_locked` /
	// `factory_batch_commit_locked` under `SimWriteTransaction`. Rust owns the
	// dig DECISION (full-inventory preflight, first-use init, depletion,
	// discovery); the engine keeps inventory STORAGE and applies the batch's
	// player yield + deposit counter postimages atomically under the batch CAS.
	// The node is KEPT on every outcome (the node→stone transition is a
	// separate increment), so the caller's prediction fixup reverts a predicted
	// removal. DiscoverOre and the exhausted-deposit miner clear happen inside
	// the Rust commit.
	if (isOreNodeName(name)) {
		if (!persistence) {
			// No persistence adapter: fail closed (never mutate outside the
			// batch — the deposit stays untouched).
			return FactuantiDigResult::RefusedEmpty;
		}
		// The digger's canonical player store key is the player name (the GUID).
		const std::string player_key = digger->getGUID();
		if (player_key.empty() || player_key.size() > 64) {
			warningstream << "Factuanti: manual dig refused — player name "
					"unusable as a store key" << std::endl;
			return FactuantiDigResult::RefusedEmpty;
		}
		if (name.size() > sizeof(FactoryBatchOpPod().ore_name)) {
			// Defensive: ore node names are Rust content constants well under
			// the buffer; an over-long name fails closed (never truncate — a
			// truncated name would misresolve the deposit identity).
			warningstream << "Factuanti: manual dig refused — ore node name "
					"too long for the op buffer" << std::endl;
			return FactuantiDigResult::RefusedEmpty;
		}

		FactoryBatchOpPod op;
		std::memset(&op, 0, sizeof(op));
		op.kind = 2; // OP_KIND_MANUAL_DIG
		op.x = pos.X;
		op.y = pos.Y;
		op.z = pos.Z;
		op.player_key_len = static_cast<uint32_t>(player_key.size());
		std::memcpy(op.player_key, player_key.data(), player_key.size());
		op.ore_name_len = static_cast<uint32_t>(name.size());
		std::memcpy(op.ore_name, name.data(), name.size());

		DrainedBatchOutcome outcome;
		const bool committed =
				persistence->runDrainedBatch({op}, &outcome);

		// Map the batch decision to the dig result. A non-committed batch
		// (refusal, CAS mismatch, save or readback failure) mutates nothing and
		// keeps the node — fail closed.
		switch (outcome.manual_dig_decision) {
		case 1: // Extract
			if (committed) {
				// The pickaxe wore down on this dig (forest & tools wave).
				apply_tool_wear();
				write_through_player();
				return FactuantiDigResult::OreExtracted;
			}
			break; // planned but not committed: fail closed, node kept.
		case 2: // RefusedInventoryFull
			return FactuantiDigResult::RefusedInventoryFull;
		default: // 3 = RefusedEmpty, 0 = corrupt/none: fail closed.
			break;
		}
		return FactuantiDigResult::RefusedEmpty;
	}

	// --- Non-ore Factuanti nodes: remove-and-drop dig -----------------------
	// removeNodeWithEvent dispatches MEET_REMOVENODE -> Rust simulation
	// cleanup (machines/belts/logistics/power/fluids), which destroys the
	// authoritative container store — so the container mirror contents must
	// be collected BEFORE the removal. The node metadata is the transport
	// mirror of the container lists (rebuildContainerMirror keeps it fresh),
	// and the contents drop with the node into the digger's inventory (game
	// design 2026-12-30: a destroyed machine/chest returns what it held,
	// same direct-to-inventory path as the node's own drop below).
	std::vector<ItemStack> container_drops;
	{
		NodeMetadata *meta = map.getNodeMetadata(pos);
		Inventory *meta_inv = meta ? meta->getInventory() : nullptr;
		if (meta_inv) {
			static const char *const CONTAINER_LISTS[2] = {"input", "output"};
			for (const char *list_name : CONTAINER_LISTS) {
				InventoryList *list = meta_inv->getList(list_name);
				if (!list)
					continue;
				for (u32 i = 0; i < list->getSize(); i++) {
					const ItemStack &stack = list->getItem(i);
					if (!stack.empty())
						container_drops.push_back(stack);
				}
			}
		}
	}

	map.removeNodeWithEvent(pos);

	std::string drop_name;
	if (info->drop_item_id == -1) {
		drop_name = name; // the node itself (the node's item)
	} else if (info->drop_item_id > 0 && bridge) {
		drop_name = bridge->itemIdToName(info->drop_item_id);
	}

	if (!drop_name.empty() && itemdef->isKnown(drop_name) &&
			factory_item_id_from_name(drop_name.c_str()) != 0) {
		const ItemStack drop_stack(drop_name, 1, 0, itemdef);
		Inventory *inv = digger->getInventory();
		if (inv) {
			const ItemStack leftover = inv->addItem("main", drop_stack);
			if (!leftover.empty()) {
				warningstream << "Factuanti: inventory full while digging "
						<< name << " — " << leftover.count << " "
						<< drop_name << " lost" << std::endl;
			}
		}
	} else if (!drop_name.empty() && itemdef->isKnown(drop_name)) {
		// Non-obtainable terrain node (item_ref None — dirt, dirt with
		// grass, cobble): the store cannot represent the item, and a
		// native self-drop would poison the write-through. Drop nothing.
		verbosestream << "Factuanti: dig drop '" << drop_name
				<< "' is not registry-representable — nothing dropped"
				<< std::endl;
	} else if (!drop_name.empty()) {
		warningstream << "Factuanti: dig drop '" << drop_name
				<< "' is not a known item" << std::endl;
	}

	// Chance drop (forest & tools wave: tree trunk/leaves → sapling):
	// rolled per dig, same inventory path as the main drop.
	if (info->drop_chance_percent > 0 &&
			info->drop_chance_item_id > 0 && bridge) {
		const std::string chance_name =
				bridge->itemIdToName(info->drop_chance_item_id);
		if (!chance_name.empty() && itemdef->isKnown(chance_name)) {
			static thread_local std::mt19937 chance_rng{
					std::random_device{}()};
			std::uniform_int_distribution<u32> roll(0, 99);
			if (roll(chance_rng) < info->drop_chance_percent) {
				const ItemStack drop_stack(chance_name, 1, 0, itemdef);
				Inventory *inv = digger->getInventory();
				if (inv) {
					const ItemStack leftover =
							inv->addItem("main", drop_stack);
					if (!leftover.empty()) {
						warningstream << "Factuanti: inventory full while "
								<< "digging " << name << " — "
								<< leftover.count << " " << chance_name
								<< " lost" << std::endl;
					}
				}
			}
		}
	}

	// Container contents: every non-empty mirror slot drops with the node
	// (game design 2026-12-30). Same direct-to-inventory path as the node's
	// own drop; a full inventory loses the leftovers with a warning, exactly
	// as the node drop above does.
	if (!container_drops.empty()) {
		Inventory *inv = digger->getInventory();
		for (const ItemStack &stack : container_drops) {
			if (!inv)
				break;
			const ItemStack leftover = inv->addItem("main", stack);
			if (!leftover.empty()) {
				warningstream << "Factuanti: inventory full while digging "
						<< name << " — " << leftover.count << " "
						<< stack.name << " lost" << std::endl;
			}
		}
	}

	// The dig succeeded: the wielded tool wore down (pickaxe durability).
	apply_tool_wear();
	write_through_player();

	return FactuantiDigResult::Dug;
}

// === Phase 5 : formspecs UI =================================================

std::string FactoryBridge::getNodeFormspec(v3s16 pos,
		const std::string &node_name) const
{
	if (!m_handle)
		return "";
	const char *fs = factory_get_node_formspec(m_handle, pos.X, pos.Y,
			pos.Z, node_name.c_str());
	return fs ? std::string(fs) : std::string();
}

std::string FactoryBridge::getNodeFormspecFor(v3s16 pos,
		const std::string &node_name, const std::string &player) const
{
	if (!m_handle)
		return "";
	// Self-heal: a machine node whose sim record is missing (missed map-edit
	// hook, hot-placed node) is registered on the fly so right-click always
	// opens its form instead of "nothing happens".
	const uint8_t mtype = machineTypeFromNodeName(node_name);
	if (mtype != 255 &&
			!factory_machine_exists(m_handle, pos.X, pos.Y, pos.Z))
		factory_add_machine(m_handle, pos.X, pos.Y, pos.Z, mtype);
	const char *fs = factory_get_node_formspec_for(m_handle, pos.X, pos.Y,
			pos.Z, node_name.c_str(), player.c_str());
	return fs ? std::string(fs) : std::string();
}

bool FactoryBridge::submitFormspecFields(v3s16 pos,
		const std::string &fields) const
{
	if (!m_handle)
		return false;
	return factory_handle_formspec_submit(m_handle, pos.X, pos.Y, pos.Z,
			fields.c_str());
}

// === Container content FFI (inventory-rust-authority Increment 1c) ==========
//
// Thin wrappers over the guarded container entries — the Rust store is the
// sole authority for container content (roadmap amendment A1); the native
// NodeMetadata inventories are transport mirrors rebuilt from these reads.

bool FactoryBridge::containerInfo(v3s16 pos, FactoryContainerInfoPod &out) const
{
	if (!m_handle)
		return false;
	return factory_container_info(m_handle, pos.X, pos.Y, pos.Z, &out);
}

bool FactoryBridge::containerCreate(v3s16 pos,
		const FactoryContainerListSpecPod *specs, uint32_t n_lists) const
{
	if (!m_handle)
		return false;
	return factory_container_create(m_handle, pos.X, pos.Y, pos.Z, n_lists,
			specs);
}

bool FactoryBridge::containerRemove(v3s16 pos) const
{
	if (!m_handle)
		return false;
	return factory_container_remove(m_handle, pos.X, pos.Y, pos.Z);
}

bool FactoryBridge::containerAt(v3s16 pos) const
{
	if (!m_handle)
		return false;
	return factory_container_at(m_handle, pos.X, pos.Y, pos.Z);
}

uint32_t FactoryBridge::readContainerLocked(v3s16 pos, uint32_t list_index,
		FactoryContainerSlotPod *out_slots, uint32_t cap) const
{
	if (!m_handle)
		return UINT32_MAX;
	return factory_read_container_locked(m_handle, pos.X, pos.Y, pos.Z,
			list_index, out_slots, cap);
}

bool FactoryBridge::applyContainerPlayerActionLocked(v3s16 pos,
		const char *player_key, const FactoryContainerActionPod &action,
		FactoryContainerActionResultPod &out) const
{
	if (!m_handle)
		return false;
	return factory_apply_container_player_action_locked(m_handle, player_key,
			pos.X, pos.Y, pos.Z, &action, &out);
}

// === Player inventory FFI (inventory-rust-authority Increment 2a) ==========

bool FactoryBridge::playerInventoryAt(const std::string &player_key) const
{
	if (!m_handle)
		return false;
	return factory_player_inventory_at(m_handle, player_key.c_str());
}

bool FactoryBridge::playerInventoryCreate(const std::string &player_key,
		const FactoryPlayerListSpecPod *specs, uint32_t n_lists) const
{
	if (!m_handle)
		return false;
	return factory_player_inventory_create(m_handle, player_key.c_str(),
			n_lists, specs);
}

bool FactoryBridge::playerInventorySeed(const std::string &player_key,
		const std::string &list_name, const FactoryContainerSlotPod *slots,
		uint32_t n_slots) const
{
	if (!m_handle)
		return false;
	return factory_player_inventory_seed(m_handle, player_key.c_str(),
			list_name.c_str(), slots, n_slots);
}

uint32_t FactoryBridge::readPlayerInventoryLocked(
		const std::string &player_key, const std::string &list_name,
		FactoryContainerSlotPod *out_slots, uint32_t cap) const
{
	if (!m_handle)
		return UINT32_MAX;
	return factory_player_inventory_read_locked(m_handle,
			player_key.c_str(), list_name.c_str(), out_slots, cap);
}

bool FactoryBridge::applyPlayerInventoryActionLocked(
		const std::string &player_key, const FactoryPlayerActionPod &action,
		FactoryPlayerActionResultPod &out) const
{
	if (!m_handle)
		return false;
	return factory_player_inventory_action_locked(m_handle,
			player_key.c_str(), &action, &out);
}

bool FactoryBridge::craftPredictLocked(const std::string &player_key,
		FactoryPlayerCraftResultPod &out) const
{
	if (!m_handle)
		return false;
	return factory_player_craft_predict_locked(m_handle, player_key.c_str(),
			&out);
}

bool FactoryBridge::craftApplyLocked(const std::string &player_key,
		FactoryPlayerCraftResultPod &out) const
{
	if (!m_handle)
		return false;
	return factory_player_craft_apply_locked(m_handle, player_key.c_str(),
			&out);
}

// === Container node lifecycle (inventory-rust-authority Increment 1d) =======

void FactoryBridge::onContainerNodePlaced(v3s16 pos,
		const std::string &nodename)
{
	if (!m_handle)
		return;
	// The list sizes come from the node registration infos — the same
	// source `createMachineMetadata` reads (the registry-driven sizes).
	const NodeFactuantiInfo *info = getNodeFactuantiInfo(nodename);
	if (!info || !info->has_inventory)
		return;
	FactoryContainerListSpecPod specs[2];
	uint32_t n = 0;
	if (info->inventory_input_size > 0 && info->inventory_input_size <= UINT16_MAX) {
		specs[n].list_index = 0;
		specs[n].size = info->inventory_input_size;
		++n;
	}
	if (info->inventory_output_size > 0 &&
			info->inventory_output_size <= UINT16_MAX) {
		specs[n].list_index = 1;
		specs[n].size = info->inventory_output_size;
		++n;
	}
	if (n == 0)
		return;
	factory_container_create(m_handle, pos.X, pos.Y, pos.Z, n, specs);
}

void FactoryBridge::onContainerNodeRemoved(v3s16 pos)
{
	if (!m_handle)
		return;
	factory_container_remove(m_handle, pos.X, pos.Y, pos.Z);
}

// === Phase 5c : transport de commandes générique (F02) =====================

// Trampoline : copie les chaînes du callback Rust dans le CommandResult de
// l'appelant. Les pointeurs ne sont valides que pendant l'appel synchrone.
static void commandResponseTrampoline(void *user_data, const char *chat,
		const char *formspec, const char *formname)
{
	auto *result = static_cast<CommandResult *>(user_data);
	if (chat)
		result->chat = chat;
	if (formspec)
		result->formspec = formspec;
	if (formname)
		result->formname = formname;
}

bool FactoryBridge::dispatchCommand(const std::string &command,
		const std::string &args, uint32_t peer_id, CommandResult &out) const
{
	if (!m_handle)
		return false;
	out = CommandResult();
	return factory_dispatch_command(m_handle, command.c_str(), args.c_str(),
			peer_id, &out, commandResponseTrampoline);
}

std::string FactoryBridge::commandRequiredPriv(const std::string &command) const
{
	// F02 step 4: the priv registry strings are short; a 64-byte buffer holds
	// any priv name. The FFI NUL-terminates into the buffer and returns the
	// true length (0 = no gate).
	char buf[64];
	buf[0] = '\0';
	factory_command_required_priv(command.c_str(), buf, sizeof(buf));
	return std::string(buf);
}

// Increment 3a: the mutating-command trampoline — the base response fields
// plus the mutation report. Increment 3b-i adds the two-phase /give report
// (awaiting_target_bootstrap + affected_player_chat).
static void commandResponseMutTrampoline(void *user_data, const char *chat,
		const char *formspec, const char *formname, uint8_t inventory_mutated,
		const char *affected_player, uint8_t awaiting_target_bootstrap,
		const char *affected_player_chat)
{
	auto *result = static_cast<CommandResult *>(user_data);
	if (chat)
		result->chat = chat;
	if (formspec)
		result->formspec = formspec;
	if (formname)
		result->formname = formname;
	result->inventory_mutated = inventory_mutated != 0;
	if (affected_player)
		result->affected_player = affected_player;
	result->awaiting_target_bootstrap = awaiting_target_bootstrap != 0;
	if (affected_player_chat)
		result->affected_player_chat = affected_player_chat;
}

bool FactoryBridge::dispatchCommandMut(const std::string &command,
		const std::string &args, const std::string &player_key,
		uint32_t peer_id, uint32_t wield_index, CommandResult &out) const
{
	if (!m_handle)
		return false;
	out = CommandResult();
	return factory_dispatch_command_mut_locked(m_handle, command.c_str(),
			args.c_str(), player_key.c_str(), peer_id, wield_index, &out,
			commandResponseMutTrampoline);
}

bool FactoryBridge::commandIsRegistered(const std::string &command) const
{
	if (!m_handle)
		return false;
	return factory_command_is_registered(command.c_str());
}

bool FactoryBridge::commandMutates(const std::string &command) const
{
	if (!m_handle)
		return false;
	return factory_command_mutates(command.c_str());
}

uint64_t FactoryBridge::nextSessionNonce()
{
	// F02 step 3: a monotonic, never-reused nonce. Uniqueness among live
	// sessions is the requirement; the peer/kind/last-shown binding (not the
	// nonce) is the security boundary against forgery.
	return ++m_session_nonce_counter;
}


bool vetoInventoryAction(const FactoryBridge *bridge,
		const InventoryAction *action)
{
	if (!action) {
		return false;
	}
	// Collect the NODEMETA locations with their role (0 = source/take,
	// 1 = destination/put). Player and detached locations are engine-owned
	// (check_inv_access already covered them) and never reach Rust.
	struct Query {
		v3s16 pos;
		std::string list;
		uint32_t role;
	};
	std::vector<Query> queries;
	auto collect = [&queries](const InventoryLocation &loc,
			const std::string &list, uint32_t role) {
		if (loc.type == InventoryLocation::NODEMETA) {
			queries.push_back(Query{loc.p, list, role});
		}
	};
	switch (action->getType()) {
	case IAction::Move: {
		const auto *move_action = static_cast<const IMoveAction *>(action);
		collect(move_action->from_inv, move_action->from_list, 0);
		collect(move_action->to_inv, move_action->to_list, 1);
		break;
	}
	case IAction::Drop: {
		const auto *drop_action = static_cast<const IDropAction *>(action);
		collect(drop_action->from_inv, drop_action->from_list, 0);
		break;
	}
	case IAction::Craft: {
		const auto *craft_action = static_cast<const ICraftAction *>(action);
		collect(craft_action->craft_inv, std::string(), 1);
		break;
	}
	default:
		break;
	}
	if (queries.empty()) {
		return true; // no Factuanti surface in this action
	}
	if (!bridge || !bridge->getHandle()) {
		return false; // fail closed on the Factuanti surface.
	}
	for (const Query &query : queries) {
		FactoryInventoryVetoPod pod;
		std::memset(&pod, 0, sizeof(pod));
		pod.x = query.pos.X;
		pod.y = query.pos.Y;
		pod.z = query.pos.Z;
		const size_t n =
				std::min(query.list.size(), sizeof(pod.list_name) - 1);
		std::memcpy(pod.list_name, query.list.data(), n);
		pod.role = query.role;
		if (factory_inventory_edit_veto_locked(bridge->getHandle(),
					&pod) == 0) {
			return false;
		}
	}
	return true;
}

bool vetoCraftAction(const FactoryBridge *bridge, InventoryManager *mgr,
		IGameDef *gamedef, const ICraftAction &action)
{
	if (!mgr || !gamedef) {
		return true; // engine-owned failure path (apply logs it)
	}
	Inventory *inv = mgr->getInventory(action.craft_inv);
	if (!inv) {
		return true; // ICraftAction::apply logs the missing inventory
	}
	InventoryList *grid = inv->getList("craft");
	if (!grid) {
		return true; // no craft grid: nothing Factuanti to gate
	}

	// The grid contents (item names) — the shapeless recipes match per
	// slot, so the grid IS the recipe's input multiset.
	std::vector<std::string> grid_names;
	for (u32 i = 0; i < grid->getSize(); i++) {
		const ItemStack &stack = grid->getItem(i);
		if (stack.count > 0)
			grid_names.push_back(stack.name);
	}

	// The engine's own matcher — the same function ICraftAction::apply
	// uses (no second matcher, no semantics drift). No match → nothing to
	// craft → allow.
	ItemStack result;
	std::vector<ItemStack> output_replacements;
	if (!getCraftingResult(inv, result, output_replacements, false, gamedef))
		return true;

	if (!bridge || !bridge->getHandle()) {
		// Fail closed on the Factuanti surface (a matched craft with no
		// bridge cannot be unlock-checked).
		return false;
	}

	// F10 rule U2: every grid input and the result must be unlocked. Items
	// unknown to the Factuanti registry are engine-owned (itemUnlocked
	// returns true for them — the veto never gates vanilla content).
	for (const std::string &name : grid_names) {
		if (!bridge->itemUnlocked(name))
			return false;
	}
	return bridge->itemUnlocked(result.name);
}

} // namespace factuanti