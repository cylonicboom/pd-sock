#!/bin/sh
# lan/boot.sh - the stack and both lobbies, unattended: what fojo.service runs
# when the box comes up. the same three steps as by hand (compose up, wait for
# the pds, lobby.sh up cs), plus a wait for the address everything binds to.
#
#   sh lan/boot.sh          # by hand; says what it is waiting for
#
# LAN_DOMAIN, BIND_ADDR, FOJO_NET and DISCOVERY_INPUT come from the
# environment (/etc/environment on the box; the unit reads that file).
set -u
cd "$(dirname "$0")" || exit 1
say() { echo "boot: $*"; }
D="${LAN_DOMAIN:-$(cat certs/PUBLIC 2>/dev/null)}"
[ -n "$D" ] || { say "no LAN_DOMAIN and no certs/PUBLIC"; exit 1; }

# a tailnet address is not there until tailscale is: nothing can bind to it
# before that, and a unit of ours cannot be ordered after a system one
if [ -n "${BIND_ADDR:-}" ] && [ "$BIND_ADDR" != 0.0.0.0 ]; then
	t=0
	until ip -4 -o addr show 2>/dev/null | grep -q " $BIND_ADDR/"; do
		[ "$t" -ge 300 ] && { say "$BIND_ADDR never appeared (is tailscale up?)"; exit 1; }
		sleep 5; t=$((t + 5))
	done
	say "$BIND_ADDR is here after ${t}s"
fi

# podman-compose 1.0.6 says "name already in use" for containers that exist
# and then starts them; that exit code is not a failure
podman compose -p fojo-real up -d || say "compose exited $? (a name already in use is noise)"

t=0
until curl -fsS --max-time 5 "https://pds.$D/xrpc/_health" >/dev/null 2>&1; do
	[ "$t" -ge 600 ] && { say "the pds did not answer within 600s: podman logs fojo-lan-stack"; exit 1; }
	sleep 5; t=$((t + 5))
done
say "the pds answers after ${t}s"

./lobby.sh up cs
say "done"
