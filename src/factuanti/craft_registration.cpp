// Factuanti — player craft registration from the Rust core (F06).
// SPDX-License-Identifier: LGPL-2.1-or-later

#include "craft_registration.h"

#include "log.h"

#include <string>
#include <vector>

namespace factuanti {

// Targets for the registration callback (set during registerCraftsFromRust).
static IWritableCraftDefManager *g_craftdef_target = nullptr;
static IGameDef *g_gamedef_target = nullptr;
static u32 g_crafts_registered = 0;

static void craftRegisterCallback(const CraftDefPod *pod)
{
	if (!g_craftdef_target || !g_gamedef_target || !pod ||
			!pod->output || !pod->input) {
		errorstream << "Factuanti: invalid craft pod received" << std::endl;
		return;
	}

	// Expand the single-input shapeless craft into per-slot entries. Luanti
	// shapeless crafting matches per slot (the COUNT hash counts filled
	// slots) and the player grid is 3×3, so the input count must be 1..9.
	const u32 slot_count = pod->input_count;
	if (slot_count == 0 || slot_count > 9) {
		errorstream << "Factuanti: craft '" << pod->output
				<< "' has an invalid input count (" << slot_count
				<< "); skipping" << std::endl;
		return;
	}

	std::vector<std::string> recipe(slot_count, std::string(pod->input));

	// Output itemstring; the count is explicit only when > 1 (a bare name
	// defaults to count 1).
	std::string output(pod->output);
	if (pod->output_count > 1)
		output += " " + std::to_string(pod->output_count);

	CraftReplacements replacements; // no replacement items
	CraftDefinition *def =
			new CraftDefinitionShapeless(output, recipe, replacements);
	// Ownership passes to the manager (see IWritableCraftDefManager::
	// registerCraft: "the pointer belongs to the manager").
	g_craftdef_target->registerCraft(def, g_gamedef_target);
	g_crafts_registered++;
}

u32 registerCraftsFromRust(IWritableCraftDefManager *craftdef,
		IGameDef *gamedef)
{
	if (!craftdef || !gamedef)
		return 0;

	g_craftdef_target = craftdef;
	g_gamedef_target = gamedef;
	g_crafts_registered = 0;

	u32 count = factory_register_crafts(craftRegisterCallback);

	infostream << "Factuanti: " << g_crafts_registered << "/" << count
			<< " player crafts registered from Rust" << std::endl;

	g_craftdef_target = nullptr;
	g_gamedef_target = nullptr;
	return g_crafts_registered;
}

} // namespace factuanti