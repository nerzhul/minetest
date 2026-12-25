// Factuanti — F09 Tier-1 real-Server test fixture (guide 11a F09, WP3 incr. 3.1).
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// A reusable engine fixture that wires a REAL `Server` to the REAL Factuanti
// subsystems (FactoryBridge, NativePersistenceAdapter) over a REAL
// ServerEnvironment / ServerMap, so the Tier-1 scenario rows can drive the
// real packet handlers and the real map-event path in process — with no
// stock client and no direct-Rust-test substitution.
//
// The fixture deliberately skips the engine machinery the Factuanti handler
// paths never touch: Lua scripting (builtin/mods), mapgen, and the media
// cache. Every Factuanti-relevant step mirrors `Server::init()` (content
// registration, bridge, persistence + recovery) using the SAME real
// functions, so the driven code paths are the production ones.
//
// `FactuantiE2ETestServer` is a `friend` of `Server` (declared in server.h,
// following the TestMoveAction / TestServerShutdownState pattern) so it can
// inject the subsystems into Server's private members and tear them down
// before ~Server runs its scripted-shutdown path (m_script is null here).

#pragma once

#ifdef BUILD_FACTUANTI_RUST

#include "server.h"

#include <memory>
#include <string>

class EmergeManager;
class ServerEnvironment;
class MetricsBackend;
namespace factuanti {
class FactoryBridge;
class NativePersistenceAdapter;
}

class FactuantiE2ETestServer {
public:
	/// `world_path` must be an existing (ideally fresh) directory; the real
	/// ServerMap / persistence bind to it.
	explicit FactuantiE2ETestServer(const std::string &world_path);
	~FactuantiE2ETestServer();

	FactuantiE2ETestServer(const FactuantiE2ETestServer &) = delete;
	FactuantiE2ETestServer &operator=(const FactuantiE2ETestServer &) = delete;

	/// The underlying real server (packet handlers, onMapEditEvent).
	Server *server() const { return m_server.get(); }
	/// The real Factuanti bridge (Rust simulation handle).
	factuanti::FactoryBridge *bridge() const;
	/// The real persistence adapter (drained-batch substrate).
	factuanti::NativePersistenceAdapter *persistence() const;
	/// The real environment (map + players).
	ServerEnvironment *env() const { return m_env.get(); }
	/// The real node-def manager (Factuanti content registered).
	NodeDefManager *nodedef() const;
	/// The real item-def manager.
	IWritableItemDefManager *itemdef() const;

	/// Fire a real MEET_ADDNODE map edit through `Server::onMapEditEvent`
	/// for the node registered under `nodename` at `pos`. Returns the
	/// content id used (CONTENT_IGNORE when the name is unregistered).
	content_t placeNode(const v3s16 &pos, const std::string &nodename,
			u8 param2 = 0);

	/// Fire a real MEET_REMOVENODE map edit through `Server::onMapEditEvent`.
	void removeNode(const v3s16 &pos);

private:
	/// Register the Factuanti content + finalize the def managers, then
	/// create the emerge/map/env/bridge/persistence and inject them into the
	/// Server. Called by the constructor.
	void setup();

	std::unique_ptr<Server> m_server;
	// Owned here (Server::m_emerge is left null): the map borrows the emerge
	// manager, so the fixture destroys the env/map before the emerge manager
	// and both before the def managers (destroyed inside ~Server).
	std::unique_ptr<EmergeManager> m_emerge;
	std::unique_ptr<ServerEnvironment> m_env;
	std::string m_world_path;
};

#endif // BUILD_FACTUANTI_RUST