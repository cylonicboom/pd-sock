#!/bin/sh
# lan/ci.sh - the LAN stack on its own, with nobody at the keyboard: the box
# from compose.yaml comes up, check.sh passes, the box goes down. one line
# per step; exits 1 if any failed.
#
#   cd lan && ./ci.sh
#   PODMAN=docker ./ci.sh           # github runners have docker compose
#
# check.sh takes sign-in as far as the consent page. a whole sign-in needs a
# client, and the one there is is fojo-helper: fojo-seam's deploy/ci.sh
# brings this same box up and signs joanna in for real.
#
# needs: curl and $PODMAN with compose. no /etc/hosts line and no trusted
# CA, as with check.sh.
#
# a box that is already up is used as it is and left up (and not rebuilt:
# compose.yaml's box goes down and up as a whole). a box this script
# started goes down at the end, volumes kept; CI_KEEP=1 leaves it up.
#
#   LAN_HTTPS_PORT=8443 ./ci.sh     # as in check.sh; not run that way yet
set -u
cd "$(dirname "$0")" || exit 1
PODMAN="${PODMAN:-podman}"
fail=0
started=0
tmp=$(mktemp -d)

say() { # say <ok|FAIL> <what> [detail]
	[ "$1" = ok ] || fail=1
	printf '%-5s %s%s\n' "$1" "$2" "${3:+  ($3)}"
}
last() { tail -n 3 "$1" 2>/dev/null | tr '\n' ' ' | cut -c 1-200; }
finish() {
	if [ "$started" = 1 ] && [ "${CI_KEEP:-}" != 1 ]; then
		echo "-- down"
		if "$PODMAN" compose down >"$tmp/down.log" 2>&1; then say ok "the box went down"
		else say FAIL "the box went down" "$(last "$tmp/down.log")"; fi
	fi
	rm -rf "$tmp"
	[ "$fail" = 0 ] && echo "all ok" || echo "something FAILED"
	exit "$fail"
}
trap 'fail=1; finish' INT TERM

echo "-- before anything is started"
for t in curl "$PODMAN"; do
	command -v "$t" >/dev/null 2>&1 && say ok "$t is here" || say FAIL "$t is here"
done
[ "$fail" = 0 ] || finish

echo "-- the box"
if [ "$("$PODMAN" inspect -f '{{.State.Status}}' fojo-lan-front 2>/dev/null)" = running ]; then
	say ok "the box was already up" "using it as it is, leaving it up"
else
	mkdir -p certs
	started=1
	if "$PODMAN" compose up -d --build >"$tmp/up.log" 2>&1; then say ok "the box came up from compose.yaml"
	else say FAIL "the box came up from compose.yaml" "$(last "$tmp/up.log")"; finish; fi
fi
if PODMAN="$PODMAN" ./check.sh; then say ok "check.sh"
else
	say FAIL "check.sh"
	"$PODMAN" logs --tail 20 fojo-lan-stack 2>&1 | sed 's/^/      stack: /'
	"$PODMAN" logs --tail 20 fojo-lan-auth 2>&1 | sed 's/^/      auth: /'
	finish
fi

finish
