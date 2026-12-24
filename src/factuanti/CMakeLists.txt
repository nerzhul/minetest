# Factuanti C++ bridge sources.
# Compiled into EngineCommon (shared by the client and the server targets).
set(factuanti_SRCS
	${CMAKE_CURRENT_SOURCE_DIR}/craft_registration.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/factory_bridge.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/persistence.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/formspec_bridge.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/machine_inventory.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/node_registration.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/ore_registration.cpp
	${CMAKE_CURRENT_SOURCE_DIR}/placement.cpp
	PARENT_SCOPE)

set(factuanti_HDRS
	${CMAKE_CURRENT_SOURCE_DIR}/craft_registration.h
	${CMAKE_CURRENT_SOURCE_DIR}/factory_bridge.h
	${CMAKE_CURRENT_SOURCE_DIR}/factory_persistence.h
	${CMAKE_CURRENT_SOURCE_DIR}/persistence.h
	${CMAKE_CURRENT_SOURCE_DIR}/formspec_bridge.h
	${CMAKE_CURRENT_SOURCE_DIR}/machine_inventory.h
	${CMAKE_CURRENT_SOURCE_DIR}/node_registration.h
	${CMAKE_CURRENT_SOURCE_DIR}/ore_registration.h
	${CMAKE_CURRENT_SOURCE_DIR}/placement.h
	PARENT_SCOPE)