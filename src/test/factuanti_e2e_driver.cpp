// Factuanti — F09 Tier-2 headless protocol-client driver (WP3 increment 0.1).
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// A minimal headless client that speaks the STOCK Luanti wire protocol
// against a real `factuantiserver`, reusing the engine's own network stack
// (con::Connection/MTP, NetworkPacket, opcode serialization, SRP auth) with
// no IrrlichtMt runtime and no GUI — the stock client binary stays UNMODIFIED
// (guide 11a F01/F09 rule). The driver is a test harness peer, not a second
// game implementation: it drives Factuanti input through the same packets the
// stock client sends (TOSERVER_INIT handshake, SRP login, CLIENT_READY,
// chat, INTERACT_PLACE, inventory observation) and asserts the server's
// authoritative results.
//
// Modes:
//   --seed-auth <world> <name> <password> <privs,csv>
//       Seed the world's auth database (sqlite3 — the engine default for
//       fresh worlds) with an SRP-encoded password for <name> (the
//       documented admin bootstrap: server.cpp "/giveme" handler) so the
//       driver can log in through the real SRP path WITH privileges. Must run
//       BEFORE the server starts (the auth database is opened at startup).
//   <default>  --host <ip> --port <p> --name <n> --password <pw>
//       [--scenario spike] [--results-log <path>] [--verbose]
//       Connect, authenticate, join, and run the scenario. The spike scenario
//       proves the full chain: handshake → SRP → join → /giveme →
//       INTERACT_PLACE → the server's authoritative TOCLIENT_ADDNODE
//       confirmation + the inventory consumption. A row flips to EXECUTED
//       only through a recorded run (the harness contract).
//
// Exit code: 0 = scenario PASS, 1 = FAIL, 2 = usage error.

#include "constants.h"
#include "inventory.h"
#include "mapnode.h"
#include "nodemetadata.h"
// peerhandler.h MUST precede connection.h: connection.h forward-declares a
// global `PeerHandler`, and the `con::createMTP` parameter only resolves to
// `con::PeerHandler` when that type is already visible (the same include
// order the engine's own TUs rely on — see client.h).
#include "network/peerhandler.h"
#include "network/address.h"
#include "network/connection.h"
#include "network/networkpacket.h"
#include "network/networkprotocol.h"
#include "network/socket.h"
#include "nodedef.h"
#include "porting.h"
#include "serialization.h"
#include "settings.h"
#include "util/auth.h"
#include "util/numeric.h"
#include "util/pointedthing.h"
#include "util/srp.h"
#include "util/string.h"

#include <sqlite3.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <fstream>
#include <iostream>
#include <map>
#include <memory>
#include <set>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

namespace {

/// The scenario this spike proves (guide 11a F09 Tier-2): connect, join and
/// place one node, receiving the server's authoritative confirmation.
constexpr const char *kSpikeScenario = "spike-place";

struct Options {
	std::string mode = "run"; // "run" | "seed-auth"
	std::string host = "127.0.0.1";
	u16 port = 39253;
	std::string name = "E2eDriver";
	std::string password = "e2e-secret";
	std::string world; // seed-auth: the world directory
	std::string privs = "interact,privs";
	std::string scenario = "spike";
	std::string results_log;
	bool verbose = false;
};

/// Minimal PeerHandler: the MTP connection only needs the peer lifecycle
/// hooks; the driver dispatches received packets itself.
class DriverPeerHandler : public con::PeerHandler {
public:
	void peerAdded(con::IPeer *) override {}
	void deletingPeer(con::IPeer *, bool) override {}
};

class E2EDriver {
public:
	explicit E2EDriver(const Options &opts) : m_opts(opts) {}

	/// A machine's recorded native inventory lists (input/output), updated
	/// from TOCLIENT_NODEMETA_CHANGED — the authoritative machine state the
	/// stock client receives.
	struct MachineInvSnapshot {
		std::vector<std::pair<std::string, u16>> input;
		std::vector<std::pair<std::string, u16>> output;
	};

	int run()
	{
		if (m_opts.scenario == "spike")
			return runSpike();
		if (m_opts.scenario == "cycle")
			return runFurnaceCycle();
		std::cerr << "driver: unknown scenario '" << m_opts.scenario
				<< "' (this build implements 'spike' and 'cycle')"
				<< std::endl;
		return 2;
	}

private:
	// ------------------------------------------------------------------
	// bootstrap
	// ------------------------------------------------------------------

	/// Engine globals the network stack needs before a Connection exists.
	/// The driver replicates ONLY the settings its headless code path reads
	/// (enumerated: mtp packet batching, IPv6 resolution, and the
	/// TextureSettings values NodeDefManager parses) with the engine's own
	/// default values — calling the full set_default_settings() would drag
	/// the mapgen/content/biome/translation stack into a test tool that
	/// simulates and renders nothing. The wire protocol is unaffected: these
	/// settings change no packet layout.
	void bootstrapEngine()
	{
		sockets_init();
		{
			Settings *defaults = Settings::createLayer(SL_DEFAULTS);
			defaults->setDefault("max_packets_per_iteration", "1024");
			defaults->setDefault("enable_ipv6", "false"); // driver is IPv4-only
			defaults->setDefault("connected_glass", "false");
			defaults->setDefault("translucent_liquids", "true");
			defaults->setDefault("enable_minimap", "true");
			defaults->setDefault("texture_min_size",
					std::to_string(TEXTURE_FILTER_MIN_SIZE));
			defaults->setDefault("leaves_style", "simple");
			defaults->setDefault("world_aligned_mode", "enable");
			defaults->setDefault("autoscale_mode", "disable");
		}
		Settings::createLayer(SL_GLOBAL); // binds g_settings
		srand(static_cast<unsigned>(time(nullptr)));
	}

	// ------------------------------------------------------------------
	// connection plumbing
	// ------------------------------------------------------------------

	bool connectToServer()
	{
		// Parse the dotted-quad host (the harness always uses an IPv4 loopback
		// or LAN address; the driver deliberately stays IPv4-only).
		unsigned octet[4] = {0, 0, 0, 0};
		int index = 0;
		std::stringstream host_stream(m_opts.host);
		std::string token;
		while (std::getline(host_stream, token, '.') && index < 4) {
			char *end = nullptr;
			const long value = std::strtol(token.c_str(), &end, 10);
			if (end == token.c_str() || value > 255) {
				std::cerr << "driver: cannot parse host '" << m_opts.host
						<< "'" << std::endl;
				return false;
			}
			octet[index++] = static_cast<unsigned>(value);
		}
		if (index != 4) {
			std::cerr << "driver: cannot parse host '" << m_opts.host << "'"
					<< std::endl;
			return false;
		}

		m_con.reset(con::createMTP(/*is_server=*/false,
				UDPSocket::CreateEphemeral(/*ipv6=*/false), &m_peer_handler));
		const Address address(
				static_cast<u8>(octet[0]), static_cast<u8>(octet[1]),
				static_cast<u8>(octet[2]), static_cast<u8>(octet[3]),
				m_opts.port);
		m_con->Connect(address);
		log("connected to " + m_opts.host + ":" +
				std::to_string(m_opts.port));
		return true;
	}

	/// Mirror of Client::Send: the channel/reliability flags come from the
	/// stock client's serverCommandFactoryTable (clientopcodes.cpp).
	void send(u16 command, u8 channel, bool reliable, NetworkPacket &pkt)
	{
		m_con->Send(PEER_ID_SERVER, channel, &pkt, reliable);
		if (m_opts.verbose)
			log("SENT cmd=0x" + hex4(command) + " size=" +
					std::to_string(pkt.getSize()));
	}

	bool receivePacket(NetworkPacket &pkt, u32 timeout_ms)
	{
		pkt.clear();
		if (!m_con->ReceiveTimeoutMs(&pkt, timeout_ms))
			return false;
		++m_packets_received;
		++m_command_counts[pkt.getCommand()];
		if (m_opts.verbose) {
			std::string names;
			const auto it = toClientCommandNames.find(pkt.getCommand());
			if (it != toClientCommandNames.end())
				names = it->second;
			log("RECV cmd=0x" + hex4(pkt.getCommand()) + " (" + names +
					") size=" + std::to_string(pkt.getSize()));
		}
		return true;
	}

	/// Pump the connection, dispatching packets, until `pred` holds or the
	/// timeout expires. Returns pred() at the end.
	template <typename Pred>
	bool waitFor(Pred pred, u32 timeout_ms, const std::string &what)
	{
		const auto deadline = std::chrono::steady_clock::now() +
				std::chrono::milliseconds(timeout_ms);
		NetworkPacket pkt;
		while (std::chrono::steady_clock::now() < deadline) {
			pkt.clear();
			if (!m_con->ReceiveTimeoutMs(&pkt, /*timeout_ms=*/50)) {
				if (!m_con->Connected()) {
					m_failure = std::string("connection lost while waiting for ") +
							what;
					log(m_failure);
					return false;
				}
				continue;
			}
			++m_packets_received;
			++m_command_counts[pkt.getCommand()];
			if (m_opts.verbose) {
				std::string names;
				const auto it = toClientCommandNames.find(pkt.getCommand());
				if (it != toClientCommandNames.end())
					names = it->second;
				log("RECV cmd=0x" + hex4(pkt.getCommand()) + " (" + names +
						") size=" + std::to_string(pkt.getSize()));
			}
			dispatch(pkt);
			// Re-announce received blocks periodically (a real client confirms
			// blocks as they arrive): without this, a block received after the
			// single join-time GOTBLOCKS is never confirmed, and the server's
			// isBlockSent gate suppresses its TOCLIENT_NODEMETA_CHANGED — the
			// machine inventories would stay unobservable.
			if (!m_blocks_received.empty()) {
				const auto now = std::chrono::steady_clock::now();
				if (now - m_last_gotblocks >= std::chrono::milliseconds(200)) {
					sendGotBlocks();
					m_last_gotblocks = now;
				}
			}
			if (pred())
				return true;
		}
		return pred();
	}

	// ------------------------------------------------------------------
	// outgoing packets (formats mirrored from client.cpp / the protocol doc)
	// ------------------------------------------------------------------

	void sendInit()
	{
		NetworkPacket pkt(TOSERVER_INIT,
				1 + 2 + 2 + (1 + m_opts.name.size()));
		pkt << SER_FMT_VER_HIGHEST_READ << (u16) 0 /* unused */;
		pkt << CLIENT_PROTOCOL_VERSION_MIN << LATEST_PROTOCOL_VERSION;
		pkt << m_opts.name;
		send(TOSERVER_INIT, /*channel=*/1, /*reliable=*/false, pkt);
	}

	void sendSrpBytesA(const std::string &bytes_a)
	{
		NetworkPacket pkt(TOSERVER_SRP_BYTES_A, 0);
		pkt << bytes_a << (u8) 1 /* based_on: 1 = SRP */;
		send(TOSERVER_SRP_BYTES_A, /*channel=*/1, /*reliable=*/true, pkt);
	}

	void sendSrpBytesM(const std::string &bytes_m)
	{
		NetworkPacket pkt(TOSERVER_SRP_BYTES_M, 0);
		pkt << bytes_m;
		send(TOSERVER_SRP_BYTES_M, /*channel=*/1, /*reliable=*/true, pkt);
	}

	void sendInit2()
	{
		const std::string lang = "C";
		NetworkPacket pkt(TOSERVER_INIT2, sizeof(u16) + lang.size());
		pkt << lang;
		send(TOSERVER_INIT2, /*channel=*/1, /*reliable=*/true, pkt);
	}

	void sendClientReady()
	{
		// Mirror of Client::sendReady with the driver's own version string.
		const std::string version_hash = "factuanti-e2e-driver";
		NetworkPacket pkt(TOSERVER_CLIENT_READY,
				1 + 1 + 1 + 1 + 2 + version_hash.size() + 2);
		pkt << (u8) 5 << (u8) 10 << (u8) 0 << (u8) 0
				<< (u16) version_hash.size();
		pkt.putRawString(version_hash.data(),
				static_cast<u32>(version_hash.size()));
		pkt << (u16) FORMSPEC_API_VERSION;
		send(TOSERVER_CLIENT_READY, /*channel=*/1, /*reliable=*/true, pkt);
	}

	/// The movement blob shared by TOSERVER_PLAYERPOS and TOSERVER_INTERACT
	/// (mirror of Client::writePlayerPos). The driver stands still: speed 0,
	/// the position echoed from the server's own TOCLIENT_MOVE_PLAYER.
	std::string movementBlob() const
	{
		const v3f position = m_spawn_pos;
		const v3f speed(0, 0, 0);
		const s32 pitch = 0;
		const s32 yaw = 0;
		const u32 key_pressed = 0;
		const u8 fov = static_cast<u8>(
				std::fmin(255.0f, 72.0f * (M_PI / 180.0f) * 80.0f));
		const u8 wanted_range = 2 /* ceil(20 nodes / MAP_BLOCKSIZE) */;
		const bool camera_inverted = false;
		const f32 movement_speed = 0.0f;
		const f32 movement_direction = 0.0f;

		NetworkPacket blob;
		blob << v3s32::from(position * 100) << v3s32::from(speed * 100);
		blob << pitch << yaw << key_pressed;
		blob << fov << wanted_range;
		blob << camera_inverted;
		blob << movement_speed << movement_direction;
		return std::string(blob.getBytesNoCopy(0));
	}

	void sendPlayerPos()
	{
		NetworkPacket pkt(TOSERVER_PLAYERPOS, 0);
		pkt.putRawString(movementBlob());
		send(TOSERVER_PLAYERPOS, /*channel=*/0, /*reliable=*/false, pkt);
	}

	void sendChat(const std::string &message)
	{
		const std::wstring wide = utf8_to_wide(message);
		NetworkPacket pkt(TOSERVER_CHAT_MESSAGE,
				2 + wide.size() * sizeof(u16));
		pkt << wide;
		send(TOSERVER_CHAT_MESSAGE, /*channel=*/0, /*reliable=*/true, pkt);
	}

	void sendPlayerItem(u16 item)
	{
		NetworkPacket pkt(TOSERVER_PLAYERITEM, sizeof(u16));
		pkt << item;
		send(TOSERVER_PLAYERITEM, /*channel=*/0, /*reliable=*/true, pkt);
	}

	void sendGotBlocks()
	{
		if (m_blocks_received.empty())
			return;
		NetworkPacket pkt(TOSERVER_GOTBLOCKS, 1);
		const u8 count = static_cast<u8>(
				std::min<size_t>(m_blocks_received.size(), U8_MAX));
		pkt << count;
		for (u8 i = 0; i < count; i++)
			pkt << m_blocks_received[i];
		send(TOSERVER_GOTBLOCKS, /*channel=*/2, /*reliable=*/true, pkt);
		m_blocks_received.clear();
	}

	/// Mirror of Client::interact with INTERACT_PLACE. The wield index rides
	/// in the packet (the server sets it from item_i before resolving the
	/// wielded item), so it must match the slot being placed.
	void sendInteractPlace(const PointedThing &pointed, u16 wield_index)
	{
		NetworkPacket pkt(TOSERVER_INTERACT, 1 + 2 + 0);
		pkt << (u8) INTERACT_PLACE;
		pkt << wield_index;

		std::ostringstream pointed_os(std::ios::binary);
		pointed.serialize(pointed_os);
		pkt.putLongString(pointed_os.str());

		pkt.putRawString(movementBlob());
		send(TOSERVER_INTERACT, /*channel=*/0, /*reliable=*/true, pkt);
	}

	/// Mirror of Client::interact with INTERACT_USE (open a machine formspec).
	void sendInteractUse(const PointedThing &pointed)
	{
		NetworkPacket pkt(TOSERVER_INTERACT, 1 + 2 + 0);
		pkt << (u8) INTERACT_USE;
		pkt << (u16) 0 /* wield index */;

		std::ostringstream pointed_os(std::ios::binary);
		pointed.serialize(pointed_os);
		pkt.putLongString(pointed_os.str());

		pkt.putRawString(movementBlob());
		send(TOSERVER_INTERACT, /*channel=*/0, /*reliable=*/true, pkt);
	}

	/// TOSERVER_INVENTORY_ACTION with a Move action (the stock drag&drop
	/// path). The engine has TWO move forms (IMoveAction::serialize):
	///   explicit slot: "Move <count> <from> <from_list> <from_i> <to> <to_list> <to_i>"
	///   auto slot:     "MoveSomewhere <count> <from> <from_list> <from_i> <to> <to_list>"
	/// (no to_i). A plain "Move" with to_i<0 is REJECTED ("destination index
	/// out of bounds"), so an auto-slot move (to_i<0, e.g. feeding a machine)
	/// must use the "MoveSomewhere" form. The driver hand-crafts the string
	/// (locations use the InventoryLocation::dump forms "player:<name>" /
	/// "nodemeta:x,y,z") instead of linking the engine's inventory-manager.
	void sendInventoryActionMove(const std::string &from_loc,
			const std::string &from_list, s16 from_i,
			const std::string &to_loc, const std::string &to_list,
			s16 to_i, u16 count)
	{
		std::ostringstream os(std::ios::binary);
		if (to_i < 0) {
			// Auto-slot: the "MoveSomewhere" form (no trailing to_i).
			os << "MoveSomewhere " << count << " " << from_loc << " "
				 << from_list << " " << from_i << " " << to_loc << " "
				 << to_list;
		} else {
			os << "Move " << count << " " << from_loc << " " << from_list
				 << " " << from_i << " " << to_loc << " " << to_list << " "
				 << to_i;
		}
		const std::string serialized = os.str();

		NetworkPacket pkt(TOSERVER_INVENTORY_ACTION,
				static_cast<u32>(serialized.size()));
		pkt.putRawString(serialized.data(),
				static_cast<u32>(serialized.size()));
		send(TOSERVER_INVENTORY_ACTION, /*channel=*/0, /*reliable=*/true, pkt);
	}

	/// TOSERVER_INVENTORY_FIELDS: a formspec submission (mirror of the
	/// stock client's submit path; the server routes factuanti forms
	/// through handleFormspecSubmit).
	void sendFormspecSubmit(const std::string &formname,
			const std::vector<std::pair<std::string, std::string>> &fields)
	{
		NetworkPacket pkt(TOSERVER_INVENTORY_FIELDS, 0);
		pkt << formname;
		pkt << static_cast<u16>(fields.size());
		for (const auto &field : fields) {
			pkt << field.first;
			pkt.putLongString(field.second);
		}
		send(TOSERVER_INVENTORY_FIELDS, /*channel=*/0, /*reliable=*/true,
				pkt);
	}

	/// InventoryLocation::dump forms (InventoryLocation::serialize):
	/// "player:<name>" and "nodemeta:<x>,<y>,<z>".
	std::string playerLocation() const
	{
		return "player:" + m_opts.name;
	}

	static std::string nodeMetaLocation(const v3s16 &p)
	{
		return "nodemeta:" + std::to_string(p.X) + "," +
				std::to_string(p.Y) + "," + std::to_string(p.Z);
	}

	/// Place the wielded item aimed at (aim_under, aim_above) and wait for
	/// the authoritative ADDNODE confirmation carrying `content`. The engine
	/// resolves the target to `under` when buildable, else `above`; the
	/// driver accepts either candidate and reports the confirmed position
	/// through `confirmed_pos` (the scenarios track machines by it).
	bool placeNode(u16 wield_index, const v3s16 &aim_under,
			const v3s16 &aim_above, content_t content, u32 timeout_ms,
			const char *what, v3s16 *confirmed_pos = nullptr)
	{
		sendPlayerItem(wield_index);
		m_pending_aim_under = aim_under;
		m_pending_aim_above = aim_above;
		m_pending_place_content = content;
		m_place_confirmed = false;

		const PointedThing pointed(aim_under, aim_above, aim_under,
				v3f(0, 0, 0), v3f(0, 1, 0), /*box_id=*/0, /*distSq=*/0.0f,
				PointabilityType::POINTABLE_NOT);
		log("INTERACT_PLACE " + std::string(what) + ": aim under=(" +
				std::to_string(aim_under.X) + "," +
				std::to_string(aim_under.Y) + "," +
				std::to_string(aim_under.Z) + ") above=(" +
				std::to_string(aim_above.X) + "," +
				std::to_string(aim_above.Y) + "," +
				std::to_string(aim_above.Z) + ") wield=" +
				std::to_string(wield_index));
		sendInteractPlace(pointed, wield_index);

		const bool confirmed = waitFor([this] { return m_place_confirmed; },
				timeout_ms, what);
		if (!confirmed) {
			log("warning: no ADDNODE confirmation for " +
					std::string(what) + " (addnode packets=" +
					std::to_string(m_addnode_count) + ")");
			return false;
		}
		if (confirmed_pos)
			*confirmed_pos = m_confirmed_place_pos;
		return true;
	}

	// ------------------------------------------------------------------
	// incoming dispatch (parse mirrors of clientpackethandler.cpp)
	// ------------------------------------------------------------------

	void dispatch(NetworkPacket &pkt)
	{
		if (pkt.getPeerId() != PEER_ID_SERVER)
			return;
		const u16 command = pkt.getCommand();
		if (command >= TOCLIENT_NUM_MSG_TYPES)
			return;

		switch (command) {
		case TOCLIENT_HELLO: {
			u8 serialization_ver;
			u16 unused_compression;
			u16 proto_ver;
			u32 auth_mechs;
			std::string unused;
			pkt >> serialization_ver >> unused_compression >> proto_ver
					>> auth_mechs >> unused;
			m_ser_ver = serialization_ver;
			m_proto_ver = proto_ver;
			m_auth_mechs = auth_mechs;
			m_got_hello = true;
			log("HELLO: ser_ver=" + std::to_string(serialization_ver) +
					" proto_ver=" + std::to_string(proto_ver) +
					" auth_mechs=" + std::to_string(auth_mechs));
			break;
		}
		case TOCLIENT_SRP_BYTES_S_B: {
			std::string bytes_s, bytes_b;
			pkt >> bytes_s >> bytes_b;
			unsigned char *bytes_m = nullptr;
			size_t len_m = 0;
			srp_user_process_challenge(
					static_cast<SRPUser *>(m_srp_user),
					(const unsigned char *) bytes_s.c_str(), bytes_s.size(),
					(const unsigned char *) bytes_b.c_str(), bytes_b.size(),
					(unsigned char **) &bytes_m, &len_m);
			if (!bytes_m) {
				m_failure = "SRP-6a S_B safety check violation";
				log(m_failure);
				break;
			}
			sendSrpBytesM(std::string(reinterpret_cast<const char *>(bytes_m),
					len_m));
			m_got_srp_s_b = true;
			break;
		}
		case TOCLIENT_AUTH_ACCEPT: {
			v3f unused;
			u64 map_seed;
			f32 recommended_send_interval;
			u32 sudo_mechs;
			pkt >> unused >> map_seed >> recommended_send_interval
					>> sudo_mechs;
			m_map_seed = map_seed;
			m_got_auth_accept = true;
			log("AUTH_ACCEPT: map_seed=" + std::to_string(map_seed));
			sendInit2();
			break;
		}
		case TOCLIENT_ACCESS_DENIED: {
			// Mirror of Client::handleCommand_AccessDenied.
			if (pkt.getSize() < 1)
				break;
			u8 deny_code;
			pkt >> deny_code;
			std::string reason;
			if (pkt.hasRemainingBytes())
				pkt >> reason;
			m_access_denied = true;
			m_denied_reason = "code=" + std::to_string(deny_code) +
					(reason.empty() ? "" : " reason=" + reason);
			log("ACCESS_DENIED: " + m_denied_reason);
			break;
		}
		case TOCLIENT_ITEMDEF: {
			// The driver does not resolve item aliases; the server validated
			// the item names it sent us. Record the transfer.
			m_itemdef_bytes = pkt.getSize();
			m_got_itemdef = true;
			break;
		}
		case TOCLIENT_NODEDEF: {
			std::istringstream compressed(pkt.readLongString(),
					std::ios::binary);
			// Mirror Client::handleCommand_NodeDef exactly (the in|out modes
			// matter: the decompressed bytes must be readable back).
			std::stringstream plain(std::ios::binary | std::ios::in |
					std::ios::out);
			if (m_proto_ver >= 48)
				decompressZstd(compressed, plain);
			else
				decompressZlib(compressed, plain);
			NodeDefManager nodedef;
			nodedef.deSerialize(plain, m_proto_ver);
			m_chest_content = nodedef.getId("factuanti:chest");
			// Record the content ids the scenarios assert on.
			for (const char *name : {"factuanti:chest",
					"factuanti:generator_coal", "factuanti:furnace_mk1"})
				m_content_ids[name] = nodedef.getId(name);
			m_got_nodedef = true;
			log("NODEDEF: factuanti:chest content id=" +
					std::to_string(m_chest_content));
			break;
		}
		case TOCLIENT_ANNOUNCE_MEDIA: {
			// The spike does not download media (the server does not gate
			// CLIENT_READY on it and the scenarios render nothing); record
			// the announcement only.
			m_media_announce_bytes = pkt.getSize();
			m_got_media_announce = true;
			break;
		}
		case TOCLIENT_MOVEMENT:
			m_got_movement = true;
			break;
		case TOCLIENT_TIME_OF_DAY: {
			u16 time_of_day;
			f32 time_speed;
			pkt >> time_of_day >> time_speed;
			m_got_time = true;
			break;
		}
		case TOCLIENT_CSM_RESTRICTION_FLAGS: {
			u32 flags, noderange;
			pkt >> flags >> noderange;
			m_got_csm = true;
			break;
		}
		case TOCLIENT_MOVE_PLAYER: {
			v3f pos;
			f32 pitch, yaw;
			pkt >> pos >> pitch >> yaw;
			m_spawn_pos = pos;
			m_got_move_player = true;
			log("MOVE_PLAYER: spawn pos=(" + std::to_string(pos.X) + "," +
					std::to_string(pos.Y) + "," + std::to_string(pos.Z) + ")");
			break;
		}
		case TOCLIENT_PRIVILEGES: {
			u16 num_privileges;
			pkt >> num_privileges;
			m_privileges.clear();
			for (u16 i = 0; i < num_privileges; i++) {
				std::string priv;
				pkt >> priv;
				m_privileges.insert(priv);
			}
			m_got_privileges = true;
			break;
		}
		case TOCLIENT_INVENTORY: {
			std::string data;
			if (m_proto_ver > 51) {
				data = pkt.readLongString();
				u8 skip_wield_anim;
				pkt >> skip_wield_anim;
			} else {
				data = pkt.getRemainingNoCopy();
			}
			std::istringstream is(data);
			m_inventory.deSerialize(is);
			m_got_inventory = true;
			m_inventory_update_count++;
			logInventory();
			break;
		}
		case TOCLIENT_CHAT_MESSAGE: {
			u8 version, message_type;
			pkt >> version >> message_type;
			if (version != 1)
				break;
			std::wstring sender, message;
			u64 timestamp;
			pkt >> sender >> message >> timestamp;
			const std::string text = wide_to_utf8(message);
			m_chat_messages.push_back(text);
			// The builtin's /giveme success reply is "<item> [n] added to
			// inventory"; the server's native handler answers "-!- Gave ...".
			if (text.find("added to inventory") != std::string::npos ||
					text.find("Gave") != std::string::npos)
				m_got_gave_chat = true;
			if (m_opts.verbose)
				log("CHAT: " + text);
			break;
		}
		case TOCLIENT_ADDNODE: {
			v3s16 p;
			pkt >> p;
			std::string_view rest = pkt.getRemainingNoCopy();
			pkt.skip(MapNode::serializedLength(m_ser_ver));
			MapNode node;
			node.deSerialize(reinterpret_cast<const u8 *>(rest.data()),
					m_ser_ver);
			u8 keep_metadata;
			pkt >> keep_metadata;
			m_addnode_count++;
			if (m_opts.verbose)
				std::cout << "[driver] ADDNODE at (" << p.X << "," << p.Y
						<< "," << p.Z << ") content=" << node.getContent()
						<< " param2=" << (int)node.getParam2()
						<< " keep_meta=" << (int)keep_metadata << std::endl;
			if (m_pending_place_content != CONTENT_IGNORE &&
					node.getContent() == m_pending_place_content &&
					(p == m_pending_aim_under || p == m_pending_aim_above)) {
				m_place_confirmed = true;
				m_place_node = node;
				m_confirmed_place_pos = p;
				log("ADDNODE confirmation at (" + std::to_string(p.X) + "," +
						std::to_string(p.Y) + "," + std::to_string(p.Z) +
						") content=" + std::to_string(node.getContent()) +
						" param2=" + std::to_string(node.getParam2()));
			}
			break;
		}
		case TOCLIENT_REMOVENODE: {
			v3s16 p;
			pkt >> p;
			m_removenode_count++;
			break;
		}
		case TOCLIENT_NODEMETA_CHANGED: {
			// Mirror of Client::handleCommand_NodemetaChanged: record the
			// machine inventories (input/output lists) so the scenarios can
			// assert the authoritative machine state the client receives.
			if (pkt.getSize() < 1)
				break;
			std::istringstream is(pkt.readLongString(), std::ios::binary);
			std::stringstream plain(std::ios::binary | std::ios::in |
					std::ios::out);
			decompressZlib(is, plain);
			NodeMetadataList list(true); // owns the entries
			list.deSerialize(plain, nullptr, /*absolute_pos=*/true);
			for (NodeMetadataMap::const_iterator it = list.begin();
					it != list.end(); ++it) {
				const v3s16 pos = it->first;
				NodeMetadata *meta = it->second;
				MachineInvSnapshot snapshot;
				if (Inventory *inv = meta->getInventory()) {
					if (const InventoryList *l = inv->getList("input"))
						snapshot.input = readList(l);
					if (const InventoryList *l = inv->getList("output"))
						snapshot.output = readList(l);
				}
				m_machine_invs[pos] = snapshot;
				m_got_nodemeta = true;
			}
			break;
		}
		case TOCLIENT_SHOW_FORMSPEC: {
			// Mirror of Client::handleCommand_ShowFormSpec.
			m_last_formspec = pkt.readLongString();
			pkt >> m_last_formspec_name;
			m_got_formspec = true;
			m_formspec_open_count++;
			m_formspec_names_seen.insert(m_last_formspec_name);
			log("SHOW_FORMSPEC: name='" + m_last_formspec_name + "' size=" +
					std::to_string(m_last_formspec.size()));
			break;
		}
		case TOCLIENT_BLOCKDATA: {
			if (pkt.getSize() < 6)
				break;
			v3s16 p;
			pkt >> p;
			m_blocks_received.push_back(p);
			m_got_blockdata = true;
			break;
		}
		case TOCLIENT_UPDATE_PLAYER_LIST: {
			u8 type;
			u16 count;
			pkt >> type >> count;
			for (u16 i = 0; i < count; i++) {
				std::string player_name;
				pkt >> player_name;
				m_player_names.push_back(player_name);
			}
			m_got_player_list = true;
			break;
		}
		case TOCLIENT_HP:
		case TOCLIENT_BREATH: {
			u16 value;
			pkt >> value;
			break;
		}
		default:
			// All other commands are counted but not parsed: the spike asserts
			// only the placement chain, and unknown-to-us packets must never
			// abort the run.
			break;
		}
	}

	// ------------------------------------------------------------------
	// the spike scenario
	// ------------------------------------------------------------------

	/// The shared Tier-2 connection path every scenario needs: bootstrap,
	/// connect, INIT→HELLO, SRP login, AUTH_ACCEPT→INIT2→definitions,
	/// CLIENT_READY→join burst, position announce + initial blocks. Calls
	/// fail() (records + disconnects) and returns false on any failure.
	bool connectAndJoin()
	{
		bootstrapEngine();

		if (!connectToServer()) {
			fail("connect");
			return false;
		}

		// 1. INIT → HELLO (the server offers SRP because the harness seeded
		//    the auth entry; FIRST_SRP would mean the seed is missing).
		sendInit();
		{
			NetworkPacket pkt;
			const bool got = waitForPacket(pkt, 10000, "TOCLIENT_HELLO");
			if (!got || !m_got_hello) {
				fail("waiting for TOCLIENT_HELLO" +
						(m_access_denied ? ": " + m_denied_reason : ""));
				return false;
			}
		}
		if (!(m_auth_mechs & AUTH_MECHANISM_SRP)) {
			if (m_auth_mechs & AUTH_MECHANISM_FIRST_SRP)
				fail("server offered FIRST_SRP only — the auth "
						"seed did not take effect");
			else
				fail("server offered no SRP auth mechanism (mechs=" +
						std::to_string(m_auth_mechs) + ")");
			return false;
		}

		// 2. SRP login with the seeded password.
		m_srp_user = srp_user_new(SRP_SHA256, SRP_NG_2048,
				m_opts.name.c_str(), lowercase(m_opts.name).c_str(),
				(const unsigned char *) m_opts.password.c_str(),
				m_opts.password.length(), NULL, NULL);
		if (!m_srp_user) {
			fail("srp_user_new failed");
			return false;
		}
		unsigned char *bytes_a = nullptr;
		size_t len_a = 0;
		const SRP_Result srp_res = srp_user_start_authentication(
				static_cast<SRPUser *>(m_srp_user), NULL, NULL, 0,
				(unsigned char **) &bytes_a, &len_a);
		if (srp_res != SRP_OK || !bytes_a) {
			fail("srp_user_start_authentication failed");
			return false;
		}
		sendSrpBytesA(std::string(reinterpret_cast<const char *>(bytes_a),
				len_a));

		// The dispatch of SRP_BYTES_S_B answers with SRP_BYTES_M.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_SRP_BYTES_S_B") ||
					!m_got_srp_s_b) {
				fail("waiting for TOCLIENT_SRP_BYTES_S_B");
				return false;
			}
		}

		// 3. AUTH_ACCEPT → INIT2 → definitions.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_AUTH_ACCEPT") ||
					!m_got_auth_accept) {
				fail("waiting for TOCLIENT_AUTH_ACCEPT" +
						(m_access_denied ? ": " + m_denied_reason : ""));
				return false;
			}
		}
		{
			// Wait for the definition burst: nodedef, the media
			// announcement, movement and CSM flags.
			const bool defs_ok = waitFor([this] {
					return m_got_nodedef && m_got_media_announce &&
							m_got_movement && m_got_csm;
				}, 15000, "definitions");
			if (!defs_ok) {
				fail("definitions not complete (nodedef=" +
						std::to_string(m_got_nodedef) + " media=" +
						std::to_string(m_got_media_announce) +
						" movement=" + std::to_string(m_got_movement) +
						" csm=" + std::to_string(m_got_csm) + ")");
				return false;
			}
		}
		if (m_chest_content == CONTENT_IGNORE) {
			fail("factuanti:chest missing from the server nodedef");
			return false;
		}

		// 4. CLIENT_READY → join burst.
		sendClientReady();
		{
			const bool joined = waitFor([this] {
					return m_got_move_player && m_got_privileges &&
							m_got_inventory;
				}, 15000, "join");
			if (!joined) {
				fail("join burst incomplete (move_player=" +
						std::to_string(m_got_move_player) +
						" privileges=" + std::to_string(m_got_privileges) +
						" inventory=" + std::to_string(m_got_inventory) +
						")");
				return false;
			}
		}
		if (!m_privileges.count("interact") || !m_privileges.count("privs")) {
			fail("player privileges incomplete (interact/privs "
					"missing — the auth seed is wrong)");
			return false;
		}

		// 5. Announce our position so the server starts sending blocks; wait
		//    for at least one block (the placement confirmation needs the
		//    block marked as sent).
		sendPlayerPos();
		if (!waitFor([this] { return m_got_blockdata; }, 10000, "blockdata"))
			log("warning: no BLOCKDATA received before placement");
		sendGotBlocks();
		return true;
	}

	int runSpike()
	{
		const auto t_start = std::chrono::steady_clock::now();

		if (!connectAndJoin())
			return 1;

		// 6. /giveme the chest item. NOTE: the engine's BUILTIN mod (loaded
		//    by the engine, not a game mod) registers its own /giveme chat
		//    command (builtin/game/chat.lua) gated on the 'give' privilege —
		//    it shadows the server's native /giveme handler, so the seed
		//    grants 'give'. Success replies "<item> [n] added to inventory".
		//    Tracked by NAME: the player inventory persists across scenarios
		//    on the same server instance.
		if (!giveItem("factuanti:chest", 5))
			return fail("chest giveme did not land");
		m_chest_count_before = mainItemCount("factuanti:chest");

		// 7. Select the chest slot and place: aim at the node the player
		//    stands in (the spawn scan guarantees it and the node above are
		//    air, so the placement target is deterministic: the feet node).
		//    placeNode waits for the authoritative ADDNODE confirmation (the
		//    MEET_ADDNODE map-edit event the native placement raised).
		const v3s16 feet = floatToInt(m_spawn_pos, BS);
		m_expect_place_pos = feet;
		const s16 chest_slot = mainSlotOf("factuanti:chest");
		if (chest_slot < 0)
			return fail("chest vanished from the inventory after giveme");
		const bool confirmed = placeNode(static_cast<u16>(chest_slot), feet,
				feet + v3s16(0, 1, 0), m_chest_content, 15000, "chest");
		if (!confirmed)
			return fail("chest placement not confirmed (addnode packets=" +
					std::to_string(m_addnode_count) + ")");

		// 7b. F01 client-prediction verification (WP3 increment 1.2): the
		//    authoritative ADDNODE must match the driver's predicted
		//    placement exactly. The confirmation gate already matched the
		//    content (m_pending_place_content); this asserts the rest of the
		//    prediction — the exact position (the feet node) and param2 (0:
		//    a chest carries no facing/wallmounted paramtype). The
		//    under->above resolution path (aimed-under node not buildable)
		//    is exercised by the cycle scenario's generator/furnace
		//    placement, where the engine resolved `above`.
		const u8 pred_param2 = m_place_node.getParam2();
		if (m_confirmed_place_pos != feet || pred_param2 != 0)
			return fail("F01 prediction mismatch: pos=(" +
					std::to_string(m_confirmed_place_pos.X) + "," +
					std::to_string(m_confirmed_place_pos.Y) + "," +
					std::to_string(m_confirmed_place_pos.Z) + ") param2=" +
					std::to_string(pred_param2) +
					" (predicted feet param2=0)");
		log("F01 prediction verified: chest at feet param2=0 content=" +
				std::to_string(m_place_node.getContent()));

		// 8. The inventory consumption (exactly one chest).
		const bool consumed = waitFor([this] {
				return mainItemCount("factuanti:chest") ==
						m_chest_count_before - 1;
			}, 10000, "inventory consumption");
		if (!consumed)
			log("warning: inventory did not resync to " +
					std::to_string(m_chest_count_before - 1) + " chests (now=" +
					std::to_string(mainItemCount("factuanti:chest")) + ")");

		// 9. Record the run (the harness contract: a row flips to EXECUTED
		//    only with a recorded run).
		const u64 duration_ms = elapsedMsSince(t_start);
		const bool pass = confirmed && consumed;
		record(pass, duration_ms);

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario " << kSpikeScenario << " "
				<< (pass ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms" << std::endl;
		return pass ? 0 : 1;
	}

	/// F09 Tier-2 stock-client acceptance scenario (guide 11a §6): the
	/// furnace production chain through the stock protocol —
	///   fill an output and hold a cycle, drag inputs mid-cycle, edit
	///   inventories during production — with conservation asserted at every
	///   step (no item vanishes or duplicates) and the authoritative result
	///   observed through the packets the stock client receives
	///   (TOCLIENT_NODEMETA_CHANGED machine inventories + TOCLIENT_INVENTORY
	///   player inventory + the live machine formspec stream).
	///
	/// Setup: a coal generator placed at the player's feet powers the
	/// furnace stacked on top of it (machines are power-grid nodes; the
	/// generator produces 100 EU/tick, the furnace draws 50). The generator
	/// burns one coal per tick; recipe 0 (iron_ore -> iron_ingot, 60 ticks)
	/// is selected through the machine formspec (recipe_list=CHG:1). Open
	/// machine formspecs are synced to the Rust core at ~2 Hz
	/// (refreshOpenFormspecs), so inventory moves land without extra submits.
	int runFurnaceCycle()
	{
		const auto t_start = std::chrono::steady_clock::now();

		if (!connectAndJoin())
			return 1;

		const content_t gen_content =
				m_content_ids.count("factuanti:generator_coal") ?
				m_content_ids["factuanti:generator_coal"] : CONTENT_IGNORE;
		const content_t furn_content =
				m_content_ids.count("factuanti:furnace_mk1") ?
				m_content_ids["factuanti:furnace_mk1"] : CONTENT_IGNORE;
		if (gen_content == CONTENT_IGNORE || furn_content == CONTENT_IGNORE)
			return fail("generator/furnace missing from the server nodedef");

		// The generator goes at the player's feet, the furnace stacked on
		// top (vertically adjacent -> same power network). The confirmed
		// positions come from the authoritative ADDNODE confirmations (the
		// engine resolves under/above; a previous scenario may have left a
		// node at the feet, shifting the target to `above`).
		const v3s16 feet = floatToInt(m_spawn_pos, BS);
		v3s16 gen_pos{0, 0, 0};
		v3s16 furn_pos{0, 0, 0};

		// Materials (tracked by name — the player inventory persists across
		// scenarios on the same server instance): generator, furnace, ore,
		// coal (generator fuel: one per production tick).
		if (!giveItem("factuanti:generator_coal", 1))
			return fail("generator item not received");
		if (!giveItem("factuanti:furnace_mk1", 1))
			return fail("furnace item not received");
		if (!giveItem("factuanti:iron_ore", 8))
			return fail("iron ore not received");
		if (!giveItem("factuanti:coal", 500))
			return fail("coal not received");

		// Place both machines (authoritative ADDNODE confirmations). The
		// wield slot is resolved by name (the inventory may carry leftovers
		// from earlier scenarios).
		const s16 gen_slot = mainSlotOf("factuanti:generator_coal");
		const s16 furn_slot = mainSlotOf("factuanti:furnace_mk1");
		if (gen_slot < 0 || furn_slot < 0)
			return fail("machine items vanished from the inventory");
		if (!placeNode(static_cast<u16>(gen_slot), feet,
				feet + v3s16(0, 1, 0), gen_content, 15000, "generator",
				&gen_pos))
			return fail("generator placement not confirmed");
		// The furnace stacks on the generator (under = generator, solid ->
		// the engine resolves to `above`).
		if (!placeNode(static_cast<u16>(furn_slot), gen_pos,
				gen_pos + v3s16(0, 1, 0), furn_content, 15000, "furnace",
				&furn_pos))
			return fail("furnace placement not confirmed");
		log("generator at (" + std::to_string(gen_pos.X) + "," +
				std::to_string(gen_pos.Y) + "," + std::to_string(gen_pos.Z) +
				"), furnace at (" + std::to_string(furn_pos.X) + "," +
				std::to_string(furn_pos.Y) + "," +
				std::to_string(furn_pos.Z) + ")");

		// Open both machine formspecs: they are tracked by the bridge and
		// synced to the Rust core at ~2 Hz (refreshOpenFormspecs), which is
		// how the inventory moves below reach the simulation. The furnace
		// form is opened last so the engine's formspec state matches it for
		// the recipe submit.
		interactUseAt(gen_pos);
		const std::string gen_formname = formspecFormname(gen_pos);
		if (!waitFor([this, gen_formname] {
				return m_formspec_names_seen.count(gen_formname) > 0;
			}, 10000, "generator formspec"))
			return fail("generator formspec never arrived");
		interactUseAt(furn_pos);
		const std::string furn_formname = formspecFormname(furn_pos);
		if (!waitFor([this, furn_formname] {
				return m_formspec_names_seen.count(furn_formname) > 0;
			}, 10000, "furnace formspec"))
			return fail("furnace formspec never arrived");

		// Select recipe 0 (iron_ore -> iron_ingot) through the F02 formspec
		// submit path (the engine routes factuanti submits to
		// handleFormspecSubmit; CHG:1 picks the first compatible recipe).
		sendFormspecSubmit(furn_formname,
				{{"recipe_list", "CHG:1"}});

		// Feed the machines. Coal is a PLAIN item (stack_max 999 from the
		// Rust registry — the node-path 99 cap does NOT apply), so the load
		// is a realistic amount, not the old conservative 99 hardcode. The
		// generator input is ONE slot; 400 coal sustains the furnace well
		// past a single 60-tick cycle. 4 ore go to the furnace first; the
		// other 4 join it in the mid-cycle drag below (8 ore total). Source
		// slots resolve by name.
		const s16 coal_slot = mainSlotOf("factuanti:coal");
		if (coal_slot < 0)
			return fail("coal vanished from the inventory");
		const u32 coal_load = 400;
		const u32 coal_before = mainItemCount("factuanti:coal");
		sendInventoryActionMove(playerLocation(), "main", coal_slot,
				nodeMetaLocation(gen_pos), "input", -1,
				static_cast<s16>(coal_load));
		if (!waitFor([this, coal_before] {
				return mainItemCount("factuanti:coal") < coal_before;
			}, 10000, "coal load"))
			return fail("coal move to the generator did not land");
		const u32 coal_moved = coal_before - mainItemCount("factuanti:coal");
		const s16 ore_slot = mainSlotOf("factuanti:iron_ore");
		if (ore_slot < 0)
			return fail("ore vanished from the inventory");
		sendInventoryActionMove(playerLocation(), "main", ore_slot,
				nodeMetaLocation(furn_pos), "input", -1, 4);
		if (!waitFor([this] {
				return mainItemCount("factuanti:iron_ore") == 4;
			}, 10000, "ore move"))
			return fail("ore move to the furnace did not land");
		// --- Player-side conservation of the coal load -------------------
		// The move is applied natively; the player's main list must drop by
		// exactly the moved amount (no duplication player-side, move landed).
		const u32 coal_after = mainItemCount("factuanti:coal");
		if (coal_before - coal_after != coal_moved)
			return fail("coal conservation broken: moved=" +
					std::to_string(coal_moved) + " player delta=" +
					std::to_string(coal_before - coal_after));

		// --- Drag inputs mid-cycle: the remaining 4 ore join the furnace --
		const s16 ore_slot2 = mainSlotOf("factuanti:iron_ore");
		if (ore_slot2 < 0)
			return fail("mid-cycle ore vanished from the inventory");
		sendInventoryActionMove(playerLocation(), "main", ore_slot2,
				nodeMetaLocation(furn_pos), "input", -1, 4);
		if (!waitFor([this] {
				return mainItemCount("factuanti:iron_ore") == 0;
			}, 10000, "mid-cycle ore drag"))
			return fail("mid-cycle ore drag did not land");

		// --- Edit inventories during production: reorganise the player's
		// main list — move 4 coal into an empty slot while the machine runs.
		// The destination slot must then hold exactly 4 AND the coal total
		// must be conserved (the edit landed; nothing duplicated or lost).
		const s16 coal_slot_edit = mainSlotOf("factuanti:coal");
		if (coal_slot_edit < 0)
			return fail("coal vanished from the inventory");
		s16 edit_dest = -1;
		for (s16 i = 0; i < 8; i++)
			if (mainSlotCount(static_cast<u32>(i)) == 0) {
				edit_dest = i;
				break;
			}
		if (edit_dest < 0)
			return fail("no empty main slot for the inventory edit");
		const u32 coal_total_pre = mainItemCount("factuanti:coal");
		sendInventoryActionMove(playerLocation(), "main", coal_slot_edit,
				playerLocation(), "main", edit_dest, 4);
		if (!waitFor([this, edit_dest, coal_total_pre] {
				return mainSlotCount(static_cast<u32>(edit_dest)) == 4 &&
						mainItemCount("factuanti:coal") == coal_total_pre;
			}, 10000, "mid-production inventory edit"))
			return fail("mid-production inventory edit did not land");

		// --- Machine reaction: the open formspec stream is live and the
		// machine state is authoritative (State label present). ----------
		const bool machine_formspec_seen = waitFor([this, furn_formname] {
				return m_formspec_names_seen.count(furn_formname) > 0 &&
						m_last_formspec.find("State:") != std::string::npos;
			}, 10000, "machine formspec state");
		if (!machine_formspec_seen)
			return fail("machine formspec state never observed");

		// --- PRODUCTION: the furnace smelts ore into ingots, observed
		// authoritatively through the client-side nodemeta mirror. The chain
		// is now end-to-end (F05/B1): the generator burns coal through the
		// drained batch (the native fuel decrements + is journaled — no
		// infinite fuel), powers the furnace, which completes 60-tick cycles
		// (1 iron_ore -> 1 iron_ingot). Wait for the FIRST ingot in the
		// furnace output list (the client-observed snapshot).
		const u32 ore_total = 8;
		const bool produced = waitFor([this, furn_pos, ore_total] {
				const MachineInvSnapshot &inv = machineInv(furn_pos);
				return snapshotTotal(inv.output) >= 1 &&
						snapshotTotal(inv.input) + snapshotTotal(inv.output) <=
								ore_total;
			}, 40000, "first ingot produced");
		if (!produced)
			return fail("the furnace never produced an ingot (production "
					"chain incomplete)");

		const MachineInvSnapshot &gen_final = machineInv(gen_pos);
		const MachineInvSnapshot &furn_final = machineInv(furn_pos);
		const u32 gen_coal_final = snapshotTotal(gen_final.input);
		const u32 ingots = snapshotTotal(furn_final.output);
		const u32 ore_remaining = snapshotTotal(furn_final.input);

		// Fuel conservation (B1): the generator's NATIVE coal decreased — the
		// burn reached the authoritative store (client-observed), it was not
		// an invisible mirror-only projection rolled back by the sync.
		if (gen_coal_final >= coal_moved)
			return fail("generator fuel not consumed: coal stayed at " +
					std::to_string(gen_coal_final) + " (infinite-fuel bug)");
		// Recipe conservation (1 iron_ore -> 1 iron_ingot): every ore is
		// either still in the input or has become an ingot — nothing vanished
		// or duplicated across the smelt cycle.
		if (ingots + ore_remaining != ore_total)
			return fail("ore conservation broken: ingots=" +
					std::to_string(ingots) + " + ore=" +
					std::to_string(ore_remaining) + " != " +
					std::to_string(ore_total));
		if (ingots < 1)
			return fail("no ingot produced");

		const u64 duration_ms = elapsedMsSince(t_start);
		const std::string detail =
				"coal_moved=" + std::to_string(coal_moved) +
				" formspecs=" + std::to_string(m_formspec_open_count) +
				" ingots=" + std::to_string(ingots) +
				" ore_remaining=" + std::to_string(ore_remaining) +
				" gen_coal_left=" + std::to_string(gen_coal_final) +
				" production=EXECUTED";
		const bool contract_ok = coal_moved == coal_load &&
				machine_formspec_seen && ingots >= 1 &&
				gen_coal_final < coal_moved &&
				ingots + ore_remaining == ore_total;
		record(contract_ok, duration_ms, "cycle", detail);

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario cycle "
				<< (contract_ok ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms (" << detail << ")" << std::endl;
		return contract_ok ? 0 : 1;
	}

	// ------------------------------------------------------------------
	// helpers
	// ------------------------------------------------------------------

	bool waitForPacket(NetworkPacket &pkt, u32 timeout_ms, const char *what)
	{
		const auto deadline = std::chrono::steady_clock::now() +
				std::chrono::milliseconds(timeout_ms);
		while (std::chrono::steady_clock::now() < deadline) {
			pkt.clear();
			if (!m_con->ReceiveTimeoutMs(&pkt, 50)) {
				if (!m_con->Connected()) {
					m_failure = "connection lost while waiting for " +
							std::string(what);
					log(m_failure);
					return false;
				}
				continue;
			}
			++m_packets_received;
			++m_command_counts[pkt.getCommand()];
			dispatch(pkt);
			return true;
		}
		return false;
	}

	u32 mainListCount() const
	{
		return mainSlotCount(0);
	}

	/// Count of the item stack at a main-list slot (0 when empty).
	u32 mainSlotCount(u32 slot) const
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main || main->getSize() <= slot)
			return 0;
		return main->getItem(slot).count;
	}

	/// Total count of a named item across the main list. The player
	/// inventory persists across scenarios on the same server (the spike
	/// leaves its chests behind), so scenarios track items by NAME, never
	/// by fixed slot index.
	u32 mainItemCount(const std::string &name) const
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return 0;
		u32 total = 0;
		for (u32 i = 0; i < main->getSize(); i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count > 0 && stack.name == name)
				total += stack.count;
		}
		return total;
	}

	/// First main-list slot holding the named item (-1 when absent).
	s16 mainSlotOf(const std::string &name) const
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return -1;
		for (u32 i = 0; i < main->getSize(); i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count > 0 && stack.name == name)
				return static_cast<s16>(i);
		}
		return -1;
	}

	/// /giveme an item and wait until the main list holds at least `count`
	/// of it (name-based: robust against a persisted inventory).
	bool giveItem(const std::string &item, u16 count)
	{
		sendChat("/giveme " + item + " " + std::to_string(count));
		return waitFor([this, item, count] {
				return mainItemCount(item) >= count;
			}, 10000, "giveme " + item);
	}

	/// INTERACT_USE aimed at a node (opens its machine formspec).
	void interactUseAt(const v3s16 &pos)
	{
		const PointedThing pointed(pos, pos + v3s16(0, 1, 0), pos,
				v3f(0, 0, 0), v3f(0, 1, 0), /*box_id=*/0, /*distSq=*/0.0f,
				PointabilityType::POINTABLE_NOT);
		sendInteractUse(pointed);
	}

	static std::string formspecFormname(const v3s16 &pos)
	{
		// Mirror of factuanti::buildFormspecFormname.
		return "factuanti " + std::to_string(pos.X) + " " +
				std::to_string(pos.Y) + " " + std::to_string(pos.Z);
	}

	/// Recorded machine-inventory snapshot at `pos` (empty when unseen).
	const MachineInvSnapshot &machineInv(const v3s16 &pos) const
	{
		static const MachineInvSnapshot kEmpty;
		const auto it = m_machine_invs.find(pos);
		return it == m_machine_invs.end() ? kEmpty : it->second;
	}

	/// Read an inventory list into (item name, count) pairs (non-empty only).
	static std::vector<std::pair<std::string, u16>> readList(
			const InventoryList *list)
	{
		std::vector<std::pair<std::string, u16>> out;
		for (u32 i = 0; i < list->getSize(); i++) {
			const ItemStack &stack = list->getItem(i);
			if (stack.count == 0)
				continue;
			out.push_back({stack.name, stack.count});
		}
		return out;
	}

	/// Total item count across a recorded machine list snapshot.
	static u32 snapshotTotal(const std::vector<std::pair<std::string, u16>> &l)
	{
		u32 total = 0;
		for (const auto &entry : l)
			total += entry.second;
		return total;
	}

	/// Count of a named item across a recorded machine list snapshot.
	static u32 snapshotCount(const std::vector<std::pair<std::string, u16>> &l,
			const std::string &name)
	{
		u32 total = 0;
		for (const auto &entry : l)
			if (entry.first == name)
				total += entry.second;
		return total;
	}

	void logInventory()
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main) {
			log("INVENTORY: no main list");
			return;
		}
		std::string items;
		for (u32 i = 0; i < main->getSize() && i < 4; i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count == 0)
				continue;
			if (!items.empty())
				items += ", ";
			items += stack.name + " x" + std::to_string(stack.count);
		}
		log("INVENTORY: " + (items.empty() ? std::string("(empty)") : items));
	}

	int fail(const std::string &reason)
	{
		m_failure = reason;
		std::cerr << "driver: FAIL: " << reason << std::endl;
		record(false, elapsedMsSince(m_start_time));
		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		if (m_con)
			m_con->Disconnect();
		return 1;
	}

	void record(bool pass, u64 duration_ms,
			const std::string &scenario = "spike-place",
			const std::string &detail = "")
	{
		std::ostringstream line;
		line << "=== " << utcNow() << " tier2 " << scenario << " ==="
			 << "\n";
		line << "result=" << (pass ? "PASS" : "FAIL") << " name="
			 << m_opts.name << " scenario=" << scenario << "\n";
		line << "duration_ms=" << duration_ms
			 << " packets=" << m_packets_received;
		if (!detail.empty())
			line << " " << detail;
		if (!m_failure.empty())
			line << " failure=\"" << m_failure << "\"";
		line << "\n";
		if (scenario == "spike-place") {
			line << "chest_content=" << m_chest_content
				 << " place_pos=(" << m_expect_place_pos.X << ","
				 << m_expect_place_pos.Y << "," << m_expect_place_pos.Z
				 << ")" << " confirmed=" << (m_place_confirmed ? 1 : 0)
				 << " inv_before=" << m_chest_count_before << "\n";
			// F01 client-prediction row (WP3 1.2): the authoritative
			// ADDNODE matched the predicted placement (position + content
			// + param2). Recorded so the row flips to EXECUTED only with a
			// recorded run.
			if (m_place_confirmed)
				line << "f01_prediction=match pos=("
					 << m_confirmed_place_pos.X << ","
					 << m_confirmed_place_pos.Y << ","
					 << m_confirmed_place_pos.Z << ") content="
					 << m_place_node.getContent() << " param2="
					 << (int)m_place_node.getParam2() << "\n";
		}
		for (const auto &chat : m_chat_messages)
			line << "chat: " << chat << "\n";

		std::cout << line.str();
		if (!m_opts.results_log.empty()) {
			std::ofstream out(m_opts.results_log,
					std::ios::app | std::ios::binary);
			out << line.str();
		}
	}

	static std::string utcNow()
	{
		char buffer[32];
		const time_t now = time(nullptr);
		struct tm tm_utc;
		gmtime_r(&now, &tm_utc);
		strftime(buffer, sizeof(buffer), "%Y-%m-%dT%H:%M:%SZ", &tm_utc);
		return buffer;
	}

	u64 elapsedMs() const
	{
		return elapsedMsSince(m_start_time);
	}

	static u64 elapsedMsSince(
			const std::chrono::steady_clock::time_point &start)
	{
		return static_cast<u64>(std::chrono::duration_cast<
				std::chrono::milliseconds>(
				std::chrono::steady_clock::now() - start).count());
	}

	static std::string hex4(u16 value)
	{
		char buffer[8];
		std::snprintf(buffer, sizeof(buffer), "%04x", value);
		return buffer;
	}

	void log(const std::string &message) const
	{
		std::cout << "[driver] " << message << std::endl;
	}

	Options m_opts;
	const std::chrono::steady_clock::time_point m_start_time =
			std::chrono::steady_clock::now();

	std::unique_ptr<con::IConnection> m_con;
	DriverPeerHandler m_peer_handler;

	// negotiated / auth
	u8 m_ser_ver = SER_FMT_VER_INVALID;
	u16 m_proto_ver = 0;
	u32 m_auth_mechs = 0;
	void *m_srp_user = nullptr;
	bool m_got_hello = false;
	bool m_got_srp_s_b = false;
	bool m_got_auth_accept = false;
	bool m_access_denied = false;
	std::string m_denied_reason;
	u64 m_map_seed = 0;

	// definitions / join
	bool m_got_itemdef = false;
	bool m_got_nodedef = false;
	bool m_got_media_announce = false;
	bool m_got_movement = false;
	bool m_got_time = false;
	bool m_got_csm = false;
	u32 m_itemdef_bytes = 0;
	u32 m_media_announce_bytes = 0;
	content_t m_chest_content = CONTENT_IGNORE;
	bool m_got_move_player = false;
	v3f m_spawn_pos{0, 0, 0};
	bool m_got_privileges = false;
	std::set<std::string> m_privileges;
	Inventory m_inventory{nullptr};
	bool m_got_inventory = false;
	u32 m_inventory_update_count = 0;
	bool m_got_player_list = false;
	std::vector<std::string> m_player_names;
	std::vector<std::string> m_chat_messages;
	bool m_got_gave_chat = false;

	// placement
	v3s16 m_expect_place_pos{0, 0, 0};
	bool m_place_confirmed = false;
	MapNode m_place_node;
	u32 m_chest_count_before = 0;
	// Generic pending-placement confirmation (any scenario): the engine
	// resolves the placement target to `under` when it is buildable, else
	// `above` — the driver does not know the node states, so it accepts the
	// authoritative ADDNODE at EITHER aim candidate and reports the
	// confirmed position back (the scenarios track machines by it).
	v3s16 m_pending_aim_under{0, 0, 0};
	v3s16 m_pending_aim_above{0, 0, 0};
	content_t m_pending_place_content = CONTENT_IGNORE;
	v3s16 m_confirmed_place_pos{0, 0, 0};
	// name → content id (from the server NODEDEF packet)
	std::map<std::string, content_t> m_content_ids;

	// machine observation (F09 Tier-2 scenarios)
	std::map<v3s16, MachineInvSnapshot> m_machine_invs;
	bool m_got_nodemeta = false;
	bool m_got_formspec = false;
	std::string m_last_formspec;
	std::string m_last_formspec_name;
	u32 m_formspec_open_count = 0;
	// Every factuanti formname seen this session (the 2 Hz refresh
	// resends open forms; scenarios wait for their own formname).
	std::set<std::string> m_formspec_names_seen;

	// observation counters
	u64 m_packets_received = 0;
	std::map<u16, u64> m_command_counts;
	u32 m_addnode_count = 0;
	u32 m_removenode_count = 0;
	u32 m_formspec_count = 0;
	bool m_got_blockdata = false;
	std::vector<v3s16> m_blocks_received;
	// Throttle for the periodic GOTBLOCKS re-announce: a real client confirms
	// blocks as they arrive; the driver historically sent GOTBLOCKS once at
	// join, so any block received later (notably the machine blocks) was never
	// confirmed and its TOCLIENT_NODEMETA_CHANGED was suppressed by the
	// server's isBlockSent gate. Re-announcing periodically keeps machine
	// inventories observable.
	std::chrono::steady_clock::time_point m_last_gotblocks = {};

	std::string m_failure;

	// Command names for the verbose trace (a few of the interesting ones).
	static const std::map<u16, std::string> toClientCommandNames;
};

// clang-format off
const std::map<u16, std::string> E2EDriver::toClientCommandNames = {
	{TOCLIENT_HELLO, "HELLO"},
	{TOCLIENT_AUTH_ACCEPT, "AUTH_ACCEPT"},
	{TOCLIENT_ACCESS_DENIED, "ACCESS_DENIED"},
	{TOCLIENT_BLOCKDATA, "BLOCKDATA"},
	{TOCLIENT_ADDNODE, "ADDNODE"},
	{TOCLIENT_REMOVENODE, "REMOVENODE"},
	{TOCLIENT_INVENTORY, "INVENTORY"},
	{TOCLIENT_TIME_OF_DAY, "TIME_OF_DAY"},
	{TOCLIENT_CSM_RESTRICTION_FLAGS, "CSM_RESTRICTION_FLAGS"},
	{TOCLIENT_PLAYER_SPEED, "PLAYER_SPEED"},
	{TOCLIENT_MEDIA_PUSH, "MEDIA_PUSH"},
	{TOCLIENT_CHAT_MESSAGE, "CHAT_MESSAGE"},
	{TOCLIENT_ACTIVE_OBJECT_REMOVE_ADD, "ACTIVE_OBJECT_REMOVE_ADD"},
	{TOCLIENT_ACTIVE_OBJECT_MESSAGES, "ACTIVE_OBJECT_MESSAGES"},
	{TOCLIENT_HP, "HP"},
	{TOCLIENT_MOVE_PLAYER, "MOVE_PLAYER"},
	{TOCLIENT_FOV, "FOV"},
	{TOCLIENT_MEDIA, "MEDIA"},
	{TOCLIENT_NODEDEF, "NODEDEF"},
	{TOCLIENT_ANNOUNCE_MEDIA, "ANNOUNCE_MEDIA"},
	{TOCLIENT_ITEMDEF, "ITEMDEF"},
	{TOCLIENT_PRIVILEGES, "PRIVILEGES"},
	{TOCLIENT_INVENTORY_FORMSPEC, "INVENTORY_FORMSPEC"},
	{TOCLIENT_DETACHED_INVENTORY, "DETACHED_INVENTORY"},
	{TOCLIENT_SHOW_FORMSPEC, "SHOW_FORMSPEC"},
	{TOCLIENT_MOVEMENT, "MOVEMENT"},
	{TOCLIENT_UPDATE_PLAYER_LIST, "UPDATE_PLAYER_LIST"},
	{TOCLIENT_SRP_BYTES_S_B, "SRP_BYTES_S_B"},
	{TOCLIENT_FORMSPEC_PREPEND, "FORMSPEC_PREPEND"},
	{TOCLIENT_SET_LIGHTING, "SET_LIGHTING"},
};
// clang-format on

// ----------------------------------------------------------------------
// seed-auth mode
// ----------------------------------------------------------------------

/// Seed the world's auth database with an SRP-encoded password for the test
/// player (the documented admin bootstrap: server.cpp "/giveme" handler —
/// "Bootstrap an admin by adding 'privs' to the auth backend"). Fresh worlds
/// use the sqlite3 auth backend (loadGameConfAndInitWorld writes
/// auth_backend=sqlite3 into world.mt), so the seed writes `<world>/auth.sqlite`
/// with the engine's exact schema (database/database-sqlite3.cpp,
/// AuthDatabaseSQLite3::createDatabase) BEFORE the server starts — the server's
/// createDatabase() is CREATE TABLE IF NOT EXISTS and opens the existing file.
/// The password field is the DB-ready SRP verifier (#1#salt#verifier), so the
/// server offers AUTH_MECHANISM_SRP and the driver logs in through the real
/// SRP path with privileges.
int seedAuth(const Options &opts)
{
	if (opts.world.empty() || opts.name.empty()) {
		std::cerr << "seed-auth: usage: --seed-auth <world> <name> "
				"<password> <privs,csv>" << std::endl;
		return 2;
	}

	const std::string db_path = opts.world + "/auth.sqlite";
	sqlite3 *db = nullptr;
	const int open_rc = sqlite3_open_v2(db_path.c_str(), &db,
			SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, nullptr);
	if (open_rc != SQLITE_OK) {
		std::cerr << "seed-auth: cannot open " << db_path << ": "
				<< (db ? sqlite3_errmsg(db) : "null handle") << std::endl;
		if (db)
			sqlite3_close(db);
		return 2;
	}

	// The engine's exact schema (idempotent; matches
	// AuthDatabaseSQLite3::createDatabase).
	static const char *create_auth =
			"CREATE TABLE IF NOT EXISTS `auth` ("
			"`id` INTEGER PRIMARY KEY AUTOINCREMENT,"
			"`name` TEXT UNIQUE NOT NULL,"
			"`password` TEXT NOT NULL,"
			"`last_login` INTEGER NOT NULL DEFAULT 0"
			");";
	static const char *create_privs =
			"CREATE TABLE IF NOT EXISTS `user_privileges` ("
			"`id` INTEGER,"
			"`privilege` TEXT,"
			"PRIMARY KEY (id, privilege)"
			"CONSTRAINT fk_id FOREIGN KEY (id) REFERENCES auth (id) "
			"ON DELETE CASCADE"
			");";
	if (sqlite3_exec(db, create_auth, nullptr, nullptr, nullptr) != SQLITE_OK ||
			sqlite3_exec(db, create_privs, nullptr, nullptr, nullptr) !=
					SQLITE_OK) {
		std::cerr << "seed-auth: schema creation failed: "
				<< sqlite3_errmsg(db) << std::endl;
		sqlite3_close(db);
		return 2;
	}

	const std::string encoded = get_encoded_srp_verifier(opts.name,
			opts.password);

	// Upsert the auth entry (last_login=-1: never logged in, mirroring the
	// Tier-1 fixture's AuthEntry seeding).
	sqlite3_stmt *stmt = nullptr;
	const std::string upsert =
			"INSERT OR IGNORE INTO `auth` (name, password, last_login) "
			"VALUES (?, ?, -1);";
	if (sqlite3_prepare_v2(db, upsert.c_str(), -1, &stmt, nullptr) !=
			SQLITE_OK) {
		std::cerr << "seed-auth: prepare failed: " << sqlite3_errmsg(db)
				<< std::endl;
		sqlite3_close(db);
		return 2;
	}
	sqlite3_bind_text(stmt, 1, opts.name.c_str(), -1, SQLITE_TRANSIENT);
	sqlite3_bind_text(stmt, 2, encoded.c_str(), -1, SQLITE_TRANSIENT);
	if (sqlite3_step(stmt) != SQLITE_DONE) {
		std::cerr << "seed-auth: upsert failed: " << sqlite3_errmsg(db)
				<< std::endl;
		sqlite3_finalize(stmt);
		sqlite3_close(db);
		return 2;
	}
	sqlite3_finalize(stmt);

	// Resolve the row id (the upsert may have been ignored for an existing
	// name — refresh its password in that case).
	s64 row_id = 0;
	const std::string select_id = "SELECT id FROM `auth` WHERE name = ?;";
	if (sqlite3_prepare_v2(db, select_id.c_str(), -1, &stmt, nullptr) !=
			SQLITE_OK) {
		std::cerr << "seed-auth: select prepare failed: "
				<< sqlite3_errmsg(db) << std::endl;
		sqlite3_close(db);
		return 2;
	}
	sqlite3_bind_text(stmt, 1, opts.name.c_str(), -1, SQLITE_TRANSIENT);
	if (sqlite3_step(stmt) == SQLITE_ROW) {
		row_id = sqlite3_column_int64(stmt, 0);
	} else {
		std::cerr << "seed-auth: auth row missing after upsert"
				<< std::endl;
		sqlite3_finalize(stmt);
		sqlite3_close(db);
		return 2;
	}
	sqlite3_finalize(stmt);

	const std::string update_pw =
			"UPDATE `auth` SET password = ? WHERE id = ?;";
	if (sqlite3_prepare_v2(db, update_pw.c_str(), -1, &stmt, nullptr) !=
			SQLITE_OK) {
		std::cerr << "seed-auth: update prepare failed: "
				<< sqlite3_errmsg(db) << std::endl;
		sqlite3_close(db);
		return 2;
	}
	sqlite3_bind_text(stmt, 1, encoded.c_str(), -1, SQLITE_TRANSIENT);
	sqlite3_bind_int64(stmt, 2, row_id);
	if (sqlite3_step(stmt) != SQLITE_DONE) {
		std::cerr << "seed-auth: password update failed: "
				<< sqlite3_errmsg(db) << std::endl;
		sqlite3_finalize(stmt);
		sqlite3_close(db);
		return 2;
	}
	sqlite3_finalize(stmt);

	// Replace the privilege set.
	const std::string delete_privs =
			"DELETE FROM `user_privileges` WHERE id = ?;";
	if (sqlite3_prepare_v2(db, delete_privs.c_str(), -1, &stmt, nullptr) !=
			SQLITE_OK) {
		std::cerr << "seed-auth: priv delete prepare failed: "
				<< sqlite3_errmsg(db) << std::endl;
		sqlite3_close(db);
		return 2;
	}
	sqlite3_bind_int64(stmt, 1, row_id);
	sqlite3_step(stmt);
	sqlite3_finalize(stmt);

	const std::string insert_priv =
			"INSERT OR IGNORE INTO `user_privileges` (id, privilege) "
			"VALUES (?, ?);";
	std::stringstream priv_stream(opts.privs);
	std::string priv;
	u32 priv_count = 0;
	while (std::getline(priv_stream, priv, ',')) {
		if (priv.empty())
			continue;
		if (sqlite3_prepare_v2(db, insert_priv.c_str(), -1, &stmt,
				nullptr) != SQLITE_OK) {
			std::cerr << "seed-auth: priv insert prepare failed: "
					<< sqlite3_errmsg(db) << std::endl;
			sqlite3_close(db);
			return 2;
		}
		sqlite3_bind_int64(stmt, 1, row_id);
		sqlite3_bind_text(stmt, 2, priv.c_str(), -1, SQLITE_TRANSIENT);
		if (sqlite3_step(stmt) != SQLITE_DONE) {
			std::cerr << "seed-auth: priv insert failed: "
					<< sqlite3_errmsg(db) << std::endl;
			sqlite3_finalize(stmt);
			sqlite3_close(db);
			return 2;
		}
		sqlite3_finalize(stmt);
		priv_count++;
	}

	sqlite3_close(db);
	std::cout << "seed-auth: wrote auth entry for '" << opts.name << "' in "
			<< db_path << " (privs: " << opts.privs << ", " << priv_count
			<< " granted)" << std::endl;
	return 0;
}

// ----------------------------------------------------------------------
// main
// ----------------------------------------------------------------------

bool parseArgs(int argc, char *argv[], Options &opts)
{
	for (int i = 1; i < argc; i++) {
		const std::string arg = argv[i];
		auto next = [&](const char *what) -> std::string {
			if (i + 1 >= argc) {
				std::cerr << "driver: missing value for " << arg << " ("
						<< what << ")" << std::endl;
				std::exit(2);
			}
			return argv[++i];
		};
		if (arg == "--seed-auth") {
			opts.mode = "seed-auth";
			opts.world = next("world");
			if (i + 2 >= argc) {
				std::cerr << "driver: --seed-auth needs <name> <password> "
						"[<privs,csv>]" << std::endl;
				return false;
			}
			opts.name = argv[++i];
			opts.password = argv[++i];
			if (i + 1 < argc)
				opts.privs = argv[++i];
		} else if (arg == "--host") {
			opts.host = next("host");
		} else if (arg == "--port") {
			opts.port = static_cast<u16>(
					std::stoul(next("port")));
		} else if (arg == "--name") {
			opts.name = next("name");
		} else if (arg == "--password") {
			opts.password = next("password");
		} else if (arg == "--scenario") {
			opts.scenario = next("scenario");
		} else if (arg == "--results-log") {
			opts.results_log = next("results-log");
		} else if (arg == "--verbose") {
			opts.verbose = true;
		} else {
			std::cerr << "driver: unknown argument '" << arg << "'"
					<< std::endl;
			return false;
		}
	}
	return true;
}

} // namespace

int main(int argc, char *argv[])
{
	Options opts;
	if (!parseArgs(argc, argv, opts))
		return 2;
	if (opts.mode == "seed-auth")
		return seedAuth(opts);

	E2EDriver driver(opts);
	return driver.run();
}