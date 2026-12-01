#!/usr/bin/env bash
# Build, check, test and package OPRP, the OpensourceCad.nl Pattern recognition Plugin.
# Run from this folder (Git Bash on Windows).
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
CLI="${SOLIDCRAFT_CLI:-solidcraft-cli}"
command -v "$CLI" >/dev/null || CLI="/c/Program Files/SolidCraft/solidcraft-cli"

(cd oprp-src && cargo test --target-dir ../target --quiet)
# Keep local paths (user name, folders) out of the built plugin.
winpath() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
CARGO_DIR="$(winpath "${CARGO_HOME:-$HOME/.cargo}")"
SRC_DIR="$(winpath "$PWD")"
REMAP="--remap-path-prefix=$CARGO_DIR=/cargo --remap-path-prefix=$SRC_DIR=/src"
(cd oprp-src && RUSTFLAGS="$REMAP" cargo build --release --target wasm32-unknown-unknown --target-dir ../target)
wasm-tools component new target/wasm32-unknown-unknown/release/oprp.wasm -o oprp/oprp.wasm

"$CLI" plugin check oprp
"$CLI" plugin test oprp --require-cases

rm -f oprp.zip
powershell.exe -NoProfile -Command "Compress-Archive -Path oprp/plugin.json, oprp/oprp.wasm -DestinationPath oprp.zip"
"$CLI" plugin check oprp.zip
echo "Built oprp.zip"
