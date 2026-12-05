# ADR 0022 – Data Pipeline Maintenance (dbt, Airflow) (GO / NO-GO)

- Date: 2026-12-05
- Status: Proposed
- Decider: @Nguyen Han Hoang Hai
- Issue: #726 (related: #454, #451, #452)
- Related: [ADR 0004](0004-multi-language-profiles.md), [ADR 0005](0005-kpi-thresholds-after-phase-1.md), [ADR 0009](0009-prompt-injection-threat-model.md), [ADR 0011](0011-ams-direction.md), [ADR 0012](0012-triage-and-diagnostic-lane.md), [ADR 0013](0013-ephemeral-database-sidecars.md)
- Measurement Report: [2026-12-05-data-pipeline-research.md](../measurements/2026-12-05-data-pipeline-research.md)
- Live Measurement: [2026-12-05-live-kpi-data-pipeline.md](../measurements/2026-12-05-live-kpi-data-pipeline.md) (#735)

## Context

AMS contracts increasingly cover data platforms whose logic is code in git: dbt models (SQL + Jinja + YAML) and Airflow DAGs (Python). Typical tickets are a dbt model broken by an upstream schema change, a failing dbt data test or unit test, and a DAG that no longer imports after an Airflow upgrade. [ADR 0011](0011-ams-direction.md) keeps "data fixes" out of aegis; it means correcting records in production. Issue #726 asks whether aegis can maintain the *transformation code* instead, which oracle verifies it, whether the existing language profiles fit, and where the boundary with ADR 0011 lies.

Deterministic experiments ([report](../measurements/2026-12-05-data-pipeline-research.md); live model calls were unavailable, HTTP 401) ran the real gate (`run_gate`) on a purpose-built dbt warehouse (`tests/fixtures/dbt-shop`, DuckDB), on dbt Labs' public `jaffle_shop_duckdb`, and on an Airflow 3 DAG repo (`tests/fixtures/airflow-dags`):

- **The Python profile fits with repo overrides; no new `Language` is needed.** `dbt parse` as `lint`, `dbt build` as `test`, and the existing `test_failure` regex reading dbt's `[ERROR]: in <kind> <name> (<path>)` summary let the gate compare failing dbt nodes between base and patch. An Airflow repo is an ordinary Python repo: ruff plus a pytest `DagBag` import check.
- **8/8 seeded defects turn the base red; 8/8 correct fixes pass the full gate** (about 5.6 s per dbt gate, mostly dbt start-up; about 2.5 s for Airflow 3.4).
- **The gate cannot see a weakened data test.** dbt generic tests live in YAML and their names are derived from their arguments: widening `accepted_values` or deleting the test both pass the gate. Neither path is recognized as a test change.
- **Silent value regressions in marts pass** unless a Golden Master test exists (`dbt-06`, `jaffle-03`); with one, the gate blocks and names the node.
- **A project that does not compile defeats the gate.** A compilation error names no dbt node, so a patch that leaves it broken fails exactly like the base and passes (`dbt-05`). A repro test cannot help: no node runs on the base, so the gate refuses any repro.
- **Some red builds are source-data problems, not code defects** (`dbt-07`: a new status value the contract does not allow). The only patch that makes them green is weakening the test.
- A PostgreSQL sidecar (`postgres:16-alpine`, ready in ~1.1 s, `dbt build` ~3.9 s) works as well as in-process DuckDB for projects written in PostgreSQL SQL.

## Decision

1. **CONDITIONAL GO for dbt and Airflow repositories as repo configuration on the Python profile.**
   - dbt repos declare the overrides in the report (`lint = dbt parse`, `test = dbt build`, `test_output = "pytest"` + `test_failure` for dbt's summary, `repro_test = dbt build --select {test}`, `coverage = false`). Airflow repos need only `coverage = false`.
   - **No `dbt` profile or `Language` variant now.** It would add only marker detection (`dbt_project.yml`), default commands and a conventions prompt. Revisit when the pilot (#158) or customers bring dbt repos at volume.
   - Conditional on a live-model measurement under [ADR 0005](0005-kpi-thresholds-after-phase-1.md) (≥ 35 % accepted, ≤ $4/PR, 0 regressions) on the report's code cases, and on prerequisites 2–5 below.

2. **Prerequisite: treat dbt data tests as tests.** Before an agent may edit a dbt repo, the gate must flag any patch that removes a generic data test or changes its arguments (`data_tests:` / `tests:` under `models`, `sources`, `seeds`, `snapshots` in YAML), or edits a singular test under the project's `test-paths`, as a test change that must be declared (`allowed_test_changes`). Otherwise the cheapest green patch hides the defect.

3. **Prerequisite: data-contract failures go to diagnosis, not to a PR.** When the first failing node is a generic data test on a seed, source or staging model and no transformation code changed, the ticket is routed to the diagnosis lane ([ADR 0012](0012-triage-and-diagnostic-lane.md)) with the failing values, for the data or contract owner. aegis does not widen a contract on its own.

4. **Prerequisite: Golden Master for marts.** For repos whose data tests check constraints only, the platform records the marts' outputs on the base revision as a seed plus a singular test, as in [ADR 0013 §5](0013-ephemeral-database-sidecars.md). Changing those outputs on purpose is a declared reference change.

5. **Prerequisite: a base that does not compile must compile on the patch.** When `dbt parse` fails on the base, the gate requires the patch to parse and `dbt build` to exit 0; comparing failing nodes is meaningless when there are none. Until then, compilation-error tickets go to diagnosis.

6. **Oracle and scope.**
   - The gate runs `dbt build` only on an offline CI target: in-process DuckDB, or a PostgreSQL/MySQL sidecar under [ADR 0013](0013-ephemeral-database-sidecars.md), on seeds or sample data in the repository.
   - Projects that can only run against a cloud warehouse (Snowflake, BigQuery, Redshift) without an offline target are **out of scope**: verifying them would need production credentials and network egress ([ADR 0009](0009-prompt-injection-threat-model.md)). Repos whose CI dialect differs from production should use cross-database macros; otherwise a fix can pass CI and fail in production.
   - dbt and its adapter come from the repo's lockfile through the profile's `fetch` (`uv sync --frozen`), or from an image the deployment provides. `dbt deps` runs in the fetch step, with its hosts added to `fetch_hosts`, never in the `--network none` test step.
   - **Protected files ([ADR 0009](0009-prompt-injection-threat-model.md)):** `profiles.yml` and `.dbt/` may hold warehouse credentials, and Airflow's `airflow.cfg`, `airflow_settings.yaml` and connection/variable exports may hold connection secrets. They are `protected` and redacted, as `*.tfvars` are in [ADR 0021](0021-iac-maintenance-profile.md). The gate supplies its own offline `profiles.yml` for the CI target; the agent never edits it.
   - Airflow DAG checks use `DagBag(...).dags`/`import_errors` in pytest. Not `airflow dags test`, which needs a metadata DB and runs tasks.

7. **Boundary with ADR 0011.** aegis changes transformation code in git (SQL, Jinja, YAML, DAG Python) and runs it only on sample data inside the sandbox. aegis never connects to a production warehouse, never runs `dbt run`, backfills or DAGs against real data, never edits records, and never changes source data or data contracts on behalf of their owners. "Data fixes" in ADR 0011 stay outside aegis. Promoting this ADR to `Accepted` amends ADR 0011 to name dbt/Airflow transformation code as in scope under these rules.

## Live Measurement (#735)

The live-model run that Decision 1 is conditional on ([report](../measurements/2026-12-05-live-kpi-data-pipeline.md); 8 cases, 11 runs, $2.77 in all) does not yet support promoting this ADR as a whole:

- **Airflow meets ADR 0005:** 4/4 runs accepted, about $0.03 and 5 model calls each, Core only. The two cases are documented Airflow 3 migrations, so this shows the path from ticket to PR works; it is not yet an acceptance rate on real Airflow tickets.
- **dbt code cases: 0/6, blocked by the gate's `repro_test` step, not by the fixes.** The gate asks for a new test that fails on the base and passes on the patch, run alone with `dbt build --select <test>`. dbt makes this impossible in the cases measured: an existing unit test already fails for the bug and dbt then skips the model's other tests; a runtime cast error makes every test `ERROR`, not `FAIL`; a project that does not compile fails every selection (prerequisite 5). Where the agent reported a fix, it matched the reference, but no run reached the hidden check.
- **The data case passed the gate with a weakened contract.** In `dbt-07` the agent added the new status to `accepted_values`, with a "repro" test checking that very list, and triage called it `code_bug` (0.6). Only the eval's hidden check caught it. This confirms prerequisites 2 and 3 before any dbt repo is offered.
- dbt's `.user.yml` (anonymous telemetry id) entered the patch, because the profile directory is the repo root.

Status therefore stays **Proposed**. A further prerequisite before the dbt code cases are measured again: the gate accepts a node that already fails on the base as the reproduction for a dbt repo, instead of requiring a new test. The Airflow part could be accepted on its own; that is the decider's call.

## Consequences

- No new crate code is needed for the experiment configuration: a dbt repo is supported today through `RepoConfig` overrides. The ADR only gates *offering* it.
- Follow-up issues, after this ADR is accepted:
  - (a) the gate's data-test-change check for dbt YAML and singular tests;
  - (b) the triage signal for data-contract failures;
  - (c) platform-generated Golden Master seeds for dbt marts;
  - (d) a sandbox path for dbt (lockfile fetch, or an image), measured in a container with a sidecar;
  - (e) the gate rule for a base that does not compile (prerequisite 5), checked against Python collection errors too;
  - (f) the live-model KPI run.
- Known gate behaviors to keep in mind:
  - `dbt build` skips everything downstream of a failure, so the base shows only the first failing node.
  - A test that was skipped on the base and fails on the patch is reported as "passes on the base"; the verdict is right, the wording is not.
  - Errors surface where a table reads a broken view, not where the view is defined.
  - Compilation errors carry no node name; the gate then compares exit codes only, and refuses any repro test (prerequisite 5).

## Considered Alternatives

| Alternative | Rationale for Rejection |
| --- | --- |
| A dedicated `dbt` language profile now | Overrides on the Python profile already run the oracle and read failures. A new variant adds code and maintenance before any customer demand is measured. |
| An Airflow profile | Airflow repos are Python repos; pytest over `DagBag` is the oracle. |
| Run `dbt build` against the customer's warehouse | Needs production credentials and egress, and runs model code on production data: crosses ADR 0009 and ADR 0011. |
| Let the agent fix data-contract failures by editing tests | Measured: widening or deleting the test passes the gate and hides the defect. |
| Declare data pipelines out of scope | Most such tickets are code defects in git with an offline oracle, fixed through the same gate and human-reviewed PR. |
