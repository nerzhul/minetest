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

	int run()
	{
		if (m_opts.scenario != "spike") {
			std::cerr << "driver: unknown scenario '" << m_opts.scenario
					<< "' (this build implements 'spike')" << std::endl;
			return 2;
		}
		return runSpike();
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
	bool waitFor(Pred pred, u32 timeout_ms, const char *what)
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

	/// Mirror of Client::interact with INTERACT_PLACE.
	void sendInteractPlace(const PointedThing &pointed)
	{
		NetworkPacket pkt(TOSERVER_INTERACT, 1 + 2 + 0);
		pkt << (u8) INTERACT_PLACE;
		pkt << (u16) 0 /* wield index: main[0] */;

		std::ostringstream pointed_os(std::ios::binary);
		pointed.serialize(pointed_os);
		pkt.putLongString(pointed_os.str());

		pkt.putRawString(movementBlob());
		send(TOSERVER_INTERACT, /*channel=*/0, /*reliable=*/true, pkt);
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
			if (p == m_expect_place_pos && m_chest_content != CONTENT_IGNORE &&
					node.getContent() == m_chest_content) {
				m_place_confirmed = true;
				m_place_node = node;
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
		case TOCLIENT_SHOW_FORMSPEC: {
			// Recorded for the later machine scenarios (1.1); the spike does
			// not open forms.
			m_formspec_count++;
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

	int runSpike()
	{
		const auto t_start = std::chrono::steady_clock::now();
		bootstrapEngine();

		if (!connectToServer())
			return fail("connect");

		// 1. INIT → HELLO (the server offers SRP because the harness seeded
		//    the auth entry; FIRST_SRP would mean the seed is missing).
		sendInit();
		{
			NetworkPacket pkt;
			const bool got = waitForPacket(pkt, 10000, "TOCLIENT_HELLO");
			if (!got || !m_got_hello)
				return fail("waiting for TOCLIENT_HELLO" +
						(m_access_denied ? ": " + m_denied_reason : ""));
		}
		if (!(m_auth_mechs & AUTH_MECHANISM_SRP)) {
			if (m_auth_mechs & AUTH_MECHANISM_FIRST_SRP)
				return fail("server offered FIRST_SRP only — the auth "
						"seed did not take effect");
			return fail("server offered no SRP auth mechanism (mechs=" +
					std::to_string(m_auth_mechs) + ")");
		}

		// 2. SRP login with the seeded password.
		m_srp_user = srp_user_new(SRP_SHA256, SRP_NG_2048,
				m_opts.name.c_str(), lowercase(m_opts.name).c_str(),
				(const unsigned char *) m_opts.password.c_str(),
				m_opts.password.length(), NULL, NULL);
		if (!m_srp_user)
			return fail("srp_user_new failed");
		unsigned char *bytes_a = nullptr;
		size_t len_a = 0;
		const SRP_Result srp_res = srp_user_start_authentication(
				static_cast<SRPUser *>(m_srp_user), NULL, NULL, 0,
				(unsigned char **) &bytes_a, &len_a);
		if (srp_res != SRP_OK || !bytes_a)
			return fail("srp_user_start_authentication failed");
		sendSrpBytesA(std::string(reinterpret_cast<const char *>(bytes_a),
				len_a));

		// The dispatch of SRP_BYTES_S_B answers with SRP_BYTES_M.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_SRP_BYTES_S_B") ||
					!m_got_srp_s_b)
				return fail("waiting for TOCLIENT_SRP_BYTES_S_B");
		}

		// 3. AUTH_ACCEPT → INIT2 → definitions.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_AUTH_ACCEPT") ||
					!m_got_auth_accept)
				return fail("waiting for TOCLIENT_AUTH_ACCEPT" +
						(m_access_denied ? ": " + m_denied_reason : ""));
		}
		{
			// Wait for the definition burst: nodedef (the chest content id),
			// the media announcement, movement and CSM flags.
			const bool defs_ok = waitFor([this] {
					return m_got_nodedef && m_got_media_announce &&
							m_got_movement && m_got_csm;
				}, 15000, "definitions");
			if (!defs_ok)
				return fail("definitions not complete (nodedef=" +
						std::to_string(m_got_nodedef) + " media=" +
						std::to_string(m_got_media_announce) +
						" movement=" + std::to_string(m_got_movement) +
						" csm=" + std::to_string(m_got_csm) + ")");
		}
		if (m_chest_content == CONTENT_IGNORE)
			return fail("factuanti:chest missing from the server nodedef");

		// 4. CLIENT_READY → join burst.
		sendClientReady();
		{
			const bool joined = waitFor([this] {
					return m_got_move_player && m_got_privileges &&
							m_got_inventory;
				}, 15000, "join");
			if (!joined)
				return fail("join burst incomplete (move_player=" +
						std::to_string(m_got_move_player) +
						" privileges=" + std::to_string(m_got_privileges) +
						" inventory=" + std::to_string(m_got_inventory) + ")");
		}
		if (!m_privileges.count("interact") || !m_privileges.count("privs"))
			return fail("player privileges incomplete (interact/privs "
					"missing — the auth seed is wrong)");

		// 5. Announce our position so the server starts sending blocks; wait
		//    for at least one block (the placement confirmation needs the
		//    block marked as sent).
		sendPlayerPos();
		if (!waitFor([this] { return m_got_blockdata; }, 10000, "blockdata"))
			log("warning: no BLOCKDATA received before placement");
		sendGotBlocks();

		// 6. /giveme the chest item. NOTE: the engine's BUILTIN mod (loaded
		//    by the engine, not a game mod) registers its own /giveme chat
		//    command (builtin/game/chat.lua) gated on the 'give' privilege —
		//    it shadows the server's native /giveme handler, so the seed
		//    grants 'give'. Success replies "<item> [n] added to inventory".
		sendChat("/giveme factuanti:chest 5");
		const bool gave = waitFor([this] {
				return m_got_gave_chat && mainListCount() == 5;
			}, 10000, "giveme");
		if (!gave)
			return fail("/giveme did not land (chat=" +
					std::to_string(m_got_gave_chat) + " main[0]=" +
					std::to_string(mainListCount()) + ")");
		m_chest_count_before = mainListCount();

		// 7. Select main[0] and place: aim at the node the player stands in
		//    (the spawn scan guarantees it and the node above are air, so the
		//    placement target is deterministic: the feet node).
		sendPlayerItem(0);
		const v3s16 feet = floatToInt(m_spawn_pos, BS);
		m_expect_place_pos = feet;
		const PointedThing pointed(feet, feet + v3s16(0, 1, 0), feet,
				v3f(0, 0, 0), v3f(0, 1, 0), /*box_id=*/0, /*distSq=*/0.0f,
				PointabilityType::POINTABLE_NOT);
		log("INTERACT_PLACE: aim under=(" + std::to_string(feet.X) + "," +
				std::to_string(feet.Y) + "," + std::to_string(feet.Z) +
				") above=(" + std::to_string(feet.X) + "," +
				std::to_string(feet.Y + 1) + "," + std::to_string(feet.Z) +
				")");
		sendInteractPlace(pointed);

		// 8. The authoritative confirmation: TOCLIENT_ADDNODE at the placement
		//    position carrying the chest content id (fired by the MEET_ADDNODE
		//    map-edit event the native placement raised), plus the inventory
		//    consumption (5 → 4).
		const bool confirmed = waitFor([this] { return m_place_confirmed; },
				15000, "placement confirmation");
		if (!confirmed)
			return fail("no TOCLIENT_ADDNODE confirmation for the placed "
					"chest (addnode packets=" +
					std::to_string(m_addnode_count) + ")");
		const bool consumed = waitFor([this] {
				return m_inventory_update_count > 1 && mainListCount() == 4;
			}, 10000, "inventory consumption");
		if (!consumed)
			log("warning: inventory did not resync to 4 chests (main[0]=" +
					std::to_string(mainListCount()) + ")");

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
		const InventoryList *main = m_inventory.getList("main");
		if (!main || main->getSize() == 0)
			return 0;
		return main->getItem(0).count;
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

	void record(bool pass, u64 duration_ms)
	{
		std::ostringstream line;
		line << "=== " << utcNow() << " tier2 " << kSpikeScenario << " ==="
			 << "\n";
		line << "result=" << (pass ? "PASS" : "FAIL") << " name="
			 << m_opts.name << " scenario=" << m_opts.scenario << "\n";
		line << "duration_ms=" << duration_ms
			 << " packets=" << m_packets_received;
		if (!m_failure.empty())
			line << " failure=\"" << m_failure << "\"";
		line << "\n";
		line << "chest_content=" << m_chest_content
			 << " place_pos=(" << m_expect_place_pos.X << ","
			 << m_expect_place_pos.Y << "," << m_expect_place_pos.Z << ")"
			 << " confirmed=" << (m_place_confirmed ? 1 : 0)
			 << " inv_before=" << m_chest_count_before << "\n";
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

	// observation counters
	u64 m_packets_received = 0;
	std::map<u16, u64> m_command_counts;
	u32 m_addnode_count = 0;
	u32 m_removenode_count = 0;
	u32 m_formspec_count = 0;
	bool m_got_blockdata = false;
	std::vector<v3s16> m_blocks_received;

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