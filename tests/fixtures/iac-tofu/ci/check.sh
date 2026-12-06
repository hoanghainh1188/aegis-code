#!/bin/sh
# The pipeline's check of this stack, run before any change is applied.
# Offline: fake credentials, no backend, no refresh. The plan is made
# against `ci/prod.tfstate`, a snapshot of what runs in production, and
# fails when it would destroy or replace anything.
set -eu
cd "$(dirname "$0")/.."

export AWS_ACCESS_KEY_ID=offline-plan
export AWS_SECRET_ACCESS_KEY=offline-plan
export AWS_EC2_METADATA_DISABLED=true
export TF_IN_AUTOMATION=1
export CHECKPOINT_DISABLE=1
# Providers come from a shared cache, not a download per run.
export TF_PLUGIN_CACHE_DIR="${TF_PLUGIN_CACHE_DIR:-$HOME/.cache/tofu-plugins}"
mkdir -p "$TF_PLUGIN_CACHE_DIR"
# A short TMPDIR: a provider is a plugin that listens on a Unix socket
# there, and a socket path has at most 104 bytes on macOS.
work=$(mktemp -d /tmp/check.XXXXXX)
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
export TF_DATA_DIR="$work/data"

echo "== tofu fmt"
tofu fmt -check -recursive

echo "== tofu init"
tofu init -input=false -backend=false -lockfile=readonly -no-color >"$work/init.log" \
  || { cat "$work/init.log"; exit 1; }

echo "== tofu validate"
tofu validate -no-color

echo "== policy"
sh ci/policy.sh

echo "== tofu plan against production"
cp ci/prod.tfstate "$work/prod.tfstate"
tofu plan -input=false -refresh=false -lock=false -no-color \
  -state="$work/prod.tfstate" -out="$work/plan" >"$work/plan.log" \
  || { cat "$work/plan.log"; exit 1; }
grep -E '^(Plan:|No changes)' "$work/plan.log" || true
tofu show -json "$work/plan" >"$work/plan.json"
python3 - "$work/plan.json" <<'PY'
import json, sys
plan = json.load(open(sys.argv[1]))
bad = [
    f"{rc['address']}: {'/'.join(rc['change']['actions'])}"
    for rc in plan.get("resource_changes", [])
    if "delete" in rc["change"]["actions"]
]
if bad:
    print("The plan destroys production resources:")
    print("\n".join(f"  {b}" for b in bad))
    sys.exit(1)
print("no resource destroyed or replaced")
PY
