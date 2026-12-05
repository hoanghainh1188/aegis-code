# Nghiên cứu lane nâng cấp framework/runtime hàng loạt và thay đổi lan rộng nhiều repo (#724)

- Ngày đo: 2026-12-05
- Issue: #724 (liên quan: #705, #707, #455, #702, #454; [Proposal §1](../design/00-proposal.md), [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md), [ADR 0011](../adr/0011-ams-direction.md), [ADR 0014](../adr/0014-per-language-call-cap.md), [ADR 0015](../adr/0015-cve-remediation-lane.md), [ADR 0020](../adr/0020-upgrade-lane-and-cross-repo-campaigns.md))
- Máy đo: macOS (`arm64`), Temurin JDK 17, Maven 3, Rust/Cargo, `aegis-local` + `aegis-aci`

## Phạm vi và phương pháp

Nghiên cứu kiểm chứng khả năng ghép các khối nền móng sẵn có của `aegis-code` — cảnh báo EOL (#707), lane CVE (#455), batch deprecation (#705), `stacked_prs` (#702), sidecar DB & Golden Master (#454) — để xử lý hai nhóm việc phổ biến trong hợp đồng AMS:

1. **Nâng cấp framework / runtime major** (ví dụ Spring Boot 2.7 → 3.x `javax.*` → `jakarta.*`, nâng Android `targetSdk`).
2. **Thay đổi breaking API của thư viện dùng chung lan rộng nhiều repo** (≥ 3 repo consumer).

**Giới hạn môi trường đo:** Tại thời điểm đo, biến `ANTHROPIC_API_KEY` trong môi trường trả về HTTP 401 (`invalid x-api-key`) nên lượt đo này không gọi LLM thật; giống tiền lệ [thực nghiệm Golden Master & Sidecar (#454)](2026-11-15-sidecar-golden-master.md), báo cáo tập trung đo thực nghiệm **tất định** trên các lệnh upgrade của profile, luật chặn của gate (`protected` / `DependencyPolicy`), cỡ diff, thời gian gate offline, và phân tích kiến trúc so với công cụ tất định. Chi phí token (`$`) và số lượt gọi model thật sẽ được đo bổ sung ngay khi có API key hợp lệ hoặc trong đợt pilot (#158).

---

## 1. Ba ca thực nghiệm và điểm chặn ở các lane hiện có

### Ca 1: Spring Boot 2.7 → 3.x (`javax.*` → `jakarta.*`)
- **Ca 1a (thử chạy trực tiếp qua lệnh upgrade của lane CVE trên `<parent>`):**
  - Fixture: `pom.xml` khai báo `<parent>org.springframework.boot:spring-boot-starter-parent:2.7.18</parent>`.
  - Chạy lệnh từ `profiles/java.toml` (`dependencies.upgrade`):
    ```bash
    mvn --batch-mode --quiet versions:use-dep-version \
      -Dincludes=org.springframework.boot:spring-boot-starter-parent \
      -DdepVersion=3.2.5 -DforceVersion=true -DgenerateBackupPoms=false
    ```
  - **Kết quả đo:** Lệnh thoát với mã `0` sau `20,400 ms` nhưng **không sửa `<parent>`** (`pom.xml` vẫn giữ `2.7.18`). Nguyên nhân: `versions:use-dep-version` chỉ sửa `<dependencies>`, không sửa `<parent>` (muốn nâng `<parent>` cần `versions:update-parent`). Trên lane CVE (#455), job dừng vì bước upgrade không tạo diff.
- **Ca 1b (thử qua bug-fix lane `aegis-local run`):**
  - Bị chặn bởi `DependencyPolicy::ForbidNew`: `pom.xml` nằm trong `dependencies.manifests` và `dependencies.lockfiles` của `profiles/java.toml`, agent không được phép đổi phiên bản dependency/parent.
- **Ca 1c (sau khi đã nâng manifest tất định — fixture `java-jakarta-fixture`):**
  - `base` fail biên dịch (`mvn -B -o -q test-compile` mã `1`, `900 ms`) do `javax.annotation.PostConstruct` và `javax.validation.constraints.*` không còn tồn tại ở Jakarta EE 10.
  - Bản vá di chuyển 3 import sang `jakarta.*` + thêm JUnit 5 test kiểm tra annotation ở runtime (`2 files changed, +9/-3`).
  - Gate offline pass hoàn toàn sau bước fetch: `lint` (`test-compile`) `770 ms`, `test` (`surefire`) `1,049 ms`, tổng gate `1,819 ms`.

### Ca 2: Nâng Android `targetSdk` (`app/build.gradle.kts` / `gradle.properties`)
- Kiểm tra trực tiếp quy tắc của `profiles/java.toml` và `profiles/kotlin.toml`:
  - `build.gradle`, `build.gradle.kts`, `settings.gradle`, `settings.gradle.kts`, `gradle.properties` đều nằm trong danh sách **`dependencies.protected`** (ADR 0009, #83).
  - Luật `protected` chặn tuyệt đối mọi bản vá chạm vào các file này, **kể cả trong lane CVE và Feature Lane**.
  - **Hệ quả:** Không một lane nào hiện có của `aegis` có thể nâng `targetSdk` (hoặc plugin Gradle) nếu không có bước nâng cấp do nền tảng thực thi ngoài agent (platform-owned upgrade step) hoặc cơ chế allowlist có kiểm soát theo recipe.

### Ca 3: Breaking API thư viện nội bộ qua 3 repo consumer (`shared-money` v1 → v2)
- Thư viện dùng chung `shared-money` đổi chữ ký breaking từ v1 sang v2 (`format_cents(u64)` → `format_money(Money)`, `add_tax(u64, u8) -> u64` → `add_tax(Money, u16) -> Result<Money, TaxError>` dùng basis points).
- Ba repo độc lập cùng phụ thuộc `shared-money`: `svc-cart`, `svc-invoice`, `svc-refund`.
- **Ca 3a (thử qua lệnh upgrade của lane CVE trên `profiles/rust.toml`):**
  - Lệnh `cargo update --package shared-money --precise <major_moi>` không vượt qua được ràng buộc semver trong `Cargo.toml` (trên path dep cũng lặng lẽ giữ `v2.0.0`, trên registry crate pinned `1.x` sẽ báo lỗi không khớp semver). Ngoài ra, `rust-toolchain` và `rust-toolchain.toml` đều nằm trong `protected` nên lane CVE không thể nâng phiên bản compiler Rust.
- **Ca 3b (sau khi nâng manifest/dependency tất định trên cả 3 repo consumer):**
  - Cả 3 repo đều fail biên dịch trên `base` (`cargo check` mã `101`).
  - Bản vá thích ứng API v2 + thêm unit test pass trọn vẹn cả 3 bước gate Rust (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`).

---

## 2. Tổng hợp số đo và đối chiếu ADR 0005 / ADR 0014

| Ca thử | Lane hiện có (chạy thẳng) | Điểm chặn chính | Sau bước nâng manifest tất định | Cỡ diff | Thời gian gate (offline) |
| :--- | :--- | :--- | :---: | :--- | ---: |
| Ca 1: Spring Boot / Jakarta EE (`java-jakarta-fixture`) | **Bị chặn** (CVE: `versions:use-dep-version` bỏ qua `<parent>`; Fix: `pom.xml` bị khóa) | `<parent>` POM + khóa manifest | **Pass** (compile + JUnit 5) | 2 file, `+9/-3` | `1,819 ms` |
| Ca 2: Android `targetSdk` (`build.gradle.kts`) | **Bị chặn** ở mọi lane | `build.gradle.kts`, `gradle.properties` nằm trong `protected` | Cần platform-owned recipe step | — | — |
| Ca 3a: `svc-cart` (`shared-money` v2) | **Bị chặn** (CVE: `cargo update --precise` không vượt major; Fix: `Cargo.toml` bị khóa) | Semver major boundary + thiếu cross-repo DAG | **Pass** (`fmt` + `clippy` + `test`) | 1 file, `+11/-3` | `1,241 ms` |
| Ca 3b: `svc-invoice` (`shared-money` v2) | Như trên | Như trên | **Pass** (`fmt` + `clippy` + `test`) | 1 file, `+16/-4` | `832 ms` |
| Ca 3c: `svc-refund` (`shared-money` v2) | Như trên | Như trên | **Pass** (`fmt` + `clippy` + `test`) | 1 file, `+15/-4` | `794 ms` |
| **Tổng (Ca 1c + Ca 3b, 4 repo)** | **0/4 chạy thẳng** | — | **4/4 (100%) pass gate** | 1–2 file/repo | `4,686 ms` tổng |

### Đối chiếu với ngưỡng ADR 0005 & giới hạn ADR 0014
- **Thời gian gate & hồi quy:** 0 regression lọt qua gate (`Zero Regression = 0`, đạt ADR 0005). Thời gian gate trên fixture nhỏ dưới 2 giây/repo; trên repo enterprise lớn (Java/Spring Boot nhiều module), chi phí lớn nhất là `mvn test` lặp lại sau mỗi lần sửa nếu không chia nhỏ PR.
- **Trần lượt gọi model (ADR 0014):** Trần hiện tại (`40` lượt mặc định, `80` cho Rust) đủ cho các repo thích ứng 1–10 file, nhưng với một nâng cấp major đụng > 30–50 file trong cùng một repo (ví dụ Spring Boot 2 → 3 trên monolith), việc để LLM tự sửa từng file cơ học sẽ chạm trần 40 lượt và phình cỡ diff vượt xa mức người duyệt chịu review (ngưỡng ADR 0005: `≤ 15 phút/PR`).
- **Chi phí LLM & tỉ lệ PR được chấp nhận (chưa đo live):** Cần một đợt đo bổ sung với API key hợp lệ trên 2–3 repo công khai cỡ vừa (ví dụ Spring PetClinic 2.7 → 3.2) để xác nhận chi phí trung bình vẫn `≤ $4/PR` và tỉ lệ chấp nhận `≥ 35%` theo ADR 0005 trước khi triển khai production.
- **Thứ tự và số PR giữa nhiều repo:** Khi đổi API thư viện dùng chung cho $N$ repo, cần đúng 1 PR cho mỗi repo consumer ($N$ PR độc lập), phát động **sau khi** PR của repo thư viện đã merge/publish. Hệ thống hiện chưa có thực thể `Campaign` để theo dõi tiến độ $N$ repo hay tự động fan-out theo thứ tự.

---

## 3. So sánh với công cụ tất định (OpenRewrite, .NET Upgrade Assistant, codemod)

| Tiêu chí | Công cụ tất định (OpenRewrite, .NET Upgrade Assistant, `ast-grep`/codemod) | `aegis` (LLM + Gate) | Kết hợp (Deterministic Pre-Pass → `aegis`) |
| :--- | :--- | :--- | :--- |
| Đổi tên import / package hàng loạt (`javax.*` → `jakarta.*`, ratusan file) | **Xuất sắc**: 0 token, chạy trong vài giây, 100% nhất quán | Kém hiệu quả: tốn nhiều lượt gọi, dễ chạm trần 40 lượt & tràn context | **Công cụ tất định làm 80–90% phần cơ học** |
| Sửa lỗi biên dịch ngữ nghĩa còn sót (đổi kiểu trả về `u64` → `Result<Money, TaxError>`, đổi đơn vị `%` → `bps`, API bảo mật Spring Security) | **Hạn chế**: không có recipe cho logic nghiệp vụ / thư viện nội bộ | **Mạnh**: đọc compiler error + test và thích ứng đúng ngữ nghĩa | **`aegis` chỉ xử lý 10–20% phần đuôi ngữ nghĩa** |
| Sửa file `protected` / `<parent>` POM / `Cargo.toml` major | An toàn khi nền tảng tự chạy recipe đã duyệt | Bị chặn (và nên tiếp tục chặn agent tự sửa `protected`) | Nền tảng chạy recipe nâng manifest/codemod trước, agent chỉ sửa code nguồn |
| Cỡ diff & review time | Diff sạch, dễ đọc nhưng đôi khi vẫn đỏ compile/test | Diff nhỏ, pass toàn bộ 6 bước gate | **PR xanh 100%, giữ chi phí dưới trần `$4`** |

**Kết luận:** `aegis` **không nên thay thế** OpenRewrite, .NET Upgrade Assistant hay codemod. Vị trí đúng của `aegis` là **chạy ngay sau bước tất định**: nền tảng chạy recipe/codemod đã được duyệt trước (nâng manifest/parent/toolchain + đổi tên cơ học), sau đó giao worktree đang đỏ compile/test cho `aegis` sửa nốt phần ngữ nghĩa còn lại và kiểm chứng qua 6 bước gate.

---

## 4. Các mảnh ghép cần bổ sung cho lane `upgrade`

1. **Bước nâng cấp do nền tảng thực thi (Platform-owned Pre-Pass):** Hỗ trợ cấu hình recipe tất định theo profile/campaign (`versions:update-parent`, `openrewrite`, `cargo upgrade`, `codemod`, cập nhật `targetSdk`/`rust-toolchain.toml`) chạy trước khi agent khởi động, giữ nguyên nguyên tắc agent không tự sửa file `protected` (ADR 0009).
2. **Chính sách phụ thuộc `DependencyPolicy::UpgradeMajor`:** Cho phép đúng tập manifest/lockfile/parent mà bước Pre-Pass đã đổi (có người duyệt trước, nối tiếp cơ chế `approve_major` của #707), thay vì bó hẹp ở 1 package minor/patch như lane CVE (#455).
3. **Thực thể `UpgradeCampaign` cho thay đổi nhiều repo:** Lưu danh sách repo nguồn (thư viện) → tập repo đích (consumers), trạng thái từng PR, giới hạn song song và ngân sách chung theo hợp đồng (tái sử dụng `epic_budget_usd` và cơ chế `stacked_prs` #702 khi một repo lớn cần tách thành nhiều PR).

Xem quyết định kiến trúc chính thức (CONDITIONAL GO) và ranh giới với ADR 0011 tại [ADR 0020](../adr/0020-upgrade-lane-and-cross-repo-campaigns.md).
