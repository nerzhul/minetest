#include "machine_inventory.h"

#include "factuanti/factory_bridge.h"
#include "factuanti/node_registration.h"
#include "inventory.h"
#include "log.h"
#include "map.h"
#include "nodemetadata.h"

namespace factuanti {

bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		const IItemDefManager *itemdef)
{
	const NodeFactuantiInfo *info = getNodeFactuantiInfo(nodename);
	if (!info) {
		// Unregistered node: cannot happen on the generic path (the Rust
		// registry gate only fires for registered has_inventory nodes);
		// defensive no-op.
		return false;
	}

	NodeMetadata *meta = map.getNodeMetadata(pos);

	if (!meta) {
		meta = new NodeMetadata(itemdef);
		map.setNodeMetadata(pos, meta);
	}

	// Description (client-side tooltip)
	if (!info->description.empty() && !meta->contains("description"))
		meta->setString("description", info->description);

	// Inventory lists
	if (info->has_inventory) {
		Inventory *inv = meta->getInventory();
		if (inv) {
			if (info->inventory_input_size > 0 && !inv->getList("input"))
				inv->addList("input", info->inventory_input_size);
			if (info->inventory_output_size > 0 && !inv->getList("output"))
				inv->addList("output", info->inventory_output_size);
		}
	}

	if (info->has_formspec)
		meta->setString("formspec_type", "factory_machine");

	return true;
}

void storeNodeContainerMetadata(Map &map, v3s16 pos,
		const std::string &nodename, const IItemDefManager *itemdef)
{
	// F04 step 10: the Rust NodeRegistry is the dispatch authority for
	// container storage. A node gets its idempotent native metadata whenever
	// the registry marks it has_inventory, independent of engine groups —
	// factuanti:chest carries no factory group but has real 8+8 lists.
	const NodeRegInfoPod reginfo =
			factory_node_registration_info(nodename.c_str());
	if (!reginfo.has_inventory)
		return;
	createMachineMetadata(map, pos, nodename, itemdef);
}

} // namespace factuanti