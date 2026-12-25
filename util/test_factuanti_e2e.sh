#!/bin/bash
# Factuanti — F09 Tier-2 stock-client end-to-end harness runner (guide 11a F09,
# WP3 increment 3.6).
#
# Starts a REAL `factuantiserver` process on a throwaway world with the
# `factuanti` game, waits for it to finish initialization (the server only
# starts listening after Server::init() — which includes the Rust factory
# core, the FactoryBridge and the NativePersistenceAdapter recovery — has
# run), scans the log for Factuanti/server errors, records the result, and
# shuts the server down cleanly.
#
# This is the Tier-2 foundation: a real server process + the real game running
# together. The scripted STOCK-CLIENT scenarios (place a node through
# INTERACT_PLACE, open a machine formspec, drag a transfer, restart at a crash
# point) that flip the Tier-2 matrix rows are the remaining piece: they need a
# headless/protocol client that can drive Factuanti input (the stock client
# stays unmodified — 11a F01/F09 rule). See the "Remaining" note printed at the
# end. The harness is structured so those scenarios plug in as additional
# recorded steps without changing the server-side contract.
#
# Usage: util/test_factuanti_e2e.sh
# Env:   FACTUANTI_SERVER (server binary), FACTUANTI_GAMEID (default: factuanti)

set -u

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$dir/.."
server=${FACTUANTI_SERVER:-$root/bin/factuantiserver}
gameid=${FACTUANTI_GAMEID:-factuanti}
# A free-ish port; the server binds it for the run.
port=${FACTUANTI_PORT:-39253}

results="$root/tests/factuanti_e2e_results.log"
log="$root/tests/factuanti_e2e_server.log"
mkdir -p "$root/tests"

[ -x "$server" ] || { echo "server binary not found or not executable: $server"; exit 1; }

worldpath="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_e2e_t2.XXXXXX")"
cleanup() {
	# Shut the server down (SIGTERM), then remove the throwaway world.
	[ -n "${server_pid:-}" ] && kill "$server_pid" 2>/dev/null
	wait "$server_pid" 2>/dev/null
	rm -rf "$worldpath"
}
trap cleanup EXIT

echo "== Factuanti F09 Tier-2 harness =="
echo "server : $server"
echo "gameid : $gameid"
echo "world  : $worldpath"

# Start the real server. stdout+stderr are captured; the server runs in the
# foreground of this subshell so we can wait on it and then terminate it.
: >"$log"
"$server" --gameid "$gameid" --world "$worldpath" --port "$port" \
	>>"$log" 2>&1 &
server_pid=$!

# Wait for the server to finish initializing and start listening. Server::init()
# (Rust core + bridge + persistence recovery) runs before the listen socket is
# opened, so "listening on" is the initialization-complete signal.
ready=0
n=60
while [ "$n" -gt 0 ]; do
	if grep -q "listening on" "$log" 2>/dev/null; then
		ready=1
		break
	fi
	# A hard startup failure (bad game, port in use, Factuanti init error) also
	# ends the wait early.
	if ! kill -0 "$server_pid" 2>/dev/null; then
		break
	fi
	sleep 0.5
	((n-=1))
done

status=FAIL
if [ "$ready" -eq 1 ]; then
	# Initialization completed. Fail the run on any Factuanti/server error in
	# the log (a Factuanti core/bridge/persistence failure logs at error level).
	if grep -Eq "Factuanti:.*(returned null|failed|error)|ServerException|ACTIVE OBJ" "$log"; then
		status=FAIL
		echo "error detected during initialization"
	else
		status=PASS
	fi
else
	echo "server did not reach the listening state within the timeout"
fi

# Record the run (the harness contract: a Tier-2 row flips to EXECUTED only when
# its run is recorded here).
{
	echo "=== $(date -u +%Y-%m-%dT%H:%M:%SZ) tier2 server-boot ==="
	echo "gameid=$gameid port=$port result=$status"
} >>"$results"

echo "result : $status"
echo "log    : $log"
echo "results: $results"

if [ "$status" != "PASS" ]; then
	echo "----- server log (tail) -----"
	tail -n 30 "$log"
	exit 1
fi

cat <<'EOF'

NOTE (remaining Tier-2 work — WP3 increment 3.6):
  The real server + game boot is proven above. The scripted STOCK-CLIENT
  scenarios that flip the Tier-2 matrix rows (F01 client prediction, F04 step-2
  capacity) still need a headless/protocol client that can drive Factuanti
  input (INTERACT_PLACE placement, machine formspec submit, belt transfer
  drag, restart-at-crash-point). The stock client stays UNMODIFIED (11a
  F01/F09 rule); plug those scenarios in as additional recorded steps here.
EOF
exit 0