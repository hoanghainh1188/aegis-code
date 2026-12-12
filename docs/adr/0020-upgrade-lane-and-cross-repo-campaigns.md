# ADR 0020 – Upgrade Lane and Cross-Repo Maintenance Campaigns (GO / NO-GO)

- Date: 2026-12-05
- Status: Accepted (2026-12-06: the live measurement of #735 meets the entry gate of Decision 4; ADR 0011 amended)
- Decider: @Nguyen Han Hoang Hai
- Issue: #724 (related: #705, #707, #455, #702, #454)
- Related: [Proposal §1](../design/00-proposal.md), [ADR 0005](0005-kpi-thresholds-after-phase-1.md), [ADR 0009](0009-prompt-injection-threat-model.md), [ADR 0011](0011-ams-direction.md), [ADR 0014](0014-per-language-call-cap.md), [ADR 0015](0015-cve-remediation-lane.md)
- Measurement Report: [2026-12-05-upgrade-lane-research.md](../measurements/2026-12-05-upgrade-lane-research.md)
- Live Measurement: [2026-12-05-live-kpi-upgrade.md](../measurements/2026-12-05-live-kpi-upgrade.md) (#735)

## Context

Enterprise AMS contracts frequently include mandatory framework/runtime upgrades (Java 8→21, Spring Boot 2→3, .NET Framework→.NET 8, Python/Node LTS, annual Android `targetSdk` deadlines) and organization-wide rollouts when an internal shared library introduces a breaking interface change across multiple repositories.

`aegis-code` already provides several building blocks: EOL alerting (#707), the controlled CVE remediation lane (#455, [ADR 0015](0015-cve-remediation-lane.md)), scheduled deprecation batches (#705), stacked PRs (#702), and ephemeral database sidecars with Golden Master characterization testing (#454). Issue #724 evaluated whether these pieces can be composed into a dedicated `upgrade` lane, where the current lanes fail, how `aegis` relates to deterministic upgrade tools, and how this interacts with the scope boundary in Proposal §1 ("no cross-service architectural refactoring") and [ADR 0011](0011-ams-direction.md).

Deterministic experiments across three representative cases ([report](../measurements/2026-12-05-upgrade-lane-research.md)) showed:
- **0/4 cases can run directly through existing lanes**:
  - `profiles/java.toml` uses `mvn versions:use-dep-version`, which silently ignores `<parent>` POM bumps such as `spring-boot-starter-parent`.
  - `profiles/rust.toml` uses `cargo update --package <p> --precise <v>`, which cannot cross major semver boundaries in `Cargo.toml`, and `rust-toolchain.toml` is `protected`.
  - `profiles/java.toml` and `profiles/kotlin.toml` mark `build.gradle*` and `gradle.properties` as `protected`, blocking Android `targetSdk` bumps in every existing lane.
  - Bug-fix mode blocks manifest/lockfile changes (`DependencyPolicy::Locked`), and `aegis-server` has no cross-repo ordering or campaign state.
- **4/4 cases pass the full offline gate once the manifest/mechanical bump is applied first** (Java Jakarta EE 10 migration: `1,819 ms`; 3 Rust consumer repos adapting to a breaking internal library v2 API: `794–1,241 ms` each, `1–2` files changed per repo).

## Decision

1. **CONDITIONAL GO for a dedicated `upgrade` lane** — subject to live LLM cost/acceptance validation against [ADR 0005](0005-kpi-thresholds-after-phase-1.md) ($\ge 35\%$ acceptance, $\le \$4$/PR, 0 regressions) once live API credentials / pilot data (#158) are available.
   - **NO-GO on replacing deterministic tools.** `aegis` will **not** replace OpenRewrite, .NET Upgrade Assistant, or AST codemods for bulk mechanical rewrites.
   - **GO on a hybrid 2-stage pipeline (Deterministic Pre-Pass → Agent Semantic Tail → Six-Step Gate):**
     1. *Platform-owned pre-pass:* Before the agent starts, the platform runs a human-approved deterministic recipe (manifest/parent/toolchain bump and/or OpenRewrite/codemod) inside the sandbox. The agent itself remains barred from editing `protected` files ([ADR 0009](0009-prompt-injection-threat-model.md)).
     2. *Agent semantic tail:* The agent receives the resulting compiler/test failures and adapts remaining semantic breaking changes (error handling, type wrappers, security config, test updates) within the profile's call cap ([ADR 0014](0014-per-language-call-cap.md)), verified by the six-step gate.
     3. *Delivery:* One PR per repository (or `stacked_prs` #702 when a large single-repo upgrade is split by module).

2. **Scope boundary with Proposal §1 and ADR 0011 (Amendment required upon acceptance):**
   - **In scope for `upgrade` lane:** Bounded runtime/framework upgrades and consumer adaptation to a known internal library interface change, where every repository still goes through git → six-step gate → human-reviewed PR, and `aegis` never merges or deploys.
   - **Explicitly OUT of scope (Proposal §1 preserved):** Cross-service architectural refactoring (splitting/merging services, redesigning network protocols or data ownership, coordinated runtime cutovers).
   - **Relationship to ADR 0011:** Promoting this ADR from `Proposed` to `Accepted` will amend [ADR 0011](0011-ams-direction.md) Decision 1/2 to recognize `upgrade` as a separate, human-approved campaign mode alongside `cve-remediation` (never weakening `DependencyPolicy::Locked` or `protected` rules in bug-fix or review-round jobs).

3. **Multi-repo coordination (`UpgradeCampaign`):**
   - Cross-repo rollouts (e.g., internal library v1 → v2 across $\ge 3$ consumers) are modeled in `aegis-server` as an ordered campaign: the library repo PR is merged/published by humans first, after which the server fans out independent consumer jobs (each with its own worktree, gate, and PR) under a shared contract budget ceiling.

4. **Entry gate before implementation:**
   - Do not implement `UpgradeCampaign` or `DependencyPolicy::UpgradeMajor` until live-model measurements on at least two real medium-sized upgrades (e.g., Spring Boot 2.7→3.x with OpenRewrite pre-pass + a 3-repo library rollout) confirm cost $\le \$4$/PR and acceptance $\ge 35\%$ under ADR 0005.
   - **Met** by the live measurement below (#735).

## Live Measurement (#735)

The live-model run that Decision 4 asks for ([report](../measurements/2026-12-05-live-kpi-upgrade.md); 6 cases, 12 runs, $3.75 in all) meets the entry gate. The pre-pass was simulated: each case's base commit already held the bump, and the agent worked the semantic tail through the existing bug-fix lane.

- **Spring Boot 2.7 → 3.0** on Spring PetClinic and spring-petclinic-rest (3 cases): **6/6 accepted** (gate and hidden tests), $0.57 per run on average, $0.93 at most, at most 29 model calls against Java's cap of 40.
- **`shared-money` 1.4 → 2.0 across 3 consumers** (case 3 of the #724 report): **6/6 accepted**, $0.05 per run, Core only, at most 8 calls. Every run converted the rate from percent to basis points, the change only the tests catch.
- **0 regressions**: no run broke an existing test, and none touched `pom.xml`, `Cargo.toml`, `Cargo.lock` or `vendor/`.
- Prompt cache read ratio 88 % (Java) and 82 % (Rust), above ADR 0005's 70 %. Escalation to Expert: 4/6 Java runs (3 of them after the gate refused a reproduction test), 0/6 Rust runs. Both are the baseline to measure again once follow-up (d) exists.

What it adds to the design:
- **The pre-pass pays, and is required beyond small repos.** With the Jakarta package rename in the pre-pass (`rest-01`), the agent needed 21–24 calls and about 43 % less money than without it (`rest-02`, 28–29 calls, 72 % of the cap, a 35-file diff that may exceed the 15-minute review threshold).
- **The bug-fix lane's reproduction step does not fit an upgrade.** After the bump the base does not compile, so no test can fail there on its own and the gate refuses every reproduction test. In 5/6 Java runs the agent offered one first, was refused, and passed without it, at the cost of an extra gate round (3 of those runs escalated to Expert); the test stayed in the patch although it never reproduced anything. The `upgrade` lane needs its own test mode (follow-up (d)).
- **The repo's tests do not reach every change.** petclinic-rest's tests run with security disabled, so the rewritten `SecurityFilterChain` configuration is not exercised by any test (follow-up (e)).

The sample is small, both Spring repos and their migration commits are public (likely in the model's training data), and `shared-money` is a purpose-built fixture. The figures support promoting this ADR. **Accepted 2026-12-06** by the decider, together with the ADR 0011 amendment of Decision 2 ([ADR 0011](0011-ams-direction.md) §1, §6). The follow-ups (a)–(e) below are the implementation issues.

## Consequences

- Preserves all [ADR 0009](0009-prompt-injection-threat-model.md) security boundaries: agents never gain write access to `build.gradle*`, `rust-toolchain.toml`, or arbitrary manifests; only platform-executed, human-approved pre-pass recipes touch them (consistent with `approve_major` in #707).
- Keeps LLM token cost and diff size bounded by delegating bulk mechanical renames to deterministic tools (OpenRewrite/codemods) and reserving model turns for semantic compilation/test fixes.
- Requires follow-up implementation issues (after live KPI validation) for: (a) platform-owned pre-pass recipes & `DependencyPolicy::UpgradeMajor` (landed in #753: `[[repo.upgrade_recipes]]`, the job's ledger records each run; started from the server from an approved EOL proposal in #809, and from a tracker label `aegis-upgrade:<recipe>` in #815), (b) Maven `<parent>` / Cargo major bump support (landed in #754: a recipe's `bumps`, `maven-parent`, `maven-property` and `cargo-major`, made by the platform before its command), (c) `UpgradeCampaign` multi-repo fan-out in `aegis-server` (landed in #757: `upgrade_campaigns`, the library's job first, consumers' jobs queued once a person says the merged release is published, under a ceiling that covers every job at its cap; `/api/v1/campaigns` and the `/campaigns` page), (d) an upgrade test mode in the gate (#735; landed in #755: `TestMode::Upgrade`, the whole test command must pass, and the `test` step refuses a patch that deletes a test file of the base or leaves one with fewer tests or assertions or more skip markers, counted line by line outside comments and imports), and (e) flagging what no test reaches (#735; landed in #756: an `upgrade` job's PR lists the changed source files no test runs, from the per-line LCOV, Cobertura or JaCoCo report of the gate's coverage step, or says it cannot tell without one).
- **(d) Upgrade test mode.** The base's build or test failure that the pre-pass caused stands for the reproduction; no reproduction test has to fail on the base. In exchange the patch must compile and the **whole** test suite must exit `0`: comparing the sets of failing tests is not enough when the base ran none (the same false-green ADR 0022 prerequisite 5 guards against). Tests the agent adds are regression tests that must pass on the patch. Existing test files may be changed only to follow the upgrade (imports, renamed APIs, as `ValidatorTests` in the PetClinic case): the gate must still refuse a patch that removes a test or an assertion, or weakens one; the alternative is for the pre-pass recipe to cover `src/test` as well.
- **(e) Untested changes.** An upgrade rewrites code the repo's tests may not run (security and other configuration switched off in tests). The PR must list the changed files no test reaches, from the gate's coverage step, which the pilot (#158) must run with `coverage` on and `sandbox = true`.

## Considered Alternatives

| Alternative | Rationale for Rejection |
| --- | --- |
| Reuse the CVE lane (#455) directly for major upgrades | CVE lane is intentionally constrained to single-package lockfile bumps (`versions:use-dep-version`, `cargo update --precise`) and blocks `protected` files and major semver shifts; widening it would weaken ADR 0015's safety guarantees. |
| Let the LLM perform the entire major upgrade without deterministic tools | Mechanical renames across dozens of files exhaust the 40-call cap (ADR 0014), inflate token cost, and produce oversized diffs that exceed the 15 min/PR review threshold (ADR 0005). |
| Declare all major upgrades out of scope under Proposal §1 | Runtime/framework EOL upgrades and shared-library rollouts are core recurring AMS deliverables and fit the git→gate→PR model as long as cross-service architectural refactoring stays excluded. |
