#!/bin/bash
# Factuanti — manual test server (WP3 developer tool), two modes.
#
# Starts a REAL `factuantiserver` for MANUAL client testing (connect
# `bin/factuanti`):
#
#   ephemeral (default)   fresh ("map vierge") world in a temp dir, REMOVED on
#                         exit — no local junk data is left behind (nothing
#                         touches the repo or `worlds/`).
#   --persistent          FIXED world dir (FACTUANTI_TESTWORLD_DIR, default
#                         $HOME/factuanti-testworld), created once and KEPT
#                         across runs — progress, builds and auth survive for
#                         ongoing manual testing. Delete the dir to reset.
#
# Usage: util/factuanti_testworld.sh [--persistent] [port]
#   --persistent  use the fixed persistent world dir instead of a throwaway
#   port          (default ${FACTUANTI_PORT:-30000})
# Env:   FACTUANTI_SERVER (server binary), FACTUANTI_GAMEID (default factuanti)
#        FACTUANTI_TESTWORLD_DIR (persistent world dir; default
#        $HOME/factuanti-testworld)
#
# Mapgen: the engine creates a world's map_meta.txt ONLY if it is absent
# (subgames.cpp), so the script pre-writes it to pick the mapgen WITHOUT
# touching the game's game.conf (mg_name = flat — kept for the deterministic
# e2e tests). Default v6 (varied terrain); override with FACTUANTI_MAPGEN
# (v7, valleys, flat, ...). A random seed keeps each world fresh ("map
# vierge"); FACTUANTI_SEED pins it. The phase-6 Factuanti gangue terrain
# (WP7/WP8) lands later.
#
# Connect with:  bin/factuanti --address 127.0.0.1 --port <port> --name <player>
# Stop with:     Ctrl-C (the server shuts down and the temp world is removed).

set -u

persistent=0
if [ "${1:-}" = "--persistent" ]; then
	persistent=1
	shift
fi

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$dir/.."
server=${FACTUANTI_SERVER:-$root/bin/factuantiserver}
gameid=${FACTUANTI_GAMEID:-factuanti}
port=${1:-${FACTUANTI_PORT:-30000}}
# Mapgen + seed for the world (written into its map_meta.txt when created).
mapgen=${FACTUANTI_MAPGEN:-v6}
seed=${FACTUANTI_SEED:-$((RANDOM + 1))}

[ -x "$server" ] || {
	echo "server binary not found or not executable: $server" >&2
	exit 1
}

# Pre-write a world's map_meta.txt (the engine only creates it when absent),
# selecting the mapgen + seed without touching the game's game.conf. Format
# mirrors what production world creation writes (subgames.cpp) and the e2e
# fixture: mg_name + seed + [end_of_params].
write_map_meta() {
	cat >"$1/map_meta.txt" <<META
# Factuanti manual test world — mapgen override
mg_name = $mapgen
seed = $seed
[end_of_params]
META
}

if [ "$persistent" = 1 ]; then
	# Fixed persistent world dir: created once, kept across runs.
	worldpath=${FACTUANTI_TESTWORLD_DIR:-$HOME/factuanti-testworld}
	if [ ! -f "$worldpath/map_meta.txt" ]; then
		mkdir -p "$worldpath"
		write_map_meta "$worldpath"
		echo "persistent test world created: $worldpath"
	else
		# Show the world's OWN seed (map_meta), not a fresh random one.
		seed=$(sed -n 's/^seed = //p' "$worldpath/map_meta.txt")
		echo "reusing persistent test world: $worldpath (delete it to reset)"
	fi
else
	# A throwaway world in the temp dir (never inside the repo).
	worldpath="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_testworld.XXXXXX")"
	write_map_meta "$worldpath"
fi

server_pid=""
cleanup() {
	# Graceful shutdown (SIGTERM); only the throwaway world is removed.
	if [ -n "$server_pid" ]; then
		kill "$server_pid" 2>/dev/null
		wait "$server_pid" 2>/dev/null
	fi
	if [ "$persistent" != 1 ]; then
		rm -rf "$worldpath"
	fi
}
trap cleanup EXIT INT TERM

echo "== Factuanti manual test server =="
echo "server : $server"
echo "gameid : $gameid"
echo "mapgen : $mapgen (throwaway-world override; game.conf stays flat)"
echo "seed   : $seed"
if [ "$persistent" = 1 ]; then
	echo "world  : $worldpath  (PERSISTENT — kept across runs)"
else
	echo "world  : $worldpath  (throwaway — removed on exit)"
fi
echo "port   : $port"
echo
echo "Connect with a client:"
echo "  bin/factuanti --address 127.0.0.1 --port $port --name <player>"
echo
if [ "$persistent" = 1 ]; then
	echo "--- server output (Ctrl-C stops the server; the world is kept) ---"
else
	echo "--- server output (Ctrl-C stops the server + removes the world) ---"
fi

"$server" --gameid "$gameid" --world "$worldpath" --port "$port" &
server_pid=$!

# Block until the server exits (or Ctrl-C triggers the cleanup trap).
wait "$server_pid"