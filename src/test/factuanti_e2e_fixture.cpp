// Factuanti — F09 Tier-1 real-Server test fixture implementation.
// SPDX-License-Identifier: LGPL-2.1-or-later
// See factuanti_e2e_fixture.h for the design rationale.

#ifdef BUILD_FACTUANTI_RUST

#include "factuanti_e2e_fixture.h"

#include "content/subgames.h"
#include "craftdef.h"
#include "emerge.h"
#include "filesys.h"
#include "itemdef.h"
#include "map.h"
#include "mapblock.h"
#include "mapnode.h"
#include "nodedef.h"
#include "remoteplayer.h"
#include "scripting_server.h"
#include "server/mods.h"
#include "server/player_sao.h"
#include "serverenvironment.h"
#include "server/serverinventorymgr.h"
#include "servermap.h"
#include "settings.h"

#include "factuanti/craft_registration.h"
#include "factuanti/factory_bridge.h"
#include "factuanti/factory_persistence.h"
#include "factuanti/factory_world_persistence.h"
#include "factuanti/node_registration.h"

#include "constants.h"

#include <chrono>
#include <fstream>
#include <stdexcept>
#include <thread>

FactuantiE2ETestServer::FactuantiE2ETestServer(const std::string &world_path):
	m_world_path(world_path)
{
	// Mirror MockServer's construction: a real Server over an ephemeral
	// (unbound) socket, singleplayer mode (own MetricsBackend, no Prometheus
	// backend), dedicated. The game spec only needs a valid id+path; the
	// fixture never loads the game from disk (content comes from Rust).
	m_server = std::make_unique<Server>(m_world_path,
			SubgameSpec("factuanti", "factuanti"),
			/* simple_singleplayer_mode= */ true,
			UDPSocket::CreateEphemeral(false),
			/* dedicated= */ true,
			/* iface= */ nullptr,
			/* shutdown_errmsg= */ nullptr);
	setup();
}

FactuantiE2ETestServer::~FactuantiE2ETestServer()
{
	// Tear the Factuanti subsystems and the scripting/engine environment down
	// BEFORE ~Server runs its scripted-shutdown path. The engine's
	// ServerEnvironment::init() and ~Server assume a live m_script, so the
	// fixture creates one (loadBuiltin); here we close it in the same order
	// ~Server uses (Lua before the map before the emerge manager).
	Server *s = m_server.get();
	if (s && m_env) {
		// Join the emerge threads first: they borrow the server/environment.
		if (m_emerge)
			m_emerge->stopThreads();
		// The environment owns the test players and their SAOs: unlink them
		// through the production cleanup path (SAO removed + saved + deleted,
		// player unlinked + deleted) BEFORE the environment is destroyed, so
		// nothing dangles.
		while (!m_test_players.empty())
			removeTestPlayer(m_test_players.back());
		// The inventory manager holds the environment pointer; drop it while
		// the environment is still alive.
		s->m_inventory_mgr.reset();
		s->m_persistence.reset();
		s->m_factory_bridge.reset();
		s->m_script.reset();   // close the Lua state first (matches ~Server)
		s->m_env = nullptr;    // detach so ~Server skips its scripted block
	}
	// Dependency order (mirrors ~Server): env/map (the map borrows the emerge
	// manager), then the Server — which owns and resets the emerge manager
	// (and destroys the def managers the emerge manager referenced).
	m_env.reset();
	if (m_emerge)
		m_emerge->stopThreads(); // idempotent; joined before ~Server resets it
	m_server.reset();
}

void FactuantiE2ETestServer::setup()
{
	// --- Unified world storage: production opens it in Server::init()
	// (factory_world_open), which the fixture replicates step-by-step below
	// instead of calling. Open it here — before the ServerMap/environment —
	// so every persistence consumer (block saves, player save/load, auth,
	// mod storage) sees a live handle through Server::getWorldStorage(). ---
	m_server->m_world_storage = factory_world_open(m_world_path.c_str(),
			g_settings->getU16("sqlite_synchronous"));
	if (!m_server->m_world_storage)
		throw std::runtime_error(
				"Factuanti e2e fixture: failed to open the unified world storage");

	// --- Scripting: the engine's ServerEnvironment::init() (and ~Server)
	// require a live m_script, so the fixture creates the real
	// ServerScripting and loads the engine builtin — the SAME steps
	// Server::init() runs. The Factuanti game itself ships no Lua (all
	// content is native Rust), so no game mod is loaded. The mod manager is
	// created empty (nullptr ctor): the Lua security sandbox calls
	// gamedef->getMods() while loading the builtin, and Server::getMods()
	// dereferences m_modmgr. ---
	m_server->m_modmgr = std::make_unique<ServerModManager>(nullptr);
	m_server->m_script = std::make_unique<ServerScripting>(m_server.get());
	m_server->m_script->loadBuiltin();

	// --- Factuanti content registration (the SAME real functions init()
	// calls), into the Server's real def managers. ---
	factuanti::registerNodesFromRust(m_server->m_nodedef, m_server->m_itemdef);
	factuanti::registerItemsFromRust(m_server->m_itemdef);
	factuanti::registerContentAliases(m_server->m_itemdef);
	factuanti::registerCraftsFromRust(m_server->m_craftdef, m_server.get());

	// Finalize the def managers exactly as Server::init() does, so
	// nodedef->get(node) / getId(name) resolve in the map-event path.
	m_server->m_nodedef->updateAliases(m_server->m_itemdef);
	m_server->m_nodedef->setNodeRegistrationStatus(true);
	m_server->m_nodedef->runNodeResolveCallbacks();
	m_server->m_nodedef->resolveCrossrefs();
	m_server->m_craftdef->initHashes(m_server.get());

	// Server::init(): pack the Lua globals for transfer — the emerge
	// threads' EmergeScripting unpacks Server::m_lua_globals_data (a null
	// there aborts the emerge thread), so the fixture populates it exactly
	// like init() does.
	m_server->m_script->saveGlobals();

	// --- Mapgen: mirror Server::init's mapgen steps so the fixture world
	// generates GENUINE blocks (the game's flat mapgen, games/factuanti/
	// game.conf mg_name = flat), not blank CONTENT_IGNORE ones. The fresh
	// world's map_meta.txt is what production world creation writes (the
	// game's mg_name + the seed, subgames.cpp); the ServerMap constructor
	// reads it back. ---
	{
		std::ofstream meta(m_world_path + DIR_DELIM "map_meta.txt");
		meta << "# Factuanti e2e fixture world (mirrors production world creation)\n"
			 << "mg_name = flat\n"
			 << "seed = 24521\n"
			 << "[end_of_params]\n";
	}

	// --- Real emerge manager + map + environment. ---
	MetricsBackend *metrics = m_server->m_metrics_backend.get();
	// The Server owns the emerge manager (the production wiring): the emerge
	// threads read it through Server::getEmergeManager().
	m_server->m_emerge = std::make_unique<EmergeManager>(m_server.get(), metrics);
	m_emerge = m_server->m_emerge.get();

	ServerMap *map = new ServerMap(m_world_path, m_server.get(),
			m_emerge, metrics);

	// Server::init: finalize the mapgen params (flat, from map_meta.txt) and
	// initialize the mapgens. Map::getSeed() (the F07 world-seed step of the
	// drained batch) and the emerge/generation path consume these.
	if (!map->settings_mgr.makeMapgenParams())
		throw std::runtime_error("Factuanti e2e fixture: mapgen params creation failed");
	m_emerge->initMapgens(map->getMapgenParams());

	m_env = std::make_unique<ServerEnvironment>(
			std::unique_ptr<ServerMap>(map), m_server.get(), metrics);
	m_env->init();
	m_server->m_script->initializeEnvironment(m_env.get());

	// Inject the environment into the Server (private member; friend access).
	m_server->m_env = m_env.get();

	// The inventory manager (the F02 InventoryAction apply path): the same
	// Server::init wiring (create + setEnv).
	m_server->m_inventory_mgr = std::make_unique<ServerInventoryManager>();
	m_server->m_inventory_mgr->setEnv(m_env.get());

	// Start the emerge threads (Server::init runs them for the real block
	// generation): they must start only once m_env is injected, since
	// EmergeThread::run reads it.
	m_emerge->startThreads();

	// --- Real Factuanti bridge + persistence adapter + startup recovery. ---
	m_server->m_factory_bridge = std::make_unique<factuanti::FactoryBridge>();
	m_server->m_persistence =
			std::make_unique<factuanti::NativePersistenceAdapter>();
	if (m_server->m_persistence->init(m_server->m_factory_bridge->getHandle(),
			m_env.get(), m_world_path)) {
		// A fresh temp world has no journal/snapshot: proven-new recovery.
		m_server->m_persistence->recover(/* proven_new_world= */ true);
	}
}

factuanti::FactoryBridge *FactuantiE2ETestServer::bridge() const
{
	return m_server->m_factory_bridge.get();
}

factuanti::NativePersistenceAdapter *
FactuantiE2ETestServer::persistence() const
{
	return m_server->m_persistence.get();
}

NodeDefManager *FactuantiE2ETestServer::nodedef() const
{
	return m_server->m_nodedef;
}

IWritableItemDefManager *FactuantiE2ETestServer::itemdef() const
{
	return m_server->m_itemdef;
}

content_t FactuantiE2ETestServer::placeNode(const v3s16 &pos,
		const std::string &nodename, u8 param2)
{
	const content_t id = m_server->m_nodedef->getId(nodename.c_str());
	if (id == CONTENT_IGNORE)
		return id; // unregistered name: nothing to place

	// Land the placement on a genuine generated block (the game's flat
	// mapgen): the Factuanti hooks create the machine nodemeta ON the block,
	// and the drained-batch rows capture/save the real block.
	generateBlock(pos);

	MapNode n(id, 0, param2);
	MapEditEvent event;
	event.type = MEET_ADDNODE;
	event.p = pos;
	event.n = n;
	// Drive the REAL Server::onMapEditEvent (the production map-event path).
	// getArea() for MEET_ADDNODE is VoxelArea(p); the unsent-edit ignore area
	// is empty in the fixture, so the Factuanti hooks run.
	m_server->onMapEditEvent(event);
	return id;
}

void FactuantiE2ETestServer::removeNode(const v3s16 &pos)
{
	MapEditEvent event;
	event.type = MEET_REMOVENODE;
	event.p = pos;
	m_server->onMapEditEvent(event);
}

void FactuantiE2ETestServer::generateBlock(const v3s16 &pos)
{
	if (!m_env || !m_emerge)
		throw std::runtime_error(
				"Factuanti e2e fixture: environment/emerge manager missing");
	const v3s16 blockpos = getNodeBlockPos(pos);
	ServerMap &map = m_env->getServerMap();

	// Already generated: nothing to do.
	MapBlock *block = map.getBlockNoCreateNoEx(blockpos);
	if (block && block->isGenerated())
		return;

	// The production emerge path: enqueue the block for generation and wait
	// (bounded) for the emerge thread to generate it. A blank (border) block
	// left by a previous generation is regenerated over.
	m_emerge->enqueueBlockEmerge(PEER_ID_INEXISTENT, blockpos,
			/*allow_generate=*/true);

	const auto deadline = std::chrono::steady_clock::now() +
			std::chrono::seconds(30);
	while (std::chrono::steady_clock::now() < deadline) {
		block = map.getBlockNoCreateNoEx(blockpos);
		if (block && block->isGenerated())
			return;
		std::this_thread::sleep_for(std::chrono::milliseconds(5));
	}
	throw std::runtime_error(
			"Factuanti e2e fixture: block generation timed out");
}

PlayerSAO *FactuantiE2ETestServer::addTestPlayer(const std::string &name,
		session_t peer_id, const std::vector<std::string> &privileges,
		const v3f &spawn_node_pos)
{
	if (!m_server || !m_env)
		return nullptr;

	// The player's effective privileges come from the auth storage through the
	// builtin auth handler (Server::getPlayerEffectivePrivs). Seed the auth
	// entry FIRST so emergePlayer's finalize() picks the privileges up; an
	// empty `privileges` leaves the player WITHOUT any auth entry (no privs).
	if (!privileges.empty()) {
		std::vector<const char*> priv_ptrs;
		priv_ptrs.reserve(privileges.size());
		for (const auto &priv : privileges)
			priv_ptrs.push_back(priv.c_str());
		FactoryWorldAuthInput input;
		input.name = name.c_str();
		input.password = "";
		input.last_login = -1;
		input.priv_count = static_cast<uint32_t>(priv_ptrs.size());
		input.privs = priv_ptrs.data();
		uint64_t auth_id = 0;
		if (factory_world_auth_create(m_server->getWorldStorage(),
				&input, &auth_id) != 0)
			return nullptr;
	}

	// The production player flow (Server::emergePlayer + StageTwoClientInit's
	// environment registration), minus the network sends. `static_spawnpoint`
	// makes Server::findSpawnPos() return the requested position directly
	// (no mapgen spawn scan, deterministic).
	Server::EnvAutoLock envlock(m_server.get());
	std::optional<v3f> old_spawnpoint;
	const bool had_old_spawnpoint =
			g_settings->getV3FNoEx("static_spawnpoint", old_spawnpoint);
	g_settings->setV3F("static_spawnpoint", spawn_node_pos);
	std::unique_ptr<PlayerSAO> sao;
	try {
		sao = m_server->emergePlayer(name.c_str(), peer_id,
				/*proto_version=*/44);
	} catch (...) {
		// Restore the spawn override before propagating.
		if (had_old_spawnpoint)
			g_settings->setV3F("static_spawnpoint", *old_spawnpoint);
		else
			g_settings->set("static_spawnpoint", "");
		throw;
	}
	// Restore the spawn override immediately: findSpawnPos (the only
	// consumer) ran inside loadPlayer above.
	if (had_old_spawnpoint)
		g_settings->setV3F("static_spawnpoint", *old_spawnpoint);
	else
		g_settings->set("static_spawnpoint", "");

	if (!sao)
		return nullptr; // already connected / peer_id taken

	RemotePlayer *player = sao->getPlayer();
	if (!player)
		return nullptr;

	// StageTwoClientInit: add the player to the environment, then register
	// the SAO as an active object (the registration the InventoryAction
	// apply's Lua callbacks require — a merely-constructed SAO has id 0 and
	// aborts with "Pushing orphan ObjectRef").
	m_env->addPlayer(player);
	PlayerSAO *raw = sao.get();
	if (m_env->addActiveObject(std::move(sao)) == 0) {
		m_env->removePlayer(player);
		return nullptr;
	}
	m_test_players.push_back(name);
	return raw;
}

void FactuantiE2ETestServer::removeTestPlayer(const std::string &name)
{
	for (auto it = m_test_players.begin(); it != m_test_players.end(); ++it) {
		if (*it == name) {
			m_test_players.erase(it);
			break;
		}
	}
	if (!m_env)
		return;
	RemotePlayer *player = m_env->getPlayer(name.c_str(), true);
	if (!player)
		return; // already removed
	PlayerSAO *sao = player->getPlayerSAO();
	if (!sao) {
		m_env->removePlayer(player);
		return;
	}
	// The production disconnect cleanup: mark the SAO for removal, then run
	// the environment's object removal — PlayerSAO::removingFromEnvironment
	// unlinks + saves + deletes the player, and the AO manager deletes the
	// SAO. (removeRemovedObjects is private; the fixture is a friend.)
	sao->disconnected();
	m_env->removeRemovedObjects();
}

void FactuantiE2ETestServer::markPlayerForInventoryReconcile(
		const std::string &name)
{
	if (!m_server)
		return;
	// The join-path mark (the friend access Server grants): the drain
	// (Server::reconcilePendingPlayerInventories) consumes it.
	m_server->m_pending_inventory_reconciles.push_back(name);
}

void FactuantiE2ETestServer::setFormspecState(session_t peer_id,
		const std::string &formname)
{
	if (m_server)
		m_server->m_formspec_state_data[peer_id] = formname;
}

#endif // BUILD_FACTUANTI_RUST