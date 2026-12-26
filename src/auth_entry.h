// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// The auth record POD, relocated out of `database/database.h` (plan 13
// deletion). Auth persistence now flows through the unified Rust world
// storage (`world.sqlite`) via the FFI, but `AuthEntry` remains the C++
// interchange type for the Lua auth API (`ModApiAuth`) and the FFI
// marshalling, so it lives here independent of the removed database layer.

#pragma once

#include <string>
#include <vector>
#include "irrlichttypes.h"

struct AuthEntry
{
	u64 id;
	std::string name;
	std::string password;
	std::vector<std::string> privileges;
	s64 last_login;
};