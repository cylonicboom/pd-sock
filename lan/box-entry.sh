#!/bin/sh
# lan/box-entry.sh — what the stack container in compose.yaml runs.
#
# the container version of up.sh's first half: make sure there is a CA and
# a cert for $LAN_DOMAIN in $LAN_CERTS, install the node deps, start
# stack.mjs. caddy and auth wait on the files this writes.
#
# the CA is openssl's, not mkcert's, so the Mac needs nothing but podman.
# the files keep mkcert's names (rootCA.pem, lan.pem, lan-key.pem), so
# everything README.md says about FOJO_CA_BUNDLE holds unchanged. if
# certs/ already holds a mkcert pair, it is used as is: copy
# "$(mkcert -CAROOT)/rootCA.pem" in beside it.
set -eu

LAN_DOMAIN="${LAN_DOMAIN:-fojo.lan}"
CERTS="${LAN_CERTS:-/certs}"
mkdir -p "$CERTS"

if [ ! -f "$CERTS/lan.pem" ]; then
	if [ ! -f "$CERTS/rootCA.pem" ]; then
		echo "certs: minting a CA in $CERTS"
		openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
			-keyout "$CERTS/rootCA-key.pem" -out "$CERTS/rootCA.pem.tmp" -days 3650 \
			-subj "/O=fojo lan dev CA/CN=fojo lan dev CA" \
			-addext "basicConstraints=critical,CA:TRUE" \
			-addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
		mv "$CERTS/rootCA.pem.tmp" "$CERTS/rootCA.pem"
	fi
	[ -f "$CERTS/rootCA-key.pem" ] || {
		echo "certs: $CERTS/rootCA.pem has no key beside it and there is no lan.pem to use" >&2
		exit 1
	}
	echo "certs: minting $LAN_DOMAIN, *.$LAN_DOMAIN"
	ext="$(mktemp)"
	cat >"$ext" <<X
subjectAltName=DNS:$LAN_DOMAIN,DNS:*.$LAN_DOMAIN,DNS:localhost,IP:127.0.0.1,IP:::1
extendedKeyUsage=serverAuth
basicConstraints=CA:FALSE
keyUsage=critical,digitalSignature
X
	openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
		-keyout "$CERTS/lan-key.pem" -out "$ext.csr" -subj "/CN=$LAN_DOMAIN" 2>/dev/null
	# 800 days: macOS refuses a leaf valid for more than 825.
	openssl x509 -req -in "$ext.csr" -CA "$CERTS/rootCA.pem" -CAkey "$CERTS/rootCA-key.pem" \
		-CAcreateserial -days 800 -extfile "$ext" -out "$CERTS/lan.pem.tmp" 2>/dev/null
	chmod 0644 "$CERTS/lan-key.pem"   # caddy reads it from the same bind mount
	mv "$CERTS/lan.pem.tmp" "$CERTS/lan.pem"   # last: caddy starts on this file
fi
[ -f "$CERTS/rootCA.pem" ] || {
	echo "certs: $CERTS/lan.pem is there but rootCA.pem is not; copy the CA that signed it in" >&2
	exit 1
}

# auth and the sidecars run as uid 1000. under rootless podman on linux a
# 0600 file of the operator's reads as root-only to them, and an rsync from
# a machine where these are 0600 (a Mac ignores it) puts that back. both are
# public certificates; the keys beside them are left alone. (auth restarts
# until it can read the CA, so the first boot after an rsync recovers here.)
chmod 0644 "$CERTS/rootCA.pem" "$CERTS/lan.pem" 2>/dev/null || true

# node (the PDS fetching auth's client metadata) must trust the CA as well.
export NODE_EXTRA_CA_CERTS="$CERTS/rootCA.pem"

# lan/ is mounted read-only at /src; /lan is a volume. the sources are
# copied in on every boot and node_modules lives beside them as a plain
# directory, so `npm ci` can do what it does (it removes node_modules, which
# it cannot do to a mount point, and plain `npm install` wants to write the
# lock file). a copy of the lock is the stamp: a new lock, or an install
# that was killed halfway, installs again.
cd /lan
cp /src/stack.mjs /src/plcface.mjs /src/package.json /src/package-lock.json /src/seed.json /src/servers.seed.json .
if [ -f /src/servers.seed.local.json ]; then cp /src/servers.seed.local.json .; else rm -f servers.seed.local.json; fi
if ! cmp -s package-lock.json node_modules/.box-lock 2>/dev/null; then
	npm ci --no-audit --no-fund
	cp package-lock.json node_modules/.box-lock
fi
exec node stack.mjs
