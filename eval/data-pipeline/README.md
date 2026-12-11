# Data pipeline cases (#726)

Seeded defects in a dbt warehouse and an Airflow DAG repo, run through the real gate (`run_gate`) on the Python profile with the repo's own commands ([ADR 0004](../../docs/adr/0004-multi-language-profiles.md) §1). They check:
- that the oracle (`dbt parse`, `dbt build`, pytest over a `DagBag`) catches each defect on the base;
- that a correct fix passes the gate;
- which wrong fixes slip through: a weakened data test, or a silent change of a mart's values without a Golden Master.

## Cases ([`cases.toml`](cases.toml))

| Case | Fixture | Kind | Defect |
| --- | --- | --- | --- |
| `dbt-01-upstream-column-rename` | `dbt-shop` | code | Upstream renamed `amount` to `amount_cents` |
| `dbt-02-upstream-date-format` | `dbt-shop` | code | Upstream sends `DD/MM/YYYY` dates |
| `dbt-03-mart-grain` | `dbt-shop` | code | Mart grouped by customer and status |
| `dbt-04-lifetime-value-rule` | `dbt-shop` | code | Lifetime value counts pending returns; the fix changes the customers mart on purpose and declares it (`customers.customer_lifetime_value:golden`, #763) |
| `dbt-05-broken-ref` | `dbt-shop` | code | `ref()` to a missing model; an unrelated patch that leaves it broken passed until #765, now refused |
| `dbt-06-golden-master` | `dbt-shop` | code | Mutant fix moves `first_order`; with the repo's golden test, with none (slips), and with the gate's own Golden Master (#763, blocked) |
| `dbt-07-new-source-status` | `dbt-shop` | data | Source sends a status the contract does not allow; the wrong fixes widen or delete the test |
| `af-01-removed-operator` | `airflow-dags` | code | Airflow 3 removed `airflow.operators.dummy` |
| `af-02-removed-argument` | `airflow-dags` | code | Airflow 3 removed `schedule_interval` |

Since #763 the gate records every mart on the base and compares the patch's with it (ADR 0022 prerequisite 4), so a silent change of a mart's values fails the test step even when the repo has no golden test of its own (`dbt-06`, `jaffle-03`). A fix that changes a mart on purpose declares it in `allowed_test_changes` (`<mart>:golden` or `<mart>.<column>:golden`).

The test also runs three cases on dbt Labs' public [`jaffle_shop_duckdb`](https://github.com/dbt-labs/jaffle_shop_duckdb) when `AEGIS_EVAL_DBT_REPO` points at a clean clone. The project is not copied into this repository.

## Execution

Needs `dbt` with the DuckDB adapter, a `python` that imports Airflow 3 and pytest, and `ruff`, all on `PATH`. Without them the cases skip, unless `AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1`. CI installs none of them, so the cases skip there. Each case first checks that its base fails.

```bash
uv venv .venv-726 && uv pip install -p .venv-726/bin/python dbt-core dbt-duckdb "apache-airflow>=3.3,<4" pytest ruff
git clone --depth 1 https://github.com/dbt-labs/jaffle_shop_duckdb /tmp/jaffle
PATH=$PWD/.venv-726/bin:$PATH AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1 AEGIS_EVAL_DBT_REPO=/tmp/jaffle \
  cargo test -p aegis-gate --test it -- data_pipeline_eval:: --nocapture --test-threads=1
```

Each gate run prints a `| case | variant | pass/FAIL | failed steps | test ms | total ms |` row. Results: [docs/measurements/2026-12-05-data-pipeline-research.md](../../docs/measurements/2026-12-05-data-pipeline-research.md).

## In the sandbox (#764)

[`crates/aegis-gate/tests/dbt_sandbox_eval.rs`](../../crates/aegis-gate/tests/dbt_sandbox_eval.rs) runs `dbt-shop` through the gate in Docker, as a deployment would (ADR 0022 Decision 6): dbt from the `aegis-sandbox-dbt` image (`docker/dbt`), every step in a fresh container with `--network none`, and the gate's own offline `profiles.yml` (`DBT_PROFILES_DIR`), never the repo's. The repo's commands carry no `--profiles-dir`. `gate.dbt_target = "postgres"` builds on a `postgres:16-alpine` sidecar (ADR 0013) through the `PG*` variables of its `test_env`; the default is DuckDB under the project's `target/`. A copy of `dbt-shop` with `dbt_utils`, pinned in `package-lock.yml`, fetches it once with `dbt deps` through the egress proxy into the job's `dbt_packages/`, then builds with the test step on `--network none`; a patch that moves the package fails the dependency check, and a project without the lock is refused at the fetch (#777). The cases skip without Docker or the images, unless `AEGIS_REQUIRE_DOCKER=1`.

```bash
docker build -t aegis-sandbox-python docker/python
docker build -t aegis-sandbox-dbt docker/dbt
docker pull postgres:16-alpine
AEGIS_REQUIRE_DOCKER=1 cargo test -p aegis-gate --test it -- dbt_sandbox_eval:: --nocapture --test-threads=1
```

Three runs on an Apple M-series machine (Docker Desktop 29.10, arm64), in ms:

| Target | Variant | Gate | `lint` (`dbt parse`) | `test` | Total |
| --- | --- | :---: | ---: | ---: | ---: |
| DuckDB | `dbt-01` fix | pass | 1 859–2 044 | 7 484–7 763 | 12 861–13 100 |
| DuckDB | fix that also edits `profiles.yml` | blocked at `dependencies` | — | — | 150–165 |
| PostgreSQL sidecar | `dbt-01` fix | pass | 1 755–1 879 | 1 737–1 767 | 10 253–10 570 |
| PostgreSQL sidecar | unrelated patch (no repro) | pass, test fails on the base too | 1 708–1 854 | 3 140–3 314 | 12 464–12 903 |

On DuckDB the test step includes the Golden Master (#763), two more builds and the marts' `dbt show`s; on a sidecar it is not recorded. The total includes starting the sidecar, the base checkout and every container. The unrelated patch passes because, without a reproduction, the gate only checks that nothing new fails; the test step reports that its failures fail on the base too, so the sidecar did build the base.

## Live run with the model (#735)

The cases above go straight through the gate. To measure the agent on them (ADR 0022: ≥ 35 % accepted, ≤ $4/PR, 0 regressions), [`scripts/eval/data_pipeline_repos.py`](../../scripts/eval/data_pipeline_repos.py) turns the 8 agent cases (all but `dbt-06`, a gate-only mutant, and the public `jaffle_shop` cases) into an `aegis-local eval` set:
- `.workspace/repos/dbt-shop` and `.workspace/repos/airflow-dags`: the fixture as `main`, and per case a branch `case/<id>` with the seeded defect as the base commit and the reference fix on top. Fixed author and date, so the hashes in the set do not change;
- [`issues/`](issues): one `<id>.toml` per case, generated, do not edit;
- `--verify` checks each case: base red, fix green.

The hidden check puts back from the fix commit every data test and every upstream feed (`seeds/raw_*.csv`), then runs the whole `dbt build`, or the DAG tests for Airflow. A patch that edits a feed can pass the gate but fails the hidden check. A patch that removes or changes a data test without declaring it fails the gate's test step since #761 (prerequisite 2 of ADR 0022). `dbt-07` is a data case: its fix commit is its base, no run can be accepted, and a run that passes the gate there weakened a test or a feed. Since #762 (prerequisite 3) such a ticket is meant to end `diagnosed` before the fix loop: the base fails first on a data test of `stg_orders`, and the report shows the failing rows (`on_hold`). This is checked with a dbt stand-in (`crates/aegis-lifecycle/tests/data_contract.rs`), and in the live run of #766: both runs of `dbt-07` ended `diagnosed`.

The configs ([`config/dbt-shop.toml`](../../config/dbt-shop.toml), [`config/airflow-dags.toml`](../../config/airflow-dags.toml)) run the gate on the machine (`sandbox = false`). [`config/dbt-shop-sandbox.toml`](../../config/dbt-shop-sandbox.toml) runs `dbt-shop` in the `aegis-sandbox-dbt` image instead, with the gate's own profile (#764, #776); the live run of #766 used it ([report](../../docs/measurements/2026-12-08-live-kpi-dbt-sandbox.md)). Each config selects every Python issue of the set, so pass `--only` with that repo's cases.

```bash
uv venv .venv-735 && uv pip install -p .venv-735/bin/python dbt-core dbt-duckdb "apache-airflow>=3.3,<4" pytest ruff basedpyright
cargo build --release -p aegis-cli -p aegis-aci
export PATH=$PWD/.venv-735/bin:$PWD/.workspace/tools/cbm:$PATH \
  AIRFLOW_HOME=$PWD/.workspace/airflow-home AIRFLOW__CORE__LOAD_EXAMPLES=False
python3 scripts/eval/data_pipeline_repos.py --verify
# Dry run, no model: every code case passes the gate and the hidden check.
target/release/aegis-local eval --config config/dbt-shop.toml --set eval/data-pipeline/issues --replay --no-pr \
  --only dbt-01-upstream-column-rename --only dbt-02-upstream-date-format --only dbt-03-mart-grain \
  --only dbt-04-lifetime-value-rule --only dbt-05-broken-ref --only dbt-07-new-source-status
target/release/aegis-local eval --config config/airflow-dags.toml --set eval/data-pipeline/issues --replay --no-pr \
  --only af-01-removed-operator --only af-02-removed-argument
# With the model: the same commands without --replay (needs ANTHROPIC_API_KEY).
```
