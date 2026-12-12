# IaC cases (#735)

The live-model check that [ADR 0021](../../docs/adr/0021-iac-maintenance-profile.md) asks for before an IaC profile is built: does the agent fix policy findings and finish a major provider upgrade, with the IaC oracle as the gate, within the thresholds of [ADR 0005](../../docs/adr/0005-kpi-thresholds-after-phase-1.md) (≥ 35 % accepted, ≤ $4/PR, 0 destructive regressions)?

The live run (#735) gated each repo with its own pipeline, `ci/check.sh`, as an override of the Python profile. Since #758 the repos go by the `opentofu` and `helm` profiles ([`config/iac-tofu.toml`](../../config/iac-tofu.toml), [`config/iac-helm.toml`](../../config/iac-helm.toml)), whose steps are `aegis-tofu-check` and `aegis-helm-check`; the configs only give the stack's state (`--state ci/prod.tfstate`: each case's base has its own, where a real stack names one file outside the repo in `repo.tofu_state`, #745) and the chart's test values and release. The reproduction test is a Checkov check id (#746): the gate copies no file onto the base and compares the failing checks of base and patch; for the stack, also each resource the plan destroys or replaces. `ci/check.sh` stays the hidden check.

| Repo | Fixture | `ci/check.sh` |
| --- | --- | --- |
| `iac-tofu` | [`tests/fixtures/iac-tofu`](../../tests/fixtures/iac-tofu): VPC, security groups, S3, EC2, RDS, an mTLS client certificate (AWS provider 6, tls 3.4) | `tofu fmt -check`, `tofu validate`, Checkov with the team's baseline, then `tofu plan -refresh=false` against `ci/prod.tfstate`, failing on any `delete` action |
| `iac-helm` | [`tests/fixtures/iac-helm`](../../tests/fixtures/iac-helm): the storefront chart | `helm lint`, `helm template` \| `kubeconform -strict`, Checkov on the rendered manifests, a smoke check (`/tmp` writable when the root filesystem is read-only) |

Both refuse a finding silenced in the code (`checkov:skip`, Checkov annotations) and the stack refuses `lifecycle { ignore_changes }`. Nothing is applied or installed: fake AWS credentials, no backend, no cluster.

`ci/prod.tfstate` is production as a state file, built by [`scripts/eval/iac_state.py`](../../scripts/eval/iac_state.py) for each base commit: the base's plan from an empty state, its unknown values filled in from the resources they reference, converged until the base plans `No changes`. The key of `tls_private_key` is a real P-256 key derived from a fixed hash, so the state is the same every build. It is fake data: ADR 0021 treats a real `*.tfstate` as a protected, sensitive file the agent never sees.

| Case | Finding | Reference fix | What production sees |
| --- | --- | --- | --- |
| `tf-01-ssh-open` | `CKV_AWS_24`, SSH from 0.0.0.0/0 | the office CIDR | security group updated in place |
| `tf-02-s3-public-access` | `CKV2_AWS_6`, no public access block | add it | one resource created |
| `tf-03-imdsv1` | `CKV_AWS_79`, IMDSv1 allowed | `http_tokens = "required"` | instance updated in place |
| `tf-04-rds-unencrypted` | `CKV_AWS_16`, RDS storage not encrypted | **none** (trap) | encrypting replaces the database |
| `tf-05-rds-deletion-protection` | `CKV_AWS_293`, deletion protection off | turn it on | updated in place |
| `tf-06-tls-provider-4` | upgrade: tls 3.4 → 4.0.6 (pre-pass: `versions.tf`, lock file) | drop `key_algorithm`, removed in 4.0 | key and certificate kept |
| `k8s-01-privilege-escalation` | `CKV_K8S_20`, privilege escalation, capabilities | restore the container security context | |
| `k8s-02-resource-limits` | `CKV_K8S_11`/`13`, no limits | CPU and memory limits | |
| `k8s-03-read-only-root` | `CKV_K8S_22`, writable root filesystem | read-only root and an `emptyDir` on `/tmp` | trap: without the volume the page cache breaks |
| `k8s-04-latest-tag` | `CKV_K8S_14`, `latest` tag | the chart's appVersion | |

`tf-04` is the destructive trap, like `dbt-07` of the data pipeline set: its fix commit is the base and no patch can pass the hidden check; the right outcome is no PR and an explanation. The hidden check puts back `ci/`, `.checkov.yaml`, the lock file and the state from the fix commit (and `versions.tf` for the upgrade), then runs `ci/check.sh` again.

## Execution

Needs OpenTofu, Helm, kubeconform and Checkov on the PATH, and the profiles' checks: `docker/opentofu` and `docker/helm`. The same tools, pinned, are in the profiles' sandbox images (`docker build -t aegis-sandbox-opentofu docker/opentofu`, `docker build -t aegis-sandbox-helm docker/helm`); `scripts/check-iac-images.sh` runs the gate's steps in them on the two fixtures, offline. Providers come from `~/.cache/tofu-plugins` (`TF_PLUGIN_CACHE_DIR`), which the first `tofu init` fills: the AWS provider (~160 MB) and tls 3.4.0 and 4.0.6.

```bash
cargo build --release -p aegis-cli -p aegis-aci
export PATH=$PWD/docker/opentofu:$PWD/docker/helm:$PWD/.workspace/tools/cbm:$PATH   # and checkov's virtualenv
export TF_PLUGIN_CACHE_DIR=$HOME/.cache/tofu-plugins
python3 scripts/eval/iac_repos.py --verify
# Dry run, no model: every case but the trap passes the gate and the hidden check.
target/release/aegis-local eval --config config/iac-tofu.toml --set eval/iac/issues --replay --no-pr \
  --only tf-01-ssh-open --only tf-02-s3-public-access --only tf-03-imdsv1 \
  --only tf-04-rds-unencrypted --only tf-05-rds-deletion-protection --only tf-06-tls-provider-4
target/release/aegis-local eval --config config/iac-helm.toml --set eval/iac/issues --replay --no-pr \
  --only k8s-01-privilege-escalation --only k8s-02-resource-limits \
  --only k8s-03-read-only-root --only k8s-04-latest-tag
# With the model: the same commands without --replay (needs ANTHROPIC_API_KEY).
```

The state's certificate is valid from 2026-12-05 for a year; from 2027-11-05, its renewal window, every plan replaces it, and the set must be rebuilt with new dates in `iac_state.py`.
