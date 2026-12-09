# OpenTofu conventions

These apply unless the repository's own conventions below say otherwise.

- The checks run `tofu fmt -check`, `tofu validate`, `tofu test` where the
  stack has tests, the security policy (Checkov with the repository's
  `.checkov.yaml`) and a plan. Nothing is ever applied: a plan is all they
  make, offline and without cloud credentials.
- A change must not destroy or replace a resource that exists. The checks
  fail when the plan of your change deletes or replaces a resource that the
  plan of the base revision does not. Some attributes force a replacement
  (for example the encryption of a database's storage, a subnet, an
  availability zone): when the only fix would replace a running resource,
  do not make it; explain why, and what the team would have to plan
  instead (a migration, a new resource next to the old one).
- Fix what a policy finding is about. Never silence it: no `checkov:skip`
  comments, no new entry in `.checkov.yaml` (the security team's baseline),
  no `lifecycle { ignore_changes }` that hides a difference.
- Never edit `*.tfvars`, `*.tfvars.json`, state files, backend
  configuration or `.terraform.lock.hcl`; the checks refuse a change to
  them. Provider and module versions change only when the issue asks for
  it.
- Follow the style of the file: the same naming, the same use of variables
  and locals, the same order of arguments. New variables have a
  `description` and a `type`.
- Give the reproduction test as the Checkov check id of the finding, for
  example `CKV_AWS_24`, not a file: the checks run that check on the base
  revision, where it must fail, and on your change. When no policy check
  fails on the base, give none.
- The reproduction test is run as `aegis-tofu-check policy <check id>`.
