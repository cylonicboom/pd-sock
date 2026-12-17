#!/bin/sh
# lan/ci.sh - the whole LAN stack, end to end, with no ROM and nobody at
# the keyboard. what a github runner can prove: everything except pd.
#
#   cd lan && ./ci.sh
#   PODMAN=docker ./ci.sh           # github runners have docker compose
#
# in order: the box from compose.yaml comes up, check.sh passes, joanna
# signs in for real (fojo-helper outside the box, the consent page driven
# by tools/oauth-drive.cjs), the saved ticket verifies against the key auth
# publishes, and the sidecar image's `check` reads the published directory
# from a second box on fojo-lan. then the box goes down. one line per
# step; exits 1 if any failed.
#
# needs: curl, cargo, $PODMAN with compose, node with playwright in reach
# (NODE_PATH) and a browser for it (`npx playwright install chromium`, or
# CHROME=/path/to/chrome: tools/oauth-drive.cjs), and the /etc/hosts line. the browser is a real one
# and resolves names like one, so unlike check.sh this cannot do without
# the line. this script never writes /etc/hosts; it prints the line and
# stops.
#
# a box that is already up is used as it is and left up (and not rebuilt:
# compose.yaml's box goes down and up as a whole). a box this script
# started goes down at the end, volumes kept; CI_KEEP=1 leaves it up.
#
#   LAN_HTTPS_PORT=8443 ./ci.sh     # as in check.sh; not run that way yet
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
cd "$here"
D="${LAN_DOMAIN:-fojo.lan}"
PORT="${LAN_HTTPS_PORT:-443}"
PODMAN="${PODMAN:-podman}"
SIDECAR_IMAGE="${SIDECAR_IMAGE:-fojo/sidecar:dev}"
CA=certs/rootCA.pem
S=; [ "$PORT" = 443 ] || S=":$PORT"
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
for t in curl cargo node "$PODMAN"; do
	command -v "$t" >/dev/null 2>&1 && say ok "$t is here" || say FAIL "$t is here"
done
# curl exits 6 when a name does not resolve; anything else (refused,
# because the box is not up yet) means the name is known.
unresolved=
for h in auth pds; do
	curl -s -o /dev/null -m 5 --noproxy '*' "https://$h.$D$S/" 2>/dev/null
	[ $? = 6 ] && unresolved="$unresolved $h.$D"
done
if [ -z "$unresolved" ]; then say ok "auth.$D and pds.$D resolve on this machine"
else
	say FAIL "auth.$D and pds.$D resolve on this machine" "not:$unresolved"
	echo "      add this line to /etc/hosts:"
	echo "127.0.0.1  pds.$D plc.$D auth.$D ops.$D joanna.$D velvet.$D mikado.$D poplin.$D calico.$D willow.$D"
fi
if node -e 'require("playwright")' 2>/dev/null; then say ok "node finds playwright"
else say FAIL "node finds playwright" "npm install playwright somewhere and point NODE_PATH at its node_modules"; fi
[ "$fail" = 0 ] || finish

echo "-- build"
bin="${CARGO_TARGET_DIR:-$repo/target}/debug"
if (cd "$repo" && cargo build -q -p helper && cargo build -q -p sockcore --example ticket-verify) >"$tmp/cargo.log" 2>&1
then say ok "fojo-helper and ticket-verify build"
else say FAIL "fojo-helper and ticket-verify build" "$(last "$tmp/cargo.log")"; finish; fi
helper="$bin/fojo-helper"
verify="$bin/examples/ticket-verify"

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
get() { # get <host> <path>: body on stdout, the way check.sh asks
	curl -sS -m 15 --noproxy '*' --cacert "$CA" --resolve "$1.$D:$PORT:127.0.0.1" "https://$1.$D:$PORT$2"
}
did=$(get joanna /.well-known/atproto-did 2>/dev/null)

echo "-- a sign-in, helper outside the box"
"$helper" --data-dir "$tmp/helper" login --no-browser \
	--auth "https://auth.$D$S" --handle "joanna.$D" >"$tmp/login.out" 2>"$tmp/login.err" &
hp=$!
url=; n=0
while [ "$n" -lt 30 ]; do
	url=$(sed -n 's/^ *\(https:\/\/.*\)$/\1/p' "$tmp/login.out" | head -n 1)
	[ -n "$url" ] && break
	kill -0 "$hp" 2>/dev/null || break
	sleep 1; n=$((n + 1))
done
if [ -n "$url" ]; then say ok "fojo-helper login prints a url and waits"
else say FAIL "fojo-helper login prints a url and waits" "$(last "$tmp/login.err")"; fi
if [ -n "$url" ] && URL="$url" PASS=joanna-pass node tools/oauth-drive.cjs >"$tmp/drive.log" 2>&1; then
	say ok "the consent page takes joanna's password and hands back a ticket"
	wait "$hp" && say ok "fojo-helper saved the ticket" || say FAIL "fojo-helper saved the ticket" "$(last "$tmp/login.err")"
else
	say FAIL "the consent page takes joanna's password and hands back a ticket" "$(last "$tmp/drive.log")"
	kill "$hp" 2>/dev/null
	"$PODMAN" logs --tail 20 fojo-lan-auth 2>&1 | sed 's/^/      auth: /'
fi
ticket=$("$helper" --data-dir "$tmp/helper" ticket 2>/dev/null)

echo "-- the ticket"
# the key comes off the wire, the way lobby.sh pins it for the sidecar
get auth /pubkey >"$tmp/auth.pub" 2>/dev/null
out=$("$verify" "$tmp/auth.pub" "$ticket" 2>&1)
case "$out" in
verified:*) say ok "the ticket verifies against https://auth.$D$S/pubkey" ;;
*) say FAIL "the ticket verifies against https://auth.$D$S/pubkey" "$out" ;;
esac
case "$did:$out" in
did:plc:*"did=$did "*) say ok "it names joanna's did" ;;
*) say FAIL "it names joanna's did" "want $did, got: $out" ;;
esac

echo "-- the sidecar image, from a second box on the fojo-lan network"
# compose.lan.yaml's environment for the lobby's sidecar, minus pd: no
# api.json, and the files it would write go nowhere that matters.
has() { # has <what> <needle>: in $out
	case "$out" in *"$2"*) say ok "$1" ;; *) say FAIL "$1" "$(printf %s "$out" | tail -n 4 | tr '\n' ' ' | cut -c 1-200)" ;; esac
}
if "$PODMAN" build -q -f "$repo/deploy/Dockerfile.sidecar" -t "$SIDECAR_IMAGE" "$repo" >"$tmp/image.log" 2>&1; then
	say ok "deploy/Dockerfile.sidecar builds"
	case "$PODMAN" in *podman*) nohosts=--no-hosts ;; *) nohosts= ;; esac
	out=$("$PODMAN" run --rm $nohosts --network fojo-lan -v "$here/certs:/ca:ro" \
		-e "SIDECAR_SERVERS_URL=https://auth.$D$S/fojo/servers.json" \
		-e SIDECAR_INSTANCE=lan-team -e FOJO_CA_BUNDLE=/ca/rootCA.pem \
		-e SIDECAR_STANDING_FILE=/tmp/standing.list -e SIDECAR_LOG_DIR=/tmp \
		-e SIDECAR_STATUS_FILE=/tmp/status.json \
		"$SIDECAR_IMAGE" check 2>&1)
	has "sidecar check fetches the directory over the LAN CA" "fetch:         ok"
	has "it finds lan-team"                                  "standing:      1 entries"
	has "the standing file would name joanna by her did"     "account:$did"
else
	say FAIL "deploy/Dockerfile.sidecar builds" "$(last "$tmp/image.log")"
	say FAIL "sidecar check reads the directory" "not run: no image"
fi

finish
