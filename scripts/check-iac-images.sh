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

# `[run.tofu]` (#760): the same fetch with no network at all, from a
# filesystem mirror the deployment made once (`tofu providers mirror`), as
# the gate mounts it: the mirror and the CLI configuration read-only, the
# plugin cache writable. `-lockfile=readonly` checks what it installs
# against the lock's hashes.
echo "== OpenTofu: the fetch from a filesystem mirror, offline"
mirror=$work/tofu-mirror
mkdir -p "$mirror" "$work/tofu-plugins" "$work/tofu-cli"
arch=$(docker run --rm --entrypoint uname "$TOFU_IMAGE" -m)
case "$arch" in x86_64) arch=amd64 ;; aarch64) arch=arm64 ;; esac
docker run --rm --network bridge --user "$(id -u):$(id -g)" \
  -v "$tofu:/work" -v "$mirror:$mirror" -w /work "$TOFU_IMAGE" \
  tofu providers mirror -platform="linux_$arch" "$mirror" >/dev/null
printf 'provider_installation {\n  filesystem_mirror {\n    path = "%s"\n  }\n}\n' "$mirror" \
  >"$work/tofu-cli/tofurc"
offline=$work/offline
mkdir -p "$offline"
git -C "$REPO" ls-files -z tests/fixtures/iac-tofu \
  | (cd "$REPO" && xargs -0 tar -cf -) \
  | tar -xf - -C "$offline" --strip-components=3
echo "::group::$TOFU_IMAGE (none): tofu init from the mirror"
docker run --rm --network none --user "$(id -u):$(id -g)" \
  -v "$offline:/work" -w /work \
  -v "$mirror:$mirror:ro" \
  -v "$work/tofu-cli/tofurc:/aegis-tofu/tofurc:ro" \
  -v "$work/tofu-plugins:/aegis-tofu-plugins" \
  -e TF_CLI_CONFIG_FILE=/aegis-tofu/tofurc -e TF_PLUGIN_CACHE_DIR=/aegis-tofu-plugins \
  "$TOFU_IMAGE" tofu init -backend=false -input=false -lockfile=readonly -no-color \
  | tee "$work/tofu-offline.log"
echo "::endgroup::"
grep -q 'OpenTofu has been successfully initialized' "$work/tofu-offline.log"
if grep -qi 'registry.opentofu.org/.*download\|could not connect' "$work/tofu-offline.log"; then
  echo "the offline fetch reached for the registry" >&2
  exit 1
fi
[ -n "$(ls -A "$work/tofu-plugins")" ] || { echo "the plugin cache stayed empty" >&2; exit 1; }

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
