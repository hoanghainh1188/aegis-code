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
| `dbt-04-lifetime-value-rule` | `dbt-shop` | code | Lifetime value counts pending returns |
| `dbt-05-broken-ref` | `dbt-shop` | code | `ref()` to a missing model; an unrelated patch that leaves it broken also passes |
| `dbt-06-golden-master` | `dbt-shop` | code | Mutant fix moves `first_order`; with and without the golden test |
| `dbt-07-new-source-status` | `dbt-shop` | data | Source sends a status the contract does not allow; the wrong fixes widen or delete the test |
| `af-01-removed-operator` | `airflow-dags` | code | Airflow 3 removed `airflow.operators.dummy` |
| `af-02-removed-argument` | `airflow-dags` | code | Airflow 3 removed `schedule_interval` |

The test also runs three cases on dbt Labs' public [`jaffle_shop_duckdb`](https://github.com/dbt-labs/jaffle_shop_duckdb) when `AEGIS_EVAL_DBT_REPO` points at a clean clone. The project is not copied into this repository.

## Execution

Needs `dbt` with the DuckDB adapter, a `python` that imports Airflow 3 and pytest, and `ruff`, all on `PATH`. Without them the cases skip, unless `AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1`. CI installs none of them, so the cases skip there. Each case first checks that its base fails.

```bash
uv venv .venv-726 && uv pip install -p .venv-726/bin/python dbt-core dbt-duckdb "apache-airflow>=3.0,<3.2" pytest ruff
git clone --depth 1 https://github.com/dbt-labs/jaffle_shop_duckdb /tmp/jaffle
PATH=$PWD/.venv-726/bin:$PATH AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1 AEGIS_EVAL_DBT_REPO=/tmp/jaffle \
  cargo test -p aegis-gate --test data_pipeline_eval -- --nocapture --test-threads=1
```

Each gate run prints a `| case | variant | pass/FAIL | failed steps | test ms | total ms |` row. Results: [docs/measurements/2026-12-05-data-pipeline-research.md](../../docs/measurements/2026-12-05-data-pipeline-research.md).
