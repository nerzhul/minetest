// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>

#include "chatmessage.h"
#include "server.h"
#include "serverenvironment.h"
#ifdef BUILD_FACTUANTI_RUST
#include "factuanti/factory_bridge.h"
#include "factuanti/formspec_bridge.h"
#include "factuanti/machine_inventory.h"
#include "factuanti/node_registration.h"
#include "factuanti/persistence.h"
#include "factuanti/placement.h"
#endif
#include "log.h"
#include "emerge.h"
#include "itemdef.h"
#include "mapblock.h"
#include "modchannels.h"
#include "nodedef.h"
#include "porting.h" // strcasecmp
#include <algorithm>
#include "remoteplayer.h"
#include "rollback_interface.h"
#include "scripting_server.h"
#include "serialization.h"
#include "settings.h"
#include "tool.h"
#include "network/connection.h"
#include "network/networkexceptions.h"
#include "network/networkpacket.h"
#include "network/networkprotocol.h"
#include "network/serveropcodes.h"
#include "server/player_sao.h"
#include "server/serverinventorymgr.h"
#include "util/auth.h"
#include "util/base64.h"
#include "util/pointedthing.h"
#include "util/srp.h"
#include "util/string.h"
#include "clientdynamicinfo.h"

#include <algorithm>
#include <cstring>

static constexpr std::size_t MAX_CLIENT_MOD_CHANNELS = 128;

void Server::handleCommand_Deprecated(NetworkPacket* pkt)
{
	auto &h = toServerCommandTable[pkt->getCommand()];
	infostream << "Server: ignoring unsupported " << h.name << " from peer " <<
		pkt->getPeerId() << std::endl;
}

void Server::handleCommand_Init(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Created);

	Address addr;
	std::string addr_s;
	try {
		addr = m_con->GetPeerAddress(peer_id);
		addr_s = addr.serializeString();
	} catch (con::PeerNotFoundException &e) {
		/*
		 * no peer for this packet found
		 * most common reason is peer timeout, e.g. peer didn't
		 * respond for some time, your server was overloaded or
		 * things like that.
		 */
		infostream << "Server: peer " << peer_id << " not found during INIT?!"
			<< std::endl;
		return;
	}

	if (client->getState() > CS_Created) {
		verbosestream << "Server: Ignoring multiple TOSERVER_INITs from " <<
			addr_s << " (peer_id=" << peer_id << ")" << std::endl;
		return;
	}

	client->setCachedAddress(addr);

	verbosestream << "Server: Got TOSERVER_INIT from " << addr_s <<
		" (peer_id=" << peer_id << ")" << std::endl;

	if (denyIfBanned(peer_id))
		return;

	u8 max_ser_ver; // SER_FMT_VER_HIGHEST_READ (of client)
	u16 unused;
	u16 min_net_proto_version;
	u16 max_net_proto_version;
	std::string playerName;

	*pkt >> max_ser_ver >> unused
			>> min_net_proto_version >> max_net_proto_version
			>> playerName;

	// Use the highest version supported by both
	const u8 serialization_ver = std::min(max_ser_ver, SER_FMT_VER_HIGHEST_WRITE);

	if (!ser_ver_supported_write(serialization_ver)) {
		actionstream << "Server: A mismatched client tried to connect from " <<
			addr_s << " ser_fmt_max=" << (int)serialization_ver << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_VERSION);
		return;
	}

	client->setPendingSerializationVersion(serialization_ver);

	/*
		Read and check network protocol version
	*/

	u16 net_proto_version = 0;

	// Figure out a working version if it is possible at all
	if (max_net_proto_version >= SERVER_PROTOCOL_VERSION_MIN ||
			min_net_proto_version <= LATEST_PROTOCOL_VERSION) {
		// If maximum is larger than our maximum, go with our maximum
		if (max_net_proto_version > LATEST_PROTOCOL_VERSION)
			net_proto_version = LATEST_PROTOCOL_VERSION;
		// Else go with client's maximum
		else
			net_proto_version = max_net_proto_version;
	}

	verbosestream << "Server: " << addr_s << ": Protocol version: min: "
			<< min_net_proto_version << ", max: " << max_net_proto_version
			<< ", chosen: " << net_proto_version << std::endl;

	client->net_proto_version = net_proto_version;

	if (net_proto_version < Server::getProtocolVersionMin() ||
			net_proto_version > Server::getProtocolVersionMax()) {
		actionstream << "Server: A mismatched client tried to connect from " <<
			addr_s << " proto_max=" << (int)max_net_proto_version << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_VERSION);
		return;
	}

	/*
		Validate player name
	*/
	const char* playername = playerName.c_str();

	size_t pns = playerName.size();
	if (pns == 0 || pns > PLAYERNAME_SIZE) {
		actionstream << "Server: Player with " <<
			((pns > PLAYERNAME_SIZE) ? "a too long" : "an empty") <<
			" name tried to connect from " << addr_s << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_NAME);
		return;
	}

	if (!string_allowed(playerName, PLAYERNAME_ALLOWED_CHARS)) {
		actionstream << "Server: Player with an invalid name tried to connect "
			"from " << addr_s << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_CHARS_IN_NAME);
		return;
	}

	// Do not allow multiple players in simple singleplayer mode
	if (isSingleplayer() && !m_clients.getClientIDs(CS_HelloSent).empty()) {
		infostream << "Server: Not allowing another client (" << addr_s <<
			") to connect in simple singleplayer mode" << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_SINGLEPLAYER);
		return;
	}
	// Or the "singleplayer" name to be used on regular servers
	if (!isSingleplayer() && strcasecmp(playername, "singleplayer") == 0) {
		actionstream << "Server: Player with the name \"singleplayer\" tried "
			"to connect from " << addr_s << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_NAME);
		return;
	}

	{
		RemotePlayer *player = m_env->getPlayer(playername, true);
		// If player is already connected, cancel
		if (player && player->getPeerId() != PEER_ID_INEXISTENT) {
			actionstream << "Server: Player with name \"" << playername <<
				"\" tried to connect, but player with same name is already connected" << std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_ALREADY_CONNECTED);
			return;
		}
	}

	client->setName(playerName);

	{
		std::string reason;
		if (m_script->on_prejoinplayer(playername, addr_s, &reason)) {
			actionstream << "Server: Player with the name \"" << playerName <<
				"\" tried to connect from " << addr_s <<
				" but was disallowed for the following reason: " << reason <<
				std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_CUSTOM_STRING, reason);
			return;
		}
	}

	infostream << "Server: New connection: \"" << playerName << "\" from " <<
		addr_s << " (peer_id=" << peer_id << ")" << std::endl;

	// Early check for user limit, so the client doesn't need to run
	// through the join process only to be denied.
	if (checkUserLimit(playerName, addr_s)) {
		actionstream << "Server: " << playername << " tried to join from " <<
			addr_s << ", but the user limit was reached." << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_TOO_MANY_USERS);
		return;
	}

	/*
		Compose auth methods for answer
	*/
	std::string encpwd; // encrypted Password field for the user
	bool has_auth = m_script->getAuth(playername, &encpwd, nullptr);
	u32 auth_mechs = 0;

	client->chosen_mech = AUTH_MECHANISM_NONE;

	if (has_auth) {
		std::vector<std::string> pwd_components = str_split(encpwd, '#');
		if (pwd_components.size() == 4) {
			if (pwd_components[1] == "1") { // 1 means srp
				auth_mechs |= AUTH_MECHANISM_SRP;
				client->enc_pwd = encpwd;
			} else {
				actionstream << "User " << playername << " tried to log in, "
					"but password field was invalid (unknown mechcode)." <<
					std::endl;
				DenyAccess(peer_id, SERVER_ACCESSDENIED_SERVER_FAIL);
				return;
			}
		} else if (base64_is_valid(encpwd)) {
			auth_mechs |= AUTH_MECHANISM_LEGACY_PASSWORD;
			client->enc_pwd = encpwd;
		} else {
			actionstream << "User " << playername << " tried to log in, but "
				"password field was invalid (invalid base64)." << std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_SERVER_FAIL);
			return;
		}
	} else {
		std::string default_password = g_settings->get("default_password");
		if (isSingleplayer() || default_password.length() == 0) {
			auth_mechs |= AUTH_MECHANISM_FIRST_SRP;
		} else {
			// Take care of default passwords.
			client->enc_pwd = get_encoded_srp_verifier(playerName, default_password);
			auth_mechs |= AUTH_MECHANISM_SRP;
			// Allocate player in db, but only on successful login.
			client->create_player_on_auth_success = true;
		}
	}

	/*
		Answer with a TOCLIENT_HELLO
	*/

	verbosestream << "Sending TOCLIENT_HELLO with auth method field: "
		<< auth_mechs << std::endl;

	NetworkPacket resp_pkt(TOCLIENT_HELLO, 0, peer_id);

	resp_pkt << serialization_ver << u16(0) /* unused */
		<< net_proto_version
		<< auth_mechs << std::string_view() /* unused */;

	Send(&resp_pkt);

	client->allowed_auth_mechs = auth_mechs;

	m_clients.event(peer_id, CSE_Hello);
}

void Server::handleCommand_Init2(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	verbosestream << "Server: Got TOSERVER_INIT2 from " << peer_id << std::endl;

	RemoteClient *client = getClientNoEx(peer_id, CS_Invalid);
	if (!client || client->getState() != CS_AwaitingInit2) {
		actionstream << "Server: Ignoring TOSERVER_INIT2 in wrong state from "
			<< peer_id << std::endl;
		return;
	}

	m_clients.event(peer_id, CSE_GotInit2);
	u16 protocol_version = m_clients.getProtocolVersion(peer_id);

	std::string lang;
	if (pkt->getSize() > 0)
		*pkt >> lang;

	/*
		Send some initialization data
	*/

	infostream << "Server: Sending content to " << getPlayerName(peer_id) <<
		std::endl;

	// Send item definitions
	SendItemDef(peer_id, m_itemdef, protocol_version);

	// Send node definitions
	SendNodeDef(peer_id, m_nodedef, protocol_version);

	m_clients.event(peer_id, CSE_SetDefinitionsSent);

	// Send media announcement
	sendMediaAnnouncement(peer_id, lang);

	// Keep client language for server translations
	client->setLangCode(lang);

	// Send player movement settings
	SendMovement(peer_id);

	// Send time of day
	u16 time = m_env->getTimeOfDay();
	float time_speed = g_settings->getFloat("time_speed");
	SendTimeOfDay(peer_id, time, time_speed);

	SendCSMRestrictionFlags(peer_id);
}

void Server::handleCommand_RequestMedia(NetworkPacket* pkt)
{
	std::unordered_set<std::string> tosend;
	u16 numfiles;

	*pkt >> numfiles;

	session_t peer_id = pkt->getPeerId();
	verbosestream << "Client " << getPlayerName(peer_id)
		<< " requested media file(s):\n";

	for (u16 i = 0; i < numfiles; i++) {
		std::string name;

		*pkt >> name;

		tosend.emplace(name);
		verbosestream << "  " << name << "\n";
	}
	verbosestream << std::flush;

	sendRequestedMedia(peer_id, tosend);
}

void Server::handleCommand_ClientReady(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Created);
	assert(client);

	// decode all information first
	u8 major_ver, minor_ver, patch_ver, reserved;
	u16 formspec_ver = 1; // v1 for clients older than 5.1.0-dev
	std::string full_ver;

	*pkt >> major_ver >> minor_ver >> patch_ver >> reserved >> full_ver;
	if (pkt->getRemainingBytes() >= 2)
		*pkt >> formspec_ver;

	client->setVersionInfo(major_ver, minor_ver, patch_ver, full_ver);

	// Since only active clients count for the user limit, two could race the
	// join process so we have to do a final check for the user limit here.
	std::string addr_s = client->getAddress().serializeString();
	if (checkUserLimit(client->getName(), addr_s)) {
		actionstream << "Server: " << client->getName() << " tried to join from " <<
			addr_s << ", but the user limit was reached (late)." << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_TOO_MANY_USERS);
		return;
	}

	// Emerge player
	PlayerSAO* playersao = StageTwoClientInit(peer_id);
	if (!playersao) {
		errorstream << "Server: stage 2 client init failed "
			"peer_id=" << peer_id << std::endl;
		DisconnectPeer(peer_id);
		return;
	}

	playersao->getPlayer()->formspec_version = formspec_ver;
	m_clients.event(peer_id, CSE_SetClientReady);

	// Send player list to this client
	{
		const std::vector<std::string> &players = m_clients.getPlayerNames();
		NetworkPacket list_pkt(TOCLIENT_UPDATE_PLAYER_LIST, 0, peer_id);
		list_pkt << (u8) PLAYER_LIST_INIT << (u16) players.size();
		for (const auto &player : players)
			list_pkt << player;
		Send(peer_id, &list_pkt);
	}

	s64 last_login;
	m_script->getAuth(playersao->getPlayer()->getName(), nullptr, nullptr, &last_login);
	m_script->on_joinplayer(playersao, last_login);

	// Send shutdown timer if shutdown has been scheduled
	if (m_shutdown_state.isTimerRunning())
		SendChatMessage(peer_id, m_shutdown_state.getShutdownTimerMessage());
}

void Server::handleCommand_GotBlocks(NetworkPacket* pkt)
{
	if (pkt->getSize() < 1)
		return;

	/*
		[0] u16 command
		[2] u8 count
		[3] v3s16 pos_0
		[3+6] v3s16 pos_1
		...
	*/

	u8 count;
	*pkt >> count;

	ClientInterface::AutoLock lock(m_clients);
	RemoteClient *client = m_clients.lockedGetClientNoEx(pkt->getPeerId());
	if (!client)
		return;

	for (u16 i = 0; i < count; i++) {
		v3s16 p;
		*pkt >> p;
		client->GotBlock(p);
	}
}

void Server::process_PlayerPos(RemotePlayer *player, PlayerSAO *playersao,
	NetworkPacket *pkt)
{
	v3s32 ps, ss;
	s32 f32pitch, f32yaw;
	u8 f32fov;

	*pkt >> ps;
	*pkt >> ss;
	*pkt >> f32pitch;
	*pkt >> f32yaw;

	f32 pitch = (f32)f32pitch / 100.0f;
	f32 yaw = (f32)f32yaw / 100.0f;
	u32 keyPressed = 0;

	f32 fov = 0;
	u8 wanted_range = 0;
	u8 bits = 0; // bits instead of bool so it is extensible later

	*pkt >> keyPressed;
	player->control.unpackKeysPressed(keyPressed);

	*pkt >> f32fov;
	fov = (f32)f32fov / 80.0f;
	*pkt >> wanted_range;

	bool have_movement_data = false;
	do {
		if (!pkt->hasRemainingBytes())
			break;
		// >= 5.8.0-dev
		*pkt >> bits;

		if (!pkt->hasRemainingBytes())
			break;
		// >= 5.10.0-dev
		f32 movement_speed;
		*pkt >> movement_speed;
		if (movement_speed != movement_speed) // NaN
			movement_speed = 0.0f;
		player->control.movement_speed = std::clamp(movement_speed, 0.0f, 1.0f);
		*pkt >> player->control.movement_direction;
		have_movement_data = true;
	} while (0);

	if (!have_movement_data) {
		player->control.movement_speed = 0.0f;
		player->control.movement_direction = 0.0f;
		player->control.setMovementFromKeys();
	}

	v3f position((f32)ps.X / 100.0f, (f32)ps.Y / 100.0f, (f32)ps.Z / 100.0f);
	v3f speed((f32)ss.X / 100.0f, (f32)ss.Y / 100.0f, (f32)ss.Z / 100.0f);

	pitch = modulo360f(pitch);
	yaw = wrapDegrees_0_360(yaw);

	if (!playersao->isAttached()) {
		// Only update player positions when moving freely
		// to not interfere with attachment handling
		playersao->setBasePosition(position);
		player->setSpeed(speed);
	}
	playersao->setLookPitch(pitch);
	playersao->setPlayerYaw(yaw);
	playersao->setFov(fov);
	playersao->setWantedRange(wanted_range);
	playersao->setCameraInverted(bits & 0x01);

	if (playersao->checkMovementCheat()) {
		// Call callbacks
		m_script->on_cheat(playersao, "moved_too_fast");
		SendMovePlayer(playersao);
	}
}

void Server::handleCommand_PlayerPos(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	// If player is dead we don't care of this packet
	if (playersao->isDead()) {
		verbosestream << "TOSERVER_PLAYERPOS: " << player->getName()
				<< " is dead. Ignoring packet";
		return;
	}

	process_PlayerPos(player, playersao, pkt);
}

void Server::handleCommand_DeletedBlocks(NetworkPacket* pkt)
{
	if (pkt->getSize() < 1)
		return;

	/*
		[0] u16 command
		[2] u8 count
		[3] v3s16 pos_0
		[3+6] v3s16 pos_1
		...
	*/

	u8 count;
	*pkt >> count;

	ClientInterface::AutoLock lock(m_clients);
	RemoteClient *client = m_clients.lockedGetClientNoEx(pkt->getPeerId());
	if (!client)
		return;

	for (u16 i = 0; i < count; i++) {
		v3s16 p;
		*pkt >> p;
		client->SetBlockNotSent(p);
	}
}

void Server::handleCommand_InventoryAction(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	// Strip command and create a stream
	my_istringstream is(pkt->getRemainingNoCopy());
	// Create an action
	std::unique_ptr<InventoryAction> a(InventoryAction::deSerialize(is));
	if (!a) {
		infostream << "TOSERVER_INVENTORY_ACTION: "
				<< "InventoryAction::deSerialize() returned NULL"
				<< std::endl;
		return;
	}

	// If something goes wrong, this player is to blame
	RollbackScopeActor rollback_scope(m_rollback,
			"player:" + player->getName());

	/*
		Note: Always set inventory not sent, to repair cases
		where the client made a bad prediction.
	*/

	auto mark_player_inv_list_dirty = [this](const InventoryLocation &loc,
			const std::string &list_name) {

		// Undo the client prediction of the affected list. See `clientApply`.
		if (loc.type != InventoryLocation::PLAYER)
			return;

		Inventory *inv = m_inventory_mgr->getInventory(loc);
		if (!inv)
			return;

		InventoryList *list = inv->getList(list_name);
		if (!list)
			return;

		list->setModified(true);
	};

	const bool player_has_interact = checkPriv(player->getName(), "interact");

	auto check_inv_access = [player, player_has_interact, this] (
			const InventoryLocation &loc) -> bool {

		// Players without interact may modify their own inventory
		if (!player_has_interact && loc.type != InventoryLocation::PLAYER) {
			infostream << "Cannot modify foreign inventory: "
					<< "No interact privilege" << std::endl;
			return false;
		}

		switch (loc.type) {
		case InventoryLocation::CURRENT_PLAYER:
			// Only used internally on the client, never sent
			return false;
		case InventoryLocation::PLAYER:
			// Allow access to own inventory in all cases
			return loc.name == player->getName();
		case InventoryLocation::NODEMETA:
			{
				// Check for out-of-range interaction
				v3f node_pos   = intToFloat(loc.p, BS);
				v3f player_pos = player->getPlayerSAO()->getEyePosition();
				f32 d = player_pos.getDistanceFrom(node_pos);
				return checkInteractDistance(player, d, "inventory");
			}
		case InventoryLocation::DETACHED:
			return getInventoryMgr()->checkDetachedInventoryAccess(loc, player->getName());
		default:
			return false;
		}
	};

	/*
		Handle restrictions and special cases of the move action
	*/
	if (a->getType() == IAction::Move) {
		IMoveAction *ma = (IMoveAction*)a.get();

		ma->from_inv.applyCurrentPlayer(player->getName());
		ma->to_inv.applyCurrentPlayer(player->getName());

		m_inventory_mgr->setInventoryModified(ma->from_inv);
		mark_player_inv_list_dirty(ma->from_inv, ma->from_list);
		bool inv_different = ma->from_inv != ma->to_inv;
		if (inv_different)
			m_inventory_mgr->setInventoryModified(ma->to_inv);
		if (inv_different || ma->from_list != ma->to_list)
			mark_player_inv_list_dirty(ma->to_inv, ma->to_list);

		if (!check_inv_access(ma->from_inv) ||
				!check_inv_access(ma->to_inv))
			return;

		/*
			Disable moving items out of craftpreview
		*/
		if (ma->from_list == "craftpreview") {
			infostream << "Ignoring IMoveAction from "
					<< (ma->from_inv.dump()) << ":" << ma->from_list
					<< " to " << (ma->to_inv.dump()) << ":" << ma->to_list
					<< " because src is " << ma->from_list << std::endl;
			return;
		}

		/*
			Disable moving items into craftresult and craftpreview
		*/
		if (ma->to_list == "craftpreview" || ma->to_list == "craftresult") {
			infostream << "Ignoring IMoveAction from "
					<< (ma->from_inv.dump()) << ":" << ma->from_list
					<< " to " << (ma->to_inv.dump()) << ":" << ma->to_list
					<< " because dst is " << ma->to_list << std::endl;
			return;
		}
	}
	/*
		Handle restrictions and special cases of the drop action
	*/
	else if (a->getType() == IAction::Drop) {
		IDropAction *da = (IDropAction*)a.get();

		da->from_inv.applyCurrentPlayer(player->getName());

		m_inventory_mgr->setInventoryModified(da->from_inv);
		mark_player_inv_list_dirty(da->from_inv, da->from_list);

		/*
			Disable dropping items out of craftpreview
		*/
		if (da->from_list == "craftpreview") {
			infostream << "Ignoring IDropAction from "
					<< (da->from_inv.dump()) << ":" << da->from_list
					<< " because src is " << da->from_list << std::endl;
			return;
		}

		// Disallow dropping items if not allowed to interact
		if (!player_has_interact || !check_inv_access(da->from_inv))
			return;

		// Disallow dropping items if dead
		if (playersao->isDead()) {
			infostream << "Ignoring IDropAction from "
					<< (da->from_inv.dump()) << ":" << da->from_list
					<< " because player is dead." << std::endl;
			return;
		}
	}
	/*
		Handle restrictions and special cases of the craft action
	*/
	else if (a->getType() == IAction::Craft) {
		ICraftAction *ca = (ICraftAction*)a.get();

		ca->craft_inv.applyCurrentPlayer(player->getName());

		m_inventory_mgr->setInventoryModified(ca->craft_inv);
		// Note: `ICraftAction::clientApply` is empty, thus nothing to revert.

		// Disallow crafting if not allowed to interact
		if (!player_has_interact) {
			infostream << "Cannot craft: "
					<< "No interact privilege" << std::endl;
			return;
		}

		if (!check_inv_access(ca->craft_inv))
			return;
	} else {
		// Unknown action. Ignored.
		return;
	}

	// F02 step 5: the typed Rust veto for every Factuanti nodemeta edit —
	// beside check_inv_access (done per location above) and BEFORE
	// a->apply(...). Denial applies nothing; the full inventory re-send
	// repairs the client prediction (the engine's normal bad-prediction
	// repair path).
#ifdef BUILD_FACTUANTI_RUST
	if (m_factory_bridge) {
		// F10 rule U2: a craft is refused when the recipe's inputs or its
		// result are locked — the engine matches the grid (the same
		// getCraftingResult apply uses) and Rust decides the unlocks.
		if (a->getType() == IAction::Craft &&
				!factuanti::vetoCraftAction(m_factory_bridge.get(),
						m_inventory_mgr.get(), this,
						*static_cast<const ICraftAction *>(a.get()))) {
			infostream << "TOSERVER_INVENTORY_ACTION: Factuanti craft veto "
					"denied for " << player->getName() << std::endl;
			// T0.1: bounded "locked until M0" feedback. A null Rust handle
			// fails closed to an empty string (no chat), so only a genuine
			// lock produces a line; Rust dedups per reason per session.
			std::string feedback = m_factory_bridge->refusalFeedback(
					player->getName(), FACTUANTI_REFUSAL_LOCKED);
			if (!feedback.empty()) {
				SendChatMessage(peer_id, ChatMessage(
						CHATMESSAGE_TYPE_SYSTEM, utf8_to_wide(feedback)));
			}
			SendInventory(player, true);
			return;
		}
		if (!factuanti::vetoInventoryAction(m_factory_bridge.get(), a.get())) {
			infostream << "TOSERVER_INVENTORY_ACTION: Factuanti veto denied for "
					<< player->getName() << std::endl;
			// T0.1: bounded inventory/edit-veto feedback (Rust dedups).
			std::string feedback = m_factory_bridge->refusalFeedback(
					player->getName(), FACTUANTI_REFUSAL_INVENTORY_VETO);
			if (!feedback.empty()) {
				SendChatMessage(peer_id, ChatMessage(
						CHATMESSAGE_TYPE_SYSTEM, utf8_to_wide(feedback)));
			}
			SendInventory(player, true);
			return;
		}
	}
#endif

	// Guidance plan Q1: the inventory-move chokepoints feed the quest
	// counters — a crafted result leaving the craft grid, and held-count
	// snapshots of whatever lands in the main/hand lists. The source
	// stack is captured BEFORE apply: a MoveSomewhere action resolves its
	// destination slot inside apply() and restores to_i = -1, so the
	// action carries no readable slot afterwards (the unguarded
	// getItem(to_i) read past the list and crashed the server on every
	// shift-move of a crafted result — the stock client sends
	// MoveSomewhere for those).
	std::string q1_move_item;
	bool q1_move_from_craft = false;
	if (m_factory_bridge && a->getType() == IAction::Move) {
		IMoveAction *ma = (IMoveAction *) a.get();
		Inventory *dst = m_inventory_mgr->getInventory(ma->to_inv);
		if (dst && (ma->to_list == "main" || ma->to_list == "hand")) {
			q1_move_from_craft = ma->from_list == "craftresult";
			Inventory *src = m_inventory_mgr->getInventory(ma->from_inv);
			InventoryList *src_list =
					src ? src->getList(ma->from_list) : nullptr;
			if (src_list && ma->from_i >= 0 &&
					ma->from_i < static_cast<s16>(src_list->getSize())) {
				const ItemStack &src_stack = src_list->getItem(ma->from_i);
				if (!src_stack.empty())
					q1_move_item = src_stack.name;
			}
		}
	}

	// Do the action — Increment 1f + 2b (inventory-rust-authority
	// amendments A1/A2): player actions touching Factuanti container
	// positions OR player-side surfaces are decided by the Rust authority
	// (stores + rebuilt transport mirrors); the native apply runs only for
	// the engine-owned surface, and the write-through safety net below
	// syncs the store after a non-routed apply that touched a PLAYER
	// location.
	bool action_handled = false;
#ifdef BUILD_FACTUANTI_RUST
	action_handled = routedInventoryAction(a.get(), player, playersao);
#endif
	if (!action_handled)
		a->apply(m_inventory_mgr.get(), playersao, this);

	if (a->getType() == IAction::Move && m_factory_bridge) {
		IMoveAction *ma = (IMoveAction *) a.get();
		Inventory *dst = m_inventory_mgr->getInventory(ma->to_inv);
		if (dst && (ma->to_list == "main" || ma->to_list == "hand")) {
			InventoryList *list = dst->getList(ma->to_list);
			if (list) {
				if (ma->to_i >= 0 &&
						ma->to_i < static_cast<s16>(list->getSize())) {
					const ItemStack &stack = list->getItem(ma->to_i);
					if (!stack.empty()) {
						if (ma->from_list == "craftresult")
							m_factory_bridge->notifyCraft(
									player->getName(), stack.name, 1);
						m_factory_bridge->notifyInventorySnapshot(
								player->getName(), stack.name,
								stack.count);
					}
				} else if (q1_move_from_craft && !q1_move_item.empty()) {
					// MoveSomewhere: the destination slot is unknown
					// after apply — the crafted item is the captured
					// source stack. The held-count snapshot is skipped
					// (its semantics are the held count, which the
					// source count is not); the next explicit move or
					// hand swap refreshes it.
					m_factory_bridge->notifyCraft(
							player->getName(), q1_move_item, 1);
				}
			}
		}
	}

#ifdef BUILD_FACTUANTI_RUST
	// Write-through safety net (Increment 2b, amendment A2): a NON-routed
	// apply that touched a PLAYER location mutated the native mirror
	// directly — push the player's lists into the Rust store so the authority
	// never goes stale behind a native write. The craft is ROUTED at 2b-iii
	// (no longer a native exception), so this net now covers the craft
	// guard/bootstrap fallback (an unrepresentable player stays engine-owned
	// → the native craft apply → this syncs it), detached mixes and exotic
	// lists. Routed actions already rebuilt their mirrors; engine-owned-only
	// actions never touch the store.
	if (!action_handled && m_factory_bridge &&
			m_factory_bridge->isInitialized()) {
		bool touched_player = false;
		if (a->getType() == IAction::Move) {
			IMoveAction *ma = (IMoveAction *) a.get();
			touched_player =
					ma->from_inv.type == InventoryLocation::PLAYER ||
					ma->to_inv.type == InventoryLocation::PLAYER;
		} else if (a->getType() == IAction::Drop) {
			IDropAction *da = (IDropAction *) a.get();
			touched_player =
					da->from_inv.type == InventoryLocation::PLAYER;
		} else if (a->getType() == IAction::Craft) {
			ICraftAction *ca = (ICraftAction *) a.get();
			touched_player =
					ca->craft_inv.type == InventoryLocation::PLAYER;
		}
		if (touched_player)
			syncPlayerInventoryToStore(player->getName());
	}
#endif
}

#ifdef BUILD_FACTUANTI_RUST

// === Increment 1f + 2b (inventory-rust-authority amendments A1/A2): action
// routing ===
//
// Player actions on Factuanti container positions AND player-side surfaces
// are decided by the Rust authority: the stores are mutated and the native
// lists — the transport mirrors for the dig drops, the persistence and the
// batch preimages (containers) and `SendInventory` (players) — are rebuilt
// from them idempotently. The engine-owned surface (detached inventories,
// exotic lists, non-Factuanti nodemeta) keeps the native apply; the
// write-through safety net at the end of `handleCommand_InventoryAction`
// syncs the player store after any non-routed apply that touched a PLAYER
// location (the craft grid, detached mixes), so the authority never goes
// stale behind a native write.
//
// Lock/transaction discipline: the packet handlers run under the ambient
// env lock (Server::ProcessData) — the routing opens SimWriteTransaction
// scopes (env first, Rust second) for the store reads/writes and the mirror
// rebuilds. The Lua drop callbacks (item_OnDrop spawns the drop entity) and
// the post-hoc notifications run OUTSIDE those scopes — the same context as
// the native apply.
//
// Known v1 deviations (recorded in the plan §12):
// - the exact-slot swap (dragging a full stack onto an incompatible slot)
//   is honored for PLAYER↔PLAYER moves (the Rust MOVE mirrors the engine's
//   swap rule); a cross-store swap (player↔container) is still refused —
//   the container apply carries no swap semantics;
// - cross-position container→container moves are refused (unreachable from
//   a single formspec context; fail closed, no native fallback);
// - detached inventories stay engine-owned (their moves run native; the
//   safety net syncs the player side afterwards);
// - the container-side Lua inventory callbacks (nodemeta allow/notify) are
//   not fired — Lua is idle for the Factuanti surface (roadmap §2.3); the
//   item-level on_drop IS honored (it spawns the drop entity); the
//   player-side on_* notifications fire post-hoc (Q5: the allow_* gating
//   dies at 2b, the API dies at 3c);
// - rollback actions are not recorded for routed operations.

namespace {

/// List name → FFI list index (native convention: 0 = "input",
/// 1 = "output"). Any other list name is outside the routed domain.
int32_t factuantiContainerListIndex(const std::string &list)
{
	if (list == "input")
		return 0;
	if (list == "output")
		return 1;
	return -1;
}

/// Copy a list name into the 16-byte FFI buffer (NUL-terminated). False when
/// the name is outside the buffer domain — the caller fails closed (the
/// store validation would refuse the action anyway; never truncate).
bool factuantiPodName(uint8_t *dst, const std::string &name)
{
	if (name.size() > 15)
		return false;
	std::memcpy(dst, name.data(), name.size());
	dst[name.size()] = 0;
	return true;
}

/// Read one authoritative player slot: the list is read with the NATIVE size
/// as the cap (the FFI fills min(cap, list_len)) and the slot indexed at the
/// native position. False on a read failure or an out-of-range slot (fail
/// closed, never guessed).
bool factuantiReadPlayerSlot(FactoryHandle *handle,
		const std::string &player_key, InventoryList *native_list,
		s32 slot, FactoryContainerSlotPod &out)
{
	if (!native_list || slot < 0 || (u32) slot >= native_list->getSize())
		return false;
	const u32 cap = native_list->getSize();
	std::vector<FactoryContainerSlotPod> slots(cap);
	const uint32_t n = factory_player_inventory_read_locked(handle,
			player_key.c_str(), native_list->getName().c_str(),
			slots.data(), cap);
	if (n != cap)
		return false;
	out = slots[slot];
	return true;
}

} // namespace

bool Server::routedInventoryAction(InventoryAction *action,
		RemotePlayer *player, PlayerSAO *playersao)
{
	if (!m_factory_bridge || !m_factory_bridge->isInitialized() || !action)
		return false;
	FactoryHandle *handle = m_factory_bridge->getHandle();

	// Container-surface detection: a NODEMETA position owning a
	// Rust-authoritative store (machine arrays or the container store) with
	// a list in the native input/output convention.
	auto surfaces = [handle](const InventoryLocation &loc,
			const std::string &list) -> bool {
		if (loc.type != InventoryLocation::NODEMETA)
			return false;
		if (factuantiContainerListIndex(list) < 0)
			return false;
		return factory_machine_exists(handle, loc.p.X, loc.p.Y, loc.p.Z) != 0 ||
				factory_container_at(handle, loc.p.X, loc.p.Y, loc.p.Z);
	};
	// Player-surface detection (Increment 2b): a PLAYER location — the
	// access check already ran (check_inv_access), so it is the sender's
	// own inventory. Detached locations stay engine-owned (2b-ii).
	auto player_side = [](const InventoryLocation &loc) -> bool {
		return loc.type == InventoryLocation::PLAYER;
	};

	if (action->getType() == IAction::Move) {
		IMoveAction *ma = static_cast<IMoveAction *>(action);
		const bool from_c = surfaces(ma->from_inv, ma->from_list);
		const bool to_c = surfaces(ma->to_inv, ma->to_list);
		const bool from_p = player_side(ma->from_inv);
		const bool to_p = player_side(ma->to_inv);
		if (ma->from_inv.type == InventoryLocation::DETACHED ||
				ma->to_inv.type == InventoryLocation::DETACHED) {
			// Detached inventories stay engine-owned (2b-ii): the native
			// apply runs; the safety net syncs the player side afterwards.
			return false;
		}
		if (!from_c && !to_c && !from_p && !to_p)
			return false; // engine-owned surface
		if (from_c && to_c && ma->from_inv != ma->to_inv) {
			// Cross-position container→container: unreachable from a single
			// formspec context; fail closed — a native fallback would make
			// native a second decider on the container surface.
			infostream << "TOSERVER_INVENTORY_ACTION: cross-position "
					"container move refused (Increment 1f routing)"
					<< std::endl;
			SendInventory(player, true);
			return true;
		}
		return routedMoveAction(*ma, from_c, to_c, from_p, to_p, player,
				playersao);
	}
	if (action->getType() == IAction::Drop) {
		IDropAction *da = static_cast<IDropAction *>(action);
		if (surfaces(da->from_inv, da->from_list))
			return routedDropAction(*da, player, playersao);
		if (da->from_inv.type == InventoryLocation::PLAYER)
			return routedPlayerDropAction(*da, player, playersao);
		// Detached drops stay engine-owned (2b-ii).
		return false;
	}
	if (action->getType() == IAction::Craft) {
		ICraftAction *ca = static_cast<ICraftAction *>(action);
		// The craft grid is the player's (craft_inv resolved to PLAYER by
		// applyCurrentPlayer upstream); the F10 unlock gate (vetoCraftAction)
		// already ran. Increment 2b-iii routes the craft through the Rust
		// matcher; a guard/bootstrap failure falls back to the engine-owned
		// native apply (the write-through safety net then syncs the store).
		if (ca->craft_inv.type == InventoryLocation::PLAYER)
			return routedCraftAction(*ca, player, playersao);
		return false;
	}
	// Future types: engine-owned.
	return false;
}

bool Server::routedMoveAction(IMoveAction &ma, bool from_c, bool to_c,
		bool from_p, bool to_p, RemotePlayer *player, PlayerSAO *playersao)
{
	FactoryHandle *handle = m_factory_bridge->getHandle();
	const std::string player_key = player->getName();

	// Refusal path: repair the client prediction; never fall through to the
	// native apply (it would be a second decider on the routed surface).
	auto refuse = [this, player](const char *why) {
		infostream << "TOSERVER_INVENTORY_ACTION: routed move refused: "
				<< why << std::endl;
		SendInventory(player, true);
	};

	// The routed domain guard: every side must be player-side or a container
	// surface. An engine-owned side (a non-Factuanti nodemeta container, an
	// exotic list) paired with a routed side is outside the routing — fail
	// closed: never bootstrapping a store from a foreign inventory, and the
	// native fallback would make native a second decider on the container
	// surface. (Unreachable on the Factuanti-native game — the inventory
	// surface is the player + the Factuanti containers.)
	if ((!from_p && !from_c) || (!to_p && !to_c)) {
		refuse("source or destination surface is engine-owned");
		return true;
	}

	// The destination slot addressing: moveSomewhere resolves inside the
	// store rules (to_slot -1 = merge/first-empty — the engine's
	// moveSomewhere distribution, never a swap); an exact slot is exact.
	const s16 to_slot = ma.move_somewhere ? -1 : ma.to_i;

	if (from_p && to_p) {
		// === PLAYER <-> PLAYER (Increment 2b) =============================
		// One authoritative MOVE (the Rust rules mirror the engine: the
		// partial fit, the merge/first-empty distribution and the exact-slot
		// swap); the native mirror is rebuilt from the store afterwards.
		Inventory *inv = m_inventory_mgr->getInventory(ma.from_inv);
		if (!inv) {
			refuse("source inventory missing");
			return true;
		}
		// The store may only be trusted when it can represent the whole
		// inventory: an unrepresentable item would make the write-through
		// skip the list and a routed read trust a stale slot (the craft-fill
		// stall). Fail safe to the engine-owned native apply.
		if (!factuanti::playerInventoryRepresentable(inv))
			return false;
		FactoryPlayerActionResultPod res = {};
		ItemStack swap_item;
		{
			factuanti::SimWriteTransaction tx(handle);
			if (!tx.isOpen()) {
				refuse("write transaction refused");
				return true;
			}
			// The lazy bootstrap: the store is born from the CURRENT native
			// state (native == store at birth). A bootstrap failure (a
			// registry-unknown item) leaves the player engine-owned: the
			// native apply runs (false — the caller does not skip it).
			if (!factuanti::bootstrapPlayerStore(handle, inv, player_key)) {
				infostream << "TOSERVER_INVENTORY_ACTION: player '"
						<< player_key << "' stays engine-owned "
						"(bootstrap refused)" << std::endl;
				return false;
			}
			InventoryList *src_list = inv->getList(ma.from_list);
			InventoryList *dst_list = inv->getList(ma.to_list);
			if (!src_list || !dst_list) {
				refuse("source or destination list missing");
				return true;
			}
			// The authoritative source slot.
			FactoryContainerSlotPod src = {};
			if (!factuantiReadPlayerSlot(handle, player_key, src_list,
					ma.from_i, src)) {
				refuse("source slot unreadable");
				return true;
			}
			if (src.item_id == 0 || src.count == 0) {
				// Empty source: the engine no-ops silently (parity).
				return true;
			}
			const u16 src_count = (u16) src.count;
			const u16 want = ma.count
					? (ma.count < src_count ? ma.count : src_count)
					: src_count;
			FactoryPlayerActionPod pod = {};
			pod.action = FACTUANTI_PLAYER_ACTION_MOVE;
			if (!factuantiPodName(pod.from_list, ma.from_list) ||
					!factuantiPodName(pod.to_list, ma.to_list)) {
				refuse("list name outside the FFI buffer");
				return true;
			}
			pod.from_slot = ma.from_i;
			pod.to_slot = to_slot;
			pod.count = want;
			const bool applied =
					m_factory_bridge->applyPlayerInventoryActionLocked(
							player_key.c_str(), pod, res) &&
					res.status == FACTUANTI_PLAYER_STATUS_APPLIED;
			if (applied)
				factuanti::rebuildPlayerMirror(handle, inv, player_key,
						m_itemdef);
			if (!applied) {
				refuse("player store refused the move");
				return true;
			}
			if (res.swapped) {
				// The engine re-reads the source slot after the exchange
				// (it now holds the exchanged stack) for the notification.
				FactoryContainerSlotPod dst_slot = {};
				if (factuantiReadPlayerSlot(handle, player_key, src_list,
						ma.from_i, dst_slot) &&
						dst_slot.item_id != 0 && dst_slot.count != 0 &&
						dst_slot.item_id <= UINT16_MAX &&
						dst_slot.wear <= UINT16_MAX) {
					const char *name = factory_item_name(
							(uint16_t) dst_slot.item_id);
					if (name)
						swap_item = ItemStack(name, (u16) dst_slot.count,
								(u16) dst_slot.wear, m_itemdef);
				}
			}
		}
		// Post-hoc notification (Q5: the allow_* gating dies at 2b; the
		// on_* reports stay until Increment 3). The same-inventory move
		// reports the moved count — and the exchanged stack for a swap. A
		// zero-count move reports nothing (the engine's parity: a fully
		// disallowed move never reaches the notifications).
		if (res.moved > 0) {
			ma.onMove((int) res.moved, playersao);
			if (res.swapped && !swap_item.empty())
				ma.onMove((int) swap_item.count, playersao);
		}
		if (res.swapped) {
			// The client cannot predict the swap (its clientApply carries
			// no swap semantics) — repair the prediction.
			SendInventory(player, true);
		}
		return true;
	}

	if (!from_c && to_c) {
		// === PUT: player -> container =====================================
		// The container decides first (rejection-safe order: the container
		// PUT clamps to its own capacity, then the player store gives
		// exactly what the container took — no compensation needed).
		Inventory *src_inv = m_inventory_mgr->getInventory(ma.from_inv);
		if (!src_inv) {
			refuse("source inventory missing");
			return true;
		}
		// The player side must be representable for the store to stay in
		// sync; the container side stays authoritative, but a native fallback
		// here would make native a second decider on the container surface —
		// fail closed (refuse + repair).
		if (!factuanti::playerInventoryRepresentable(src_inv)) {
			refuse("player inventory holds unrepresentable items");
			return true;
		}
		const int32_t to_li = factuantiContainerListIndex(ma.to_list);
		FactoryContainerActionResultPod cres = {};
		bool capplied = false;
		{
			factuanti::SimWriteTransaction tx(handle);
			if (!tx.isOpen()) {
				refuse("write transaction refused");
				return true;
			}
			if (!factuanti::bootstrapPlayerStore(handle, src_inv,
					player_key)) {
				infostream << "TOSERVER_INVENTORY_ACTION: player '"
						<< player_key << "' stays engine-owned "
						"(bootstrap refused)" << std::endl;
				return false;
			}
			InventoryList *src_list = src_inv->getList(ma.from_list);
			if (!src_list) {
				refuse("source list missing");
				return true;
			}
			// The authoritative source slot (the store carries the registry
			// identity — no name round-trip).
			FactoryContainerSlotPod src = {};
			if (!factuantiReadPlayerSlot(handle, player_key, src_list,
					ma.from_i, src)) {
				refuse("source slot unreadable");
				return true;
			}
			if (src.item_id == 0 || src.count == 0) {
				// Empty source: the engine no-ops silently (parity).
				return true;
			}
			const u16 src_count = (u16) src.count;
			const u16 want = ma.count
					? (ma.count < src_count ? ma.count : src_count)
					: src_count;
			FactoryContainerActionPod cpod = {};
			cpod.action = FACTUANTI_CONTAINER_ACTION_PUT;
			cpod.from_list = -1; // player-side source (the store supplies it)
			cpod.from_slot = -1;
			cpod.to_list = to_li;
			cpod.to_slot = ma.move_somewhere ? -1 : ma.to_i;
			cpod.item_id = src.item_id;
			cpod.count = want;
			cpod.wear = src.wear;
			capplied = m_factory_bridge->applyContainerPlayerActionLocked(
					ma.to_inv.p, player_key.c_str(), cpod, cres) &&
					cres.status == FACTUANTI_CONTAINER_STATUS_APPLIED;
			if (capplied)
				factuanti::rebuildContainerMirror(handle, m_env->getMap(),
						ma.to_inv.p, m_itemdef);
			if (!capplied) {
				refuse("container refused the put (capacity/compatibility)");
				return true;
			}
			if (cres.moved == 0) {
				// The container placed nothing (incompatible exact slot):
				// the player keeps the stack — clean refusal, repair.
				refuse("container refused the put");
				return true;
			}
			// The player store gives exactly what the container took.
			FactoryPlayerActionPod ppod = {};
			ppod.action = FACTUANTI_PLAYER_ACTION_TAKE;
			if (!factuantiPodName(ppod.from_list, ma.from_list)) {
				refuse("list name outside the FFI buffer");
				return true;
			}
			ppod.from_slot = ma.from_i;
			ppod.count = cres.moved;
			FactoryPlayerActionResultPod pres = {};
			const bool pplied =
					m_factory_bridge->applyPlayerInventoryActionLocked(
							player_key.c_str(), ppod, pres) &&
					pres.status == FACTUANTI_PLAYER_STATUS_APPLIED;
			if (!pplied || pres.moved != cres.moved) {
				// Unreachable under the shared rules (the slot holds at
				// least `cres.moved`): a divergence would DUPLICATE items —
				// logged loudly, never silently kept.
				errorstream << "Factuanti: routed put divergence ("
						<< pres.moved << " taken vs " << cres.moved
						<< " placed)" << std::endl;
			}
			factuanti::rebuildPlayerMirror(handle, src_inv, player_key,
					m_itemdef);
		}
		// Post-hoc notification (player side; the container-side nodemeta
		// callbacks stay unfired — Lua is idle for the Factuanti surface).
		{
			ItemStack taken;
			if (cres.moved_item_id <= UINT16_MAX &&
					cres.moved_wear <= UINT16_MAX) {
				const char *name =
						factory_item_name((uint16_t) cres.moved_item_id);
				if (name)
					taken = ItemStack(name, (u16) cres.moved,
							(u16) cres.moved_wear, m_itemdef);
			}
			if (!taken.empty())
				ma.onTake(taken, playersao);
		}
		if (cres.leftover > 0) {
			// Partial fit: the client predicted the whole drag — repair.
			SendInventory(player, true);
		}
		return true;
	}

	if (from_c && !to_c) {
		// === TAKE: container -> player ====================================
		// The container gives, the player store accepts what fits, and any
		// remainder goes BACK to the container source slot (identical
		// item+wear — the merge rule accepts it; the slot held it a moment
		// ago). One transaction: the cross-store move is atomic.
		Inventory *dst_inv = m_inventory_mgr->getInventory(ma.to_inv);
		if (!dst_inv) {
			refuse("destination inventory missing");
			return true;
		}
		// The player side must be representable for the store to stay in
		// sync; the container side stays authoritative, but a native fallback
		// here would make native a second decider on the container surface —
		// fail closed (refuse + repair).
		if (!factuanti::playerInventoryRepresentable(dst_inv)) {
			refuse("player inventory holds unrepresentable items");
			return true;
		}
		// Destination bounds BEFORE any mutation (the engine checks the
		// destination slot up front — a malformed out-of-range slot must
		// not leave the container's take applied with the player never
		// receiving it).
		InventoryList *dst_list = dst_inv->getList(ma.to_list);
		if (!dst_list || (ma.to_i >= 0 &&
				(u32) ma.to_i >= dst_list->getSize())) {
			refuse("destination list/slot missing");
			return true;
		}
		const int32_t from_li = factuantiContainerListIndex(ma.from_list);
		// The authoritative source slot, read from the Rust store.
		FactoryContainerInfoPod info = {};
		FactoryContainerSlotPod src = {};
		bool have_source = false;
		ItemStack placed;
		{
			factuanti::SimWriteTransaction tx(handle);
			if (!tx.isOpen()) {
				refuse("write transaction refused");
				return true;
			}
			if (!factory_container_info(handle, ma.from_inv.p.X,
					ma.from_inv.p.Y, ma.from_inv.p.Z, &info) ||
					from_li < 0 || (u32) from_li >= info.list_count) {
				refuse("source list outside the store");
				return true;
			}
			if (ma.from_i < 0 || (u32) ma.from_i >= info.sizes[from_li]) {
				refuse("source slot out of range");
				return true;
			}
			const uint32_t n = factory_read_container_locked(handle,
					ma.from_inv.p.X, ma.from_inv.p.Y, ma.from_inv.p.Z,
					from_li, &src, 1);
			if (n != 1) {
				refuse("source slot unreadable");
				return true;
			}
			have_source = (src.item_id != 0 && src.count != 0);
			if (!have_source) {
				// Empty source: the engine no-ops silently (parity).
				return true;
			}
			const u32 src_count = src.count;
			const u32 want = ma.count
					? (ma.count < src_count ? ma.count : src_count)
					: src_count;
			// The container decides first.
			FactoryContainerActionPod cpod = {};
			cpod.action = FACTUANTI_CONTAINER_ACTION_TAKE;
			cpod.from_list = from_li;
			cpod.from_slot = ma.from_i;
			cpod.to_list = -1;
			cpod.to_slot = -1;
			cpod.count = want;
			FactoryContainerActionResultPod cres = {};
			const bool capplied =
					m_factory_bridge->applyContainerPlayerActionLocked(
							ma.from_inv.p, player_key.c_str(), cpod, cres) &&
					cres.status == FACTUANTI_CONTAINER_STATUS_APPLIED;
			if (!capplied || cres.moved == 0) {
				refuse("container refused the take");
				return true;
			}
			factuanti::rebuildContainerMirror(handle, m_env->getMap(),
					ma.from_inv.p, m_itemdef);
			// The player store accepts what fits.
			FactoryPlayerActionPod ppod = {};
			ppod.action = FACTUANTI_PLAYER_ACTION_PUT;
			if (!factuantiPodName(ppod.to_list, ma.to_list)) {
				refuse("list name outside the FFI buffer");
				return true;
			}
			ppod.to_slot = to_slot;
			ppod.item_id = cres.moved_item_id;
			ppod.count = cres.moved;
			ppod.wear = cres.moved_wear;
			FactoryPlayerActionResultPod pres = {};
			const bool pplied =
					m_factory_bridge->applyPlayerInventoryActionLocked(
							player_key.c_str(), ppod, pres) &&
					pres.status == FACTUANTI_PLAYER_STATUS_APPLIED;
			if (!pplied) {
				// The player store refused: undo the container's take (the
				// items go back to the source slot — the exact-slot merge
				// accepts the identical item+wear, the capacity is
				// guaranteed) — never limbo.
				FactoryContainerActionPod upod = {};
				upod.action = FACTUANTI_CONTAINER_ACTION_PUT;
				upod.from_list = -1;
				upod.from_slot = -1;
				upod.to_list = from_li;
				upod.to_slot = ma.from_i;
				upod.item_id = cres.moved_item_id;
				upod.count = cres.moved;
				upod.wear = cres.moved_wear;
				FactoryContainerActionResultPod ures = {};
				if (!m_factory_bridge->applyContainerPlayerActionLocked(
						ma.from_inv.p, player_key.c_str(), upod, ures) ||
						ures.status != FACTUANTI_CONTAINER_STATUS_APPLIED) {
					errorstream << "Factuanti: routed take undo failed — "
							"divergence, investigate" << std::endl;
				}
				factuanti::rebuildContainerMirror(handle, m_env->getMap(),
						ma.from_inv.p, m_itemdef);
				refuse("player store refused the put");
				return true;
			}
			if (pres.leftover > 0) {
				// The player could not take all: the remainder goes back to
				// the container source slot (the exact-slot merge accepts
				// the identical item+wear; the capacity is guaranteed — the
				// slot held the stack a moment ago).
				FactoryContainerActionPod bpod = {};
				bpod.action = FACTUANTI_CONTAINER_ACTION_PUT;
				bpod.from_list = -1;
				bpod.from_slot = -1;
				bpod.to_list = from_li;
				bpod.to_slot = ma.from_i;
				bpod.item_id = cres.moved_item_id;
				bpod.count = pres.leftover;
				bpod.wear = cres.moved_wear;
				FactoryContainerActionResultPod Bres = {};
				const bool bplied =
						m_factory_bridge->applyContainerPlayerActionLocked(
								ma.from_inv.p, player_key.c_str(), bpod,
								Bres) &&
						Bres.status == FACTUANTI_CONTAINER_STATUS_APPLIED;
				if (!bplied || Bres.moved != pres.leftover) {
					errorstream << "Factuanti: routed take put-back "
							"divergence (" << Bres.moved << " vs "
							<< pres.leftover << ")" << std::endl;
				}
			}
			factuanti::rebuildPlayerMirror(handle, dst_inv, player_key,
					m_itemdef);
			// The placed stack identity for the notification (fired OUTSIDE
			// the transaction scope — the Lua discipline).
			if (pres.moved > 0 && pres.moved_item_id <= UINT16_MAX &&
					pres.moved_wear <= UINT16_MAX) {
				const char *name =
						factory_item_name((uint16_t) pres.moved_item_id);
				if (name)
					placed = ItemStack(name, (u16) pres.moved,
							(u16) pres.moved_wear, m_itemdef);
			}
		}
		if (!placed.empty())
			ma.onPut(placed, playersao);
		return true;
	}

	// === MOVE: container -> container, same position ======================
	const int32_t from_li = factuantiContainerListIndex(ma.from_list);
	bool applied = false;
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			refuse("write transaction refused");
			return true;
		}
		// "count=0 means everything": resolve the source slot from the
		// store before building the op.
		FactoryContainerInfoPod info = {};
		if (!factory_container_info(handle, ma.from_inv.p.X, ma.from_inv.p.Y,
				ma.from_inv.p.Z, &info) ||
				from_li < 0 || (u32) from_li >= info.list_count ||
				ma.from_i < 0 || (u32) ma.from_i >= info.sizes[from_li]) {
			refuse("source addressing outside the store");
			return true;
		}
		FactoryContainerSlotPod slotpod = {};
		if (factory_read_container_locked(handle, ma.from_inv.p.X,
				ma.from_inv.p.Y, ma.from_inv.p.Z, from_li, &slotpod,
				1) != 1) {
			refuse("source slot unreadable");
			return true;
		}
		if (slotpod.count == 0) {
			// Empty source: the engine no-ops silently (parity).
			return true;
		}
		const u32 want = ma.count
				? (ma.count < slotpod.count ? ma.count : slotpod.count)
				: slotpod.count;
		FactoryContainerActionPod pod = {};
		pod.action = FACTUANTI_CONTAINER_ACTION_MOVE;
		pod.from_list = from_li;
		pod.from_slot = ma.from_i;
		pod.to_list = factuantiContainerListIndex(ma.to_list);
		pod.to_slot = ma.move_somewhere ? -1 : ma.to_i;
		pod.count = want;
		FactoryContainerActionResultPod res = {};
		applied = m_factory_bridge->applyContainerPlayerActionLocked(
				ma.from_inv.p, player_key.c_str(), pod, res) &&
				res.status == FACTUANTI_CONTAINER_STATUS_APPLIED;
		if (applied)
			factuanti::rebuildContainerMirror(handle, m_env->getMap(),
					ma.from_inv.p, m_itemdef);
	}
	if (!applied) {
		refuse("container refused the move");
		return true;
	}
	return true;
}

bool Server::routedDropAction(IDropAction &da, RemotePlayer *player,
		PlayerSAO *playersao)
{
	FactoryHandle *handle = m_factory_bridge->getHandle();
	const v3s16 pos = da.from_inv.p;
	const int32_t list_index = factuantiContainerListIndex(da.from_list);

	// Drop refusals are silent on a nodemeta source (the native apply
	// reverts the prediction only for PLAYER sources) — log, stay handled.

	// The authoritative source slot (scope 1).
	FactoryContainerInfoPod info = {};
	ItemStack src_stack;
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			errorstream << "Factuanti: routed drop: write transaction "
					"refused" << std::endl;
			return true;
		}
		if (!factory_container_info(handle, pos.X, pos.Y, pos.Z, &info) ||
				list_index < 0 || (u32) list_index >= info.list_count ||
				da.from_i < 0 || (u32) da.from_i >= info.sizes[list_index]) {
			infostream << "Factuanti: routed drop: source addressing "
					"outside the store" << std::endl;
			return true;
		}
		FactoryContainerSlotPod slotpod = {};
		if (factory_read_container_locked(handle, pos.X, pos.Y, pos.Z,
				list_index, &slotpod, 1) != 1) {
			infostream << "Factuanti: routed drop: source slot unreadable"
					<< std::endl;
			return true;
		}
		if (slotpod.item_id != 0 && slotpod.count != 0 &&
				slotpod.item_id <= UINT16_MAX && slotpod.wear <= UINT16_MAX) {
			const char *name = factory_item_name((uint16_t) slotpod.item_id);
			if (name)
				src_stack = ItemStack(name, slotpod.count,
						(u16) slotpod.wear, m_itemdef);
		}
	}
	if (src_stack.empty()) {
		infostream << "Factuanti: routed drop: source item not found"
				<< std::endl;
		return true;
	}

	// The native callback sequence (OUTSIDE the transaction scopes — the
	// ambient env lock matches the native apply context). The callbacks go
	// through the SAME script interface the native apply uses (the
	// PLAYER_TO_SA pattern: getEnv()->getScriptIface()). The item-level
	// on_drop spawns the drop entity (builtin core.item_drop) and returns
	// the count remaining in the drop stack.
	u16 take_count = da.count
			? (da.count < src_stack.count ? da.count : src_stack.count)
			: src_stack.count;
	const int src_can_take = playersao->getEnv()->getScriptIface()
			->nodemeta_inventory_AllowTake(da, src_stack, playersao);
	if (src_can_take != -1 && (u32) src_can_take < take_count)
		take_count = (u16) src_can_take;
	if (take_count == 0) {
		infostream << "Factuanti: routed drop: no take allowed" << std::endl;
		return true;
	}
	ItemStack item1 = src_stack;
	item1.count = take_count;
	item1.count = playersao->getEnv()->getScriptIface()
			->item_OnDrop(item1, playersao, playersao->getBasePosition());
	const int actually_dropped =
			std::max(0, (int) take_count - (int) item1.count);
	if (actually_dropped == 0) {
		infostream << "Factuanti: routed drop: actually dropped no items"
				<< std::endl;
		return true;
	}

	// The authoritative removal (scope 2) + mirror rebuild.
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			errorstream << "Factuanti: routed drop: write transaction "
					"refused — the drop entity was already spawned; "
					"divergence, investigate" << std::endl;
			return true;
		}
		FactoryContainerActionPod pod = {};
		pod.action = FACTUANTI_CONTAINER_ACTION_TAKE;
		pod.from_list = list_index;
		pod.from_slot = da.from_i;
		pod.to_list = -1;
		pod.to_slot = -1;
		pod.count = (u16) actually_dropped;
		FactoryContainerActionResultPod res = {};
		const bool ok =
				m_factory_bridge->applyContainerPlayerActionLocked(pos,
						player->getName().c_str(), pod, res) &&
				res.status == FACTUANTI_CONTAINER_STATUS_APPLIED;
		if (!ok) {
			errorstream << "Factuanti: routed drop: container refused the "
					"removal — divergence, investigate" << std::endl;
		} else if (res.moved != (u32) actually_dropped) {
			errorstream << "Factuanti: routed drop removal divergence ("
					<< res.moved << " moved vs " << actually_dropped
					<< " expected)" << std::endl;
		}
		factuanti::rebuildContainerMirror(handle, m_env->getMap(), pos,
				m_itemdef);
	}
	// nodemeta_inventory_OnTake: skipped — Lua is idle for the Factuanti
	// container surface (roadmap §2.3; Increment 3 removes the Lua surface
	// entirely). Rollback recording: skipped (v1 limitation — rollback does
	// not cover Rust-owned container content until the rollback
	// integration).
	return true;
}

bool Server::routedPlayerDropAction(IDropAction &da, RemotePlayer *player,
		PlayerSAO *playersao)
{
	FactoryHandle *handle = m_factory_bridge->getHandle();
	const std::string player_key = player->getName();
	Inventory *inv = m_inventory_mgr->getInventory(da.from_inv);
	if (!inv)
		return false; // no inventory: the native apply would fail too
	// The store may only be trusted when it can represent the whole
	// inventory (an unrepresentable item would stale the list); fail safe
	// to the native drop apply.
	if (!factuanti::playerInventoryRepresentable(inv))
		return false;

	// The authoritative source slot (scope 1) + the lazy bootstrap. A
	// bootstrap failure (registry-unknown items) leaves the player
	// engine-owned: the native apply runs (false — the caller does not
	// skip it).
	ItemStack src_stack;
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			errorstream << "Factuanti: routed player drop: write "
					"transaction refused" << std::endl;
			return true;
		}
		if (!factuanti::bootstrapPlayerStore(handle, inv, player_key)) {
			infostream << "Factuanti: routed player drop: player '"
					<< player_key << "' stays engine-owned "
					"(bootstrap refused)" << std::endl;
			return false;
		}
		InventoryList *list = inv->getList(da.from_list);
		FactoryContainerSlotPod slotpod = {};
		if (!list || !factuantiReadPlayerSlot(handle, player_key, list,
				da.from_i, slotpod)) {
			infostream << "Factuanti: routed player drop: source slot "
					"unreadable" << std::endl;
			return true;
		}
		if (slotpod.item_id != 0 && slotpod.count != 0 &&
				slotpod.item_id <= UINT16_MAX && slotpod.wear <= UINT16_MAX) {
			const char *name = factory_item_name((uint16_t) slotpod.item_id);
			if (name)
				src_stack = ItemStack(name, (u16) slotpod.count,
						(u16) slotpod.wear, m_itemdef);
		}
	}
	if (src_stack.empty()) {
		// Empty source: the engine no-ops silently (parity).
		infostream << "Factuanti: routed player drop: source item not found"
				<< std::endl;
		return true;
	}

	// The native callback sequence (OUTSIDE the transaction scopes — the
	// ambient env lock matches the native apply context). The player
	// allow_* gating is DEAD per Q5 (the Lua callbacks lose gating
	// authority at 2b); the item-level on_drop IS honored — it spawns the
	// drop entity (builtin core.item_drop) and returns the count remaining
	// in the drop stack.
	u16 take_count = da.count
			? (da.count < src_stack.count ? da.count : src_stack.count)
			: src_stack.count;
	ItemStack item1 = src_stack;
	item1.count = take_count;
	item1.count = playersao->getEnv()->getScriptIface()
			->item_OnDrop(item1, playersao, playersao->getBasePosition());
	const int actually_dropped =
			std::max(0, (int) take_count - (int) item1.count);
	if (actually_dropped == 0) {
		// Spawn failure: nothing removed (fail-closed). The native apply
		// reverts the prediction for PLAYER sources — repair the client.
		infostream << "Factuanti: routed player drop: actually dropped no "
				"items" << std::endl;
		SendInventory(player, true);
		return true;
	}

	// The authoritative removal (scope 2) + mirror rebuild.
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			errorstream << "Factuanti: routed player drop: write "
					"transaction refused — the drop entity was already "
					"spawned; divergence, investigate" << std::endl;
			return true;
		}
		FactoryPlayerActionPod pod = {};
		pod.action = FACTUANTI_PLAYER_ACTION_TAKE;
		if (!factuantiPodName(pod.from_list, da.from_list)) {
			errorstream << "Factuanti: routed player drop: list name "
					"outside the FFI buffer — divergence, investigate"
					<< std::endl;
			return true;
		}
		pod.from_slot = da.from_i;
		pod.count = (u32) actually_dropped;
		FactoryPlayerActionResultPod res = {};
		const bool ok =
				m_factory_bridge->applyPlayerInventoryActionLocked(
						player_key.c_str(), pod, res) &&
				res.status == FACTUANTI_PLAYER_STATUS_APPLIED;
		if (!ok) {
			errorstream << "Factuanti: routed player drop: store refused "
					"the removal — divergence, investigate" << std::endl;
		} else if (res.moved != (u32) actually_dropped) {
			errorstream << "Factuanti: routed player drop removal "
					"divergence (" << res.moved << " moved vs "
					<< actually_dropped << " expected)" << std::endl;
		}
		factuanti::rebuildPlayerMirror(handle, inv, player_key, m_itemdef);
	}

	return true;
}

bool Server::routedCraftAction(ICraftAction &ca, RemotePlayer *player,
		PlayerSAO *playersao)
{
	FactoryHandle *handle = m_factory_bridge->getHandle();
	const std::string player_key = player->getName();
	Inventory *inv = m_inventory_mgr->getInventory(ca.craft_inv);
	if (!inv)
		return false; // no inventory: the native apply would fail too

	// The store may only be trusted when it can represent the whole
	// inventory (an unrepresentable item would stale the grid/result lists
	// the craft mutates); fail safe to the engine-owned native apply.
	if (!factuanti::playerInventoryRepresentable(inv))
		return false;

	InventoryList *grid = inv->getList("craft");
	InventoryList *result = inv->getList("craftresult");
	if (!grid || !result || result->getSize() < 1)
		return false; // native parity: ICraftAction::apply FAILs the same way

	// The lazy bootstrap (first routed touch): the store is born from the
	// CURRENT native state (native == store at birth). A bootstrap failure
	// leaves the player engine-owned: the native apply runs.
	{
		factuanti::SimWriteTransaction tx(handle);
		if (!tx.isOpen()) {
			errorstream << "Factuanti: routed craft: write transaction "
					"refused" << std::endl;
			return true;
		}
		if (!factuanti::bootstrapPlayerStore(handle, inv, player_key)) {
			infostream << "Factuanti: routed craft: player '" << player_key
					<< "' stays engine-owned (bootstrap refused)"
					<< std::endl;
			return false;
		}
	}

	// The craft loop — the engine's ICraftAction::apply ordering, per craft:
	// predict (read-only) → item_CraftPredict → the pre-consume grid snapshot
	// → apply (re-match + the craftresult[0] full-fit gate + consume + add) →
	// item_OnCraft (with the snapshot) → the actionstream log. count=0 means
	// "craft as much as possible" (the engine's parity: count_remaining never
	// reaches its break). The Lua callbacks run OUTSIDE the transaction
	// scopes (the ambient env lock matches the native apply context).
	u32 crafted_total = 0;
	const u32 limit = ca.count;
	while (limit == 0 || crafted_total < limit) {
		// Scope A: the read-only predict.
		FactoryPlayerCraftResultPod pred = {};
		bool matched = false;
		{
			factuanti::SimWriteTransaction tx(handle);
			if (!tx.isOpen()) {
				errorstream << "Factuanti: routed craft: write "
						"transaction refused — stopping the loop"
						<< std::endl;
				break;
			}
			matched = m_factory_bridge->craftPredictLocked(player_key, pred) &&
					pred.status == FACTUANTI_CRAFT_STATUS_MATCHED;
		}
		if (!matched)
			break; // no recipe (or the grid emptied) — the loop ends

		// The predicted output identity → the item_CraftPredict callback.
		ItemStack predicted;
		if (pred.output_item_id <= UINT16_MAX &&
				pred.output_count <= UINT16_MAX &&
				pred.output_wear <= UINT16_MAX) {
			const char *name =
					factory_item_name((uint16_t) pred.output_item_id);
			if (name)
				predicted = ItemStack(name, (u16) pred.output_count,
						(u16) pred.output_wear, m_itemdef);
		}
		if (predicted.empty()) {
			errorstream << "Factuanti: routed craft: the predicted output "
					"id " << pred.output_item_id << " does not resolve — "
					"stopping" << std::endl;
			break;
		}
		playersao->getEnv()->getScriptIface()->item_CraftPredict(
				predicted, playersao, grid);

		// The pre-consume grid snapshot (the engine's saved_craft_list —
		// taken after CraftPredict, before the consume).
		InventoryList saved_craft_list = *grid;

		// Scope B: the apply (re-match + fit gate + consume + add) + the
		// mirror rebuild.
		FactoryPlayerCraftResultPod res = {};
		bool applied = false;
		{
			factuanti::SimWriteTransaction tx(handle);
			if (!tx.isOpen()) {
				errorstream << "Factuanti: routed craft: write "
						"transaction refused — stopping the loop"
						<< std::endl;
				break;
			}
			applied = m_factory_bridge->craftApplyLocked(player_key, res) &&
					res.status == FACTUANTI_CRAFT_STATUS_APPLIED;
			if (applied)
				factuanti::rebuildPlayerMirror(handle, inv, player_key,
						m_itemdef);
		}
		if (!applied) {
			// The result slot is full (or the re-match diverged): the engine
			// breaks here (the fit gate precedes the consume).
			break;
		}
		if (res.replacement_count > 0) {
			// The Factuanti registry defines no replacement items — a
			// non-zero count is a content bug; the engine's replacement →
			// main → drop path is not carried (logged, never guessed).
			errorstream << "Factuanti: routed craft: unexpected "
					"replacement_count " << res.replacement_count
					<< " — investigate" << std::endl;
		}

		// The crafted output identity (the APPLY's re-match — what was
		// actually consumed/added) → item_OnCraft + the log.
		ItemStack crafted;
		if (res.output_item_id <= UINT16_MAX &&
				res.output_count <= UINT16_MAX &&
				res.output_wear <= UINT16_MAX) {
			const char *name =
					factory_item_name((uint16_t) res.output_item_id);
			if (name)
				crafted = ItemStack(name, (u16) res.output_count,
						(u16) res.output_wear, m_itemdef);
		}
		if (crafted.empty())
			crafted = predicted; // defensive: the apply matched the predict

		playersao->getEnv()->getScriptIface()->item_OnCraft(
				crafted, playersao, &saved_craft_list);

		actionstream << playersao->getDescription() << " crafts "
				<< crafted.getItemString() << std::endl;

		crafted_total++;
	}
	// No explicit SendInventory: the native craft relies on the same
	// mechanism — the pre-apply setInventoryModified (handleCommand
	// _InventoryAction) + the rebuild's changeItem dirtying make
	// ServerEnvironment::step send the incremental update. The client does
	// not predict the craft (ICraftAction::clientApply is empty), so a
	// no-craft (no match / result full) leaves it consistent without a send.
	return true;
}

void Server::syncPlayerInventoryToStore(const std::string &player_name)
{
	if (!m_factory_bridge || !m_factory_bridge->isInitialized())
		return;
	FactoryHandle *handle = m_factory_bridge->getHandle();
	if (!factory_player_inventory_at(handle, player_name.c_str()))
		return; // the bootstrap has not run — nothing to sync
	RemotePlayer *player = m_env->getPlayer(player_name);
	if (!player)
		return;
	factuanti::pushPlayerListsToStore(handle, &player->inventory,
			player_name);
}

// === Rust-decided add adapter for the builtin pickup bridge (Increment 2c) ===
//
// Thin wrapper resolving the player + the bridge handle; the decision logic
// lives in the factuanti namespace adapter (machine_inventory.cpp — the
// testable unit). True = the store applied the operation (the mirror is
// rebuilt from it — the caller must NOT run the engine path); false = fall
// back to the engine path + the write-through sync.

bool Server::adapterAddItem(const std::string &player_name,
		const std::string &listname, const ItemStack &item,
		ItemStack &leftover_out)
{
	if (!m_factory_bridge || !m_factory_bridge->isInitialized())
		return false;
	RemotePlayer *player = m_env->getPlayer(player_name);
	if (!player)
		return false;
	return factuanti::routePlayerAddItem(m_factory_bridge->getHandle(),
			&player->inventory, player_name, listname, item, m_itemdef,
			leftover_out);
}

#endif // BUILD_FACTUANTI_RUST

void Server::handleCommand_ChatMessage(NetworkPacket* pkt)
{
	std::wstring message;
	*pkt >> message;

	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	const auto &name = player->getName();

	std::wstring answer_to_sender = handleChat(name, message, true, player);
	if (!answer_to_sender.empty()) {
		// Send the answer to sender
		SendChatMessage(peer_id, ChatMessage(CHATMESSAGE_TYPE_SYSTEM,
			answer_to_sender));
	}
}

void Server::handleCommand_Damage(NetworkPacket* pkt)
{
	u16 damage;

	*pkt >> damage;

	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	if (!playersao->isImmortal()) {
		if (playersao->isDead()) {
			verbosestream << "Server: "
				"Ignoring damage as player " << player->getName()
				<< " is already dead" << std::endl;
			return;
		}

		actionstream << player->getName() << " damaged by "
				<< (int)damage << " hp at " << (playersao->getBasePosition() / BS)
				<< std::endl;

		PlayerHPChangeReason reason(PlayerHPChangeReason::FALL);
		playersao->setHP((s32)playersao->getHP() - (s32)damage, reason, true);
	}
}

void Server::handleCommand_PlayerItem(NetworkPacket* pkt)
{
	if (pkt->getSize() < 2)
		return;

	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	u16 item;

	*pkt >> item;

	if (player->getMaxHotbarItemcount() == 0) {
		return; // ignore silently
	} else if (item >= player->getMaxHotbarItemcount()) {
		actionstream << "Player " << player->getName()
			<< " tried to access item=" << item
			<< " out of hotbar_itemcount="
			<< player->getMaxHotbarItemcount()
			<< "; ignoring." << std::endl;
		return;
	}

	playersao->getPlayer()->setWieldIndex(item);

	// Guidance plan G1: refresh the held-item HUD after a hand swap.
	updateHeldHud(player);
	// Guidance plan Q1: the hand swap feeds the quest counters too.
	if (m_factory_bridge && playersao) {
		ItemStack wielded, hand;
		playersao->getWieldedItem(&wielded, &hand);
		if (!wielded.empty()) {
			const u16 id = m_factory_bridge->itemNameToId(wielded.name);
			if (id != 0)
				m_factory_bridge->notifyHandSwap(player->getName(), id);
		}
	}
}

bool Server::checkInteractDistance(RemotePlayer *player, const f32 d, const std::string &what)
{
	ItemStack selected_item, hand_item;
	const ItemStack &tool_item = player->getWieldedItem(&selected_item, &hand_item);
	f32 max_d = BS * getToolRange(tool_item, hand_item, m_itemdef);

	// Cube diagonal * 1.5 for maximal supported node extents:
	// sqrt(3) * 1.5 ≅ 2.6
	if (d > max_d + 2.6f * BS) {
		actionstream << "Player " << player->getName()
				<< " tried to access " << what
				<< " from too far: "
				<< "d=" << d << ", max_d=" << max_d
				<< "; ignoring." << std::endl;
		// Call callbacks
		m_script->on_cheat(player->getPlayerSAO(), "interacted_too_far");
		return false;
	}
	return true;
}

// Tiny helper to retrieve the selected item into an std::optional
static inline void getWieldedItem(const PlayerSAO *playersao, std::optional<ItemStack> &ret)
{
	ret = ItemStack();
	playersao->getWieldedItem(&(*ret));
}

void Server::fixupNodePrediction(session_t peer_id, InteractAction action,
		const PointedThing &pointed, bool prediction_success)
{
	if (pointed.type != POINTEDTHING_NODE)
		return;  // Not node-related

	if (action != INTERACT_PLACE && action != INTERACT_DIGGING_COMPLETED)
		return;  // Client made no placement or dig prediction

	auto doNodePredictionFixup = [&](v3s16 pos) {

		// In case the prediction may be wrong, always re-send the affected node(s).
		// Acts as a no-op if the prediction was correct, and if it was wrong reverts
		// the prediction by swapping the node to it's current state.
		// Also reverts wrongly predicted light that may have spread to bordering mapblocks.

		// If the prediction is about to be overwritten by a (freshly) outdated
		// mapblock (`TOCLIENT_BLOCKDATA`)
		bool lost_prediction = getClient(peer_id)->isBlockOnWire(getNodeBlockPos(pos));

		if (!prediction_success || lost_prediction) {
			MapNode n = m_env->getMap().getNode(pos);
			NetworkPacket pkt(TOCLIENT_ADDNODE, 6 + 2 + 1 + 1 + 1);
			pkt << pos << n.param0 << n.param1 << n.param2
					<< (u8) 0; // clear metadata
			// Send immediately, even if the block was already marked as not sent or if the
			// player is far away, since the client already made the prediction anyway.
			Send(peer_id, &pkt);

			// Prediction may also have cleared the meta
			NodeMetadata *meta = m_env->getMap().getNodeMetadata(pos);
			if (meta && !meta->empty()) {
				NodeMetadataList meta_updates_list(false);
				meta_updates_list.set(pos, meta);

				sendMetadataChanged(getClient(peer_id), meta_updates_list);
			}
		}

		// FIXME: Lost predictions (overwritten by `TOCLIENT_BLOCKDATA`) can still cause:
		//   A) incorrect light spread of bordering mapblocks and
		//   B) nodes suddenly dis/re-appearing for a spit second.
		// Fixing this may require acknowledging each interaction/prediction before
		// new mapblock data is accepted by the client.
		// This [fixup] function reduces such issues by *not* sending the entire mapblock.
	};

	doNodePredictionFixup(pointed.node_undersurface);

	// When placing the client may have predicted the above node
	if (action != INTERACT_PLACE)
		return;

	doNodePredictionFixup(pointed.node_abovesurface);
}

#ifdef BUILD_FACTUANTI_RUST
bool Server::openFactuantiNodeFormspec(session_t peer_id, const v3s16 &p,
		const std::string &player_name)
{
	if (!m_factory_bridge || !m_env)
		return false;
	// Cheap C++-side gate — only nodes that declare a formspec can open
	// one, so terrain right-clicks never touch the FFI.
	const MapNode node = m_env->getMap().getNode(p);
	const factuanti::NodeFactuantiInfo *info =
			factuanti::getNodeFactuantiInfo(m_nodedef->get(node).name);
	if (info == nullptr || !info->has_formspec)
		return false;
	std::string formspec = factuanti::getFormspecForNode(m_factory_bridge.get(),
			m_env, p, player_name);
	if (formspec.empty()) {
		// A formspec-declaring Factuanti node that yields no form is a bug
		// worth seeing in the log, not silence. (A hidden form — the access
		// gate refusing a non-owner — lands here too and is legitimate.)
		actionstream << "Factuanti: interaction with factuanti node at "
				<< p.X << "," << p.Y << "," << p.Z
				<< " produced no formspec" << std::endl;
		return false;
	}
	// F02 step 1: every emitted Factuanti form carries the fixed v1 tag
	// (layouts stay byte-identical apart from it).
	formspec = factuanti::stampFormspecVersion(formspec);
	const std::string formname = factuanti::buildFormspecFormname(p);
	SendShowFormspecMessage(peer_id, formspec, formname);
	factuanti::trackFormspec(m_factory_bridge.get(), peer_id, p, formspec);
	return true;
}
#endif

void Server::handleCommand_Interact(NetworkPacket *pkt)
{
	InteractAction action;
	u16 item_i;

	*pkt >> (u8 &)action;
	*pkt >> item_i;

	std::istringstream tmp_is(pkt->readLongString(), std::ios::binary);
	PointedThing pointed;
	pointed.deSerialize(tmp_is);

	verbosestream << "TOSERVER_INTERACT: action=" << (int)action << ", item="
			<< item_i << ", pointed=" << pointed.dump() << std::endl;

	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	if (playersao->isDead()) {
		actionstream << "Server: " << player->getName()
				<< " tried to interact while dead; ignoring." << std::endl;
		fixupNodePrediction(peer_id, action, pointed, false);
		m_script->on_cheat(playersao, "interacted_while_dead");
		return;
	}

	process_PlayerPos(player, playersao, pkt);

	v3f player_pos = playersao->getLastGoodPosition();

	// Update wielded item
	if (player->getMaxHotbarItemcount() == 0) {
		return; // ignore silently
	} else if (item_i >= player->getMaxHotbarItemcount()) {
		actionstream << "Player " << player->getName()
			<< " tried to access item=" << item_i
			<< " out of hotbar_itemcount="
			<< player->getMaxHotbarItemcount()
			<< "; ignoring." << std::endl;
		return;
	}

	player->setWieldIndex(item_i);

	// Get pointed to object (NULL if not POINTEDTYPE_OBJECT)
	ServerActiveObject *pointed_object = NULL;
	if (pointed.type == POINTEDTHING_OBJECT) {
		pointed_object = m_env->getActiveObject(pointed.object_id);
		if (pointed_object == NULL) {
			verbosestream << "TOSERVER_INTERACT: "
				"pointed object is NULL" << std::endl;
			return;
		}

	}

	/*
		Make sure the player is allowed to do it
	*/
	if (!checkPriv(player->getName(), "interact")) {
		actionstream << player->getName() << " attempted to interact with " <<
				pointed.dump() << " without 'interact' privilege" << std::endl;
		fixupNodePrediction(peer_id, action, pointed, false);
		return;
	}

	/*
		Check that target is reasonably close
	*/
	static thread_local const u32 anticheat_flags =
		g_settings->getFlagStr("anticheat_flags", flagdesc_anticheat, nullptr);

	if ((action == INTERACT_START_DIGGING || action == INTERACT_DIGGING_COMPLETED ||
			action == INTERACT_PLACE || action == INTERACT_USE) &&
			(anticheat_flags & AC_INTERACTION) && !isSingleplayer()) {
		v3f target_pos = player_pos;
		if (pointed.type == POINTEDTHING_NODE) {
			target_pos = intToFloat(pointed.node_undersurface, BS);
		} else if (pointed.type == POINTEDTHING_OBJECT) {
			if (playersao->getId() == pointed_object->getId()) {
				actionstream << "Server: " << player->getName()
					<< " attempted to interact with themselves" << std::endl;
				m_script->on_cheat(playersao, "interacted_with_self");
				return;
			}
			target_pos = pointed_object->getBasePosition();
		}
		float d = playersao->getEyePosition().getDistanceFrom(target_pos);

		if (!checkInteractDistance(player, d, pointed.dump())) {
			fixupNodePrediction(peer_id, action, pointed, false);
			return;
		}
	}

	/*
		If something goes wrong, this player is to blame
	*/
	RollbackScopeActor rollback_scope(m_rollback,
			"player:" + player->getName());

	switch (action) {
	// Start digging or punch object
	case INTERACT_START_DIGGING: {
		if (pointed.type == POINTEDTHING_NODE) {
			MapNode n(CONTENT_IGNORE);
			bool pos_ok;

			v3s16 p_under = pointed.node_undersurface;
			n = m_env->getMap().getNode(p_under, &pos_ok);
			if (!pos_ok) {
				infostream << "Server: Not punching: Node not found. "
					"Adding block to emerge queue." << std::endl;
				m_emerge->enqueueBlockEmerge(peer_id,
					getNodeBlockPos(pointed.node_abovesurface), false);
			}

			if (n.getContent() != CONTENT_IGNORE) {
				// Factuanti (F05): the native nodes have no Lua on_punch
				// either — the builtin nodedef_default fallback would
				// resolve the native name through the Lua item registry
				// (error noise) and run the empty default hook. The native
				// dig path owns the outcome (INTERACT_DIGGING_COMPLETED).
				bool factuanti_native_node = false;
#ifdef BUILD_FACTUANTI_RUST
				factuanti_native_node = factuanti::getNodeFactuantiInfo(
						m_nodedef->get(n).name) != nullptr;
				// T0.1: a bare-hand (or wrong-tool) attempt on a tool-gated
				// Factuanti node (stone/ore, dig_immediate=0) gets one bounded
				// chat line. The stock client sends START_DIGGING for these
				// punches even though the dig never completes (the client only
				// sets a huge dig time); Rust owns the text and the
				// once-per-session dedup, the bridge only presents the line.
				if (factuanti_native_node && m_factory_bridge) {
					ItemStack selected_item, hand_item;
					ItemStack &tool_item = player->getWieldedItem(
							&selected_item, &hand_item);
					const auto &groups = m_nodedef->get(n).groups;
					DigParams params = getDigParams(groups,
							&tool_item.getToolCapabilities(m_itemdef,
									&hand_item),
							tool_item.wear);
					if (!params.diggable) {
						params = getDigParams(groups,
								&hand_item.getToolCapabilities(m_itemdef));
					}
					if (!params.diggable) {
						std::string feedback =
								m_factory_bridge->refusalFeedback(
										player->getName(),
										FACTUANTI_REFUSAL_PICKAXE_REQUIRED);
						if (!feedback.empty()) {
							SendChatMessage(peer_id, ChatMessage(
									CHATMESSAGE_TYPE_SYSTEM,
									utf8_to_wide(feedback)));
						}
					}
				}
#endif
				if (!factuanti_native_node)
					m_script->node_on_punch(p_under, n, playersao, pointed);
			}

			// Cheat prevention
			playersao->noCheatDigStart(p_under);

			return;
		}

		// Skip if the object can't be interacted with anymore
		if (pointed.type != POINTEDTHING_OBJECT || pointed_object->isGone())
			return;

		ItemStack selected_item, hand_item;
		ItemStack tool_item = playersao->getWieldedItem(&selected_item, &hand_item);
		const ToolCapabilities &toolcap =
				tool_item.getToolCapabilities(m_itemdef, &hand_item);
		v3f dir = (pointed_object->getBasePosition() -
				(playersao->getBasePosition() + playersao->getEyeOffset())
					).normalize();
		float time_from_last_punch =
			playersao->resetTimeFromLastPunch();

		u32 wear = pointed_object->punch(dir, toolcap, playersao,
				time_from_last_punch, tool_item.wear);

		// Callback may have changed item, so get it again
		playersao->getWieldedItem(&selected_item);
		bool changed = selected_item.addWear(wear, m_itemdef);
		if (changed) {
			playersao->setWieldedItem(selected_item);
#ifdef BUILD_FACTUANTI_RUST
			// Write-through (Increment 2b): the worn stack is a native
			// main-list write — push it into the Rust store (no-op when
			// the player has no store).
			syncPlayerInventoryToStore(player->getName());
#endif
		}

		return;
	} // action == INTERACT_START_DIGGING

	case INTERACT_STOP_DIGGING:
		// Nothing to do
		return;

	case INTERACT_DIGGING_COMPLETED: {
		// Only digging of nodes
		if (pointed.type != POINTEDTHING_NODE)
			return;
		bool pos_ok;
		v3s16 p_under = pointed.node_undersurface;
		MapNode n = m_env->getMap().getNode(p_under, &pos_ok);
		if (!pos_ok) {
			infostream << "Server: Not finishing digging: Node not found. "
				"Adding block to emerge queue." << std::endl;
			m_emerge->enqueueBlockEmerge(peer_id,
				getNodeBlockPos(pointed.node_abovesurface), false);
		}

		/* Cheat prevention */
		bool is_valid_dig = true;
		if ((anticheat_flags & AC_DIGGING) && !isSingleplayer()) {
			v3s16 nocheat_p = playersao->getNoCheatDigPos();
			float nocheat_t = playersao->getNoCheatDigTime();
			playersao->noCheatDigEnd();
			// If player didn't start digging this, ignore dig
			if (nocheat_p != p_under) {
				infostream << "Server: " << player->getName()
						<< " started digging "
						<< nocheat_p << " and completed digging "
						<< p_under << "; not digging." << std::endl;
				is_valid_dig = false;
				// Call callbacks
				m_script->on_cheat(playersao, "finished_unknown_dig");
			}

			// Get player's wielded item
			// See also: Game::handleDigging
			ItemStack selected_item, hand_item;
			ItemStack &tool_item = player->getWieldedItem(&selected_item, &hand_item);

			// Get diggability and expected digging time
			DigParams params = getDigParams(m_nodedef->get(n).groups,
					&tool_item.getToolCapabilities(m_itemdef, &hand_item),
					tool_item.wear);
			// If can't dig, try hand
			if (!params.diggable) {
				params = getDigParams(m_nodedef->get(n).groups,
					&hand_item.getToolCapabilities(m_itemdef));
			}
			// If can't dig, ignore dig
			if (!params.diggable) {
				infostream << "Server: " << player->getName()
						<< " completed digging " << p_under
						<< ", which is not diggable with tool; not digging."
						<< std::endl;
				is_valid_dig = false;
				// Call callbacks
				m_script->on_cheat(playersao, "dug_unbreakable");
			}
			// Check digging time
			// If already invalidated, we don't have to
			if (!is_valid_dig) {
				// Well not our problem then
			}
			// Clean and long dig
			else if (params.time > 2.0 && nocheat_t * 1.2 > params.time) {
				// All is good, but grab time from pool; don't care if
				// it's actually available
				playersao->getDigPool().grab(params.time);
			}
			// Short or laggy dig
			// Try getting the time from pool
			else if (playersao->getDigPool().grab(params.time)) {
				// All is good
			}
			// Dig not possible
			else {
				infostream << "Server: " << player->getName()
						<< " completed digging " << p_under
						<< "too fast; not digging." << std::endl;
				is_valid_dig = false;
				// Call callbacks
				m_script->on_cheat(playersao, "dug_too_fast");
			}
		}

		/* Actually dig node */

		if (is_valid_dig && n.getContent() != CONTENT_IGNORE) {
			// Factuanti (F05/F07): the native nodes have no Lua on_dig, and
			// the builtin nodedef_default.on_dig fallback (core.node_dig)
			// would remove the node and drop the node item itself —
			// bypassing the drained-batch ore codec (F07), the factory
			// drop path and the persistence journal. Route Factuanti nodes
			// straight to the native dig below: the same design intent as
			// the INTERACT_PLACE native fallback (factuanti_native_item).
			bool factuanti_native_node = false;
#ifdef BUILD_FACTUANTI_RUST
			factuanti_native_node = factuanti::getNodeFactuantiInfo(
					m_nodedef->get(n).name) != nullptr;
#endif
			const bool dig_handled = !factuanti_native_node &&
					m_script->node_on_dig(p_under, n, playersao);
#ifdef BUILD_FACTUANTI_RUST
			// Factuanti: engine-side default dig for factory nodes. These
			// are registered from Rust and have no Lua on_dig callback, so
			// without this the miner would remove nothing. Ore deposits
			// route through the locked drained batch (F07): Rust owns the dig
			// decision and the engine applies the player yield + deposit
			// counter postimages atomically; the refusal below leaves
			// everything unchanged.
			if (!dig_handled && m_factory_bridge && m_env && m_persistence) {
				const factuanti::FactuantiDigResult dig_result =
						factuanti::digFactuantiNode(m_env, playersao,
								p_under, m_factory_bridge.get(),
								m_persistence.get());
				if (dig_result ==
						factuanti::FactuantiDigResult::OreExtracted) {
					// The batch applied the player yield atomically; resync
					// the client inventory so the mined item is visible. The
					// ore node is kept, so the prediction fixup below reverts
					// the client's (wrong) removal prediction honestly.
					SendInventory(player, true);
				} else if (dig_result ==
						factuanti::FactuantiDigResult::RefusedInventoryFull) {
					// The full yield does not fit: nothing was mutated, so
					// tell the player and resync the inventory. The ore node
					// is kept, so the prediction fixup below reverts the
					// client's (wrong) removal prediction honestly.
					SendChatMessage(peer_id, ChatMessage(
							CHATMESSAGE_TYPE_SYSTEM,
							L"Inventory full — ore deposit left unchanged."));
					SendInventory(player, true);
				}
				// Guidance plan Q1: a successful dig (node removed or ore
				// extracted) feeds the quest counters; refusals never count.
				if (dig_result == factuanti::FactuantiDigResult::Dug ||
						dig_result ==
								factuanti::FactuantiDigResult::OreExtracted) {
					m_factory_bridge->notifyDig(player->getName(),
							m_nodedef->get(n).name);
				}
				// RefusedEmpty / RefusedNotDiggable / corrupt /
				// non-committed: fail closed, no mutation, node kept — the
				// fixup below reverts the predicted removal (no chat: not an
				// inventory refusal; the ore gate mirrors the anti-cheat
				// "not diggable with tool" silence above).
			}
#endif
		}

		// For whatever reason we assume that the client always predicts that a
		// dug node is air irrespective of the node's node_dig_prediction
		bool prediction_success =
			m_env->getMap().getNode(p_under).getContent() == CONTENT_AIR;
		fixupNodePrediction(peer_id, action, pointed,
			prediction_success);

		return;
	} // action == INTERACT_DIGGING_COMPLETED

	// Place block or right-click object
	case INTERACT_PLACE: {
		std::optional<ItemStack> selected_item;
		getWieldedItem(playersao, selected_item);

		const bool had_prediction = !selected_item->getDefinition(m_itemdef).
			node_placement_prediction.empty();

		// Tracks whether the Lua on_place callback handled this placement.
		// Factuanti nodes are C++-registered with no Lua callback, so the
		// native fallback below places them when this stays false.

		// Factuanti (F01, WP3 spike): native item registration does not sync
		// core.registered_items, so the Lua callback lookup would fall
		// through to the builtin default on_place (nodedef_default.on_place
		// = core.item_place, builtin/game/item.lua) — which swallows the
		// placement (it cannot see natively-registered defs) without placing
		// anything. Route Factuanti placeable node items straight to the
		// native fallback below, the documented design intent of this case.
		const bool factuanti_native_item = selected_item.has_value() &&
				factory_node_placeable(selected_item->name.c_str());

		if (pointed.type == POINTEDTHING_OBJECT) {
			// Right click object

			// Skip if object can't be interacted with anymore
			if (pointed_object->isGone())
				return;

			actionstream << player->getName() << " right-clicks object "
					<< pointed.object_id << ": "
					<< pointed_object->getDescription() << std::endl;

			// Do stuff
			if (m_script->item_OnSecondaryUse(selected_item, playersao, pointed)) {
				if (selected_item.has_value() && playersao->setWieldedItem(*selected_item)) {
#ifdef BUILD_FACTUANTI_RUST
					// Write-through (Increment 2b): the returned stack is
					// a native main-list write — push it into the store.
					syncPlayerInventoryToStore(player->getName());
#endif
					SendInventory(player, true);
				}
			}

			// on_secondary_use might have removed the object
			if (pointed_object->isGone())
				return;

			pointed_object->rightClick(playersao);
		}
		// No Lua item_OnPlace: this game is native-only (invariant); the
		// Factuanti native placement below handles factuanti items.

		if (pointed.type != POINTEDTHING_NODE)
			return;

		getClient(peer_id)->m_time_from_building = 0;

		// Prediction honesty: when a node item was wielded the client
		// predicted a placement. Determine whether it actually happened so
		// fixupNodePrediction reverts only a wrong prediction. Without a
		// prediction there is nothing to revert.
		bool prediction_success = !had_prediction;
#ifdef BUILD_FACTUANTI_RUST
		// Native fallback (F01): Factuanti nodes are registered from Rust
		// and have no Lua on_place, so item_OnPlace above did not handle
		// them. Place the node natively (engine-equivalent rules), consume
		// exactly one item, and let addNodeWithEvent fire the simulation
		// hooks. The wielded item is left untouched on any rejection.
		if (selected_item.has_value() &&
				m_factory_bridge && m_env) {
			// F10 rule U3: locked content is refused server-side BEFORE any
			// mutation — the Rust progression ceiling decides (registry
			// placeability + unlock_tier <= ceiling); the client prediction
			// is reverted through the stock bad-prediction repair below.
			const bool factuanti_locked = factuanti_native_item &&
					!m_factory_bridge->nodeUnlocked(selected_item->name);
			if (factuanti_locked) {
				infostream << "Factuanti: native place LOCKED (F10 U3): "
						<< selected_item->name << std::endl;
				// T0.1: bounded "locked until M0" feedback (Rust dedups per
				// reason per session); the prediction is reverted below.
				std::string feedback = m_factory_bridge->refusalFeedback(
						player->getName(), FACTUANTI_REFUSAL_LOCKED);
				if (!feedback.empty()) {
					SendChatMessage(peer_id, ChatMessage(
							CHATMESSAGE_TYPE_SYSTEM,
							utf8_to_wide(feedback)));
				}
				prediction_success = false;
			} else {
				const factuanti::PlacementOutcome outcome =
						factuanti::tryNativeNodePlacement(m_env->getMap(),
								*m_nodedef, *m_itemdef, playersao,
								player->getName(), m_script.get(), pointed,
								*selected_item);
				if (outcome.attempted) {
					if (outcome.success) {
						if (playersao->setWieldedItem(*selected_item)) {
#ifdef BUILD_FACTUANTI_RUST
							// Write-through (Increment 2b): the consumed
							// stack is a native main-list write — push it
							// into the store.
							syncPlayerInventoryToStore(player->getName());
#endif
							SendInventory(player, true);
						}
						// Guidance plan §6-ter: the placer becomes the
						// machine owner (retried until the Rust record
						// exists).
						m_factory_bridge->notifyMachinePlacedBy(
								outcome.place_to, player->getName());
						// Owner-view refresh: the placement hook wrote the
						// ownerless meta form (the owner was not set yet);
						// now that the placer owns the machine, the node-
						// shared form snapshot carries the owner controls
						// (change-only write).
						factuanti::refreshNodeFormspecMeta(
								m_factory_bridge->getHandle(),
								m_env->getMap(), outcome.place_to,
								m_nodedef, m_itemdef);
						prediction_success = had_prediction &&
								outcome.prediction_matches;
					} else {
						// Rejected: revert the client prediction.
						infostream << "Factuanti: native place rejected at "
								"under=("
								<< pointed.node_undersurface.X << ","
								<< pointed.node_undersurface.Y << ","
								<< pointed.node_undersurface.Z << ") above=("
								<< pointed.node_abovesurface.X << ","
								<< pointed.node_abovesurface.Y << ","
								<< pointed.node_abovesurface.Z
								<< ") reject=" << (int)outcome.reject
								<< " item=" << selected_item->name
								<< std::endl;
						prediction_success = false;
					}
				}
			}
		}
#endif

		fixupNodePrediction(peer_id, action, pointed, prediction_success);
		return;
	} // action == INTERACT_PLACE

	case INTERACT_USE: {
#ifdef BUILD_FACTUANTI_RUST
		// Factuanti machine/container formspecs open here: INTERACT_USE on
		// a node builds the pointed node's fresh Rust form and sends it
		// back through TOCLIENT_SHOW_FORMSPEC (the has_formspec registry
		// gate lives in openFactuantiNodeFormspec — terrain right-clicks
		// never touch the FFI).
		if (pointed.type == POINTEDTHING_NODE &&
				openFactuantiNodeFormspec(peer_id, pointed.node_undersurface,
						player->getName()))
			return;
#endif
		std::optional<ItemStack> selected_item;
		getWieldedItem(playersao, selected_item);

		actionstream << player->getName() << " uses " << selected_item->name
				<< ", pointing at " << pointed.dump() << std::endl;

		// No Lua item_OnUse: native-only game (invariant); factuanti USE
		// is handled by the formspec branch above.
		return;
	}

	// Rightclick air
	case INTERACT_ACTIVATE: {
		std::optional<ItemStack> selected_item;
		getWieldedItem(playersao, selected_item);

		actionstream << player->getName() << " activates "
				<< selected_item->name << std::endl;

		pointed.type = POINTEDTHING_NOTHING; // can only ever be NOTHING

		if (m_script->item_OnSecondaryUse(selected_item, playersao, pointed)) {
			// Apply returned ItemStack
			if (selected_item.has_value() && playersao->setWieldedItem(*selected_item)) {
#ifdef BUILD_FACTUANTI_RUST
				// Write-through (Increment 2b): the returned stack is a
				// native main-list write — push it into the store.
				syncPlayerInventoryToStore(player->getName());
#endif
				SendInventory(player, true);
			}
		}

		return;
	}

	default:
		warningstream << "Server: Invalid action " << action << std::endl;

	}
}

void Server::handleCommand_RemovedSounds(NetworkPacket* pkt)
{
	u16 num;
	*pkt >> num;
	for (u16 k = 0; k < num; k++) {
		s32 id;

		*pkt >> id;

		auto i = m_playing_sounds.find(id);
		if (i == m_playing_sounds.end())
			continue;

		ServerPlayingSound &psound = i->second;
		psound.clients.erase(pkt->getPeerId());
		if (psound.clients.empty())
			m_playing_sounds.erase(i);
	}
}

static bool pkt_read_formspec_fields(NetworkPacket *pkt, StringMap &fields)
{
	u16 field_count;
	*pkt >> field_count;

	size_t length = 0;
	for (u16 k = 0; k < field_count; k++) {
		std::string fieldname, fieldvalue;
		*pkt >> fieldname;
		fieldvalue = pkt->readLongString();

		fieldname = sanitize_untrusted(fieldname, false);
		// We'd love to strip escapes here but some formspec elements reflect data
		// from the server (e.g. dropdown), which can contain translations.
		fieldvalue = sanitize_untrusted(fieldvalue);

		length += fieldname.size() + fieldvalue.size();

		fields[std::move(fieldname)] = std::move(fieldvalue);
	}

	// 640K ought to be enough for anyone
	return length < 640 * 1024;
}

void Server::handleCommand_NodeMetaFields(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);
	if (!player) {
		warningstream << FUNCTION_NAME << ": player is null" << std::endl;
		return;
	}

	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao) {
		warningstream << FUNCTION_NAME << ": player SAO is null" << std::endl;
		return;
	}

	v3s16 p;
	std::string formname;
	StringMap fields;

	*pkt >> p >> formname;

	if (!pkt_read_formspec_fields(pkt, fields)) {
		warningstream << "Too large formspec fields! Ignoring for pos="
			<< p << ", player=" << player->getName() << std::endl;
		return;
	}

	if (!checkPriv(player->getName(), "interact")) {
		actionstream << player->getName() << " attempted to interact with "
				<< "node metadata at " << p << " without 'interact' privilege"
				<< std::endl;
		return;
	}

	v3f node_pos = intToFloat(p, BS);
	f32 d = playersao->getEyePosition().getDistanceFrom(node_pos);
	if (!checkInteractDistance(player, d, "node metadata"))
		return;

#ifdef BUILD_FACTUANTI_RUST
		// Factuanti node formspec (the stock meta-formspec mechanism):
		// field submits from a right-click-opened node form arrive through
		// TOSERVER_NODEMETA_FIELDS (empty formname) — route them through the
		// same canonical drained batch as the INVENTORY_FIELDS submit path
		// (F02 step 6). The Rust batch validates the fields and enforces the
		// machine access level for the acting player. Game Lua is idle for
		// the Factuanti surface.
		if (m_factory_bridge && m_env) {
			const MapNode node = m_env->getMap().getNode(p);
			const factuanti::NodeFactuantiInfo *info = factuanti::
					getNodeFactuantiInfo(m_nodedef->get(node).name);
			if (info != nullptr && info->has_formspec) {
				if (node.getContent() != CONTENT_IGNORE) {
					const std::string serialized =
							factuanti::handleFormspecSubmit(
									m_factory_bridge.get(), m_env, p,
									fields, player->getName());
					if (m_persistence && !serialized.empty()) {
						FactoryBatchOpPod op{};
						op.kind = 5; // OP_KIND_FORMSPEC_SUBMIT
						op.x = p.X;
						op.y = p.Y;
						op.z = p.Z;
						const size_t n = serialized.size() < 256
								? serialized.size()
								: 256;
						std::memcpy(op.fields, serialized.data(), n);
						op.fields_len = (uint32_t) serialized.size();
						std::vector<FactoryBatchOpPod> hints;
						hints.push_back(op);
						m_persistence->runDrainedBatch(hints);
					}
				}
				return; // handled by the factory core (game Lua is idle)
			}
		}
#endif

	// If something goes wrong, this player is to blame
	RollbackScopeActor rollback_scope(m_rollback,
			"player:" + player->getName());

	// Check the target node for rollback data; leave others unnoticed
	RollbackNode rn_old(&m_env->getMap(), p, this);

	m_script->node_on_receive_fields(p, formname, fields, playersao);

	// Report rollback data
	RollbackNode rn_new(&m_env->getMap(), p, this);
	if (rollback() && rn_new != rn_old) {
		RollbackAction action;
		action.setSetNode(p, rn_old, rn_new);
		rollback()->reportAction(action);
	}
}

void Server::handleCommand_InventoryFields(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemotePlayer *player = m_env->getPlayer(peer_id);

	if (!player)
		return;
	PlayerSAO *playersao = player->getPlayerSAO();
	if (!playersao)
		return;

	std::string client_formspec_name;
	StringMap fields;

	*pkt >> client_formspec_name;

	if (!pkt_read_formspec_fields(pkt, fields)) {
		warningstream << "Too large formspec fields! Ignoring for formname=\""
			<< client_formspec_name << "\", player=" << player->getName() << std::endl;
		return;
	}

	if (client_formspec_name.empty()) {
		// The inventory form carries our Guide button; its submits arrive
		// with an empty form name. Route them, keep everything else a
		// script passthrough.
		if (fields.count("guide")) {
			sendGuideFormspec(player);
			return;
		}
		return;
	}

	// Guidance plan G1: the join/refresh guide form carries only its two
	// buttons — no game mutation, no session binding needed.
	if (client_formspec_name == "factuanti:guide") {
		// The guidance workflow lives with the other guidance helpers, not
		// inline in the packet dispatcher.
		handleGuideFormSubmit(peer_id, client_formspec_name, fields);
		return;
	}

	// verify that we displayed the formspec to the user
	const auto it = m_formspec_state_data.find(peer_id);
	if (it != m_formspec_state_data.end()) {
		const auto &server_formspec_name = it->second;
		if (client_formspec_name == server_formspec_name) {
			// delete state if formspec was closed
			auto it2 = fields.find("quit");
			if (it2 != fields.end() && it2->second == "true")
				m_formspec_state_data.erase(it);

#ifdef BUILD_FACTUANTI_RUST
			// Factuanti (phase 5) : soumission d'un formspec factory
			// (formname déjà validé anti-abus par le moteur). Les champs
			// portent la sélection de recette (textlist) ; les changements
			// d'inventaires sont déjà appliqués par le moteur via
			// TOSERVER_INVENTORY_ACTION — on synchronise la vue metadata
			// vers le core Rust.
			if (m_factory_bridge &&
					client_formspec_name.compare(0, 10, "factuanti ") == 0) {
				// F02 step 3: a read-only session form ("factuanti session
				// <kind> <nonce>"). Validate the owner/kind/nonce/last-shown
				// binding, reject EVERY mutating field (the view is
				// read-only), and honour only a valid `quit` (which
				// untracks — the peer+nonce check makes a forged quit a
				// no-op). The node namespace ("factuanti <x> <y> <z>") never
				// parses as a session and vice versa.
				std::string session_kind;
				uint64_t session_nonce = 0;
				if (factuanti::parseSessionFormname(client_formspec_name,
						&session_kind, &session_nonce)) {
					const auto quit_it = fields.find("quit");
					const bool quit = quit_it != fields.end() &&
							quit_it->second == "true";
					if (quit) {
						// A valid quit untracks; the peer+nonce binding
						// makes a forged/stale quit a no-op.
						factuanti::untrackSessionForm(
								m_factory_bridge.get(), peer_id,
								session_nonce);
					} else if (factuanti::validateSessionSubmit(
							   m_factory_bridge.get(), peer_id,
							   client_formspec_name, session_kind,
							   session_nonce)) {
						// Read-only: the session view carries no game
						// fields, so every submitted field is rejected (no
						// mutation). Log the hostile attempt.
						actionstream << player->getName()
								<< " submitted fields to the read-only "
								<< "session form '" << client_formspec_name
								<< "' — rejected" << std::endl;
					}
					// An invalid session (forged nonce / wrong kind /
					// another peer / stale name) falls through here too:
					// nothing is untracked and nothing is mutated.
					return; // handled by the factory core (game Lua is idle)
				}
				v3s16 pos;
				if (factuanti::parseFormspecFormname(client_formspec_name,
						&pos)) {
					const auto quit_it = fields.find("quit");
					const bool quit = quit_it != fields.end() &&
							quit_it->second == "true";
					if (quit)
						// A valid `quit` untracks even when the checks
						// below fail — and never accepts a mutating field.
						factuanti::untrackFormspec(
								m_factory_bridge.get(), peer_id, pos);
					if (!quit) {
						// F02 step 2: revalidate the engine security
						// BEFORE any Rust prepare — privilege, eye-to-node
						// distance and node existence. The last-shown form
						// name (checked above) is the only client-supplied
						// position trusted; a hostile submit is a no-op.
						if (!checkPriv(player->getName(), "interact")) {
							actionstream << player->getName()
									<< " submitted a factory formspec "
									"without 'interact' privilege"
									<< std::endl;
							return;
						}
						const v3f node_pos = intToFloat(pos, BS);
						const f32 d = playersao->getEyePosition()
										  .getDistanceFrom(node_pos);
						if (!checkInteractDistance(player, d,
								"factory formspec")) {
							return;
						}
						const MapNode node = m_env->getMap().getNode(pos);
						if (node.getContent() == CONTENT_IGNORE) {
							// The node was removed: never accept.
							return;
						}
					}
					// F02 step 6: sync + serialize, then route the accepted
					// submit through the canonical drained batch
					// (OP_KIND_FORMSPEC_SUBMIT). The batch validates the
					// fields, applies the recipe/config poststate inside its
					// locked scope, and journals + closes the generation once.
					// A refused submit (unknown key / malformed value /
					// incompatible recipe) mutates nothing. The TRUE length is
					// carried so an oversized submit fails closed in the batch.
					const std::string serialized =
							factuanti::handleFormspecSubmit(
									m_factory_bridge.get(), m_env, pos,
									fields, player->getName());
					if (m_persistence && !serialized.empty()) {
						FactoryBatchOpPod op{};
						op.kind = 5; // OP_KIND_FORMSPEC_SUBMIT
						op.x = pos.X;
						op.y = pos.Y;
						op.z = pos.Z;
						const size_t n = serialized.size() < 256
								? serialized.size()
								: 256;
						std::memcpy(op.fields, serialized.data(), n);
						op.fields_len = (uint32_t) serialized.size();
						std::vector<FactoryBatchOpPod> hints;
						hints.push_back(op);
						m_persistence->runDrainedBatch(hints);
					}
					return; // handled by the factory core (game Lua is idle)
				}
			}
#endif
			return;
		}
		actionstream << player->getName()
			<< " submitted formspec ('" << client_formspec_name
			<< "') but the name of the formspec doesn't match the"
			" expected name ('" << server_formspec_name << "')";

	} else {
		actionstream << player->getName()
			<< " submitted formspec ('" << client_formspec_name
			<< "') but server hasn't sent formspec to client";
	}
	actionstream << ", possible exploitation attempt" << std::endl;
}

void Server::handleCommand_FirstSrp(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Invalid);
	ClientState cstate = client->getState();
	const std::string playername = client->getName();

	std::string salt, verification_key;

	std::string addr_s = client->getAddress().serializeString();
	u8 is_empty;

	*pkt >> salt >> verification_key >> is_empty;

	verbosestream << "Server: Got TOSERVER_FIRST_SRP from " << addr_s
		<< ", with is_empty=" << (is_empty == 1) << std::endl;

	const bool empty_disallowed = !isSingleplayer() && is_empty == 1 &&
		g_settings->getBool("disallow_empty_password");

	// Either this packet is sent because the user is new or to change the password
	if (cstate == CS_HelloSent) {
		if (!client->isMechAllowed(AUTH_MECHANISM_FIRST_SRP)) {
			actionstream << "Server: Client from " << addr_s
					<< " tried to set password without being "
					<< "authenticated, or the username being new." << std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
			return;
		}

		if (empty_disallowed) {
			actionstream << "Server: " << playername
					<< " supplied empty password from " << addr_s << std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_EMPTY_PASSWORD);
			return;
		}

		std::string encpwd = encode_srp_verifier(verification_key, salt);

		// It is possible for multiple connections to get this far with the same
		// player name. In the end only one player with a given name will be emerged
		// (see Server::StateTwoClientInit) but we still have to be careful here.
		if (m_script->getAuth(playername, nullptr, nullptr)) {
			// Another client beat us to it
			actionstream << "Server: Client from " << addr_s
				<< " tried to register " << playername << " a second time."
				<< std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_ALREADY_CONNECTED);
			return;
		}

		m_script->createAuth(playername, encpwd);
		client->setEncryptedPassword(encpwd);

		m_script->on_authplayer(playername, addr_s, true);
		acceptAuth(peer_id, false);
	} else {
		if (cstate < CS_SudoMode) {
			infostream << "Server: Ignoring TOSERVER_FIRST_SRP from "
					<< addr_s << ": " << "Client has wrong state " << cstate << "."
					<< std::endl;
			return;
		}
		m_clients.event(peer_id, CSE_SudoLeave);

		if (empty_disallowed) {
			actionstream << "Server: " << playername
					<< " supplied empty password" << std::endl;
			SendChatMessage(peer_id, ChatMessage(CHATMESSAGE_TYPE_SYSTEM,
				L"Changing to an empty password is not allowed."));
			return;
		}

		std::string encpwd = encode_srp_verifier(verification_key, salt);
		bool success = m_script->setPassword(playername, encpwd);
		if (success) {
			actionstream << playername << " changes password" << std::endl;
			SendChatMessage(peer_id, ChatMessage(CHATMESSAGE_TYPE_SYSTEM,
				L"Password change successful."));
			client->setEncryptedPassword(encpwd);
		} else {
			actionstream << playername <<
				" tries to change password but it fails" << std::endl;
			SendChatMessage(peer_id, ChatMessage(CHATMESSAGE_TYPE_SYSTEM,
				L"Password change failed or unavailable."));
		}
	}
}

void Server::handleCommand_SrpBytesA(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Invalid);
	ClientState cstate = client->getState();

	std::string addr_s = client->getAddress().serializeString();

	if (!((cstate == CS_HelloSent) || (cstate == CS_Active))) {
		actionstream << "Server: got SRP _A packet in wrong state " << cstate <<
			" from " << addr_s <<
			". Ignoring." << std::endl;
		return;
	}

	const bool wantSudo = (cstate == CS_Active);

	if (client->chosen_mech != AUTH_MECHANISM_NONE) {
		actionstream << "Server: got SRP _A packet, while auth is already "
			"going on with mech " << client->chosen_mech << " from " <<
			addr_s <<
			" (wantSudo=" << wantSudo << "). Ignoring." << std::endl;
		if (wantSudo) {
			DenySudoAccess(peer_id);
			return;
		}

		DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
		return;
	}

	std::string bytes_A;
	u8 based_on;
	*pkt >> bytes_A >> based_on;

	infostream << "Server: TOSERVER_SRP_BYTES_A received with "
		<< "based_on=" << int(based_on) << " and len_A="
		<< bytes_A.length() << std::endl;

	AuthMechanism chosen = (based_on == 0) ?
		AUTH_MECHANISM_LEGACY_PASSWORD : AUTH_MECHANISM_SRP;

	if (wantSudo) {
		// Right now, the auth mechs don't change between login and sudo mode.
		if (!client->isMechAllowed(chosen)) {
			actionstream << "Server: Player \"" << client->getName() <<
				"\" from " << addr_s <<
				" tried to change password using unallowed mech " << chosen <<
				std::endl;
			DenySudoAccess(peer_id);
			return;
		}
	} else {
		if (!client->isMechAllowed(chosen)) {
			actionstream << "Server: Client tried to authenticate from " <<
				addr_s <<
				" using unallowed mech " << chosen << std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
			return;
		}
	}

	client->chosen_mech = chosen;

	std::string salt, verifier;

	if (based_on == 0) {

		generate_srp_verifier_and_salt(client->getName(), client->enc_pwd,
			&verifier, &salt);
	} else if (!decode_srp_verifier_and_salt(client->enc_pwd, &verifier, &salt)) {
		// Non-base64 errors should have been catched in the init handler
		actionstream << "Server: User " << client->getName() <<
			" tried to log in, but srp verifier field was invalid (most likely "
			"invalid base64)." << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_SERVER_FAIL);
		return;
	}

	char *bytes_B = 0;
	size_t len_B = 0;

	client->auth_data = srp_verifier_new(SRP_SHA256, SRP_NG_2048,
		client->getName().c_str(),
		(const unsigned char *) salt.c_str(), salt.size(),
		(const unsigned char *) verifier.c_str(), verifier.size(),
		(const unsigned char *) bytes_A.c_str(), bytes_A.size(),
		NULL, 0,
		(unsigned char **) &bytes_B, &len_B, NULL, NULL);

	if (!bytes_B) {
		actionstream << "Server: User " << client->getName()
			<< " tried to log in, SRP-6a safety check violated in _A handler."
			<< std::endl;
		if (wantSudo) {
			DenySudoAccess(peer_id);
			client->resetChosenMech();
			return;
		}

		DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
		return;
	}

	NetworkPacket resp_pkt(TOCLIENT_SRP_BYTES_S_B, 0, peer_id);
	resp_pkt << salt << std::string(bytes_B, len_B);
	Send(&resp_pkt);
}

void Server::handleCommand_SrpBytesM(NetworkPacket* pkt)
{
	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Invalid);
	ClientState cstate = client->getState();
	const std::string addr_s = client->getAddress().serializeString();
	const std::string playername = client->getName();

	const bool wantSudo = (cstate == CS_Active);

	verbosestream << "Server: Received TOSERVER_SRP_BYTES_M." << std::endl;

	if (!((cstate == CS_HelloSent) || (cstate == CS_Active))) {
		warningstream << "Server: got SRP_M packet in wrong state "
			<< cstate << " from " << addr_s << ". Ignoring." << std::endl;
		return;
	}

	if (client->chosen_mech != AUTH_MECHANISM_SRP &&
			client->chosen_mech != AUTH_MECHANISM_LEGACY_PASSWORD) {
		warningstream << "Server: got SRP_M packet, while auth "
			"is going on with mech " << client->chosen_mech << " from "
			<< addr_s << " (wantSudo=" << wantSudo << "). Denying." << std::endl;
		if (wantSudo) {
			DenySudoAccess(peer_id);
			return;
		}

		DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
		return;
	}

	std::string bytes_M;
	*pkt >> bytes_M;

	if (srp_verifier_get_session_key_length((SRPVerifier *) client->auth_data)
			!= bytes_M.size()) {
		actionstream << "Server: User " << playername << " at " << addr_s
			<< " sent bytes_M with invalid length " << bytes_M.size() << std::endl;
		DenyAccess(peer_id, SERVER_ACCESSDENIED_UNEXPECTED_DATA);
		return;
	}

	unsigned char *bytes_HAMK = 0;

	srp_verifier_verify_session((SRPVerifier *) client->auth_data,
		(unsigned char *)bytes_M.c_str(), &bytes_HAMK);

	// skip authentication check for singleplayer world.
	const bool is_true_singleplayer = isSingleplayer() && (strcasecmp(playername.c_str(), "singleplayer") == 0);
	if (!bytes_HAMK && !is_true_singleplayer) {
		if (wantSudo) {
			actionstream << "Server: User " << playername << " at " << addr_s
				<< " tried to change their password, but supplied wrong"
				<< " (SRP) password for authentication." << std::endl;
			DenySudoAccess(peer_id);
			client->resetChosenMech();
			return;
		}

		actionstream << "Server: User " << playername << " at " << addr_s
			<< " supplied wrong password (auth mechanism: SRP)." << std::endl;
		m_script->on_authplayer(playername, addr_s, false);
		DenyAccess(peer_id, SERVER_ACCESSDENIED_WRONG_PASSWORD);
		return;
	}

	if (client->create_player_on_auth_success) {
		m_script->createAuth(playername, client->enc_pwd);

		if (!m_script->getAuth(playername, nullptr, nullptr)) {
			errorstream << "Server: " << playername <<
				" cannot be authenticated (auth handler does not work?)" <<
				std::endl;
			DenyAccess(peer_id, SERVER_ACCESSDENIED_SERVER_FAIL);
			return;
		}
		client->create_player_on_auth_success = false;
	}

	m_script->on_authplayer(playername, addr_s, true);
	acceptAuth(peer_id, wantSudo);
}

/*
 * Mod channels
 */

void Server::handleCommand_ModChannelJoin(NetworkPacket *pkt)
{
	std::string channel_name;
	*pkt >> channel_name;

	session_t peer_id = pkt->getPeerId();
	NetworkPacket resp_pkt(TOCLIENT_MODCHANNEL_SIGNAL,
		1 + 2 + channel_name.size(), peer_id);

	// Send signal to client to notify join succeed or not
	if (g_settings->getBool("enable_mod_channels") &&
			m_modchannel_mgr->joinChannel(channel_name, peer_id,
					MAX_CLIENT_MOD_CHANNELS)) {
		resp_pkt << (u8) MODCHANNEL_SIGNAL_JOIN_OK;
		infostream << "Peer " << peer_id << " joined channel " <<
			channel_name << std::endl;
	}
	else {
		resp_pkt << (u8)MODCHANNEL_SIGNAL_JOIN_FAILURE;
		infostream << "Peer " << peer_id << " could not join channel " <<
			channel_name << std::endl;
	}
	resp_pkt << channel_name;
	Send(&resp_pkt);
}

void Server::handleCommand_ModChannelLeave(NetworkPacket *pkt)
{
	std::string channel_name;
	*pkt >> channel_name;

	session_t peer_id = pkt->getPeerId();
	NetworkPacket resp_pkt(TOCLIENT_MODCHANNEL_SIGNAL,
		1 + 2 + channel_name.size(), peer_id);

	// Send signal to client to notify join succeed or not
	if (g_settings->getBool("enable_mod_channels") &&
			m_modchannel_mgr->leaveChannel(channel_name, peer_id)) {
		resp_pkt << (u8)MODCHANNEL_SIGNAL_LEAVE_OK;
		infostream << "Peer " << peer_id << " left channel " << channel_name <<
			std::endl;
	} else {
		resp_pkt << (u8) MODCHANNEL_SIGNAL_LEAVE_FAILURE;
		infostream << "Peer " << peer_id << " left channel " << channel_name <<
			", but was not registered." << std::endl;
	}
	resp_pkt << channel_name;
	Send(&resp_pkt);
}

void Server::handleCommand_ModChannelMsg(NetworkPacket *pkt)
{
	std::string channel_name, channel_msg;
	*pkt >> channel_name >> channel_msg;

	session_t peer_id = pkt->getPeerId();
	verbosestream << "Mod channel message received from peer " << peer_id <<
		" on channel " << channel_name << " message: " << channel_msg <<
		std::endl;

	// If mod channels are not enabled, discard message
	if (!g_settings->getBool("enable_mod_channels")) {
		return;
	}

	// If channel not registered, signal it and ignore message
	if (!m_modchannel_mgr->channelRegistered(channel_name)) {
		NetworkPacket resp_pkt(TOCLIENT_MODCHANNEL_SIGNAL,
			1 + 2 + channel_name.size(), peer_id);
		resp_pkt << (u8)MODCHANNEL_SIGNAL_CHANNEL_NOT_REGISTERED << channel_name;
		Send(&resp_pkt);
		return;
	}

	// @TODO: filter, rate limit

	broadcastModChannelMessage(channel_name, channel_msg, peer_id);
}

void Server::handleCommand_HaveMedia(NetworkPacket *pkt)
{
	std::vector<u32> tokens;
	u8 numtokens;

	*pkt >> numtokens;
	for (u16 i = 0; i < numtokens; i++) {
		u32 n;
		*pkt >> n;
		tokens.emplace_back(n);
	}

	const session_t peer_id = pkt->getPeerId();
	auto player = m_env->getPlayer(peer_id);

	for (const u32 token : tokens) {
		auto it = m_pending_dyn_media.find(token);
		if (it == m_pending_dyn_media.end())
			continue;
		if (it->second.waiting_players.count(peer_id)) {
			it->second.waiting_players.erase(peer_id);
			if (player)
				getScriptIface()->on_dynamic_media_added(token, player->getName());
		}
	}
}

void Server::handleCommand_UpdateClientInfo(NetworkPacket *pkt)
{
	ClientDynamicInfo info;
	*pkt >> info.render_target_size.X;
	*pkt >> info.render_target_size.Y;
	*pkt >> info.real_gui_scaling;
	*pkt >> info.real_hud_scaling;
	*pkt >> info.max_fs_size.X;
	*pkt >> info.max_fs_size.Y;
	info.touch_controls = false;

	if (pkt->hasRemainingBytes()) {
		// >= 5.9.0-dev
		*pkt >> info.touch_controls;
	}

	session_t peer_id = pkt->getPeerId();
	RemoteClient *client = getClient(peer_id, CS_Invalid);
	client->setDynamicInfo(info);
}
