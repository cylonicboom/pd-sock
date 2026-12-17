#!/usr/bin/env bash
# lan/up.sh — bring the LAN atproto stack up on this box.
#
#   LAN_DOMAIN   the domain the three services and all handles live under.
#                default fojo.lan. the PDS is pds.$LAN_DOMAIN, the PLC
#                plc.$LAN_DOMAIN, auth auth.$LAN_DOMAIN, handles *.$LAN_DOMAIN.
#   LAN_DATA     where the sqlite, blobs, plc.json and accounts.json go.
#                default ./data.
#
# needs: node >= 22, mkcert, caddy, and the right to bind :443 (root, or
# `setcap cap_net_bind_service=+ep $(command -v caddy)` once).
#
# runs caddy and the stack in the foreground of this shell, logs to
# $LAN_DATA/*.log, and stops both on ctrl-c.
set -euo pipefail
cd "$(dirname "$0")"

export LAN_DOMAIN="${LAN_DOMAIN:-fojo.lan}"
export LAN_HOST="pds.$LAN_DOMAIN"
export LAN_HANDLES=".$LAN_DOMAIN"
export LAN_DATA="${LAN_DATA:-./data}"
export PLC_PORT="${PLC_PORT:-2582}"
export PDS_PORT="${PDS_PORT:-2583}"
export AUTH_PORT="${AUTH_PORT:-8787}"
# the port caddy answers on besides :443, and the one the PDS writes into
# its urls; see Caddyfile. only worth changing where :443 cannot be had.
export LAN_HTTPS_PORT="${LAN_HTTPS_PORT:-443}"
# where caddy finds what auth.$LAN_DOMAIN/fojo/ serves (servers.json)
export LAN_PUBLIC="$LAN_DATA/public"
mkdir -p "$LAN_DATA" certs

for t in node mkcert caddy; do
	command -v "$t" >/dev/null || { echo "need $t" >&2; exit 1; }
done
[ -d node_modules ] || npm install --no-audit --no-fund

# the CA, once per box; every other box on the LAN that talks to the
# stack has to trust $(mkcert -CAROOT)/rootCA.pem too.
mkcert -install >/dev/null 2>&1 || true
CAROOT="$(mkcert -CAROOT)"
if [ ! -f certs/lan.pem ]; then
	mkcert -cert-file certs/lan.pem -key-file certs/lan-key.pem \
		"$LAN_DOMAIN" "*.$LAN_DOMAIN" localhost 127.0.0.1 ::1
fi

# node (the PDS fetching auth's client metadata) must trust the CA as well.
export NODE_EXTRA_CA_CERTS="$CAROOT/rootCA.pem"

caddy run --config Caddyfile --adapter caddyfile >"$LAN_DATA/caddy.log" 2>&1 &
CADDY=$!
node stack.mjs >"$LAN_DATA/stack.log" 2>&1 &
STACK=$!
trap 'kill $STACK $CADDY 2>/dev/null; wait' INT TERM EXIT

echo "ca:     $CAROOT/rootCA.pem"
echo "pds:    https://pds.$LAN_DOMAIN   (plc.$LAN_DOMAIN, auth.$LAN_DOMAIN)"
echo "logs:   $LAN_DATA/stack.log  $LAN_DATA/caddy.log"
echo "hosts:  <this box's LAN ip>  pds.$LAN_DOMAIN plc.$LAN_DOMAIN auth.$LAN_DOMAIN"
tail -f "$LAN_DATA/stack.log"
