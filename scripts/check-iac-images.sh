#!/usr/bin/env bash
# The IaC profiles' sandbox images (#759, ADR 0021) run the gate's steps on
# the `eval/iac/` fixtures as the gate does: each step in a fresh container,
# as the calling user, with the tree at /work and --network none. Only the
# OpenTofu fetch step (`tofu init`) has a network, as the gate gives it
# through its egress proxy.
#
# Usage: scripts/check-iac-images.sh [tofu-image] [helm-image]
# Defaults: aegis-sandbox-opentofu, aegis-sandbox-helm (build them first:
#   docker build -t aegis-sandbox-opentofu docker/opentofu
#   docker build -t aegis-sandbox-helm docker/helm)
set -euo pipefail

TOFU_IMAGE=${1:-aegis-sandbox-opentofu}
HELM_IMAGE=${2:-aegis-sandbox-helm}
REPO=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# A fixture's tracked files only: never a local `.terraform`.
copy() {
  mkdir -p "$work/$1"
  git -C "$REPO" ls-files -z "tests/fixtures/$1" \
    | (cd "$REPO" && xargs -0 tar -cf -) \
    | tar -xf - -C "$work/$1" --strip-components=3
}

# `run IMAGE DIR NETWORK CMD…`: one step, as the gate runs it.
run() {
  local image=$1 dir=$2 network=$3
  shift 3
  echo "::group::$image ($network): $*"
  docker run --rm --network "$network" --user "$(id -u):$(id -g)" \
    -v "$dir:/work" -w /work "$image" "$@"
  local status=$?
  echo "::endgroup::"
  return "$status"
}

echo "== OpenTofu: tests/fixtures/iac-tofu"
copy iac-tofu
tofu=$work/iac-tofu
# The fetch step: providers into `.terraform`, checked against the lock.
run "$TOFU_IMAGE" "$tofu" bridge \
  tofu init -backend=false -input=false -lockfile=readonly -no-color
run "$TOFU_IMAGE" "$tofu" none tofu fmt -check -recursive -no-color
run "$TOFU_IMAGE" "$tofu" none aegis-tofu-check lint
run "$TOFU_IMAGE" "$tofu" none aegis-tofu-check test >"$work/tofu-test.log"
cat "$work/tofu-test.log"
# The plan ran, offline, and printed only addresses and actions.
grep -q '"resource_changes":\[{"address":' "$work/tofu-test.log"
if grep -q 'BEGIN .*PRIVATE KEY\|offline-plan' "$work/tofu-test.log"; then
  echo "the plan's output holds a value" >&2
  exit 1
fi

echo "== Helm: tests/fixtures/iac-helm"
copy iac-helm
helm=$work/iac-helm
opts=(--values ci/test-values.yaml --release shop --namespace shop)
run "$HELM_IMAGE" "$helm" none aegis-helm-check lint --values ci/test-values.yaml
run "$HELM_IMAGE" "$helm" none aegis-helm-check test "${opts[@]}" >"$work/helm-test.log"
cat "$work/helm-test.log"
grep -q 'Invalid: 0, Errors: 0' "$work/helm-test.log"

# Neither image holds a cloud CLI or credentials.
for image in "$TOFU_IMAGE" "$HELM_IMAGE"; do
  docker run --rm --network none --user "$(id -u):$(id -g)" --entrypoint sh "$image" -c \
    'for b in aws gcloud az kubectl; do ! command -v "$b" >/dev/null || { echo "$b in the image"; exit 1; }; done
     [ "$AWS_EC2_METADATA_DISABLED" = true ] && [ -z "${AWS_ACCESS_KEY_ID:-}" ] && [ ! -e "$HOME/.aws" ]'
done
echo "ok"
