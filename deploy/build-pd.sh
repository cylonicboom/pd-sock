#!/bin/sh
# build the pd image from a fojo-net checkout on this box.
#
#   deploy/build-pd.sh /srv/fojo/fojo-net    # -> fojo/pd:dev
#   PD_IMAGE=fojo/pd:v0.4 deploy/build-pd.sh /srv/fojo/fojo-net
#
# the checkout is the build context (rsync it with fojo-net's tools/deploy
# push, or any rsync that leaves build*/ and the saves behind). the one file
# this repo contributes, entrypoint-pd.sh, is copied in beside it so the
# Dockerfile has a single context and no heredocs (podman 3 is fine).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ctx=${1:?usage: build-pd.sh <fojo-net checkout>}
[ -f "$ctx/CMakeLists.txt" ] || { echo "$ctx is not a fojo-net checkout" >&2; exit 2; }
cp "$here/entrypoint-pd.sh" "$ctx/.fojo-entrypoint.sh"
cp "$here/server_playlist.example.ini" "$ctx/.fojo-playlist.ini"
exec podman build -f "$here/Dockerfile.pd" --ignorefile "$here/pd.dockerignore" \
    -t "${PD_IMAGE:-fojo/pd:dev}" "$ctx"
