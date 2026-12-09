# Helm conventions

These apply unless the repository's own conventions below say otherwise.

- The checks run `helm lint`, render each chart with `helm template` and
  its test values, validate the manifests with `kubeconform -strict` and
  run the security policy (Checkov on the rendered manifests, with the
  repository's `.checkov.yaml`). Nothing is ever installed and no cluster
  is reached.
- Change the chart's templates and `values.yaml`, keeping every value a
  user may already set working: a new setting gets a default in
  `values.yaml` that keeps today's behavior unless the issue asks for a
  change.
- Fix what a policy finding is about. Never silence it: no Checkov
  annotations or skips in the chart, no new entry in `.checkov.yaml` (the
  security team's baseline).
- Keep the workload working as deployed: a read-only root filesystem needs
  a writable volume wherever the application writes (for example an
  `emptyDir` on `/tmp`), and resource limits must leave it the memory it
  uses.
- Never edit `Chart.lock` or the chart archives under `charts/`: the checks
  refuse a change to them. Dependency versions change only when the issue
  asks for it.
- Give the reproduction test as the Checkov check id of the finding, for
  example `CKV_K8S_20`, not a file: the checks run that check on the base
  revision, where it must fail, and on your change. When no policy check
  fails on the base, give none.
- The reproduction test is run as `aegis-helm-check policy <check id>`.
