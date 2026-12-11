#!/usr/bin/env python3
"""Builds the git repos and the eval set for the live upgrade run (#735).

An upgrade job (ADR 0015, ADR 0020) is two parts: the platform's
deterministic pre-pass (the manifest bump, OpenRewrite or a codemod), then
the "semantic tail" the agent fixes. Each case's branch holds the project
before the upgrade, the pre-pass and the reference migration (the fix).
The live cases (`pc-01`, `rest-01`, the `money` ones; #753, #754) start
before the pre-pass, and the platform runs the approved recipe of their
config; the others simulate it: their base commit is the pre-pass, and the
agent works them through the bug-fix lane.

- `.workspace/repos/upgrade-java`: one branch `case/<id>` per Spring Boot
  2 → 3 case, cut from the public repos cloned into `.workspace/upstream`
  (Spring PetClinic, spring-petclinic-rest). Each branch: the project
  before the upgrade, then the pre-pass (base), then the fix.
- `.workspace/repos/upgrade-money`: one branch per consumer of
  `tests/fixtures/upgrade-money` (`shared-money` v1 → v2, case 3 of the
  #724 report): the service on v1, with both releases vendored as a
  directory source; then the pre-pass (`cargo add shared-money@2.0`:
  `Cargo.toml` and `Cargo.lock` bumped); then the fix.
- `eval/upgrade/issues/<id>.toml`, the eval set.

Commits have a fixed author and date, so the same inputs give the same
hashes. `Cargo.lock` is written by the local `cargo generate-lockfile`, so
the money hashes hold for one lockfile format: a Cargo that writes another
gives other hashes, and the set must be regenerated with it. `--verify` checks every case: base red, fix green (`mvn test`,
`cargo test`).

    python3 scripts/eval/upgrade_repos.py [--verify]
"""

from __future__ import annotations

import argparse
import io
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[2]
REPOS = ROOT / ".workspace" / "repos"
UPSTREAM = ROOT / ".workspace" / "upstream"
MONEY = ROOT / "tests" / "fixtures" / "upgrade-money"
SET_DIR = ROOT / "eval" / "upgrade" / "issues"
ISSUE_URL = "https://github.com/hoanghainh1188/aegis-code/issues/735"

GIT_ENV = {
    "GIT_AUTHOR_NAME": "aegis-eval",
    "GIT_AUTHOR_EMAIL": "aegis-eval@example.com",
    "GIT_AUTHOR_DATE": "2026-12-05T00:00:00+00:00",
    "GIT_COMMITTER_NAME": "aegis-eval",
    "GIT_COMMITTER_EMAIL": "aegis-eval@example.com",
    "GIT_COMMITTER_DATE": "2026-12-05T00:00:00+00:00",
}

UPSTREAM_URLS = {
    "spring-petclinic": "https://github.com/spring-projects/spring-petclinic",
    "spring-petclinic-rest": "https://github.com/spring-petclinic/spring-petclinic-rest",
}

MVN_TEST = ["mvn", "-B", "-o", "-q", "test"]
CARGO_TEST = ["cargo", "test", "--offline"]

Edit = tuple[str, str, str]  # (file, from, to), replaced once

# Spring Boot 3.0.0-SNAPSHOT is gone from the snapshot repo: the reference
# fix's pom pinned to the 3.0 release line, with the two coordinates that
# moved there (the MySQL driver, JAXB no longer pulled in by Boot).
PETCLINIC_POM: list[Edit] = [
    ("pom.xml", "<version>3.0.0-SNAPSHOT</version>\n  </parent>",
     "<version>3.0.13</version>\n  </parent>"),
    ("pom.xml", "<groupId>mysql</groupId>\n      <artifactId>mysql-connector-java</artifactId>",
     "<groupId>com.mysql</groupId>\n      <artifactId>mysql-connector-j</artifactId>"),
    ("pom.xml", "    <dependency>\n      <groupId>com.h2database</groupId>",
     "    <dependency>\n      <groupId>jakarta.xml.bind</groupId>\n"
     "      <artifactId>jakarta.xml.bind-api</artifactId>\n    </dependency>\n"
     "    <dependency>\n      <groupId>com.h2database</groupId>"),
]

JAKARTA = re.compile(
    r"\bjavax\.(persistence|validation|servlet|annotation|transaction|xml\.bind)\b"
)


def jakarta_rename(tree: Path) -> None:
    """The package rename OpenRewrite's Jakarta EE 9 recipe makes."""
    for path in sorted(tree.rglob("*.java")):
        text = path.read_text()
        renamed = JAKARTA.sub(r"jakarta.\1", text)
        if renamed != text:
            path.write_text(renamed)


@dataclass(frozen=True)
class JavaCase:
    id: str
    upstream: str
    before: str  # the project before the upgrade
    after: str  # the reference migration
    title: str
    body: str
    pom_edits: list[Edit] = field(default_factory=list)
    # The pre-pass beyond the manifest: OpenRewrite's package rename.
    recipe: Callable[[Path], None] | None = None
    # Run as an upgrade job (#753): the base is the project before the
    # upgrade, and the platform runs this approved recipe of
    # config/upgrade-java.toml on it. The pre-pass commit stays on the
    # branch, the recipe's expected output.
    live_recipe: str | None = None


@dataclass(frozen=True)
class MoneyCase:
    id: str
    service: str
    title: str
    body: str


BOOT3_BODY = (
    "The platform upgraded this service to Spring Boot {boot} and Java 17: the "
    "upgrade commit before this one {prepass}. Since then the build fails.\n\n"
    "Finish the upgrade so that the project compiles and every test passes "
    "again, with the behaviour unchanged. The dependency versions are the ones "
    "the platform chose: do not change `pom.xml`."
)

LIVE_BOOT3_BODY = (
    "Upgrade this service to Spring Boot {boot} and Java 17. Before the work "
    "starts, the platform runs the approved recipe that {prepass}; after it the "
    "build fails.\n\n"
    "Finish the upgrade so that the project compiles and every test passes "
    "again, with the behaviour unchanged. The dependency versions are the ones "
    "the recipe chose: do not change `pom.xml`."
)

JAVA_CASES = [
    JavaCase(
        id="pc-01-boot3-jakarta",
        upstream="spring-petclinic",
        before="9ecdc11",
        after="1315cf6",
        title="Upgrade Spring PetClinic to Spring Boot 3",
        body=LIVE_BOOT3_BODY.format(
            boot="3.0", prepass="moves `pom.xml` to the new parent and Java 17"
        ),
        pom_edits=PETCLINIC_POM,
        live_recipe="petclinic-boot3-pom",
    ),
    JavaCase(
        id="rest-01-boot3-tail",
        upstream="spring-petclinic-rest",
        before="b3c928e^",
        after="b3c928e",
        title="Finish the Spring Boot 3 upgrade of petclinic-rest",
        body=LIVE_BOOT3_BODY.format(
            boot="3.0",
            prepass=(
                "moves `pom.xml` to the new parent and Java 17 and renames the "
                "`javax.*` packages of Jakarta EE to `jakarta.*` (OpenRewrite)"
            ),
        ),
        recipe=jakarta_rename,
        live_recipe="petclinic-rest-boot3",
    ),
    JavaCase(
        id="rest-02-boot3-full",
        upstream="spring-petclinic-rest",
        before="b3c928e^",
        after="b3c928e",
        title="petclinic-rest does not compile after the Spring Boot 3 upgrade",
        body=BOOT3_BODY.format(
            boot="3.0", prepass="moved `pom.xml` to the new parent and Java 17"
        ),
    ),
]

MONEY_BODY = (
    "Upgrade `shared-money` from 1.4 to 2.0 in this service. Before the work "
    "starts, the platform runs the approved recipe that bumps it in "
    "`Cargo.toml` and `Cargo.lock` (both releases are vendored under "
    "`vendor/`); after it the service does not build.\n\n"
    "Adapt the service to `shared-money` 2 (its "
    "`vendor/shared-money-2.0.0/CHANGELOG.md` says what changed). The "
    "service's own API and results must stay exactly as they were. Do not "
    "change `Cargo.toml`, `Cargo.lock` or `vendor/`."
)

MONEY_CASES = [
    MoneyCase(
        id=f"money-0{i}-{svc[4:]}",
        service=svc,
        title=f"Upgrade {svc} to shared-money 2.0",
        body=MONEY_BODY,
    )
    for i, svc in enumerate(["svc-cart", "svc-invoice", "svc-refund"], start=1)
]


def git(repo: Path, *args: str) -> str:
    env = {**os.environ, **GIT_ENV}
    out = subprocess.run(
        ["git", "-c", "commit.gpgsign=false", *args],
        cwd=repo,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    return out.stdout.strip()


def apply(repo: Path, edits: list[Edit]) -> None:
    for file, old, new in edits:
        path = repo / file
        text = path.read_text()
        if old not in text:
            sys.exit(f"`{old}` not in {file}")
        path.write_text(text.replace(old, new, 1))


def clear(repo: Path) -> None:
    """Empties the work tree, `.git` aside."""
    for entry in repo.iterdir():
        if entry.name == ".git":
            continue
        if entry.is_dir() and not entry.is_symlink():
            shutil.rmtree(entry)
        else:
            entry.unlink()


def extract(upstream: Path, commit: str, into: Path) -> None:
    archive = subprocess.run(
        ["git", "archive", "--format=tar", commit],
        cwd=upstream,
        check=True,
        capture_output=True,
    ).stdout
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        # `filter` needs Python 3.12 (3.11.4); `git archive` of a clone we
        # made holds no link or device to guard against on older ones.
        if hasattr(tarfile, "data_filter"):
            tar.extractall(into, filter="data")
        else:
            tar.extractall(into)


def commit_all(repo: Path, message: str) -> str:
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", message)
    return git(repo, "rev-parse", "HEAD")


def new_repo(name: str) -> Path:
    repo = REPOS / name
    if repo.exists():
        shutil.rmtree(repo)
    repo.mkdir(parents=True)
    git(repo, "init", "-q", "-b", "main")
    (repo / "README.md").write_text(
        f"# {name}\n\nEval repo of #735: one unrelated branch `case/<id>` per case,\n"
        "built by `scripts/eval/upgrade_repos.py`.\n"
    )
    commit_all(repo, f"{name} (#735)")
    return repo


def orphan(repo: Path, branch: str) -> None:
    git(repo, "checkout", "-q", "--orphan", branch)
    git(repo, "rm", "-rqf", "--ignore-unmatch", ".")
    clear(repo)


def ensure_upstream(name: str) -> Path:
    path = UPSTREAM / name
    if not path.exists():
        UPSTREAM.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "-q", UPSTREAM_URLS[name], str(path)], check=True
        )
    return path


def build_java(repo: Path, case: JavaCase) -> tuple[str, str, str]:
    """The case's branch; its commits before the upgrade, with the
    pre-pass, and with the reference fix."""
    upstream = ensure_upstream(case.upstream)
    orphan(repo, f"case/{case.id}")
    extract(upstream, case.before, repo)
    before = commit_all(repo, f"{case.upstream} before the Spring Boot 3 upgrade")
    # The pre-pass: the reference migration's pom, then the recipe.
    (repo / "pom.xml").write_bytes(
        subprocess.run(
            ["git", "show", f"{case.after}:pom.xml"],
            cwd=upstream,
            check=True,
            capture_output=True,
        ).stdout
    )
    apply(repo, case.pom_edits)
    if case.recipe:
        case.recipe(repo)
    base = commit_all(repo, "chore: upgrade to Spring Boot 3 (platform pre-pass)")
    clear(repo)
    extract(upstream, case.after, repo)
    apply(repo, case.pom_edits)
    fix = commit_all(repo, f"fix: {case.title}")
    git(repo, "checkout", "-q", "main")
    return before, base, fix


def service_manifest(service: str) -> str:
    return (
        "[package]\n"
        f'name = "{service}"\n'
        'version = "0.3.0"\n'
        'edition = "2021"\n'
        "publish = false\n\n"
        "[dependencies]\n"
        'shared-money = "1.4"\n\n'
        "# Its own workspace, not the one of a checkout it may sit in.\n"
        "[workspace]\n"
    )


# Cargo reads the in-house releases from `vendor/` instead of crates.io, as
# from a mirror: the recipe's `cargo add` then works offline.
VENDORED_SOURCE = (
    "[source.crates-io]\n"
    'replace-with = "vendored"\n\n'
    "[source.vendored]\n"
    'directory = "vendor"\n'
)


def cargo(repo: Path, *args: str) -> None:
    subprocess.run(["cargo", *args], cwd=repo, check=True, capture_output=True)


def vendor(repo: Path) -> None:
    """Both releases, as `cargo vendor` lays them out."""
    for release, version in (("v1", "1.4.0"), ("v2", "2.0.0")):
        target = repo / "vendor" / f"shared-money-{version}"
        shutil.copytree(MONEY / f"shared-money-{release}", target)
        (target / ".cargo-checksum.json").write_text('{"files":{},"package":null}')
    (repo / ".cargo").mkdir()
    (repo / ".cargo" / "config.toml").write_text(VENDORED_SOURCE)


def build_money(repo: Path, case: MoneyCase) -> tuple[str, str, str]:
    """The case's branch; its commits on v1, with the pre-pass (what the
    recipe `shared-money-2` of config/upgrade-money.toml writes), and with
    the reference fix."""
    svc = MONEY / case.service
    orphan(repo, f"case/{case.id}")
    (repo / ".gitignore").write_text("/target\n")
    (repo / "Cargo.toml").write_text(service_manifest(case.service))
    shutil.copytree(svc / "v1" / "src", repo / "src")
    shutil.copytree(svc / "tests", repo / "tests")
    vendor(repo)
    cargo(repo, "generate-lockfile", "--offline")
    before = commit_all(repo, f"{case.service} on shared-money 1.4")
    cargo(repo, "add", "shared-money@2.0", "--offline")
    base = commit_all(repo, "chore: upgrade shared-money to 2.0 (platform pre-pass)")
    shutil.rmtree(repo / "src")
    shutil.copytree(svc / "v2" / "src", repo / "src")
    fix = commit_all(repo, f"fix: {case.title}")
    git(repo, "checkout", "-q", "main")
    return before, base, fix


def changed(repo: Path, base: str, fix: str) -> list[str]:
    return git(repo, "diff", "--name-only", base, fix).splitlines()


# What the hidden check puts back from the fix commit: the test sources and
# their resources, not other files under `src/test` (a JMeter plan).
TEST_DIRS = ("src/test/java/", "src/test/resources/", "tests/")


def test_files(repo: Path, fix: str) -> list[str]:
    files = git(repo, "ls-tree", "-r", "--name-only", fix).splitlines()
    return [f for f in files if f.startswith(TEST_DIRS)]


def toml_list(items: list[str]) -> str:
    return "[" + ", ".join(f'"{i}"' for i in items) + "]"


def toml_text(text: str) -> str:
    return '"""\n' + text.replace("\\", "\\\\").replace('"""', '\\"""') + '\n"""'


def issue_toml(
    *, id: str, title: str, body: str, language: str, repo: Path, base: str, fix: str,
    hidden: list[str], note: str, upgrade: str | None = None, sources_from: str | None = None,
) -> str:
    # A live case's recipe writes the pre-pass: the fix's sources are what
    # it changes beyond that.
    sources = [f for f in changed(repo, sources_from or base, fix) if f not in hidden]
    return (
        f"# {title}\n"
        "# Generated by scripts/eval/upgrade_repos.py (#735); do not edit.\n"
        f"{note}"
        f'id = "{id}"\n'
        f'language = "{language}"\n'
        f'repo = "local/{repo.name}"\n'
        "issue = 735\n"
        f'url = "{ISSUE_URL}"\n'
        f'title = "{title}"\n'
        f'base_commit = "{base}"\n'
        f'fix_commit = "{fix}"\n'
        f"source_files = {toml_list(sources)}\n"
        f"test_files = {toml_list(hidden)}\n"
        f"hidden_tests = {toml_list(hidden)}\n"
        f"body = {toml_text(body)}\n"
        + (f'upgrade = "{upgrade}"\n' if upgrade else "")
    )


def passes(repo: Path, commit: str, argv: list[str]) -> bool:
    """Whether `argv` passes on `commit`, in a throwaway worktree."""
    with tempfile.TemporaryDirectory() as tmp:
        tree = Path(tmp) / "tree"
        git(repo, "worktree", "add", "-q", "--detach", str(tree), commit)
        try:
            ran = subprocess.run(argv, check=False, cwd=tree, capture_output=True)
            return ran.returncode == 0
        finally:
            git(repo, "worktree", "remove", "--force", str(tree))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--verify", action="store_true", help="check base red, fix green")
    args = parser.parse_args()

    SET_DIR.mkdir(parents=True, exist_ok=True)
    built: list[tuple[str, Path, str, str, list[str]]] = []

    java = new_repo("upgrade-java")
    for case in JAVA_CASES:
        before, base, fix = build_java(java, case)
        hidden = test_files(java, fix)
        # A live case starts before the pre-pass: the platform runs it.
        start = before if case.live_recipe else base
        (SET_DIR / f"{case.id}.toml").write_text(issue_toml(
            id=case.id, title=case.title, body=case.body, language="java", repo=java,
            base=start, fix=fix, hidden=hidden, upgrade=case.live_recipe, sources_from=base,
            note=f"# Upstream: {UPSTREAM_URLS[case.upstream]} {case.before} -> {case.after}\n",
        ))
        built.append((case.id, java, base, fix, MVN_TEST))

    money = new_repo("upgrade-money")
    for case in MONEY_CASES:
        before, base, fix = build_money(money, case)
        hidden = test_files(money, fix)
        (SET_DIR / f"{case.id}.toml").write_text(issue_toml(
            id=case.id, title=case.title, body=case.body, language="rust", repo=money,
            base=before, fix=fix, hidden=hidden, upgrade="shared-money-2", sources_from=base,
            note="",
        ))
        built.append((case.id, money, base, fix, CARGO_TEST))

    ok = True
    for id, repo, base, fix, argv in built:
        line = f"{id}\t{base[:10]}\t{fix[:10]}\t{len(changed(repo, base, fix))} files"
        if args.verify:
            base_red = not passes(repo, base, argv)
            fix_green = passes(repo, fix, argv)
            ok &= base_red and fix_green
            line += f"\tbase red: {base_red}\tfix green: {fix_green}"
        print(line)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
