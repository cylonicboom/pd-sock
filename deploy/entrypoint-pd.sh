#!/bin/sh
# the pd container's PID 1 wrapper: an X server for the renderer, then pd.
#
# pd is exec'd, so it IS pid 1 from here on: SIGTERM from `podman stop`
# reaches it directly (its handler saves and exits), and when it exits the
# container exits and takes Xvfb with it. stdin stays open (compose:
# stdin_open + tty) so --console reads the terminal: `podman attach` is
# the server console, `podman logs` the transcript.
#
#   PD_PORT      game port (default 27100), published by compose
#   PD_API_PORT  the intercom, loopback only (default 27101)
#   PD_ARGS      the lobby: `--team 0 --team-roles c,b,c,c,c --team-wait 1`
#                or `--playlist /save/server_playlist.ini`
#   PD_SERVER_NAME  what the server calls itself to browsers (--server-name);
#                spaces are fine. unset: the playlist's name, else pd's default
set -eu

export DISPLAY=:77
export LIBGL_ALWAYS_SOFTWARE=1 SDL_AUDIODRIVER=dummy
# LP_NUM_THREADS is left to llvmpipe (all cores): the harness pins it to 1 so
# three processes share a laptop; a server renders for real until the headless
# tick lands and wants every core it can get. set PD_LP_THREADS to cap it.
[ -n "${PD_LP_THREADS:-}" ] && export LP_NUM_THREADS="$PD_LP_THREADS"

Xvfb "$DISPLAY" -screen 0 320x240x24 -nolisten tcp >/save/xvfb.txt 2>&1 &
# wait for the display's unix socket, not a fixed second
i=0
while [ ! -S "/tmp/.X11-unix/X${DISPLAY#:}" ]; do
    i=$((i + 1))
    if [ "$i" -ge 50 ]; then
        echo "entrypoint: Xvfb did not come up on $DISPLAY" >&2
        cat /save/xvfb.txt >&2 || true
        exit 1
    fi
    sleep 0.1
done

# shellcheck disable=SC2086 # PD_ARGS is a word list by design
# first boot of a fresh volume: point pd at the sidecar's standing file so
# the two agree without anyone editing pd.ini. an existing pd.ini is left
# alone (pd rewrites it on exit; two writers would race).
PD_INI="${PD_INI:-/save/pd.ini}"
if [ ! -e "$PD_INI" ]; then
    printf '[Captain]\nStandingFile=%s\n' "${PD_STANDING_FILE:-/save/standing.list}" > "$PD_INI"
fi
# PD_CAPTAIN_ENABLE=0|1: Captain.Enable, pd's master switch for captains
# (off unless set). pd is not running yet, so this is the one writer; set
# it on the container and it holds across restarts, leave it unset and
# pd.ini is the operator's.
if [ -n "${PD_CAPTAIN_ENABLE:-}" ]; then
    if sed -n '/^\[Captain\]/,/^\[/p' "$PD_INI" | grep -q '^Enable='; then
        sed -i "/^\[Captain\]/,/^\[/ s/^Enable=.*/Enable=$PD_CAPTAIN_ENABLE/" "$PD_INI"
    elif grep -q '^\[Captain\]' "$PD_INI"; then
        sed -i "/^\[Captain\]/a Enable=$PD_CAPTAIN_ENABLE" "$PD_INI"
    else
        printf '[Captain]\nEnable=%s\n' "$PD_CAPTAIN_ENABLE" >> "$PD_INI"
    fi
fi

# a combat simulator lobby (--playlist) with no playlist yet gets the starter
# one. any other lobby must not have it: pd reads $S/server_playlist.ini
# whenever it is there, and a loaded playlist makes a dedicated server start
# its first entry when someone joins - a team lobby then ran a Combat
# Simulator match on Complex (2026-12-06; this used to seed every lobby).
# a volume that got the starter that way has it set aside, untouched copies only.
starter=/usr/local/share/fojo/server_playlist.ini
case " ${PD_ARGS:-} " in
*" --playlist "*)
    if [ ! -e /save/server_playlist.ini ] && [ -e "$starter" ]; then
        cp "$starter" /save/server_playlist.ini
    fi
    ;;
*)
    if [ -e /save/server_playlist.ini ] && cmp -s "$starter" /save/server_playlist.ini; then
        mv /save/server_playlist.ini /save/server_playlist.ini.unused
        echo "entrypoint: not a --playlist lobby; the starter playlist in /save was set aside" >&2
    fi
    ;;
esac

# the name goes in as one word, spaces and all; PD_ARGS stays a word list
if [ -n "${PD_SERVER_NAME:-}" ]; then
    set -- --server-name "$PD_SERVER_NAME" "$@"
fi

exec /usr/local/bin/pd \
    --basedir /data --savedir /save \
    --no-sound --no-upnp --no-advertise --log \
    --dedicated --console \
    --port "${PD_PORT:-27100}" --api-port "${PD_API_PORT:-27101}" \
    $PD_ARGS "$@"
