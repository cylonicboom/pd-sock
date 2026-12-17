# bin/fojo-env.sh - sourced by the fojo-* scripts: where the repo is, and the
# box's settings when the shell does not have them (cron, a unit, `ssh box cmd`
# on a system whose sshd skips pam_env).
#
# settings come from, first found: the environment itself, lan/environment
# (untracked; copy lan/environment.sample), /etc/environment.
_p="$0"
[ -L "$_p" ] && _p="$(readlink -f "$_p" 2>/dev/null || readlink "$_p")"
FOJO_SOCK="$(cd "$(dirname "$_p")/.." && pwd)"
FOJO_LAN="$FOJO_SOCK/lan"
if [ -z "${LAN_DOMAIN:-}" ]; then
	for _f in "$FOJO_LAN/environment" /etc/environment; do
		if [ -r "$_f" ] && grep -q '^LAN_DOMAIN=' "$_f"; then
			set -a; . "$_f"; set +a
			break
		fi
	done
fi
[ -n "${LAN_DOMAIN:-}" ] || [ ! -f "$FOJO_LAN/certs/PUBLIC" ] || LAN_DOMAIN="$(head -n 1 "$FOJO_LAN/certs/PUBLIC")"
export LAN_DOMAIN="${LAN_DOMAIN:-fojo.lan}"
PODMAN="${PODMAN:-podman}"
FOJO_PROJECT="${FOJO_PROJECT:-fojo-real}"
# podman prints a container's time in the box's zone and an image's in UTC:
# both to UTC, so the two can be read against each other and against the
# game's own stamps. $1: "2026-12-11 20:05:36.9 -0800 PST"; $2: a date format
utc() {
	date -u -d "$(printf '%s\n' "$1" | awk '{print $1" "$2" "$3}')" +"$2" 2>/dev/null \
		|| printf '%s\n' "$1" | cut -c1-19
}
# before anything takes a container down: `podman logs` dies with the
# container, so what it said goes into the spool first (bin/fojo-logs-dump).
# never the reason a restart fails.
keep_logs() { "$FOJO_SOCK/bin/fojo-logs-dump" 2>&1 | tail -n 1 || true; }
unset _p _f
