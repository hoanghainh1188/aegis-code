# Upgrade lane cases (#735)

The live-model check that [ADR 0020](../../docs/adr/0020-upgrade-lane-and-cross-repo-campaigns.md) asks for before the `upgrade` lane is built: does the agent finish the "semantic tail" of an upgrade once the platform's deterministic pre-pass has run, within the call cap ([ADR 0014](../../docs/adr/0014-per-language-call-cap.md)) and the thresholds of [ADR 0005](../../docs/adr/0005-kpi-thresholds-after-phase-1.md) (≥ 35 % accepted, ≤ $4/PR, 0 regressions)?

Every case but `rest-02` runs as an upgrade job (#753, #754): its base is the project before the upgrade, and the platform runs the case's approved recipe on it, then the gate holds the patch to the build files the recipe wrote. The recipes are in [`config/upgrade-java.toml`](../../config/upgrade-java.toml) and [`config/upgrade-money.toml`](../../config/upgrade-money.toml): the platform's own bumps (`maven-parent`, `maven-property`, `cargo-major`), then a script for what they do not cover (the coordinates that moved, the Jakarta package rename). Each gives the same files as the branch's pre-pass commit. `rest-02`, the control, simulates the pre-pass: its base commit already holds it, and the agent works it through the bug-fix lane. [`scripts/eval/upgrade_repos.py`](../../scripts/eval/upgrade_repos.py) builds every case as a branch `case/<id>`: the project before the upgrade, then the pre-pass, then the reference migration (the fix). Fixed author and date, so the hashes in [`issues/`](issues) do not change.

| Case | Repo | Pre-pass (recipe) | Tail the agent must do (reference fix) |
| --- | --- | --- | --- |
| `pc-01-boot3-jakarta` | [Spring PetClinic](https://github.com/spring-projects/spring-petclinic) `9ecdc11` → `1315cf6` | the recipe `petclinic-boot3-pom`: `pom.xml` parent 2.7.3 → 3.0.13 and Java 17 (bumps), the coordinates that moved (script) | `javax.*` → `jakarta.*` in 14 files, a validator test |
| `rest-01-boot3-tail` | [spring-petclinic-rest](https://github.com/spring-petclinic/spring-petclinic-rest) `b3c928e^` → `b3c928e` | the recipe `petclinic-rest-boot3`: `pom.xml` to Boot 3.0.2 (parent, springdoc, OpenAPI generator), and the Jakarta package rename (as OpenRewrite) | Spring Security 6 config, Hibernate 6 HQL, 14 files |
| `rest-02-boot3-full` | the same | in the base commit: `pom.xml` only | The whole migration, 35 files |
| `money-01-cart` | `tests/fixtures/upgrade-money`, `svc-cart` | the recipe `shared-money-2`: `cargo add shared-money@2.0` from the vendored releases, `Cargo.toml` and `Cargo.lock` bumped | Rate in basis points, `Money`, `Result` |
| `money-02-invoice` | `svc-invoice` | the same | the same, per region |
| `money-03-refund` | `svc-refund` | the same | the same, `TaxError` mapped to the service's errors |

`rest-02` is the control: without the rename, is the whole migration within the cap? `shared-money` is the case 3 of the [#724 report](../../docs/measurements/2026-12-05-upgrade-lane-research.md); the trap is the rate, a percent in v1 and basis points in v2, which compiles either way and only the tests catch.

The hidden check puts back every test file of the fix commit, then runs all the tests (`mvn -o test`, `cargo test`). The PetClinic projects are public and probably in the model's training data.

## Execution

Needs Java 17+ and Maven (the Boot 3.0 dependencies are fetched once by the gate's fetch step), and Rust. The configs ([`config/upgrade-java.toml`](../../config/upgrade-java.toml), [`config/upgrade-money.toml`](../../config/upgrade-money.toml)) run the gate on the machine (`sandbox = false`) and select every issue of their language, so pass `--only`.

```bash
cargo build --release -p aegis-cli -p aegis-aci
export PATH=$PWD/.workspace/tools/cbm:$PATH
python3 scripts/eval/upgrade_repos.py --verify   # clones the upstream repos into .workspace/upstream
# Dry run, no model: every case passes the gate and the hidden check.
target/release/aegis-local eval --config config/upgrade-java.toml --set eval/upgrade/issues --replay --no-pr \
  --only pc-01-boot3-jakarta --only rest-01-boot3-tail --only rest-02-boot3-full
target/release/aegis-local eval --config config/upgrade-money.toml --set eval/upgrade/issues --replay --no-pr \
  --only money-01-cart --only money-02-invoice --only money-03-refund
# With the model: the same commands without --replay (needs ANTHROPIC_API_KEY).
```
