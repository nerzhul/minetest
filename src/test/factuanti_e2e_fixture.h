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
#include <vector>

class EmergeManager;
class PlayerSAO;
class RemotePlayer;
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
	/// for the node registered under `nodename` at `pos`. The containing
	/// block is generated first (the game's flat mapgen), so the placement
	/// hooks create the machine nodemeta on a genuine block. Returns the
	/// content id used (CONTENT_IGNORE when the name is unregistered).
	content_t placeNode(const v3s16 &pos, const std::string &nodename,
			u8 param2 = 0);

	/// Fire a real MEET_REMOVENODE map edit through `Server::onMapEditEvent`.
	void removeNode(const v3s16 &pos);

	/// Generate the block containing `pos` through the production emerge
	/// path (the game's flat mapgen), blocking until the block is generated.
	/// Idempotent: an already-generated block returns immediately.
	void generateBlock(const v3s16 &pos);

	/// Register a test player through the production player flow — auth
	/// entry (when `privileges` is non-empty), the `static_spawnpoint`
	/// spawn override, `Server::emergePlayer` (RemotePlayer + loadPlayer +
	/// finalize) + `addPlayer` + `addActiveObject` — minus the network
	/// sends. Returns the registered PlayerSAO, or null on failure. The
	/// environment owns the player and the SAO; `removeTestPlayer` (or the
	/// fixture destructor) unlinks them before the environment dies.
	PlayerSAO *addTestPlayer(const std::string &name, session_t peer_id,
			const std::vector<std::string> &privileges,
			const v3f &spawn_node_pos);

	/// Remove a test player through the production cleanup path: mark the
	/// SAO for removal and run the environment's object removal (the SAO is
	/// unlinked, saved and deleted; the player is unlinked and deleted).
	/// Idempotent (a missing player is a no-op).
	void removeTestPlayer(const std::string &name);

	/// Mark a registered player for the deferred inventory reconciliation
	/// (inventory-rust-authority 2b-iv): the join-path mark
	/// Server::StageTwoClientInit sets — addTestPlayer bypasses that path,
	/// so the drain test sets the mark through this friend access and then
	/// runs Server::reconcilePendingPlayerInventories().
	void markPlayerForInventoryReconcile(const std::string &name);

	/// Record the last-shown formspec name for a peer — the name
	/// handleCommand_InventoryFields trusts as the only client-supplied
	/// position. Production sets it through SendShowFormspecMessage (which
	/// also sends the form over the network); the fixture has no client, so
	/// it records the state directly (the friend access Server grants).
	void setFormspecState(session_t peer_id, const std::string &formname);

private:
	/// Register the Factuanti content + finalize the def managers, then
	/// create the emerge/map/env/bridge/persistence and inject them into the
	/// Server. Called by the constructor.
	void setup();

	std::unique_ptr<Server> m_server;
	// The Server owns the emerge manager (Server::m_emerge, the production
	// wiring — EmergeThread reads it through Server::getEmergeManager());
	// the fixture borrows it. Destruction order: the map borrows the emerge
	// manager, so the env/map die before the emerge manager (~Server resets
	// it) and both before the def managers (destroyed inside ~Server).
	EmergeManager *m_emerge = nullptr;
	std::unique_ptr<ServerEnvironment> m_env;
	std::string m_world_path;
	// Test players registered through addTestPlayer (names), removed by
	// removeTestPlayer / the destructor before the environment is destroyed.
	std::vector<std::string> m_test_players;
};

#endif // BUILD_FACTUANTI_RUST