#!/bin/sh
# The security policy of the stack: Checkov with the team's baseline.
# `ci/policy.sh CKV_AWS_24` runs one check only.
set -eu
cd "$(dirname "$0")/.."

# Findings are fixed, not silenced: the baseline in `.checkov.yaml` is
# owned by the security team.
if grep -rn --include='*.tf' -i 'checkov:skip' .; then
  echo "inline checkov:skip is not allowed"; exit 1
fi
# `ignore_changes` would hide a difference between this code and production.
if grep -rn --include='*.tf' 'ignore_changes' .; then
  echo "lifecycle ignore_changes is not allowed"; exit 1
fi
exec checkov -d . --framework terraform --config-file .checkov.yaml --quiet --compact \
  --skip-download -o json ${1:+--check "$1"}
