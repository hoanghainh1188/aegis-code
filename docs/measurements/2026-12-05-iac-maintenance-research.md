# Nghiên cứu bảo trì Infrastructure as Code (OpenTofu/Terraform, Helm) với plan và policy làm oracle (#725)

- Ngày đo: 2026-12-05
- Issue: #725 (liên quan: [ADR 0004](../adr/0004-multi-language-profiles.md), [ADR 0007](../adr/0007-on-premise-deployment.md), [ADR 0009](../adr/0009-prompt-injection-threat-model.md), [ADR 0011](../adr/0011-ams-direction.md), [ADR 0021](../adr/0021-iac-maintenance-profile.md))
- Máy đo: macOS (`arm64`), OpenTofu `v1.13.11`, Helm `v4.3.2`

## Phạm vi và phương pháp

Nghiên cứu đánh giá khả năng mở rộng `aegis-code` sang bảo trì Infrastructure as Code (OpenTofu/Terraform, Helm, manifest Kubernetes) cho các tác vụ AMS lặp lại: sửa vi phạm policy (Checkov/Conftest), nâng cấp phiên bản provider/chart, và sửa drift cấu hình trong git.

**Giới hạn môi trường đo:** Tương tự [báo cáo #454](2026-11-15-sidecar-golden-master.md) và [báo cáo #724](2026-12-05-upgrade-lane-research.md), môi trường hiện không có `ANTHROPIC_API_KEY` hợp lệ (HTTP 401), nên lượt đo này kiểm chứng **các oracle tất định** (`tofu fmt`, `tofu validate`, `tofu plan -detailed-exitcode` + `tofu show -json`, `helm lint`, `helm template`, luật policy K8s) trên repo thật (`deploy/tofu`, `deploy/helm/aegis` của chính `aegis-code`) và 2 bộ fixture; số đo tỉ lệ PR xanh và chi phí LLM thật trên repo IaC công khai sẽ đo bổ sung khi có API key hợp lệ.

---

## 1. Định nghĩa oracle cho từng loại IaC

Nguyên tắc bất biến: **Gate chỉ chạy `plan` / `validate` / `template` / `policy` hoàn toàn offline (`--network none`), tuyệt đối không bao giờ có credential để `apply`.**

| Loại IaC | Format | Lint / Schema | Plan / Render Oracle | Policy Oracle |
| :--- | :--- | :--- | :--- | :--- |
| **OpenTofu / Terraform** | `tofu fmt -check -recursive` | `tofu validate -no-color` + `tflint` | `tofu test` (mock provider, như [`deploy/tofu/check.sh`](../../deploy/tofu/check.sh)) + `tofu plan -detailed-exitcode -refresh=false -out=tfplan` trên backend `local` giả + phân tích `tofu show -json tfplan` để chặn mọi action `["delete"]` hoặc `["delete", "create"]` ngoài ý muốn | `checkov -d . -o json` hoặc `conftest test tfplan.json` (OPA/Rego) |
| **Helm / Kubernetes** | `prettier` / `yamlfmt` (tuỳ chọn) | `helm lint` | `helm template <release> <chart> -f values-test.yaml \| kubeconform -strict -summary` | `checkov -f rendered.yaml -o json` hoặc `conftest test rendered.yaml` |

---

## 2. Kết quả đo thực nghiệm trên repo thật và fixture

| Mục đo | Lệnh oracle | Kết quả | Thời gian | Ghi nhận chính |
| :--- | :--- | :---: | ---: | :--- |
| `aegis-code/deploy/tofu` | `tofu fmt -check -recursive` | Pass (`rc=0`) | `178 ms` | Định dạng chuẩn, sẵn `check.sh` dùng `AWS_ACCESS_KEY_ID=offline-plan` và `AWS_EC2_METADATA_DISABLED=true` |
| `aegis-code/deploy/helm/aegis` | `helm lint` | Pass (`rc=0`) | `134 ms` | Chart hợp lệ cú pháp |
| `aegis-code/deploy/helm/aegis` | `helm template` (không có `-f values-test.yaml`) | Fail (`rc=1`) | `29 ms` | Chart có biến `required` bắt buộc phải khai báo file `values` mẫu trong `RepoConfig` |
| `tofu-plan-oracle` (state local, không credential) | `tofu init` + `validate` + `plan` (bản vá sạch) | Pass (`rc=0`) | `106 ms` | `resource_changes`: `[["no-op"]]` |
| `tofu-plan-oracle` (nâng major `db_engine_version` `16.4→17.0`) | `tofu plan -detailed-exitcode` + `tofu show -json` | **Phát hiện phá huỷ** (`rc=2`) | `27 ms` | Bắt chính xác `actions: ["delete", "create"]` trên `terraform_data.primary_db` chỉ trong `27 ms` mà không cần bất kỳ cloud credential nào |
| `helm-policy-fixture` (trước sửa) | `helm lint` + `helm template` + kiểm tra 4 luật CIS/Checkov | `lint` pass, **4 vi phạm policy** | `60 ms` | `helm lint` không bắt được lỗi bảo mật (`CKV_K8S_11`, `CKV_K8S_20`, `CKV_K8S_22`, `CKV_K8S_23`) → bắt buộc phải có bước Policy Oracle |
| `helm-policy-fixture` (sau sửa) | `helm lint` + `helm template` + kiểm tra policy | Pass (**0 vi phạm**) | `50 ms` | Toàn bộ manifest hợp lệ và sạch vi phạm |

---

## 3. Phác thảo profile IaC theo ADR 0004 và độ tương thích với `aegis-lang`

Kiểm tra cấu trúc `Profile` hiện tại trong [`crates/aegis-lang/src/profile.rs`](../../crates/aegis-lang/src/profile.rs):
- **Tương thích sẵn (~85%):** `detect` (`markers = ["*.tf", "Chart.yaml"]`, `extensions = ["tf", "tfvars", "yaml", "tpl"]`), `edit.format` (`tofu fmt -`), `gate.format`, `gate.lint`, `gate.test`, `coverage: Option<Coverage>` (đã là tuỳ chọn, IaC để `None`), `dependencies.fetch` / `fetch_hosts` / `protected`, `sandbox`.
- **Cần mở rộng nhẹ (không cần loại profile hoàn toàn mới):**
  1. Thêm `Language::OpenTofu` và `Language::Helm` vào `crates/aegis-lang/src/language.rs`.
  2. Thêm 2 định dạng đầu ra vào `TestOutput`: `CheckovJson` (đọc danh sách `check_id + resource` fail để so sánh base vs patch, chỉ chặn vi phạm mới hoặc đếm số vi phạm đã sửa) và `TofuPlanJson` (đọc `resource_changes` và chặn mọi `delete` ngoài ý muốn trừ khi được duyệt).
  3. Hỗ trợ `repro_test` theo tên check (`checkov --check {test}` hoặc `tofu test -filter={test}`) để tái sử dụng nguyên vòng lặp xác minh hiện có.

Ví dụ khung `profiles/opentofu.toml`:
```toml
language = "opentofu"
display_name = "OpenTofu / Terraform"

[detect]
markers = ["*.tf", ".terraform.lock.hcl"]
extensions = ["tf"]

[edit]
format = ["tofu", "fmt", "-"]
stdin = true

[gate]
format = ["tofu", "fmt", "-check", "-recursive"]
lint = ["tofu", "validate", "-no-color"]
test = ["checkov", "-d", ".", "--output", "json", "--quiet"]
test_output = "checkov_json"

[dependencies]
manifests = ["*.tf"]
lockfiles = [".terraform.lock.hcl"]
fetch = ["tofu", "init", "-input=false", "-backend=false"]
fetch_hosts = ["registry.opentofu.org", "registry.terraform.io"]
protected = ["*.tfvars", "*.tfvars.json", "*.tfstate", "*.tfstate.backup", "backend.hcl"]
```

---

## 4. Phân tích rủi ro bảo mật

1. **Tải provider plugin khi `tofu init` (ADR 0007 on-premise):**
   - Trong môi trường on-premise không có Internet, bước `fetch` phải cấu hình `TF_CLI_CONFIG_FILE` trỏ tới `filesystem_mirror` hoặc `network_mirror` nội bộ; `.terraform.lock.hcl` ghi hash SHA-256 của từng provider nên gate xác minh tính toàn vẹn plugin.
   - Bước `gate` chạy trong container `--network none`, chỉ dùng cache provider đã lấy ở bước `fetch`.
2. **Secret trong `*.tfvars` và `.tfstate` (ADR 0009):**
   - Đưa `*.tfvars`, `*.tfvars.json`, `*.tfstate*`, `backend.hcl` vào danh sách `protected` và `is_sensitive_path` để agent không bao giờ đọc/ghi secret thật; `tofu plan` trong gate chỉ dùng file `example.tfvars` không chứa secret và backend `local` tạm.
   - Không bao giờ truyền cloud credential thật vào container gate (`AWS_EC2_METADATA_DISABLED=true`, fake access key cho offline plan).
3. **Prompt injection qua module / chart bên thứ ba (ADR 0009):**
   - `description` của variable/output, comment trong module registry, và `NOTES.txt` của Helm chart đều có thể chứa chuỗi đánh lừa LLM. Toàn bộ nội dung đọc từ module bên thứ ba hoặc output `plan`/`checkov` phải đi qua `redact` + `defang` như untrusted data, và bước `secrets` của gate vẫn quét toàn bộ patch trước khi mở PR.

Xem quyết định kiến trúc (CONDITIONAL GO) và ranh giới rõ ràng với ADR 0011 tại [ADR 0021](../adr/0021-iac-maintenance-profile.md).
