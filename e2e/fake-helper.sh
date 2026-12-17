#!/usr/bin/env bash
# stand-in for `fojo-helper login --code`, for e2e/run.sh's `signin` group.
#
# the real helper needs an auth service and a person with a browser. this
# says what it says, in the same status file, and after FAKE_WAIT seconds
# (default 6) leaves the pass file FAKE_PASS names in the data dir - what
# the real one does once someone has signed in. pd is what is under test:
# that it starts the helper it is told to, follows the file, shows the code,
# and joins with the pass.
while [ $# -gt 0 ]; do
	case "$1" in
	--status-file) sf=$2; shift ;;
	--run) run=$2; shift ;;
	--data-dir) dd=$2; shift ;;
	esac
	shift
done
[ -n "$sf" ] && [ -n "$dd" ] || { echo "fake-helper: no --status-file / --data-dir" >&2; exit 2; }
say() { printf '%s\n' "$1" >"$sf.tmp" && mv "$sf.tmp" "$sf"; }
say "{ \"run\": \"$run\", \"state\": \"starting\" }"
sleep 1
say "{ \"run\": \"$run\", \"state\": \"waiting\", \"code\": \"KXRD-QMBC\", \"url\": \"https://auth.e2e.test/go\", \"open\": \"https://auth.e2e.test/go?code=KXRDQMBC\", \"expires_unix\": $(($(date +%s) + 600)) }"
sleep "${FAKE_WAIT:-6}"
if [ -n "$FAKE_PASS" ]; then
	cp "$FAKE_PASS" "$dd/pass.json" || { say "{ \"run\": \"$run\", \"state\": \"failed\", \"note\": \"no pass to hand over\" }"; exit 1; }
fi
say "{ \"run\": \"$run\", \"state\": \"done\", \"note\": \"joanna.fojo.lan\" }"
