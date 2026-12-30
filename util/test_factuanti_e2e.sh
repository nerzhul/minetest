#!/bin/bash
# Factuanti — F09 Tier-2 stock-client end-to-end harness runner (guide 11a F09,
# WP3 increment 3.6 + 0.1).
#
# Starts a REAL `factuantiserver` process on a throwaway world with the
# `factuanti` game, waits for it to finish initialization (the server only
# starts listening after Server::init() — which includes the Rust factory
# core, the FactoryBridge and the NativePersistenceAdapter recovery — has
# run), seeds the test player's auth entry, scans the log for Factuanti/server
# errors, runs the headless stock-protocol driver (`factuanti_e2e_driver`)
# against the real server, records the results, and shuts the server down
# cleanly.
#
# The driver is the Tier-2 client: it speaks the stock Luanti wire protocol
# (handshake, SRP, join, INTERACT_PLACE, inventory observation) reusing the
# engine's own network stack without IrrlichtMt/GUI, so the stock client
# binary stays unmodified (11a F01/F09 rule). The spike scenario (connect +
# join + place + authoritative confirmation) is increment 0.1; the remaining
# 11a F09 acceptance scenarios (increments 1.1–1.3) plug in as additional
# driver scenarios recorded in the same results log.
#
# Usage: util/test_factuanti_e2e.sh
# Env:   FACTUANTI_SERVER (server binary), FACTUANTI_DRIVER (driver binary),
#        FACTUANTI_GAMEID (default: factuanti), FACTUANTI_PORT,
#        FACTUANTI_MAPGEN (survival world mapgen, default: v6),
#        FACTUANTI_SKIP_TIER0 (set to 1 to skip the Tier-0 scenario),
#        FACTUANTI_TIER0_SEED (Tier-0 world seed, default: 777 — the pinned
#        human-run seed of SURVIVAL.md §1),
#        FACTUANTI_SKIP_SURVIVAL (set to 1 to skip the survival scenarios —
#        they dig hundreds of nodes and take minutes)

set -u

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$dir/.."
server=${FACTUANTI_SERVER:-$root/bin/factuantiserver}
driver=${FACTUANTI_DRIVER:-$root/bin/factuanti_e2e_driver}
gameid=${FACTUANTI_GAMEID:-factuanti}
# A free-ish port; the server binds it for the run.
port=${FACTUANTI_PORT:-39253}
# The stock-protocol test peer's identity. The auth entry is seeded with the
# SAME password so the driver logs in through the real SRP path (the auth
# database is opened at server start, so the seed must precede the server).
# 'interact' gates INTERACT/inventory actions; 'give' gates the /giveme and
# /give chat commands (Rust registry entries — the generic command
# transport dispatches them before the builtin chat hook).
driver_name=E2eDriver
driver_password=e2e-secret
driver_privs=interact,give,privs

results="$root/tests/factuanti_e2e_results.log"
log="$root/tests/factuanti_e2e_server.log"
mkdir -p "$root/tests"

[ -x "$server" ] || { echo "server binary not found or not executable: $server"; exit 1; }
[ -x "$driver" ] || { echo "driver binary not found or not executable: $driver"; exit 1; }

worldpath="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_e2e_t2.XXXXXX")"
tier0_world=""
tier0_pid=""
survival_world=""
survival_pid=""
cleanup() {
	# The exit status that triggered this trap (an `exit N` below, or a
	# signal death): the kill/wait/rm dance below can otherwise swallow it
	# (observed: a FAIL run exiting 0), so it is captured here and re-exited
	# explicitly — CI integrity requires a non-zero status on failure.
	local rc=$?
	# Shut the servers down (SIGTERM), then remove the throwaway worlds.
	[ -n "${server_pid:-}" ] && kill "$server_pid" 2>/dev/null
	wait "${server_pid:-0}" 2>/dev/null
	[ -n "${tier0_pid:-}" ] && kill "$tier0_pid" 2>/dev/null
	wait "${tier0_pid:-0}" 2>/dev/null
	[ -n "${survival_pid:-}" ] && kill "$survival_pid" 2>/dev/null
	wait "${survival_pid:-0}" 2>/dev/null
	rm -rf "$worldpath"
	[ -n "$tier0_world" ] && rm -rf "$tier0_world"
	[ -n "$survival_world" ] && rm -rf "$survival_world"
	exit "$rc"
}
trap cleanup EXIT

echo "== Factuanti F09 Tier-2 harness =="
echo "server : $server"
echo "driver : $driver"
echo "gameid : $gameid"
echo "world  : $worldpath"

# Seed the test player's auth entry BEFORE the server starts (the unified
# world storage is opened at startup). Since plan 14 the engine persists
# everything in ONE Rust-owned database: the driver seeds <world>/world.sqlite
# (the auth / user_privileges tables, matching the Rust schema factory), and
# the server completes any missing tables idempotently on open. world.mt stays
# untouched so the F08 FreshStart path (no world.mt = proven-new-world) stays
# intact.
if ! "$driver" --seed-auth "$worldpath" "$driver_name" "$driver_password" \
		"$driver_privs"; then
	echo "auth seed failed"
	exit 1
fi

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
driver_status=SKIP
if [ "$ready" -eq 1 ]; then
	# Initialization completed. Fail the run on any Factuanti/server error in
	# the log (a Factuanti core/bridge/persistence failure logs at error level).
	if grep -Eq "Factuanti:.*(returned null|failed|error)|ServerException|ACTIVE OBJ" "$log"; then
		status=FAIL
		echo "error detected during initialization"
	else
		status=PASS
		# The headless stock-protocol client now drives the real server:
		# handshake → SRP login → join → /giveme → INTERACT_PLACE → the
		# authoritative TOCLIENT_ADDNODE confirmation + inventory consumption
		# (WP3 increment 0.1 spike). The driver records its own run line in
		# the results log (the harness contract: a row flips to EXECUTED only
		# with a recorded run).
		echo "== driver scenario: spike-place =="
		if "$driver" --host 127.0.0.1 --port "$port" \
				--name "$driver_name" --password "$driver_password" \
				--scenario spike --results-log "$results"; then
			:
		else
			driver_status=FAIL
			echo "driver spike scenario FAILED (see output above)"
		fi
		# The F09 furnace production chain (WP3 increment 1.1): fill an
		# output and hold a cycle, drag inputs mid-cycle, edit inventories
		# during production — conservation asserted, authoritative results
		# observed through the stock-client packets.
		echo "== driver scenario: cycle =="
		if "$driver" --host 127.0.0.1 --port "$port" \
				--name "$driver_name" --password "$driver_password" \
				--scenario cycle --results-log "$results"; then
			:
		else
			driver_status=FAIL
			echo "driver cycle scenario FAILED (see output above)"
		fi
		# Increment 3e runtime row: the drop → item-entity → pickup loop
		# through the builtin path — the routed Drop fires item_OnDrop
		# (the builtin spawns the entity) + the Rust TAKE, and the punch
		# routes through core.item_pickup → core.add_item_to_player →
		# the Rust adapter (the live Lua → Rust inventory bridge).
		echo "== driver scenario: drop-pickup =="
		if "$driver" --host 127.0.0.1 --port "$port" \
				--name "$driver_name" --password "$driver_password" \
				--scenario drop_pickup --results-log "$results"; then
			:
		else
			driver_status=FAIL
			echo "driver drop-pickup scenario FAILED (see output above)"
		fi
		# NOTE: no water-flow e2e step — water is a terrain-role node and
		# the F01/F10 placement gate refuses to place non-placeable nodes
		# (base-Luanti semantics: no water bucket), so a protocol client can
		# not seed liquid activity. The liquid simulation is proven by the
		# registration unit test (src/test/test_factuanti.cpp), the stock
		# engine tick code, and in-game validation on natural water.
		[ "$driver_status" = FAIL ] || driver_status=PASS
		[ "$driver_status" = PASS ] || status=FAIL
	fi
else
	echo "server did not reach the listening state within the timeout"
fi

# --- Tier-0 acceptance scenario (roadmap T0.3): a dedicated server on its
# own fresh v6 world. The scenario is the P0 human-acceptance loop automated
# (guide form + HUDs, bare-hand refusals, wooden pickaxe craft, bounded
# coal descent, M0 -> ceiling 1 -> phase P1) with NO /give, NO creative and
# NO direct FFI; it gets its own world so the Tier-1 survival regression
# scenarios keep a pristine fresh-world run and a Tier-0 failure cannot
# cascade into their status. Seed 777 is the pinned human-run seed
# (SURVIVAL.md §1); override with FACTUANTI_TIER0_SEED for freshness
# experiments. Skippable with FACTUANTI_SKIP_TIER0=1 for fast iteration.
tier0_status=SKIP
if [ "${FACTUANTI_SKIP_TIER0:-0}" != 1 ]; then
	tier0_world="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_e2e_tier0.XXXXXX")"
	tier0_port=$((port + 3))
	tier0_log="$root/tests/factuanti_e2e_tier0_server.log"
	echo "== tier0 world: $tier0_world (mapgen ${FACTUANTI_MAPGEN:-v6}) =="
	if ! "$driver" --seed-auth "$tier0_world" "$driver_name" \
			"$driver_password" "$driver_privs" >/dev/null; then
		echo "tier0 auth seed failed"
		tier0_status=FAIL
	else
		printf 'mg_name = %s\nseed = %s\n\n[end_of_params]\n' \
			"${FACTUANTI_MAPGEN:-v6}" "${FACTUANTI_TIER0_SEED:-777}" \
			>"$tier0_world/map_meta.txt"
		: >"$tier0_log"
		"$server" --gameid "$gameid" --world "$tier0_world" \
				--port "$tier0_port" >>"$tier0_log" 2>&1 &
		tier0_pid=$!
		t_ready=0
		n=60
		while [ "$n" -gt 0 ]; do
			if grep -q "listening on" "$tier0_log" 2>/dev/null; then
				t_ready=1
				break
			fi
			if ! kill -0 "$tier0_pid" 2>/dev/null; then
				break
			fi
			sleep 0.5
			((n-=1))
		done
		if [ "$t_ready" -ne 1 ]; then
			echo "tier0 server did not reach the listening state"
			tier0_status=FAIL
			tail -n 20 "$tier0_log"
		elif grep -Eq "Factuanti:.*(returned null|failed|error)|ServerException|ACTIVE OBJ" \
				"$tier0_log"; then
			echo "error detected during tier0 initialization"
			tier0_status=FAIL
		else
			echo "== driver scenario: tier0_survival =="
			if "$driver" --host 127.0.0.1 --port "$tier0_port" \
					--name "$driver_name" --password "$driver_password" \
					--scenario tier0_survival --results-log "$results"; then
				tier0_status=PASS
			else
				tier0_status=FAIL
				echo "driver tier0_survival scenario FAILED (see output above)"
			fi
			# The T0.3 row also asserts "no panic output": a Rust panic
			# during the run prints to the server log (the fail-closed FFI
			# boundaries contain it, but the panic message is honest
			# evidence of a regression). Checked BEFORE the shutdown — the
			# known pre-existing shutdown crash (roadmap S1) happens after
			# this point, when the cleanup trap kills the server.
			if [ "$tier0_status" != FAIL ] && grep -q "panicked" "$tier0_log"; then
				echo "panic output detected during the tier0 run"
				tier0_status=FAIL
			fi
		fi
	fi
fi

# --- Survival scenarios (early-gameplay plan): a further server on a fresh
# v6 world. The survival contract is "no /give, no creative, no direct FFI"
# — the cycle run above pollutes the player store with /give items, so the
# survival scenarios get their own world (and their own server instance).
# The v6 world carries the terrain + the Factuanti ore scatter the bootstrap
# hand-mines (stone, coal, iron). Skippable for fast iteration.
survival_status=SKIP
if [ "${FACTUANTI_SKIP_SURVIVAL:-0}" != 1 ]; then
	survival_world="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_e2e_survival.XXXXXX")"
	survival_port=$((port + 1))
	survival_log="$root/tests/factuanti_e2e_survival_server.log"
	echo "== survival world: $survival_world (mapgen ${FACTUANTI_MAPGEN:-v6}) =="
	if ! "$driver" --seed-auth "$survival_world" "$driver_name" \
			"$driver_password" "$driver_privs" >/dev/null; then
		echo "survival auth seed failed"
		survival_status=FAIL
	else
		# The survival world seed is PINNED by default: v6 forest patches
		# are noisy and some random seeds spawn in treeless zones, where
		# the forest hunt then fails honestly (CI flake). Seed 777 was
		# verified to spawn near a forest. Override with
		# FACTUANTI_SURVIVAL_SEED for freshness experiments (the scenario's
		# honest guards cover ore-luck; DEPTH_FLOOR bounds the shaft).
		cat >"$survival_world/map_meta.txt" <<EOF
mg_name = ${FACTUANTI_MAPGEN:-v6}
seed = ${FACTUANTI_SURVIVAL_SEED:-777}

[end_of_params]
EOF
		: >"$survival_log"
		"$server" --gameid "$gameid" --world "$survival_world" \
				--port "$survival_port" >>"$survival_log" 2>&1 &
		survival_pid=$!
		s_ready=0
		n=60
		while [ "$n" -gt 0 ]; do
			if grep -q "listening on" "$survival_log" 2>/dev/null; then
				s_ready=1
				break
			fi
			if ! kill -0 "$survival_pid" 2>/dev/null; then
				break
			fi
			sleep 0.5
			((n-=1))
		done
		if [ "$s_ready" -ne 1 ]; then
			echo "survival server did not reach the listening state"
			survival_status=FAIL
			tail -n 20 "$survival_log"
		elif grep -Eq "Factuanti:.*(returned null|failed|error)|ServerException|ACTIVE OBJ" \
				"$survival_log"; then
			echo "error detected during survival initialization"
			survival_status=FAIL
		else
			# The early-game survival loop (plan increments 0/1): hand-dig
			# stone/coal/iron on a fresh v6 world, craft the Tier-1 bootstrap
			# through the engine craft grid, power the furnace with mined raw
			# coal, purify + smelt iron to ingots — conservation asserted at
			# every phase, no /give.
			echo "== driver scenario: survival_bootstrap =="
			if "$driver" --host 127.0.0.1 --port "$survival_port" \
					--name "$driver_name" --password "$driver_password" \
					--scenario survival_bootstrap --results-log "$results"; then
				:
			else
				survival_status=FAIL
				echo "driver survival_bootstrap scenario FAILED (see output above)"
			fi
			# The stretch automation (plan increment 2): same server instance
			# (the bootstrap's world state carries over — the miner train is
			# built around a reachable deposit of the shaft).
			if [ "$survival_status" != FAIL ]; then
				echo "== driver scenario: survival_automation =="
				if "$driver" --host 127.0.0.1 --port "$survival_port" \
						--name "$driver_name" --password "$driver_password" \
						--scenario survival_automation --results-log "$results"; then
					:
				else
					survival_status=FAIL
					echo "driver survival_automation scenario FAILED (see output above)"
				fi
			fi
			[ "$survival_status" = FAIL ] || survival_status=PASS
		fi
	fi
fi

# --- F11 wave-1 chain proof (steam-slice plan increment 2) -----------------
# Its own fresh v6 world (the scenario digs its own shaft and places its own
# machine stacks): M0/M1/M3 earned by real actions, the steel + assembler
# chains through the real bridge, conservation asserted on every row.
f11_status=PASS
if [ "${FACTUANTI_SKIP_F11:-0}" != 1 ]; then
	f11_world="$(mktemp -d "${TMPDIR:-/tmp}/factuanti_e2e_f11.XXXXXX")"
	f11_port=$((port + 2))
	f11_log="$root/tests/factuanti_e2e_f11_server.log"
	echo "== f11 world: $f11_world (mapgen ${FACTUANTI_MAPGEN:-v6}) =="
	if ! "$driver" --seed-auth "$f11_world" "$driver_name" \
			"$driver_password" "$driver_privs" >/dev/null; then
		echo "f11 auth seed failed"
		f11_status=FAIL
	else
		# Pinned seed: the scenario's honest guards cover ore-luck (the
		# bounded shaft descent fails honestly when no coal is reached).
		printf 'mg_name = %s\nseed = %s\n\n[end_of_params]\n' \
			"${FACTUANTI_MAPGEN:-v6}" "${FACTUANTI_F11_SEED:-777}" \
			>"$f11_world/map_meta.txt"
		: >"$f11_log"
		"$server" --gameid "$gameid" --world "$f11_world" \
				--port "$f11_port" >>"$f11_log" 2>&1 &
		f11_pid=$!
		f_ready=0
		n=60
		while [ "$n" -gt 0 ]; do
			if grep -q "listening on" "$f11_log" 2>/dev/null; then
				f_ready=1
				break
			fi
			if ! kill -0 "$f11_pid" 2>/dev/null; then
				break
			fi
			sleep 0.5
			((n-=1))
		done
		if [ "$f_ready" -ne 1 ]; then
			echo "f11 server did not reach the listening state"
			f11_status=FAIL
			tail -n 20 "$f11_log"
		elif grep -Eq "Factuanti:.*(returned null|failed|error)|ServerException|ACTIVE OBJ" \
				"$f11_log"; then
			echo "error detected during f11 initialization"
			f11_status=FAIL
		else
			echo "== driver scenario: f11_chains =="
			if "$driver" --host 127.0.0.1 --port "$f11_port" \
					--name "$driver_name" --password "$driver_password" \
					--scenario f11_chains --results-log "$results"; then
				:
			else
				f11_status=FAIL
				echo "driver f11_chains scenario FAILED (see output above)"
			fi
		fi
	fi
fi

# Record the run (the harness contract: a Tier-2 row flips to EXECUTED only when
# its run is recorded here).
{
	echo "=== $(date -u +%Y-%m-%dT%H:%M:%SZ) tier2 server-boot ==="
	echo "gameid=$gameid port=$port result=$status driver=$driver_status tier0=$tier0_status survival=$survival_status f11=$f11_status"
} >>"$results"

echo "result : $status (driver: $driver_status, tier0: $tier0_status, survival: $survival_status, f11: $f11_status)"
echo "log    : $log"
echo "results: $results"

if [ "$status" != "PASS" ] || [ "$tier0_status" = FAIL ] || [ "$survival_status" = FAIL ]; then
	echo "----- server log (tail) -----"
	tail -n 30 "$log"
	if [ -n "${tier0_log:-}" ] && [ -f "${tier0_log:-}" ]; then
		echo "----- tier0 server log (tail) -----"
		tail -n 20 "$tier0_log"
	fi
	if [ -n "${survival_log:-}" ] && [ -f "${survival_log:-}" ]; then
		echo "----- survival server log (tail) -----"
		tail -n 20 "$survival_log"
	fi
	exit 1
fi

cat <<'EOF'

NOTE (Tier-2 status — WP3 + early-gameplay plan + roadmap T0.3):
  The headless stock-protocol client (bin/factuanti_e2e_driver) now runs the
  full chain against the real server: Luanti handshake, SRP login, join,
  /giveme, INTERACT_PLACE and the authoritative TOCLIENT_ADDNODE placement
  confirmation (increment 0.1 spike — recorded in the results log above).
  The Tier-0 acceptance scenario (tier0_survival: guide form + HUDs,
  bare-hand refusals, wooden pickaxe craft, bounded coal descent, M0 ->
  ceiling 1 -> phase P1, no /give) runs on a dedicated fresh v6 world
  (FACTUANTI_SKIP_TIER0=1 skips it). The early-game survival scenarios
  (survival_bootstrap: hand-dig + craft + smelt on a fresh v6 world, no
  /give) run against a further server instance (FACTUANTI_SKIP_SURVIVAL=1
  skips them). Remaining Tier-2 scenarios
  (increments 1.1–1.3): the 11a F09 stock-client acceptance matrix
  (fill/hold cycle, drag mid-cycle, chest-through-belt, edit-during-
  production), the F01 client-prediction row and the F04 step-2 capacity
  proofs plug in as additional driver scenarios recorded here — the stock
  client stays UNMODIFIED (11a F01/F09 rule).
EOF
exit 0