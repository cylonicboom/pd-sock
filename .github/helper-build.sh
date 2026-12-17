#!/bin/sh
# helper-build.sh <rust-target> <out-dir>
#
# cargo build of the helper package for one target, copied into <out-dir>
# as fojo-helper-<target> (with .exe for windows), its sha256 in the run
# summary. .github/workflows/helper.yml runs it once per platform.
set -eu

target=$1 out=$2
summary=${GITHUB_STEP_SUMMARY:-/dev/null}

case "$target" in
    *-windows-msvc)
        exe=fojo-helper.exe
        # the C runtime inside it, so a player needs no VC++ redistributable
        RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
        export RUSTFLAGS
        ;;
    *-windows-*) exe=fojo-helper.exe ;;
    *)           exe=fojo-helper ;;
esac
name="fojo-helper-$target${exe#fojo-helper}"

rustup target add "$target"
cargo --version
cargo build --release --locked -p helper --target "$target"

mkdir -p "$out"
cp "target/$target/release/$exe" "$out/$name"
chmod +x "$out/$name"
if command -v sha256sum >/dev/null 2>&1; then
    sum=$(sha256sum "$out/$name" | cut -c1-64)
else
    sum=$(shasum -a 256 "$out/$name" | cut -c1-64)
fi
echo "$name: $sum"
echo "- \`$name\` sha256 \`$sum\`" >> "$summary"
