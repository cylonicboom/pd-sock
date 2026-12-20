#!/bin/sh
# lan/check.sh — is the box from compose.yaml up and answering?
#
#   cd lan && ./check.sh
#
# needs nothing but curl and podman: no /etc/hosts line (curl is told where
# the names live), no trusted CA (certs/rootCA.pem is passed explicitly).
# checks the box from the player's side of the published :443, then from a
# second container on the fojo-lan network, where the names have to resolve
# by themselves. one line per check; exits 1 if any failed. waits up to
# LAN_WAIT seconds (300) for a box that is still booting.
#
#   PODMAN=docker ./check.sh        # the same checks under docker
#   LAN_HTTPS_PORT=8443 ./check.sh  # a box brought up on another port
set -u
cd "$(dirname "$0")"
D="${LAN_DOMAIN:-fojo.lan}"
PORT="${LAN_HTTPS_PORT:-443}"
PODMAN="${PODMAN:-podman}"
CA=certs/rootCA.pem
# the suffix every url carries when the box is not on 443 (compose.yaml)
S=; [ "$PORT" = 443 ] || S=":$PORT"
fail=0

say() { # say <ok|FAIL> <what> [detail]
	[ "$1" = ok ] || fail=1
	printf '%-5s %s%s\n' "$1" "$2" "${3:+  ($3)}"
}
# where the box's port is published: BIND_ADDR when compose.yaml was given
# one (a tailscale ip, say), else this machine
AT="${BIND_ADDR:-127.0.0.1}"; [ "$AT" = 0.0.0.0 ] && AT=127.0.0.1
get() { # get <host> <path> [curl args...]: body on stdout
	h="$1"; p="$2"; shift 2
	curl -sS -m 15 --noproxy '*' --cacert "$CA" --resolve "$h.$D:$PORT:$AT" "$@" "https://$h.$D:$PORT$p" 2>&1
}
has() { # has <what> <needle> <haystack>
	case "$3" in *"$2"*) say ok "$1" ;; *) say FAIL "$1" "$(printf %s "$3" | head -c 120)" ;; esac
}

[ -f "$CA" ] || { say FAIL "certs/rootCA.pem exists" "has the stack container booted? $PODMAN logs fojo-lan-stack"; exit 1; }
for c in fojo-lan-front fojo-lan-stack fojo-lan-auth fojo-lan-discovery; do
	st="$($PODMAN inspect -f '{{.State.Status}}' "$c" 2>&1)"
	[ "$st" = running ] && say ok "$c is running" || say FAIL "$c is running" "$st"
done

# a first boot mints certs, then runs npm ci (a couple of minutes) before
# the pds listens; an `up` followed straight by this script lands in that
# gap. wait for the pds to answer through the front before judging anything.
WAIT="${LAN_WAIT:-300}"
t=0
until get pds /xrpc/_health 2>/dev/null | grep -q '"version"'; do
	[ "$t" -ge "$WAIT" ] && { say FAIL "the box came up within ${WAIT}s" "$PODMAN logs fojo-lan-stack; $PODMAN logs fojo-lan-front"; break; }
	[ "$t" = 0 ] && echo "waiting for the box (a first boot takes a couple of minutes; LAN_WAIT=$WAIT)"
	sleep 5; t=$((t + 5))
done
[ "$t" -gt 0 ] && [ "$t" -lt "$WAIT" ] && echo "up after ${t}s"

echo "-- from this machine, through :$PORT"
has "pds answers"                 '"version"'                    "$(get pds /xrpc/_health)"
has "pds calls itself https://pds.$D$S" "\"issuer\":\"https://pds.$D$S\"" "$(get pds /.well-known/oauth-authorization-server)"
did="$(get joanna /.well-known/atproto-did)"
has "joanna.$D resolves to a did"  'did:plc:'                     "$did"
has "the plc knows that did"      "https://pds.$D$S"               "$(get plc "/$did")"
# the body is built outside the $( ): macOS's /bin/sh is bash 3.2, which
# loses the quoting of escaped quotes in there and brace-expands the json.
login='{"identifier":"joanna.'"$D"'","password":"joanna-pass"}'
has "joanna can log in"            '"accessJwt"'                  "$(get pds /xrpc/com.atproto.server.createSession -X POST -H 'content-type: application/json' -d "$login")"
has "auth publishes its client"   "https://auth.$D$S/callback"     "$(get auth /oauth-client-metadata.json)"
has "auth publishes its key"      'BEGIN PUBLIC KEY'             "$(get auth /pubkey)"
# the directory names joanna as a standing captain by her did, not her handle
has "the directory lists lan-team"  "account:$did"               "$(get auth /fojo/servers.json)"
# the one that crosses everything: auth resolves the handle, asks the plc,
# reads the pds's metadata and pushes the request, all inside the box.
has "sign-in reaches the consent page" "https://pds.$D$S/oauth/authorize" "$(get auth "/login?handle=joanna.$D&port=4444&state=check" -o /dev/null -w '%{redirect_url}')"

echo "-- discovery"
# the bot (discovery.mjs) has to see a lobby list itself, join the stack's
# captains record onto it, then see a stranger's record on the firehose,
# list its owner, and let both go when it is deleted. ops plays lan-team's
# sidecar; velvet plays a community operator. waits up to 30s per step.
N="${FOJO_NSID:-institute.baeddel.net}.server"
C="${FOJO_NSID:-institute.baeddel.net}.captains"
tokof() { sed -n 's/.*"accessJwt":"\([^"]*\)".*/\1/p'; }
disc() { get auth /fojo/discovered.json; }
items() { get pds "/xrpc/com.atproto.repo.listRecords?repo=ops.$D&collection=app.bsky.graph.listitem"; }
waitfor() { # waitfor <what> <yes|no> <needle> <getter>
	what="$1"; want="$2"; needle="$3"; getter="$4"; t=0
	while :; do
		body="$($getter)"
		# only a json answer counts: a failed fetch lacks the needle too,
		# and must not pass a "goes away" check
		case "$body" in "{"*) answered=1 ;; *) answered=0 ;; esac
		case "$body" in *"$needle"*) got=yes ;; *) got=no ;; esac
		[ "$answered" = 1 ] && [ "$got" = "$want" ] && { say ok "$what"; return; }
		[ "$t" -ge 30 ] && { say FAIL "$what" "$(printf %s "$body" | head -c 120)"; return; }
		sleep 2; t=$((t + 2))
	done
}
# the stack writes lan-team's standing and nothing else: what lists it is
# the server record its own sidecar puts (fojo-seam, record.rs). the same
# record, from here, so this check needs no lobby running. it is left
# there, as a lobby would leave it
ologin='{"identifier":"ops.'"$D"'","password":"ops-pass"}'
otok="$(get pds /xrpc/com.atproto.server.createSession -X POST -H 'content-type: application/json' -d "$ologin" | tokof)"
odid="$(get ops /.well-known/atproto-did)"
lobby='{"repo":"'"$odid"'","collection":"'"$N"'","rkey":"lan-team","record":{"$type":"'"$N"'","name":"lan-team","host":"lobby.'"$D"'","port":27100,"game":"pd","client":"fojo","proto":96}}'
get pds /xrpc/com.atproto.repo.putRecord -X POST -H "authorization: Bearer $otok" -H 'content-type: application/json' -d "$lobby" >/dev/null
waitfor "lan-team is found once it lists itself" yes '"name": "lan-team"' disc
# lan-team's standing list comes from its .captains record, joined on the key
waitfor "its captains record is joined on"   yes '"account:did:' disc
vlogin='{"identifier":"velvet.'"$D"'","password":"velvet-pass"}'
vtok="$(get pds /xrpc/com.atproto.server.createSession -X POST -H 'content-type: application/json' -d "$vlogin" | tokof)"
vdid="$(get velvet /.well-known/atproto-did)"
gone='{"repo":"'"$vdid"'","collection":"'"$N"'","rkey":"check"}'
rec='{"repo":"'"$vdid"'","collection":"'"$N"'","rkey":"check","record":{"$type":"'"$N"'","name":"check","host":"velvet.'"$D"'","port":27100,"game":"pd","client":"pd-port","proto":96}}'
# a base record that does not say its game and client is not listed
bare='{"repo":"'"$vdid"'","collection":"'"$N"'","rkey":"bare","record":{"$type":"'"$N"'","name":"bare","host":"velvet.'"$D"'","port":27100}}'
# velvet starts with no servers at all: a run that died halfway, or anything
# else that left one in her repo, would keep her on the list
for rk in $(get pds "/xrpc/com.atproto.repo.listRecords?repo=$vdid&collection=$N" | tr ',' '\n' | sed -n 's|.*"uri":"at://[^"]*/\([^/"]*\)"|\1|p'); do
	old='{"repo":"'"$vdid"'","collection":"'"$N"'","rkey":"'"$rk"'"}'
	get pds /xrpc/com.atproto.repo.deleteRecord -X POST -H "authorization: Bearer $vtok" -H 'content-type: application/json' -d "$old" >/dev/null
done
waitfor "velvet starts with no server"      no  "$vdid" items
get pds /xrpc/com.atproto.repo.putRecord -X POST -H "authorization: Bearer $vtok" -H 'content-type: application/json' -d "$rec" >/dev/null
waitfor "her new record shows up live"      yes '"name": "check"' disc
waitfor "it says its client"                 yes '"client": "pd-port"' disc
get pds /xrpc/com.atproto.repo.putRecord -X POST -H "authorization: Bearer $vtok" -H 'content-type: application/json' -d "$bare" >/dev/null
sleep 3
waitfor "one with no game or client is not"  no  '"name": "bare"' disc
waitfor "she joins ops' list"               yes "$vdid" items
get pds /xrpc/com.atproto.repo.deleteRecord -X POST -H "authorization: Bearer $vtok" -H 'content-type: application/json' -d "$gone" >/dev/null
waitfor "the deleted record goes away"      no  '"name": "check"' disc
waitfor "and she leaves the list"           no  "$vdid" items

echo "-- from a second box on the fojo-lan network"
# podman seeds a container's /etc/hosts from the host's. on a linux host
# that carries the "127.0.0.1 pds.$D ..." line, that would point this box
# at itself; --no-hosts leaves the names to the network's own dns.
case "$PODMAN" in *podman*) nohosts=--no-hosts ;; *) nohosts= ;; esac
out="$($PODMAN run --rm $nohosts --network fojo-lan -v "$PWD/$CA:/ca.pem:ro" docker.io/library/node:22-bookworm sh -c "
	getent hosts pds.$D joanna.$D auth.$D | wc -l
	curl -sS -m 15 --noproxy '*' --cacert /ca.pem https://pds.$D$S/xrpc/_health
	echo
	curl -sS -m 15 --noproxy '*' --cacert /ca.pem https://joanna.$D/.well-known/atproto-did
	echo
	curl -sS -m 15 --noproxy '*' --cacert /ca.pem https://auth.$D$S/pubkey" 2>&1)"
n="$(printf '%s\n' "$out" | head -1)"
case "$n" in ''|*[!0-9]*) n=0 ;; esac
[ "$n" -ge 3 ] && say ok "the names resolve there" || say FAIL "the names resolve there" "$(printf %s "$out" | head -c 120)"
has "pds answers there"           '"version"'                    "$out"
# no port on this one, on purpose: handle resolution cannot name a port,
# so :443 has to keep answering inside the network whatever the box is on.
has "handles resolve there on :443" "$did"                         "$out"
has "auth answers there"          'BEGIN PUBLIC KEY'             "$out"

[ "$fail" = 0 ] && echo "all ok" || echo "something FAILED"
exit "$fail"
