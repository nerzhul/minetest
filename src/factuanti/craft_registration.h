// Factuanti — player craft registration from the Rust core (F06).
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// CraftDefPod mirrors factory_rust/src/types.rs (#[repr(C)]). Field order and
// types MUST stay in sync with the Rust side — see the static_assert in
// src/test/test_factuanti.cpp.
#pragma once

#include "craftdef.h" // IWritableCraftDefManager, IGameDef, CraftDefinition*

#include <cstdint>

extern "C" {

// A player craft POD: shapeless with a single input type. The C++ adapter
// expands it into `input_count` per-slot recipe entries (Luanti shapeless
// crafting matches per slot, up to the 3×3 grid).
struct CraftDefPod {
	const char *output;    // required, e.g. "factuanti:furnace_mk1"
	const char *input;     // required, e.g. "factuanti:stone"
	uint16_t output_count; // output count
	uint16_t input_count;  // number of input slots, ≤ 9
};

typedef void (*CraftRegisterCallback)(const CraftDefPod *def);

uint32_t factory_register_crafts(CraftRegisterCallback callback);

} // extern "C"

namespace factuanti {

/// Register every player craft defined in Rust with the CraftDefManager.
/// Must run before CraftDefManager::initHashes() so the recipes are hashed.
/// Returns the number of crafts registered.
u32 registerCraftsFromRust(IWritableCraftDefManager *craftdef,
		IGameDef *gamedef);

} // namespace factuanti