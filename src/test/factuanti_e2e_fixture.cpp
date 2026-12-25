// Factuanti — F09 Tier-1 real-Server test fixture implementation.
// SPDX-License-Identifier: LGPL-2.1-or-later
// See factuanti_e2e_fixture.h for the design rationale.

#ifdef BUILD_FACTUANTI_RUST

#include "factuanti_e2e_fixture.h"

#include "content/subgames.h"
#include "craftdef.h"
#include "emerge.h"
#include "itemdef.h"
#include "map.h"
#include "mapnode.h"
#include "nodedef.h"
#include "scripting_server.h"
#include "server/mods.h"
#include "serverenvironment.h"
#include "servermap.h"

#include "factuanti/craft_registration.h"
#include "factuanti/factory_bridge.h"
#include "factuanti/factory_persistence.h"
#include "factuanti/node_registration.h"

#include "constants.h"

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
	if (s) {
		s->m_persistence.reset();
		s->m_factory_bridge.reset();
		s->m_script.reset();   // close the Lua state first (matches ~Server)
		s->m_env = nullptr;    // detach so ~Server skips its scripted block
	}
	// Dependency order (mirrors ~Server): env/map (the map borrows the emerge
	// manager), then the emerge manager, then the Server (which destroys the
	// def managers the emerge manager referenced).
	m_env.reset();
	if (m_emerge)
		m_emerge->stopThreads();
	m_emerge.reset();
	m_server.reset();
}

void FactuantiE2ETestServer::setup()
{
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

	// --- Real emerge manager + map + environment. ---
	MetricsBackend *metrics = m_server->m_metrics_backend.get();
	m_emerge = std::make_unique<EmergeManager>(m_server.get(), metrics);

	ServerMap *map = new ServerMap(m_world_path, m_server.get(),
			m_emerge.get(), metrics);
	m_env = std::make_unique<ServerEnvironment>(
			std::unique_ptr<ServerMap>(map), m_server.get(), metrics);
	m_env->init();
	m_server->m_script->initializeEnvironment(m_env.get());

	// Inject the environment into the Server (private member; friend access).
	m_server->m_env = m_env.get();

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

#endif // BUILD_FACTUANTI_RUST