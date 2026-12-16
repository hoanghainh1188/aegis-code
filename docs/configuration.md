# Configuration Reference (`aegis-code`)

This document is the single reference for all configuration surfaces of **Aegis Platform (`aegis-code`)**:

1. **Server configuration (`server.toml`)** — instance-wide settings for `aegis-server` (`--role api|worker|all`).
2. **Mode configuration (`config/*.toml`)** — LLM provider, model tiers, data residency, sandbox runtime, and execution defaults shared by repos using that mode.
3. **Repository settings (`repos.config` / `[settings]`)** — per-repository forge connection, language overrides, policies, sidecars, SonarQube, ITSM trackers, APM telemetry, and diagnosis lane.

All configuration structs use `#[serde(deny_unknown_fields)]`: typos or unrecognized keys fail fast at startup or registration. **No secret value ever goes into a configuration file**; configs name secret keys resolved at runtime by `aegis-secrets`.

---

## 1. Server Configuration (`server.toml`)

Passed to `aegis-server --config /etc/aegis/server.toml`. Relative paths are resolved from the server's working directory. See [config/server.toml](../config/server.toml) for a commented template.

### `[secrets]` (Required)

Where `aegis-server` reads secrets at boot and on live rotation.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `source` | `"aws"` \| `"file"` \| `"env"` | *(required)* | Secret backend: AWS Secrets Manager (`aws`), permission-checked files (`file`, `0400`/`0600`), or process env (`env`, dev/tests only). |
| `region` | `string` | `None` | Required when `source = "aws"`. Must be `"ap-northeast-1"` if a `customer-jp` mode is configured. |
| `prefix` | `string` | `""` | Prefix prepended to secret names in AWS Secrets Manager (e.g., `"aegis/prod/"`). |
| `dir` | `path` | `None` | Required when `source = "file"` (e.g., `"/run/secrets"`). Symlinks must stay inside `dir`. |
| `refresh_s` | `u64` | `300` | Background refresh interval in seconds for live secret rotation (minimum `1`). |

### `[modes]`

Maps mode names (1–64 chars of `a-z`, `0-9`, `_`, `-`; `_` and `-` are equivalent, so `customer_jp` and `customer-jp` name the same mode) to their mode TOML file paths. Any repo whose `repos.mode` is absent from `[modes]` will not run.

```toml
[modes]
poc = "config/poc.toml"
customer-jp = "config/customer-jp.toml"
customer-eu = "/etc/aegis/modes/customer-eu.toml"
local-airgap = "/etc/aegis/modes/local-airgap.toml"
```

### `[api]` & `[metrics]`

| Section & Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `api.listen` | `SocketAddr` | `"127.0.0.1:8080"` | HTTP listener for `/api/v1/*`, webhooks, and SSR dashboard (place behind TLS reverse proxy / ALB). |
| `metrics.listen` | `SocketAddr` | `"127.0.0.1:9464"` | Dedicated Prometheus `/metrics` listener (private network only; unauthenticated, exposes counts only). |

### `[auth]` & `[auth.oidc]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `public_url` | `URL` | `None` | Public dashboard origin (scheme + host only, e.g., `"https://aegis.example.com"`). Must be `https://` unless loopback. Required for OIDC. |
| `session_hours` | `u32` | `12` | Browser session lifetime in hours. |
| `api_requests_per_minute` | `u32` | `120` | Rate limit per service token, per API process. |
| `api_failures_per_minute` | `u32` | `20` | Unauthenticated/invalid-token rate limit per client IP, per API process. Each limiter keeps at most 10,000 keys: idle ones are dropped every minute, and past the cap the longest-untouched are forgotten (`aegis_rate_limit_evictions_total{limiter}`). |
| `trusted_proxies` | `u8` | `0` | Number of reverse proxies appending `X-Forwarded-For` (`1` behind ALB; `0` ignores the header and uses TCP peer). |
| `oidc.issuer` | `string` | *(required if `[auth.oidc]` set)* | OIDC issuer URL; discovery reads `<issuer>/.well-known/openid-configuration`. |
| `oidc.client_id` | `string` | *(required if `[auth.oidc]` set)* | OIDC client ID. Client secret is read from `AEGIS_OIDC_CLIENT_SECRET`. |

### `[budget]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `time_zone` | `string` | `"UTC"` | IANA time zone defining month boundaries for monthly repo/tenant budgets (e.g., `"Asia/Tokyo"`). |
| `warn_ratio` | `f64` | `0.8` | Fraction of monthly budget cap (`0.0`–`1.0`) at which dashboard warnings and ChatOps alerts trigger. |

### `[worker]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `max_workers` | `u32` | `4` | Concurrent jobs executed by this worker process. |
| `max_cost_usd` | `f64` | `4.0` | Hard per-job USD ceiling across all attempts (repos may set a lower cap). |
| `lease_s` | `u64` | `60` | Distributed PostgreSQL job lease duration in seconds. |
| `renew_s` | `u64` | `20` | Lease renewal interval in seconds (also controls emergency-stop reaction time). |
| `poll_s` | `u64` | `5` | Idle queue poll interval in seconds. |
| `drain_s` | `u64` | `600` | Graceful `SIGTERM` drain timeout in seconds before releasing running jobs back to the queue. |
| `retry_base_s` | `u64` | `30` | Base exponential backoff in seconds after infrastructure failures (up to 3 retries). |
| `sla_aging_s` | `u64` | `3600` | Wait duration in seconds that promotes a queued job by one SLA level (`P3 → P2 → P1`) to prevent starvation. |
| `max_cache_disk_gb` | `u64` | `60` | Total build cache quota on this worker's disk in GB; sweeper evicts LRU caches down to 85% (`0` disables quota). |
| `cache_ttl_days` | `u64` | `14` | Evict unused repo build caches older than this many days (`0` disables TTL). |

### `[database]` (#823)

The PostgreSQL connection pool of this process. Every API and worker replica opens its own pool, so keep `max_connections` × (API replicas + worker replicas) below the database's own `max_connections`, leaving room for migrations and admin sessions. Left out, the pool is the one every release before #823 had. The one-shot admin commands of `aegis-server` (users, tenants, repos, pausing every agent) keep the default pool.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `max_connections` | `u32` | `10` | Most connections this process opens at once (at least `1`). |
| `min_connections` | `u32` | `0` | Connections kept open even when idle (at most `max_connections`). |
| `acquire_timeout_s` | `u64` | `30` | Seconds a query waits for a free connection before it fails (at least `1`). |
| `idle_timeout_s` | `u64` | `600` | Seconds before an idle connection above `min_connections` is closed (`0` keeps it open). |

### `[trackers]`, `[sonar]`, `[reviews]`, `[web]`

| Section & Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `trackers.poll_s` | `u64` | `300` | Interval in seconds between Jira/Backlog/JSM/ServiceNow polls (`0` disables polling). |
| `sonar.check_s` | `u64` | `60` | Interval in seconds to check which repos are due for Sonar warning polling (`0` disables). |
| `reviews.max_rounds` | `u32` | `3` | Maximum automated review rounds (`/aegis fix` / *Request changes*) per PR. |
| `web.make_webhooks` | `bool` | `false` | Allow admins to create forge webhooks from the UI using a one-time, unstored admin token. |
| `web.default_locale` | `"en"` \| `"ja"` \| `"vi"` | `"en"` | Default UI and comment locale when no user cookie (`aegis_lang`), `Accept-Language`, or tenant `default_locale` overrides it. |

**Dashboard UI Languages (`en` / `ja` / `vi`, #590):** The web dashboard renders in English (`en`), Japanese (`ja`), or Vietnamese (`vi`). Request language is selected in order: (1) `aegis_lang` cookie (set via `GET /lang/<code>`, e.g. `/lang/ja` or `/lang/vi`, from the masthead switcher), (2) browser `Accept-Language` header, (3) `[web] default_locale`. Tenants can also set a `default_locale` (`en`, `ja`, or `vi`) for their repos' comments.

### `[[chatops.channels]]`

Optional Slack and Microsoft Teams webhook notifications (each webhook URL is stored as a secret, never inline).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `kind` | `"slack"` \| `"teams"` | *(required)* | Target chat platform (Slack Block Kit or Teams Adaptive Card / Workflows). |
| `webhook_env` | `string` | *(required)* | Secret name in `[secrets]` holding the incoming webhook URL. |
| `tenants` | `string[]` | `[]` | Restrict notifications to these tenant slugs (empty = all tenants). |
| `repos` | `string[]` | `[]` | Restrict notifications to these repo slugs (empty = all repos). |
| `events` | `string[]` | *(all)* | Filter events: `"pr_opened"`, `"diagnosed"`, `"p1_stopped"`, `"budget"`. |

### `[github_app]`

Enables the GitHub App integration ([ADR 0017](adr/0017-github-app.md)) for repos using `[settings.app]`. Omit to use only `[settings.fork]` tokens.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `app_id` | `u64` | `None` | GitHub App numeric ID (set **either** `app_id` **or** `client_id`, not both). |
| `client_id` | `string` | `None` | GitHub App client ID (GitHub's preferred JWT issuer). |
| `api` | `string` | `"https://api.github.com"` | GitHub API root (set to `"https://<host>/api/v3"` for GitHub Enterprise Server). |
| `private_key_env` | `string` | `"AEGIS_GITHUB_APP_PRIVATE_KEY"` | Secret name holding the App's PEM private key. |
| `webhook_secret_env` | `string` | `"AEGIS_GITHUB_APP_WEBHOOK_SECRET"` | Secret name holding the App's webhook HMAC secret. |

### Standard Instance Secret Names

| Secret Name | Used By | Purpose |
| :--- | :--- | :--- |
| `AEGIS_DATABASE_URL` | All roles | PostgreSQL connection string (`postgres://...`). |
| `AEGIS_SESSION_KEY` | `api`, `all` | ≥ 32 random bytes for signing dashboard session/review timestamps. |
| `AEGIS_OIDC_CLIENT_SECRET` | `api`, `all` | OIDC client secret when `[auth.oidc]` is configured. |
| `AEGIS_GITHUB_WEBHOOK_SECRET` | `api`, `all` | HMAC secret for token-path GitHub webhooks. |
| `AEGIS_GITLAB_WEBHOOK_TOKEN` | `api`, `all` | Secret token for GitLab webhooks. |
| `AEGIS_BITBUCKET_WEBHOOK_SECRET` | `api`, `all` | HMAC-SHA256 secret for Bitbucket Cloud webhooks. |
| `AEGIS_BITBUCKET_DC_WEBHOOK_SECRET` | `api`, `all` | HMAC-SHA256 secret for Bitbucket Data Center webhooks. |
| `AEGIS_AZURE_DEVOPS_WEBHOOK_SECRET` | `api`, `all` | Basic auth password or `X-Aegis-Webhook-Secret` value for Azure DevOps service hooks. |
| `AEGIS_GITHUB_COMMENT_TOKEN` | `api`, `worker`, `all` | Token for commenting on upstream GitHub issues (token path). |
| `AEGIS_GITLAB_COMMENT_TOKEN` | `api`, `worker`, `all` | Token for commenting on GitLab issues/MRs and checking permissions. |
| `AEGIS_BITBUCKET_COMMENT_TOKEN` | `api`, `worker`, `all` | Token for checking Bitbucket Cloud permissions and commenting on PRs. |
| `AEGIS_BITBUCKET_DC_COMMENT_TOKEN` | `api`, `worker`, `all` | Token for checking Bitbucket Data Center permissions and commenting on PRs. |
| `AEGIS_AZURE_DEVOPS_COMMENT_TOKEN` | `api`, `worker`, `all` | PAT (or Entra client secret when `AEGIS_AZURE_DEVOPS_TENANT` + `AEGIS_AZURE_DEVOPS_CLIENT_ID` are set) for Azure DevOps writer checks and PR comments. |
| `AEGIS_GITHUB_APP_PRIVATE_KEY` | `api`, `worker`, `all` | GitHub App PEM key (when `[github_app]` is set). |
| `AEGIS_GITHUB_APP_WEBHOOK_SECRET` | `api`, `all` | GitHub App webhook HMAC secret (when `[github_app]` is set). |

---

## 2. Mode Configuration (`config/*.toml`)

Each entry in `[modes]` points to a mode file defining the LLM provider, model tiers, residency policy, and sandbox defaults. In server mode, any `[repo]` and `[sonar]` sections in a mode file are ignored (registered repos supply their own).

### `[provider]` (Required)

Tagged by `kind`:

| `kind` | Keys | Description |
| :--- | :--- | :--- |
| `"claude_api"` | `api_key_env` (default `"ANTHROPIC_API_KEY"`), `base_url` (optional) | Direct Anthropic Messages API. |
| `"bedrock"` | `region` (required, e.g., `"ap-northeast-1"`), `require_jp_profile` (required `bool`) | AWS Bedrock Runtime (requires binary built with `--features bedrock`). |
| `"local"` | `base_url` (required), `api_key_env` (optional), `protocol` (`"ollama"` \| `"openai"`, default `"ollama"`) | Local or private-network inference server (Ollama, vLLM). |

### `[residency]`

Enforces data residency both at startup (fail-fast) and before every model request. Set **at most one** of `allowed_model_prefixes` or `local_only`.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `allowed_model_prefixes` | `string[]` | `None` | Every tier's model ID must start with one of these prefixes (e.g., `["jp."]`, `["eu."]`). |
| `local_only` | `bool` | `false` | Allows only `provider.kind = "local"` whose `base_url` resolves to loopback, RFC1918/link-local IP, dotless container name, `.local`/`.internal`/`.lan`/`.localhost`/`.home.arpa`, or `local_hosts`. |
| `local_hosts` | `string[]` | `[]` | Additional internal DNS hostnames accepted when `local_only = true` (e.g., `["vllm.corp.example"]`). |

*(Note: any mode named `customer-jp` or setting `require_jp_profile = true` automatically enforces the Japan guard: Bedrock in `ap-northeast-1` with `jp.*` models across all tiers.)*

### `[models.light]`, `[models.core]`, `[models.expert]` (Required)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *(required)* | Provider model ID or regional inference profile (e.g., `"jp.anthropic.claude-sonnet-..."`). |
| `effort` | `"low"` \| `"medium"` \| `"high"` | `None` | Optional extended thinking / reasoning effort parameter. |

### `[run]` (Required)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `state_dir` | `path` | *(required)* | Root directory for clones, job worktrees, AST maps, build caches, and JSON ledgers. |
| `pricing` | `path` | *(required)* | Path to model pricing table (e.g., `"config/pricing.toml"`). |
| `aci_bin` | `path` | *(sibling binary)* | Path to `aegis-aci` MCP server binary. |
| `step_timeout_s` | `u64` | `1800` | Per-gate-step execution timeout in seconds. |
| `max_tokens` | `u32` | `16000` | Max output tokens per model call. |
| `context_window` | `u64` | `200000` | Model context window size (batch observation collapse triggers at 60%). |
| `draft_prs` | `bool` | `true` | Open pull requests as drafts. |
| `open_prs` | `bool` | `true` | Push branch and open PR after passing gate (`false` for eval dry runs). |
| `sandbox` | `bool` | `false` | Execute gate steps inside isolated Docker containers (`true` in production). |
| `docker` | `string` | `"docker"` | Docker CLI binary name/path. |
| `sandbox_env` | `map<string,string>` | `{}` | Extra environment variables injected into gate containers (e.g., `CARGO_BUILD_JOBS = "2"`). |
| `sandbox_limits` | table | `memory_mb=8192`, `cpus=4`, `pids=4096`, `tmp_mb=1024` | Per-container resource caps (overridable by language profile). |
| `sandbox_runtime` | `string` | `None` | OCI runtime for untrusted code containers (`"runc"` or `"runsc"` for gVisor). |
| `egress_image` | `string` | `"aegis-sandbox-python"` | Image used for the pre-gate dependency fetch egress proxy (must contain Python 3). |
| `egress_ready_timeout_s` | `u64` | `30` | Timeout waiting for the egress proxy container to listen. |
| `tofu` | table | none | Where OpenTofu gets its providers (#760): `cli_config`, `mirror`, `plugin_cache`, absolute paths on the gate's host. See the OpenTofu bullet below. |
| `ledger` | `"json"` \| `"postgres"` | `"json"` | Ledger storage backend (`"postgres"` in server deployments). |

### `[budget]`, `[identity]`, `[codebase_memory]`

| Section & Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `budget.max_cost_usd` | `f64` | `4.0` | Default per-job USD cap for this mode. |
| `budget.max_model_calls` | `u32` | `None` | Override call cap across all languages (unset = language profile default: 40, or 80 for Rust). |
| `identity.name` / `identity.email` | `string` | *(required)* | Git commit author name and email for agent commits. |
| `codebase_memory.program` / `args` / `env` / `tools` | table | `None` | Optional Codebase-Memory MCP server (`{index_dir}` expands to `<state_dir>/index`). |

### `[memory.embedding]` (Optional, #655)

Enables semantic recall of repository and tenant memories via `pgvector`. Without `[memory.embedding]` (or on PostgreSQL without `pgvector`), recall uses the three lexical channels (paths, full-text, substring) only. The search is exact over the memories a repository may recall (its own and its tenant's shared ones), so it needs the `vector` extension but no vector index (#854): its cost grows with a repository's memories, not with the whole table.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `provider` | `ProviderConfig` | *(required)* | Embedding endpoint (`kind`: `"local"`, `"open_ai_compat"`, `"vertex_ai"`, or `"bedrock"`; `"claude_api"` and `"failover"` are rejected). |
| `model` | `string` | *(required)* | Embedding model ID or Azure deployment (e.g., `"nomic-embed-text"`, `"text-multilingual-embedding-002"`, `"amazon.titan-embed-text-v2:0"`). |
| `dimensions` | `u32` | *(required)* | Vector length (`1..=2000`). |
| `min_similarity` | `f32` | `0.5` | Minimum cosine similarity (`0.0..=1.0`) for a memory to be included. |

```toml
[memory.embedding]
model = "nomic-embed-text"
dimensions = 768
min_similarity = 0.5

[memory.embedding.provider]
kind = "local"
base_url = "http://ollama:11434/v1"
```

**Embedding Residency Rules:**
- The embedding endpoint is checked against `[residency]` (`allowed_regions` or `local_only`) just like the chat provider.
- A `customer-jp` mode (or `require_jp_profile = true`) only accepts Bedrock in `ap-northeast-1` or a `local` endpoint on the deployment's network.
- If `[residency]` only sets `allowed_model_prefixes` (without `allowed_regions`), cloud embedding endpoints are rejected; add `allowed_regions` for the endpoint's region or use a `local` endpoint.

### Example: EU Residency Mode (`customer-eu.toml`)

```toml
[provider]
kind = "bedrock"
region = "eu-central-1"
require_jp_profile = false

[residency]
allowed_model_prefixes = ["eu."]

[models.light]
id = "eu.anthropic.claude-haiku-5-5-v1:0"

[models.core]
id = "eu.anthropic.claude-sonnet-5-5-v1:0"

[models.expert]
id = "eu.anthropic.claude-opus-5-5-v1:0"
effort = "high"

[run]
state_dir = "/srv/aegis/state-eu"
pricing = "config/pricing.toml"
sandbox = true
ledger = "postgres"

[identity]
name = "aegis-bot"
email = "aegis-bot@example.com"
```

---

## 3. Repository Settings (`repos.config` / `[settings]`)

Stored as JSONB in `repos.config` (registered via `aegis-server repo add`, `add-repo.sh`, or the admin dashboard). Top-level repository metadata (`slug`, `url`, `default_branch`, `language`, `mode`, `max_concurrent_jobs`, `tenant`) lives in table columns; the fields below live inside `[settings]` (or `repos.config`).

### 3.1. Forge Connection (Exactly one of `fork` or `app` is required)

- **`[settings.fork]`** (Token / Service Principal path — GitHub, GitLab, Bitbucket, Azure DevOps):
  - `platform`: `"github"` (default), `"gitlab"`, `"bitbucket"`, `"bitbucket-dc"`, or `"azure-devops"`
  - `owner`, `name`: fork (or upstream) repository/project path (for Bitbucket DC: project key & repo slug; for Azure DevOps: project name & repo name, spaces allowed verbatim)
  - `api`: API root (default `"https://api.github.com"`; required for GitLab e.g. `"https://gitlab.com/api/v4"`, Bitbucket Cloud `"https://api.bitbucket.org/2.0"`, Bitbucket DC `"https://<host>/rest/api/1.0"`, Azure DevOps `"https://dev.azure.com/<org>"` or `"https://<host>/tfs/<collection>"`)
  - `token_env`: secret name holding the bot/project token or Entra client secret (must start with `<TENANT>_` for non-default tenants)
  - `push_to_local`: optional local bare repo path for dry runs
  - `entra` (`[settings.fork.entra]` / `[repo.fork.entra]`, Azure DevOps only): optional Microsoft Entra service principal (`tenant`, `client_id`, optional `authority` defaulting to `"login.microsoftonline.com"`)
- **`[settings.app]`** (GitHub App path — [ADR 0017](adr/0017-github-app.md), GitHub only):
  - `api`: optional GitHub Enterprise Server API root (defaults to `[github_app].api`). No secret name is needed.

### 3.2. Language, Monorepo & Policy Settings

Supported `language` values: `python`, `rust`, `go`, `typescript`, `java`, `csharp`, `php`, `kotlin` (`profiles/kotlin.toml`, Gradle-based, #586), and the infrastructure-as-code profiles `opentofu` and `helm` ([ADR 0021](adr/0021-iac-maintenance-profile.md), #758).

- **Kotlin & Multi-Project Gradle Builds (#648, #649):** The `kotlin` profile runs `repro_test` (`gradle ... test --tests {test}`) across multi-project Gradle builds without failing on subprojects that do not contain the target test class, and caches `.gradle` and `.kotlin` per-build directories (including `build-logic/`).
- **OpenTofu and Helm (#758):** the `opentofu` and `helm` profiles run their gate steps through `aegis-tofu-check` and `aegis-helm-check` (in `docker/opentofu` and `docker/helm`, on the `PATH` when the gate runs on the machine). Their sandbox images (#759), `aegis-sandbox-opentofu` and `aegis-sandbox-helm` (`docker build -t aegis-sandbox-opentofu docker/opentofu`, likewise `docker/helm`; in each release next to the other sandboxes), hold pinned OpenTofu 1.10.7, Helm 4.3.1, kubeconform 0.8.0 and Checkov 3.4.3, no cloud CLI and no credentials (`AWS_EC2_METADATA_DISABLED=true`). The Helm image bakes in the strict schemas of Kubernetes v1.34.12 (`KUBECONFORM_SCHEMAS`), so `helm template | kubeconform` needs no network; outside it, `aegis-helm-check` uses kubeconform's default location and cache. CI builds both and runs the gate's steps in them with `--network none` on the `eval/iac/` fixtures (`scripts/check-iac-images.sh`). `opentofu` reads `test_output = "tofu_plan_json"`: Checkov's findings, failing `tofu test` runs and every resource the plan destroys or replaces (`plan::<address>::delete|replace`); a patch whose plan destroys or replaces a resource the base's plan does not fails. The plan runs against the state named by `[repo] tofu_state` in a mode configuration (#745): a file on the gate's host, outside the repo, such as one `tofu state pull` took from a read-only backend. The gate copies it into its own work directory (mode 0600), mounts it read-only in its sandboxes at `/aegis-tofu-state` and names it in `AEGIS_TOFU_STATE`; the agent never sees it, and a path inside `repo.path` is refused. The plan the check prints keeps each resource's address, actions and the attributes that force a replacement (`replace_paths`), never a value. Without `tofu_state` the plan runs from an empty state, unless `gate.test` passes `--state FILE`. A repo registered through the server API cannot set `tofu_state` yet: a path on the gate's host is the operator's to name. Providers come from the deployment's `[run.tofu]` (#760), for the fetch and gate commands of every `opentofu` part: `mirror` is a filesystem mirror (`tofu providers mirror <dir>` for each platform the gate runs on), mounted read-only at the same path in the sandbox; without `cli_config` the gate writes a CLI configuration (`<state_dir>/tofu/tofurc`) that installs providers from it alone, so the registry is never asked. `cli_config` names one of the deployment's own instead (a `network_mirror`, whose host then goes in the repo's `fetch_hosts`), mounted read-only; the paths it names must be the same in the sandbox. `plugin_cache` is `TF_PLUGIN_CACHE_DIR`, kept across jobs and written by the fetch step alone. In the sandbox the gate sets `TF_CLI_CONFIG_FILE=/aegis-tofu/tofurc` and `TF_PLUGIN_CACHE_DIR=/aegis-tofu-plugins`; on the machine, the host paths. The profile's fetch runs `tofu init -lockfile=readonly`, so every provider from the mirror or the cache is checked against `.terraform.lock.hcl`'s hashes; `scripts/check-iac-images.sh` runs that fetch from a mirror with `--network none`. `helm` renders each chart with its first `ci/*-values.yaml`, released under the chart's directory name in a namespace of that name; `--values`, `--release` and `--namespace` change that. Both take a Checkov check id as the reproduction test. A stack or chart inside a repo of code is a `[[repo.dirs]]` entry with `language = "opentofu"` or `"helm"`. A repo that overrides `gate.test` sets `test_output` again. `*.tfstate*`, `*.tfvars`, `*.tfvars.json`, `*.tfbackend` and `backend.hcl` are hidden from the agent and protected; files under `.terraform/` and a chart's `charts/<subchart>/` are shown with the platform's tags broken.
- **Custom `gate.repro_ran` (#648):** Any repository overriding `gate.repro_test` with its own command can also set `gate.repro_ran` (a regex pattern matched against test output to verify that at least one test actually ran, e.g. `repro_ran = '(?m)^aegis-gradle RAN '`). Setting `gate.repro_test = false` drops the profile's `repro_ran` pattern.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `conventions` | `string` | `None` | Repository-specific coding/testing conventions appended to the system prompt. |
| `image` | `string` | `None` | Override the language profile's sandbox Docker image. |
| `overrides` | table | `{}` | Override commands/settings from `profiles/<lang>.toml` (`python`, `rust`, `go`, `typescript`, `java`, `csharp`, `php`, `kotlin`, `opentofu`, `helm`), e.g. `fetch`, `gate.test`, `gate.repro_test`, `gate.repro_ran`, `coverage`, `dependencies.upgrade`. |
| `dirs` | `DirConfig[]` | `[]` | Subdirectories using a different language profile (`path`, `language`, `overrides`, `hidden_test`). |
| `allowed_packages` | `string[]` | `[]` | Additional package names a patch is allowed to add. |
| `licenses` | `string[]` | `None` | Allowed dependency licenses (replaces `policies/licenses.toml`). |
| `ignored_advisories` | `string[]` | `[]` | Advisory IDs (`RUSTSEC-...`, `GHSA-...`) allowed through the audit step. |
| `budget` | `BudgetSection` | `None` | Per-repo override of `max_cost_usd` and `max_model_calls`. |
| `issue_trust` | `"any"` \| `"collaborators"` | `"any"` | Restrict who may trigger jobs by labeling an issue (also accepts `{ policy = "collaborators" }`; the table refuses other keys). A stored value that does not read is treated as `"collaborators"`, with a warning, never as `"any"` (#866). |
| `patch_scope` | table | defaults | Patch scope guards (`max_files`, `max_dirs`, `allow_test_deletion`, `allow_test_skips`, `enforce`). |
| `secrets.allow` | `SecretException[]` | `[]` | Exceptions for the gate's `secrets` step (`path` glob, optional `kinds[]`, required `reason` ≤ 200 chars). |
| `upgrade_recipes` | `UpgradeRecipe[]` | `[]` | Upgrade recipes a person approved (#753, ADR 0020): `name` (plain, unique), `version`, and `bumps` or a `command` (argv) or both. `bumps` (#754) are version bumps the platform makes itself, in order, before the command: `{ kind = "maven-parent", to = "3.0.2" }` (the project's `<parent>` version in `pom.xml`), `{ kind = "maven-property", name = "springdoc.version", to = "2.0.2" }` (a property of the project's `<properties>`), `{ kind = "cargo-major", name = "serde", to = "2" }` (`cargo add <name>@<to>` in each of `[dependencies]`, `[dev-dependencies]` and `[build-dependencies]` that declares it, which rewrites `Cargo.toml` and `Cargo.lock`; a dependency inherited from the workspace is refused). The pom edits change only the version's text; a version written as `${…}` is refused. An upgrade job names one recipe; the platform runs it in the root part's directory of the job's tree before the agent starts (through the fetch step's egress proxy when sandboxed), records the recipe, its version and the files it changed in the ledger (`pre_pass_ran`), and the gate holds the patch to the manifests, lockfiles and protected build files it wrote, byte for byte (`DependencyPolicy::UpgradeMajor`). The gate checks an upgrade job's tests in its own mode (#755, `TestMode::Upgrade`): the failure the recipe left in the tree stands for the reproduction, so no test has to fail on the base and `repro_test` is skipped unless the agent names regression tests, which must then pass with the patch. In exchange the whole test command must pass, with no base run to compare with (a test that fails once runs again, as elsewhere), and before it runs, the `test` step refuses a patch that deletes one of the base's test files (one moved under the same file name is kept) or leaves one with fewer tests or assertions, or more skip markers, than the base: the base's tests may change only to follow the upgrade. A registered repo's settings set it too (#809): there an upgrade job is queued when a maintainer approves a major End-of-Life upgrade (`POST /api/v1/repos/{id}/eol-upgrade` or the AMS page, with `approve_major = true` and `recipe = "<name>"`), as a job of source `upgrade` whose `issue_ref` is `upgrade:<recipe> <product> <cycle> <version>`; a repo with no recipe by that name gets the request refused, not a bug-fix job. A tracker label starts one too (#815): `<label>-upgrade:<recipe>` (`aegis-upgrade:boot-3` under the default trigger label `AEGIS_WEBHOOK_LABEL=aegis`) put on a GitHub or GitLab issue queues an `upgrade` job whose `issue_ref` is `upgrade:<recipe> <issue>` (`upgrade:boot-3 acme/shop#12`); the worker reads that issue as a bug-fix job reads its own, as untrusted text, and runs the recipe. Only the label's name is honoured. The person who put the label on, not the issue's author, must be able to write to the repo (the issue's author is checked too under `issue_trust = "collaborators"`), and the recipe must be one of the repo's; otherwise the delivery is recorded `refused` with its reason and no job is made. The label delivered again while the job is live answers `already_queued`. An unapproved or minor EOL upgrade stays a CVE-lane raise. An upgrade job's PR lists, under a warning, the changed source files of the parts the gate checked that no test reaches (#756): a file the coverage report does not name ("no test loaded it"), or one where none of its changed lines that run code ran (with those lines). Test files and files without the profile's source extensions are left out. It reads LCOV, Cobertura and JaCoCo reports; with no report (coverage off, or a Go or OpenCover profile) the PR says it is not known, so keep `coverage` on for repos with upgrade recipes. A library's release is rolled out to the repos that use it as an upgrade campaign (#757): `POST /api/v1/campaigns` with `name`, `library_repo`, `library`, `from_version`, `to_version`, `recipe` (approved by every consumer repo), `consumers` (repo ids, in order) and `budget_usd`, and optionally `library_recipe` to queue the library repo's own upgrade job (without it, people make the library's PR). The caller maintains every repo of it, and `budget_usd` must cover each job at its cap (`[budget] max_cost_usd`). When the library's PR is merged, its forge's webhook marks the campaign; once a person has published the release, `POST /api/v1/campaigns/{id}/publish` (or the button on `/campaigns`) queues one `upgrade` job per consumer repo, `issue_ref` `upgrade:<recipe> <library> <from> <to> campaign-<id>`, if what the library's job left of the ceiling covers them all. A consumer whose repo's month is spent gets its job recorded cancelled; the others run. `GET /api/v1/campaigns[/{id}]` and the `/campaigns` page show each job, its PR and what the campaign spent. aegis never merges or publishes. An eval issue names its recipe with `upgrade = "<name>"`. |

### 3.3. Ephemeral Database Sidecars (`[[settings.sidecars]]`)

Requires `run.sandbox = true` and `--sidecar-image <image>` on `aegis-docker-proxy` ([ADR 0013](adr/0013-ephemeral-database-sidecars.md)).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *(required)* | DNS hostname on the internal sidecar network (e.g., `"postgres"`, `"redis"`). |
| `image` | `string` | *(required)* | Allow-listed container image (e.g., `"postgres:16-alpine"`). |
| `user` | `string` | *(required)* | Non-root numeric `uid:gid` (e.g., `"70:70"` for Postgres Alpine, `"999:999"` for Redis). |
| `env` | `map<string,string>` | `{}` | Container environment variables (e.g., `POSTGRES_PASSWORD`). |
| `tmpfs` | `string[]` | `[]` | Writable tmpfs directories owned by `user` (e.g., `["/var/lib/postgresql/data"]`). |
| `ready` | `string[]` | *(required)* | Readiness probe command run inside the sidecar's network namespace. |
| `ready_timeout_s` | `u64` | `60` | Readiness probe timeout in seconds. |
| `localhost` | `bool` | `false` | Run test steps in this sidecar's network namespace so tests reach it on `localhost` (at most one per repo). |
| `test_env` | `map<string,string>` | `{}` | Environment variables injected into test steps (e.g., `DATABASE_URL`). |
| `memory_mb` / `cpus` | `u64` / `u32` | `1024` / `2` | Optional resource caps for the sidecar container. |

### 3.4. Diagnosis Lane, SonarQube, Trackers & APM

- **`[settings.triage_lane]`** (Off by default; [ADR 0012](adr/0012-triage-and-diagnostic-lane.md)):
  - `categories`: subset of `["ops_or_config", "data_issue", "needs_info"]` (`code_bug` is forbidden).
  - `min_confidence`: `f64` in `0.0..=1.0` (default `0.8`).
- **`[settings.sonar]`** & **`[settings.sonar_poll]`**:
  - `sonar`: `url`, `token_env`, `project_key`, optional `organization` (SonarCloud), `pull_request` (default `true`), `scanner`, `scanner_image`, `network` (default `"bridge"`), `wait_s` (`600`), `poll_s` (`3`), `properties`.
  - `sonar_poll`: `every_s`, severity/type filters for automated Sonar alert batching.
- **`[settings.tracker]`** (Tagged by `kind`):
  - `"jira"`: `url`, `deployment` (`"cloud"` \| `"data-center"`), `user` (Cloud email; omit for Data Center PAT), `token_env`, `jql`, optional `pr_transition`.
  - `"backlog"`: `url`, `token_env`, `project_ids`, optional `status_ids`, `issue_type_ids`, `category_ids`, `keyword`, `pr_status_id`.
  - `"jsm"` (Jira Service Management): `url`, `deployment`, `user`, `token_env`, `jql`, optional `service_desk_id`, `sla_field`, `pr_transition`, `diagnosis_transition`, `internal_comments` (default `true`).
  - `"servicenow"`: `url`, optional `user`, `token_env`, `table` (default `"incident"`), `query` (`sysparm_query`), optional `pr_state`, `diagnosis_state`, `work_notes` (default `true`).
- **`[settings.apm]`** (Read-only production telemetry enrichment, tagged by `kind`):
  - `"sentry"`: `url`, `organization`, optional `project`, `token_env`.
  - `"datadog"`: `url`, `token_env` (`DD-API-KEY`), `app_key_env` (`DD-APPLICATION-KEY`), optional `service`, `env`.

### Example: Enterprise Repository Registration File

```toml
slug = "acme-orders"
url = "https://github.com/acme/orders"
default_branch = "main"
language = "java"
mode = "customer-jp"
max_concurrent_jobs = 2
tenant = "acme"

[settings.app]

[settings.issue_trust]
policy = "collaborators"

[settings.triage_lane]
categories = ["ops_or_config", "needs_info"]
min_confidence = 0.85

[[settings.sidecars]]
name = "postgres"
image = "postgres:16-alpine"
user = "70:70"
env = { POSTGRES_PASSWORD = "test", POSTGRES_DB = "orders_test" }
tmpfs = ["/var/lib/postgresql/data", "/var/run/postgresql"]
ready = ["pg_isready", "-h", "localhost", "-U", "postgres"]
test_env = { DATABASE_URL = "postgres://postgres:test@postgres:5432/orders_test" }

[[settings.secrets.allow]]
path = "src/test/resources/fixtures/*"
kinds = ["aws-access-key"]
reason = "Synthetic test fixture key used by unit tests"

[settings.tracker]
kind = "jsm"
url = "https://acme.atlassian.net"
deployment = "cloud"
user = "aegis-bot@acme.example"
token_env = "ACME_JSM_TOKEN"
jql = 'project = OPS AND labels = aegis AND status = "Waiting for support"'
internal_comments = true
```

---

## 4. Validating Configuration Before Going Live

1. **Dry-check repository readiness** before registering a repo:
   ```bash
   docker compose exec aegis aegis check-repo --config .workspace/preflight/<slug>.toml
   ```
   Verifies language profile, lockfiles, sandbox image, egress dependency fetch, sidecars, and baseline tests under `--network none`.
2. **Startup fail-fast checks:** `aegis-server` validates all `[secrets]`, `[modes]` residency rules, `[github_app]`, `[auth.oidc]`, and `[[chatops.channels]]` before accepting requests or claiming jobs.
3. **Further reading:** [Adding Repositories](runbook/repos.md) · [On-Premise Runbook](runbook/on-premise.md) · [Tenants](runbook/tenants.md) · [AWS Runbook](runbook/README.md)
