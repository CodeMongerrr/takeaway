#!/bin/zsh
# Zips the dSYM cargo wrote next to a release binary, after checking it belongs to that binary.
# Usage: archive-dsym.sh <binary> <output.zip>
set -euo pipefail
binary=$1 out=$2
uuid() { dwarfdump --uuid "$1" | awk '{print $2}' | sort | tr '\n' ' '; }
[[ -d "$binary.dSYM" ]] || { echo "No dSYM next to $binary; check split-debuginfo in Cargo.toml"; exit 1; }
[[ "$(uuid "$binary")" == "$(uuid "$binary.dSYM")" ]] || { echo "The dSYM does not match $binary"; exit 1; }
mkdir -p "$(dirname "$out")"
rm -f "$out"
# Cargo leaves a symlink into deps/; zip the real bundle under the binary's name.
stage=$(mktemp -d)
ditto "$binary.dSYM/" "$stage/$(basename "$binary").dSYM"
ditto -c -k --keepParent "$stage/$(basename "$binary").dSYM" "$out"
rm -rf "$stage"
echo "Crash symbols: $out ($(du -h "$out" | cut -f1))"
