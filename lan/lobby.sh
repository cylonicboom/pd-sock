#!/bin/sh
# lan/lobby.sh - a Team Missions lobby (pd + its sidecar) on the LAN stack.
#
#   lan/lobby.sh up      # the LAN box must be up first (podman compose up -d here)
#   lan/lobby.sh up cs   # the same, and a Combat Simulator lobby beside it (udp 27110)
#   lan/lobby.sh up progress      # ...and the campaign progression lobby (udp 27120, no unlocks)
#   lan/lobby.sh up cs progress   # all three
#   lan/lobby.sh rebuild # rebuild the pd and sidecar images (after pulling fojo-net)
#   lan/lobby.sh down    # whichever are up; "no such container" for the other is noise
#   lan/lobby.sh logs    # the sidecar: verdicts land here
#
#   FOJO_NET   the fojo-net checkout: source for the pd image, and its
#              basedir/data (the ROM, the mods) mounted read-only into pd.
#              default: ../fojo-net beside this repo.
#   PODMAN     default podman.
#
# the ROM never enters an image: pd reads it from $FOJO_NET/basedir/data.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
PODMAN="${PODMAN:-podman}"
# the domain: LAN_DOMAIN, else the one realcert.sh wrote into certs/PUBLIC,
# else fojo.lan. exported, so compose.lan.yaml's names follow it too.
[ -n "${LAN_DOMAIN:-}" ] || [ ! -f "$here/certs/PUBLIC" ] || LAN_DOMAIN=$(head -n 1 "$here/certs/PUBLIC")
export LAN_DOMAIN="${LAN_DOMAIN:-fojo.lan}"
D="$LAN_DOMAIN"
FOJO_NET="${FOJO_NET:-$(dirname "$repo")/fojo-net}"
cd "$repo/deploy"
compose() { PD_BASEDIR="$FOJO_NET/basedir/data" "$PODMAN" compose -f compose.yaml -f compose.lan.yaml "$@"; }

case "${1:-}" in
up)
	[ -f "$here/certs/rootCA.pem" ] || { echo "no lan/certs/rootCA.pem: bring the LAN box up first" >&2; exit 1; }
	[ -d "$FOJO_NET/basedir/data" ] || { echo "no $FOJO_NET/basedir/data: set FOJO_NET" >&2; exit 1; }
	# the sidecar pins auth's key from a file; the LAN's auth mints its own
	mkdir -p secrets
	if [ -f "$here/certs/PUBLIC" ]; then
		# a real certificate (realcert.sh): the name resolves and is trusted as is
		curl -fsS -m 15 "https://auth.$D/pubkey" > secrets/auth.pub.new
	else
		curl -fsS -m 15 --noproxy '*' --cacert "$here/certs/rootCA.pem" \
			--resolve "auth.$D:443:127.0.0.1" "https://auth.$D/pubkey" > secrets/auth.pub.new
	fi
	mv secrets/auth.pub.new secrets/auth.pub
	# pd is built only when there is no image: after pulling fojo-net, run
	# `lobby.sh rebuild` (an old image answers with an old protocol version)
	"$PODMAN" image exists "${PD_IMAGE:-fojo/pd:dev}" || ./build-pd.sh "$FOJO_NET"
	compose up -d team-pd team-sidecar
	echo "lobby: udp 127.0.0.1:27100 (lobby.$D on fojo-lan). join with --connect 127.0.0.1:27100 --ticket <ticket.json>"
	for extra in "${2:-}" "${3:-}"; do
		case "$extra" in
		cs)
			compose up -d combatsim-pd combatsim-sidecar
			echo "arena: udp 127.0.0.1:27110 (arena.$D on fojo-lan), Combat Simulator"
			;;
		progress)
			compose up -d progress-pd progress-sidecar
			echo "progress: udp 127.0.0.1:27120 (progress.$D on fojo-lan), Team Missions by its own save (no unlocks)"
			;;
		esac
	done
	;;
rebuild)
	# pd from $FOJO_NET and the sidecar from this repo, then `up` again to use them
	./build-pd.sh "$FOJO_NET"
	"$PODMAN" build -f Dockerfile.sidecar -t fojo/sidecar:dev ..
	;;
down) compose down ;;
logs) "$PODMAN" logs -f fojo-team-sidecar ;;
*) echo "usage: lobby.sh up [cs] [progress]|rebuild|down|logs" >&2; exit 2 ;;
esac
