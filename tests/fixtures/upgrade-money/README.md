# Upgrade fixture: `shared-money` v1 → v2 across three consumers (#735)

The shared library of the #724 report's case 3, and three services that use
it. `scripts/eval/upgrade_repos.py` builds one branch per service: the
service on v1, with both releases vendored as a directory source, then the
platform's pre-pass (`cargo add shared-money@2.0`: `Cargo.toml` and
`Cargo.lock` bumped; #754), then the reference fix.

- `shared-money-v1/`, `shared-money-v2/`: the library before and after the
  breaking release; `shared-money-v2/CHANGELOG.md` says what changed.
- `svc-cart/`, `svc-invoice/`, `svc-refund/`: each service on v1 (`v1/`) and
  adapted to v2 (`v2/`). Only `src/` differs; the tests are the same.
