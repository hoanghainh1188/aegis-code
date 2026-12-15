# ADR 0023 – Sandbox Backends, and Gate Steps as Kubernetes Pods

- Date: 2026-12-15
- Status: Accepted (2026-12-15; the Sysbox option of §4 shipped with #860)
- Decider: @Nguyen Han Hoang Hai
- Issue: #834 (accepted in #864)
- Related: [ADR 0003](0003-platform-service-architecture.md) §6, [ADR 0007](0007-on-premise-deployment.md), [ADR 0008](0008-gate-sandbox-on-kubernetes.md), [ADR 0010](0010-docker-socket-proxy.md), [ADR 0013](0013-ephemeral-database-sidecars.md)
- Data: [k8s gate sandbox on kind](../measurements/2026-10-29-k8s-gate-sandbox.md) (#264), [gVisor runsc](../measurements/2026-11-16-gvisor-runsc.md) (#322)

## Context

The gate runs every step in a fresh container: `docker run --network none --cap-drop ALL …` with the flags of `Hardening::args` (#320). The ACI does the same for its formatters, `run_tests` and language servers. On Kubernetes ([ADR 0008](0008-gate-sandbox-on-kubernetes.md)), each worker Pod of the `StatefulSet` carries a `docker:29-dind` sidecar that runs `privileged: true`. `aegis-docker-proxy` ([ADR 0010](0010-docker-socket-proxy.md)) filters what reaches it.

Issue #834 names three costs of this layout:
- **Scaling.** A new worker Pod starts with an empty `/var/lib/docker` and pulls 0.5–1.6 GB of sandbox images before its first job. This keeps KEDA/HPA scale-out slow.
- **Fragmented caches.** Build caches sit on each Pod's own PVC.
- **Privileged Pods.** Many enterprise clusters refuse them under Pod Security Admission `restricted` or `baseline`, or under a policy engine.

Since ADR 0008, two features moved the Docker daemon off the worker:
- **Remote execution host (#664):** a job's containers run on another host's daemon, behind `aegis-docker-proxy --listen-tls`.
- **Execution pool (#665):** each job gets its own execution Pod from the deployment's `provision` command. The repo's caches travel as archives through an object store (`run/remote_cache.rs`), so a fresh Pod starts warm.

The question is whether the gate should instead start each step as a Kubernetes Pod through the API, with no Docker anywhere (`KubernetesPodBackend`), and what that would cost.

## Decision

1. **A `SandboxBackend` trait in `aegis-gate`; the `docker` CLI is its one implementation (done in #834).**
	- The trait covers the whole life of one step's container:
		- `check`: can any container start at all;
		- `command`: the child process that runs the step and ends with it;
		- `never_started`, `oom_killed`: why it ended;
		- `remove`.
	- The `Sandbox` keeps only what the container *is*: image, mounts, env, network and `Hardening`.
	- `DockerCliBackend` produces exactly the old `docker run` / `inspect` / `rm` calls, so behaviour does not change.
	- The step runner (`command.rs`) no longer knows Docker: `docker run`'s exit code 125 now lives in the backend.
	- One backend covers the local daemon, DinD, a remote execution host (#664) and the execution pool (#665).

2. **Do not build `KubernetesPodBackend` now.**
	- It would cost about 1.6 s on every container start. ADR 0008 measured 1.9 s for a Pod against 0.26 s for `docker run`. A gate starts a container for every step on both the base and the patch, and the ACI starts one per formatter run and per `run_tests` call.
	- It would also need a mechanism to replace every other Docker feature the platform uses (§3).
	- Reopen this when a customer's cluster forbids both a privileged container and a sandboxed runtime (§4), or when measured Pod start time on a warm node falls below about 0.5 s.

3. **What a Pod backend would have to provide** (the design, for when it is reopened):

	| Today (`docker run`) | As a Pod | Gap |
	| --- | --- | --- |
	| `--network none` | NetworkPolicy denying all ingress and egress for the step's label | Enforced by the CNI. A cluster without NetworkPolicy support gives no isolation, so the backend's `check` must refuse it. |
	| `--cap-drop ALL`, `no-new-privileges`, `--user uid:gid` | `securityContext`: `capabilities.drop [ALL]`, `allowPrivilegeEscalation: false`, `runAsUser/Group`, `runAsNonRoot`, `seccompProfile: RuntimeDefault` | None. This already fits PSA `restricted`. |
	| `--read-only`, `--tmpfs /tmp`, a volume per `writable` dir | `readOnlyRootFilesystem`, `emptyDir {medium: Memory, sizeLimit}` for `/tmp`, an `emptyDir` per writable dir | An `emptyDir` starts empty, while a Docker volume is filled from the image. Each writable dir would need an init container to copy it in. |
	| `--memory` = `--memory-swap`, `--cpus` | `resources.limits` | None. |
	| `--pids-limit` | None per Pod | PID limits exist only per node (kubelet `podPidsLimit`), so every Pod on the node shares one value. |
	| `--runtime runsc` / `kata` | `runtimeClassName` | None. |
	| `/work` bind mount of the job's tree | A volume both the worker and the step Pod mount | Needs ReadWriteMany storage, or the tree copied into and out of each Pod. Both are slower than a bind mount. |
	| Caches mounted `:ro` | A PVC per repo, mounted `readOnly` | Needs ReadWriteMany too when steps land on other nodes. |
	| `OOMKilled` from `docker inspect` | `status.containerStatuses[].state.terminated.reason == "OOMKilled"` | None. |
	| Exit code 125: never started | Pod `Pending` / `ImagePullBackOff` / `CreateContainerError` | None. |
	| Logs on the child's stdout | Follow the Pod's log over the API | Logs arrive through the API server, not a pipe. |
	| Fetch step: internal network plus egress proxy (#66) | NetworkPolicy allowing only the egress proxy's Service | Possible, but it is a second implementation of #66. |
	| Database sidecars ([ADR 0013](0013-ephemeral-database-sidecars.md)) on a per-gate network | A Pod plus Service per sidecar, and a NetworkPolicy pairing them | Same as the fetch step. |
	| ACI language server over stdio (`docker run -i`) | `attach` with stdin over the API (WebSocket) | Long-lived, and one more client to maintain. |

	The ACI's formatter and language server, the egress proxy (`egress.rs`) and the database sidecars (`sidecar.rs`) still call `docker` themselves. They would move behind the trait, or a sibling trait, when a second backend exists. Until then, one implementation is not worth the indirection.

4. **Clusters that refuse privileged Pods: run the execution pool's or the worker's daemon under Sysbox, not as a Pod per step.**
	- Sysbox (`runtimeClassName: sysbox-runc` with `hostUsers: false`) runs `dockerd` in an ordinary, unprivileged Pod. Root in the Pod is an unprivileged user on the host. Everything above the daemon stays as it is: `docker run` flags, `aegis-docker-proxy`, egress, sidecars and the ACI.
	- Requirements:
		- the Sysbox daemonset installed on the nodes;
		- for `hostUsers: false`, Kubernetes 1.30+ with containerd 2.0.5+, or CRI-O;
		- a supported node kernel (Ubuntu 22.04 needs 5.15+, 24.04 needs 6.8+). Other distros are build-from-source or Sysbox-EE.
	- Kata Containers puts the Pod in a VM. That replaces the host-root risk with a VM boundary, but a DinD container inside it still asks for `privileged: true` in the Pod spec, so PSA `restricted` still refuses it. Kata is an isolation choice (as `[run] sandbox_runtime` is), not an answer to a no-privileged policy.
	- The chart offers it as `worker.sysbox.enabled` (#860): `runtimeClassName: sysbox-runc`, `hostUsers: false`, `dind` without `privileged`, namespace `baseline`. An execution-pool template is the operator's, as the pool's `provision` hook is.

5. **Build caches stay archives moved by the worker; no remote build cache that steps reach.**
	- sccache (S3/Redis/GCS), Gradle's HTTP build cache, the Maven build-cache extension and Go's `GOCACHEPROG` each have the *build step* read and write a cache over the network. That breaks two rules:
		- gate steps run `--network none`;
		- only upstream code writes a cache (#104). A patch's build that could write a shared cache could poison the base run of another job.
	- The object-store archives of #665 keep both rules: the worker pulls before the job and pushes after the base, and no container ever reaches the store.
	- A read-only remote cache, reachable through the egress path like the fetch step, could be weighed later for Gradle and Bazel, if cold builds turn out to dominate pool jobs. Measure first.
	- BuildKit's cache concerns building images. Sandbox images are prebuilt in CI and loaded or pulled, so it does not apply to gate steps.

## Comparison

| | DinD sidecar (ADR 0008) | Execution pool (#665) + DinD under Sysbox | Execution pool + Kata | Pod per step (`KubernetesPodBackend`) |
| --- | --- | --- | --- | --- |
| Container start | 0.26 s (measured) | about the same as DinD (not measured) | VM boot on Pod start, once per job (not measured) | ~1.9 s per step (measured) |
| Step overhead from the runtime | none | not measured | gVisor, as a proxy for a sandboxed runtime: ×1.5–1.9 on short jobs, ×1.07–1.2 on long ones (#322) | none beyond Pod start |
| Privileged Pod | yes (worker) | no | yes (inside the VM) | no |
| Passes PSA `restricted` | no | needs `hostUsers: false` and a node runtime (PSA's view of a Sysbox Pod: verify per cluster) | no | yes |
| Node setup | none | Sysbox daemonset, kernel | Kata runtime, nested virtualization or bare metal | none |
| Code in aegis | none | none (chart and pool template) | none | new backend, RWX storage, NetworkPolicy, a port of egress, sidecars and ACI |
| Scale-out | slow (images per Pod) | per job from the pool; images cached on the node | same | fast; images cached on the node by the kubelet |

## Consequences

- The gate's runner is written against the trait. A second backend changes `Sandbox::backend()` and the places that build a `Sandbox`, not the step runner.
- Kubernetes deployments keep the Docker API surface that `aegis-docker-proxy` filters. No new trust boundary appears.
- A cluster that forbids privileged Pods needs Sysbox on its nodes, which some managed offerings do not allow. Those customers wait for §2's trigger, or run workers outside the cluster (EC2, on premises).
- PID limits remain per container under Docker. That is one reason not to give them up for Pods.

## Considered Alternatives

| Alternative | Why not now |
| --- | --- |
| `KubernetesPodBackend` for gate steps only, ACI on DinD | The cluster would still need the privileged DinD for the ACI, so the policy problem remains, and we would maintain two backends. |
| Kubernetes Jobs instead of bare Pods | Adds a controller and retries the gate does not want: a failed step is a result, not something to retry. |
| Rootless DinD | ADR 0008: still requires `privileged` when nested. |
| Remote build caches reached from the steps | §5: breaks `--network none` and the upstream-only cache rule. |
