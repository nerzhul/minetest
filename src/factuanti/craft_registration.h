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

// One input item of a multi-input shapeless craft (F06/6.5): a name plus the
// number of per-slot entries it contributes. Mirrors factory_rust/src/types.rs
// (CraftInputPod, #[repr(C)]). Field order and types MUST stay in sync — see
// the static_assert in src/test/test_factuanti.cpp.
struct CraftInputPod {
	const char *name; // required, e.g. "factuanti:iron_plate"
	uint16_t count;   // per-slot entries for this input
};

// A player craft POD: shapeless with one or more input types. The C++ adapter
// expands each inputs[i] into inputs[i].count per-slot recipe entries (Luanti
// shapeless crafting matches per slot; the total across all inputs must be
// 1..9 = the 3×3 grid). The arrays and strings are owned by the Rust caller
// and stay valid for the synchronous registration callback, which copies them.
struct CraftDefPod {
	const char *output;           // required, e.g. "factuanti:furnace_mk1"
	const CraftInputPod *inputs;  // array of input_count descriptors
	uint16_t output_count;        // output count
	uint16_t input_count;         // number of distinct input types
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