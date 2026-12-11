#!/bin/sh
# Every integration test file is compiled (#812). A crate with
# `autotests = false` builds only the test targets its Cargo.toml names, so
# a file under tests/ that is neither a module of tests/it.rs nor a target of
# its own would silently never run. Exits 1 and names each such file.
set -eu
cd "$(dirname "$0")/.."
status=0
for manifest in crates/*/Cargo.toml; do
    grep -q '^autotests = false$' "$manifest" || continue
    dir=$(dirname "$manifest")
    for file in "$dir"/tests/*.rs; do
        [ -e "$file" ] || continue
        stem=$(basename "$file" .rs)
        [ "$stem" = it ] && continue
        grep -q "^mod $stem;\$" "$dir/tests/it.rs" 2>/dev/null && continue
        grep -q "^path = \"tests/$stem.rs\"\$" "$manifest" && continue
        grep -q "^name = \"$stem\"\$" "$manifest" && continue
        echo "$file: not compiled; add \`mod $stem;\` to $dir/tests/it.rs" >&2
        status=1
    done
done
exit $status
