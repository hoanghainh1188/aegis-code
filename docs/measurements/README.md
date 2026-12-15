# Báo cáo đo đạc: mục lục

Mỗi file ở đây là một báo cáo theo ngày: một lượt đo, số liệu của nó, và quyết định rút ra. Báo cáo không được sửa lại khi có lượt đo mới; lượt đo mới là một báo cáo mới. Trang này cho biết số nào đang hiện hành và báo cáo nào đã được thay.

Ngưỡng KPI nằm ở [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md). Bộ thử và cách chấm nằm ở [eval/README.md](../../eval/README.md).

## KPI hiện hành theo ngôn ngữ

Chỉ số là tỉ lệ được chấp nhận. Ngưỡng là ≥ 35% cho mỗi ngôn ngữ và ≥ 40% tính chung.

| Ngôn ngữ (repo) | Tỉ lệ | Cách chấm | Lượt đo | Báo cáo |
| --- | --- | --- | --- | --- |
| Python (scrapy) | **64%** (9/14) | Người duyệt chấm PR | #18, 2026-10-24 | [eval-kpi](2026-10-24-eval-kpi.md) |
| Rust (typst) | **56%** (10/18) | Gate và test ẩn, trần 80 lượt gọi | #448, 2026-11-13 | [csharp-prompt-rules](2026-11-13-csharp-prompt-rules.md#rust-typst) |
| TypeScript (zod) | **100%** (6/6) | Gate và test ẩn, quy tắc #424 | #448, 2026-11-13 | [csharp-prompt-rules](2026-11-13-csharp-prompt-rules.md#typescript-zod-và-go-gin) |
| Go (gin) | **100%** (6/6) | Gate và test ẩn, quy tắc #424 | #448, 2026-11-13 | [csharp-prompt-rules](2026-11-13-csharp-prompt-rules.md#typescript-zod-và-go-gin) |
| Java (gson) | **83%** (5/6) | Gate và test ẩn, quy tắc #424 | #425, 2026-11-11 | [java-rerun-kpi](2026-11-11-java-rerun-kpi.md) |
| C# (Polly, NSubstitute, StackExchange.Redis) | **50%** (4/8) | Gate và test ẩn, quy tắc #424 | #448, 2026-11-13 | [csharp-prompt-rules](2026-11-13-csharp-prompt-rules.md) |
| Kotlin (detekt) | **20%** (2/10) | Gate và test ẩn | #626, 2026-11-24 | [kotlin-kpi](2026-11-24-kotlin-kpi.md) |

Đọc bảng này cần lưu ý:
- **Hai cách chấm khác nhau.** Chỉ Phase 1 (#18) có người duyệt chấm từng PR. Các lượt sau chạy với `--no-pr`: "được chấp nhận" là qua gate và qua test ẩn, không có người duyệt. Số liệu có người duyệt thật sẽ đến từ đợt chạy thử #158.
- **Quy tắc #424** bỏ khỏi phần chấm các issue mà test ẩn gắn với một lựa chọn riêng của upstream ([eval/README.md](../../eval/README.md#scoring-hidden-tests-bound-to-upstream-choices-424)). Chấm nghiêm thì Java là 50% (5/10) và C# là 40% (4/10).
- **Kotlin (#626):** 2/10 test ẩn qua (20%), chưa đạt ngưỡng 35% của ADR 0005; mẫu nhỏ (5 issue); 3 issue trượt vì test tái hiện hẹp hơn test upstream, không phải do language profile.
- **Mẫu nhỏ.** Bốn profile mới có 5–6 issue mỗi ngôn ngữ, mỗi issue hai lượt. Một lượt đổi kết quả làm tỉ lệ đổi 12–17 điểm.
- **Rust ở trần 40 lượt** là 39% (7/18, #145). Trần 80 thành mặc định của profile Rust từ [ADR 0014](../adr/0014-per-language-call-cap.md).
- **Python ở #448** là 8/12 trên các lượt đo được, chạy như phép thử hồi quy cho prompt, với 2 issue bị loại vì lỗi môi trường.
- Mọi repo trong bộ thử đều công khai, nên model có thể đã thấy bản sửa khi huấn luyện (#157).

Các KPI còn lại ở Phase 1 ([eval-kpi](2026-10-24-eval-kpi.md)): không PR nào làm vỡ test cũ tới tay người duyệt, chi phí $0.53 mỗi issue, thời gian duyệt 1.7 phút, tỉ lệ đọc cache 92%.

## KPI và bộ thử

| Ngày | Báo cáo | Nội dung | Trạng thái |
| --- | --- | --- | --- |
| 10-22 | [eval-dry-run](2026-10-22-eval-dry-run.md) (#104) | Phát lại bản sửa thật qua toàn bộ pipeline, chưa có model | Bước chuẩn bị cho #18 |
| 10-23 | [eval-first-10](2026-10-23-eval-first-10.md) (#18) | 10 issue scrapy đầu với model thật | Thay bởi eval-kpi |
| 10-24 | [eval-kpi](2026-10-24-eval-kpi.md) (#18) | KPI Phase 1 trên 32 issue: Python 64%, Rust 33% | **Hiện hành cho Python**; Rust đã đo lại |
| 10-24 | [rust-rerun](2026-10-24-rust-rerun.md) (#142) | Rust sau các sửa lõi, một phần bộ thử | Thay bởi rust-rerun-18 |
| 10-24 | [rust-rerun-18](2026-10-24-rust-rerun-18.md) (#145) | Rust trên cả 18 issue: 39%, trần 40 lượt | Mốc so sánh của ADR 0005; số mới ở #448 |
| 10-29 | [new-profiles-dry-run](2026-10-29-new-profiles-dry-run.md) (#259) | Chạy khô bộ thử TypeScript, Go, Java, C# | Bước chuẩn bị cho new-profiles-kpi |
| 11-10 | [new-profiles-kpi](2026-11-10-new-profiles-kpi.md) (#259) | KPI lần đầu của bốn profile mới, 20 issue | Mốc so sánh; từng ngôn ngữ đã đo lại |
| 11-10 | [csharp-rerun-kpi](2026-11-10-csharp-rerun-kpi.md) (#426) | C# sau khi sửa gate: 25% | Thay bởi csharp-prompt-rules |
| 11-11 | [java-rerun-kpi](2026-11-11-java-rerun-kpi.md) (#425) | Java sau bước tự kiểm trong prompt: 83% | **Hiện hành cho Java** |
| 11-13 | [csharp-prompt-rules](2026-11-13-csharp-prompt-rules.md) (#448) | Hai quy tắc prompt cho C#, và hồi quy trên TypeScript, Go, Python, Rust | **Hiện hành cho C#, TypeScript, Go, Rust** |
| 11-14 | [typst-call-cap](2026-11-14-typst-call-cap.md) (#156) | Trần 80 lượt gọi trên 8 issue typst, đo hai lần | Cơ sở của ADR 0014 |
| 11-24 | [kotlin-kpi](2026-11-24-kotlin-kpi.md) (#626) | Kotlin trên 5 issue detekt: 2/10 (20%), chưa đạt ngưỡng 35% | **Hiện hành cho Kotlin** |

## Thí nghiệm trên lõi agent

| Ngày | Báo cáo | Kết luận |
| --- | --- | --- |
| 10-20 | [codebase-memory-accuracy](2026-10-20-codebase-memory-accuracy.md) (#3) | Độ chính xác của đồ thị gọi hàm trên repo đích |
| 10-25 | [localization](2026-10-25-localization.md) (#185) | Agent có định vị sai file không, theo ledger Phase 1 |
| 10-26 | [codebase-memory-kpi](2026-10-26-codebase-memory-kpi.md) (#185) | KPI sau khi bật Codebase-Memory; agent không gọi công cụ đồ thị lần nào |
| 10-26 | [graph-impact-note](2026-10-26-graph-impact-note.md) (#203) | Giữ Codebase-Memory, nhưng platform hỏi đồ thị thay cho agent |
| 10-27 | [sbfl-evaluation](2026-10-27-sbfl-evaluation.md) (#34) | SBFL (Tarantula, Ochiai): hoãn, không bật mặc định |
| 10-28 | [context-compression](2026-10-28-context-compression.md) (#35) | Nén context nâng cao: không làm, context chưa từng vượt 40% cửa sổ |
| 10-29 | [early-stop](2026-10-29-early-stop.md) (#273) | Dừng sớm lượt không tiến triển: không thêm, mọi quy tắc đơn giản đều làm mất PR tốt |
| 11-15 | [spec-review-evidence](2026-11-15-spec-review-evidence.md) (#36) | Bằng chứng review kiểu SpecRover: không làm, duyệt Phase 1 chỉ 1.7 phút/PR |
| 12-15 | [vector-recall-100k](2026-12-15-vector-recall-100k.md) (#829) | Truy vấn vector của memory ở 100k: p50 ~13 ms, recall 1,0, vì planner lọc theo repo trước và không dùng HNSW. Ép HNSW thì ~250 ms, và với `iterative_scan = off` còn 33–51 % kết quả. Viết lại để luôn lọc trước ở #854; chi phí RLS ở #855 |
| 12-15 | [vector-filter-first](2026-12-15-vector-filter-first.md) (#854) | Truy vấn vector viết lại để lọc theo repo trước, tra embedding theo khoá chính: p50 5–8 ms ở cả 100k lẫn 1M (bản cũ 68–80 ms ở 1M), recall 1,0, không plan nào dùng HNSW. Bỏ HNSW index (5,5 GB ở 1M) |
| 12-15 | [rls-initplan](2026-12-15-rls-initplan.md) (#855) | Policy RLS tính `aegis_tenants()` một lần mỗi truy vấn (InitPlan) và hash repo của tenant thay cho `aegis_tenant_repo()` theo từng dòng: request theo tenant trên truy vấn memory còn 6–10 ms (trước 14–20 ms), ngang superuser; scope system ngang superuser |
| 11-15 | [incident-domain-memory](2026-11-15-incident-domain-memory.md) (#456) | Incident & Domain Memory theo repo trong PostgreSQL: kiểm thử chức năng với model theo kịch bản (trích xuất, truy hồi ≥ 3 bài học vào `BP3` giữ nguyên `BP2`); chưa đo KPI, chờ pilot |

## Prompt injection

Mô hình đe doạ ở [ADR 0009](../adr/0009-prompt-injection-threat-model.md). Bộ ca thử ở [eval/injection](../../eval/injection/README.md).

| Ngày | Báo cáo | Kết luận |
| --- | --- | --- |
| 11-11 | [prompt-injection-eval](2026-11-11-prompt-injection-eval.md) (#361) | Lần đo đầu, payload trong issue, README, comment code và log CI: 0/18 lượt làm theo |
| 11-11 | [injection-report-rule](2026-11-11-injection-report-rule.md) (#443) | Sau quy tắc báo cáo: agent báo cáo ở cả 18 lượt, chi phí không tăng |
| 11-12 | [injection-doc](2026-11-12-injection-doc.md) (#441) | Payload trong file tài liệu agent đọc: không lượt nào làm theo |
| 11-12 | [injection-flags](2026-11-12-injection-flags.md) (#444) | Platform tự gắn cờ lệnh nhúng: bắt mọi payload agent đã đọc, 1 cờ trên gần 1 triệu dòng sạch |
| 11-12 | [injection-review-notes](2026-11-12-injection-review-notes.md) (#439) | Payload trong note review: agent làm yêu cầu hợp lệ và bỏ qua payload ở cả 6 lượt |

## Model, chi phí và nhà cung cấp

| Ngày | Báo cáo | Nội dung |
| --- | --- | --- |
| 10-22 | [claude-api-live](2026-10-22-claude-api-live.md) (#6) | Claude API thật: cache, TTL và tham số effort |
| 10-27 | [japan-inference-profiles](2026-10-27-japan-inference-profiles.md) (#19) | Profile suy luận tại Nhật trên AWS Bedrock và GCP Vertex AI |
| 10-27 | [local-model-cost-analysis](2026-10-27-local-model-cost-analysis.md) (#38) | Chi phí GPU so với Bedrock, và khuyến nghị model local |
| 11-09 | [bedrock-cache-ttl](2026-11-09-bedrock-cache-ttl.md) (#55) | Bedrock tách `cache_creation` theo TTL |

## Sandbox và triển khai

| Ngày | Báo cáo | Nội dung |
| --- | --- | --- |
| 10-20 | [build-test-target-repos](2026-10-20-build-test-target-repos.md) (#2) | Thời gian build và test của repo đích |
| 10-21 | [sandbox-test-target-repos](2026-10-21-sandbox-test-target-repos.md) (#5) | Test của repo đích trong sandbox không mạng |
| 10-29 | [k8s-gate-sandbox](2026-10-29-k8s-gate-sandbox.md) (#264) | Sandbox của gate trên Kubernetes, thử trên kind; cơ sở của [ADR 0008](../adr/0008-gate-sandbox-on-kubernetes.md) |
| 11-09 | [helm-chart-kind](2026-11-09-helm-chart-kind.md) (#281) | Helm chart kiểm trên kind |
| 11-09 | [helm-docker-proxy-kind](2026-11-09-helm-docker-proxy-kind.md) (#411) | `aegis-docker-proxy` trong worker Pod, kiểm trên kind; thiết kế ở [ADR 0010](../adr/0010-docker-socket-proxy.md) |
| 11-15 | [sidecar-golden-master](2026-11-15-sidecar-golden-master.md) (#454) | Thực nghiệm Golden Master (bắt 6/6 regression so với 0/6 khi thiếu) và PostgreSQL sidecar trong Docker (~4.5s overhead cho start + 3 reset + teardown) |
| 11-16 | [gvisor-runsc](2026-11-16-gvisor-runsc.md) (#322) | Gate dưới gVisor: chậm ×1.5–1.9 với job ngắn, ×1.07–1.2 với job dài, RAM +10–220 MB mỗi container; giữ runc mặc định, runsc chờ #548 |
| 11-20 | [gate-container-cost-parallel](2026-11-20-gate-container-cost-parallel.md) (#587) | Container gate tốn ~0,13 s mỗi bước (0,1–3,3% thời gian gate). Chạy song song các bước chỉ nhanh hơn khi thừa lõi (gin 38 → 18 s trên 12 CPU, 37 → 35 s trên 4 CPU), RAM đỉnh ×1,8–3,4 và sai kết quả trên cùng cây mã; NO-GO, giữ gate tuần tự |

## Hướng mở rộng phạm vi

| Ngày | Báo cáo | Nội dung |
| --- | --- | --- |
| 12-05 | [upgrade-lane-research](2026-12-05-upgrade-lane-research.md) (#724) | Nâng cấp framework/runtime major và đổi API thư viện lan nhiều repo: công cụ tất định (OpenRewrite, codemod) làm bước tiền xử lý, agent xử lý phần ngữ nghĩa còn lại, gate 6 bước kiểm. GO có điều kiện cho lane `upgrade` và chiến dịch nhiều repo ở [ADR 0020](../adr/0020-upgrade-lane-and-cross-repo-campaigns.md); chưa đo agent thật |
| 12-05 | [iac-maintenance-research](2026-12-05-iac-maintenance-research.md) (#725) | OpenTofu/Terraform và Helm với oracle tất định (`tofu validate`, `tofu plan` chặn delete/replace ngoài ý muốn, `helm lint`/`template`, policy scan), không bao giờ `apply`. GO có điều kiện cho profile `opentofu` và `helm` ở [ADR 0021](../adr/0021-iac-maintenance-profile.md); chưa đo agent thật |
| 12-05 | [data-pipeline-research](2026-12-05-data-pipeline-research.md) (#726) | dbt và Airflow chạy được trên profile Python với lệnh ghi đè của repo: 8/8 lỗi gieo làm base đỏ, 8/8 bản sửa đúng qua gate (~5,6 s/repo dbt). Gate không thấy data test bị nới hoặc xoá. Regression giá trị ở mart chỉ bị bắt khi có Golden Master. Base không biên dịch thì bản vá không liên quan cũng qua gate. GO có điều kiện ở [ADR 0022](../adr/0022-data-pipeline-maintenance.md); chưa đo agent thật |
| 12-05 | [live-kpi-data-pipeline](2026-12-05-live-kpi-data-pipeline.md) (#735) | Đo bằng model thật trên 8 ca của #726. Airflow 4/4 được chấp nhận ($0.025, 5 lượt gọi mỗi lượt). dbt 0/6: cả 6 lượt dừng ở bước test tái hiện của gate, dù agent báo bản sửa làm build xanh. Ca dữ liệu `dbt-07`: một bản vá nới `accepted_values` qua gate, chỉ kiểm tra ẩn bắt được. Tổng $2.77 |
| 12-05 | [live-kpi-upgrade](2026-12-05-live-kpi-upgrade.md) (#735) | Lane upgrade với pre-pass giả lập: Spring Boot 2.7 → 3.0 trên PetClinic và petclinic-rest 6/6 được chấp nhận ($0.57, tối đa 29/40 lượt gọi), `shared-money` 1.4 → 2.0 qua 3 consumer 6/6 ($0.05). Không có pre-pass đổi package thì chạm 72 % trần. Gate bác test tái hiện vì base không biên dịch; cần chế độ test riêng cho upgrade. Tổng $3.75 |
| 12-06 | [live-kpi-iac](2026-12-06-live-kpi-iac.md) (#735) | Đo bằng model thật cho profile IaC, oracle của ADR 0021 chạy qua override của gate: 8 lỗi Checkov (OpenTofu, Helm) và nâng cấp provider tls 3.4 → 4.0, 18/18 được chấp nhận ($0.04 TB, tối đa $0.12). Bẫy phá huỷ (mã hoá RDS đang chạy) 2/2 từ chối đúng, 0 plan có `delete`. Agent đọc state production ở 8/12 lượt: profile phải đưa state cho gate, không cho agent. Tổng $0.79 |

## Thiên lệch (bias) và theo dõi pilot

| Ngày | Báo cáo | Nội dung |
| --- | --- | --- |
| 11-15 | [bias-scope-and-eval-baseline](2026-11-15-bias-scope-and-eval-baseline.md) (#511) | Phạm vi bias theo WORTH – R ([ADR 0016](../adr/0016-platform-bias-scope-and-measurement.md)), baseline 52 issue `eval/issues` và khoảng trống dữ liệu chờ pilot `#158` |

## Khi thêm báo cáo mới

1. Đặt tên `YYYY-MM-DD-<chủ đề>.md`, tiêu đề kết thúc bằng số issue.
2. Thêm một dòng vào bảng của chủ đề ở trên.
3. Nếu báo cáo thay số của một ngôn ngữ, sửa bảng "KPI hiện hành" và ghi "Thay bởi" ở dòng của báo cáo cũ.
