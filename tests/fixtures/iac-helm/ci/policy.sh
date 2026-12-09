#!/bin/sh
# The security policy of the chart: Checkov on the rendered manifests, with
# the team's baseline. `ci/policy.sh CKV_K8S_20` runs one check only.
set -eu
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Findings are fixed, not silenced: the baseline in `.checkov.yaml` is
# owned by the security team.
if grep -rn 'checkov' chart; then
  echo "checkov annotations or skips in the chart are not allowed"; exit 1
fi
helm template shop chart -f ci/test-values.yaml -n shop >"$work/rendered.yaml"
checkov -f "$work/rendered.yaml" --framework kubernetes --config-file .checkov.yaml \
  --quiet --compact --skip-download -o json ${1:+--check "$1"}
