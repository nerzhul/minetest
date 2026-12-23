#include "machine_inventory.h"

#include "factuanti/node_registration.h"
#include "inventory.h"
#include "log.h"
#include "map.h"
#include "nodemetadata.h"

namespace factuanti {

bool createMachineMetadata(Map &map, v3s16 pos, const std::string &nodename,
		IItemDefManager *itemdef)
{
	const NodeFactuantiInfo *info = getNodeFactuantiInfo(nodename);
	if (!info) {
		// Node sans infos Factuanti (ne devrait pas arriver : appelé
		// seulement pour les nodes du groupe factory_machine/factory_belt).
		return false;
	}

	NodeMetadata *meta = map.getNodeMetadata(pos);

	if (!meta) {
		meta = new NodeMetadata(itemdef);
		map.setNodeMetadata(pos, meta);
	}

	// Description (tooltip côté client)
	if (!info->description.empty() && !meta->contains("description"))
		meta->setString("description", info->description);

	// Listes d'inventaire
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

} // namespace factuanti