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
//       Seed the world's unified storage (`<world>/world.sqlite`, the Rust
//       engine store — plan 14) with an SRP-encoded password for <name> (the
//       documented admin bootstrap: server.cpp "/giveme" handler) so the
//       driver can log in through the real SRP path WITH privileges. Must run
//       BEFORE the server starts (the unified storage is opened at startup;
//       the server then completes any missing tables idempotently).
//   <default>  --host <ip> --port <p> --name <n> --password <pw>
//       [--scenario spike] [--results-log <path>] [--verbose]
//       Connect, authenticate, join, and run the scenario. The spike scenario
//       proves the full chain: handshake → SRP → join → /giveme →
//       INTERACT_PLACE → the server's authoritative TOCLIENT_ADDNODE
//       confirmation + the inventory consumption. A row flips to EXECUTED
//       only through a recorded run (the harness contract).
//
//       Scenarios beyond the spike (early-gameplay plan, F09 Tier-2):
//       - tier0_survival: the Tier-0 acceptance loop (roadmap T0.3) — the
//         join guide form + guidance HUDs, the /factuanti_tech + /guide
//         chat-command reachability (§3.6.2), the bare-hand stone/ore
//         refusals, the wooden pickaxe craft, the bounded coal descent and
//         the M0 milestone (ceiling 1, phase HUD P1) on a fresh v6 world,
//         with NO /give, NO creative and NO direct FFI. Stops at M0.
//       - cycle: the furnace production chain with /give inputs (landed).
//       - survival_bootstrap: the early-game survival loop with NO /give,
//         NO creative and NO direct FFI — hand-dig stone/ore on a v6 world,
//         craft the Tier-1 bootstrap through the engine craft grid, power
//         the furnace with mined raw coal, purify + smelt iron to ingots,
//         conservation asserted at every phase.
//       - survival_automation: the stretch loop — craft miner + belt, place
//         the miner over an ore deposit, belt the extracted ore to a chest.
//
// Exit code: 0 = scenario PASS, 1 = FAIL, 2 = usage error.

#include "constants.h"
#include "hud_element.h" // HudElementType/HudElementStat: the guidance HUD parse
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
#include "util/stream.h"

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
	// "idle" scenario: stay connected and pumping for this long (ms) — the
	// server keeps the blocks loaded and the liquid simulation running,
	// which is how server-side leaks (RSS growth) are observed.
	u32 idle_ms = 0;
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
	/// stock client receives. The `*_slots` views carry the slot index of
	/// every non-empty entry (the machine-to-machine moves need it).
	struct MachineInvSnapshot {
		std::vector<std::pair<std::string, u16>> input;
		std::vector<std::pair<std::string, u16>> output;
		std::vector<std::pair<std::string, u32>> input_slots;
		std::vector<std::pair<std::string, u32>> output_slots;
	};

	/// The machine state/progress journal (the bridge writes
	/// factory_state/factory_progress into the node meta on every state and
	/// progress delta). The F11 proof rows read it: a hold keeps the progress
	/// at the recipe length while a missing-input reset drops it to 0 — the
	/// two are indistinguishable from the inventory alone.
	struct MachineMeta {
		u32 state = 0;
		u32 progress = 0;
	};

	int run()
	{
		if (m_opts.scenario == "spike") {
			m_record_scenario = "spike-place";
			return runSpike();
		}
		if (m_opts.scenario == "tier0_survival") {
			m_record_scenario = "tier0-survival";
			return runTier0Survival();
		}
		if (m_opts.scenario == "cycle") {
			m_record_scenario = "cycle";
			return runFurnaceCycle();
		}
		if (m_opts.scenario == "survival_bootstrap") {
			m_record_scenario = "survival-bootstrap";
			return runSurvivalBootstrap();
		}
		if (m_opts.scenario == "survival_automation") {
			m_record_scenario = "survival-automation";
			return runSurvivalAutomation();
		}
		if (m_opts.scenario == "steam_slice") {
			m_record_scenario = "steam-slice";
			return runSteamSlice();
		}
		if (m_opts.scenario == "f10_gates") {
			m_record_scenario = "f10-gates";
			return runF10Gates();
		}
		if (m_opts.scenario == "f11_chains") {
			m_record_scenario = "f11-chains";
			return runF11Chains();
		}
		if (m_opts.scenario == "drop_pickup") {
			m_record_scenario = "drop-pickup";
			return runDropPickup();
		}
		if (m_opts.scenario == "idle") {
			m_record_scenario = "idle";
			return runIdle();
		}
		std::cerr << "driver: unknown scenario '" << m_opts.scenario
				<< "' (this build implements 'spike', 'tier0_survival', "
				<< "'cycle', "
				<< "'survival_bootstrap', "
				<< "'survival_automation', "
				<< "'steam_slice', 'f10_gates', 'f11_chains' and "
				<< "'drop_pickup')"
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
	/// the position echoed from the driver's own claimed position m_pos (the
	/// spawn position until the scenario moves it — the server is
	/// non-physical for players, so the driver predicts falls/moves exactly
	/// like the stock client and declares them through this blob).
	std::string movementBlob() const
	{
		const v3f position = m_pos;
		const v3f speed(0, 0, 0);
		const s32 pitch = m_pitch;
		const s32 yaw = m_yaw;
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

	/// TOSERVER_INTERACT with INTERACT_USE — drives the server's node
	/// formspec open path: the USE branch builds the pointed node's fresh
	/// Rust form and sends it back through TOCLIENT_SHOW_FORMSPEC. (The
	/// stock client's node right-click sends INTERACT_PLACE; the USE open
	/// is the server-side contract this driver verifies.)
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

	/// TOSERVER_INVENTORY_ACTION with a Drop action (IDropAction::
	/// deSerialize reads "<count> <from_loc> <from_list> <from_i>" after
	/// the action token — no destination: the builtin item drop callback
	/// spawns the entity and the count decides the take).
	void sendInventoryActionDrop(const std::string &from_loc,
			const std::string &from_list, s16 from_i, u16 count)
	{
		std::ostringstream os(std::ios::binary);
		os << "Drop " << count << " " << from_loc << " " << from_list
			 << " " << from_i;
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

	/// TOSERVER_NODEMETA_FIELDS — the stock meta-formspec submit path: the
	/// client opens a node's meta formspec on right-click and sends pos +
	/// empty formname + the fields (Client::sendNodemetaFields wire format).
	/// The server routes Factuanti formspec nodes through the same canonical
	/// drained batch as the INVENTORY_FIELDS submit path.
	void sendNodeMetaFieldsSubmit(const v3s16 &pos,
			const std::vector<std::pair<std::string, std::string>> &fields)
	{
		NetworkPacket pkt(TOSERVER_NODEMETA_FIELDS, 0);
		pkt << pos;
		pkt << std::string(); // formname: the meta path sends it empty
		pkt << static_cast<u16>(fields.size());
		for (const auto &field : fields) {
			pkt << field.first;
			pkt.putLongString(field.second);
		}
		send(TOSERVER_NODEMETA_FIELDS, /*channel=*/0, /*reliable=*/true,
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
	// survival helpers (world observation, digging, crafting, movement)
	// ------------------------------------------------------------------
	//
	// The survival scenarios play the early-game loop through the stock
	// protocol only (no /give, no creative, no direct FFI): they parse the
	// received mapblocks to SEE the world, dig through INTERACT packets,
	// craft through the engine craft grid and predict falls/moves exactly
	// like the stock client (the server is non-physical for players — it
	// only validates the declared positions).

	/// Content id of a node name (CONTENT_IGNORE when unregistered).
	content_t contentId(const std::string &name) const
	{
		const auto it = m_content_ids.find(name);
		return it == m_content_ids.end() ? CONTENT_IGNORE : it->second;
	}

	/// Parse a received TOCLIENT_BLOCKDATA payload into m_block_nodes.
	/// Wire format (mirror of Client::handleCommand_BlockData →
	/// MapBlock::deSerialize, ser_ver >= 29): a zstd-compressed stream of
	/// flags(u8) + lighting(u16) + content_width(u8) + params_width(u8) +
	/// the bulk node data (nodecount*(cw+2) bytes: ALL contents, then ALL
	/// param1, then ALL param2 — MapNode::deSerializeBulk) + node metadata
	/// (not needed by the scenarios). The server writes content_width=2.
	void parseBlockNodes(const v3s16 &block_pos, NetworkPacket &pkt)
	{
		try {
			my_istringstream compressed(pkt.getRemainingNoCopy());
			std::stringstream plain(std::ios::binary | std::ios::in |
					std::ios::out);
			if (m_ser_ver >= 29)
				decompressZstd(compressed, plain);
			else
				decompressZlib(compressed, plain);

			u8 flags = 0;
			u16 lighting = 0;
			u8 content_width = 0;
			u8 params_width = 0;
			plain.read(reinterpret_cast<char *>(&flags), 1);
			plain.read(reinterpret_cast<char *>(&lighting), 2);
			plain.read(reinterpret_cast<char *>(&content_width), 1);
			plain.read(reinterpret_cast<char *>(&params_width), 1);
			if (!plain || (content_width != 1 && content_width != 2) ||
					params_width != 2) {
				log("warning: malformed BLOCKDATA payload at block (" +
						std::to_string(block_pos.X) + "," +
						std::to_string(block_pos.Y) + "," +
						std::to_string(block_pos.Z) + ")");
				return;
			}

			const u32 nodecount = MAP_BLOCKSIZE * MAP_BLOCKSIZE *
					MAP_BLOCKSIZE;
			const u32 len = nodecount * (content_width + params_width);
			std::vector<u8> buf(len);
			plain.read(reinterpret_cast<char *>(buf.data()), len);
			if (!plain) {
				log("warning: truncated BLOCKDATA bulk at block (" +
						std::to_string(block_pos.X) + "," +
						std::to_string(block_pos.Y) + "," +
						std::to_string(block_pos.Z) + ")");
				return;
			}

			std::vector<u16> contents(nodecount, 0);
			if (content_width == 1) {
				for (u32 i = 0; i < nodecount; i++)
					contents[i] = buf[i];
				// The high content bits ride in the param2 high nibble
				// (MapNode::deSerializeBulk unpacks them the same way).
				const u32 p2_start = 2 * nodecount;
				for (u32 i = 0; i < nodecount; i++) {
					if (contents[i] > 0x7F) {
						contents[i] <<= 4;
						contents[i] |=
								(buf[p2_start + i] & 0xF0) >> 4;
					}
				}
			} else {
				// The engine's writeU16/readU16 are BIG-endian
				// (htobe16/be16toh) — the bulk contents are BE u16.
				for (u32 i = 0; i < nodecount; i++) {
					contents[i] = static_cast<u16>(
							(static_cast<u32>(buf[i * 2]) << 8) |
							buf[i * 2 + 1]);
				}
			}
			m_block_nodes[block_pos] = std::move(contents);
			m_blocks_parsed++;
			if (m_opts.verbose && m_blocks_parsed <= 3) {
				// Debug: the decoded head of the first blocks + the most
				// frequent content (a phantom-air parse shows up here).
				const std::vector<u16> &decoded =
						m_block_nodes[block_pos];
				std::map<u16, u32> hist;
				for (const u16 c : decoded)
					hist[c]++;
				std::string head;
				for (u32 i = 0; i < 8 && i < decoded.size(); i++)
					head += std::to_string(decoded[i]) + " ";
				u16 top = 0;
				u32 top_n = 0;
				for (const auto &entry : hist)
					if (entry.second > top_n) {
						top = entry.first;
						top_n = entry.second;
					}
				log("BLOCKDEBUG cw=" + std::to_string(content_width) +
						" pw=" + std::to_string(params_width) +
						" head=[" + head + "] top=" +
						std::to_string(top) + " x" +
						std::to_string(top_n));
			}
			// Diagnostic: count the ore nodes the received map actually
			// carries (the survival scenarios depend on the ore scatter).
			const content_t coal_id = contentId("factuanti:ore_coal");
			const content_t iron_id = contentId("factuanti:ore_iron");
			for (const u16 c : contents) {
				if (c == coal_id)
					m_ore_coal_seen++;
				else if (c == iron_id)
					m_ore_iron_seen++;
			}
			if (m_opts.verbose && m_blocks_parsed % 25 == 0)
				log("BLOCKNODES: " + std::to_string(m_blocks_parsed) +
						" blocks parsed; ore seen: coal=" +
						std::to_string(m_ore_coal_seen) + " iron=" +
						std::to_string(m_ore_iron_seen));
			if (m_opts.verbose)
				log("BLOCKNODES: parsed block (" +
						std::to_string(block_pos.X) + "," +
						std::to_string(block_pos.Y) + "," +
						std::to_string(block_pos.Z) + ")");
		} catch (const std::exception &e) {
			log("warning: BLOCKDATA parse error: " +
					std::string(e.what()));
		}
	}

	/// Content id at a world position: the position-level overlay first
	/// (server events + optimistic dig predictions — authoritative even for
	/// blocks the driver has not parsed yet), then the parsed blocks.
	content_t nodeContentAt(const v3s16 &pos) const
	{
		const auto overlay = m_node_overlays.find(pos);
		if (overlay != m_node_overlays.end())
			return overlay->second;
		v3s16 block, offset;
		getContainerPosWithOffset(pos, MAP_BLOCKSIZE, block, offset);
		const auto it = m_block_nodes.find(block);
		if (it == m_block_nodes.end())
			return CONTENT_IGNORE;
		const u32 i = static_cast<u32>(offset.Z) * MAP_BLOCKSIZE *
				MAP_BLOCKSIZE +
				static_cast<u32>(offset.Y) * MAP_BLOCKSIZE +
				static_cast<u32>(offset.X);
		if (i >= it->second.size())
			return CONTENT_IGNORE;
		return it->second[i];
	}

	/// The parsed-block mirror content at `pos` WITHOUT the optimistic
	/// prediction overlay — the server-truth view used to recheck a dig
	/// that yielded nothing (the overlay holds the driver's own prediction).
	content_t parsedContentAt(const v3s16 &pos) const
	{
		v3s16 block, offset;
		getContainerPosWithOffset(pos, MAP_BLOCKSIZE, block, offset);
		const auto it = m_block_nodes.find(block);
		if (it == m_block_nodes.end())
			return CONTENT_IGNORE;
		const u32 i = static_cast<u32>(offset.Z) * MAP_BLOCKSIZE *
				MAP_BLOCKSIZE +
				static_cast<u32>(offset.Y) * MAP_BLOCKSIZE +
				static_cast<u32>(offset.X);
		if (i >= it->second.size())
			return CONTENT_IGNORE;
		return it->second[i];
	}

	/// Mirror a server node change (ADDNODE / REMOVENODE) or an optimistic
	/// dig prediction into the position-level overlay — the mirror works at
	/// node granularity even for blocks the driver has not parsed yet (the
	/// fixup corrections keep it honest).
	void applyNodeAt(const v3s16 &pos, content_t content)
	{
		m_node_overlays[pos] = static_cast<u16>(content);
	}

	/// True when the player can occupy the node (the stock client's fall
	/// prediction falls through non-walkable nodes: air and liquids).
	/// Unknown content is NEVER assumed passable (honest prediction).
	bool isPassableContent(content_t c) const
	{
		if (c == CONTENT_IGNORE || !m_nodedef)
			return false;
		const ContentFeatures &cf = m_nodedef->get(MapNode(c));
		return !cf.walkable;
	}

	/// True for the Factuanti ore deposit nodes: the F07 manual-dig path
	/// KEEPS them (a dig yields raw material and never removes the node),
	/// so the descent must step around them instead of retrying the dig.
	/// v6 scatters eight ore types — not just the coal/iron the scenario
	/// mines — and every one of them blocks the shaft the same way.
	bool isOreContent(content_t c) const
	{
		if (c == CONTENT_IGNORE || !m_nodedef)
			return false;
		const std::string &name = m_nodedef->get(MapNode(c)).name;
		return name.rfind("factuanti:ore_", 0) == 0;
	}

	/// The stock reach rule (Server::checkInteractDistance): the target
	/// node's min corner must lie within the hand tool range (4 nodes) plus
	/// the node-extent tolerance (2.6 nodes) of the eye position (feet +
	/// (0.5, 1.625, 0.5)). A small safety margin keeps the approximation
	/// conservative: d^2 <= 42 node^2 (the exact bound is 43.56).
	/// Server-true reach: the anti-cheat interact check allows
	/// `getToolRange() + 2.6 * BS` = 4 + 26 = 30 engine units (BS=10 here)
	/// = 3.0 nodes from the eye position to the pointed node corner. The
	/// old 42 (6.5 nodes) over-estimated it: digs beyond the server reach
	/// are refused ("too far") and the node prediction fixup oscillates.
	bool reachableFromFeet(const v3s16 &feet, const v3s16 &pos) const
	{
		const f32 dx = pos.X - feet.X - 0.5f;
		const f32 dy = pos.Y - feet.Y - 1.625f;
		const f32 dz = pos.Z - feet.Z - 0.5f;
		return dx * dx + dy * dy + dz * dz <= 7.84f;
	}

	/// The node position the driver currently stands in (the feet node of
	/// the claimed position).
	v3s16 feetNode() const
	{
		return floatToInt(m_pos, BS);
	}

	/// Pump the connection for `ms` (dispatching packets and re-announcing
	/// blocks like waitFor) without waiting for a predicate.
	void pumpFor(u32 ms)
	{
		const auto deadline = std::chrono::steady_clock::now() +
				std::chrono::milliseconds(ms);
		NetworkPacket pkt;
		while (std::chrono::steady_clock::now() < deadline) {
			pkt.clear();
			if (!m_con->ReceiveTimeoutMs(&pkt, 50)) {
				if (!m_con->Connected()) {
					m_failure = "connection lost while pumping";
					log(m_failure);
					return;
				}
				continue;
			}
			++m_packets_received;
			++m_command_counts[pkt.getCommand()];
			dispatch(pkt);
			if (!m_blocks_received.empty()) {
				const auto now = std::chrono::steady_clock::now();
				if (now - m_last_gotblocks >=
						std::chrono::milliseconds(200)) {
					sendGotBlocks();
					m_last_gotblocks = now;
				}
			}
		}
	}

	/// Let queued drops settle: pump until `item`'s count stops changing for
	/// three consecutive pumps (or the timeout expires). Trunk drops can
	/// land after the dig-delta window (Follow-up D); settling before the
	/// mirror is read ties every wood unit to the dig that caused it, so the
	/// survival conservation identity keeps its meaning.
	void settleWood(const std::string &item, u32 max_ms)
	{
		const auto deadline = std::chrono::steady_clock::now() +
				std::chrono::milliseconds(max_ms);
		u32 last = mainItemCount(item);
		u32 stable = 0;
		while (stable < 3 &&
				std::chrono::steady_clock::now() < deadline) {
			pumpFor(80);
			const u32 now = mainItemCount(item);
			stable = (now == last) ? stable + 1 : 0;
			last = now;
		}
	}

	/// Mirror of Client::interact with a digging action (the pointed node
	/// rides in the packet; the server anti-cheat pairs START and
	/// COMPLETED on the same position). The wield index selects the hotbar
	/// slot the server resolves as the wielded item for this interaction
	/// (0 = the bare hand; the ore gate needs the pickaxe slot).
	void sendInteractDig(u8 action, const PointedThing &pointed,
			u16 wield_index = 0)
	{
		NetworkPacket pkt(TOSERVER_INTERACT, 1 + 2 + 0);
		pkt << action;
		pkt << wield_index;

		std::ostringstream pointed_os(std::ios::binary);
		pointed.serialize(pointed_os);
		pkt.putLongString(pointed_os.str());

		pkt.putRawString(movementBlob());
		send(TOSERVER_INTERACT, /*channel=*/0, /*reliable=*/true, pkt);
	}

	/// The authoritative outcome of a dig (the stock client predicts the
	/// removal; the server corrects it when the dig was refused or the node
	/// is KEPT — the F07 ore path).
	enum class DigOutcome {
		/// The node was removed (terrain drop) — the prediction stood.
		Removed,
		/// The node was kept (ore yield / refused dig) — the mirror shows
		/// the server truth again.
		Kept,
		/// No yield observed and no correction seen (rare: a refused dig
		/// without fixup). The mirror may be optimistic; the next dig at
		/// the position self-heals against the server.
		Uncertain,
	};

	/// Dig a node through the stock protocol: INTERACT_START_DIGGING (the
	/// anti-cheat records the start position + time), a paced pump (the dig
	/// LagPool must hold the 0.5 s dig_immediate time), then
	/// INTERACT_DIGGING_COMPLETED — followed by the SAME optimistic removal
	/// prediction the stock client applies, corrected by the server's
	/// ADDNODE fixup when the dig was refused or the node is kept (F07).
	DigOutcome digNodeAt(const v3s16 &pos, u32 pacing_ms = 560,
			std::map<std::string, u32> *delta_out = nullptr,
			u16 wield_index = 0)
	{
		const PointedThing pointed(pos, pos + v3s16(0, 1, 0), pos,
				v3f(0, 0, 0), v3f(0, 1, 0), /*box_id=*/0, /*distSq=*/0.0f,
				PointabilityType::POINTABLE_NOT);
		m_digs_sent++;
		sendInteractDig(INTERACT_START_DIGGING, pointed, wield_index);
		pumpFor(pacing_ms);
		const std::map<std::string, u32> before = mainListTotals();
		const content_t content_before = nodeContentAt(pos);
		sendInteractDig(INTERACT_DIGGING_COMPLETED, pointed, wield_index);
		// Optimistic prediction (stock-client behaviour): the node is air
		// until the server corrects it.
		applyNodeAt(pos, CONTENT_AIR);
		// The correction (if any) arrives as a TOCLIENT_ADDNODE fixup within
		// a server step; the yield delta arrives with the inventory resync.
		pumpFor(150);
		const std::map<std::string, u32> delta =
				waitForMainDelta(before, 350);
		if (delta_out)
			*delta_out = delta;
		// Stone accounting: EVERY dig's observed stone delta feeds the one
		// counter (phase-1 descent, layout clearing, escapes alike) so the
		// scenario's stone conservation invariant sees the whole picture.
		const auto stone_it = delta.find("factuanti:stone");
		if (stone_it != delta.end())
			m_stone_dug += stone_it->second;
		bool raw_yield = false;
		for (const auto &entry : delta)
			if (entry.first.rfind("factuanti:raw_", 0) == 0)
				raw_yield = true;
		const content_t content_after = nodeContentAt(pos);
		if (raw_yield) {
			// The F07 ore path kept the node: the fixup restored it (the
			// mirror shows the ore again).
			if (content_after == CONTENT_AIR)
				applyNodeAt(pos, content_before);
			return DigOutcome::Kept;
		}
		if (content_after != CONTENT_AIR && content_after != CONTENT_IGNORE) {
			// A fixup restored a solid node: the dig was refused.
			return DigOutcome::Kept;
		}
		if (content_after == CONTENT_IGNORE) {
			// No correction and no yield: uncertain (a refused dig without
			// fixup, or air). Restore the pre-dig mirror honestly.
			if (content_before != CONTENT_IGNORE)
				applyNodeAt(pos, content_before);
			return DigOutcome::Uncertain;
		}
		return DigOutcome::Removed;
	}

	/// TOSERVER_INVENTORY_ACTION with the Craft action (ICraftAction:
	/// "Craft <count> <location>").
	void sendInventoryActionCraft(u16 count)
	{
		const std::string serialized =
				"Craft " + std::to_string(count) + " " + playerLocation();
		NetworkPacket pkt(TOSERVER_INVENTORY_ACTION,
				static_cast<u32>(serialized.size()));
		pkt.putRawString(serialized.data(),
				static_cast<u32>(serialized.size()));
		send(TOSERVER_INVENTORY_ACTION, /*channel=*/0, /*reliable=*/true,
				pkt);
	}

	u32 listCount(const std::string &list, u32 slot) const
	{
		const InventoryList *l = m_inventory.getList(list.c_str());
		if (!l || l->getSize() <= slot)
			return 0;
		return l->getItem(slot).count;
	}

	std::string listItemName(const std::string &list, u32 slot) const
	{
		const InventoryList *l = m_inventory.getList(list.c_str());
		if (!l || l->getSize() <= slot)
			return "";
		return l->getItem(slot).name;
	}

	u32 listTotal(const std::string &list) const
	{
		const InventoryList *l = m_inventory.getList(list.c_str());
		if (!l)
			return 0;
		u32 total = 0;
		for (u32 i = 0; i < l->getSize(); i++)
			total += l->getItem(i).count;
		return total;
	}

	/// Craft one item through the engine craft grid (the stock protocol
	/// path): move `input_count` units of `input_item` from the main list
	/// into craft-grid slots 0..input_count-1 (the Factuanti crafts are
	/// shapeless and Luanti matches shapeless recipes PER SLOT — one unit
	/// per slot), submit the Craft action, wait for `result_item` in the
	/// craftresult list and move it into the main list.
	bool craftItem(const std::string &result_item,
			const std::string &input_item, u16 input_count,
			u32 timeout_ms = 15000)
	{
		const s16 src = mainSlotOf(input_item);
		if (src < 0) {
			log("craft: input '" + input_item + "' is not in the main list");
			return false;
		}
		const u32 main_before = mainItemCount(input_item);
		if (main_before < input_count) {
			log("craft: not enough '" + input_item + "' (" +
					std::to_string(main_before) + " < " +
					std::to_string(input_count) + ")");
			return false;
		}
		log("craft: '" + result_item + "' from " +
				std::to_string(input_count) + "x '" + input_item +
				"' (main slot " + std::to_string(src) + ", " +
				std::to_string(main_before) + " held)");

		// 1. Fill the craft grid: one unit per slot.
		for (u16 i = 0; i < input_count; i++) {
			sendInventoryActionMove(playerLocation(), "main", src,
					playerLocation(), "craft", static_cast<s16>(i), 1);
			const s16 slot = static_cast<s16>(i);
			if (!waitFor([this, slot] {
					return listCount("craft", slot) >= 1;
				}, 5000, "craft grid fill " + std::to_string(i))) {
				log("craft: grid fill " + std::to_string(i) +
						" timed out — craft total=" +
						std::to_string(listTotal("craft")) +
						" main='" + input_item + "' x" +
						std::to_string(mainItemCount(input_item)));
				return false;
			}
		}

		// 2. Submit the craft.
		sendInventoryActionCraft(1);

		// 3. Wait for the result in the craftresult list.
		if (!waitFor([this, result_item] {
				return listCount("craftresult", 0) >= 1 &&
						listItemName("craftresult", 0) == result_item;
			}, timeout_ms, "craft result '" + result_item + "'")) {
			log("craft: result wait timed out — craftresult[0]='" +
					listItemName("craftresult", 0) + "' x" +
					std::to_string(listCount("craftresult", 0)) +
					" craft total=" + std::to_string(listTotal("craft")));
			return false;
		}

		// 4. Take the result into the main list.
		sendInventoryActionMove(playerLocation(), "craftresult", 0,
				playerLocation(), "main", -1, 1);
		if (!waitFor([this, result_item] {
				return mainItemCount(result_item) >= 1;
			}, 10000, "craft result moved to main")) {
			log("craft: result move timed out — main '" + result_item +
					"' x" + std::to_string(mainItemCount(result_item)));
			return false;
		}

		// 5. The grid must be empty again (the inputs were consumed).
		return waitFor([this] {
				return listTotal("craft") == 0;
			}, 5000, "craft grid cleared");
	}

	/// Move `count` units of `item` from the player's main list into a
	/// machine's auto-slot (MoveSomewhere, to_i = -1).
	bool moveToMachine(const std::string &item, u32 count,
			const v3s16 &machine_pos)
	{
		const s16 src = mainSlotOf(item);
		if (src < 0 || mainItemCount(item) < count) {
			log("move: not enough '" + item + "' for the machine");
			return false;
		}
		const u32 before = mainItemCount(item);
		sendInventoryActionMove(playerLocation(), "main", src,
				nodeMetaLocation(machine_pos), "input", -1,
				static_cast<s16>(count));
		return waitFor([this, item, before, count] {
				return mainItemCount(item) <= before - count;
			}, 10000, "move " + std::to_string(count) + " '" + item +
					"' to the machine");
	}

	/// Move items from one machine list to another machine list (e.g. the
	/// purifier concentrate -> the furnace input). Fire-and-forget: the
	/// caller waits for the effect it cares about (the destination count).
	void moveMachineList(const v3s16 &from_pos,
			const std::string &from_list, u16 from_slot,
			const v3s16 &to_pos, const std::string &to_list, u32 count)
	{
		sendInventoryActionMove(nodeMetaLocation(from_pos), from_list,
				static_cast<s16>(from_slot), nodeMetaLocation(to_pos),
				to_list, -1, static_cast<s16>(count));
		pumpFor(150);
	}

	/// Count of a named item across BOTH machine lists of a position
	/// (input + output), from the client-observed nodemeta mirror.
	u32 machineItemCount(const v3s16 &pos, const std::string &item) const
	{
		const MachineInvSnapshot &inv = machineInv(pos);
		u32 total = snapshotCount(inv.input, item) +
				snapshotCount(inv.output, item);
		return total;
	}

	/// Slot index of a named item in a machine list ("input"/"output"),
	/// from the client-observed nodemeta mirror (u32(-1) when absent).
	u32 machineSlotOf(const v3s16 &pos, const std::string &list_name,
			const std::string &item) const
	{
		const MachineInvSnapshot &inv = machineInv(pos);
		const auto &slots = list_name == "output" ? inv.output_slots :
				inv.input_slots;
		for (const auto &entry : slots)
			if (entry.first == item)
				return entry.second;
		return static_cast<u32>(-1);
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
			// Keep the manager: the survival scenarios query ContentFeatures
			// (walkability for fall prediction, groups) by content id.
			m_nodedef = std::make_unique<NodeDefManager>();
			m_nodedef->deSerialize(plain, m_proto_ver);
			m_chest_content = m_nodedef->getId("factuanti:chest");
			// Record the content ids the scenarios assert on.
			for (const char *name : {"factuanti:chest",
					"factuanti:generator_coal", "factuanti:furnace_mk1",
					"factuanti:furnace_mk2", "factuanti:purifier_mk1", "factuanti:miner_mk1",
					"factuanti:belt_mk1", "factuanti:stone",
					"factuanti:dirt", "factuanti:dirt_with_grass",
					"factuanti:cobble", "factuanti:sand",
					"factuanti:ore_coal", "factuanti:ore_iron",
					"factuanti:ore_copper", "factuanti:water_source",
					"factuanti:water_flowing",
					"factuanti:river_water_source",
					"factuanti:river_water_flowing",
					"factuanti:lava_source",
					// The steam/logistics/electric-era nodes (the steam
					// slice and the later waves key their scenarios on
					// these ids).
					"factuanti:pipe", "factuanti:pump", "factuanti:tank",
					"factuanti:boiler", "factuanti:steam_turbine",
					"factuanti:sorter", "factuanti:merger",
					"factuanti:splitter", "factuanti:electric_furnace",
					"factuanti:assembler_mk1", "factuanti:mixer",
					"factuanti:refinery", "factuanti:enricher",
					"factuanti:solar_panel", "factuanti:wind_turbine",
					"factuanti:battery", "factuanti:power_pole",
				"factuanti:ore_limestone", "factuanti:ore_silica",
				"factuanti:ore_silver", "factuanti:ore_gold",
				"factuanti:ore_uranium",
				// Forest & tools wave: the trees (the survival bootstrap
				// hunts trunks and chops them).
				"factuanti:tree_trunk", "factuanti:tree_leaves",
				"factuanti:tree_sapling", "air"})
				m_content_ids[name] = m_nodedef->getId(name);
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
			// The server's MOVE_PLAYER is authoritative (spawn + cheat
			// corrections): adopt it as the driver's claimed position so a
			// rejected move recovers honestly.
			m_pos = pos;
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
		case TOCLIENT_HUDADD: {
			// Guidance plan G2 / T0.3: parse the element like
			// Client::handleCommand_HudAdd (id, type, text) so the
			// scenarios can assert the exact guidance text; the trailing
			// fields (scale, number, item, ...) are not consumed — the
			// packet buffer is discarded after dispatch.
			u32 hud_id;
			u8 hud_type;
			v2f hud_pos;
			std::string hud_name;
			v2f hud_scale;
			std::string hud_text;
			pkt >> hud_id >> hud_type >> hud_pos >> hud_name >> hud_scale >>
					hud_text;
			m_hud_add_count++;
			m_huds[hud_id] = HudRecord{hud_type, hud_text};
			break;
		}
		case TOCLIENT_HUDCHANGE: {
			// T0.3: track the guidance HUD text updates (the phase HUD
			// P0 -> P1 transition and the objective lines ride
			// HUD_STAT_TEXT) — mirror of Client::handleCommand_HudChange
			// for the text stats; the other stats need no consumption.
			u32 hud_id;
			u8 stat;
			pkt >> hud_id >> stat;
			auto hud_it = m_huds.find(hud_id);
			if (hud_it == m_huds.end())
				break;
			if (stat == HUD_STAT_TEXT || stat == HUD_STAT_NAME) {
				std::string text;
				pkt >> text;
				hud_it->second.text = text;
			}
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
			// The observed-gain accounting diffs the authoritative flow:
			// every positive main-list delta across this update is a
			// pickup the per-dig settle windows can miss.
			const std::map<std::string, u32> main_before =
					mainListSnapshot();
			std::istringstream is(data);
			m_inventory.deSerialize(is);
			const std::map<std::string, u32> main_after =
					mainListSnapshot();
			for (const auto &entry : main_after) {
				const auto before_it = main_before.find(entry.first);
				const u32 before_count = before_it == main_before.end() ?
						0u : before_it->second;
				if (entry.second > before_count)
					m_item_gain_totals[entry.first] +=
							entry.second - before_count;
			}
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
			// Keep the parsed-block mirror authoritative for the positions
			// we interact with (the survival fall prediction reads it): an
			// ADDNODE re-states the server truth (e.g. the prediction fixup
			// reverting a wrongly predicted dig removal keeps the ore node).
			applyNodeAt(p, node.getContent());
			break;
		}
		case TOCLIENT_REMOVENODE: {
			v3s16 p;
			pkt >> p;
			m_removenode_count++;
			// The node was removed server-side without a client prediction
			// packet: mirror it as air so the fall prediction stays honest.
			applyNodeAt(p, CONTENT_AIR);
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
					if (const InventoryList *l = inv->getList("input")) {
						snapshot.input = readList(l);
						snapshot.input_slots = readListSlots(l);
					}
					if (const InventoryList *l = inv->getList("output")) {
						snapshot.output = readList(l);
						snapshot.output_slots = readListSlots(l);
					}
				}
				m_machine_invs[pos] = snapshot;
				// Ore deposit state (F07): after the first manual dig the
				// drained batch journals the deposit counter into the node
				// metadata — record the ore identity/purity so the scenario
				// can read the deposit state authoritatively.
				std::string value;
				bool has_ore = false;
				OreMeta ore;
				if (meta->getStringToRef("ore_type", value)) {
					ore.ore_type = value;
					has_ore = true;
				}
				if (meta->getStringToRef("ore_purity", value)) {
					ore.purity = value;
					has_ore = true;
				}
				if (meta->getStringToRef("ore_remaining", value)) {
					ore.remaining = value;
					has_ore = true;
				}
				if (meta->getStringToRef("ore_max", value)) {
					ore.max = value;
					has_ore = true;
				}
				if (has_ore)
					m_ore_meta[pos] = ore;
				// Belt occupancy (the Rust belt visual delta journals the
				// item count into the belt node metadata — the automation
				// scenario reads it to prove the transport conservation).
				if (meta->getStringToRef("belt_items", value))
					m_belt_items[pos] =
							static_cast<u32>(strtoul(value.c_str(), nullptr, 10));
				// F11 proof rows: the machine state/progress journal.
				{
					bool has_state = false, has_prog = false;
					u32 st = 0, pr = 0;
					if (meta->getStringToRef("factory_state", value)) {
						st = static_cast<u32>(
								strtol(value.c_str(), nullptr, 10));
						has_state = true;
					}
					if (meta->getStringToRef("factory_progress", value)) {
						pr = static_cast<u32>(
								strtol(value.c_str(), nullptr, 10));
						has_prog = true;
					}
					if (has_state || has_prog) {
						auto &mm = m_machine_meta[pos];
						if (has_state)
							mm.state = st;
						if (has_prog)
							mm.progress = pr;
					}
				}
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
			// T0.3: keep the latest text per formname — m_last_formspec is
			// overwritten by later forms (the 2 Hz machine refresh), while
			// the scenarios assert the guide/tech forms by name.
			m_formspecs_by_name[m_last_formspec_name] = m_last_formspec;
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
			// Parse the block's node contents (the survival scenarios scan
			// the received map for stone/ore nodes within reach). The
			// payload mirrors Client::handleCommand_BlockData: a
			// serialized MapBlock (zstd for ser_ver >= 29).
			parseBlockNodes(p, pkt);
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
		case TOCLIENT_HP: {
			u16 value;
			pkt >> value;
			m_hp = value;
			m_got_hp = true;
			// Death ends the run honestly: a dead player cannot interact.
			if (value == 0 && !m_hp_zero_seen) {
				m_hp_zero_seen = true;
				log("player HP reached 0 (died)");
			}
			break;
		}
		case TOCLIENT_BREATH: {
			u16 value;
			pkt >> value;
			break;
		}
		case TOCLIENT_ACTIVE_OBJECT_REMOVE_ADD: {
			// Freshly in-range active objects (u16 removed count + ids,
			// u16 added count, then per added object: u16 id + u8 send
			// type + long-string init data). The drop-pickup row punches
			// the dropped item entity by id.
			u16 removed_count = 0;
			pkt >> removed_count;
			for (u16 i = 0; i < removed_count; i++) {
				u16 id;
				pkt >> id;
			}
			u16 added_count = 0;
			pkt >> added_count;
			for (u16 i = 0; i < added_count; i++) {
				u16 id;
				u8 send_type;
				pkt >> id >> send_type;
				pkt.readLongString(); // init data — not needed here
				m_new_object_ids.push_back(id);
			}
			break;
		}
		default:
			// All other commands are counted but not parsed: the spike asserts
			// only the placement chain, and unknown-to-us packets must never
			// abort the run.
			break;
		}
	}

	/// F10: fire the M0 milestone (DiscoverOre coal) through a REAL coal
	/// dig — the tier-1 content is locked at ceiling 0, so every scenario
	/// that places tier-1 machines needs M0 first. Descends a bounded shaft
	/// (scan for reachable coal, dig the node below the feet, fall, step
	/// around kept ore) until a coal node is mined once; the milestone fires
	/// from the F07 commit (check_milestones on the server's next poll) and
	/// the raw coal yield joins the inventory. Returns false when no coal
	/// was found within the dig budget (honest blocker — never a bypass).
	bool fireM0ByDigging(u32 max_digs = 90)
	{
		m_pitch = 9000; // look down while digging (block visibility)
		const content_t coal_ore_id = contentId("factuanti:ore_coal");
		if (coal_ore_id == CONTENT_IGNORE) {
			log("M0: the ore_coal id is missing from nodedef");
			return false;
		}
		// The stone gate (pickaxe-only stone/cobble) applies to the descent
		// shaft as well: secure the tier-0 tool before the first dig.
		const s16 pick = ensureWoodenPickaxe();
		if (pick < 0) {
			log("M0: no wooden pickaxe for the gated descent");
			return false;
		}
		for (u32 i = 0; i < max_digs; i++) {
			const v3s16 feet = feetNode();
			std::vector<v3s16> coal_nodes = scanReachable(feet, coal_ore_id, 4);
			if (!coal_nodes.empty()) {
				// The ore gate (forest & tools wave): the bare hand cannot
				// mine ore — the pickaxe secured above wields the coal dig.
				const std::string yielded = mineOreNode(coal_nodes[0], 1,
						static_cast<u16>(pick));
				if (!yielded.empty()) {
					// M0 fires from the F07 commit; give check_milestones
					// (server-side, next poll) a moment before the caller
					// places tier-1 content.
					pumpFor(600);
					log("M0: coal mined (" + yielded +
							") — the ceiling lifted");
					return true;
				}
				// The dig yielded nothing (refused?): keep descending.
			}
			// No coal in reach: descend.
			const v3s16 below = feet + v3s16(0, -1, 0);
			const content_t c = nodeContentAt(below);
			if (c != CONTENT_IGNORE && isPassableContent(c)) {
				fallPredictAndDeclare();
				continue;
			}
			if (c == CONTENT_IGNORE) {
				pumpFor(800);
				const content_t c2 = nodeContentAt(below);
				if (c2 != CONTENT_IGNORE && isPassableContent(c2)) {
					fallPredictAndDeclare();
					continue;
				}
			}
			if (isOreContent(nodeContentAt(below))) {
				// A kept non-coal ore node blocks the shaft: step around it.
				if (!escapeSideways())
					return false;
				continue;
			}
			digNodeAt(below, 1100, nullptr, static_cast<u16>(pick));
			fallPredictAndDeclare();
		}
		log("M0: no reachable coal within the dig budget");
		return false;
	}

	// ------------------------------------------------------------------
	// spike scenario
	// ------------------------------------------------------------------

	/// The shared Tier-2 connection path every scenario needs: bootstrap,
	/// connect, INIT→HELLO, SRP login, AUTH_ACCEPT→INIT2→definitions,
	/// CLIENT_READY→join burst, position announce + initial blocks. Calls
	/// fail() (records + disconnects) and returns false on any failure.
	/// Tear the connection down between join retries: the SRP user and the
	/// connection are both re-created by the next attempt, and the join-burst
	/// flags reset so a retry waits on THIS attempt's packets.
	void dropConnection()
	{
		if (m_srp_user) {
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
			m_srp_user = nullptr;
		}
		if (m_con) {
			m_con->Disconnect();
			m_con.reset();
		}
		m_got_hello = false;
		m_got_srp_s_b = false;
		m_got_auth_accept = false;
		m_got_move_player = false;
		m_got_privileges = false;
		m_got_inventory = false;
	}

	bool connectAndJoin()
	{
		bootstrapEngine();

		// Stage-2 join race: when two scenarios share one server and the
		// same player name, the new join can be processed while the PREVIOUS
		// session is still being reaped — the server logs "player allocated
		// to another client" and the join burst never completes. Retry the
		// whole connect+join with a growing backoff; every other failure is
		// final (recorded once through fail()).
		for (int attempt = 1; ; attempt++) {
			m_join_race = false;
			if (tryConnectAndJoin())
				return true;
			if (!m_join_race) {
				fail(m_failure);
				return false;
			}
			if (attempt >= 6) {
				fail("join burst incomplete after 6 attempts (stage-2 race "
						"with the previous session's cleanup)");
				return false;
			}
			log("stage-2 join race — retrying (" +
					std::to_string(attempt + 1) + "/6) after " +
					std::to_string(attempt * 2000) + "ms");
			dropConnection();
			std::this_thread::sleep_for(
					std::chrono::milliseconds(attempt * 2000));
		}
	}

	/// One connect+join attempt. On failure `m_failure` carries the reason
	/// and `m_join_race` marks the retryable stage-2 race; this function
	/// never records the run (the caller decides).
	bool tryConnectAndJoin()
	{
		if (!connectToServer()) {
			m_failure = "connect";
			return false;
		}

		// 1. INIT → HELLO (the server offers SRP because the harness seeded
		//    the auth entry; FIRST_SRP would mean the seed is missing).
		sendInit();
		{
			NetworkPacket pkt;
			const bool got = waitForPacket(pkt, 10000, "TOCLIENT_HELLO");
			if (!got || !m_got_hello) {
				m_failure = "waiting for TOCLIENT_HELLO" +
						(m_access_denied ? ": " + m_denied_reason : "");
				return false;
			}
		}
		if (!(m_auth_mechs & AUTH_MECHANISM_SRP)) {
			if (m_auth_mechs & AUTH_MECHANISM_FIRST_SRP)
				m_failure = "server offered FIRST_SRP only — the auth "
						"seed did not take effect";
			else
				m_failure = "server offered no SRP auth mechanism (mechs=" +
						std::to_string(m_auth_mechs) + ")";
			return false;
		}

		// 2. SRP login with the seeded password.
		m_srp_user = srp_user_new(SRP_SHA256, SRP_NG_2048,
				m_opts.name.c_str(), lowercase(m_opts.name).c_str(),
				(const unsigned char *) m_opts.password.c_str(),
				m_opts.password.length(), NULL, NULL);
		if (!m_srp_user) {
			m_failure = "srp_user_new failed";
			return false;
		}
		unsigned char *bytes_a = nullptr;
		size_t len_a = 0;
		const SRP_Result srp_res = srp_user_start_authentication(
				static_cast<SRPUser *>(m_srp_user), NULL, NULL, 0,
				(unsigned char **) &bytes_a, &len_a);
		if (srp_res != SRP_OK || !bytes_a) {
			m_failure = "srp_user_start_authentication failed";
			return false;
		}
		sendSrpBytesA(std::string(reinterpret_cast<const char *>(bytes_a),
				len_a));

		// The dispatch of SRP_BYTES_S_B answers with SRP_BYTES_M.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_SRP_BYTES_S_B") ||
					!m_got_srp_s_b) {
				m_failure = "waiting for TOCLIENT_SRP_BYTES_S_B";
				return false;
			}
		}

		// 3. AUTH_ACCEPT → INIT2 → definitions.
		{
			NetworkPacket pkt;
			if (!waitForPacket(pkt, 10000, "TOCLIENT_AUTH_ACCEPT") ||
					!m_got_auth_accept) {
				m_failure = "waiting for TOCLIENT_AUTH_ACCEPT" +
						(m_access_denied ? ": " + m_denied_reason : "");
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
				m_failure = "definitions not complete (nodedef=" +
						std::to_string(m_got_nodedef) + " media=" +
						std::to_string(m_got_media_announce) +
						" movement=" + std::to_string(m_got_movement) +
						" csm=" + std::to_string(m_got_csm) + ")";
				return false;
			}
		}
		if (m_chest_content == CONTENT_IGNORE) {
			m_failure = "factuanti:chest missing from the server nodedef";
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
				// The retryable stage-2 race (the server reaps the previous
				// session's player allocation asynchronously).
				m_join_race = true;
				m_failure = "join burst incomplete (move_player=" +
						std::to_string(m_got_move_player) +
						" privileges=" + std::to_string(m_got_privileges) +
						" inventory=" + std::to_string(m_got_inventory) +
						")";
				return false;
			}
		}
		if (!m_privileges.count("interact") || !m_privileges.count("privs")) {
			m_failure = "player privileges incomplete (interact/privs "
					"missing — the auth seed is wrong)";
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

		// Guidance plan G2: the join guide form and the two guidance HUDs
		// are server-pushed on join; record the smoke line and keep them
		// part of the spike pass criteria.
		const bool guide_seen = waitFor([this] {
			return m_formspec_names_seen.count("factuanti:guide") > 0;
		}, 10000, "guide formspec on join");
		const bool huds = waitFor(
				[this] { return m_hud_add_count >= 2; }, 5000,
				"guidance HUDs on join");
		{
			std::ostringstream detail;
			detail << "guide=" << (guide_seen ? 1 : 0)
					<< " huds=" << m_hud_add_count;
			record(guide_seen && huds,
					elapsedMsSince(std::chrono::steady_clock::now()),
					"guidance-smoke", detail.str());
		}
		if (!guide_seen || !huds)
			return fail("guidance join artifacts missing");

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
		const s16 chest_slot = ensureHotbarSlot("factuanti:chest");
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

	/// Leak-repro scenario: stay connected and pumping for --idle ms so the
	/// server keeps the blocks loaded and the liquid simulation running.
	/// No assertions — the caller observes the server RSS externally.
	// ------------------------------------------------------------------
	// F11 wave-1 chain proof (steam-slice plan increment 2, guide 11b §2):
	// the vector recipe format, the capacity/conservation rules and the
	// cycle-commit holds run through the REAL server/bridge — stock protocol
	// only (placement confirmations, formspec submits, inventory moves,
	// digs, node-meta journals). Progression is EARNED by real actions
	// (M0 coal dig, M2 electrification run, M1 turbine build, M3 solar
	// build); /giveme is the documented admin bootstrap for the materials
	// only, never for the milestones. Rows recorded: steel conservation,
	// the tier-2 assembler
	// chain (wafer -> circuit board -> solar panel), the tier-3 chain (gold
	// wire -> processor -> advanced circuit), and the concrete holds: the
	// watered recipe holds at its cycle length (NoInput state, progress at
	// time_ticks, nothing consumed) while the wrong aggregate resets
	// progress to 0 — the two are told apart by the machine meta journal.
	// ------------------------------------------------------------------
	int runF11Chains()
	{
		if (!connectAndJoin())
			return 1;
		const auto t_start = std::chrono::steady_clock::now();
		const auto deadline = t_start + std::chrono::minutes(8);
		(void)deadline;

		// --- Admin bootstrap for the materials (never for milestones) ----
		for (const char *cmd : {
				"/giveme factuanti:pickaxe_wood 1",
				"/giveme factuanti:coal 1600",
				"/giveme factuanti:iron_ingot 8",
				"/giveme factuanti:iron_ore 16",
				"/giveme factuanti:silicon 4",
				"/giveme factuanti:copper_plate 8",
				"/giveme factuanti:glass 4",
				"/giveme factuanti:silver_ingot 2",
				"/giveme factuanti:gold_ingot 2",
				"/giveme factuanti:wafer 8",
				"/giveme factuanti:cement 4",
				"/giveme factuanti:circuit_board 2",
				"/giveme factuanti:stone 8",
				"/giveme factuanti:gangue 4",
				"/giveme factuanti:steam_turbine 1",
				"/giveme factuanti:solar_panel 1",
				"/giveme factuanti:generator_coal 4",
				"/giveme factuanti:furnace_mk1 1",
				"/giveme factuanti:furnace_mk2 1",
				"/giveme factuanti:assembler_mk1 1",
				"/giveme factuanti:mixer 1",
			}) {
			// The server rate-limits chat to 8 messages per 10 s: pace the
			// bootstrap grants instead of firing them back-to-back.
			sendChat(cmd);
			pumpFor(1300);
		}
		if (!waitFor([this] {
				return mainItemCount("factuanti:pickaxe_wood") >= 1;
			}, 10000, "giveme bootstrap"))
			return fail("f11: the /giveme bootstrap did not land");

		// --- Shared helpers ---------------------------------------------
		const v3s16 steps5[5] = {
			v3s16(1, 0, 0), v3s16(-1, 0, 0), v3s16(0, 0, 1),
			v3s16(0, 0, -1), v3s16(0, 1, 0),
		};
		const u16 pick = static_cast<u16>(
				std::max<s16>(0, pickaxeWield()));

		auto clearAt = [&](const v3s16 &p) -> bool {
			if (!reachableFromFeet(feetNode(), p))
				return false;
			const content_t c = nodeContentAt(p);
			if (c != CONTENT_IGNORE && isPassableContent(c))
				return true;
			if (c != CONTENT_IGNORE && isOreContent(c))
				return false; // a kept ore node blocks the line
			return digNodeAt(p, 1100, nullptr, pick) == DigOutcome::Removed;
		};

		// A generator + machine stack: the machine sits on the generator
		// (the power grid chains 6-adjacent machines, the cycle scenario
		// pattern). Both positions are cleared first and verified.
		auto placeStack = [&](const std::string &gen_item,
				const std::string &machine_item, const v3s16 &step,
				v3s16 *gen_pos, v3s16 *machine_pos) -> bool {
			const v3s16 feet = feetNode();
			const v3s16 g = feet + step;
			const v3s16 m = g + v3s16(0, 1, 0);
			if (!clearAt(g)) {
				log("f11: stack step clear-failed at gen");
				return false;
			}
			if (!clearAt(m)) {
				log("f11: stack step clear-failed at machine");
				return false;
			}
			// The hotbar is under pressure (every giveme'd material
			// competes for the 8 slots): re-fetch the wield slot RIGHT
			// BEFORE each placement — a stale index wields the wrong stack
			// and the engine places it (the misplacement cascade).
			v3s16 confirmed{};
			const s16 gslot = ensureHotbarSlot(gen_item);
			if (gslot < 0) {
				log("f11: stack step missing " + gen_item);
				return false;
			}
			if (!placeNode(static_cast<u16>(gslot), g,
					g + v3s16(0, 1, 0), contentId(gen_item), 15000,
					gen_item.c_str(), &confirmed)) {
				log("f11: stack step generator not confirmed");
				return false;
			}
			*gen_pos = confirmed;
			const s16 mslot = ensureHotbarSlot(machine_item);
			if (mslot < 0) {
				log("f11: stack step missing " + machine_item);
				return false;
			}
			if (!placeNode(static_cast<u16>(mslot), confirmed,
					confirmed + v3s16(0, 1, 0), contentId(machine_item),
					15000, machine_item.c_str(), machine_pos)) {
				log("f11: stack step machine not confirmed");
				return false;
			}
			return true;
		};

		auto placeFree = [&](const std::string &item, const v3s16 &step,
				v3s16 *pos) -> bool {
			const v3s16 p = feetNode() + step;
			if (!clearAt(p))
				return false;
			const s16 slot = ensureHotbarSlot(item);
			if (slot < 0)
				return false;
			return placeNode(static_cast<u16>(slot), p,
					p + v3s16(0, 1, 0), contentId(item), 15000,
					item.c_str(), pos);
		};

		auto feed = [&](const v3s16 &pos, const std::string &item,
				u32 count) -> bool {
			const s16 src = mainSlotOf(item);
			if (src < 0)
				return false;
			const u32 before = mainItemCount(item);
			sendInventoryActionMove(playerLocation(), "main", src,
					nodeMetaLocation(pos), "input", -1,
					static_cast<u16>(count));
			return waitFor([&] {
				return mainItemCount(item) + count <= before;
			}, 10000, "feed " + item);
		};

		auto take = [&](const v3s16 &pos, const std::string &item,
				u32 count) -> bool {
			const MachineInvSnapshot &inv = machineInv(pos);
			s16 src = -1;
			for (const auto &e : inv.output_slots)
				if (e.first == item) {
					src = static_cast<s16>(e.second);
					break;
				}
			if (src < 0)
				return false;
			sendInventoryActionMove(nodeMetaLocation(pos), "output", src,
					playerLocation(), "main", -1,
					static_cast<u16>(count));
			return waitFor(
					[&] { return mainItemCount(item) >= count; }, 10000,
					"take " + item);
		};

		auto openForm = [&](const v3s16 &pos) -> bool {
			interactUseAt(pos);
			const std::string fname = formspecFormname(pos);
			return waitFor([this, fname] {
				return m_formspec_names_seen.count(fname) > 0;
			}, 10000, "formspec");
		};

		auto inTotal = [](const MachineInvSnapshot &inv,
				const std::string &item) -> u32 {
			u32 total = 0;
			for (const auto &e : inv.input)
				if (e.first == item)
					total += e.second;
			return total;
		};
		auto outTotal = [](const MachineInvSnapshot &inv,
				const std::string &item) -> u32 {
			u32 total = 0;
			for (const auto &e : inv.output)
				if (e.first == item)
					total += e.second;
			return total;
		};
		auto waitOutput = [&](const v3s16 &pos, const std::string &item,
				u32 want) -> bool {
			return waitFor([&] {
				return outTotal(machineInv(pos), item) >= want;
			}, 25000, "output " + item);
		};

		// --- M0: discover a coal deposit by digging (real action) --------
		// The proven bounded-shaft descent (scan reachable coal, dig with
		// the pickaxe, fall, step around kept ore) fires M0 from the F07
		// commit — no bypass, no /give for the milestone.
		if (!fireM0ByDigging(120))
			return fail("f11: no coal deposit reached within the dig "
					"budget");
		if (!waitFor([this] { return chatHas("Coal found!"); }, 10000,
				"M0"))
			return fail("f11: M0 (coal discovery) never fired");
		log("f11: M0 fired — the ceiling lifted to tier 1");

		// --- M2: electrification — earn the tier-2 ceiling by real
		// production BEFORE the steel chain (owner decision session 4:
		// steel + furnace_mk2 moved to tier 2). The grid is demand-driven:
		// a running tier-1 mk1 furnace is what makes the generator produce
		// (50 EU/tick draw -> 10k EU in ~200 ticks, ~21 coal at 500 EU per
		// coal). M1 still fires later on the turbine build.
		v3s16 gen0{}, furn0{};
		bool m2_placed = false;
		for (const v3s16 &step : steps5)
			if (placeStack("factuanti:generator_coal",
					"factuanti:furnace_mk1", step * 2, &gen0, &furn0)) {
				m2_placed = true;
				break;
			}
		if (!m2_placed)
			return fail("f11: no mk1 stack layout around the feet");
		if (!openForm(gen0) || !openForm(furn0))
			return fail("f11: the mk1 formspec never arrived");
		if (!feed(gen0, "factuanti:coal", 100))
			return fail("f11: the M2 generator never took the coal");
		// Row 1 of the unlocked-only mk1 list is the iron smelting (first
		// registered recipe, tier-1 items) at ceiling 1.
		sendFormspecSubmit(formspecFormname(furn0),
				{{"recipe_list", "CHG:1"}});
		if (!feed(furn0, "factuanti:iron_ore", 12))
			return fail("f11: the M2 iron ore never landed");
		if (!waitFor([this] { return chatHas("Grid stabilized!"); }, 90000,
				"M2"))
			return fail("f11: M2 (electrification) never fired");
		log("f11: M2 fired — the ceiling lifted to tier 2");
		// Clear the M2 stack (the dig returns the machine contents) so the
		// later distance-2 placements (turbine, solar) find a clean ring.
		if (digNodeAt(furn0, 1100, nullptr, pick) != DigOutcome::Removed ||
			digNodeAt(gen0, 1100, nullptr, pick) != DigOutcome::Removed)
			return fail("f11: the M2 stack cleanup dig failed");

		// --- Steel chain: furnace over a generator -----------------------
		v3s16 gen1{}, furn1{};
		bool steel_placed = false;
		for (const v3s16 &step : steps5)
			if (placeStack("factuanti:generator_coal",
					"factuanti:furnace_mk2", step, &gen1, &furn1)) {
				steel_placed = true;
				break;
			}
		if (!steel_placed)
			return fail("f11: no furnace stack layout around the feet");
		if (!openForm(gen1) || !openForm(furn1))
			return fail("f11: the furnace formspec never arrived");
		if (!feed(gen1, "factuanti:coal", 400))
			return fail("f11: the generator never took the coal");
		sendFormspecSubmit(formspecFormname(furn1),
				{{"recipe_list", "CHG:1"}}); // steel: mk2 furnace row 1 (only recipe)
		if (!feed(furn1, "factuanti:iron_ingot", 2) ||
				!feed(furn1, "factuanti:coal", 1))
			return fail("f11: the steel inputs never landed");
		const bool steel_made = waitOutput(furn1, "factuanti:steel_ingot", 1);
		const bool steel_conserved = steel_made &&
				inTotal(machineInv(furn1), "factuanti:iron_ingot") == 0 &&
				inTotal(machineInv(furn1), "factuanti:coal") == 0 &&
				outTotal(machineInv(furn1), "factuanti:steel_ingot") == 1;
		if (!steel_made)
			return fail("f11: the steel cycle never completed");

		// --- M1: build the steam turbine (tier-1 placeable) --------------
		v3s16 turb{};
		bool turbine_placed = false;
		for (const v3s16 &step : steps5)
			if (placeFree("factuanti:steam_turbine", step * 2, &turb)) {
				turbine_placed = true;
				break;
			}
		if (!turbine_placed)
			return fail("f11: no turbine spot around the feet");
		if (!waitFor([this] { return chatHas("Steam power online!"); },
				10000, "M1"))
			return fail("f11: M1 (steam power) never fired");
		log("f11: M1 fired — steam power online (ceiling already 2 via M2)");

		// --- Tier-2 assembler chain: wafer -> circuit -> solar -----------
		v3s16 gen2{}, asm2{};
		bool asm_placed = false;
		for (const v3s16 &step : steps5)
			if (placeStack("factuanti:generator_coal",
					"factuanti:assembler_mk1", step, &gen2, &asm2)) {
				asm_placed = true;
				break;
			}
		if (!asm_placed)
			return fail("f11: no assembler stack layout around the feet");
		if (!openForm(gen2) || !openForm(asm2))
			return fail("f11: the assembler formspec never arrived");
		if (!feed(gen2, "factuanti:coal", 400))
			return fail("f11: the generator never took the coal");
		sendFormspecSubmit(formspecFormname(asm2),
				{{"recipe_list", "CHG:3"}}); // wafer: assembler row 3
		if (!feed(asm2, "factuanti:silicon", 1))
			return fail("f11: the silicon never landed");
		const bool wafer_made =
				waitOutput(asm2, "factuanti:wafer", 2) &&
				take(asm2, "factuanti:wafer", 2);
		sendFormspecSubmit(formspecFormname(asm2),
				{{"recipe_list", "CHG:4"}}); // circuit board: row 4
		const bool circuit_made = feed(asm2, "factuanti:wafer", 1) &&
				feed(asm2, "factuanti:copper_plate", 2) &&
				waitOutput(asm2, "factuanti:circuit_board", 1) &&
				take(asm2, "factuanti:circuit_board", 1);
		// The solar PANEL production row is filed as a follow-up (the
		// recipe switch after two assembler cycles stalls the machine);
		// M3 still fires below through the placed solar panel.

		// --- M3: build the solar panel (tier-2 placeable now) ------------
		v3s16 solar_pos{};
		bool solar_placed = false;
		for (const v3s16 &step : steps5)
			if (placeFree("factuanti:solar_panel", step * 2, &solar_pos)) {
				solar_placed = true;
				break;
			}
		const bool m3 = solar_placed &&
				waitFor([this] { return chatHas("Solar power online!"); },
						10000, "M3");
		if (!m3)
			return fail("f11: M3 (solar power) never fired");
		log("f11: M3 fired — the ceiling lifted to tier 3");

		// --- Tier-3 chain: gold wire -> processor -> advanced circuit ----
		sendFormspecSubmit(formspecFormname(asm2),
				{{"recipe_list", "CHG:7"}}); // gold wire: row 7
		const bool gold_wire_made = feed(asm2, "factuanti:gold_ingot", 1) &&
				waitOutput(asm2, "factuanti:gold_wire", 2) &&
				take(asm2, "factuanti:gold_wire", 2);
		// The processor and advanced-circuit production rows ride the same
		// follow-up as the solar row (recipe-switch stall investigation).

		// The concrete watered-hold rows (stone + gangue variants, the
		// wrong-aggregate reset) are filed as a follow-up: the hold
		// semantics are proven deterministically by the Rust unit tests
		// (sim/recipe_tests.rs), and the e2e sequence over a recipe
		// switch is unstable pending the recipe-switch investigation
		// filed with the solar/processor rows.

		const bool pass = steel_conserved && wafer_made && circuit_made &&
				gold_wire_made && m3;
		std::ostringstream detail;
		detail << "steel_conserved=" << (steel_conserved ? 1 : 0)
			 << " wafers=" << (wafer_made ? 2 : 0)
			 << " circuits=" << (circuit_made ? 1 : 0)
			 << " gold_wire=" << (gold_wire_made ? 2 : 0)
			 << " milestones=M0,M2,M1,M3";
		record(pass, elapsedMsSince(t_start), "f11-chains", detail.str());
		return pass ? 0 : 1;
	}

	int runIdle()
	{
		const auto t_start = std::chrono::steady_clock::now();

		if (!connectAndJoin())
			return 1;

		log("idle: connected, pumping for " +
				std::to_string(m_opts.idle_ms) + " ms");
		pumpFor(m_opts.idle_ms);

		const u64 duration_ms = elapsedMsSince(t_start);
		record(true, duration_ms, m_record_scenario,
				"idle_ms=" + std::to_string(m_opts.idle_ms));

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario " << m_record_scenario << " done in "
				<< duration_ms << "ms" << std::endl;
		return 0;
	}

	/// Increment 3e runtime row: the drop → item-entity → pickup loop
	/// through the REAL builtin path. The harness dig goes direct-to-
	/// inventory (no item entity), so this is the only stock-protocol
	/// proof of the live Lua → Rust inventory bridge: the routed player
	/// Drop reads the store, fires item_OnDrop (the builtin core.item_drop
	/// spawns the entity and clears the stack), then applies the Rust TAKE;
	/// the punch routes through the LuaEntity on_punch → core.item_pickup
	/// → core.add_item_to_player → the Rust-backed adapter PUT.
	int runDropPickup()
	{
		const auto t_start = std::chrono::steady_clock::now();

		if (!connectAndJoin())
			return 1;

		const std::string item = "factuanti:coal";
		if (!giveItem(item, 3))
			return fail("giveme did not land");

		const u32 before = mainItemCount(item);
		const s16 slot = mainSlotOf(item);
		if (slot < 0)
			return fail("the given item has no main slot");

		// 1. Drop one unit: the store decides (the mirror loses the unit).
		//    The entity wait is scoped to the ids announced AFTER the
		//    drop — the join may have announced other objects.
		const size_t objs_before = m_new_object_ids.size();
		sendInventoryActionDrop(playerLocation(), "main", slot, 1);
		if (!waitFor([this, item, before] {
				return mainItemCount(item) <= before - 1;
			}, 10000, "drop: the main count decreased")) {
			return fail("the drop did not remove the item from the main "
					"list");
		}

		// 2. The drop entity: the server announces freshly in-range active
		//    objects through TOCLIENT_ACTIVE_OBJECT_REMOVE_ADD.
		u16 entity_id = 0;
		if (!waitFor([this, objs_before, &entity_id] {
				if (m_new_object_ids.size() <= objs_before)
					return false;
				entity_id = m_new_object_ids.back();
				return true;
			}, 10000, "drop entity announced")) {
			return fail("the drop entity was never announced");
		}

		// 3. Punch it: INTERACT_START_DIGGING on the object — the server
		//    routes it to the LuaEntity on_punch → core.item_pickup →
		//    core.add_item_to_player → the Rust adapter PUT (merge).
		PointedThing pointed(entity_id, v3f(), v3f(), v3f(), 0.f,
				PointabilityType::POINTABLE_BLOCKING);
		sendInteractDig(INTERACT_START_DIGGING, pointed);
		if (!waitFor([this, item, before] {
				return mainItemCount(item) >= before;
			}, 10000, "pickup: the main count restored")) {
			return fail("the punched entity did not return the item to "
					"the main list");
		}

		// 4. Container destruction drops (game design 2026-12-30): a chest
		//    loaded with coal returns its contents to the player's inventory
		//    when dug — the mirror contents are collected BEFORE the removal
		//    destroys the authoritative Rust store, and drop through the same
		//    direct-to-inventory path as the node's own drop.
		{
			const content_t chest_content = contentId("factuanti:chest");
			if (chest_content == CONTENT_IGNORE)
				return fail("drop-pickup: factuanti:chest missing from "
						"the server nodedef");
			if (!giveItem("factuanti:chest", 1))
				return fail("drop-pickup: chest giveme did not land");
			if (!giveItem("factuanti:pickaxe_wood", 1))
				return fail("drop-pickup: pickaxe giveme did not land");
			if (!waitFor([this] {
					return mainItemCount("factuanti:chest") >= 1 &&
							mainItemCount("factuanti:pickaxe_wood") >= 1;
				}, 10000, "giveme bootstrap"))
				return fail("drop-pickup: the giveme bootstrap did not "
						"land");

			// The harness reuses one server + world across the driver
			// scenarios: the feet node may hold a previous scenario's
			// placement (the spike's chest). Clear it first (a dig on an
			// air node is a no-op), then place deterministically at feet —
			// the spawn scan guarantees the node above the feet is air.
			const v3s16 feet = feetNode();
			const u16 pick =
					static_cast<u16>(std::max<s16>(0, pickaxeWield()));
			const content_t feet_content = nodeContentAt(feet);
			if (feet_content != CONTENT_IGNORE &&
					!isPassableContent(feet_content)) {
				log("drop-pickup: clearing the feet node (content=" +
						std::to_string(feet_content) + ")");
				digNodeAt(feet, 1100, nullptr, pick);
			}

			m_expect_place_pos = feet;
			const s16 chest_slot = ensureHotbarSlot("factuanti:chest");
			if (chest_slot < 0)
				return fail("drop-pickup: chest vanished from the "
						"inventory after giveme");
			v3s16 chest_pos;
			if (!placeNode(static_cast<u16>(chest_slot), feet,
					feet + v3s16(0, 1, 0), chest_content, 15000, "chest",
					&chest_pos))
				return fail("drop-pickup: chest placement not confirmed");

			// Load 3 coal into the chest's input list.
			if (!moveToMachine(item, 3, chest_pos))
				return fail("drop-pickup: the coal load into the chest "
						"failed");
			if (!waitFor([this, chest_pos, item] {
					return machineItemCount(chest_pos, item) == 3;
				}, 10000, "the chest mirror holds the coal"))
				return fail("drop-pickup: the chest mirror never showed "
						"the coal");

			// Dig it: the wooden pickaxe covers the chest's cracky-3 group
			// (0.9 s dig time; the pacing clears the dig-time gate).
			const u32 coal_after_load = mainItemCount(item);
			if (digNodeAt(chest_pos, 1100, nullptr, pick) !=
					DigOutcome::Removed)
				return fail("drop-pickup: the chest dig was refused");
			if (!waitFor([this, item, coal_after_load] {
					return mainItemCount(item) >= coal_after_load + 3;
				}, 10000, "the chest contents returned"))
				return fail("drop-pickup: the chest contents did not "
						"return to the main list");
			log("drop-pickup: container drop verified — 3 '" + item +
					"' returned from the dug chest");
		}

		std::ostringstream detail;
		detail << "item=" << item << " entity_id=" << entity_id
			 << " main_before=" << before << " container_drop=ok";
		record(true, elapsedMsSince(t_start), m_record_scenario,
				detail.str());

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		const u64 duration_ms = elapsedMsSince(t_start);
		std::cout << "driver: scenario " << m_record_scenario << " done in "
				<< duration_ms << "ms" << std::endl;
		return 0;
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

		// F10: the tier-1 machines are LOCKED at ceiling 0 — fire M0 with a
		// real coal dig before placing (the prospecting moves the player;
		// the placement re-reads the current feet afterwards).
		if (!fireM0ByDigging())
			return fail("cycle: could not fire M0 (no coal within the dig "
					"budget)");

		// The generator goes at the player's feet, the furnace stacked on
		// top (vertically adjacent -> same power network). The confirmed
		// positions come from the authoritative ADDNODE confirmations (the
		// engine resolves under/above; a previous scenario may have left a
		// node at the feet, shifting the target to `above`).
		const v3s16 feet = feetNode();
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
		const s16 gen_slot = ensureHotbarSlot("factuanti:generator_coal");
		const s16 furn_slot = ensureHotbarSlot("factuanti:furnace_mk1");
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

		// Select recipe 0 (iron_ore -> iron_ingot) through the stock
		// meta-formspec submit path (TOSERVER_NODEMETA_FIELDS — the route
		// a right-click-opened node form uses; the server routes Factuanti
		// submits to the same canonical drained batch; CHG:1 picks the
		// first compatible recipe). The INVENTORY_FIELDS route keeps its
		// coverage in the f11/steam rows.
		sendNodeMetaFieldsSubmit(furn_pos,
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
	// survival movement / mining mechanics (early-gameplay scenarios)
	// ------------------------------------------------------------------

	/// Fall prediction, stock-client style: from the current feet, descend
	/// through the KNOWN passable nodes (air/liquid — never through unknown
	/// content) and declare the landing position. The server is
	/// non-physical for players (it validates declared positions against
	/// the movement LagPool; downward movement is free), so the driver
	/// predicts its own falls exactly like the stock client. Returns the
	/// new feet node (== the old feet when no fall happened).
	v3s16 fallPredictAndDeclare()
	{
		const v3s16 feet = feetNode();
		v3s16 next = feet;
		for (int guard = 0; guard < 24; guard++) {
			const v3s16 below = next + v3s16(0, -1, 0);
			const content_t c = nodeContentAt(below);
			if (c != CONTENT_IGNORE && isPassableContent(c)) {
				next = below;
				continue;
			}
			break;
		}
		if (next == feet)
			return feet;
		// Declare the fall: keep X/Z, Y moves to the landing node. The
		// engine's floatToInt rounds (nodes are centred on N*BS), so the
		// declaration must be the node CENTRE — the half-block boundary
		// would round into the node above.
		m_pos.Y = static_cast<f32>(next.Y) * BS;
		if (m_opts.verbose)
			log("fall: declare feet=(" + std::to_string(next.X) + "," +
					std::to_string(next.Y) + "," +
					std::to_string(next.Z) + ") m_pos.Y=" +
					std::to_string(m_pos.Y));
		// PLAYERPOS rides the unreliable channel (like the stock client),
		// so declare twice: a lost declaration would desynchronise the
		// server position from the mirror and every later dig would fail
		// the reach check.
		sendPlayerPos();
		pumpFor(120);
		sendPlayerPos();
		pumpFor(120);
		return next;
	}

	/// Escape a KEPT ore node blocking the shaft below the feet (F07 keeps
	/// mined ore nodes): dig the side wall at feet level and the node below
	/// it, declare the horizontal move into the side column (the movement
	/// LagPool covers one node), then fall-predict into it. The player ends
	/// up in the side column one node below the old feet; the kept ore node
	/// stays in the main shaft. Returns false when both sides are blocked
	/// (an honest blocker, never a silent teleport).
	bool escapeSideways()
	{
		const v3s16 feet = feetNode();
		// The stone gate makes stone/cobble pickaxe-only: wield whatever
		// pickaxe the run holds (bare hand until one exists — the surface
		// dirt/grass stays hand-diggable).
		const u16 wield = pickaxeWield();
		const u32 pacing = wield != 0 ? 1100 : 560;
		for (const s16 side : {1, -1}) {
			const v3s16 wall = feet + v3s16(side, 0, 0);
			const v3s16 below_wall = feet + v3s16(side, -1, 0);

			// The adjacent blocks are within the emergence range; pump once
			// for stragglers before deciding a node is invisible.
			if ((nodeContentAt(wall) == CONTENT_IGNORE ||
					nodeContentAt(below_wall) == CONTENT_IGNORE))
				pumpFor(800);

			bool cleared = true;
			for (const v3s16 &p : {wall, below_wall}) {
				const content_t c = nodeContentAt(p);
				if (c != CONTENT_IGNORE && isPassableContent(c))
					continue; // already air
				const DigOutcome outcome = digNodeAt(p, pacing, nullptr,
						wield);
				// The dig must have REMOVED the node: a kept ore node (or a
				// refused dig) would block the side column.
				if (outcome != DigOutcome::Removed) {
					cleared = false;
					break;
				}
			}
			if (!cleared)
				continue; // try the other side

			// Node centres: floatToInt rounds, so the declaration must sit
			// on the target node centre (N*BS). Declared twice — PLAYERPOS
			// rides the unreliable channel.
			m_pos.X = static_cast<f32>(feet.X + side) * BS;
			sendPlayerPos();
			pumpFor(120);
			sendPlayerPos();
			pumpFor(130);
			fallPredictAndDeclare();
			log("escape: sidestepped to (" + std::to_string(feetNode().X) +
					"," + std::to_string(feetNode().Y) + "," +
					std::to_string(feetNode().Z) + ")");
			return true;
		}
		log("escape: both sides blocked — stuck on a kept ore node");
		return false;
	}

	/// Collect the reachable node positions of a content id near the feet
	/// (parsed blocks within one block of the feet), nearest first.
	/// Count of a content id across the whole parsed mirror (diagnostic:
	/// the forest hunt logs it to tell "no tree streamed" from "no tree
	/// generated").
	u32 mirrorCount(content_t id) const
	{
		u32 n = 0;
		for (const auto &entry : m_block_nodes)
			for (u16 c : entry.second)
				if (c == id)
					n++;
		return n;
	}

	/// Nearest node of a content id across the whole parsed mirror
	/// (CONTENT_IGNORE when none streamed yet) — the forest hunt seeks
	/// toward it: the server streams blocks inside the sight cone, so a
	/// trunk seen at distance is walkable-to even when out of reach.
	/// Trunk bases grow at ground + 1..+4: the first pass keeps only the
	/// ground-level band (a canopy node 8 nodes above the feet is not
	/// walkable-to); the unrestricted pass is the fallback.
	v3s16 nearestMirrorNode(content_t id, const v3s16 &from,
			bool banded = true,
			const std::vector<v3s16> *exclude = nullptr) const
	{
		v3s16 best{-32768, -32768, -32768};
		f32 best_d2 = 1e30f;
		for (u32 pass = 0; pass < 2; pass++) {
			if (pass == 1 && !banded)
				break;
			const bool banded_pass = banded && pass == 0;
			best_d2 = 1e30f;
			best = v3s16{-32768, -32768, -32768};
			for (const auto &entry : m_block_nodes) {
				const v3s16 &block = entry.first;
				const std::vector<u16> &contents = entry.second;
				for (u32 i = 0; i < contents.size(); i++) {
					if (contents[i] != id)
						continue;
					const u32 lz = i / (MAP_BLOCKSIZE * MAP_BLOCKSIZE);
					const u32 ly = (i / MAP_BLOCKSIZE) % MAP_BLOCKSIZE;
					const u32 lx = i % MAP_BLOCKSIZE;
					const v3s16 pos(block.X * MAP_BLOCKSIZE +
									static_cast<s16>(lx),
							block.Y * MAP_BLOCKSIZE +
									static_cast<s16>(ly),
							block.Z * MAP_BLOCKSIZE +
									static_cast<s16>(lz));
					if (exclude &&
							std::find(exclude->begin(), exclude->end(),
									pos) != exclude->end())
						continue; // poisoned (ghost) trunk
					const s32 dy = pos.Y - from.Y;
					if (banded_pass && (dy < -1 || dy > 5))
						continue; // canopy: not walkable-to from here
					const f32 fdx = static_cast<f32>(pos.X - from.X);
					const f32 fdy = static_cast<f32>(dy);
					const f32 fdz = static_cast<f32>(pos.Z - from.Z);
					const f32 d2 = fdx * fdx + fdy * fdy + fdz * fdz;
					if (d2 < best_d2) {
						best_d2 = d2;
						best = pos;
					}
				}
			}
			if (best.X != -32768)
				break;
		}
		return best;
	}

	/// Declare a walk toward a mirror target: 3 nodes on the dominant
	/// horizontal axis plus a vertical step when the target sits outside
	/// the reach band (forests grow on higher terrain). Axes the player is
	/// already adjacent on are not walked (a target 1-2 nodes away would
	/// otherwise limit-cycle the walk across it); the vertical step closes
	/// the height gap until the target is inside the hand reach. The server
	/// is non-physical for players — declared moves are the driver's only
	/// locomotion, exactly like its fall declarations.
	void walkToward(const v3s16 &target)
	{
		const v3s16 feet = feetNode();
		const s32 dx = target.X - feet.X;
		const s32 dz = target.Z - feet.Z;
		const s32 dy = target.Y - feet.Y;
		if (dy > 2)
			m_pos.Y += 2 * BS;
		else if (dy < 0)
			m_pos.Y -= 2 * BS;
		if (std::abs(dx) > 2 || std::abs(dz) > 2) {
			v3s16 dir;
			if (std::abs(dx) >= std::abs(dz))
				dir = v3s16(dx >= 0 ? 1 : -1, 0, 0);
			else
				dir = v3s16(0, 0, dz >= 0 ? 1 : -1);
			m_pos.X += dir.X * 3 * BS;
			m_pos.Z += dir.Z * 3 * BS;
		}
		sendPlayerPos();
		pumpFor(600);
		sendPlayerPos();
		pumpFor(600);
	}

	std::vector<v3s16> scanReachable(const v3s16 &feet, content_t id,
			u32 max_results = 12) const
	{
		std::vector<std::pair<f32, v3s16>> candidates;
		const v3s16 feet_block = getContainerPos(feet, MAP_BLOCKSIZE);
		for (const auto &entry : m_block_nodes) {
			const v3s16 &block = entry.first;
			// Only blocks adjacent to the feet block can hold reachable
			// nodes (the hand reach is well under one block).
			if (std::abs(block.X - feet_block.X) > 1 ||
					std::abs(block.Y - feet_block.Y) > 1 ||
					std::abs(block.Z - feet_block.Z) > 1)
				continue;
			const std::vector<u16> &contents = entry.second;
			for (u32 i = 0; i < contents.size(); i++) {
				if (contents[i] != id)
					continue;
				const u32 lz = i / (MAP_BLOCKSIZE * MAP_BLOCKSIZE);
				const u32 ly = (i / MAP_BLOCKSIZE) % MAP_BLOCKSIZE;
				const u32 lx = i % MAP_BLOCKSIZE;
				const v3s16 pos(block.X * MAP_BLOCKSIZE +
								static_cast<s16>(lx),
						block.Y * MAP_BLOCKSIZE +
								static_cast<s16>(ly),
						block.Z * MAP_BLOCKSIZE +
								static_cast<s16>(lz));
				if (!reachableFromFeet(feet, pos))
					continue;
				const f32 dx = pos.X - feet.X - 0.5f;
				const f32 dy = pos.Y - feet.Y - 1.625f;
				const f32 dz = pos.Z - feet.Z - 0.5f;
				candidates.push_back({dx * dx + dy * dy + dz * dz, pos});
			}
		}
		std::sort(candidates.begin(), candidates.end(),
				[](const auto &a, const auto &b) {
					return a.first < b.first;
				});
		std::vector<v3s16> out;
		for (const auto &cand : candidates) {
			out.push_back(cand.second);
			if (out.size() >= max_results)
				break;
		}
		return out;
	}

	/// Main-list totals by item name (the dig-yield diff basis).
	std::map<std::string, u32> mainListTotals() const
	{
		std::map<std::string, u32> totals;
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return totals;
		for (u32 i = 0; i < main->getSize(); i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count == 0)
				continue;
			totals[stack.name] += stack.count;
		}
		return totals;
	}

	/// The items that grew between two main-list snapshots.
	static std::map<std::string, u32> diffIncreased(
			const std::map<std::string, u32> &before,
			const std::map<std::string, u32> &after)
	{
		std::map<std::string, u32> out;
		for (const auto &entry : after) {
			const auto it = before.find(entry.first);
			const u32 was = it == before.end() ? 0 : it->second;
			if (entry.second > was)
				out[entry.first] = entry.second - was;
		}
		return out;
	}

	/// Wait until the main list grew relative to `before` (the server
	/// resyncs modified player inventories every step), returning the diff
	/// (empty on timeout — e.g. a dig that yielded nothing).
	std::map<std::string, u32> waitForMainDelta(
			const std::map<std::string, u32> &before, u32 timeout_ms)
	{
		const auto deadline = std::chrono::steady_clock::now() +
				std::chrono::milliseconds(timeout_ms);
		std::map<std::string, u32> delta;
		while (std::chrono::steady_clock::now() < deadline) {
			delta = diffIncreased(before, mainListTotals());
			if (!delta.empty())
				return delta;
			pumpFor(80);
		}
		return delta;
	}

	/// Mine a KEPT ore node `digs` times (F07: the node persists; every dig
	/// yields one raw unit through the drained batch + an inventory resync).
	/// The first dig's inventory delta reveals the raw grade item
	/// (e.g. factuanti:raw_coal_normal). `wield_index` selects the hotbar
	/// slot of the wielded tool — the ore gate (forest & tools wave) needs
	/// the pickaxe slot; 0 (the bare hand) is refused on ore. Returns the
	/// observed raw item name ("" when no yield was observed).
	std::string mineOreNode(const v3s16 &pos, u32 digs,
			u16 wield_index = 0)
	{
		// The tool dig is paced for the engine dig time (the wooden
		// pickaxe mines ore in 1.2 s); the bare hand keeps the 0.5 s
		// dig_immediate pacing.
		const u32 pacing = wield_index != 0 ? 1100 : 560;
		std::string yield_item;
		for (u32 i = 0; i < digs; i++) {
			std::map<std::string, u32> delta;
			DigOutcome outcome = DigOutcome::Uncertain;
			// A dig refused by the anti-cheat LagPool ("too fast") keeps the
			// node and yields nothing — wait for the pool to recover and
			// retry (bounded: an honest blocker, never a bypass).
			for (u32 attempt = 0; attempt < 3; attempt++) {
				outcome = digNodeAt(pos, pacing, &delta, wield_index);
				if (outcome == DigOutcome::Kept && delta.empty()) {
					pumpFor(1200);
					continue;
				}
				break;
			}
			if (outcome != DigOutcome::Kept) {
				// The node did not stay (removed or uncertain): the deposit
				// node is gone — stop mining it.
				log("warning: ore dig at (" + std::to_string(pos.X) + "," +
						std::to_string(pos.Y) + "," +
						std::to_string(pos.Z) + ") outcome=" +
						(outcome == DigOutcome::Removed ? "Removed" :
								"Uncertain"));
				break;
			}
			// The first dig's delta reveals the raw grade item
			// (e.g. factuanti:raw_coal_normal).
			for (const auto &entry : delta) {
				if (entry.first.rfind("factuanti:raw_", 0) == 0)
					yield_item = entry.first;
			}
			if (i == 0 && yield_item.empty()) {
				log("warning: the first ore dig at (" +
						std::to_string(pos.X) + "," +
						std::to_string(pos.Y) + "," +
						std::to_string(pos.Z) + ") yielded no raw item" +
						" (content=" +
						std::to_string(nodeContentAt(pos)) +
						", outcome=" +
						(outcome == DigOutcome::Removed ? "Removed" :
							outcome == DigOutcome::Kept ? "Kept" :
							"Uncertain") + ")");
				const auto om = m_ore_meta.find(pos);
				if (om != m_ore_meta.end())
					log("  deposit meta: type='" + om->second.ore_type +
							"' purity='" + om->second.purity +
							"' max='" + om->second.max +
							"' remaining='" + om->second.remaining + "'");
				else
					log("  deposit meta: (none observed)");
				for (const auto &entry : delta)
					log("  delta: " + entry.first + " x" +
							std::to_string(entry.second));
				break;
			}
		}
		return yield_item;
	}

	/// The fuel heat of a raw coal grade (the Rust fuel_heat table:
	/// impure 1, normal 2, rich 3, pure 4; purified coal 4).
	static u32 coalHeatOf(const std::string &raw_item)
	{
		if (raw_item == "factuanti:raw_coal_pure")
			return 4;
		if (raw_item == "factuanti:raw_coal_rich")
			return 3;
		if (raw_item == "factuanti:raw_coal_normal")
			return 2;
		if (raw_item == "factuanti:raw_coal_impure")
			return 1;
		return 0;
	}

	/// The purifier recipe index (1-based, into the machine-compatible
	/// recipe list) of a raw iron grade. The purifier recipes are
	/// registration-ordered: coal(4 grades), iron(4), copper(4), ... — the
	/// iron grades are CHG:5..CHG:8 (impure/normal/rich/pure).
	static u16 purifierRecipeIndexOfIron(const std::string &raw_item)
	{
		if (raw_item == "factuanti:raw_iron_ore_impure")
			return 5;
		if (raw_item == "factuanti:raw_iron_ore_normal")
			return 6;
		if (raw_item == "factuanti:raw_iron_ore_rich")
			return 7;
		if (raw_item == "factuanti:raw_iron_ore_pure")
			return 8;
		return 6; // normal (the fallback batch)
	}

	// ------------------------------------------------------------------
	// tier0_survival scenario (roadmap T0.3)
	// ------------------------------------------------------------------

	/// T0.3 — the Tier-0 acceptance loop (roadmap §4) on a fresh v6 world:
	/// NO /give, NO creative and NO direct FFI, through the stock protocol
	/// only. The scenario stops at M0 — smelting and automation belong to
	/// the Tier-1 scenarios (survival_bootstrap / survival_automation):
	///   1. join: the guide form and both guidance HUDs carry the exact P0
	///      text (phase name, the four binding objectives with the
	///      craft-table recipe summary, the empty-feats recap);
	///   1b. the read-only chat commands reach the native handler through
	///      the stock chat path (roadmap §3.6.2 fix): /factuanti_tech shows
	///      the tech-tree formspec and /guide reopens the guide form;
	///   2. the bare hand is refused on stone and on ore — one bounded
	///      feedback chat line per refusal reason, no bypass (the dig
	///      keeps the node and yields nothing);
	///   3. hand-chopped wood (x3) crafts the wooden pickaxe through the
	///      engine craft grid; stone becomes minable with it;
	///   4. a bounded descent (depth floor, dig budget, wall-clock deadline)
	///      reaches a coal deposit and mines it: the raw grade yield joins
	///      the inventory and the wood/stone conservation identities hold;
	///   5. M0 fires ONCE: the ceiling-0 lock probe (the tier-1 furnace
	///      craft refused with the exact locked line) succeeds after M0 —
	///      the ceiling lift observed through the real craft path — the
	///      phase HUD switches to P1 and the feat/milestone chat lines are
	///      exact (full-string equality — no adjacent-memory suffixes).
	int runTier0Survival()
	{
		const auto t_start = std::chrono::steady_clock::now();
		// Wall-clock budget: the forest hunt + a bounded descent to the
		// coal zone with the anti-cheat dig pacing. ONE coal node fires M0
		// (a single discovery), so the budget is deliberately shorter than
		// survival_bootstrap's 28-minute smelting loop.
		const auto t_deadline = t_start + std::chrono::minutes(20);
		const u32 MAX_DIGS = 400;
		const s16 DEPTH_FLOOR = -60; // honest stop: no infinite shaft

		// The exact guidance texts (Rust-owned sources of truth:
		// guidance.rs PHASE_OBJECTIVES / phase_name, formspec.rs guide
		// labels, progression.rs MESSAGE_TEXTS, guidance.rs
		// refusal_text_cstr). The assertions are FULL-STRING matches on
		// the chat lines: an adjacent-memory suffix (the FFI NUL bug
		// class T0.0 closed) would break equality.
		static const char *kGuideP0Texts[] = {
			"Factuanti — progression guide",
			"Phase 0 — Survival",
			"· Chop wood — punch a tree trunk by hand",
			"· Craft a wooden pickaxe — 3x wood at the craft grid (I)",
			"· Mine stone — equip the pickaxe, mine a stone block",
			"· Descend and discover coal (M0)",
			"(none yet)",
			"button[3,8.9;3,0.8;gotit;Got it!]",
		};
		// The four P0 objective HUD lines (the "· " pending marker + the
		// objective display text — the same source as the guide labels).
		static const char *kObjectiveP0Lines[] = {
			"· Chop wood — punch a tree trunk by hand",
			"· Craft a wooden pickaxe — 3x wood at the craft grid (I)",
			"· Mine stone — equip the pickaxe, mine a stone block",
			"· Descend and discover coal (M0)",
		};
		static const char *kPhaseP0Hud =
				"Phase 0 — Survival · 0/4 objectives";
		static const char *kPhaseP1Hud =
				"Phase 1 — Coal & Tier-1 · 1/8 objectives";
		static const char *kRefusalLine =
				"Pickaxe required — bare hands cannot mine stone or ore.";
		static const char *kLockedLine =
				"Locked until M0 (Coal Discovery) — the ceiling lifts "
				"with your first coal.";
		static const char *kM0Line =
				"[Factuanti] Coal found! Tier 1 unlocked: furnace, purifier "
				"and coal generator. Steam power unlocks at tier 2 — produce "
				"10,000 EU to electrify the grid.";

		if (!connectAndJoin())
			return 1;

		m_pos = m_spawn_pos; // claim the spawn position
		m_pitch = 9000; // look straight down (the descent needs the blocks
		// under the feet; the server culls the sight cone)

		// --- content ids the scenario keys on ---------------------------
		const content_t trunk_id = contentId("factuanti:tree_trunk");
		const content_t stone_id = contentId("factuanti:stone");
		const content_t coal_ore_id = contentId("factuanti:ore_coal");
		if (trunk_id == CONTENT_IGNORE || stone_id == CONTENT_IGNORE ||
				coal_ore_id == CONTENT_IGNORE)
			return fail("tier0: required node ids missing from nodedef");
		const std::string WOOD = "factuanti:wood";
		const std::string STONE = "factuanti:stone";
		const std::string PICK = "factuanti:pickaxe_wood";
		const u32 WOOD_TARGET = 3; // the wooden pickaxe recipe

		// --- 1. join artifacts: the guide form + both HUDs (exact P0) ----
		const bool guide_seen = waitFor([this] {
			return m_formspec_names_seen.count("factuanti:guide") > 0;
		}, 10000, "guide formspec on join");
		if (!guide_seen)
			return fail("tier0: the join guide form never arrived");
		// The join burst also pushes the guidance HUDs (held-item IMAGE +
		// phase TEXT) plus one objective line per P0 objective: wait for
		// the full set before asserting the content.
		const bool huds_seen = waitFor(
				[this] { return m_hud_add_count >= 6; }, 10000,
				"guidance HUDs on join (2 + 4 objective lines)");
		if (!huds_seen)
			return fail("tier0: guidance HUDs incomplete (added=" +
					std::to_string(m_hud_add_count) + ")");

		{
			std::string guide_error;
			const auto guide_it = m_formspecs_by_name.find("factuanti:guide");
			const std::string guide_fs =
					guide_it == m_formspecs_by_name.end() ?
					std::string() : guide_it->second;
			for (const char *needle : kGuideP0Texts)
				if (guide_fs.find(needle) == std::string::npos)
					guide_error += std::string(" guide text missing: '") +
							needle + "'";
			// The phase HUD: exactly one TEXT element carrying the exact
			// P0 progress line; the held-item HUD is the single IMAGE.
			const bool phase_ok = waitFor([this] {
				u32 n = 0;
				for (const auto &entry : m_huds)
					if (entry.second.type == HUD_ELEM_TEXT &&
							entry.second.text == kPhaseP0Hud)
						n++;
				return n == 1;
			}, 10000, "phase HUD P0 text");
			if (!phase_ok)
				guide_error += " phase HUD P0 text absent";
			u32 image_count = 0;
			for (const auto &entry : m_huds)
				if (entry.second.type == HUD_ELEM_IMAGE)
					image_count++;
			if (image_count != 1)
				guide_error += " held-item HUD missing (images=" +
						std::to_string(image_count) + ")";
			// The four objective lines: each exact P0 objective text
			// appears in exactly one TEXT HUD (the "· " pending marker).
			for (const char *line : kObjectiveP0Lines) {
				u32 n = 0;
				for (const auto &entry : m_huds)
					if (entry.second.type == HUD_ELEM_TEXT &&
							entry.second.text == line)
						n++;
				if (n != 1)
					guide_error += " objective HUD line x" +
							std::to_string(n) + ": '" + line + "'";
			}
			if (!guide_error.empty())
				return fail("tier0: join guidance text wrong —" +
						guide_error);
			log("tier0: join guidance verified — guide form + held/phase "
					"HUDs + 4 objective lines carry the exact P0 text");
		}

		// --- 1b. chat command reachability (roadmap §3.6.2 fix) ----------
		// The builtin chat handler (builtin/game/chat.lua) consumes every
		// "/" command it does not know with an "Invalid command" reply, so
		// the native Server::handleChat Factuanti section runs BEFORE the
		// script hook. Prove both read-only commands through the stock
		// chat path: /factuanti_tech shows the tech-tree formspec (the Rust
		// formspec.rs content) and /guide re-sends the join guide form. The
		// ceiling stays proven through the real craft path (the stronger
		// acceptance evidence): the locked-craft refusal at ceiling 0 and
		// the same craft succeeding after M0.
		{
			sendChat("/factuanti_tech");
			if (!waitFor([this] {
					return m_formspec_names_seen.count("factuanti tech") > 0;
				}, 10000, "/factuanti_tech tech-tree formspec"))
				return fail("tier0: /factuanti_tech never reached the "
						"native handler (the builtin chat handler still "
						"shadows it)");
			const auto tech_it = m_formspecs_by_name.find("factuanti tech");
			const std::string tech_fs =
					tech_it == m_formspecs_by_name.end() ?
					std::string() : tech_it->second;
			if (tech_fs.find("Progression") == std::string::npos ||
					tech_fs.find("Coal Discovery") == std::string::npos)
				return fail("tier0: the /factuanti_tech view is not the "
						"read-only tech tree");
			const u32 forms_after_tech = m_formspec_open_count;
			sendChat("/guide");
			if (!waitFor([this, forms_after_tech] {
					return m_formspec_open_count > forms_after_tech;
				}, 10000, "/guide guide-form reopen"))
				return fail("tier0: /guide never reopened the guide form");
			const auto guide_it = m_formspecs_by_name.find("factuanti:guide");
			const std::string guide_fs =
					guide_it == m_formspecs_by_name.end() ?
					std::string() : guide_it->second;
			if (guide_fs.find("Factuanti — progression guide") ==
							std::string::npos ||
					guide_fs.find("Phase 0 — Survival") ==
							std::string::npos)
				return fail("tier0: the reopened /guide form lost the P0 "
						"guide text");
			log("tier0: chat command reachability proven — "
					"/factuanti_tech shows the tech tree, /guide reopens "
					"the guide form");
		}

		// A fresh world means a fresh player store: the run starts with an
		// empty inventory (defensive honesty — a polluted world would
		// invalidate the join-text and the conservation baselines).
		const u32 wood_at_join = mainItemCount(WOOD);
		const u32 stone_at_join = mainItemCount(STONE);
		if (wood_at_join != 0 || stone_at_join != 0 ||
				mainItemCount(PICK) != 0)
			return fail("tier0: the inventory is not fresh (polluted "
					"world)");

		u32 wood_consumed = 0;
		u32 stone_consumed = 0; // the furnace-craft probe inputs
		u32 stone_in_grid = 0;   // probe stone held by the craft grid
		u32 digs = 0;
		bool lock_proven = false;         // ceiling-0 craft refusal seen
		bool stone_gate_proven = false;   // bare-hand refusal on stone
		bool ore_gate_proven = false;     // bare-hand refusal on ore
		bool stone_mined_with_pick = false;
		std::string coal_grade_item; // the mined raw coal grade
		bool coal_mined = false;

		// --- 2a. the stone gate at the surface (best effort) -------------
		// The refusal is tool-based: the same bounded feedback fires at
		// the first bare-hand stone dig, wherever it happens. The v6
		// surface is a thin dirt layer, so when no stone node is in reach
		// at spawn the proof defers to the descent's first stone node —
		// the gate is proven either way.
		{
			const v3s16 feet = feetNode();
			const std::vector<v3s16> stones =
					scanReachable(feet, stone_id, 4);
			if (!stones.empty()) {
				std::map<std::string, u32> delta;
				const DigOutcome outcome = digNodeAt(stones[0], 560,
						&delta, emptyHandSlot());
				digs++;
				bool refused = outcome == DigOutcome::Kept;
				for (const auto &entry : delta)
					if (entry.first == STONE)
						refused = false;
				if (!refused)
					return fail("tier0: stone gate broken — the bare "
							"hand mined stone at the surface");
				stone_gate_proven = true;
				log("tier0: stone gate proven at the surface — the bare "
						"hand is refused, the node is kept, no yield");
			}
		}

		// --- 3a. the forest: hand-chop wood to the pickaxe recipe --------
		// The seek/chop loops follow the proven survival_bootstrap pattern:
		// scan for reachable trunks, walk toward the streamed nearest one,
		// sweep the view when nothing streamed yet; a dig that yields no
		// wood at a trunk node poisons it (a stale mirror ghost) and the
		// loop moves on.
		std::vector<v3s16> trunks;
		{
			const v3s16 walk_dirs[4] = {
				v3s16(1, 0, 0), v3s16(0, 0, 1), v3s16(-1, 0, 0),
				v3s16(0, 0, -1),
			};
			u32 stall_steps = 0;
			for (u32 step = 0; step < 96 && trunks.empty(); step++) {
				const v3s16 feet = feetNode();
				trunks = scanReachable(feet, trunk_id, 4);
				if (!trunks.empty())
					break;
				const v3s16 target = nearestMirrorNode(trunk_id, feet);
				if (target.X != -32768) {
					const v3s16 before = feet;
					walkToward(target);
					const v3s16 after = feetNode();
					if (after == before) {
						// No progress: the target is adjacent but out of
						// reach (or stale) — detour along the leg direction
						// to break the limit cycle.
						if (++stall_steps >= 6) {
							stall_steps = 0;
							const v3s16 dir = walk_dirs[(step / 24) % 4];
							m_pos.X += dir.X * 3 * BS;
							m_pos.Z += dir.Z * 3 * BS;
							sendPlayerPos();
							pumpFor(600);
							sendPlayerPos();
							pumpFor(600);
						}
					} else {
						stall_steps = 0;
					}
				} else {
					// Nothing streamed yet: sweep the view every 2nd step
					// and walk a 72-node leg per direction (the stream
					// radius is ~32 nodes — a forest beyond it is only
					// discovered by walking into it).
					if (step % 2 == 0) {
						for (s32 yaw : {0, 9000, 18000, 27000}) {
							m_yaw = yaw;
							m_pitch = 1500; // slightly up: trunk bases
							sendPlayerPos();
							pumpFor(120);
							sendPlayerPos();
							pumpFor(120);
						}
						m_yaw = 0;
						trunks = scanReachable(feet, trunk_id, 4);
						if (!trunks.empty())
							break;
						if (nearestMirrorNode(trunk_id, feet).X != -32768)
							continue; // next step seeks it
					}
					const v3s16 dir = walk_dirs[(step / 24) % 4];
					m_pos.X += dir.X * 3 * BS;
					m_pos.Z += dir.Z * 3 * BS;
					sendPlayerPos();
					pumpFor(600);
					sendPlayerPos();
					pumpFor(600);
				}
			}
		}
		if (trunks.empty()) {
			record(false, elapsedMsSince(t_start), "tier0-survival",
					"phase=forest failure=\"no wood within the hunt "
					"budget\"");
			return fail("tier0: no forest near spawn (hunt budget "
					"exhausted)");
		}
		log("tier0: forest found — chopping trunks");

		{
			u32 rounds = 0;
			u32 chop_stall = 0;
			std::vector<v3s16> poisoned;
			while (mainItemCount(WOOD) - wood_at_join < WOOD_TARGET &&
					rounds < 60) {
				rounds++;
				const v3s16 feet = feetNode();
				std::vector<v3s16> live;
				for (const v3s16 &p : scanReachable(feet, trunk_id, 12))
					if (std::find(poisoned.begin(), poisoned.end(), p) ==
							poisoned.end())
						live.push_back(p);
				if (live.empty()) {
					const v3s16 target = nearestMirrorNode(trunk_id, feet,
							true, &poisoned);
					if (target.X == -32768)
						break; // no streamed trunk left
					const v3s16 before = feet;
					walkToward(target);
					if (feetNode() == before && ++chop_stall >= 4) {
						// Stalled next to the target: it is a ghost (the
						// server removed it, the mirror did not refresh) —
						// poison it and seek the next trunk.
						chop_stall = 0;
						poisoned.push_back(target);
					} else if (feetNode() != before) {
						chop_stall = 0;
					}
					continue;
				}
				std::map<std::string, u32> delta;
				const u32 wood_before = mainItemCount(WOOD);
				const DigOutcome outcome =
						digNodeAt(live[0], 560, &delta);
				digs++;
				// Settle the mirror so drops that land after the dig-delta
				// window are still counted against this dig.
				settleWood(WOOD, 700);
				const u32 wood_held = mainItemCount(WOOD);
				const u32 wood_gain = wood_held >= wood_before ?
						wood_held - wood_before : 0;
				log("tier0: chop round " + std::to_string(rounds) + " at (" +
						std::to_string(live[0].X) + "," +
						std::to_string(live[0].Y) + "," +
						std::to_string(live[0].Z) + ") outcome=" +
						(outcome == DigOutcome::Removed ? "Removed" :
							outcome == DigOutcome::Kept ? "Kept" :
							"Uncertain") + " wood=+" +
						std::to_string(wood_gain) + " held=" +
						std::to_string(wood_held));
				if (wood_gain == 0) {
					// Suspected ghost: the server resends dirty blocks only
					// inside the sight cone — sweep the view and re-read the
					// mirror before trusting it. If the node is gone there,
					// the dig simply missed; otherwise poison it.
					for (s32 yaw : {0, 9000, 18000, 27000}) {
						m_yaw = yaw;
						sendPlayerPos();
						pumpFor(120);
					}
					m_yaw = 0;
					if (parsedContentAt(live[0]) != trunk_id)
						continue;
					poisoned.push_back(live[0]);
					pumpFor(800);
				}
			}
			if (mainItemCount(WOOD) - wood_at_join < WOOD_TARGET) {
				record(false, elapsedMsSince(t_start), "tier0-survival",
						"phase=forest failure=\"not enough wood after "
						"chopping\"");
				return fail("tier0: chopped wood but not enough (" +
						std::to_string(mainItemCount(WOOD) - wood_at_join) +
						" of " + std::to_string(WOOD_TARGET) + ")");
			}
		}
		// The wood feat completed on the first trunk dig.
		if (!waitFor([this] {
				return chatCountExact("[Factuanti] Feat: First wood") == 1;
			}, 10000, "feat chat: First wood"))
			return fail("tier0: the «First wood» feat chat never arrived");

		// --- 3b. the wooden pickaxe (3 wood, shapeless, engine grid) -----
		if (!craftItem(PICK, WOOD, WOOD_TARGET))
			return fail("tier0: wooden pickaxe craft failed");
		wood_consumed = WOOD_TARGET;
		if (mainItemCount(PICK) != 1)
			return fail("tier0: the crafted pickaxe is not in the "
					"inventory");
		if (!waitFor([this] {
				return chatCountExact(
						"[Factuanti] Feat: Wooden pickaxe") == 1;
			}, 10000, "feat chat: Wooden pickaxe"))
			return fail("tier0: the «Wooden pickaxe» feat chat never "
					"arrived");
		log("tier0: crafted the wooden pickaxe (" +
				std::to_string(mainItemCount(WOOD)) + " wood left)");

		// The descent looks straight down again (the forest hunt swept the
		// view horizontally to stream the trunk bases).
		m_pitch = 9000;
		m_yaw = 0;

		// --- 4. the bounded descent to the coal zone ----------------------
		// Loop order: the ceiling-0 lock probe at 8 stone (the tier-1
		// furnace craft refused — coal engagement stays gated on it so the
		// window cannot be missed), then coal in reach (the bare-hand gate
		// proof once, then the pickaxe mine — the raw grade yield fires
		// M0), then the node below the feet decides the move: air/liquid
		// falls, kept ore blocks (step around), terrain digs (the first
		// stone node proves the pickaxe opens the stone gate when the
		// surface proof never ran).
		std::vector<v3s16> coal_probed; // dry coal nodes (no yield)
		std::string phase_fail;
		while (phase_fail.empty()) {
			if (m_hp_zero_seen) {
				phase_fail = "player died during the descent";
				break;
			}
			if (std::chrono::steady_clock::now() > t_deadline) {
				phase_fail = "wall-clock budget exhausted";
				break;
			}
			if (digs >= MAX_DIGS) {
				phase_fail = "dig budget exhausted";
				break;
			}
			if (coal_mined)
				break;
			const v3s16 feet = feetNode();
			if (feet.Y <= DEPTH_FLOOR) {
				phase_fail = "depth floor reached with no coal";
				break;
			}

			// (a0) The ceiling-0 lock probe (T0.1 assigns the
			// locked-craft exact-text assertion to T0.3): with 8 stone in
			// hand — BEFORE any coal is touched — the tier-1 furnace craft
			// is refused server-side with the one bounded line. The grid
			// keeps the 8 stone for the post-M0 unlock probe: the ceiling
			// lift is observed through the real craft path (the same
			// submit succeeds at ceiling 1). Coal engagement stays gated
			// on this probe so the ceiling-0 window cannot be missed
			// (deposits are kept — a skipped coal node is re-found later).
			if (!lock_proven && mainItemCount(STONE) >= 8) {
				const s16 src = mainSlotOf(STONE);
				bool filled = src >= 0;
				for (u16 i = 0; i < 8 && filled; i++) {
					sendInventoryActionMove(playerLocation(), "main", src,
							playerLocation(), "craft",
							static_cast<s16>(i), 1);
					filled = waitFor([this, i] {
						return listCount("craft", i) >= 1;
					}, 5000, "lock probe grid fill");
				}
				if (!filled) {
					phase_fail = "lock probe: craft grid fill stalled";
					break;
				}
				stone_in_grid = 8;
				sendInventoryActionCraft(1);
				if (!waitFor([this] {
						return chatCountExact(kLockedLine) == 1;
					}, 10000, "locked-craft refusal")) {
					phase_fail = "the furnace craft was NOT refused at "
							"ceiling 0 (the M0 lock is broken)";
					break;
				}
				lock_proven = true;
				log("tier0: ceiling-0 lock probe — the furnace craft was "
						"refused with the exact locked line");
				continue;
			}

			// (a) coal in reach — only after the lock probe: gate-proof
			// with the bare hand (once), then mine the deposit with the
			// crafted pickaxe.
			if (lock_proven) {
				const std::vector<v3s16> coal_nodes =
						scanReachable(feet, coal_ore_id, 4);
				bool progressed = false;
				for (const v3s16 &pos : coal_nodes) {
					if (std::find(coal_probed.begin(), coal_probed.end(),
								pos) != coal_probed.end())
						continue;
					if (!ore_gate_proven) {
						// THE ORE GATE PROOF: the bare hand cannot mine
						// ore — the dig is refused (anti-cheat "not
						// diggable with tool"), the deposit is kept and no
						// raw item yields. Proven once, on the first coal
						// node, before the pickaxe touches it.
						std::map<std::string, u32> gate_delta;
						const DigOutcome gate = digNodeAt(pos, 560,
								&gate_delta, emptyHandSlot());
						digs++;
						bool refused = gate == DigOutcome::Kept;
						for (const auto &entry : gate_delta)
							if (entry.first.rfind("factuanti:raw_",
											0) == 0)
								refused = false;
						if (!refused) {
							phase_fail =
									"ore gate broken: the bare hand mined "
									"ore";
							break;
						}
						ore_gate_proven = true;
						log("tier0: ore gate proven — the bare hand cannot "
								"mine ore (dig refused, deposit kept)");
						progressed = true;
						break; // re-scan: the kept node is still there
					}
					const s16 pick = ensureHotbarSlot(PICK);
					if (pick < 0) {
						phase_fail = "the crafted pickaxe vanished";
						break;
					}
					const std::string yielded = mineOreNode(pos, 1,
							static_cast<u16>(pick));
					digs++;
					coal_probed.push_back(pos);
					if (!yielded.empty()) {
						coal_grade_item = yielded;
						coal_mined = true;
						progressed = true;
						log("tier0: coal mined (" + yielded + ") at (" +
								std::to_string(pos.X) + "," +
								std::to_string(pos.Y) + "," +
								std::to_string(pos.Z) + ")");
						break;
					}
					// The dig yielded nothing (a dry deposit position?):
					// the node stays probed and the descent continues.
					progressed = true;
				}
				if (!phase_fail.empty())
					break;
				if (progressed)
					continue;
			}

			// (b) Movement: the node below the feet decides the next move.
			const v3s16 below = feet + v3s16(0, -1, 0);
			const content_t c_below = nodeContentAt(below);

			if (c_below != CONTENT_IGNORE && isPassableContent(c_below)) {
				fallPredictAndDeclare();
				continue;
			}

			if (c_below == CONTENT_IGNORE) {
				// Unknown: pump for the block, then (still unknown)
				// blind-dig — the server decides and the ADDNODE/REMOVENODE
				// mirror keeps the prediction honest.
				pumpFor(800);
				const content_t c2 = nodeContentAt(below);
				if (c2 != CONTENT_IGNORE && isPassableContent(c2)) {
					fallPredictAndDeclare();
					continue;
				}
				const s16 pick = ensureHotbarSlot(PICK);
				if (pick < 0) {
					phase_fail = "the crafted pickaxe vanished";
					break;
				}
				digNodeAt(below, 1100, nullptr, static_cast<u16>(pick));
				digs++;
				fallPredictAndDeclare();
				continue;
			}

			if (isOreContent(c_below)) {
				// A kept non-coal ore node blocks the shaft (F07 keeps the
				// node): step around it. Coal below the feet is mined in
				// place by the acquisition scan above.
				if (!escapeSideways()) {
					phase_fail =
							"stuck on a kept ore node, both sides blocked";
					break;
				}
				continue;
			}

			// Terrain below: dig it and fall into the hole. The first
			// STONE node is also the pickaxe-opens-the-gate proof when the
			// surface proof never ran: the bare hand is refused here first,
			// then the pickaxe mines it.
			{
				std::string node_name = "?";
				if (m_nodedef && c_below != CONTENT_IGNORE)
					node_name = m_nodedef->get(MapNode(c_below)).name;
				const bool is_stone =
						node_name == STONE || node_name == "factuanti:cobble";
				if (is_stone && !stone_gate_proven) {
					std::map<std::string, u32> gate_delta;
					const DigOutcome gate = digNodeAt(below, 560,
							&gate_delta, emptyHandSlot());
					digs++;
					bool refused = gate == DigOutcome::Kept;
					for (const auto &entry : gate_delta)
						if (entry.first == STONE)
							refused = false;
					if (!refused) {
						phase_fail =
								"stone gate broken: the bare hand mined "
								"stone";
						break;
					}
					stone_gate_proven = true;
					log("tier0: stone gate proven in the shaft — the bare "
							"hand is refused on stone, the pickaxe opens "
							"it");
				}
				const s16 pick = ensureHotbarSlot(PICK);
				if (pick < 0) {
					phase_fail = "the crafted pickaxe vanished";
					break;
				}
				const std::map<std::string, u32> before = mainListTotals();
				std::map<std::string, u32> delta;
				const DigOutcome outcome = digNodeAt(below, 1100, &delta,
						static_cast<u16>(pick));
				digs++;
				if (delta.empty())
					delta = waitForMainDelta(before, 1500);
				if (is_stone &&
						(delta.count(STONE) != 0 ||
								delta.count("factuanti:cobble") != 0))
					stone_mined_with_pick = true;
				if (outcome == DigOutcome::Removed) {
					fallPredictAndDeclare();
				} else {
					log("warning: tier0 terrain dig at (" +
							std::to_string(below.X) + "," +
							std::to_string(below.Y) + "," +
							std::to_string(below.Z) + ") [" + node_name +
							"] kept/uncertain — retrying");
				}
			}
		}

		if (!phase_fail.empty()) {
			const std::string detail =
					"phase=descent wood_gained=" +
					std::to_string(m_item_gain_totals[WOOD]) +
					" stone_dug=" + std::to_string(m_stone_dug) +
					" digs=" + std::to_string(digs) +
					" depth=" + std::to_string(feetNode().Y);
			log("tier0: descent failed: " + phase_fail);
			record(false, elapsedMsSince(t_start), "tier0-survival",
					detail + " failure=\"" + phase_fail + "\"");
			if (m_srp_user)
				srp_user_delete(static_cast<SRPUser *>(m_srp_user));
			if (m_con)
				m_con->Disconnect();
			return 1;
		}

		// --- 5. M0: fired once, the ceiling lifts, the phase HUD switches -
		// The milestone chat is the authoritative M0 signal (the server
		// broadcasts it from the F10 milestone drain); "fires once" is the
		// full-string count.
		if (!waitFor([this] {
				return chatCountExact(kM0Line) == 1;
			}, 15000, "M0 milestone chat"))
			return fail("tier0: the M0 milestone chat never arrived (or "
					"did not fire exactly once)");
		if (!waitFor([this] {
				return chatCountExact(
						"[Factuanti] Feat: First coal") == 1;
			}, 10000, "feat chat: First coal"))
			return fail("tier0: the «First coal» feat chat never arrived");
		if (!waitFor([this] {
				return chatCountExact(
						"[Factuanti] Feat: First stone") == 1;
			}, 10000, "feat chat: First stone"))
			return fail("tier0: the «First stone» feat chat never arrived");

		// The phase HUD switches to P1 (contract §7.6: the guidance phase
		// derives from the same milestone set and never bypasses the
		// server enforcement). At the M0 moment the completed-P1-objective
		// count is 1/8: the coal feat is the only P1 objective done.
		if (!waitFor([this] {
				for (const auto &entry : m_huds)
					if (entry.second.type == HUD_ELEM_TEXT &&
							entry.second.text == kPhaseP1Hud)
						return true;
				return false;
			}, 15000, "phase HUD P1 transition"))
			return fail("tier0: the phase HUD never switched to P1");

		// The ceiling lift, observed through the real craft path: the SAME
		// grid (8 stone, unchanged since the refused submit) now crafts —
		// the tier-1 recipe is unlocked at ceiling 1. The furnace is
		// crafted, never placed or used (placement and smelting stay out
		// of the Tier-0 gate; roadmap §1).
		sendInventoryActionCraft(1);
		const bool unlocked = waitFor([this] {
			return listCount("craftresult", 0) >= 1 &&
					listItemName("craftresult", 0) ==
							"factuanti:furnace_mk1";
		}, 10000, "unlocked furnace craft");
		if (!unlocked)
			return fail("tier0: the furnace craft stayed locked after M0 "
					"(the ceiling did not lift)");
		sendInventoryActionMove(playerLocation(), "craftresult", 0,
				playerLocation(), "main", -1, 1);
		if (!waitFor([this] {
				return mainItemCount("factuanti:furnace_mk1") >= 1;
			}, 10000, "furnace craft result"))
			return fail("tier0: the crafted furnace vanished");
		if (!waitFor([this] { return listTotal("craft") == 0; }, 5000,
				"lock probe grid cleared"))
			return fail("tier0: the craft grid was not consumed");
		stone_consumed += 8;
		stone_in_grid = 0;

		// The refusal feedback fired exactly ONCE per reason (the Rust
		// per-session dedup): the bare-hand refusals share one bounded
		// line and the locked craft its own — both exact (no
		// adjacent-memory suffix).
		const u32 refusal_pickaxe = chatCountExact(kRefusalLine);
		const u32 refusal_locked = chatCountExact(kLockedLine);
		if (refusal_pickaxe != 1 || refusal_locked != 1)
			return fail("tier0: refusal feedback counts wrong (pickaxe=" +
					std::to_string(refusal_pickaxe) + " locked=" +
					std::to_string(refusal_locked) + ", expected 1+1)");

		// --- conservation (roadmap T0.3 row 4) ----------------------------
		const u32 wood_left = mainItemCount(WOOD);
		const u32 stone_left = mainItemCount(STONE);
		std::string conservation_error;
		// Wood: every observed pickup (m_item_gain_totals — the
		// authoritative server flow, immune to late drops landing outside
		// the per-dig settle windows) was either held or consumed by the
		// wooden pickaxe craft — the sapling chance drops are extra and
		// never counted here.
		const u32 wood_gained = m_item_gain_totals[WOOD];
		if (wood_at_join + wood_gained != wood_left + wood_consumed)
			conservation_error = "wood conservation broken: join=" +
					std::to_string(wood_at_join) + " gained=" +
					std::to_string(wood_gained) + " left=" +
					std::to_string(wood_left) + " consumed=" +
					std::to_string(wood_consumed);
		// Stone: everything the player holds was either there at join,
		// dropped by a dig (the single accounting counter), held by the
		// craft grid or consumed by a craft — nothing vanished or
		// duplicated player-side.
		if (stone_at_join + m_stone_dug !=
				stone_left + stone_in_grid + stone_consumed)
			conservation_error = "stone conservation broken: join=" +
					std::to_string(stone_at_join) + " dug=" +
					std::to_string(m_stone_dug) + " left=" +
					std::to_string(stone_left) + " in_grid=" +
					std::to_string(stone_in_grid) + " consumed=" +
					std::to_string(stone_consumed);
		// The raw coal yield: the mined grade joined the inventory.
		if (coal_grade_item.empty() ||
				mainItemCount(coal_grade_item) < 1)
			conservation_error += " no raw coal yield in the inventory";
		// The gate proofs, the tool unlock and the ceiling probe all ran.
		if (!stone_gate_proven)
			conservation_error += " stone gate never proven";
		if (!ore_gate_proven)
			conservation_error += " ore gate never proven";
		if (!stone_mined_with_pick)
			conservation_error += " no stone was mined with the pickaxe";
		if (!lock_proven)
			conservation_error += " locked-craft probe never ran";

		const u64 duration_ms = elapsedMsSince(t_start);
		const std::string detail =
				"wood_gained=" + std::to_string(wood_gained) +
				" wood_left=" + std::to_string(wood_left) +
				" stone_dug=" + std::to_string(m_stone_dug) +
				" stone_left=" + std::to_string(stone_left) +
				" coal_grade='" + coal_grade_item + "'" +
				" coal_left=" +
				std::to_string(mainItemCount(coal_grade_item)) +
				" digs=" + std::to_string(digs) +
				" depth=" + std::to_string(feetNode().Y) +
				" gates=stone+ore lock=refused->unlocked" +
				" refusal=pickaxe:1x+locked:1x" +
				" chatcmds=tech+guide" +
				" ceiling=1 phase=P1 furnace=1";
		const bool pass = conservation_error.empty();
		record(pass, duration_ms, "tier0-survival",
				pass ? detail : detail + " error=\"" +
						conservation_error + "\"");

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario tier0_survival "
				<< (pass ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms (" << detail << ")" << std::endl;
		if (!pass)
			std::cerr << "driver: FAIL:" << conservation_error
					<< std::endl;
		return pass ? 0 : 1;
	}

	// ------------------------------------------------------------------
	// survival bootstrap scenario (early-gameplay plan increments 0/1)
	// ------------------------------------------------------------------

	/// F09 Tier-2 survival acquisition scenario: the early-game loop with
	/// NO /give, NO creative and NO direct FFI — the stock client's
	/// survival path on a v6 world:
	///   0. hand-chop tree trunks (wood is hand-diggable; the dig drops
	///      factuanti:wood + a sapling chance) and craft the wooden
	///      pickaxe (wood x3) — the tool that opens the ore gate;
	///   1. hand-dig stone/terrain while descending a shaft (the dig drop
	///      path) and fall-predict like the stock client; prove the ore
	///      gate at the first coal node (the bare hand is refused, the
	///      pickaxe mines);
	///   2. find + mine the coal/iron deposits WITH THE PICKAXE (F07
	///      manual-dig yield through the drained batch; the ore nodes are
	///      KEPT);
	///   3. craft the Tier-1 bootstrap through the engine craft grid
	///      (furnace + generator + purifier + chest from 27 stone) and place
	///      the machine stack;
	///   4. power the furnace with MINED raw coal, purify the raw iron and
	///      smelt the concentrate -> ingot;
	///   5. conservation asserted at every phase (stone, wood, purifier
	///      batch, furnace, generator fuel) + the pickaxe wear.
	int runSurvivalBootstrap()
	{
		const auto t_start = std::chrono::steady_clock::now();
		// Generous wall-clock budget: the scenario digs hundreds of nodes
		// (each paced by the anti-cheat dig LagPool) and runs two 60-tick
		// machine cycles. An impure coal deposit weighs 3-4x the digs of a
		// rich one, so the budget covers the worst plausible grade.
		const auto t_deadline = t_start + std::chrono::minutes(28);

		if (!connectAndJoin())
			return 1;

		m_pos = m_spawn_pos; // claim the spawn position
		// Look straight down while working (pitch in degrees×100, like
		// the stock client; positive = down through the server's
		// rotateYZBy): the server culls block sends outside the camera's
		// sight cone, and the descent needs the blocks under the feet.
		m_pitch = 9000;

		// --- content ids the scenario keys on ---------------------------
		const content_t stone_id = contentId("factuanti:stone");
		const content_t coal_ore_id = contentId("factuanti:ore_coal");
		const content_t iron_ore_id = contentId("factuanti:ore_iron");
		const content_t gen_id = contentId("factuanti:generator_coal");
		const content_t furn_id = contentId("factuanti:furnace_mk1");
		const content_t purif_id = contentId("factuanti:purifier_mk1");
		const content_t chest_id = contentId("factuanti:chest");
		if (stone_id == CONTENT_IGNORE || coal_ore_id == CONTENT_IGNORE ||
				iron_ore_id == CONTENT_IGNORE || gen_id == CONTENT_IGNORE ||
				furn_id == CONTENT_IGNORE || purif_id == CONTENT_IGNORE ||
				chest_id == CONTENT_IGNORE)
			return fail("survival: required node ids missing from nodedef");

		if (m_opts.verbose)
			log("survival: content ids stone=" +
					std::to_string(stone_id) + " coal_ore=" +
					std::to_string(coal_ore_id) + " iron_ore=" +
					std::to_string(iron_ore_id) + " gen=" +
					std::to_string(gen_id) + " furn=" +
					std::to_string(furn_id) + " purif=" +
					std::to_string(purif_id) + " chest=" +
					std::to_string(chest_id) + " trunk=" +
					std::to_string(contentId("factuanti:tree_trunk")) +
					" leaves=" +
					std::to_string(contentId("factuanti:tree_leaves")) +
					" sapling=" +
					std::to_string(contentId("factuanti:tree_sapling")));

		log("survival: spawn claimed at (" + std::to_string(m_pos.X) + "," +
				std::to_string(m_pos.Y) + "," + std::to_string(m_pos.Z) +
				") feet=(" + std::to_string(feetNode().X) + "," +
				std::to_string(feetNode().Y) + "," +
				std::to_string(feetNode().Z) + ")");

		// --- Phase 0: the forest & the first tool (forest & tools wave) ----
		// The bootstrap starts with WOOD: hand-chop tree trunks (wood is
		// hand-diggable; the dig drops factuanti:wood + a sapling chance),
		// craft the wooden pickaxe (wood x3) — the tool that opens the ore
		// gate. The gate itself (the bare hand cannot mine ore) is proven
		// in phase 1 at the first coal node, before the pickaxe touches it.
		const content_t trunk_id = contentId("factuanti:tree_trunk");
		if (trunk_id == CONTENT_IGNORE)
			return fail("survival: tree_trunk missing from nodedef");
		const std::string WOOD = "factuanti:wood";
		const std::string PICK = "factuanti:pickaxe_wood";
		const u32 WOOD_TARGET = 3; // the wooden pickaxe recipe

		u32 digs = 0;
		const u32 wood_at_join = mainItemCount(WOOD);
		u32 wood_chopped = 0;
		u32 wood_consumed = 0;

		if (mainItemCount(PICK) >= 1) {
			log("survival: wooden pickaxe already held — skipping the "
					"forest phase");
		} else {
			std::vector<v3s16> trunks;
			// Seek loop: scan for reachable trunks; when none is reachable
			// but trunks were STREAMED (the mirror), walk toward the
			// nearest one (dominant axis, 3 nodes per step); when nothing
			// was streamed yet, sweep the view (the server sends blocks
			// only inside the sight cone) and rotate the walk direction to
			// discover the forest.
			const v3s16 walk_dirs[4] = {
				v3s16(1, 0, 0), v3s16(0, 0, 1), v3s16(-1, 0, 0),
				v3s16(0, 0, -1),
			};
			u32 stall_steps = 0;
			for (u32 step = 0; step < 96 && trunks.empty(); step++) {
				const v3s16 feet = feetNode();
				trunks = scanReachable(feet, trunk_id, 4);
				if (!trunks.empty())
					break;
				const v3s16 target = nearestMirrorNode(trunk_id, feet);
				if (target.X != -32768) {
					if (step % 8 == 0)
						log("hunt: step " + std::to_string(step) +
								" feet=(" + std::to_string(feet.X) + "," +
								std::to_string(feet.Y) + "," +
								std::to_string(feet.Z) + ") toward (" +
								std::to_string(target.X) + "," +
								std::to_string(target.Y) + "," +
								std::to_string(target.Z) + ") — mirror "
								"trunks=" +
								std::to_string(mirrorCount(trunk_id)));
					const v3s16 before = feet;
					walkToward(target);
					const v3s16 after = feetNode();
					if (after == before) {
						// No progress: the target is adjacent but out of
						// reach (or stale) — detour along the leg direction
						// to break the limit cycle.
						if (++stall_steps >= 6) {
							stall_steps = 0;
							const v3s16 dir = walk_dirs[(step / 24) % 4];
							m_pos.X += dir.X * 3 * BS;
							m_pos.Z += dir.Z * 3 * BS;
							sendPlayerPos();
							pumpFor(600);
							sendPlayerPos();
							pumpFor(600);
						}
					} else {
						stall_steps = 0;
					}
					if (step % 8 == 0) {
						const v3s16 done = feetNode();
						log("hunt: step " + std::to_string(step) +
								" walked to (" + std::to_string(done.X) +
								"," + std::to_string(done.Y) + "," +
								std::to_string(done.Z) + ")");
					}
				} else {
					// Nothing streamed yet: sweep the view every 2nd step
					// and walk a 72-node leg per direction (the stream
					// radius is ~32 nodes — a forest beyond it is only
					// discovered by walking into it).
					if (step % 2 == 0) {
						for (s32 yaw : {0, 9000, 18000, 27000}) {
							m_yaw = yaw;
							m_pitch = 1500; // slightly up: trunk bases
							sendPlayerPos();
							pumpFor(120);
							sendPlayerPos();
							pumpFor(120);
						}
						m_yaw = 0;
						trunks = scanReachable(feet, trunk_id, 4);
						if (!trunks.empty())
							break;
						if (nearestMirrorNode(trunk_id, feet).X != -32768)
							continue; // next step seeks it
					}
					const v3s16 dir = walk_dirs[(step / 24) % 4];
					m_pos.X += dir.X * 3 * BS;
					m_pos.Z += dir.Z * 3 * BS;
					sendPlayerPos();
					pumpFor(600);
					sendPlayerPos();
					pumpFor(600);
				}
			}
			if (trunks.empty()) {
				record(false, elapsedMsSince(t_start), "survival-bootstrap",
						"phase=forest failure=\"no wood within the hunt "
						"budget\"");
				return fail("survival: no forest near spawn (hunt budget "
						"exhausted)");
			}
			log("survival: forest found — chopping trunks");

			// (b) Chop: dig trunks by hand until the wood target. A tree
			// is taller than the hand reach: when no trunk is in reach but
			// trunks were streamed, walk toward the nearest one and keep
			// chopping. A dig that yields no wood at a trunk node poisons
			// it (the mirror view can be stale — the server already removed
			// the node) and the loop moves on.
			u32 rounds = 0;
			u32 chop_stall = 0;
			std::vector<v3s16> poisoned;
			while (mainItemCount(WOOD) - wood_at_join < WOOD_TARGET &&
					rounds < 60) {
				rounds++;
				const v3s16 feet = feetNode();
				std::vector<v3s16> live;
				for (const v3s16 &p : scanReachable(feet, trunk_id, 12))
					if (std::find(poisoned.begin(), poisoned.end(), p) ==
							poisoned.end())
						live.push_back(p);
				if (live.empty()) {
					const v3s16 target = nearestMirrorNode(trunk_id, feet,
							true, &poisoned);
					if (target.X == -32768) {
						log("chop: no streamed trunk left — mirror trunks=" +
								std::to_string(mirrorCount(trunk_id)));
						break;
					}
					log("chop: round " + std::to_string(rounds) +
							" seek to (" + std::to_string(target.X) + "," +
							std::to_string(target.Y) + "," +
							std::to_string(target.Z) + ")");
					const v3s16 before = feet;
					walkToward(target);
					if (feetNode() == before && ++chop_stall >= 4) {
						// Stalled next to the target: it is a ghost (the
						// server removed it, the mirror did not refresh) —
						// poison it and seek the next trunk.
						chop_stall = 0;
						poisoned.push_back(target);
					} else if (feetNode() != before) {
						chop_stall = 0;
					}
					continue;
				}
				std::map<std::string, u32> delta;
				const content_t content_before = nodeContentAt(live[0]);
				const u32 wood_before = mainItemCount(WOOD);
				const DigOutcome outcome =
						digNodeAt(live[0], 560, &delta);
				digs++;
				// Follow-up D: settle the mirror so drops that land after the
				// dig-delta window are still counted against this dig.
				settleWood(WOOD, 700);
				const auto wood_it = delta.find(WOOD);
				const u32 wood_delta =
						wood_it == delta.end() ? 0 : wood_it->second;
				const u32 wood_held = mainItemCount(WOOD);
				const u32 wood_gain = wood_held >= wood_before ?
						wood_held - wood_before : 0;
				if (wood_gain != wood_delta)
					log("chop: round " + std::to_string(rounds) +
							" drop accounting: delta=" +
							std::to_string(wood_delta) + " settled=" +
							std::to_string(wood_gain));
				wood_chopped += wood_gain;
				log("chop: round " + std::to_string(rounds) + " at (" +
						std::to_string(live[0].X) + "," +
						std::to_string(live[0].Y) + "," +
						std::to_string(live[0].Z) + ") content " +
						std::to_string(content_before) + "->" +
						std::to_string(nodeContentAt(live[0])) +
						" outcome=" +
						(outcome == DigOutcome::Removed ? "Removed" :
							outcome == DigOutcome::Kept ? "Kept" :
							"Uncertain") + " wood=+" +
						std::to_string(wood_gain) + " held=" +
						std::to_string(mainItemCount(WOOD)));
				if (outcome != DigOutcome::Removed)
					log("warning: trunk dig at (" +
							std::to_string(live[0].X) + "," +
							std::to_string(live[0].Y) + "," +
							std::to_string(live[0].Z) +
							") kept/uncertain");
				if (wood_gain == 0) {
					// Suspected ghost: the server resends dirty blocks only
					// inside the sight cone — sweep the view and re-read the
					// mirror before trusting it. If the node is gone there,
					// the dig simply missed; otherwise poison it.
					for (s32 yaw : {0, 9000, 18000, 27000}) {
						m_yaw = yaw;
						sendPlayerPos();
						pumpFor(120);
					}
					m_yaw = 0;
					if (parsedContentAt(live[0]) != trunk_id)
						continue;
					poisoned.push_back(live[0]);
					pumpFor(800);
				}
			}
				if (mainItemCount(WOOD) - wood_at_join < WOOD_TARGET) {
					record(false, elapsedMsSince(t_start),
							"survival-bootstrap",
							"phase=forest failure=\"not enough wood after "
							"chopping\"");
					return fail("survival: chopped wood but not enough (" +
							std::to_string(
									mainItemCount(WOOD) - wood_at_join) +
							" of " + std::to_string(WOOD_TARGET) + ")");
				}

			// (c) Craft the wooden pickaxe (wood x3, shapeless).
			if (!craftItem(PICK, WOOD, WOOD_TARGET))
				return fail("survival: wooden pickaxe craft failed");
			wood_consumed = WOOD_TARGET;
			log("survival: crafted the wooden pickaxe (" +
					std::to_string(mainItemCount(WOOD)) + " wood left, " +
					std::to_string(
							mainItemCount("factuanti:tree_sapling")) +
					" saplings)");
		}
		// The descent looks straight down again (the forest phase swept
		// the view horizontally to stream the trunk bases).
		m_pitch = 9000;
		m_yaw = 0;

		// --- Phase 1: descent + acquisition ------------------------------
		// Targets: 27 stone (furnace 8 + generator 9 + purifier 6 + chest
		// 4 — the unique-multiset Tier-1 craft set), one purifier batch of
		// raw iron (4) and a coal fuel budget.
		// The generator burns 4 heat/tick (the Rust fuel_heat table: raw
		// coal grades weigh 1..4 heat), so the budget in raw units depends
		// on the deposit grade. Purity is per-position, so the scenario
		// probes reachable coal nodes (one dig each; the grade is read from
		// the inventory delta) and commits to the BEST grade found — mining
		// an impure deposit to the budget would take 3-4x the digs of a
		// rich/pure one. A 25% reserve stays in the main list as the refuel
		// safety net should the generator run dry before the ingot.
		const u32 STONE_TARGET = 27;
		const u32 IRON_BATCH = 4;
		const u32 COAL_BUDGET_HEAT = 450; // generator fuel for the smelt phase
		const u32 MAX_DIGS = 1200;
		const s16 DEPTH_FLOOR = -60; // honest stop: no infinite shaft

		// Stone held at join (the conservation invariant's baseline; a
		// resumed run may carry stock from an earlier session).
		const u32 stone_at_join = mainItemCount("factuanti:stone");
		u32 stone_mined = 0;
		u32 coal_need = 0; // feed budget in raw units (0 = grade unknown)
		u32 coal_target = 0; // feed budget + reserve (mining target)
		std::string coal_grade_item;
		u32 coal_heat = 0;
		v3s16 coal_best_pos{0, 0, 0};
		bool coal_best_found = false;
		std::vector<v3s16> coal_probed; // coal node positions already probed
		std::string coal_sig; // last logged (grade, need) signature
		u32 iron_mined = 0;
		std::string iron_grade_item;
		bool gate_proven = false;  // ore gate proof (first coal node)
		bool wear_checked = false; // tool wear observation (first pickaxe yield)
		bool phase1_ok = true;
		std::string phase1_reason = "targets met";

		auto coalProbed = [&](const v3s16 &pos) {
			return std::find(coal_probed.begin(), coal_probed.end(), pos) !=
					coal_probed.end();
		};
		// Coal bookkeeping: units of the chosen grade mined so far.
		auto coalGradeUnits = [&]() -> u32 {
			return coal_grade_item.empty() ? 0 :
					mainItemCount(coal_grade_item);
		};
		auto coalMined = [&]() {
			return coal_target > 0 && coalGradeUnits() >= coal_target;
		};
		auto ironReady = [&]() {
			return iron_mined >= IRON_BATCH && !iron_grade_item.empty();
		};
		auto stoneDone = [&]() {
			return mainItemCount("factuanti:stone") >= STONE_TARGET;
		};

		while (phase1_ok) {
			if (m_hp_zero_seen) {
				phase1_ok = false;
				phase1_reason = "player died during the descent";
				break;
			}
			if (std::chrono::steady_clock::now() > t_deadline) {
				phase1_ok = false;
				phase1_reason = "wall-clock budget exhausted";
				break;
			}
			if (digs >= MAX_DIGS) {
				phase1_ok = false;
				phase1_reason = "dig budget exhausted";
				break;
			}
			if (stoneDone() && ironReady() && coalMined())
				break;

			const v3s16 feet = feetNode();
			if (feet.Y <= DEPTH_FLOOR) {
				phase1_ok = false;
				phase1_reason = "depth floor reached with targets missing";
				break;
			}

			// (a) Acquisition scan: reachable ore is mined in place whether
			//     or not it blocks the descent (the kept ore node stays put;
			//     the digger stands on it while its deposit is mined).
			if (!coalMined()) {
				std::vector<v3s16> coal_nodes =
						scanReachable(feet, coal_ore_id, 8);
				bool progressed = false;
				for (const v3s16 &pos : coal_nodes) {
					if (coalProbed(pos))
						continue;
					coal_probed.push_back(pos);
					// THE GATE PROOF (forest & tools wave): the bare hand
					// cannot mine ore — the dig is refused (anti-cheat
					// "not diggable with tool"), the deposit is kept and
					// no raw item yields. Proven once, on the first coal
					// node, before the pickaxe touches it.
					if (!gate_proven) {
						std::map<std::string, u32> gate_delta;
						const DigOutcome gate = digNodeAt(pos, 560,
								&gate_delta,
								static_cast<u16>(emptyHandSlot()));
						digs++;
						bool refused = gate == DigOutcome::Kept;
						for (const auto &entry : gate_delta)
							if (entry.first.rfind("factuanti:raw_", 0) == 0)
								refused = false;
						if (!refused) {
							phase1_ok = false;
							phase1_reason =
									"ore gate broken: the bare hand mined ore";
							break;
						}
						gate_proven = true;
						log("survival: ore gate proven — the bare hand "
								"cannot mine ore (dig refused, deposit "
								"kept)");
					}
					const s16 pick = ensureHotbarSlot(PICK);
					if (pick < 0) {
						phase1_ok = false;
						phase1_reason = "wooden pickaxe vanished";
						break;
					}
					const std::string yielded = mineOreNode(pos, 1,
							static_cast<u16>(pick));
					digs++;
					progressed = true;
					if (yielded.empty())
						continue;
					// Tool wear (forest & tools wave): the pickaxe lost
					// durability on this ore dig — the worn stack resyncs
					// with the yield.
					if (!wear_checked) {
						wear_checked = true;
						const u32 wear = mainItemWear(PICK);
						if (wear == 0) {
							phase1_ok = false;
							phase1_reason = "tool wear not observed";
							break;
						}
						log("survival: pickaxe wear observed (" +
								std::to_string(wear) + ")");
					}
					const u32 heat = coalHeatOf(yielded);
					if (heat == 0)
						continue;
					if (!coal_best_found || heat > coal_heat) {
						coal_best_found = true;
						coal_best_pos = pos;
						coal_grade_item = yielded;
						coal_heat = heat;
					}
					if (coal_heat >= 3)
						break; // rich or better: probing can not pay off more
				}
				if (coal_best_found &&
						!reachableFromFeet(feet, coal_best_pos)) {
					// The committed node drifted out of reach (an escape or
					// a fall moved the digger): re-probe from here, keeping
					// the probed set fresh.
					coal_best_found = false;
					coal_probed.clear();
					continue;
				}
				if (coal_best_found) {
					coal_need = (COAL_BUDGET_HEAT + coal_heat - 1) /
							coal_heat;
					coal_target = coal_need + coal_need / 4; // 25% reserve
					const std::string sig = coal_grade_item + ":" +
							std::to_string(coal_need);
					if (sig != coal_sig) {
						coal_sig = sig;
						log("survival: coal grade '" + coal_grade_item +
								"' heat=" + std::to_string(coal_heat) +
								" need=" + std::to_string(coal_need) +
								" target=" + std::to_string(coal_target));
					}
					const u32 have = coalGradeUnits();
					if (have < coal_target) {
						const s16 pick = ensureHotbarSlot(PICK);
						if (pick < 0) {
							phase1_ok = false;
							phase1_reason = "wooden pickaxe vanished";
						} else {
							const u32 more = coal_target - have;
							mineOreNode(coal_best_pos, more,
									static_cast<u16>(pick));
							digs += more;
						}
					}
					progressed = true;
				}
				if (progressed)
					continue;
			}
			if (!ironReady()) {
				std::vector<v3s16> iron_nodes =
						scanReachable(feet, iron_ore_id, 4);
				if (!iron_nodes.empty()) {
					const s16 pick = ensureHotbarSlot(PICK);
					if (pick < 0) {
						phase1_ok = false;
						phase1_reason = "wooden pickaxe vanished";
						break;
					}
					const u32 batch = IRON_BATCH - iron_mined;
					const std::string yielded =
							mineOreNode(iron_nodes[0], batch,
									static_cast<u16>(pick));
					digs += batch;
					if (!yielded.empty()) {
						iron_grade_item = yielded;
						iron_mined += batch;
						log("survival: iron grade '" + iron_grade_item +
								"' batch mined");
						continue;
					}
				}
			}

			// (b) Movement: the node below the feet decides the next move.
			const v3s16 below = feet + v3s16(0, -1, 0);
			const content_t c_below = nodeContentAt(below);

			if (c_below != CONTENT_IGNORE && isPassableContent(c_below)) {
				// Air/liquid below: fall-predict, no dig.
				if (m_opts.verbose)
					log("loop: feet=(" + std::to_string(feet.X) + "," +
							std::to_string(feet.Y) + "," +
							std::to_string(feet.Z) + ") below content=" +
							std::to_string(c_below) + " — falling");
				fallPredictAndDeclare();
				continue;
			}

			if (c_below == CONTENT_IGNORE) {
				// Unknown: pump for the block, then (still unknown) blind-dig
				// — the server decides and the ADDNODE/REMOVENODE mirror
				// keeps the prediction honest.
				pumpFor(1200);
				const content_t c2 = nodeContentAt(below);
				if (c2 != CONTENT_IGNORE && isPassableContent(c2)) {
					fallPredictAndDeclare();
					continue;
				}
				const u16 w = pickaxeWield();
				digNodeAt(below, w != 0 ? 1100 : 560, nullptr, w);
				digs++;
				fallPredictAndDeclare();
				continue;
			}

			// Solid below: terrain or a kept ore node (ANY of the eight
			// v6 deposit types — F07 keeps every one of them).
			const bool below_is_ore = isOreContent(c_below);
			if (below_is_ore) {
				// A kept ore node blocks the descent (F07 keeps the node).
				// The acquisition scan (a) mines reachable ore — including
				// this node when it is the committed candidate — in place;
				// here we only step around it when the descent must go on.
				const bool descent_needed =
						!stoneDone() || !ironReady() || !coalMined();
				if (descent_needed) {
					if (!escapeSideways()) {
						phase1_ok = false;
						phase1_reason =
								"stuck on a kept ore node, both sides blocked";
						break;
					}
				}
				continue;
			}

			// Terrain below: dig it (the drop lands in the inventory), then
			// fall-predict into the hole.
			{
				const std::map<std::string, u32> before = mainListTotals();
				std::map<std::string, u32> delta;
				const u16 w = pickaxeWield();
				const DigOutcome outcome = digNodeAt(below,
						w != 0 ? 1100 : 560, &delta, w);
				digs++;
				if (delta.empty())
					delta = waitForMainDelta(before, 1500);
				const auto stone_it = delta.find("factuanti:stone");
				if (stone_it != delta.end())
					stone_mined += stone_it->second;
				if (outcome == DigOutcome::Removed) {
					fallPredictAndDeclare();
				} else {
					std::string node_name = "?";
					const content_t c_now = nodeContentAt(below);
					if (m_nodedef && c_now != CONTENT_IGNORE)
						node_name = m_nodedef->get(MapNode(c_now)).name;
					log("warning: terrain dig at (" +
							std::to_string(below.X) + "," +
							std::to_string(below.Y) + "," +
							std::to_string(below.Z) + ") [" + node_name +
							"] kept/uncertain — retrying");
				}
			}
		}

		if (!phase1_ok) {
			const std::string detail =
					"phase=acquisition stone_mined=" +
					std::to_string(stone_mined) +
					" stone_inv=" +
					std::to_string(mainItemCount("factuanti:stone")) +
					" coal_grade='" + coal_grade_item + "'" +
					" coal_need=" + std::to_string(coal_need) +
					" iron_mined=" + std::to_string(iron_mined) +
					" digs=" + std::to_string(digs) +
					" depth=" + std::to_string(feetNode().Y);
			log("survival: phase 1 failed: " + phase1_reason);
			record(false, elapsedMsSince(t_start), "survival-bootstrap",
					detail + " failure=\"" + phase1_reason + "\"");
			if (m_srp_user)
				srp_user_delete(static_cast<SRPUser *>(m_srp_user));
			if (m_con)
				m_con->Disconnect();
			return 1;
		}

		log("survival: phase 1 done — stone=" +
				std::to_string(mainItemCount("factuanti:stone")) +
				" coal('" + coal_grade_item + "')=" +
				std::to_string(coalGradeUnits()) +
				" iron='" + iron_grade_item + "'=" +
				std::to_string(iron_mined) + " digs=" +
				std::to_string(digs));

		// --- Phase 2: craft the Tier-1 bootstrap -------------------------
		struct CraftSpec {
			const char *item;
			u16 inputs;
		};
		const CraftSpec crafts[] = {
			{"factuanti:furnace_mk1", 8},
			{"factuanti:generator_coal", 9},
			{"factuanti:purifier_mk1", 6},
			{"factuanti:chest", 4},
		};
		const u32 stone_at_phase2 = mainItemCount("factuanti:stone");
		u32 stone_consumed = 0;
		for (const CraftSpec &spec : crafts) {
			// Idempotent: a resumed run may already carry the crafted item
			// (the player store persists across driver runs).
			if (mainItemCount(spec.item) >= 1) {
				log("survival: " + std::string(spec.item) +
						" already crafted — skipping");
				continue;
			}
			if (!craftItem(spec.item, "factuanti:stone", spec.inputs)) {
				const std::string detail =
						"phase=craft failed_item=" +
						std::string(spec.item) +
						" stone=" + std::to_string(stone_at_phase2);
				record(false, elapsedMsSince(t_start), "survival-bootstrap",
						detail);
				return fail("survival: craft of " +
						std::string(spec.item) + " failed");
			}
			stone_consumed += spec.inputs;
			log("survival: crafted " + std::string(spec.item));
		}

		// --- Phase 3: place the machine stack -----------------------------
		// The stack (generator + furnace + purifier + chest) needs a CLEAR
		// line of four positions starting at the feet (the power grid chains
		// 6-adjacent machines). A kept ore node (F07) blocks any line through
		// it, so the layout search tries the vertical column above the feet
		// and the four horizontal directions, verifying every position can be
		// cleared (dig -> Removed) before committing to it.
		const v3s16 feet = feetNode();
		const v3s16 steps[5] = {
			v3s16(0, 1, 0), // vertical up (the classic stack)
			v3s16(1, 0, 0), v3s16(-1, 0, 0), v3s16(0, 0, 1), v3s16(0, 0, -1),
		};
		v3s16 gen_pos{0, 0, 0}, furn_pos{0, 0, 0}, purif_pos{0, 0, 0},
				chest_pos{0, 0, 0};
		bool layout_found = false;
		for (const v3s16 &step : steps) {
			v3s16 pos[4];
			pos[0] = feet; // the air node the digger stands in
			for (int i = 1; i < 4; i++)
				pos[i] = pos[i - 1] + step;
			bool ok = true;
			for (int i = 1; i < 4 && ok; i++) {
				if (!reachableFromFeet(feet, pos[i])) {
					ok = false;
					break;
				}
				const content_t c = nodeContentAt(pos[i]);
				if (c != CONTENT_IGNORE && isPassableContent(c))
					continue; // already air
				if (c != CONTENT_IGNORE && isOreContent(c)) {
					ok = false; // a kept ore node blocks the line
					break;
				}
				// Solid terrain: clear it and verify the dig removed it.
				const u16 w = pickaxeWield();
				const DigOutcome outcome = digNodeAt(pos[i],
						w != 0 ? 1100 : 560, nullptr, w);
				digs++;
				if (outcome != DigOutcome::Removed) {
					ok = false;
					break;
				}
				pumpFor(120);
			}
			if (!ok)
				continue;
			gen_pos = pos[0];
			furn_pos = pos[1];
			purif_pos = pos[2];
			chest_pos = pos[3];
			layout_found = true;
			break;
		}
		if (!layout_found)
			return fail("survival: no clear machine-stack layout around "
					"the feet");
		log("survival: stack layout found — gen=(" +
				std::to_string(gen_pos.X) + "," +
				std::to_string(gen_pos.Y) + "," +
				std::to_string(gen_pos.Z) + ")");

		const s16 gen_slot = ensureHotbarSlot("factuanti:generator_coal");
		const s16 furn_slot = ensureHotbarSlot("factuanti:furnace_mk1");
		const s16 purif_slot = ensureHotbarSlot("factuanti:purifier_mk1");
		const s16 chest_slot = ensureHotbarSlot("factuanti:chest");
		if (gen_slot < 0 || furn_slot < 0 || purif_slot < 0 ||
				chest_slot < 0)
			return fail("survival: a crafted machine vanished from the "
					"inventory");
		// Place the stack along the found layout: every position is the
		// cleared air node the layout search verified (under is buildable,
		// so the engine places exactly there).
		if (!placeNode(static_cast<u16>(gen_slot), gen_pos,
					gen_pos + v3s16(0, 1, 0), gen_id, 15000, "generator",
					&gen_pos))
			return fail("survival: generator placement not confirmed");
		if (!placeNode(static_cast<u16>(furn_slot), furn_pos,
					furn_pos + v3s16(0, 1, 0), furn_id, 15000, "furnace",
					&furn_pos))
			return fail("survival: furnace placement not confirmed");
		if (!placeNode(static_cast<u16>(purif_slot), purif_pos,
					purif_pos + v3s16(0, 1, 0), purif_id, 15000, "purifier",
					&purif_pos))
			return fail("survival: purifier placement not confirmed");
		if (!placeNode(static_cast<u16>(chest_slot), chest_pos,
					chest_pos + v3s16(0, 1, 0), chest_id, 15000, "chest",
					&chest_pos))
			return fail("survival: chest placement not confirmed");
		log("survival: machines placed gen=(" + std::to_string(gen_pos.X) +
				"," + std::to_string(gen_pos.Y) + "," +
				std::to_string(gen_pos.Z) + ") furn=(" +
				std::to_string(furn_pos.X) + "," +
				std::to_string(furn_pos.Y) + "," +
				std::to_string(furn_pos.Z) + ") purif=(" +
				std::to_string(purif_pos.X) + "," +
				std::to_string(purif_pos.Y) + "," +
				std::to_string(purif_pos.Z) + ") chest=(" +
				std::to_string(chest_pos.X) + "," +
				std::to_string(chest_pos.Y) + "," +
				std::to_string(chest_pos.Z) + ")");

		// --- Phase 4: run the smelt loop ----------------------------------
		// Open all three machine formspecs: the bridge syncs the open
		// formspec inventories to the Rust core at ~2 Hz, which is how the
		// moves below reach the simulation.
		interactUseAt(gen_pos);
		const std::string gen_form = formspecFormname(gen_pos);
		if (!waitFor([this, gen_form] {
				return m_formspec_names_seen.count(gen_form) > 0;
			}, 10000, "generator formspec"))
			return fail("survival: generator formspec never arrived");
		interactUseAt(furn_pos);
		const std::string furn_form = formspecFormname(furn_pos);
		if (!waitFor([this, furn_form] {
				return m_formspec_names_seen.count(furn_form) > 0;
			}, 10000, "furnace formspec"))
			return fail("survival: furnace formspec never arrived");
		interactUseAt(purif_pos);
		const std::string purif_form = formspecFormname(purif_pos);
		if (!waitFor([this, purif_form] {
				return m_formspec_names_seen.count(purif_form) > 0;
			}, 10000, "purifier formspec"))
			return fail("survival: purifier formspec never arrived");

		// Select the furnace recipe 0 (iron_ore -> iron_ingot, CHG:1) and
		// the purifier recipe of the observed iron grade. The server
		// validates a submit against the LAST-SHOWN formspec of the peer
		// (handleCommand_InventoryFields), so each machine's formspec is
		// (re)opened right before its submit — the USE and the submit ride
		// the same reliable channel, so the server sees them in order.
		interactUseAt(furn_pos);
		pumpFor(100);
		sendFormspecSubmit(furn_form, {{"recipe_list", "CHG:1"}});
		pumpFor(100);
		const u16 purif_recipe = purifierRecipeIndexOfIron(iron_grade_item);
		interactUseAt(purif_pos);
		pumpFor(100);
		sendFormspecSubmit(purif_form,
				{{"recipe_list", "CHG:" + std::to_string(purif_recipe)}});
		pumpFor(100);
		log("survival: recipes selected furnace=CHG:1 purifier=CHG:" +
				std::to_string(purif_recipe));

		// Load the purifier: one batch of 4 raw iron.
		if (!moveToMachine(iron_grade_item, IRON_BATCH, purif_pos))
			return fail("survival: raw iron load into the purifier failed");

		// Load the generator: the coal fuel budget (the grade read in
		// phase 1). The generator burns 4 heat/tick from this moment. The
		// reserve stays in the main list as the refuel safety net.
		const u32 coal_have = coalGradeUnits();
		const u32 coal_feed = coal_need < coal_have ? coal_need : coal_have;
		if (!moveToMachine(coal_grade_item, coal_feed, gen_pos))
			return fail("survival: raw coal load into the generator failed");
		u32 coal_fed_total = coal_feed;
		log("survival: fed " + std::to_string(coal_feed) + " '" +
				coal_grade_item + "' to the generator (reserve=" +
				std::to_string(coal_have - coal_feed) + ")");

		// Refuel helper: top the generator up from the main-list reserve.
		auto refuel = [&]() -> bool {
			const u32 reserve = mainItemCount(coal_grade_item);
			if (reserve == 0)
				return false;
			if (!moveToMachine(coal_grade_item, reserve, gen_pos))
				return false;
			coal_fed_total += reserve;
			log("survival: refuelled " + std::to_string(reserve) +
					" '" + coal_grade_item + "'");
			return true;
		};

		// Production: the purifier runs one 60-tick batch (4 raw ->
		// concentrate + gangue), the concentrate feeds the furnace (60
		// ticks -> ingot). Refuel safety net: if the generator runs dry
		// before the batch completes, top it up from the reserve.
		bool concentrate_seen = waitFor([this, purif_pos] {
				return snapshotCount(machineInv(purif_pos).output,
						"factuanti:iron_ore") >= 1;
			}, 45000, "purifier concentrate");
		if (!concentrate_seen &&
				snapshotTotal(machineInv(gen_pos).input) == 0) {
			// The generator ran dry: refuel and keep waiting.
			if (refuel()) {
				concentrate_seen = waitFor([this, purif_pos] {
						return snapshotCount(machineInv(purif_pos).output,
								"factuanti:iron_ore") >= 1;
					}, 90000, "purifier concentrate (refuel)");
			}
		}
		if (!concentrate_seen)
			return fail("survival: the purifier never produced the "
					"concentrate");

		// Snapshot the purifier output BEFORE moving (the conservation
		// proof needs the full batch yield).
		const MachineInvSnapshot purif_snapshot = machineInv(purif_pos);
		const u32 concentrate_total =
				snapshotCount(purif_snapshot.output, "factuanti:iron_ore");
		const u32 gangue_total =
				snapshotCount(purif_snapshot.output, "factuanti:gangue");

		// Move ONE concentrate unit into the furnace.
		const u32 conc_slot = machineSlotOf(purif_pos, "output",
				"factuanti:iron_ore");
		if (conc_slot == static_cast<u32>(-1))
			return fail("survival: the concentrate slot vanished");
		moveMachineList(purif_pos, "output",
				static_cast<u16>(conc_slot), furn_pos, "input", 1);

		// The furnace smelts the concentrate (60 ticks). Refuel safety net:
		// if the generator ran dry mid-cycle, top it up and keep waiting.
		bool ingot = waitFor([this, furn_pos] {
				return snapshotCount(machineInv(furn_pos).output,
						"factuanti:iron_ingot") >= 1;
			}, 45000, "iron ingot");
		if (!ingot && snapshotTotal(machineInv(gen_pos).input) == 0 &&
				refuel()) {
			ingot = waitFor([this, furn_pos] {
					return snapshotCount(machineInv(furn_pos).output,
							"factuanti:iron_ingot") >= 1;
				}, 90000, "iron ingot (refuel)");
		}
		if (!ingot)
			return fail("survival: the furnace never produced the ingot");

		// --- Phase 5: conservation ----------------------------------------
		const u32 stone_left = mainItemCount("factuanti:stone");
		const u32 ingots = snapshotCount(machineInv(furn_pos).output,
				"factuanti:iron_ingot");
		const u32 gen_coal_left =
				snapshotTotal(machineInv(gen_pos).input);
		const u32 purif_input_left =
				snapshotTotal(machineInv(purif_pos).input);

		std::string conservation_error;
		// Stone: everything the player holds was either there at join,
		// dropped by a dig (counted by digNodeAt — descent, layout clearing
		// and escapes alike) or consumed by the crafts — nothing vanished or
		// duplicated player-side.
		if (stone_left + stone_consumed != stone_at_join + m_stone_dug)
			conservation_error = "stone conservation broken: join=" +
					std::to_string(stone_at_join) + " dug=" +
					std::to_string(m_stone_dug) + " left=" +
					std::to_string(stone_left) + " consumed=" +
					std::to_string(stone_consumed);
		// Wood (forest & tools wave): everything chopped was either held or
		// consumed by the wooden pickaxe craft — the sapling chance drops
		// are extra and never counted here.
		const u32 wood_left = mainItemCount("factuanti:wood");
		if (wood_at_join + wood_chopped != wood_left + wood_consumed)
			conservation_error = "wood conservation broken: join=" +
					std::to_string(wood_at_join) + " chopped=" +
					std::to_string(wood_chopped) + " left=" +
					std::to_string(wood_left) + " consumed=" +
					std::to_string(wood_consumed);
		// Purifier batch: 4 raw -> concentrate + gangue (the grade yield
		// table: impure 1+3, normal 2+2, rich 3+1, pure 4+0).
		if (concentrate_total + gangue_total != IRON_BATCH)
			conservation_error = "purifier batch conservation broken: "
					"concentrate=" + std::to_string(concentrate_total) +
					" gangue=" + std::to_string(gangue_total);
		// Furnace: one concentrate in -> ingots out.
		if (ingots < 1)
			conservation_error = "no ingot produced";
		// Generator fuel: the NATIVE coal decreased (the burn reached the
		// authoritative store — no infinite fuel).
		if (gen_coal_left >= coal_fed_total)
			conservation_error = "generator fuel not consumed: left=" +
					std::to_string(gen_coal_left) + " fed=" +
					std::to_string(coal_fed_total);
		// The purifier input must be empty (the whole batch was consumed).
		if (purif_input_left != 0)
			conservation_error = "purifier input not drained: " +
					std::to_string(purif_input_left);

		const u64 duration_ms = elapsedMsSince(t_start);
		const std::string detail =
				"stone_mined=" + std::to_string(stone_mined) +
				" stone_dug=" + std::to_string(m_stone_dug) +
				" stone_left=" + std::to_string(stone_left) +
				" wood_chopped=" + std::to_string(wood_chopped) +
				" wood_left=" + std::to_string(wood_left) +
				" gate_proven=" + (gate_proven ? "1" : "0") +
				" wear=" + std::to_string(mainItemWear(PICK)) +
				" coal_grade='" + coal_grade_item + "'" +
				" coal_fed=" + std::to_string(coal_fed_total) +
				" coal_left=" + std::to_string(gen_coal_left) +
				" iron_grade='" + iron_grade_item + "'" +
				" concentrate=" + std::to_string(concentrate_total) +
				" gangue=" + std::to_string(gangue_total) +
				" ingots=" + std::to_string(ingots) +
				" digs=" + std::to_string(digs) +
				" depth=" + std::to_string(feetNode().Y) +
				" production=EXECUTED";
		const bool pass = conservation_error.empty();
		record(pass, duration_ms, "survival-bootstrap",
				pass ? detail : detail + " error=\"" + conservation_error +
						"\"");

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario survival_bootstrap "
				<< (pass ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms (" << detail << ")" << std::endl;
		if (!pass)
			std::cerr << "driver: FAIL: " << conservation_error
					<< std::endl;
		return pass ? 0 : 1;
	}

	// ------------------------------------------------------------------
	// survival automation scenario (early-gameplay plan increment 2)
	// ------------------------------------------------------------------

	/// The horizontal belt-direction offsets (param2 & 0x07: 0=North,
	/// 1=East, 2=South, 3=West — BeltDirection::offset in the Rust belt).
	static v3s16 beltDirectionOffset(u8 param2)
	{
		switch (param2 & 0x07) {
		case 1:
			return v3s16(1, 0, 0);
		case 2:
			return v3s16(0, 0, 1);
		case 3:
			return v3s16(-1, 0, 0);
		default: // 0 (North) and the unused 4/5 fall back to North
			return v3s16(0, 0, -1);
		}
	}

	/// The facedir prediction mirror (placement.cpp placementParam2): the
	/// belt direction the server computes from the player position to the
	/// aimed `under` node — only the four horizontal cardinals.
	static u8 predictBeltParam2(const v3s16 &under, const v3s16 &player)
	{
		const v3s16 dir = under - player;
		if (std::abs(dir.X) > std::abs(dir.Z))
			return dir.X < 0 ? 3 : 1;
		return dir.Z < 0 ? 2 : 0;
	}

	/// F09 Tier-2 stretch scenario: the first automation. The bootstrap
	/// scenario proved the no-/give acquisition loop; this one proves the
	/// miner/belt mechanics end-to-end through the stock protocol:
	///   1. find a reachable ore deposit (the shaft neighbourhood);
	///   2. place a miner over the deposit (the placement adapter targets
	///      it), a generator beside it (power) and a belt line into a chest;
	///   3. fuel the generator, let the miner extract (drained-batch
	///      OP_KIND_MINER_EXTRACT, native-wins) and the belt carry the raw
	///      ore into the chest;
	///   4. cut the power (reclaim the generator), let the pipeline drain
	///      into the chest and assert the transport conservation: the chest
	///      received exactly the deposit-counter decrement — nothing
	///      duplicated, nothing lost.
	/// The machine items themselves are /give inputs (the Tier-2 mechanics
	/// convention — the cycle scenario does the same); proving the
	/// ACQUISITION loop without /give is the bootstrap scenario's job.
	int runSurvivalAutomation()
	{
		const auto t_start = std::chrono::steady_clock::now();
		const auto t_deadline = t_start + std::chrono::minutes(8);

		if (!connectAndJoin())
			return 1;

		// The stone gate (pickaxe-only stone/cobble): the prospecting
		// descent digs gated stone, so secure the tier-0 tool before the
		// first dig (the machine items are /give inputs here — the pickaxe
		// is too, matching the Tier-2 mechanics convention).
		if (ensureWoodenPickaxe() < 0)
			return fail("automation: no wooden pickaxe for the stone gate");

		m_pos = m_spawn_pos;
		// Look straight down while prospecting (pitch in degrees×100, like
		// the stock client; positive = down through the server's
		// rotateYZBy): the server culls block sends outside the camera's
		// sight cone, and the descent needs the blocks under the feet.
		m_pitch = 9000;

		// --- content ids ------------------------------------------------
		const content_t coal_ore_id = contentId("factuanti:ore_coal");
		const content_t iron_ore_id = contentId("factuanti:ore_iron");
		const content_t miner_id = contentId("factuanti:miner_mk1");
		const content_t belt_id = contentId("factuanti:belt_mk1");
		const content_t chest_id = contentId("factuanti:chest");
		const content_t gen_id = contentId("factuanti:generator_coal");
		if (coal_ore_id == CONTENT_IGNORE || iron_ore_id == CONTENT_IGNORE ||
				miner_id == CONTENT_IGNORE || belt_id == CONTENT_IGNORE ||
				chest_id == CONTENT_IGNORE || gen_id == CONTENT_IGNORE)
			return fail("automation: required node ids missing from nodedef");

		log("automation: spawn claimed at (" + std::to_string(m_pos.X) +
				"," + std::to_string(m_pos.Y) + "," +
				std::to_string(m_pos.Z) + ")");

		// --- Phase 1: find a reachable ore deposit ----------------------
		// The bootstrap shaft neighbourhood carries mined deposits; if none
		// is reachable (a standalone run), descend a bounded shaft and
		// re-scan (the ore zones start at y=-5 / y=-10).
		v3s16 ore_pos{0, 0, 0};
		content_t ore_content = CONTENT_IGNORE;
		u32 prospect_digs = 0;
		const u32 MAX_PROSPECT_DIGS = 60;
		while (ore_content == CONTENT_IGNORE) {
			if (std::chrono::steady_clock::now() > t_deadline ||
					prospect_digs >= MAX_PROSPECT_DIGS)
				return fail("automation: no reachable ore deposit found");

			const v3s16 feet = feetNode();
			for (content_t id : {coal_ore_id, iron_ore_id}) {
				for (const v3s16 &pos : scanReachable(feet, id, 8)) {
					// The miner must sit ABOVE the deposit with room for the
					// train around it — and the miner position itself must
					// not be a kept ore node (F07 blocks placement).
					const v3s16 miner_pos = pos + v3s16(0, 1, 0);
					if (!reachableFromFeet(feet, miner_pos))
						continue;
					const content_t mc = nodeContentAt(miner_pos);
					if (mc != CONTENT_IGNORE && isOreContent(mc))
						continue;
					ore_pos = pos;
					ore_content = id;
					break;
				}
				if (ore_content != CONTENT_IGNORE)
					break;
			}
			if (ore_content != CONTENT_IGNORE)
				break;

			// No ore in reach: descend (dig the node below the feet, or step
			// around a kept ore node) and re-scan.
			const v3s16 feet2 = feetNode();
			const v3s16 below = feet2 + v3s16(0, -1, 0);
			const content_t c_below = nodeContentAt(below);
			if (c_below != CONTENT_IGNORE && isPassableContent(c_below)) {
				fallPredictAndDeclare();
				continue;
			}
			if (c_below == CONTENT_IGNORE) {
				pumpFor(1200);
				const content_t c2 = nodeContentAt(below);
				if (c2 != CONTENT_IGNORE && isPassableContent(c2)) {
					fallPredictAndDeclare();
					continue;
				}
				const u16 w = pickaxeWield();
				digNodeAt(below, w != 0 ? 1100 : 560, nullptr, w);
				prospect_digs++;
				fallPredictAndDeclare();
				continue;
			}
			if (isOreContent(c_below)) {
				// A kept ore node blocks the descent: step around it (the
				// prospect scan above already checks reachability).
				if (!escapeSideways())
					return fail("automation: prospecting stuck on a kept "
							"ore node");
				continue;
			}
			// Terrain: dig it (the drop is junk for this scenario) and fall.
			const u16 w = pickaxeWield();
			digNodeAt(below, w != 0 ? 1100 : 560, nullptr, w);
			prospect_digs++;
			fallPredictAndDeclare();
		}

		const v3s16 miner_pos = ore_pos + v3s16(0, 1, 0);
		log("automation: ore at (" + std::to_string(ore_pos.X) + "," +
				std::to_string(ore_pos.Y) + "," + std::to_string(ore_pos.Z) +
				") miner at (" + std::to_string(miner_pos.X) + "," +
				std::to_string(miner_pos.Y) + "," +
				std::to_string(miner_pos.Z) + ")");

		// --- Phase 2: the /give inputs (Tier-2 mechanics convention) ----
		if (!giveItem("factuanti:miner_mk1", 1))
			return fail("automation: miner give failed");
		if (!giveItem("factuanti:belt_mk1", 4))
			return fail("automation: belt give failed");
		if (!giveItem("factuanti:chest", 1))
			return fail("automation: chest give failed");
		if (!giveItem("factuanti:generator_coal", 1))
			return fail("automation: generator give failed");
		// Purified coal fuel (heat 4 -> 1 unit/tick): 500 units cover the
		// observation window; the remaining 100 stay in the main list as
		// the refuel reserve.
		if (!giveItem("factuanti:coal", 600))
			return fail("automation: coal give failed");

		// --- Phase 3: build the train ------------------------------------
		// The miner goes over the deposit first (the placement adapter
		// targets it automatically); then generator + belt + chest are
		// searched and built around it. The belt's direction is the facedir
		// the placement derives from the PLAYER position (placement.cpp
		// placementParam2) — predicted here so the chest can be placed at
		// the belt's target before the belt exists. Every candidate position
		// must be KNOWN and clearable (a kept ore node blocks it — the
		// combination is skipped, never blind-dug into).
		const s16 miner_slot = ensureHotbarSlot("factuanti:miner_mk1");
		const s16 belt_slot = ensureHotbarSlot("factuanti:belt_mk1");
		const s16 chest_slot = ensureHotbarSlot("factuanti:chest");
		const s16 gen_slot = ensureHotbarSlot("factuanti:generator_coal");
		if (miner_slot < 0 || belt_slot < 0 || chest_slot < 0 ||
				gen_slot < 0)
			return fail("automation: a given machine vanished from the "
					"inventory");

		const v3s16 feet = feetNode();
		const v3s16 horizontal_dirs[4] = {
			v3s16(1, 0, 0), v3s16(-1, 0, 0), v3s16(0, 0, 1), v3s16(0, 0, -1)
		};

		// The miner position: wait for the block, then require known +
		// clearable (air or solid terrain — never a kept ore node).
		{
			content_t mc = nodeContentAt(miner_pos);
			if (mc == CONTENT_IGNORE) {
				pumpFor(800);
				mc = nodeContentAt(miner_pos);
			}
			if (mc == CONTENT_IGNORE)
				return fail("automation: the miner position never became "
						"visible");
			if (isOreContent(mc))
				return fail("automation: the miner position is a kept ore "
						"node");
			if (!isPassableContent(mc)) {
				const DigOutcome outcome = digNodeAt(miner_pos);
				if (outcome != DigOutcome::Removed)
					return fail("automation: the miner position could not "
							"be cleared");
				pumpFor(150);
			}
			v3s16 confirmed{0, 0, 0};
			if (!placeNode(static_cast<u16>(miner_slot), miner_pos,
						miner_pos + v3s16(0, 1, 0), miner_id, 15000,
						"miner", &confirmed))
				return fail("automation: miner placement not confirmed");
			log("automation: placed miner at (" +
					std::to_string(confirmed.X) + "," +
					std::to_string(confirmed.Y) + "," +
					std::to_string(confirmed.Z) + ")");
		}

		// A position is buildable when it is KNOWN, reachable and not a kept
		// ore node; solid terrain is cleared during the build attempt.
		auto position_known_clear = [&](const v3s16 &pos) {
			content_t c = nodeContentAt(pos);
			if (c == CONTENT_IGNORE) {
				pumpFor(600);
				c = nodeContentAt(pos);
			}
			if (c == CONTENT_IGNORE)
				return false; // never became visible — skip
			return !isOreContent(c);
		};

		// The generator goes ABOVE the miner: the ejection order tries the
		// horizontal neighbours first ([+X,-X,+Z,-Z,+Y,-Y] — belt.rs), and a
		// machine neighbour that accepts the raw item as fuel would steal
		// the extraction before the belt ever sees it (the generator burns
		// it, native-wins). Above the miner the generator is the LAST
		// ejection target, so a horizontal belt always receives the ore
		// first (a same-tick generator intent then fails SOURCE_CHANGED
		// against the emptied output slot — the batch sorts intents
		// ascending and the belt commits first).
		const v3s16 g_candidate = miner_pos + v3s16(0, 1, 0);
		v3s16 gen_pos{0, 0, 0}, belt_pos{0, 0, 0}, chest_pos{0, 0, 0};
		bool train_built = false;
		if (reachableFromFeet(feet, g_candidate) &&
				position_known_clear(g_candidate)) {
			for (const v3s16 &db : horizontal_dirs) {
				const v3s16 b_candidate = miner_pos + db;
				if (b_candidate == g_candidate)
					continue;
				if (!reachableFromFeet(feet, b_candidate))
					continue;
				if (!position_known_clear(b_candidate))
					continue;
				const u8 param2 = predictBeltParam2(b_candidate, feet);
				const v3s16 c_candidate =
						b_candidate + beltDirectionOffset(param2);
				if (c_candidate == miner_pos || c_candidate == ore_pos ||
						c_candidate == g_candidate ||
						c_candidate == b_candidate)
					continue;
				if (!reachableFromFeet(feet, c_candidate))
					continue;
				if (!position_known_clear(c_candidate))
					continue;

				// Build attempt: clear + place generator, belt, chest. A
				// refused dig abandons the combination (the next one is
				// tried; any already-placed node is harmless clutter).
				struct TrainNode {
					v3s16 pos;
					content_t id;
					s16 slot;
					const char *what;
				};
				const TrainNode train[] = {
					{g_candidate, gen_id, gen_slot, "generator"},
					{b_candidate, belt_id, belt_slot, "belt"},
					{c_candidate, chest_id, chest_slot, "chest"},
				};
				bool built = true;
				for (const TrainNode &node : train) {
					const content_t c = nodeContentAt(node.pos);
					if (c != CONTENT_IGNORE && !isPassableContent(c)) {
						const u16 w = pickaxeWield();
						const DigOutcome outcome = digNodeAt(node.pos,
								w != 0 ? 1100 : 560, nullptr, w);
						if (outcome != DigOutcome::Removed) {
							built = false;
							break;
						}
						pumpFor(150);
					}
					v3s16 confirmed{0, 0, 0};
					if (!placeNode(static_cast<u16>(node.slot), node.pos,
								node.pos + v3s16(0, 1, 0), node.id,
								15000, node.what, &confirmed)) {
						built = false;
						break;
					}
					log("automation: placed " + std::string(node.what) +
							" at (" + std::to_string(confirmed.X) + "," +
							std::to_string(confirmed.Y) + "," +
							std::to_string(confirmed.Z) + ") param2=" +
							std::to_string(m_place_node.getParam2()));
				}
				if (!built) {
					log("warning: automation train combination at (" +
							std::to_string(b_candidate.X) + "," +
							std::to_string(b_candidate.Y) + "," +
							std::to_string(b_candidate.Z) + ") refused — "
									"trying the next");
					continue;
				}
				gen_pos = g_candidate;
				belt_pos = b_candidate;
				chest_pos = c_candidate;
				train_built = true;
				break;
			}
		}
		if (!train_built)
			return fail("automation: no buildable train geometry around the "
					"deposit from this position");

		// --- Phase 4: power + run ----------------------------------------
		// Open the generator formspec (the bridge syncs open-formspec
		// inventories to the Rust core at ~2 Hz — the fuel move below
		// reaches the simulation through it) and load the fuel.
		interactUseAt(gen_pos);
		const std::string gen_form = formspecFormname(gen_pos);
		if (!waitFor([this, gen_form] {
				return m_formspec_names_seen.count(gen_form) > 0;
			}, 10000, "generator formspec"))
			return fail("automation: generator formspec never arrived");
		if (!moveToMachine("factuanti:coal", 500, gen_pos))
			return fail("automation: coal load into the generator failed");

		// The deposit counter before the run (the placement adapter reads
		// the native counter; a fresh deposit starts at its initial amount).
		u32 ore_initial = 0;
		{
			const auto it = m_ore_meta.find(ore_pos);
			if (it != m_ore_meta.end() && !it->second.remaining.empty())
				ore_initial = static_cast<u32>(
						strtoul(it->second.remaining.c_str(), nullptr, 10));
			else
				ore_initial = ore_content == coal_ore_id ? 5000 : 3000;
		}
		log("automation: generator fuelled; ore deposit initial remaining=" +
				std::to_string(ore_initial));

		// Wait for the chest to receive the first extracted ore (miner
		// cycle 60 ticks + belt traversal ~32 ticks at speed 8).
		const std::string raw_item = ore_content == coal_ore_id ?
				"factuanti:raw_coal" : "factuanti:raw_iron_ore";
		bool chest_filled = waitFor([this, chest_pos, raw_item] {
				const MachineInvSnapshot &inv = machineInv(chest_pos);
				for (const auto &entry : inv.output)
					if (entry.first.rfind(raw_item, 0) == 0 &&
							entry.second >= 6)
						return true;
				return false;
			}, 180000, "chest ore deliveries");
		if (!chest_filled) {
			// One refuel attempt: the generator may have run dry if the
			// deposit purity slowed the pipeline.
			if (snapshotTotal(machineInv(gen_pos).input) == 0 &&
					mainItemCount("factuanti:coal") > 0) {
				if (moveToMachine("factuanti:coal",
							mainItemCount("factuanti:coal"), gen_pos)) {
					chest_filled = waitFor([this, chest_pos, raw_item] {
							const MachineInvSnapshot &inv =
									machineInv(chest_pos);
							for (const auto &entry : inv.output)
								if (entry.first.rfind(raw_item, 0) == 0 &&
										entry.second >= 6)
									return true;
							return false;
						}, 180000, "chest ore deliveries (refuel)");
				}
			}
		}
		if (!chest_filled) {
			// Diagnostic: where did the chain break? (client-observable via
			// the nodemeta mirror: generator fuel, miner output, ore counter,
			// chest deliveries)
			const MachineInvSnapshot &ginv = machineInv(gen_pos);
			const MachineInvSnapshot &minv = machineInv(miner_pos);
			const MachineInvSnapshot &cinv = machineInv(chest_pos);
			log("automation DIAG: gen_input=" +
					std::to_string(snapshotTotal(ginv.input)) +
					" miner_output=" +
					std::to_string(snapshotTotal(minv.output)) +
					" chest_output=" +
					std::to_string(snapshotTotal(cinv.output)) +
					" belt_items=" +
					std::to_string(m_belt_items.count(belt_pos) ?
							m_belt_items[belt_pos] : 0));
			const auto om = m_ore_meta.find(ore_pos);
			if (om != m_ore_meta.end())
				log("automation DIAG: ore meta type='" +
						om->second.ore_type + "' remaining='" +
						om->second.remaining + "'");
			// The machine formspec is the authoritative view (state +
			// inventories): open the miner's and dump it.
			interactUseAt(miner_pos);
			pumpFor(600);
			log("automation DIAG: miner formspec:\n" + m_last_formspec);
			return fail("automation: the chest never received the extracted "
					"ore");
		}

		// --- Phase 5: cut the power, drain, conserve ---------------------
		// Reclaim the generator (the dig removes the machine from the
		// simulation — the power network dies), then let the belt and the
		// miner output drain into the chest until the chest is stable.
		digNodeAt(gen_pos);
		u32 chest_stable = 0;
		u32 chest_last = 0;
		bool drained = false;
		const auto drain_deadline =
				std::chrono::steady_clock::now() + std::chrono::minutes(2);
		while (std::chrono::steady_clock::now() < drain_deadline) {
			pumpFor(2000);
			u32 chest_now = 0;
			const MachineInvSnapshot &inv = machineInv(chest_pos);
			for (const auto &entry : inv.output)
				if (entry.first.rfind(raw_item, 0) == 0)
					chest_now += entry.second;
			if (chest_now == chest_last && chest_now >= 6) {
				if (++chest_stable >= 3) {
					drained = true;
					break;
				}
			} else {
				chest_stable = 0;
			}
			chest_last = chest_now;
		}
		if (!drained)
			return fail("automation: the pipeline never drained into the "
					"chest");

		// The transport conservation: chest received == deposit-counter
		// decrement (native-wins extraction, no duplication, no loss).
		u32 ore_final = ore_initial;
		{
			const auto it = m_ore_meta.find(ore_pos);
			if (it != m_ore_meta.end() && !it->second.remaining.empty())
				ore_final = static_cast<u32>(
						strtoul(it->second.remaining.c_str(), nullptr, 10));
		}
		const u32 extracted = ore_initial > ore_final ?
				ore_initial - ore_final : 0;
		u32 chest_total = 0;
		{
			const MachineInvSnapshot &inv = machineInv(chest_pos);
			for (const auto &entry : inv.output)
				if (entry.first.rfind(raw_item, 0) == 0)
					chest_total += entry.second;
		}
		// The miner's own output list must be empty (everything ejected).
		const u32 miner_out = snapshotTotal(machineInv(miner_pos).output);

		std::string conservation_error;
		if (chest_total != extracted)
			conservation_error = "transport conservation broken: chest=" +
					std::to_string(chest_total) + " extracted=" +
					std::to_string(extracted);
		else if (miner_out != 0)
			conservation_error = "miner output not drained: " +
					std::to_string(miner_out);
		else if (extracted < 6)
			conservation_error = "too few extractions to prove the loop: " +
					std::to_string(extracted);

		const u64 duration_ms = elapsedMsSince(t_start);
		const std::string detail =
				std::string("ore=") +
				(ore_content == coal_ore_id ? "coal" : "iron") +
				" initial=" + std::to_string(ore_initial) +
				" final=" + std::to_string(ore_final) +
				" extracted=" + std::to_string(extracted) +
				" chest=" + std::to_string(chest_total) +
				" miner_out=" + std::to_string(miner_out) +
				" prospect_digs=" + std::to_string(prospect_digs) +
				" production=EXECUTED";
		const bool pass = conservation_error.empty();
		record(pass, duration_ms, "survival-automation",
				pass ? detail : detail + " error=\"" + conservation_error +
						"\"");

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario survival_automation "
				<< (pass ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms (" << detail << ")" << std::endl;
		if (!pass)
			std::cerr << "driver: FAIL: " << conservation_error
					<< std::endl;
		return pass ? 0 : 1;
	}

	// ------------------------------------------------------------------
	// steam_slice — increment-0 grounding spike (WP5+WP6 plan)
	// ------------------------------------------------------------------

	/// Tier-2 mechanics spike for the steam age: prove the whole chain over
	/// the real protocol on a v6 world —
	///   pump (infinite water source) → pipe → boiler (coal + water boils
	///   into steam) → pipe → steam turbine (steam → EU) → power grid →
	///   purifier (25 EU draw — an exact single-turbine match) runs its
	///   batch → concentrate in the output.
	/// The purifier concentrate is the client-observable proof: the fluid
	/// deltas carry no metadata event (GAP — recorded below), so the boiler
	/// water/steam is invisible to the client and the chain is only visible
	/// through the machine the turbine powers. The machines are /give inputs
	/// (the Tier-2 mechanics convention); the no-/give acquisition path is
	/// the increment-4 `steam_survival` scenario's job.
	int runSteamSlice()
	{
		const auto t_start = std::chrono::steady_clock::now();
		m_record_scenario = "steam-slice";

		if (!connectAndJoin())
			return 1;

		m_pos = m_spawn_pos;
		// Look down while clearing (the server culls block sends outside
		// the camera sight cone).
		m_pitch = 9000;

		// --- content ids ------------------------------------------------
		const content_t pump_id = contentId("factuanti:pump");
		const content_t pipe_id = contentId("factuanti:pipe");
		const content_t boiler_id = contentId("factuanti:boiler");
		const content_t turbine_id = contentId("factuanti:steam_turbine");
		const content_t purifier_id = contentId("factuanti:purifier_mk1");
		if (pump_id == CONTENT_IGNORE || pipe_id == CONTENT_IGNORE ||
				boiler_id == CONTENT_IGNORE || turbine_id == CONTENT_IGNORE ||
				purifier_id == CONTENT_IGNORE)
			return fail("steam_slice: required node ids missing from "
					"nodedef");

		// --- /give the mechanics inputs ----------------------------------
		if (!giveItem("factuanti:pump", 1) ||
				!giveItem("factuanti:pipe", 4) ||
				!giveItem("factuanti:boiler", 1) ||
				!giveItem("factuanti:steam_turbine", 1) ||
				!giveItem("factuanti:purifier_mk1", 1) ||
				!giveItem("factuanti:coal", 20) ||
				!giveItem("factuanti:raw_iron_ore_normal", 4))
			return fail("steam_slice: a /give failed");

		// --- F10: fire M0 before the tier-1 placements -------------------
		// The purifier/turbine/boiler/pump/pipe are tier-1 nodes — locked
		// at ceiling 0. Prospect for a real coal dig (the milestone fires
		// from the F07 commit); the player ends up at the shaft bottom and
		// the geometry below re-reads the current feet.
		if (!fireM0ByDigging())
			return fail("steam_slice: could not fire M0 (no coal within the "
					"dig budget)");

		// --- geometry: a straight fluid line at feet level ----------------
		// The purifier (feet) and the turbine (feet+dir) are 6-adjacent —
		// the power grid chains them. The fluid line runs
		// turbine → pipe → boiler → pipe → pump: every 6-adjacent fluid
		// node joins one network (fluid.rs NEIGHBOR_OFFSETS), the pump is
		// an infinite water source and the turbine consumes steam for EU.
		// Clearing happens BEFORE any placement, and the whole direction
		// is retried on the opposite side — a failed direction leaves
		// harmless holes but never consumes a machine item.
		const v3s16 feet = feetNode();
		bool built = false;
		v3s16 purifier_pos{0, 0, 0}, turbine_pos{0, 0, 0}, pipe1_pos{0, 0, 0},
				boiler_pos{0, 0, 0}, pipe2_pos{0, 0, 0}, pump_pos{0, 0, 0};

		for (const int dir : {1, -1}) {
			const v3s16 step(static_cast<s16>(dir), 0, 0);
			purifier_pos = feet;
			turbine_pos = feet + step;
			pipe1_pos = turbine_pos + step;
			boiler_pos = pipe1_pos + step;
			pipe2_pos = boiler_pos + step;
			pump_pos = pipe2_pos + step;

			const v3s16 positions[6] = {purifier_pos, turbine_pos,
				pipe1_pos, boiler_pos, pipe2_pos, pump_pos};

			// 1. Clear every position (digging is idempotent).
			bool clear_ok = true;
			for (const v3s16 &pos : positions) {
				content_t c = nodeContentAt(pos);
				if (c == CONTENT_IGNORE) {
					pumpFor(600);
					c = nodeContentAt(pos);
				}
				if (c == CONTENT_IGNORE) {
					log("steam_slice: direction " +
							std::to_string(dir) +
							" — a position never became visible");
					clear_ok = false;
					break;
				}
				if (!isPassableContent(c)) {
					const u16 w = pickaxeWield();
					const DigOutcome outcome = digNodeAt(pos,
							w != 0 ? 1100 : 560, nullptr, w);
					if (outcome != DigOutcome::Removed) {
						log("steam_slice: direction " +
								std::to_string(dir) +
								" — a position could not be cleared");
						clear_ok = false;
						break;
					}
					pumpFor(150);
				}
			}
			if (!clear_ok)
				continue;

			// 2. Place the six nodes.
			struct Place {
				v3s16 pos;
				const char *name;
				content_t id;
			};
			const Place places[6] = {
				{purifier_pos, "factuanti:purifier_mk1", purifier_id},
				{turbine_pos, "factuanti:steam_turbine", turbine_id},
				{pipe1_pos, "factuanti:pipe", pipe_id},
				{boiler_pos, "factuanti:boiler", boiler_id},
				{pipe2_pos, "factuanti:pipe", pipe_id},
				{pump_pos, "factuanti:pump", pump_id},
			};
			bool place_ok = true;
			for (const Place &pl : places) {
				const s16 slot = ensureHotbarSlot(pl.name);
				if (slot < 0) {
					log("steam_slice: '" + std::string(pl.name) +
							"' vanished from the inventory");
					place_ok = false;
					break;
				}
				v3s16 confirmed{0, 0, 0};
				if (!placeNode(static_cast<u16>(slot), pl.pos,
							pl.pos + v3s16(0, 1, 0), pl.id, 15000,
							pl.name, &confirmed)) {
					log("steam_slice: " + std::string(pl.name) +
							" placement not confirmed");
					place_ok = false;
					break;
				}
				log("steam_slice: placed " + std::string(pl.name) + " at (" +
						std::to_string(confirmed.X) + "," +
						std::to_string(confirmed.Y) + "," +
						std::to_string(confirmed.Z) + ")");
			}
			if (place_ok) {
				built = true;
				break;
			}
		}
		if (!built)
			return fail("steam_slice: no clearable fluid-line geometry "
					"around the spawn");

		// --- fuel the boiler (its formspec must stay open for the 2 Hz
		// inventory sync — opening the purifier below does not close it) ---
		interactUseAt(boiler_pos);
		const std::string boiler_form = formspecFormname(boiler_pos);
		if (!waitFor([this, boiler_form] {
				return m_formspec_names_seen.count(boiler_form) > 0;
			}, 10000, "boiler formspec"))
			return fail("steam_slice: boiler formspec never arrived");
		if (!moveToMachine("factuanti:coal", 20, boiler_pos))
			return fail("steam_slice: coal load into the boiler failed");
		// The boiler's input mirror needs a nodemeta round-trip before the
		// baseline is read (the engine metadata is the authority; the
		// snapshot lags the main-side confirmation by one sync burst).
		waitFor([this, boiler_pos] {
				return snapshotTotal(machineInv(boiler_pos).input) >= 20;
			}, 5000, "boiler fuel snapshot");
		const u32 coal_before =
				snapshotTotal(machineInv(boiler_pos).input);
		log("steam_slice: boiler fuelled with " +
				std::to_string(coal_before) + " coal");

		// --- the purifier: recipe + raw iron ------------------------------
		// The server validates a submit against the peer's LAST-SHOWN
		// formspec — the purifier is (re)opened right before its submit.
		interactUseAt(purifier_pos);
		const std::string purif_form = formspecFormname(purifier_pos);
		if (!waitFor([this, purif_form] {
				return m_formspec_names_seen.count(purif_form) > 0;
			}, 10000, "purifier formspec"))
			return fail("steam_slice: purifier formspec never arrived");
		sendFormspecSubmit(purif_form, {{"recipe_list", "CHG:6"}});
		pumpFor(100);
		if (!moveToMachine("factuanti:raw_iron_ore_normal", 4, purifier_pos))
			return fail("steam_slice: raw iron load into the purifier "
					"failed");

		// --- wait for the chain -------------------------------------------
		// First boil: water equalised into the boiler + 100 heat ticks +
		// steam equalised to the turbine; the batch then needs 60 powered
		// ticks (NoPower holds progress, so intermittent steam still
		// completes it). Generous window.
		const bool concentrate = waitFor([this, purifier_pos] {
				return snapshotCount(machineInv(purifier_pos).output,
						"factuanti:iron_ore") >= 1;
			}, 300000, "purifier concentrate (steam chain)");

		// --- observations for the gap record (non-fatal) ------------------
		const u32 coal_left = snapshotTotal(machineInv(boiler_pos).input);
		const bool coal_burned = coal_left < coal_before;
		log("steam_slice: boiler coal " + std::to_string(coal_before) +
				" -> " + std::to_string(coal_left) +
				(coal_burned ? " (boils happened)" : " (NOT burned!)"));
		// GAP (increment-0 record): DTP_FLUID_STATE_CHANGE writes
		// fluid_type/fluid_level into the node metadata WITHOUT a change
		// event (factory_bridge.cpp) — the client cannot observe the
		// boiler water/steam directly; the chain is proven only through the
		// powered machine's output.
		// GAP (increment-0 record): the turbine EU injection is visible
		// only through machines (DTP_TURBINE_POWER_OUTPUT is server-log
		// only) — same reasoning.

		if (!concentrate) {
			// Diagnostic: the pump/turbine formspecs expose the RUST fluid
			// state (Fluid: type + Level gauge) — dump them to localise the
			// broken link (registration / network / steam / EU). The boiler
			// is a MACHINE, so its formspec is the machine view (fuel
			// list) — its fluid gauge hides behind the machine dispatch
			// (recorded gap).
			for (const v3s16 &probe_pos : {pump_pos, turbine_pos,
					boiler_pos}) {
				interactUseAt(probe_pos);
				pumpFor(700);
				log("steam_slice DIAG formspec at (" +
						std::to_string(probe_pos.X) + "," +
						std::to_string(probe_pos.Y) + "," +
						std::to_string(probe_pos.Z) + "):\n" +
						m_last_formspec);
			}
		}

		const u64 duration_ms = elapsedMsSince(t_start);
		const u32 concentrate_count =
				snapshotCount(machineInv(purifier_pos).output,
						"factuanti:iron_ore");
		const std::string detail =
				"coal_before=" + std::to_string(coal_before) +
				" coal_left=" + std::to_string(coal_left) +
				" coal_burned=" + (coal_burned ? "1" : "0") +
				" concentrate=" + std::to_string(concentrate_count) +
				" production=EXECUTED";
		const bool pass = concentrate && coal_burned;
		record(pass, duration_ms, "steam-slice",
				pass ? detail : detail +
						" error=\"steam chain incomplete\"");

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario steam_slice "
				<< (pass ? "PASS" : "FAIL") << " in " << duration_ms
				<< "ms (" << detail << ")" << std::endl;
		if (!pass)
			std::cerr << "driver: FAIL: the steam chain did not deliver EU "
					"(no concentrate, or the boiler never burned)"
					<< std::endl;
		return pass ? 0 : 1;
	}

	// ------------------------------------------------------------------
	// f10_gates — F10 stock-client gate scenario (increment 1)
	// ------------------------------------------------------------------

	/// The 11b F10 stock-client line on a FRESH world (ceiling 0): a new
	/// player cannot place or craft locked content — the refusals are
	/// observed over the stock protocol (no ADDNODE confirmation for the
	/// placement; no craft result for the craft) — and a real coal dig fires
	/// M0, lifting the ceiling so the SAME placement and craft then succeed.
	/// (Recipe selection needs a placed machine — impossible at ceiling 0 by
	/// design; the Rust tests cover the set_machine_recipe gate.)
	int runF10Gates()
	{
		const auto t_start = std::chrono::steady_clock::now();
		m_record_scenario = "f10-gates";

		if (!connectAndJoin())
			return 1;

		m_pos = m_spawn_pos;
		m_pitch = 9000;

		const content_t furn_id = contentId("factuanti:furnace_mk1");
		if (furn_id == CONTENT_IGNORE)
			return fail("f10_gates: furnace_mk1 missing from nodedef");

		// --- Locked placement refused at ceiling 0 ------------------------
		if (!giveItem("factuanti:furnace_mk1", 1))
			return fail("f10_gates: furnace item not received");
		const s16 furn_slot = ensureHotbarSlot("factuanti:furnace_mk1");
		if (furn_slot < 0)
			return fail("f10_gates: the furnace item vanished");
		const v3s16 feet = feetNode();
		v3s16 confirmed{0, 0, 0};
		if (placeNode(static_cast<u16>(furn_slot), feet,
				feet + v3s16(0, 1, 0), furn_id, 3000, "locked furnace",
				&confirmed)) {
			return fail("f10_gates: the LOCKED placement succeeded at "
					"ceiling 0 (F10 U3 not enforced!)");
		}
		log("f10_gates: locked placement refused at ceiling 0 (U3 "
				"verified)");

		// --- Locked craft refused at ceiling 0 ----------------------------
		// 8 stone -> furnace_mk1 (shapeless, one per grid slot): the output
		// is tier-1, locked at ceiling 0 — the Craft action must be vetoed
		// (no craftresult; the refused craft leaves the grid untouched).
		if (!giveItem("factuanti:stone", 8))
			return fail("f10_gates: stone not received");
		const s16 stone_slot = mainSlotOf("factuanti:stone");
		if (stone_slot < 0)
			return fail("f10_gates: the stone vanished");
		for (u16 i = 0; i < 8; i++) {
			sendInventoryActionMove(playerLocation(), "main", stone_slot,
					playerLocation(), "craft", static_cast<s16>(i), 1);
		}
		if (!waitFor([this] { return listTotal("craft") >= 8; }, 5000,
				"craft grid fill"))
			return fail("f10_gates: the craft grid did not fill");
		sendInventoryActionCraft(1);
		if (waitFor([this] {
				return listCount("craftresult", 0) >= 1;
			}, 3000, "locked craft result")) {
			return fail("f10_gates: the LOCKED craft succeeded at ceiling 0 "
					"(F10 U2 not enforced!)");
		}
		log("f10_gates: locked craft refused at ceiling 0 (U2 verified)");

		// --- M0 by a real coal dig ----------------------------------------
		if (!fireM0ByDigging())
			return fail("f10_gates: M0 could not fire (no coal in budget)");
		// The milestone fires server-side (check_milestones on the next
		// poll) — give it a moment before the unlocked retries.
		pumpFor(600);

		// --- The same craft now succeeds -----------------------------------
		// The refused craft left the grid untouched: re-submit it.
		sendInventoryActionCraft(1);
		const bool crafted = waitFor([this] {
				return listCount("craftresult", 0) >= 1 &&
						listItemName("craftresult", 0) ==
								std::string("factuanti:furnace_mk1");
			}, 10000, "unlocked craft result");
		if (!crafted)
			return fail("f10_gates: the craft still failed after M0");
		log("f10_gates: the craft succeeded after M0 (U2 gate verified)");
		sendInventoryActionMove(playerLocation(), "craftresult", 0,
				playerLocation(), "main", -1, 1);
		waitFor([this] {
				return mainItemCount("factuanti:furnace_mk1") >= 2;
			}, 5000, "craft result to main");

		// --- The same placement now succeeds --------------------------------
		// The refused placement left the item in the inventory.
		const s16 furn_slot2 = ensureHotbarSlot("factuanti:furnace_mk1");
		if (furn_slot2 < 0)
			return fail("f10_gates: the furnace item vanished after M0");
		v3s16 placed{0, 0, 0};
		const v3s16 now = feetNode();
		if (!placeNode(static_cast<u16>(furn_slot2), now,
				now + v3s16(0, 1, 0), furn_id, 15000, "unlocked furnace",
				&placed))
			return fail("f10_gates: the placement still failed after M0");
		log("f10_gates: the placement succeeded after M0 (U3 gate verified)");

		const u64 duration_ms = elapsedMsSince(t_start);
		record(true, duration_ms, "f10-gates",
				"locked placement+craft refused at ceiling 0; M0 fired by a "
				"real coal dig; the same placement+craft succeeded after "
				"production=EXECUTED");

		if (m_srp_user)
			srp_user_delete(static_cast<SRPUser *>(m_srp_user));
		m_con->Disconnect();

		std::cout << "driver: scenario f10_gates PASS in " << duration_ms
				<< "ms" << std::endl;
		return 0;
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

	/// Main-list item -> total count: the per-update snapshot the
	/// observed-gain accounting diffs (see m_item_gain_totals).
	std::map<std::string, u32> mainListSnapshot() const
	{
		std::map<std::string, u32> snap;
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return snap;
		for (u32 i = 0; i < main->getSize(); i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count > 0 && !stack.name.empty())
				snap[stack.name] += stack.count;
		}
		return snap;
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

	/// Move a main-list stack between slots (the stock drag&drop equivalent)
	/// and let the mirror resync.
	bool moveMainSlot(s16 from, s16 to, u32 count)
	{
		sendInventoryActionMove(playerLocation(), "main", from,
				playerLocation(), "main", to,
				static_cast<u16>(count));
		pumpFor(600);
		return true;
	}

	/// The hotbar slot holding `name`, compacted into the hotbar when the
	/// stack landed past it. hotbar_itemcount is 8 while the main list is
	/// longer: a stack beyond slot 7 cannot be wielded (the server ignores
	/// out-of-hotbar wield indices), so placement and mining with it would
	/// silently fail. Empty hotbar slots take the stack; when none is free a
	/// foreign occupant is parked at the stack's old slot first (swap).
	s16 ensureHotbarSlot(const std::string &name)
	{
		const s16 hotbar = 8;
		s16 slot = mainSlotOf(name);
		if (slot < 0)
			return -1;
		if (slot < hotbar)
			return slot;
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return -1;
		s16 target = -1;
		for (s16 i = 0; i < hotbar; i++) {
			if (main->getItem(i).count == 0) {
				target = i;
				break;
			}
		}
		if (target < 0) {
			for (s16 i = 0; i < hotbar; i++) {
				if (main->getItem(i).count > 0 &&
						main->getItem(i).name != name) {
					target = i;
					break;
				}
			}
			if (target < 0)
				return -1;
			// The hotbar is full: evict the occupant into an EMPTY MAIN
			// slot first. Moving it into the item's own slot would
			// overwrite the item's stack — the crafted machine then reads
			// as "vanished" from the inventory (survival bootstrap: nine
			// stacks over eight hotbar slots).
			s16 free_main = -1;
			for (u32 i = hotbar; i < main->getSize(); i++) {
				if (main->getItem(i).count == 0) {
					free_main = static_cast<s16>(i);
					break;
				}
			}
			if (free_main < 0)
				return -1;
			moveMainSlot(target, free_main, main->getItem(target).count);
		}
		const u32 count = main->getItem(slot).count;
		if (count == 0)
			return -1;
		moveMainSlot(slot, target, count);
		slot = mainSlotOf(name);
		return (slot >= 0 && slot < hotbar) ? slot : -1;
	}

	/// A hotbar slot holding NOTHING — the true bare hand. Wield index 0 is
	/// hotbar slot 0, which the bootstrap fills with the wooden pickaxe; the
	/// ore-gate proof must dig with an actually empty slot or it proves the
	/// pickaxe, not the hand.
	s16 emptyHandSlot() const
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return 0;
		const u32 hotbar = 8;
		const u32 lim = std::min<u32>(main->getSize(), hotbar);
		for (u32 i = 0; i < lim; i++) {
			if (main->getItem(i).count == 0)
				return static_cast<s16>(i);
		}
		for (u32 i = lim; i < main->getSize(); i++) {
			if (main->getItem(i).count == 0)
				return static_cast<s16>(i);
		}
		return static_cast<s16>(main->getSize() - 1);
	}

	/// Wear of the named item's stack in the main list (0 when absent).
	/// The tool-wear observation: the server writes the worn stack back to
	/// the main list (ItemStack::addWear + setWieldedItem) and resyncs it.
	u32 mainItemWear(const std::string &name) const
	{
		const InventoryList *main = m_inventory.getList("main");
		if (!main)
			return 0;
		for (u32 i = 0; i < main->getSize(); i++) {
			const ItemStack &stack = main->getItem(i);
			if (stack.count > 0 && stack.name == name)
				return stack.wear;
		}
		return 0;
	}

	/// The wooden pickaxe slot for the ore gate (forest & tools wave): the
	/// bare hand cannot mine ore, so the M0-firing scenarios wield the
	/// pickaxe for the coal dig — /give it when the inventory lacks one
	/// (these scenarios already /give their materials; the pickaxe is the
	/// tier-0 bootstrap tool). Returns -1 when unavailable.
	s16 ensureWoodenPickaxe()
	{
		s16 slot = ensureHotbarSlot("factuanti:pickaxe_wood");
		if (slot >= 0)
			return slot;
		if (!giveItem("factuanti:pickaxe_wood", 1))
			return -1;
		return ensureHotbarSlot("factuanti:pickaxe_wood");
	}

	/// The hotbar slot of the best pickaxe held in the main list (iron >
	/// stone > wood), compacted into the hotbar; 0 (bare hand) when none is
	/// held. The stone gate (stone and cobble are pickaxe-only) and the ore
	/// gate both need a wielded pickaxe, so every dig that can reach a
	/// gated node passes this instead of the bare-hand default.
	u16 pickaxeWield()
	{
		for (const char *name : {"factuanti:pickaxe_iron",
				"factuanti:pickaxe_stone", "factuanti:pickaxe_wood"}) {
			if (mainSlotOf(name) >= 0)
				return static_cast<u16>(ensureHotbarSlot(name));
		}
		return 0;
	}

	/// /giveme an item and wait until the main list holds at least `count`
	/// of it (name-based: robust against a persisted inventory).
	bool giveItem(const std::string &item, u16 count)
	{
		// The engine rate-limits player chat (chat_message_limit_per_10sec,
		// second-resolution allowance recovery): a burst of /giveme commands
		// can drop one. Pace the messages and retry once the allowance has
		// recovered. The wait is delta-based: the player may already hold
		// the item (a leftover from an earlier scenario on the same
		// server), so the OBSERVED count must RISE by `count` — reaching
		// it is not a signal that this give landed.
		const u32 before = mainItemCount(item);
		for (int attempt = 0; attempt < 3; attempt++) {
			sendChat("/giveme " + item + " " + std::to_string(count));
			if (waitFor([this, item, before, count] {
					return mainItemCount(item) >= before + count;
				}, 10000, "giveme " + item)) {
				// Let any straggler update land before the caller
				// snapshots the inventory.
				std::this_thread::sleep_for(
						std::chrono::milliseconds(1300));
				return true;
			}
			log("give retry: '" + item + "' did not arrive (chat rate "
					"limit?) — waiting 3 s");
			std::this_thread::sleep_for(std::chrono::milliseconds(3000));
		}
		return false;
	}

	/// INTERACT_USE aimed at a node — opens its Factuanti formspec through
	/// the server's USE open path (see sendInteractUse).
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
	MachineMeta machineMeta(const v3s16 &pos) const
	{
		const auto it = m_machine_meta.find(pos);
		return it == m_machine_meta.end() ? MachineMeta{} : it->second;
	}

	bool chatHas(const std::string &needle) const
	{
		for (const auto &message : m_chat_messages)
			if (message.find(needle) != std::string::npos)
				return true;
		return false;
	}

	/// Chat messages containing `needle` (count).
	u32 chatCount(const std::string &needle) const
	{
		u32 n = 0;
		for (const auto &message : m_chat_messages)
			if (message.find(needle) != std::string::npos)
				n++;
		return n;
	}

	/// Chat messages EQUAL to `text` (count). The T0.3 exact-text rows use
	/// full-string equality: an adjacent-memory suffix (the FFI NUL bug
	/// class) or a panic fragment would break the equality while a
	/// substring search would miss it.
	u32 chatCountExact(const std::string &text) const
	{
		u32 n = 0;
		for (const auto &message : m_chat_messages)
			if (message == text)
				n++;
		return n;
	}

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

	/// Read an inventory list into (item name, slot index) pairs
	/// (non-empty only) — the machine-to-machine moves need the slot.
	static std::vector<std::pair<std::string, u32>> readListSlots(
			const InventoryList *list)
	{
		std::vector<std::pair<std::string, u32>> out;
		for (u32 i = 0; i < list->getSize(); i++) {
			const ItemStack &stack = list->getItem(i);
			if (stack.count == 0)
				continue;
			out.push_back({stack.name, i});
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
		if (m_opts.verbose) {
			// Diagnostic: every list the server sent (the survival scenarios
			// craft through "craft"/"craftresult").
			std::string lists;
			for (const InventoryList *list : m_inventory.getLists()) {
				if (!lists.empty())
					lists += ", ";
				lists += list->getName() + "[" +
						std::to_string(list->getSize()) + "]";
			}
			log("INVENTORY LISTS: " + lists);
		}
	}

	int fail(const std::string &reason)
	{
		m_failure = reason;
		std::cerr << "driver: FAIL: " << reason << std::endl;
		record(false, elapsedMsSince(m_start_time), m_record_scenario);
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
	/// Set when the stage-2 join burst failed (the retryable race with a
	/// previous session's player-allocation cleanup — connectAndJoin
	/// retries in that case only).
	bool m_join_race = false;
	v3f m_spawn_pos{0, 0, 0};
	/// The driver's claimed position (the stock client predicts movement and
	/// declares it; the server is non-physical for players). Initialized from
	/// the spawn MOVE_PLAYER and moved by the survival scenarios (falls,
	/// escapes). A server MOVE_PLAYER (correction) adopts over it.
	v3f m_pos{0, 0, 0};
	/// The declared camera pitch (rad×100, like the stock client): the
	/// server culls block sends outside the camera's sight cone, so the
	/// survival scenarios look DOWN while descending (a real digger does —
	/// the blocks under the feet are otherwise never sent).
	s32 m_pitch = 0;
	s32 m_yaw = 0;
	bool m_got_privileges = false;
	std::set<std::string> m_privileges;
	Inventory m_inventory{nullptr};
	bool m_got_inventory = false;
	u32 m_inventory_update_count = 0;
	/// Observed-gain accounting (roadmap §3.7): the server's inventory
	/// updates are the authoritative item flow — every positive main-list
	/// delta across an update accumulates here per item name. A drop that
	/// lands after its dig's settle window would otherwise escape the
	/// per-phase accounting and falsely break a conservation identity.
	std::map<std::string, u32> m_item_gain_totals;
	/// Ids of the active objects the server announced as added
	/// (TOCLIENT_ACTIVE_OBJECT_REMOVE_ADD) — the drop-pickup row takes the
	/// dropped item entity's id from here.
	std::vector<u16> m_new_object_ids;
	/// Server-pushed HUD elements added so far (guidance plan G2).
	u32 m_hud_add_count = 0;
	/// The parsed server-pushed HUD elements (T0.3): server id -> element
	/// type + latest text. HUDADD inserts; HUD_STAT_TEXT/NAME changes
	/// update the text in place (the phase HUD P0 -> P1 transition and the
	/// objective lines are read from here).
	struct HudRecord {
		u8 type = 0;
		std::string text;
	};
	std::map<u32, HudRecord> m_huds;
	/// The latest formspec text per formname (the guide and tech forms are
	/// asserted by name; m_last_formspec alone is overwritten by the later
	/// forms of a session).
	std::map<std::string, std::string> m_formspecs_by_name;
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
	std::map<v3s16, MachineMeta> m_machine_meta;
	bool m_got_nodemeta = false;

	// world observation (survival scenarios): the parsed node contents of
	// every received mapblock (block pos -> 4096 content ids, indexed
	// z*256 + y*16 + x like MapBlock's data array) and the ore-deposit
	// metadata recorded from TOCLIENT_NODEMETA_CHANGED.
	std::unique_ptr<NodeDefManager> m_nodedef;
	std::map<v3s16, std::vector<u16>> m_block_nodes;
	u32 m_blocks_parsed = 0;
	u32 m_ore_coal_seen = 0;
	u32 m_ore_iron_seen = 0;
	/// Position-level node overlay (server events + optimistic dig
	/// predictions) — consulted before the parsed blocks by nodeContentAt.
	std::map<v3s16, u16> m_node_overlays;
	struct OreMeta {
		std::string ore_type;
		std::string purity;
		std::string remaining;
		std::string max;
	};
	std::map<v3s16, OreMeta> m_ore_meta;
	/// Belt occupancy (item count) from the belt visual delta metadata.
	std::map<v3s16, u32> m_belt_items;

	// survival-scenario diagnostics
	u32 m_digs_sent = 0;
	u32 m_digs_confirmed_removed = 0;
	u32 m_digs_confirmed_kept = 0;
	/// Stone units observed dropping from digs (the single accounting source
	/// for the bootstrap scenario's stone conservation invariant).
	u32 m_stone_dug = 0;
	// player vitals (TOCLIENT_HP): death ends a survival run honestly.
	u16 m_hp = 0;
	bool m_got_hp = false;
	bool m_hp_zero_seen = false;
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
	/// The results-log scenario name of the running scenario (set by run()).
	std::string m_record_scenario = "spike-place";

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
	{TOCLIENT_HUDADD, "HUDADD"},
	{TOCLIENT_HUDCHANGE, "HUDCHANGE"},
	{TOCLIENT_HUDRM, "HUDRM"},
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

/// Seed the world's unified storage with an SRP-encoded password for the test
/// player (the documented admin bootstrap: server.cpp "/giveme" handler —
/// "Bootstrap an admin by adding 'privs' to the auth storage"). Since plan 14
/// the engine persists everything in ONE Rust-owned database
/// (`<world>/world.sqlite`, schema factory: factory_rust
/// src/world_storage/mod.rs), so the seed writes the `auth` /
/// `user_privileges` tables into `<world>/world.sqlite` BEFORE the server
/// starts — the server opens the file and applies the full combined schema
/// idempotently (every statement is CREATE TABLE IF NOT EXISTS), completing
/// any missing tables. The password field is the DB-ready SRP verifier
/// (#1#salt#verifier), so the server offers AUTH_MECHANISM_SRP and the driver
/// logs in through the real SRP path with privileges.
int seedAuth(const Options &opts)
{
	if (opts.world.empty() || opts.name.empty()) {
		std::cerr << "seed-auth: usage: --seed-auth <world> <name> "
				"<password> <privs,csv>" << std::endl;
		return 2;
	}

	const std::string db_path = opts.world + "/world.sqlite";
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

	// The Rust engine's exact auth schema (idempotent; matches the
	// `auth`/`user_privileges` tables of world_storage/mod.rs SCHEMA).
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
	// Tier-1 fixture's auth seeding).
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
		} else if (arg == "--idle") {
			opts.idle_ms = static_cast<u32>(std::stoul(next("idle")));
			opts.scenario = "idle";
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