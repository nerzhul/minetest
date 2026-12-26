// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2018 bendeutsch, Ben Deutsch <ben@bendeutsch.de>

#include "lua_api/l_auth.h"
#include "lua_api/l_internal.h"
#include "common/c_converter.h"
#include "serverenvironment.h"
#include "server.h"
#include "factuanti/factory_world_persistence.h"
#include "database/database.h"

// common start: the unified world storage handle (auth lives in world.sqlite)
WorldHandle *ModApiAuth::getWorldStorage(lua_State *L)
{
	GET_ENV_PTR_NO_MAP_LOCK;
	return env->getServer()->getWorldStorage();
}

void ModApiAuth::pushAuthEntry(lua_State *L, const AuthEntry &authEntry)
{
	lua_newtable(L);
	int table = lua_gettop(L);
	// id
	lua_pushnumber(L, authEntry.id);
	lua_setfield(L, table, "id");
	// name
	lua_pushstring(L, authEntry.name.c_str());
	lua_setfield(L, table, "name");
	// password
	lua_pushstring(L, authEntry.password.c_str());
	lua_setfield(L, table, "password");
	// privileges
	lua_newtable(L);
	int privtable = lua_gettop(L);
	for (const std::string &privs : authEntry.privileges) {
		lua_pushboolean(L, true);
		lua_setfield(L, privtable, privs.c_str());
	}
	lua_setfield(L, table, "privileges");
	// last_login
	lua_pushnumber(L, authEntry.last_login);
	lua_setfield(L, table, "last_login");

	lua_pushvalue(L, table);
}

// auth_read(name)
int ModApiAuth::l_auth_read(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (!storage)
		return 0;
	const char *name = luaL_checkstring(L, 1);
	FactoryWorldAuthEntry out{};
	if (factory_world_auth_get(storage, name, &out) != 0)
		return 0; // absent or error
	AuthEntry authEntry;
	authEntry.id = out.id;
	authEntry.name = out.name ? out.name : "";
	authEntry.password = out.password ? out.password : "";
	authEntry.last_login = out.last_login;
	for (uint32_t i = 0; i < out.priv_count; i++)
		authEntry.privileges.emplace_back(out.privs[i] ? out.privs[i] : "");
	factory_world_auth_free(&out);

	pushAuthEntry(L, authEntry);
	return 1;
}

// auth_save(table)
int ModApiAuth::l_auth_save(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (!storage)
		return 0;
	luaL_checktype(L, 1, LUA_TTABLE);
	int table = 1;
	AuthEntry authEntry;
	bool success;
	success = getintfield(L, table, "id", authEntry.id);
	success = success && getstringfield(L, table, "name", authEntry.name);
	success = success && getstringfield(L, table, "password", authEntry.password);
	lua_getfield(L, table, "privileges");
	if (lua_istable(L, -1)) {
		lua_pushnil(L);
		while (lua_next(L, -2)) {
			authEntry.privileges.emplace_back(
					lua_tostring(L, -2)); // the key, not the value
			lua_pop(L, 1);
		}
	} else {
		success = false;
	}
	lua_pop(L, 1); // the table
	success = success && getintfield(L, table, "last_login", authEntry.last_login);

	if (!success) {
		lua_pushboolean(L, false);
		return 1;
	}

	std::vector<const char *> priv_ptrs;
	priv_ptrs.reserve(authEntry.privileges.size());
	for (const std::string &p : authEntry.privileges)
		priv_ptrs.push_back(p.c_str());
	FactoryWorldAuthInput input{authEntry.name.c_str(), authEntry.password.c_str(),
			authEntry.last_login, static_cast<uint32_t>(priv_ptrs.size()), priv_ptrs.data()};
	lua_pushboolean(L, factory_world_auth_save(storage, authEntry.id, &input) == 0);
	return 1;
}

// auth_create(table)
int ModApiAuth::l_auth_create(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (!storage)
		return 0;
	luaL_checktype(L, 1, LUA_TTABLE);
	int table = 1;
	AuthEntry authEntry;
	bool success;
	// no meaningful id field, we assume
	success = getstringfield(L, table, "name", authEntry.name);
	success = success && getstringfield(L, table, "password", authEntry.password);
	lua_getfield(L, table, "privileges");
	if (lua_istable(L, -1)) {
		lua_pushnil(L);
		while (lua_next(L, -2)) {
			authEntry.privileges.emplace_back(
					lua_tostring(L, -2)); // the key, not the value
			lua_pop(L, 1);
		}
	} else {
		success = false;
	}
	lua_pop(L, 1); // the table
	success = success && getintfield(L, table, "last_login", authEntry.last_login);

	if (!success)
		return 0;

	std::vector<const char *> priv_ptrs;
	priv_ptrs.reserve(authEntry.privileges.size());
	for (const std::string &p : authEntry.privileges)
		priv_ptrs.push_back(p.c_str());
	FactoryWorldAuthInput input{authEntry.name.c_str(), authEntry.password.c_str(),
			authEntry.last_login, static_cast<uint32_t>(priv_ptrs.size()), priv_ptrs.data()};
	uint64_t new_id = 0;
	if (factory_world_auth_create(storage, &input, &new_id) == 0) {
		authEntry.id = new_id;
		pushAuthEntry(L, authEntry);
		return 1;
	}

	return 0;
}

// auth_delete(name)
int ModApiAuth::l_auth_delete(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (!storage)
		return 0;
	std::string name(luaL_checkstring(L, 1));
	lua_pushboolean(L, factory_world_auth_delete(storage, name.c_str()) == 0);
	return 1;
}

// auth_list_names()
int ModApiAuth::l_auth_list_names(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (!storage)
		return 0;
	FactoryWorldStringList list{0, nullptr};
	if (factory_world_auth_list_names(storage, &list) != 0)
		return 0;
	lua_createtable(L, list.count, 0);
	int table = lua_gettop(L);
	for (uint32_t i = 0; i < list.count; i++) {
		lua_pushstring(L, list.items[i]);
		lua_rawseti(L, table, i + 1);
	}
	factory_world_string_list_free(&list);
	return 1;
}

// auth_reload()
int ModApiAuth::l_auth_reload(lua_State *L)
{
	NO_MAP_LOCK_REQUIRED;
	WorldHandle *storage = getWorldStorage(L);
	if (storage)
		factory_world_auth_reload(storage);
	return 0;
}

void ModApiAuth::Initialize(lua_State *L, int top)
{

	lua_newtable(L);
	int auth_top = lua_gettop(L);

	registerFunction(L, "read", l_auth_read, auth_top);
	registerFunction(L, "save", l_auth_save, auth_top);
	registerFunction(L, "create", l_auth_create, auth_top);
	registerFunction(L, "delete", l_auth_delete, auth_top);
	registerFunction(L, "list_names", l_auth_list_names, auth_top);
	registerFunction(L, "reload", l_auth_reload, auth_top);

	lua_setfield(L, top, "auth");
}
