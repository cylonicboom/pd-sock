#!/usr/bin/env bash
# lan/realcert.sh — a real, publicly trusted certificate for the LAN stack.
#
# the stack's own CA (box-entry.sh, mkcert) is fine until something that is
# not yours to configure has to trust it: a phone scanning the sign-in code,
# a Steam Deck, a friend on the tailnet. this gets one wildcard certificate
# from Let's Encrypt for a domain you own, proving control through DNS, so
# the names never have to be reachable from the internet. they can point at
# a tailnet address (100.x) or a LAN one.
#
#   LAN_DOMAIN               the domain the stack lives under, e.g.
#                            lan.baeddel.institute. NOT fojo.lan: it has to
#                            be under a domain whose DNS you control.
#   LEGO_EMAIL               the address Let's Encrypt mails about expiry.
#   PORKBUN_API_KEY          from porkbun: Account -> API Access. the domain
#   PORKBUN_SECRET_API_KEY   also needs "API Access" switched on (its Details).
#   LEGO_STAGING=1           use Let's Encrypt's staging server: certificates
#                            nothing trusts, and no rate limit. for a dry run.
#   PODMAN                   default podman.
#
# once, by hand, at your DNS host: an A record  *.$LAN_DOMAIN -> the address
# of the box that runs the stack, as the other machines reach it (on a
# tailnet: `tailscale ip -4`).
#
#   LAN_DOMAIN=lan.example.org LEGO_EMAIL=you@example.org \
#   PORKBUN_API_KEY=pk1_... PORKBUN_SECRET_API_KEY=sk1_... lan/realcert.sh
#
# writes certs/lan.pem + certs/lan-key.pem, the names caddy already reads,
# so nothing else changes; the stack's own CA files are set aside in
# certs/own-ca/. run it again to renew (a certificate lasts 90 days; this
# renews when under 30 are left) and then `podman restart fojo-lan-front`.
#
# the keys are read from the environment and handed to one short-lived
# container. they are not written anywhere. lego's account key and the
# certificates live in certs/lego/ (gitignored with the rest of certs/); a
# dry run's in certs/lego-staging/, and it installs nothing.
#
# lego is pinned to v4: v5 (2026-05) changed the command line.
set -euo pipefail
cd "$(dirname "$0")"

PODMAN="${PODMAN:-podman}"
IMAGE="${LEGO_IMAGE:-docker.io/goacme/lego:v4.33.0}"
D="${LAN_DOMAIN:-}"
die() { echo "realcert: $*" >&2; exit 1; }

[ -n "$D" ] || die "set LAN_DOMAIN (a name under a domain you own)"
case "$D" in *.lan | *.local | *.test | *.invalid | localhost) die "$D is not a public name; nobody will sign for it" ;; esac
[ -n "${LEGO_EMAIL:-}" ] || die "set LEGO_EMAIL"
[ -n "${PORKBUN_API_KEY:-}" ] && [ -n "${PORKBUN_SECRET_API_KEY:-}" ] || die "set PORKBUN_API_KEY and PORKBUN_SECRET_API_KEY"

server=()
[ "${LEGO_STAGING:-0}" = 1 ] && server=(--server https://acme-staging-v02.api.letsencrypt.org/directory)

# a dry run keeps its own folder, so a staging certificate is never taken
# for a real one, here or by the renew below
store=certs/lego
[ "${LEGO_STAGING:-0}" = 1 ] && store=certs/lego-staging
mkdir -p "$store"
# lego finds the zone by asking for SOA records, and checks the challenge
# record the same way. the resolver a container gets from podman on a Mac
# answers those with nothing (it only does addresses), so lego is pointed at
# public ones. LEGO_RESOLVERS: a space-separated list of host:port.
resolvers=()
for r in ${LEGO_RESOLVERS:-1.1.1.1:53 8.8.8.8:53}; do resolvers+=(--dns.resolvers "$r"); done
# a first run issues; a later one renews what is there (lego's two verbs)
verb=(run)
[ -f "$store/certificates/_.$D.crt" ] && verb=(renew --days 30)

# /data, not /lego: in this image /lego is the program itself
"$PODMAN" run --rm \
	-e PORKBUN_API_KEY -e PORKBUN_SECRET_API_KEY \
	-v "$PWD/$store:/data" \
	"$IMAGE" --path /data --accept-tos --email "$LEGO_EMAIL" \
	${server[@]+"${server[@]}"} \
	"${resolvers[@]}" \
	--dns porkbun --domains "*.$D" --domains "$D" "${verb[@]}"

crt="$store/certificates/_.$D.crt"
key="$store/certificates/_.$D.key"
issuer="$store/certificates/_.$D.issuer.crt"
[ -s "$crt" ] && [ -s "$key" ] && [ -s "$issuer" ] || die "lego ran but left no certificate in $store/certificates"
if [ "${LEGO_STAGING:-0}" = 1 ]; then
	echo "realcert: the dry run worked: DNS, the keys and the challenge are all in order."
	echo "realcert: nothing was installed. run it again without LEGO_STAGING for the real certificate."
	exit 0
fi

# the stack's own CA and its certificate step aside, once, kept
if [ -f certs/lan.pem ] && [ ! -f certs/PUBLIC ]; then
	mkdir -p certs/own-ca
	for f in lan.pem lan-key.pem rootCA.pem rootCA-key.pem rootCA.srl; do
		[ -f "certs/$f" ] && mv "certs/$f" "certs/own-ca/$f"
	done
fi

cp "$key" certs/lan-key.pem.new && chmod 0644 certs/lan-key.pem.new && mv certs/lan-key.pem.new certs/lan-key.pem
# rootCA.pem is what auth, the sidecar and node are pointed at as "extra
# trust". with a public certificate they need none; the issuer's certificate
# goes there so the file exists and says something true.
# 0644: auth and the sidecar run as uid 1000; under rootless podman on linux
# a 0600 file of the operator's reads as root-only inside the container
cp "$issuer" certs/rootCA.pem.new && chmod 0644 certs/rootCA.pem.new && mv certs/rootCA.pem.new certs/rootCA.pem
printf '%s\n' "$D" >certs/PUBLIC
cp "$crt" certs/lan.pem.new && chmod 0644 certs/lan.pem.new && mv certs/lan.pem.new certs/lan.pem # last: caddy starts on this file

echo "realcert: certs/lan.pem is for *.$D, $D"
if command -v openssl >/dev/null; then
	echo "realcert: $(openssl x509 -in certs/lan.pem -noout -enddate 2>/dev/null | sed 's/notAfter=/good until /')"
fi
echo "realcert: bring the stack up with LAN_DOMAIN=$D, or restart the front: $PODMAN restart fojo-lan-front"
