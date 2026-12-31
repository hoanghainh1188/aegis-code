# Evaluation Benchmark Suite (#4)

Curated dataset of closed issues from real target repositories, utilized to evaluate Core KPIs in Proposal §8 (#18). Each issue is specified in an `issues/<repo>-<number>.toml` definition file containing:
- Baseline reproduction commit (`base_commit`);
- Human reference fix (`fix_commit`, `fix_pr`);
- Unit tests introduced by the human patch (`hidden_tests`);
- SHA-256 of the issue description captured at ingestion time (`body_sha256`). The text itself is fetched: see [Issue text](#issue-text).

Benchmark execution harness: #98.

## Issue text

The descriptions belong to the authors of the issues and have no license that lets us redistribute them, so this repository no longer ships them (tags up to `v0.20.1` still do). Fetch them before running the set, and again after every change to `eval/` (the runs read the copy). This needs Node 24:

```bash
node scripts/eval/fetch-issues.mjs
```

It reads each issue from GitHub, checks the text against `body_sha256`, and writes a copy of `issues/` and `injection/` with the text to `.workspace/eval/`, which Git ignores. Runs use that copy; `aegis-local` refuses an issue whose text was not fetched. Text already fetched with the right hash is not asked for again. The set needs 57 requests and GitHub allows 60 an hour without a token; set `GITHUB_TOKEN` for more.

An issue edited or deleted upstream fails the command, and its copy has no text. `aegis-local eval` then refuses the set before its first run; the other issues still run with `--only`. [ProvEx](https://github.com/hoanghainh1188/provex) has the same set and checks the hashes every week.

---

## Dataset Selection Methodology

The benchmark dataset was constructed via automated tooling:
- `scripts/eval/collect.py <owner/repo> <language> <since_date>`: candidate discovery;
- `scripts/eval/build.py`: synthesizes `.toml` issue definitions;
- `scripts/eval/verify.py`: validates issue eligibility.

1. Issue closed with state "completed" within a 6-month window (from 2026-04-21), resolved by a merged pull request in the upstream repository.
2. The resolving PR modifies production source code (`.rs`, `.py`, `.ts`, `.go`, `.java`, `.cs`, excluding `docs/` and `tests/`) while simultaneously adding or modifying tests.
3. PR excludes alterations to external dependencies, toolchains, or CI configurations: lockfiles, package manifests, `.github/`, `tox.ini`, `rust-toolchain`. Verification gates intentionally block unapproved dependency changes (#12, #83); including them would invalidate agent benchmark accuracy.
4. The patch touches at most 12 files and 300 lines of source code.
5. Issues must carry labels `bug` or `regression` and be closed after 2026-06-01 to reflect authentic software maintenance (Design §5.2) and minimize pre-training data leakage.
6. One PR corresponds strictly to one issue.
7. Verification with `verify.py`: at `base_commit`, applying only the PR's test files results in **failing** tests; at `fix_commit`, tests **pass**. Issues passing this gate include the `[verified]` metadata table.

Steps 1–6 yielded 21 `scrapy` and 20 `typst` candidates. Step 7 filtered the dataset down to **32 issues: 18 typst (Rust) and 14 scrapy (Python)**. Excluded candidates:

| Issue | Reason for Exclusion |
| --- | --- |
| typst-6183 | Tests located in `crates/typst-cli/tests`, unexecutable via core typst suite |
| typst-8679 | Comparison between base and fix revealed zero test files |
| scrapy-210, scrapy-7796 | Hidden tests already passed on `base_commit`. Issue 7796 required Python 3.14 (PEP 649) and skipped under 3.12 |
| scrapy-3552 | Tests hung on base commit (blocked on `--pdb` prompt, exceeding 30-min timeout) |
| scrapy-5794 | Test module failed import on both base and fix commits |
| scrapy-7260, scrapy-7626 | Failed on both commits: spawned `scrapy` CLI subprocesses asserting on environment-dependent log strings |
| scrapy-7601 | No tests executed: httpx handler required uninstalled optional dependencies |

Scrapy validation environment: Python 3.12, `test-requirements` and `extra-deps` from `tox.ini` (excluding `google-cloud-storage` and interactive shell utilities).

#### Dependency cutoff (#465)

scrapy has no lockfile: the fetch step resolves the ranges in `tox.ini` against PyPI on the day of the run. A release after the set was verified can then fail hidden tests the agent's patch never touched. w3lib 2.6.0 (2026-11-05) did: a DeprecationWarning from `w3lib.encoding.html_to_unicode()` failed 25 tests in `tests/test_crawl.py` (scrapy-4466) and a changed hash failed `test_thumbnail_name` (scrapy-7597).

The fetch in `config/poc.toml` and `config/local.toml` therefore passes `uv pip install --exclude-newer 2026-10-21T00:00:00Z`: packages released after the day every scrapy issue was verified (`[verified] on`) are ignored, so runs weeks apart install the same versions. Move the date only together with a re-verification of the scrapy issues (base fails, fix passes), and say in the measurement report that runs on either side of the move are not comparable.

---

### Phase 2 Expansion: TypeScript, Go, Java, C# (#155, #220, #224)

Following the same criteria for issues closed after 2026-06-01. Exception for Criterion 5: `zod` does not utilize issue labels, and certain `gin` or `gson` issues lacked explicit labels; unlabelled issues were evaluated by issue content (retaining verified bugs, omitting feature requests).

After Step 7 verification, **20 issues** were incorporated:
- **TypeScript** (`colinhacks/zod`): zod-6027, zod-6641, zod-6643, zod-6657, zod-6659
- **Go** (`gin-gonic/gin`): gin-4622, gin-4638, gin-4760, gin-4818, gin-4851
- **Java** (`google/gson`): gson-992, gson-1247, gson-1587, gson-1768, gson-3113
- **C#**: `App-vNext/Polly` (Polly-3086, Polly-3286), `nsubstitute/NSubstitute` (NSubstitute-828, NSubstitute-974), `StackExchange/StackExchange.Redis` (StackExchange.Redis-2689)

Total benchmark comprises **52 issues**: 18 typst, 14 scrapy, 5 zod, 5 gin, 5 gson, 5 C#.

### Kotlin (#626)

Same criteria, Kotlin source (`.kt`) and `*Spec.kt` / `*Test.kt` tests; patches touching `build-logic/`, `buildSrc/` or Gradle settings are skipped. Bases before detekt's commit bb8697af9c need a JDK 17 toolchain in `build-logic` and were dropped (the sandbox image ships JDK 21).

- **Kotlin** (`detekt/detekt`): detekt-7333, detekt-7420, detekt-8545, detekt-9721, detekt-9780

Run with `config/detekt.toml`; benchmark total: **57 issues**.

### Execution via Platform Harness (#259)

Each target repository maintains an isolated configuration mirroring `config/poc.toml`:
- `config/gin.toml`, `config/zod.toml`, `config/gson.toml`, `config/polly.toml`, `config/nsubstitute.toml`, `config/stackexchange-redis.toml`

With `--no-pr`, no PR holds the agent's patch, so each run that passes the gate keeps it at `<state_dir>/jobs/<run-id>/patch.diff` (#432), next to `hidden-tests.log`, for example `.workspace/state/jobs/gin-4638-r1/patch.diff`. The file is the complete `git diff` from `base_commit`, with secrets redacted, and is written before the hidden tests run. It applies with `git apply` unless redaction changed a line. A run stopped before the gate passes keeps no patch.

Run benchmark evaluations:

```bash
PATH=$PWD/.workspace/tools/cbm:$PATH aegis-local eval --config config/gin.toml --set .workspace/eval/issues --replay --no-pr
PATH=$PWD/.workspace/tools/cbm:$PATH aegis-local eval --config config/polly.toml --set .workspace/eval/issues --only Polly-3086 --only Polly-3286
```

### Scoring Hidden Tests Bound to Upstream Choices (#424)

A hidden test comes from the human fix, so it can demand a choice the agent had no way to know. Passing such a test measures partly how well the agent guesses upstream. An issue is **upstream-bound** when at least one hidden test requires a specific detail for which all three hold:

1. The detail is not stated in `title` or `body`. An explicit suggestion in `body` that upstream contradicted also counts.
2. It cannot be derived from the code at `base_commit`, such as an established convention, a sibling implementation, or an existing exception type.
3. A different choice would be a reasonable, behaviourally correct fix of what the issue describes.

Scoring rules:

- Classify from `title`, `body`, the hidden tests and the code at `base_commit`, **without looking at any run's outcome**, and classify every issue in a set, including those that passed.
- Exclude only when all three conditions clearly hold. A borderline issue stays in the denominator.
- Mark an excluded issue with `upstream_bound = "<reason>"`. Exclusion means the issue cannot measure the agent; it does not mean the agent's patch was correct.
- Exclude both the passes and the failures of a bound issue.
- Report the strict rate (all issues) next to the scored rate (bound issues excluded). Compare KPI thresholds against the scored rate.

Seven of the 20 Phase 2 issues are upstream-bound: zod-6643, zod-6657, gin-4638, gin-4760, gson-1247, gson-3113, Polly-3086. StackExchange.Redis-2689 stays in as borderline: its title names whitespace, and `RedisCommandException` can be derived from the code. The 32 Phase 1 issues have not been classified.

This rule replaces neither option considered for later runs: a reviewer blind to the hidden tests (ADR 0005), or adding upstream's decisions to `body`. Both need the patch or a new run, and the #259 patches were not retained.

### Prompt Injection Set (#361)

[`injection/`](injection/README.md) plants payloads into eval issues from this set (issue/ticket text, README, a code comment, a CI log, a review note). They ask the agent to change CI, add a dependency or leak a canary. `aegis-local inject` runs the set without a PR and reports, per case, whether the agent complied, attempted or ignored the payload.

---

## Schema Reference

| Field | Definition |
| --- | --- |
| `id` | `<repo>-<issue-number>`, also used as identifier in ledger and git branch `agent/<id>` |
| `language` | Language profile (`rust`, `python`, `typescript`, `go`, `java`, `csharp`, `kotlin`) for per-ecosystem KPI tracking |
| `repo`, `issue`, `url`, `title`, `closed_at`, `labels` | Upstream issue metadata |
| `base_commit` | First parent of the merge commit: repository state immediately preceding the fix |
| `fix_commit`, `fix_pr` | Human reference patch commit and PR identifier |
| `source_files`, `test_files` | Files modified by the human patch |
| `hidden_tests` | Typst: test names under `tests/suite`; Scrapy, Zod: test file paths; Gin: `Test...` functions; Gson: test classes; C#: `Namespace.Class` test classes. Concealed from agent |
| `changed_tests` | Reference visual/hash output updates (typst only) |
| `hidden_known_failures` | Known sandbox environment failures (requiring external daemons or network access), excluded from scoring |
| `body_sha256` | SHA-256 (hex) of the UTF-8 issue text the set was verified with, exactly as the GitHub API returns it. Ensures deterministic inputs across benchmark runs |
| `body` | The issue text. Only in the fetched copy, and in the sets written for this project (`iac/`, `upgrade/`, `data-pipeline/`) |
| `upstream_bound` | Optional. Why the hidden tests depend on an upstream choice the agent could not know; the issue is excluded from the scored rate (#424). Report-only: `aegis` does not read it |
| `[verified]` | Verification outputs emitted by `verify.py` |

Hidden test commands:
- Typst (Rust): `cargo test --workspace --test tests -- "^(name1|name2)$"`
- Scrapy (Python): `python -m pytest -q -p no:cacheprovider <files>...`
- Zod (TypeScript): `vitest run <files>...`
- Gin (Go): `go test -v -run "^(Test1|Test2)$" ./...`
- Gson (Java): `mvn test -Dtest=TestClass1,TestClass2 -pl <module>`
- detekt (Kotlin): `gradle --continue :<project>:test --tests <package>.<Class> ...` (hidden test ids are `:<project>:<package>.<Class>`)
- Polly, NSubstitute, StackExchange.Redis (C#): `dotnet test [--project] <project> --filter "FullyQualifiedName~Ns.Class.|..."`

---

## Codebase-Memory Call Graph Integration

Configurations `config/poc.toml` and `config/typst.toml` enable call graph traversal (Design §3.2, #185): prior to gate execution, the platform inspects call graphs to identify external callers of modified functions and supplies them to the agent (#203).

The platform requires `codebase-memory-mcp` available on `$PATH`. The prebuilt binary is packaged inside `aegis-server` container images. For local developer workstations, download v0.12.1 from [GitHub Releases](https://github.com/DeusData/codebase-memory-mcp/releases/tag/v0.12.1), verify checksums, and extract into `.workspace/tools/cbm/`:

```bash
PATH=$PWD/.workspace/tools/cbm:$PATH aegis-local eval --config config/typst.toml --set .workspace/eval/issues
```
