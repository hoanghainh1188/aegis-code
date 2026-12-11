# Upgrade lane cases (#735)

The live-model check that [ADR 0020](../../docs/adr/0020-upgrade-lane-and-cross-repo-campaigns.md) asks for before the `upgrade` lane is built: does the agent finish the "semantic tail" of an upgrade once the platform's deterministic pre-pass has run, within the call cap ([ADR 0014](../../docs/adr/0014-per-language-call-cap.md)) and the thresholds of [ADR 0005](../../docs/adr/0005-kpi-thresholds-after-phase-1.md) (≥ 35 % accepted, ≤ $4/PR, 0 regressions)?

The pre-pass is simulated in every case but `pc-01`: the case's base commit already holds it, and the agent works the case through the bug-fix lane. `pc-01` runs as an upgrade job (#753): its base is the project before the upgrade, and the platform runs the approved recipe `petclinic-boot3-pom` of [`config/upgrade-java.toml`](../../config/upgrade-java.toml) on it (a script that edits `pom.xml`, giving the same file as the branch's pre-pass commit); the gate then holds the patch to that `pom.xml`. [`scripts/eval/upgrade_repos.py`](../../scripts/eval/upgrade_repos.py) builds every case as a branch `case/<id>`: the project before the upgrade, then the pre-pass (the base), then the reference migration (the fix). Fixed author and date, so the hashes in [`issues/`](issues) do not change.

| Case | Repo | Pre-pass in the base | Tail the agent must do (reference fix) |
| --- | --- | --- | --- |
| `pc-01-boot3-jakarta` | [Spring PetClinic](https://github.com/spring-projects/spring-petclinic) `9ecdc11` → `1315cf6` | none: the recipe `petclinic-boot3-pom` runs it (`pom.xml`: parent 2.7.3 → 3.0.13, Java 17) | `javax.*` → `jakarta.*` in 14 files, a validator test |
| `rest-01-boot3-tail` | [spring-petclinic-rest](https://github.com/spring-petclinic/spring-petclinic-rest) `b3c928e^` → `b3c928e` | `pom.xml` to Boot 3.0, and the Jakarta package rename (as OpenRewrite) | Spring Security 6 config, Hibernate 6 HQL, 14 files |
| `rest-02-boot3-full` | the same | `pom.xml` only | The whole migration, 35 files |
| `money-01-cart` | `tests/fixtures/upgrade-money`, `svc-cart` | `shared-money` 2.0 vendored, `Cargo.toml` and `Cargo.lock` bumped | Rate in basis points, `Money`, `Result` |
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
