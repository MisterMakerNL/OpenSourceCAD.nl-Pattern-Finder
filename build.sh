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
# Python, not Compress-Archive: Windows PowerShell 5 can write backslashes into the zip paths of subfolders.
python -c "import zipfile; z = zipfile.ZipFile('oprp.zip', 'w', zipfile.ZIP_DEFLATED); [z.write('oprp/' + f, f) for f in ('plugin.json', 'oprp.wasm', 'icons/find.svg')]; z.close()"
"$CLI" plugin check oprp.zip
echo "Built oprp.zip"
