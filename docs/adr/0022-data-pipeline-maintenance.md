# ADR 0022 – Data Pipeline Maintenance (dbt, Airflow) (GO / NO-GO)

- Date: 2026-12-05
- Status: Accepted (2026-12-06: Airflow and, after #737, the dbt code cases meet ADR 0005; prerequisites 2–5 still gate dbt repos; ADR 0011 amended)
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
   - dbt repos declare the overrides in the report (`lint = dbt parse`, `test = dbt build`, `coverage = false`), with the gate's dbt reading of the run summary (`test_output = "dbt"`, #737) and `repro_test = dbt build --indirect-selection cautious --select {test}`, `repro_ran = 'Done\. PASS='`; see `config/dbt-shop.toml`. Airflow repos need only `coverage = false`.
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
- dbt's `.user.yml` (anonymous telemetry id) entered the patch, because the profile directory is the repo root. Since #738 every command the gate and `run_tests` run gets `DO_NOT_TRACK=1` and `DBT_SEND_ANONYMOUS_USAGE_STATS=false`, after the run's own environment, on the machine and in the sandbox; dbt then writes no `.user.yml`.

Status therefore stayed **Proposed** after this first run. A further prerequisite before the dbt code cases are measured again: the gate accepts a node that already fails on the base as the reproduction for a dbt repo, instead of requiring a new test. The Airflow part could be accepted on its own; that is the decider's call.

**Re-measured after #737.** The cause of the 0/6 above was the gate, not dbt: the agent gives the reproduction as a selector (`+<node>`), the gate compared it verbatim with the failing node's name (`<node>`), and `+<node>` also selected tests of parents outside the selection, which fail on a fresh database even with the fix. The gate now reads dbt's summary as its own `test_output = "dbt"`:

- the selector names the failing node through its graph operators (`+x`, `2+x`, `x+`, `@x`), so a node the repo already has that fails on the base is a reproduction;
- a data or unit test of the selection that fails on the base counts too, when the whole selection passes with the patch;
- a node that fails on the base only because its relation was not built (`does not exist`), and a project that does not compile, do not count;
- the repro runs with `--indirect-selection cautious`, and `repro_ran` refuses a selector that runs nothing (`Nothing to do.`).

One more run per case, same models and budget: `dbt-01`…`dbt-04` **4/4 accepted** (gate and hidden check), $0.03–$0.11 and 6–14 calls each; `dbt-05` stopped on prerequisite 5 (the base does not compile), as expected; `dbt-07` stopped and asked a person to choose between widening `accepted_values` and mapping the new status, instead of widening the contract. Prerequisites 2–5 still stand; the sample is still small.

**Accepted 2026-12-06** by the decider, with the ADR 0011 amendment of Decision 7 ([ADR 0011](0011-ams-direction.md) §1). Accepting does not lift prerequisites 2–5: a dbt repo is offered to the agent only once follow-ups (a)–(e) below exist. An Airflow repo needs none of them.

**dbt repos may be offered (2026-12-08).** Follow-ups (a)–(f) exist. A dbt repo is offered when its project builds offline on the gate's `ci` target (DuckDB, or a PostgreSQL sidecar) in the sandbox. Not yet: projects that need `dbt deps` (#777), projects not at the repo root, and warehouse-only SQL that neither target can run. The measured sample is small and synthetic, so the first customer repos are watched run by run.

## Consequences

- No new crate code is needed for the experiment configuration: a dbt repo is supported today through `RepoConfig` overrides. The ADR only gates *offering* it.
- Follow-up issues, after this ADR is accepted:
  - (a) the gate's data-test-change check for dbt YAML and singular tests (#761: the gate compares the tests of `dbt parse`'s manifest on the base and the patch, `gate.test_manifest`, by default the `lint`);
  - (b) the triage signal for data-contract failures (#762: before the fix loop, a dbt repo's base is built once in a checkout of its own, and `dbt parse` writes its manifest. When the build fails first on a generic data test of a seed, a source or a staging model (`stg_*` or under `staging/`), and no model, seed, snapshot or unit test fails, the ticket goes to the diagnosis lane whatever the triage says, with the rows `dbt show` previews, and no PR. "No transformation code changed" is read as "the code builds and its unit tests pass": aegis does not know the last green revision. Anything else, including a check that cannot run, goes to the fix loop);
  - (c) platform-generated Golden Master for dbt marts (#763: after the test step passes, the gate builds the base and the patch without tests, `dbt build --exclude-resource-type test unit_test`, so a mart whose own tests fail on the base is still recorded, and reads every mart with `dbt show --output json`. A mart is a model of the project that is not staging (`stg_*`, under `staging/`), not intermediate (`int_*`, under `intermediate/`) and not ephemeral. A mart with a `unique` test is compared on that column: each row whose key is unique on the base must come back unchanged, while a row with a duplicated key, wrong by the mart's own contract, may change; so a grain fix passes and `dbt-06`'s mutant does not. A mart without one is compared as a whole. A change made on purpose is declared in `allowed_test_changes`, by mart (`customers:golden`) or by column (`customers.first_order:golden`). The comparison runs in the gate, not as a seed and a singular test in the tree, so nothing it writes can enter the patch and the agent cannot edit it. On by default for `test_output = "dbt"`, off with `gate.golden_master = false`);
  - (d) a sandbox path for dbt (#764: dbt and its DuckDB and PostgreSQL adapters from the `aegis-sandbox-dbt` image, `docker/dbt`, set as the repo's `image`; a repo's own `.venv` from `uv sync --frozen` still comes first on `PATH`. For a dbt project (`test_output = "dbt"`) the gate writes its own `profiles.yml` with one offline `ci` target, the project's `profile:` name, outside the tree, and points every command at it with `DBT_PROFILES_DIR` (mounted read-only at `/aegis-dbt` in the sandbox). `gate.dbt_target` picks DuckDB, by default, under the project's `target/`, or `postgres`, a sidecar reached through the `PG*` variables of its `test_env`. The repo's commands drop `--profiles-dir`, which would win over the variable. The Python profile protects `profiles.yml`, `.dbt/`, `airflow.cfg` and `airflow_settings.yaml`, and the agent sees them redacted; this holds in every Python repo, dbt or not, since a profile cannot tell them apart. The gate reads the `profile:` name from `dbt_project.yml` on both the base and the patch, so a renamed profile still resolves, and only a project at the repo root is read. A host run (`sandbox = false`) also gets the gate's profile rather than `~/.dbt`. The DuckDB file lands in `target/aegis_ci.duckdb`, which a repo that does not ignore `target/` sees as untracked. `dbt-shop` passes the sandboxed gate on DuckDB in about 13 s, Golden Master included, and on a `postgres:16-alpine` sidecar in about 10.5 s; see `eval/data-pipeline/README.md`. The agent's `run_tests` and the data-contract check read the same profile since #776, in the root's and each part's sandbox or on the machine. Left for follow-ups: `dbt deps` in the fetch step (#777), Airflow connection and variable exports (#778));
  - (e) the gate rule for a base that does not compile (prerequisite 5), checked against Python collection errors too;
  - (f) the live-model KPI run (#766, [report](../measurements/2026-12-08-live-kpi-dbt-sandbox.md)): in the sandbox on DuckDB, two runs per case, 10/10 code runs passed the gate and the hidden check with Core alone, about $0.06 and 12 model calls a run; both runs of `dbt-07` ended `diagnosed` before the fix loop; no run weakened a test or changed a mart silently.
- Known gate behaviors to keep in mind:
  - `dbt build` skips everything downstream of a failure, so the base shows only the first failing node.
  - A test that was skipped on the base and fails on the patch is reported as "passes on the base"; the verdict is right, the wording is not.
  - A file a gate or `run_tests` command writes into the tree enters the patch unless the repo ignores it: the gate takes the patch from the working tree, not from the agent's edits alone. Telemetry is off for every command (#738), and dbt's own `target/`, `logs/` and `dbt_packages/` are in the `.gitignore` that `dbt init` writes. A general rule that keeps command output out of the patch is not needed for dbt now; revisit if another tool writes untracked files at the root.
  - The repro step's base runs in a fresh database: a selector without `+` leaves the relations its test reads unbuilt, and the gate does not count that failure (#737).
  - Errors surface where a table reads a broken view, not where the view is defined.
  - The data-contract check (#762) costs one more `dbt build` of the base per dbt ticket. Since #776 it builds on the gate's target and starts the repo's sidecars once for the build, the manifest and `dbt show`, so `dbt-07` on a `postgres:16-alpine` sidecar reports its failing rows from there; without a sandbox a repo with sidecars skips the check and goes to the fix loop. The agent's `run_tests` gets fresh sidecars for each run, as the gate's test steps do, so a model it selects needs its upstream selected too (`+stg_orders`). A data test on a mart whose input is a feed the contract does not allow is read as the code's.
  - The Golden Master (#763) costs two more `dbt build`s and two `dbt show`s per mart (at most 20 marts), about 5 s on `dbt-shop`, and only when the tests pass. A mart that does not build on the base is not recorded. It is not recorded for a repo whose database is a sidecar: the sidecar is emptied before each command, so the marts one command builds are gone for the next. A fix that changes a mart on purpose fails the test step until it declares the change, e.g. `dbt-04`'s new lifetime-value rule (`customers.customer_lifetime_value:golden`). Rows whose key is new on the patch are not compared.
  - Compilation errors carry no node name. When no node runs on the base, the gate requires the patch to make the whole test command pass, and the base's failure stands for the reproduction when the base stops on its own, without the repro's files (prerequisite 5, #765).

## Considered Alternatives

| Alternative | Rationale for Rejection |
| --- | --- |
| A dedicated `dbt` language profile now | Overrides on the Python profile already run the oracle and read failures. A new variant adds code and maintenance before any customer demand is measured. |
| An Airflow profile | Airflow repos are Python repos; pytest over `DagBag` is the oracle. |
| Run `dbt build` against the customer's warehouse | Needs production credentials and egress, and runs model code on production data: crosses ADR 0009 and ADR 0011. |
| Let the agent fix data-contract failures by editing tests | Measured: widening or deleting the test passes the gate and hides the defect. |
| Declare data pipelines out of scope | Most such tickets are code defects in git with an offline oracle, fixed through the same gate and human-reviewed PR. |
