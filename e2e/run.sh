#!/usr/bin/env bash
# e2e/run.sh - a real pd, the real sidecar and signed tickets, on loopback.
#
# what the rest of this repo can only assume: that pd holds a join until the
# sidecar answers, that every kind of bad ticket is turned away with its
# reason, and that the standing list reaches the game. one dedicated server,
# its sidecar, a directory served from a temp dir, and headless clients.
#
#   PD_BIN=~/src/pd/friends-of-joanna/fojo-net/build/pd.arm64 \
#   PD_BASEDIR=~/src/pd/friends-of-joanna/fojo-net/basedir/data \
#   e2e/run.sh
#
# it needs the game, so it needs a ROM: hosted CI cannot run it. it runs
# anywhere a pd build and a basedir are (a laptop, a self-hosted runner),
# with no agent and no container. without PD_BIN / PD_BASEDIR it exits 77,
# the "skipped" code.
#
#   PD_BIN        a pd binary of the protocol this checkout's sidecar speaks
#   PD_BASEDIR    its basedir data/ (the ROM and the mods), read only
#   SIDECAR_BIN   default: target/release/sidecar, built if missing
#   TICKETS_BIN   default: the sockcore example e2e_tickets, built if missing
#   E2E_DIR       scratch and logs; default a fresh dir under $TMPDIR
#   E2E_PORT      game port, default 27300 (intercom +1, directory +2)
#   E2E_KEEP=1    keep E2E_DIR after a green run (a red run always keeps it)
#   E2E_CASES     which groups run, default "deny standing captain election browse ticketfile pass signin". each
#                 group boots its own clients, so a box with a time limit
#                 can take them one run at a time.
#   E2E_REQUIRE_CAPTAIN=1   a pd without captain rights (c-net-captain) is a
#                 FAIL instead of a skip.
#   E2E_REQUIRE_PASS=1   a pd that cannot sign in with a pass (pass.json and
#                 its device key) is a FAIL instead of a skip.
#   E2E_REQUIRE_SIGNIN=1   a pd that does not start the sign-in helper from its
#                 menus is a FAIL instead of a skip.
#   E2E_XVFB      yes|no; default yes on linux when Xvfb is installed. on a
#                 mac the clients open real windows.
#
# one line per check: ok / FAIL / skip. exit 0 all ok, 1 something failed.
# needs python3 (the directory's http server, and e2e/ic.py for the intercom).
#
# every process is tracked by pid and only those are killed: this never
# touches a pd of yours that happens to be running.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")

[ -n "${PD_BIN:-}" ] && [ -n "${PD_BASEDIR:-}" ] || {
	echo "skip  e2e: set PD_BIN and PD_BASEDIR (this needs the game and a ROM)"
	exit 77
}
[ -x "$PD_BIN" ] || { echo "FAIL  PD_BIN $PD_BIN is not an executable"; exit 1; }
[ -d "$PD_BASEDIR" ] || { echo "FAIL  PD_BASEDIR $PD_BASEDIR is not a directory"; exit 1; }
command -v python3 >/dev/null || { echo "FAIL  python3 is needed"; exit 1; }

SIDECAR_BIN="${SIDECAR_BIN:-$repo/target/release/sidecar}"
TICKETS_BIN="${TICKETS_BIN:-$repo/target/release/examples/e2e_tickets}"
[ -x "$SIDECAR_BIN" ] || (cd "$repo" && cargo build --release -p sidecar) || exit 1
[ -x "$TICKETS_BIN" ] || (cd "$repo" && cargo build --release -p sockcore --example e2e_tickets) || exit 1

R="${E2E_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/fojo-e2e.XXXXXX")}"
PORT="${E2E_PORT:-27300}"
API=$((PORT + 1))
WWW=$((PORT + 2))
if [ -z "${E2E_XVFB:-}" ]; then
	if [ "$(uname)" = Linux ] && command -v Xvfb >/dev/null; then E2E_XVFB=yes; else E2E_XVFB=no; fi
fi
D0="${E2E_DISPLAY0:-90}"
CASES=" ${E2E_CASES:-deny standing captain election browse ticketfile pass signin} "
wants() { case "$CASES" in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

mkdir -p "$R/host" "$R/www" "$R/tickets"
fail=0
pids=""

say() { # say <ok|FAIL|skip> <what> [detail]
	[ "$1" = FAIL ] && fail=1
	printf '%-5s %s%s\n' "$1" "$2" "${3:+  ($3)}"
}
track() { pids="$pids $1"; }
cleanup() {
	for p in $pids; do kill "$p" 2>/dev/null; done
	sleep 1
	for p in $pids; do kill -9 "$p" 2>/dev/null; done
	if [ "$fail" = 0 ] && [ "${E2E_KEEP:-0}" != 1 ]; then rm -rf "$R"; else echo "logs: $R"; fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# wait_for <secs> <file> <pattern>: 0 once the file has a line matching
wait_for() {
	local i=0
	while [ "$i" -lt "$1" ]; do
		grep -a -q -- "$3" "$2" 2>/dev/null && return 0
		sleep 1
		i=$((i + 1))
	done
	return 1
}
has() { grep -a -q -- "$2" "$1" 2>/dev/null; }

# the next X display nobody holds: a stale lock from some other Xvfb is common
nextd=$D0
free_display() {
	while [ -e "/tmp/.X$nextd-lock" ] || [ -e "/tmp/.X11-unix/X$nextd" ]; do nextd=$((nextd + 1)); done
	disp=$nextd
	nextd=$((nextd + 1))
}
# run_pd <name> args...: a pd in its own savedir (and its own X display)
run_pd() {
	local name=$1 disp=0
	shift 1
	mkdir -p "$R/$name"
	[ "$E2E_XVFB" = yes ] && free_display
	(
		cd "$R/$name" || exit 1
		export SDL_AUDIODRIVER=dummy
		if [ "$E2E_XVFB" = yes ]; then
			export LIBGL_ALWAYS_SOFTWARE=1 LP_NUM_THREADS="${LP_NUM_THREADS:-1}"
			Xvfb ":$disp" -screen 0 320x240x24 -nolisten tcp >xvfb.txt 2>&1 &
			xpid=$!
			trap 'kill $xpid 2>/dev/null' EXIT
			export DISPLAY=":$disp"
			sleep 1
		fi
		"$PD_BIN" --basedir "$PD_BASEDIR" --savedir "$R/$name" --no-sound --no-upnp --no-advertise --log "$@" >out.txt 2>&1
	) &
	track $!
	last_pid=$!
}
# client <name> <ticket|none>
client() {
	local t=()
	[ "$2" = none ] || t=(--ticket "$R/tickets/$2.ticket")
	# the client's own intercom, with the forwarded verbs allowed locally, so
	# the test can type a line as that player
	mkdir -p "$R/$1"
	printf '[Api]\nAllow=verdict,standing,state,list,squad,teleport,order,stage,diff,roles,kick\n' >"$R/$1/pd.ini"
	run_pd "$1" --connect "127.0.0.1:$PORT" --api-port 0 ${t[@]+"${t[@]}"}
}
ic() { python3 "$here/ic.py" "$@" 2>&1; }

# the directory, as the operator would publish it: one server, one standing account
directory() { # directory <who>...
	local list="" w
	for w in "$@"; do list="$list${list:+,}\"account:did:plc:e2e$w\""; done
	printf '{"version":1,"servers":[{"name":"e2e","host":"127.0.0.1","port":%s,"proto":0,"standing":[%s]}]}\n' \
		"$PORT" "$list" >"$R/www/servers.json.new"
	mv "$R/www/servers.json.new" "$R/www/servers.json"
}
# a client's id on the server, by account (netdiag)
id_of() {
	grep -a "netcl" "$R/host/diag.csv" 2>/dev/null | grep -a "account=did:plc:e2e$1 " | tail -n 1 |
		sed -n 's/.*[ ,]id=\([0-9]*\) .*/\1/p'
}
# latest netdiag sample of a client's standing flag, by account
standing_of() {
	grep -a "netcl" "$R/host/diag.csv" 2>/dev/null | grep -a "account=did:plc:e2e$1 " | tail -n 1 |
		sed -n 's/.*standing=\([01]\).*/\1/p'
}
# latest netdiag sample of whose rights a client holds: 0 none, 1 the chair, 2 standing
captain_of() {
	grep -a "netcl" "$R/host/diag.csv" 2>/dev/null | grep -a "account=did:plc:e2e$1 " | tail -n 1 |
		sed -n 's/.*captain=\([0-9]\).*/\1/p'
}
wait_captain() { # wait_captain <secs> <who> <0|1|2>
	local i=0
	while [ "$i" -lt "$1" ]; do
		[ "$(captain_of "$2")" = "$3" ] && return 0
		sleep 1
		i=$((i + 1))
	done
	return 1
}
wait_standing() { # wait_standing <secs> <who> <0|1>
	local i=0
	while [ "$i" -lt "$1" ]; do
		[ "$(standing_of "$2")" = "$3" ] && return 0
		sleep 1
		i=$((i + 1))
	done
	return 1
}

# ---- bring it up ---------------------------------------------------------
"$TICKETS_BIN" "$R/tickets" || { say FAIL "test tickets minted"; exit 1; }
directory joanna
(cd "$R/www" && exec python3 -m http.server "$WWW" --bind 127.0.0.1 >/dev/null 2>&1) &
track $!

# the server reads the sidecar's standing file, lets the crew vote, and lets
# the intercom ask `players`
printf '[Captain]\nStandingFile=%s\nEnable=1\nElect=1\n[Api]\nAllow=verdict,standing,state,list,squad,players\n' \
	"$R/host/standing.list" >"$R/host/pd.ini"
# --team-wait 3 with two clients: everyone stays in the lobby
run_pd host --dedicated --port "$PORT" --api-port "$API" --netdiag "$R/host/diag.csv" \
	--team 0 --team-roles c,b,c,c,c --team-wait 3 --verify required

(
	cd "$R/host" || exit 1
	SIDECAR_SERVERS_URL="http://127.0.0.1:$WWW/servers.json" SIDECAR_INSTANCE=e2e SIDECAR_VERIFY=required \
		SIDECAR_STANDING_FILE="$R/host/standing.list" SIDECAR_LOG_DIR="$R/host" SIDECAR_API_JSON="$R/host/api.json" \
		SIDECAR_STATUS_FILE="$R/host/status.json" SIDECAR_AUTH_PUBKEY="$R/tickets/auth.pub" SIDECAR_POLL_SECS=4 \
		SIDECAR_REVOKED_FILE="$R/tickets/revoked.list" \
		RUST_LOG=info NO_COLOR=1 exec "$SIDECAR_BIN" run >sidecar.txt 2>&1
) &
track $!
SC="$R/host/sidecar.txt"
LOG="$R/host/pd.log"

if wait_for 90 "$SC" "reconnected to the intercom\|nudges and verdicts enabled"; then
	say ok "server up, sidecar on its intercom"
else
	say FAIL "server up, sidecar on its intercom" "see $R/host/out.txt and sidecar.txt"
	exit 1
fi
# the sidecar finds pd within a second now; its first directory pass may be after that
wait_for 20 "$SC" "wrote .*standing.list (1 standing)" && say ok "sidecar wrote the standing file from the directory" ||
	say FAIL "sidecar wrote the standing file from the directory"

# ---- joins that must be turned away ---------------------------------------
if wants deny; then
# all three knock at once (each boots a whole game first); the reasons tell
# them apart, the join ids are whatever order they arrived in.
client deny-none none
p1=$last_pid
client deny-expired expired
p2=$last_pid
client deny-forged forged
p3=$last_pid
denied() { # denied <ticket> <reason>
	if wait_for 75 "$LOG" "denied: $2"; then
		has "$SC" "Deny { reason: \"$2\" }" && say ok "$1: sidecar denies, \"$2\"" || say FAIL "$1: sidecar denies, \"$2\""
		# pd.log, not stdout: stdout is block-buffered until the client exits
		wait_for 10 "$R/deny-$1/pd.log" "declined the join: $2" && say ok "$1: the player is told why" ||
			say FAIL "$1: the player is told why" "no 'declined the join: $2' in the client's pd.log"
	else
		say FAIL "$1: pd denies the join" "no 'denied: $2' in pd.log"
	fi
}
denied none "no ticket"
denied expired "ticket expired"
denied forged "bad signature"
kill "$p1" "$p2" "$p3" 2>/dev/null
fi

# ---- joins that are let in -------------------------------------------------
if wants standing || wants captain || wants election || wants browse; then
client velvet velvet
client joanna joanna
wait_for 75 "$LOG" "accepted as did:plc:e2evelvet" && say ok "velvet: accepted by her ticket's did" ||
	say FAIL "velvet: accepted by her ticket's did"
wait_for 75 "$LOG" "accepted as did:plc:e2ejoanna" && say ok "joanna: accepted by her ticket's did" ||
	say FAIL "joanna: accepted by her ticket's did"
wait_standing 20 joanna 1 && say ok "joanna: standing=1 on the server" || say FAIL "joanna: standing=1 on the server" "got '$(standing_of joanna)'"
# netdiag writes once a second: her line may not be there the moment she is in
wait_standing 10 velvet 0 && say ok "velvet: standing=0 on the server" || say FAIL "velvet: standing=0 on the server" "got '$(standing_of velvet)'"
fi

# ---- the standing list: a label that follows the directory ------------------
if wants standing; then
wait_for 15 "$LOG" "CAPTAIN standing .* account:did:plc:e2ejoanna" && say ok "joanna: the diary says CAPTAIN standing" ||
	say FAIL "joanna: the diary says CAPTAIN standing"
has "$LOG" "CAPTAIN standing .* account:did:plc:e2evelvet" && say FAIL "velvet: no CAPTAIN line" "she got one" ||
	say ok "velvet: no CAPTAIN line"
ic "$R/host" players | grep -q "standing captain" && say ok "\`players\` tags the standing captain" ||
	say FAIL "\`players\` tags the standing captain"

# a verb outside every allow-list, typed by each of them: the host refuses both
# alike. standing is not a way around Net.ClientAllow.
ic "$R/velvet" teleport player 1 >/dev/null
ic "$R/joanna" teleport player 1 >/dev/null
sleep 3
c=$(grep -a -c "teleport: not yours to run" "$LOG" 2>/dev/null)
[ "$c" = 2 ] && say ok "teleport is refused for the captain and the crew alike" ||
	say FAIL "teleport is refused for the captain and the crew alike" "$c refusals in pd.log, wanted 2"

# the operator edits the directory; nobody rejoins
directory velvet
if wait_standing 30 velvet 1 && wait_standing 10 joanna 0; then
	say ok "the directory changed: velvet is standing, joanna is not, nobody rejoined"
else
	say FAIL "the directory changed: velvet is standing, joanna is not, nobody rejoined" \
		"velvet=$(standing_of velvet) joanna=$(standing_of joanna)"
fi
has "$SC" "captain standing reload" && say ok "the sidecar nudged pd to reload" || say FAIL "the sidecar nudged pd to reload"
fi

# ---- captain rights (board c-net-captain) ----------------------------------
# a line typed by a player goes to the host as that player; the host decides.
# everything here happens in the lobby (--team-wait 3 with two clients).
if wants captain; then
J=$(id_of joanna)
V=$(id_of velvet)
lines() { grep -a -c -- "$1" "$LOG" 2>/dev/null; }

directory joanna
wait_standing 30 joanna 1 && wait_standing 10 velvet 0 || say FAIL "captain: joanna alone on the list" "joanna=$(standing_of joanna) velvet=$(standing_of velvet)"

# does this pd give a captain anything? her own roles line is the probe.
ic "$R/joanna" roles b,c,a,c >/dev/null
if ! wait_for 8 "$LOG" "CAPTAIN roles .* id=$J "; then
	if [ "${E2E_REQUIRE_CAPTAIN:-0}" = 1 ]; then
		say FAIL "a standing captain sets the roles" "no 'CAPTAIN roles' line: this pd has no captain rights"
	else
		say skip "captain rights" "this pd gives a standing captain nothing yet (c-net-captain)"
	fi
else
	say ok "a standing captain sets the roles"
	ic "$R/joanna" stage 0 >/dev/null
	wait_for 8 "$LOG" "CAPTAIN stage .* id=$J " && say ok "a standing captain sets the stage" || say FAIL "a standing captain sets the stage"

	ic "$R/velvet" roles b,c,c,a >/dev/null
	sleep 3
	if has "$LOG" "roles: not yours to run" && [ "$(lines "CAPTAIN roles .* id=$V ")" = 0 ]; then
		say ok "the crew's roles line is refused"
	else
		say FAIL "the crew's roles line is refused"
	fi

	ic "$R/joanna" kick 0 >/dev/null
	wait_for 8 "$LOG" "CAPTAIN kick .* id=$J refused target=0 " && say ok "a captain cannot kick the server's seat" ||
		say FAIL "a captain cannot kick the server's seat"

	# rights follow the list, live: off it, her line is the crew's
	directory velvet
	wait_standing 30 joanna 0
	before=$(lines "CAPTAIN roles .* id=$J ")
	ic "$R/joanna" roles b,c,c,c >/dev/null
	sleep 3
	[ "$(lines "CAPTAIN roles .* id=$J ")" = "$before" ] && say ok "off the list, her roles line is refused" ||
		say FAIL "off the list, her roles line is refused"

	# two standing captains: both hold rights, neither can kick the other
	directory joanna velvet
	wait_standing 30 joanna 1 && wait_standing 10 velvet 1
	ic "$R/velvet" roles b,a,c,c >/dev/null
	wait_for 8 "$LOG" "CAPTAIN roles .* id=$V " && say ok "two standing captains both hold rights" || say FAIL "two standing captains both hold rights"
	ic "$R/joanna" kick "$V" >/dev/null
	wait_for 8 "$LOG" "CAPTAIN kick .* id=$J refused target=$V " && say ok "a captain cannot kick another standing captain" ||
		say FAIL "a captain cannot kick another standing captain"

	# and the kick that is allowed: crew, in the lobby
	directory joanna
	wait_standing 30 velvet 0
	ic "$R/joanna" kick "$V" >/dev/null
	if wait_for 8 "$LOG" "CAPTAIN kick .* id=$J target=$V " && wait_for 15 "$R/velvet/pd.log" "NET: disconnected"; then
		say ok "a captain kicks crew in the lobby, and they are gone"
	else
		say FAIL "a captain kicks crew in the lobby, and they are gone"
	fi
fi
fi

# ---- the election (board c-net-captain): the chair, with nobody standing ---
# two crew, so the nominator's yes is half and the second yes is a majority.
# the operator's verbs (captain <name> | none | veto | sign) are the server's
# terminal's and are not typed here; fojo-net's captainrights_test has them.
if wants election; then
lines() { grep -a -c -- "$1" "$LOG" 2>/dev/null; }
VR="$R/velvet"
if wants captain; then
	# the captain group ended by kicking her: she walks back in
	client velvet2 velvet
	VR="$R/velvet2"
	n=0
	while [ "$n" -lt 75 ] && [ "$(grep -a -c "accepted as did:plc:e2evelvet" "$LOG" 2>/dev/null)" -lt 2 ]; do
		sleep 1
		n=$((n + 1))
	done
	sleep 3
fi
directory
wait_standing 30 joanna 0 && wait_standing 30 velvet 0 || say FAIL "election: nobody is standing" "joanna=$(standing_of joanna) velvet=$(standing_of velvet)"
sleep 2
J=$(id_of joanna)
V=$(id_of velvet)

ic "$VR" nominate "$J" >/dev/null
if ! wait_for 8 "$LOG" "CAPTAIN nominate .* id=$J .*by=$V"; then
	if [ "${E2E_REQUIRE_CAPTAIN:-0}" = 1 ]; then
		say FAIL "a crew member's nomination opens a vote" "no 'CAPTAIN nominate' line: this pd holds no elections"
	else
		say skip "the election" "this pd holds no elections yet (c-net-captain's vote slice)"
	fi
else
	say ok "a crew member's nomination opens a vote"
	sleep 2
	[ "$(captain_of joanna)" = 0 ] && say ok "one yes of two seats nobody" || say FAIL "one yes of two seats nobody" "captain=$(captain_of joanna)"
	ic "$R/joanna" vote yes >/dev/null
	wait_for 8 "$LOG" "CAPTAIN elected .* id=$J .*account=did:plc:e2ejoanna yes=2 no=0 of=2" && say ok "a majority elects her, and the diary counts it" ||
		say FAIL "a majority elects her, and the diary counts it"
	wait_captain 5 joanna 1 && say ok "netdiag shows her in the chair" || say FAIL "netdiag shows her in the chair" "captain=$(captain_of joanna)"
	wait_for 10 "$R/host/status.json" "did:plc:e2ejoanna" && say ok "the sidecar's status names the elected captain" ||
		say FAIL "the sidecar's status names the elected captain" "$(tr -d '\n' <"$R/host/status.json" 2>/dev/null)"

	ic "$R/joanna" options enemyhealth 140 >/dev/null
	wait_for 8 "$LOG" "CAPTAIN options .* id=$J enemyhealth 140 was=128" && say ok "the elected captain sets an option" || say FAIL "the elected captain sets an option"
	ic "$VR" options enemyhealth 7 >/dev/null
	sleep 3
	if has "$LOG" "options: not yours to set" && [ "$(lines "CAPTAIN options .* id=$V ")" = 0 ]; then
		say ok "the crew reads options but does not set them"
	else
		say FAIL "the crew reads options but does not set them"
	fi
	ic "$R/joanna" roles b,c,c,a >/dev/null
	wait_for 8 "$LOG" "CAPTAIN roles .* id=$J b,c,c,a" && say ok "and holds the lobby verbs a standing captain does" || say FAIL "and holds the lobby verbs a standing captain does"

	# a standing captain walks in (the directory names velvet): the chair is displaced
	directory velvet
	wait_for 30 "$LOG" "CAPTAIN displaced .* id=$J .*by=standing" && say ok "a standing captain displaces the chair" || say FAIL "a standing captain displaces the chair"
	wait_captain 5 joanna 0 && wait_captain 5 velvet 2 && say ok "she is crew again, the standing captain holds the rights" ||
		say FAIL "she is crew again, the standing captain holds the rights" "joanna=$(captain_of joanna) velvet=$(captain_of velvet)"
	before=$(lines "CAPTAIN roles .* id=$J ")
	ic "$R/joanna" roles b,c,a,c >/dev/null
	sleep 3
	[ "$(lines "CAPTAIN roles .* id=$J ")" = "$before" ] && say ok "her roles line is the crew's again" || say FAIL "her roles line is the crew's again"
	ic "$R/joanna" nominate "$J" >/dev/null
	sleep 3
	has "$LOG" "nominate: a standing captain is aboard" && say ok "no vote while a standing captain is aboard" || say FAIL "no vote while a standing captain is aboard"
fi
fi
# ---- the ticket file: no --ticket, the ticket where the helper leaves it ----
# a join started from the server list has no command line. pd reads
# Net.TicketFile (ticket.json in the save dir) again each time a join starts.
if wants ticketfile; then
mkdir -p "$R/filed"
cp "$R/tickets/joanna.ticket" "$R/filed/ticket.json"
before=$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)
# counted, not looked for: the deny group leaves a "no ticket" of its own
denied=$(grep -a -c "denied: no ticket" "$LOG" 2>/dev/null)
run_pd filed --connect "127.0.0.1:$PORT"
n=0
while [ "$n" -lt 75 ] && [ "$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)" -le "${before:-0}" ] &&
	[ "$(grep -a -c "denied: no ticket" "$LOG" 2>/dev/null)" -le "${denied:-0}" ]; do
	sleep 1
	n=$((n + 1))
done
if [ "$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)" -gt "${before:-0}" ]; then
	say ok "a join with no --ticket carries the ticket from the save dir"
elif [ "${E2E_REQUIRE_BROWSE:-0}" = 1 ]; then
	say FAIL "a join with no --ticket carries the ticket from the save dir" "this pd read no ticket file"
else
	say skip "the ticket file" "this pd reads the ticket only from --ticket"
fi
fi

# ---- the pass: sign in once a month (sockcore::pass) -------------------------
# no ticket anywhere: each client has only a pass.json in its save dir, the
# pass and the device key the helper would have left. pd signs the server's
# challenge with the key; the sidecar checks the pass, the list, the proof.
if wants pass; then
# pass_join <name> <which pass file>: join, then wait for the server's word on it
pass_join() {
	mkdir -p "$R/$1"
	cp "$R/tickets/$2.pass.json" "$R/$1/pass.json" 2>/dev/null
	joins=$(grep -a -c "verify: holding client" "$LOG" 2>/dev/null)
	verdicts=$(grep -a -c "verify: join .* \(accepted\|denied\)" "$LOG" 2>/dev/null)
	run_pd "$1" --connect "127.0.0.1:$PORT"
	n=0
	while [ "$n" -lt 75 ] && [ "$(grep -a -c "verify: join .* \(accepted\|denied\)" "$LOG" 2>/dev/null)" -le "${verdicts:-0}" ]; do
		sleep 1
		n=$((n + 1))
	done
	# the server's line for this join: the last verdict it wrote
	verdict=$(grep -a "verify: join .* \(accepted\|denied\)" "$LOG" 2>/dev/null | tail -1)
}
if [ ! -e "$R/tickets/joanna.pass.json" ]; then
	say skip "the pass" "this e2e_tickets mints no pass files"
else
	pass_join passed joanna
	if printf '%s' "$verdict" | grep -q "accepted as did:plc:e2ejoanna" && has "$R/passed/pd.log" "signing in with the pass"; then
		say ok "a join with only a pass and its key is accepted as the DID"
		pass_join thief stolen
		printf '%s' "$verdict" | grep -q "denied: pass proof does not match" && say ok "a copy of the pass on a machine without the key is refused" ||
			say FAIL "a copy of the pass on a machine without the key is refused" "$verdict"
		pass_join gone revoked
		printf '%s' "$verdict" | grep -q "denied: this sign-in was revoked" && say ok "a pass whose key is on the revoked list is refused" ||
			say FAIL "a pass whose key is on the revoked list is refused" "$verdict"
		pass_join late expired
		printf '%s' "$verdict" | grep -q "denied: sign-in ran out" && say ok "a pass that ran out is refused" ||
			say FAIL "a pass that ran out is refused" "$verdict"
		has "$R/passed/pd.log" "$(sed -n 's/.*"key": *"\([0-9a-f]*\)".*/\1/p' "$R/passed/pass.json")" &&
			say FAIL "the device key stays out of the log" "it is in passed/pd.log" || say ok "the device key stays out of the log"
	elif [ "${E2E_REQUIRE_PASS:-0}" = 1 ]; then
		say FAIL "a join with only a pass and its key is accepted as the DID" "$verdict"
	else
		say skip "the pass" "this pd does not sign in with a pass"
	fi
fi
fi

# ---- signing in from inside the game (fojo-net net/netsignin.h) ---------------
# a player at the game's own menus, with no ticket and no pass: a Lua driver
# opens the Online menu, the browser, the row, and presses Connect. the row
# says it needs sign-in, so pd starts the helper it is told to (a stand-in:
# fake-helper.sh), shows the code, and when the pass lands joins by itself.
if wants signin; then
if [ ! -e "$R/tickets/joanna.pass.json" ]; then
	say skip "sign-in from the game" "this e2e_tickets mints no pass files"
else
	mkdir -p "$R/menus/scripts"
	printf '{"version":1,"servers":[{"name":"e2e team","host":"127.0.0.1","port":%s}]}\n' "$PORT" >"$R/menus/servers.json"
	printf '[Net]\nHelper=%s\n' "$here/fake-helper.sh" >"$R/menus/pd.ini"
	# frames, not seconds: the gaps are long enough for the row to be asked
	# and answered at any frame rate a test box manages
	cat >"$R/menus/scripts/init.lua" <<'LUA'
local A, f = 0x8000, 0
local press = { [320]=true, [900]=true, [1050]=true }
pd.on("tick", function()
  f = f + 1
  if f == 200 then pd.console("servers menu") end
  local b = 0
  for t in pairs(press) do if f >= t and f < t + 4 then b = A end end
  pd.pad(0, { x = 0, y = 0, rx = 0, ry = 0, buttons = b })
end)
LUA
	before=$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)
	FAKE_PASS="$R/tickets/joanna.pass.json" FAKE_WAIT=6 run_pd menus --lua-ai --boot-stage 38 --skip-intro
	ML="$R/menus/pd.log"
	if wait_for 150 "$ML" "sign-in: started fojo-helper"; then
		say ok "Connect on a row that needs sign-in starts the helper"
		wait_for 30 "$ML" "sign-in: enter KXRD-QMBC at https://auth.e2e.test/go" && say ok "the game shows the helper's code and address" ||
			say FAIL "the game shows the helper's code and address"
		wait_for 30 "$ML" "sign-in: signed in as joanna.fojo.lan" && say ok "the game sees the sign-in finish" ||
			say FAIL "the game sees the sign-in finish"
		n=0
		while [ "$n" -lt 60 ] && [ "$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)" -le "${before:-0}" ]; do
			sleep 1
			n=$((n + 1))
		done
		[ "$(grep -a -c "accepted as did:plc:e2ejoanna" "$LOG" 2>/dev/null)" -gt "${before:-0}" ] && has "$ML" "signing in with the pass" &&
			say ok "the join that was waiting goes ahead with the new pass" ||
			say FAIL "the join that was waiting goes ahead with the new pass" "$(grep -a "verify: join" "$LOG" | tail -1)"
	elif [ "${E2E_REQUIRE_SIGNIN:-0}" = 1 ]; then
		say FAIL "Connect on a row that needs sign-in starts the helper" "$(grep -a "sign-in\|servers:" "$ML" | tail -2)"
	else
		say skip "sign-in from the game" "this pd does not start a helper (or its menus did not get there)"
	fi
fi
fi

# ---- the server browser (board c-net-server-browser) ------------------------
# a second server (Combat Simulator, no --team), and a pd that joins nothing:
# its list file names both, a port nobody is on, and a row of another version.
# `servers` on that pd is what its browser would draw.
if wants browse; then
run_pd cs --dedicated --port $((PORT + 10)) --api-port $((PORT + 11))
mkdir -p "$R/look"
printf '{"version":1,"servers":[{"name":"e2e team","host":"127.0.0.1","port":%s},{"name":"e2e arena","host":"127.0.0.1","port":%s},{"name":"nobody home","host":"127.0.0.1","port":%s},{"name":"last year","host":"127.0.0.1","port":%s,"proto":1}]}\n' \
	"$PORT" "$((PORT + 10))" "$((PORT + 20))" "$((PORT + 21))" >"$R/look/servers.json"
run_pd look --api-port 0
n=0
while [ "$n" -lt 75 ] && ! { [ -e "$R/look/api.json" ] && [ -e "$R/cs/api.json" ]; }; do sleep 1; n=$((n + 1)); done
rows() { ic "$R/look" servers | sed 's/\\n/\n/g'; }
first=$(rows)
if ! printf '%s' "$first" | grep -q "listed ("; then
	if [ "${E2E_REQUIRE_BROWSE:-0}" = 1 ]; then
		say FAIL "the browser lists the file's rows" "$(printf '%s' "$first" | head -c 200)"
	else
		say skip "the server browser" "this pd has no \`servers\` verb yet (c-net-server-browser)"
	fi
else
	say ok "the browser lists the file's rows"
	# a dead row needs three unanswered queries, five seconds apart
	n=0
	out=$(rows)
	while [ "$n" -lt 40 ] && ! { printf '%s' "$out" | grep -q "nobody home .* not answering" && printf '%s' "$out" | grep -q "e2e arena .* up "; }; do
		sleep 2
		n=$((n + 2))
		out=$(rows)
	done
	row() { printf '%s\n' "$out" | grep -a -- "$1"; }
	row "e2e team" | grep -q "up [0-9]*ms, Team Missions, dataDyne Central - Defection, agent" && say ok "the team server says its mode, mission and difficulty" ||
		say FAIL "the team server says its mode, mission and difficulty" "$(row 'e2e team')"
	# how many seats there are is the build's (MAX_PLAYERS); two are taken and
	# the dedicated host's own seat is not one of them
	row "e2e team" | grep -q "seats 2/[3-6] (open: [a-z-]*" && say ok "two players seated, the server's own seat not counted" ||
		say FAIL "two players seated, the server's own seat not counted" "$(row 'e2e team')"
	row "e2e team" | grep -q "needs sign-in" && say ok "a verify-required server says it needs sign-in" || say FAIL "a verify-required server says it needs sign-in" "$(row 'e2e team')"
	row "e2e team" | grep -q "captain .* (standing)" && say ok "the row names the standing captain" || say FAIL "the row names the standing captain" "$(row 'e2e team')"
	row "e2e arena" | grep -q "Combat Simulator, .*players 0/" && say ok "the other server reads as Combat Simulator, empty" ||
		say FAIL "the other server reads as Combat Simulator, empty" "$(row 'e2e arena')"
	row "nobody home" | grep -q "not answering" && say ok "a port nobody is on reads as not answering" || say FAIL "a port nobody is on reads as not answering" "$(row 'nobody home')"
	row "last year" | grep -q "cannot join: runs version 1, this is" && say ok "a row of another version says why it cannot be joined" ||
		say FAIL "a row of another version says why it cannot be joined" "$(row 'last year')"
	has "$LOG" "query request from" && say ok "the team server was asked directly" || say FAIL "the team server was asked directly"
fi
fi
say skip "a captain's kick is refused mid-mission" "needs a played mission; covered without a ROM by fojo-net's captainrights_test"
say skip "the operator appoints, vetoes, signs and strikes" "the server's terminal only; covered without a ROM by fojo-net's captainrights_test"

[ "$fail" = 0 ] && echo "all ok" || echo "something FAILED"
exit "$fail"
