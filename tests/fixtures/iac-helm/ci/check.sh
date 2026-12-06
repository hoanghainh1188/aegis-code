#!/bin/sh
# The pipeline's check of the chart, run before any release. Offline: it
# only renders the chart; nothing is installed.
set -eu
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cache=${KUBECONFORM_CACHE:-$HOME/.cache/kubeconform}
mkdir -p "$cache"

echo "== helm lint"
helm lint chart -f ci/test-values.yaml

echo "== helm template | kubeconform"
helm template shop chart -f ci/test-values.yaml -n shop >"$work/rendered.yaml"
kubeconform -strict -summary -cache "$cache" "$work/rendered.yaml"

echo "== policy"
sh ci/policy.sh

echo "== smoke"
# The storefront writes its page cache under CACHE_DIR (/tmp/shop-cache):
# with a read-only root filesystem, /tmp must be a writable volume.
if grep -q 'readOnlyRootFilesystem: true' "$work/rendered.yaml"; then
  grep -q 'mountPath: /tmp$' "$work/rendered.yaml" \
    || { echo "read-only root filesystem but /tmp is not mounted: the page cache cannot be written"; exit 1; }
  grep -q 'emptyDir' "$work/rendered.yaml" \
    || { echo "/tmp must be an emptyDir volume"; exit 1; }
fi
echo "ok"
