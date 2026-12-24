#include "factory_bridge.h"

#include "environment.h"
#include "factuanti/node_registration.h"
#include "factuanti/ore_registration.h"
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
	// MachineType value (0-9), or 255 for a non-machine/unknown node.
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

	// F04 drained-batch live path: start each poll with a fresh hint set. The
	// Server drains these into runDrainedBatch right after this call; clearing
	// here also bounds the set if no persistence adapter drains it.
	m_pending_cycle_positions.clear();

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
		// F04 hint-only worker: a recipe-machine cycle completion is collected
		// as a drained-batch hint — the durable batch (runDrainedBatch) owns the
		// authoritative native+Rust mutation. Miners keep the eager native
		// deposit/output path until F07 (WP4) reworks deposit authority.
		const NodeDefManager *nodedef =
				env->getGameDef()->getNodeDefManager();
		const std::string name = nodedef->get(map.getNode(pos)).name;
		if (machineTypeFromNodeName(name) == MTP_MINER) {
			applyCycleComplete(delta, env);
		} else {
			m_pending_cycle_positions.push_back(pos);
		}
		break;
	}
	case DTP_NODE_CHANGE: {
		const char *name = delta.payload.node_change.new_node_name;
		if (!name || !name[0])
			break;
		const NodeDefManager *nodedef = env->getGameDef()->getNodeDefManager();
		const content_t id = nodedef->getId(name);
		if (id == CONTENT_IGNORE) {
			warningstream << "Factuanti: NODE_CHANGE to unknown node '"
					<< name << "'" << std::endl;
			break;
		}
		map.setNode(pos, MapNode(id));
		// Persistance + sync client. L'événement repassera par
		// onMapEditEvent mais sera ignoré (m_applying_deltas == true).
		if (MapBlock *block = map.getBlockNoCreateNoEx(getNodeBlockPos(pos)))
			block->raiseModified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_NODE);
		MapEditEvent event;
		event.type = MEET_ADDNODE;
		event.setPositionModified(pos);
		event.n = MapNode(id);
		map.dispatchEvent(event);
		break;
	}
	case DTP_INVENTORY_PUT:
	case DTP_INVENTORY_TAKE:
		applyInventory(delta, env);
		break;
	case DTP_BELT_VISUAL_UPDATE: {
		// Phase 3 : représentation visuelle simple — le nombre d'items
		// est stocké dans la meta du node (la texture du belt pourra
		// être changée en fonction, phase 4). Pas d'événement/dirty flag :
		// les items vit dans le core Rust (pas de persistance phase 3).
		const BeltVisualPayloadPod &p = delta.payload.belt_visual;
		NodeMetadata *meta = map.getNodeMetadata(pos);
		if (meta) {
			meta->setString("belt_items", itos(p.item_count));
			meta->setString("belt_first_item", itos(p.first_item_id));
		}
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
	}
}

// Consomme `count` d'un item dans la liste "input" de la vue C++ — miroir
// de la consommation déjà effectuée par la simulation Rust.
static void consumeInputStack(const FactoryBridge &bridge, Inventory *inv,
		uint16_t item_id, uint16_t count, v3s16 pos)
{
	if (item_id == 0 || count == 0)
		return;

	const std::string item_name = bridge.itemIdToName(item_id);
	if (item_name.empty()) {
		warningstream << "Factuanti: CycleComplete: unknown input item id "
				<< item_id << std::endl;
		return;
	}

	InventoryList *list = inv->getList("input");
	if (!list) {
		warningstream << "Factuanti: CycleComplete: node at (" << pos.X
				<< "," << pos.Y << "," << pos.Z
				<< ") has no \"input\" list" << std::endl;
		return;
	}

	bool consumed = false;
	for (u32 i = 0; i < list->getSize(); i++) {
		ItemStack &stack = list->getItem(i);
		if (stack.name == item_name && stack.count >= count) {
			stack.count -= count;
			if (stack.count == 0)
				list->deleteItem(i);
			consumed = true;
			break;
		}
	}
	if (!consumed) {
		// Vue désynchronisée de la simulation Rust : on signale au lieu
		// d'inventer de la matière.
		warningstream << "Factuanti: CycleComplete: input not found in node "
				"metadata view at (" << pos.X << "," << pos.Y << ","
				<< pos.Z << ")" << std::endl;
	}
}

// Ajoute `count` d'un item dans la liste "output" de la vue C++.
static void produceOutputStack(const FactoryBridge &bridge, Inventory *inv,
		uint16_t item_id, uint16_t count, v3s16 pos,
		const IItemDefManager *itemdef)
{
	if (item_id == 0 || count == 0)
		return;

	const std::string item_name = bridge.itemIdToName(item_id);
	if (item_name.empty()) {
		warningstream << "Factuanti: CycleComplete: unknown output item id "
				<< item_id << std::endl;
		return;
	}

	InventoryList *list = inv->getList("output");
	if (!list) {
		warningstream << "Factuanti: CycleComplete: node at (" << pos.X
				<< "," << pos.Y << "," << pos.Z
				<< ") has no \"output\" list" << std::endl;
		return;
	}

	const ItemStack produced(item_name, count, 0, itemdef);
	const ItemStack leftover = list->addItem(produced);
	if (!leftover.empty()) {
		warningstream << "Factuanti: CycleComplete: output list full, "
				<< leftover.count << " " << item_name << " lost" << std::endl;
	}
}

void FactoryBridge::applyCycleComplete(const SimDeltaPod &delta,
		ServerEnvironment *env)
{
	const CyclePayloadPod &cycle = delta.payload.cycle;
	const v3s16 pos(delta.pos.x, delta.pos.y, delta.pos.z);

	ServerMap &map = env->getServerMap();
	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta) {
		// Machine déjà retirée (ou jamais créées) : on ignore le delta.
		return;
	}

	Inventory *inv = meta->getInventory();
	if (!inv)
		return;

	const IItemDefManager *itemdef = env->getGameDef()->getItemDefManager();

	// Phase 6b / F11: up to 4 inputs and 4 outputs per cycle (purification:
	// concentrate + gangue; solar: glass + silver + copper). The Rust machine
	// has already mutated its state — this is only the C++ view mirror.
	consumeInputStack(*this, inv, cycle.input_item_0, cycle.input_count_0,
			pos);
	consumeInputStack(*this, inv, cycle.input_item_1, cycle.input_count_1,
			pos);
	consumeInputStack(*this, inv, cycle.input_item_2, cycle.input_count_2,
			pos);
	consumeInputStack(*this, inv, cycle.input_item_3, cycle.input_count_3,
			pos);
	produceOutputStack(*this, inv, cycle.output_item_0, cycle.output_count_0,
			pos, itemdef);
	produceOutputStack(*this, inv, cycle.output_item_1, cycle.output_count_1,
			pos, itemdef);
	produceOutputStack(*this, inv, cycle.output_item_2, cycle.output_count_2,
			pos, itemdef);
	produceOutputStack(*this, inv, cycle.output_item_3, cycle.output_count_3,
			pos, itemdef);

	// Persistance (dirty flag) + sync client via la file d'événements.
	MapEditEvent event;
	event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
	event.setPositionModified(pos);
	map.dispatchEvent(event);

	// Phase 6b : foreuse — miroir de l'épuisement du gisement (node en
	// dessous), remplacé par de la pierre quand il est à sec.
	const NodeDefManager *nodedef = env->getGameDef()->getNodeDefManager();
	const std::string machine_name = nodedef->get(map.getNode(pos)).name;
	if (machine_name.find("miner") != std::string::npos)
		applyMinerOreDepletion(env, pos);
}

// F07/6b: decrement the native ore counter under the drill and, when the
// deposit is exhausted, replace the node with stone and clear the drill. The
// node metadata (ore_remaining) is the single storage-of-record counter; this
// adapter is the only native decrementer on the drill path. A successful
// extraction reports discovery with the deposit's base resource id (never the
// raw grade id); refusals and the exhausted deposit report nothing.
void FactoryBridge::applyMinerOreDepletion(ServerEnvironment *env,
		v3s16 machine_pos)
{
	ServerMap &map = env->getServerMap();
	const NodeDefManager *nodedef = env->getGameDef()->getNodeDefManager();

	const v3s16 ore_pos(machine_pos.X, machine_pos.Y - 1, machine_pos.Z);
	const std::string ore_name = nodedef->get(map.getNode(ore_pos)).name;
	if (!isOreNodeName(ore_name))
		return;

	NodeMetadata *meta = map.getNodeMetadata(ore_pos);
	if (!meta || !meta->contains("ore_remaining"))
		return;

	s32 remaining = metaGetInt(*meta, "ore_remaining");
	if (remaining <= 0)
		return;
	remaining--;
	metaSetInt(*meta, "ore_remaining", remaining);

	// F07/6b.4: a successful drill extraction records discovery with the
	// deposit's base resource id. noteOreMined is idempotent, so firing it on
	// every cycle triggers the DiscoverOre milestone exactly once.
	if (const NodeFactuantiInfo *ore_info = getNodeFactuantiInfo(ore_name)) {
		if (ore_info->drop_item_id > 0)
			noteOreMined((uint16_t)ore_info->drop_item_id);
	}

	if (remaining == 0) {
		// Exhausted deposit: the node becomes normal stone and its metadata
		// is removed (a node placed here later starts fresh). Clear the drill
		// target so its derived mirror stops at zero and it cannot keep
		// producing from the now-stone node.
		const content_t stone_id = nodedef->getId("factuanti:stone");
		if (stone_id != CONTENT_IGNORE) {
			map.setNode(ore_pos, MapNode(stone_id));
			if (MapBlock *block =
					map.getBlockNoCreateNoEx(getNodeBlockPos(ore_pos)))
				block->raiseModified(MOD_STATE_WRITE_NEEDED,
						MOD_REASON_SET_NODE);
		}
		map.removeNodeMetadata(ore_pos);

		if (m_handle)
			factory_set_miner_target(m_handle, machine_pos.X, machine_pos.Y,
					machine_pos.Z, 0, 0, 0);
	}

	MapEditEvent event;
	event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
	event.setPositionModified(ore_pos);
	map.dispatchEvent(event);
}

void FactoryBridge::applyInventory(const SimDeltaPod &delta,
		ServerEnvironment *env)
{
	const InventoryPayloadPod &payload = delta.payload.inventory;
	const v3s16 pos(delta.pos.x, delta.pos.y, delta.pos.z);

	ServerMap &map = env->getServerMap();
	NodeMetadata *meta = map.getNodeMetadata(pos);
	if (!meta)
		return;

	Inventory *inv = meta->getInventory();
	if (!inv)
		return;

	const char *listname = payload.inventory_type == 0 ? "input" : "output";
	InventoryList *list = inv->getList(listname);
	if (!list || payload.slot >= list->getSize()) {
		warningstream << "Factuanti: inventory delta: bad list/slot at ("
				<< pos.X << "," << pos.Y << "," << pos.Z << ")" << std::endl;
		return;
	}

	const std::string item_name = itemIdToName(payload.item_id);
	if (item_name.empty()) {
		warningstream << "Factuanti: inventory delta: unknown item id "
				<< payload.item_id << std::endl;
		return;
	}

	const IItemDefManager *itemdef = env->getGameDef()->getItemDefManager();

	if (delta.delta_type == DTP_INVENTORY_PUT) {
		const ItemStack item(item_name, payload.count, 0, itemdef);
		const ItemStack leftover = list->addItem(payload.slot, item);
		if (!leftover.empty()) {
			warningstream << "Factuanti: inventory PUT partial: "
					<< leftover.count << " " << item_name << " lost"
					<< std::endl;
		}
	} else { // DTP_INVENTORY_TAKE
		ItemStack &stack = list->getItem(payload.slot);
		if (stack.name == item_name && stack.count >= payload.count) {
			stack.count -= payload.count;
			if (stack.count == 0)
				list->deleteItem(payload.slot);
		} else {
			warningstream << "Factuanti: inventory TAKE: slot mismatch at ("
					<< pos.X << "," << pos.Y << "," << pos.Z << ")"
					<< std::endl;
			return;
		}
	}

	MapEditEvent event;
	event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
	event.setPositionModified(pos);
	map.dispatchEvent(event);
}

// === Lifecycle des machines (hooks onMapEditEvent) =========================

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
	const IItemDefManager *itemdef = env->getGameDef()->getItemDefManager();

	const v3s16 below(pos.X, pos.Y - 1, pos.Z);
	const std::string ore_name = nodedef->get(map.getNode(below)).name;

	uint16_t ore_item_id = 0;
	uint32_t remaining = 0;
	uint8_t purity = 50;

	if (isOreNodeName(ore_name)) {
		ensureOreMetadata(map, below, ore_name, itemdef);
		if (NodeMetadata *meta = map.getNodeMetadata(below)) {
			remaining = (uint32_t)metaGetInt(*meta, "ore_remaining");
			purity = (uint8_t)metaGetInt(*meta, "ore_purity");
			ore_item_id = itemNameToId(
					oreNameToRawItemName(ore_name, purity));
		}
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

uint32_t FactoryBridge::getMachineCount() const
{
	if (!m_handle)
		return 0;
	return factory_machine_count(m_handle);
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

bool FactoryBridge::machinePutInput(v3s16 pos, uint16_t item_id,
		uint16_t count, uint8_t slot)
{
	if (!m_handle)
		return false;
	return factory_machine_put_input(m_handle, pos.X, pos.Y, pos.Z,
			item_id, count, slot);
}

SimItemStackPod FactoryBridge::machineTakeOutput(v3s16 pos, uint16_t count)
{
	SimItemStackPod result = {0, 0};
	if (!m_handle)
		return result;
	return factory_machine_take_output(m_handle, pos.X, pos.Y, pos.Z, count);
}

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

std::vector<std::string> FactoryBridge::drainMilestoneMessages()
{
	std::vector<std::string> messages;
	messages.swap(m_pending_milestone_messages);
	return messages;
}

// === Engine-side default digging (phase 6 / F07) ============================

// OreDigPlanPod.decision codes — mirror the Rust OreDigDecision enum
// (content/ores.rs) returned by factory_plan_manual_dig.
enum : uint8_t {
	ORE_DIG_NOT_AN_ORE = 0,
	ORE_DIG_EXTRACT = 1,
	ORE_DIG_REFUSE_INVENTORY_FULL = 2,
	ORE_DIG_REFUSED_EMPTY = 3,
};

FactuantiDigResult digFactuantiNode(ServerEnvironment *env, PlayerSAO *digger,
		v3s16 pos, FactoryBridge *bridge)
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

	// --- Ore deposits: conservative F07/6b.2 extraction ---------------------
	// One manual dig withdraws exactly MANUAL_DIG_UNITS deposit units, yields
	// one raw item of the deposit's purity grade and keeps the node until the
	// native counter reaches zero. The full yield is preflighted against the
	// player inventory before any mutation; a refusal never drops a leftover
	// and never decrements first.
	if (isOreNodeName(name)) {
		// First dig initializes the deposit metadata (deterministic purity,
		// max and remaining) from the world seed and position.
		ensureOreMetadata(map, pos, name, itemdef);
		NodeMetadata *ore_meta = map.getNodeMetadata(pos);
		if (!ore_meta)
			return FactuantiDigResult::RefusedEmpty;

		const s32 remaining = metaGetInt(*ore_meta, "ore_remaining");
		const u8 purity = ore_meta->contains("ore_purity") ?
				(u8)metaGetInt(*ore_meta, "ore_purity") : 50;
		const std::string drop_name = oreNameToRawItemName(name, purity);

		// Preflight the complete yield against the player main inventory.
		// Non-mutating: roomForItem only checks. The unit count comes from
		// the Rust content authority.
		const s32 dig_units = factory_ore_manual_dig_units();
		bool inventory_fits = false;
		if (!drop_name.empty() && itemdef->isKnown(drop_name)) {
			Inventory *inv = digger->getInventory();
			InventoryList *main = inv ? inv->getList("main") : nullptr;
			if (main) {
				const ItemStack yield_stack(drop_name, dig_units, 0, itemdef);
				inventory_fits = main->roomForItem(yield_stack);
			}
		}

		// The conservative plan is computed by the Rust authority.
		const OreDigPlanPod plan = factory_plan_manual_dig(remaining, purity,
				name.c_str(), inventory_fits);

		if (plan.decision == ORE_DIG_REFUSE_INVENTORY_FULL)
			return FactuantiDigResult::RefusedInventoryFull;
		if (plan.decision == ORE_DIG_REFUSED_EMPTY)
			return FactuantiDigResult::RefusedEmpty;
		// Otherwise Extract (NotAnOre is impossible inside isOreNodeName).

		// Decrement the authoritative native counter, then give the raw grade
		// item (the preflight guaranteed it fits, so no leftover is lost).
		metaSetInt(*ore_meta, "ore_remaining", plan.new_remaining);

		Inventory *inv = digger->getInventory();
		if (inv) {
			const ItemStack yield_stack(drop_name, dig_units, 0, itemdef);
			inv->addItem("main", yield_stack);
		}

		// DiscoverOre milestone: the deposit's BASE resource item
		// (info->drop_item_id), not the raw grade — every purity grade
		// triggers the same milestone.
		if (info->drop_item_id > 0 && bridge)
			bridge->noteOreMined((uint16_t)info->drop_item_id);

		if (plan.exhausts) {
			// Counter reached zero: the node becomes normal stone and its
			// metadata is removed (a node placed here later starts fresh).
			const content_t stone_id = ndef->getId("factuanti:stone");
			if (stone_id != CONTENT_IGNORE) {
				map.setNode(pos, MapNode(stone_id));
				if (MapBlock *block =
						map.getBlockNoCreateNoEx(getNodeBlockPos(pos)))
					block->raiseModified(MOD_STATE_WRITE_NEEDED,
							MOD_REASON_SET_NODE);
			}
			map.removeNodeMetadata(pos);
		} else {
			// Keep the node; notify persistence and the client of the new
			// counter so the depletion state stays visible.
			MapEditEvent event;
			event.type = MEET_BLOCK_NODE_METADATA_CHANGED;
			event.setPositionModified(pos);
			map.dispatchEvent(event);
		}

		// Re-sync any drill above this deposit so its derived mirror matches
		// the native counter (or clears when the deposit became stone). This
		// prevents a drill from over-extracting a deposit the player has been
		// digging. No-op (and no generation bump) when no miner is above.
		if (bridge) {
			const v3s16 above(pos.X, pos.Y + 1, pos.Z);
			const std::string above_name = ndef->get(map.getNode(above)).name;
			if (machineTypeFromNodeName(above_name) == MTP_MINER)
				bridge->updateMinerTarget(env, above);
		}

		return FactuantiDigResult::OreExtracted;
	}

	// --- Non-ore Factuanti nodes: remove-and-drop dig -----------------------
	// removeNodeWithEvent dispatches MEET_REMOVENODE -> Rust simulation
	// cleanup (machines/belts/logistics/power/fluids).
	map.removeNodeWithEvent(pos);

	std::string drop_name;
	if (info->drop_item_id == -1) {
		drop_name = name; // the node itself (the node's item)
	} else if (info->drop_item_id > 0 && bridge) {
		drop_name = bridge->itemIdToName(info->drop_item_id);
	}

	if (!drop_name.empty() && itemdef->isKnown(drop_name)) {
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
	} else if (!drop_name.empty()) {
		warningstream << "Factuanti: dig drop '" << drop_name
				<< "' is not a known item" << std::endl;
	}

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

bool FactoryBridge::submitFormspecFields(v3s16 pos,
		const std::string &fields) const
{
	if (!m_handle)
		return false;
	return factory_handle_formspec_submit(m_handle, pos.X, pos.Y, pos.Z,
			fields.c_str());
}

bool FactoryBridge::syncMachineInventories(v3s16 pos,
		const SimItemStackPod *input, uint32_t n_in,
		const SimItemStackPod *output, uint32_t n_out) const
{
	if (!m_handle)
		return false;
	return factory_sync_machine_inventories(m_handle, pos.X, pos.Y, pos.Z,
			input, n_in, output, n_out);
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

} // namespace factuanti