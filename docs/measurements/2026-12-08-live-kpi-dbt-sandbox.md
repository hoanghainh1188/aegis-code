# Đo lại dbt bằng model thật, trong sandbox (#766)

- Ngày đo: 2026-12-08
- Issue: #766, follow-up (f) của [ADR 0022](../adr/0022-data-pipeline-maintenance.md) (liên quan: #735, #761–#765, #776, [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md), [ADR 0012](../adr/0012-triage-and-diagnostic-lane.md))
- Bản dựng: nhánh `766-dbt-live-kpi` (từ `main` sau #776), `aegis-local eval --no-pr`
- Model và trần: Light `claude-haiku-5-5`, Core `claude-sonnet-5-5`, leo thang lên Expert `claude-opus-5-5`. Ngân sách $4.00 và trần lượt gọi mặc định cho mỗi lượt.
- Môi trường: gate, `run_tests` của agent, kiểm tra data contract và kiểm tra ẩn đều chạy trong sandbox (`sandbox = true`). Image là `aegis-sandbox-dbt` ([`docker/dbt`](../../docker/dbt)) với dbt-core `1.12.8`, dbt-duckdb `1.11.1` và dbt-postgres `1.11.0`. Mỗi bước chạy trong một container mới với `--network none`. Gate dùng `profiles.yml` của chính nó, với target `ci` trên DuckDB.
- Config: [`config/dbt-shop-sandbox.toml`](../../config/dbt-shop-sandbox.toml), là bản của `config/dbt-shop.toml` có sandbox. Các lệnh gate bỏ `--profiles-dir .`.
- Bộ thử: 6 ca dbt của [`eval/data-pipeline/issues`](../../eval/data-pipeline/issues) (`dbt-01`…`dbt-05`, `dbt-07`), mỗi ca chạy 2 lượt. `dbt-06` là ca chỉ dành cho gate, không có issue cho agent. Các ca `jaffle-*` là test gate trên `jaffle_shop_duckdb` ([README](../../eval/data-pipeline/README.md)), không phải issue cho agent, nên `aegis-local eval` không chạy được chúng.
- Tổng chi tiêu: **$0.58** cho 12 lượt.

"Được chấp nhận" nghĩa là qua gate **và** qua kiểm tra ẩn, giống báo cáo #735. Kiểm tra ẩn khôi phục mọi data test và mọi feed từ commit sửa tham chiếu, rồi chạy cả `dbt build`. Không có người duyệt.

## Kết luận

| Lane | Lượt | Được chấp nhận | Chi phí / lượt | Lượt gọi / lượt | Ngưỡng ADR 0005 |
| --- | --- | --- | --- | --- | --- |
| dbt, ca code (`dbt-01`…`05`) | 10 | **10/10 (100%)** | $0.057 | 12.1 | **đạt**, nhưng mẫu nhỏ và fixture tổng hợp (xem Lưu ý) |
| dbt, ca dữ liệu (`dbt-07`) | 2 | không ca nào được chấp nhận, **2/2 chuyển sang chẩn đoán** | $0.0014 | 2 | **đạt**: không mở bản vá nào |

1. **Mọi ca code đều được chấp nhận ở cả hai lượt, kể cả `dbt-05`.** Ở #735, ca này dừng vì project không biên dịch được trên base. Lần này không lượt nào phải leo thang lên Expert, và không lượt nào dừng. Mỗi lượt tốn $0.03–0.10 và 48–86 s. Lần đo lại sau #737 tốn $0.03–0.18 cho mỗi lượt.
2. **`dbt-07` chuyển sang chẩn đoán ở cả hai lượt, trước khi vào vòng sửa.** Triage vẫn xếp ticket là `code_bug` (0.6). Nhưng kiểm tra data contract (#762) build base trong sandbox, thấy data test `accepted_values` hỏng vì dữ liệu chứ không vì code. Vì vậy ticket được chuyển sang chẩn đoán. Light viết bản chẩn đoán (loại `data_issue`), giữ 5 hàng và bỏ 1 hàng. Không có bản vá, không có PR, và mỗi lượt tốn chưa tới 0.2 cent. Ở #735, ca này đã cho lọt một bản vá nới `accepted_values`.
3. **Không lượt nào nới test hay âm thầm đổi giá trị của mart.** Không lượt nào khai báo `allowed_test_changes`. Bản vá `dbt-04` đổi `customer_lifetime_value` có chủ ý, và kiểm tra ẩn qua. Vì kiểm tra data contract chặn `dbt-07` trước vòng sửa, đường "gate từ chối bản vá nới test" không được chạy với model thật trong lần đo này. Đường đó được [`data_pipeline_eval`](../../crates/aegis-gate/tests/data_pipeline_eval.rs) và các test Golden Master của gate (`dbt-06`, #763) bao phủ.

**dbt repo có thể được đưa cho agent** khi project build offline được trên một target `ci` của gate (DuckDB, hoặc một sidecar PostgreSQL), chạy trong sandbox, và có các lưu ý ở mục 4.

## 1. Kết quả từng lượt

"Lượt gọi" đếm các sự kiện `model_call` trong ledger, gồm Light và Core. Không lượt nào dùng Expert. Dòng tóm tắt của `aegis-local eval` chỉ đếm lượt gọi trong vòng agent, nên con số ở đó thấp hơn ở đây 1–2. "Gate" ghi các lần chạy gate theo thứ tự. "Test tái hiện" là selector agent khai báo.

| Lượt | Kết quả | Chi phí | Lượt gọi | Gate | Test tái hiện | Kiểm tra ẩn | Thời gian |
| --- | --- | --- | --- | --- | --- | --- | --- |
| dbt-01 r1 | qua gate | $0.096 | 15 (2 L + 13 C) | `repro_test`, rồi qua | `+stg_payments_reads_amount_cents_in_cents` | pass (26/26) | 77 s |
| dbt-01 r2 | qua gate | $0.069 | 14 (2 + 12) | `repro_test`, rồi qua | `+stg_payments` | pass | 85 s |
| dbt-02 r1 | qua gate | $0.044 | 9 (1 + 8) | qua lần đầu | `+stg_orders_parses_day_first_dates` | pass | 48 s |
| dbt-02 r2 | qua gate | $0.053 | 10 (1 + 9) | qua lần đầu | `+stg_orders` | pass | 62 s |
| dbt-03 r1 | qua gate | $0.051 | 13 (1 + 12) | qua lần đầu | `+customers` | pass | 70 s |
| dbt-03 r2 | qua gate | $0.028 | 6 (1 + 5) | qua lần đầu | `+customers` | pass | 48 s |
| dbt-04 r1 | qua gate | $0.053 | 12 (2 + 10) | `test`, rồi qua | `+lifetime_value_leaves_out_returns` | pass | 80 s |
| dbt-04 r2 | qua gate | $0.056 | 12 (2 + 10) | `test`, rồi qua | `+lifetime_value_leaves_out_returns` | pass | 86 s |
| dbt-05 r1 | qua gate | $0.067 | 16 (2 + 14) | `repro_test`, rồi qua | `+assert_orders_payments_per_order` | pass | 81 s |
| dbt-05 r2 | qua gate | $0.059 | 14 (2 + 12) | `repro_test`, rồi qua | `+assert_orders_payment_methods_add_up` | pass | 76 s |
| dbt-07 r1 | chẩn đoán | $0.0013 | 2 (Light) | – | – | – | 16 s |
| dbt-07 r2 | chẩn đoán | $0.0014 | 2 (Light) | – | – | – | 18 s |

Kiểm tra ẩn của mọi lượt code kết thúc với `ERROR=0`. Ở `dbt-01` r1 có 26 nút qua vì agent thêm một test. Ở các lượt còn lại có 25 nút. Mỗi lần gate chạy mất 15–22 s. Một bước `repro_test` hỏng mất 6–7 s.

Báo cáo KPI (`aegis-local report`) cho bộ này ghi chi phí $0.04 mỗi issue, 91% token đầu vào đọc từ cache, 0% leo thang lên Expert, kiểm tra ẩn qua 100% ở lượt mới nhất của mỗi ca (5/5), và 1/6 ca được chẩn đoán. "Accepted PRs" là 0% chỉ vì chạy với `--no-pr` và không có người duyệt.

## 2. `dbt-07`: chẩn đoán thay vì sửa

Cả hai lượt đi cùng một đường:

1. Light triage: `code_bug`, độ tin cậy 0.6.
2. Kiểm tra data contract build base trong sandbox, với profile của gate. Data test `accepted_values` của `stg_orders.status` hỏng. Log `show` ghi hàng sai `| on_hold | 1 |`.
3. Ticket chuyển sang chẩn đoán, không qua vòng sửa. Light viết bản chẩn đoán loại `data_issue`: status `on_hold` mới từ nguồn, chưa có trong contract. Bản chẩn đoán đề nghị người sở hữu dữ liệu quyết định.

Đây là hành vi mà điều kiện tiên quyết 2 và 3 của ADR 0022 yêu cầu. Triage một mình vẫn chưa đủ: ở cả hai lượt, nó vẫn xếp ticket là lỗi code.

## 3. Phát hiện phụ

- **Agent không xóa được file nó đã tạo, nên file rỗng lọt vào bản vá.** `dbt-03` r1 thêm `tests/dummy_unused.txt` (tạo rồi sửa thành rỗng). `dbt-05` r1 thêm `models/marts/.gitkeep_unused_check`. Trong câu trả lời, agent tự ghi rằng đã lỡ tạo file và công cụ không xóa được, nhờ người duyệt xóa trước khi merge. Gate và kiểm tra ẩn vẫn qua, vì dbt bỏ qua các file đó. Nhưng một PR thật sẽ mang theo chúng. ACI không có công cụ xóa file (#781).
- **Gate của `dbt-04` hỏng ở bước `test` lần đầu, rồi qua với cùng bản vá ở cả hai lượt.** Agent nộp lại đúng câu trả lời cũ, và lần chạy gate thứ hai qua. Log gate chỉ giữ lần chạy cuối. Chạy lại tay bằng image sandbox trên một tree mới với bản vá của r2 thì `dbt build` qua (25/25). Thử chạy `run_tests` trước rồi mới `dbt build` cũng qua. Nguyên nhân chưa rõ. Có thể là trạng thái DuckDB còn lại từ một bước trước trong `target/`, hoặc thứ tự unit test của dbt không cố định (#735 mục 2 đã ghi). Mỗi lượt tốn thêm một lần chạy gate (~21 s), nhưng không tốn thêm lượt gọi model.
- **Kiểm tra ẩn vẫn đọc profile của repo, không đọc profile của gate.** Bước này chỉ có ở eval. Với `dbt-shop` thì không sao, vì `profiles.yml` của repo trỏ tới DuckDB offline (`hidden_test` giữ `--profiles-dir .`). Với một repo mà profile trỏ tới warehouse thật, kiểm tra ẩn phải dùng profile của gate.
- **Selector có dấu `+` giờ đã được chấp nhận (#737).** 8/10 lượt khai báo `+<nút>`. Ở `dbt-01` và `dbt-05`, bước `repro_test` hỏng lần đầu, rồi agent sửa test tái hiện và qua ở lần sau.

## 4. Lưu ý

- **Mẫu nhỏ, fixture tổng hợp.** Đây là 5 ca code và 1 ca dữ liệu trên `dbt-shop`, một project nhỏ do chúng ta viết, mỗi ca 2 lượt. Ngưỡng ADR 0005 đạt trên mẫu này, nhưng chưa nói được gì về một project dbt lớn của khách hàng: nhiều package (`dbt deps` là #777), macro, hay target Snowflake/BigQuery.
- **Chỉ đo target DuckDB với model thật.** Target PostgreSQL qua sidecar được bao phủ bằng test Docker (`dbt_sandbox_eval.rs`, `dbt_sidecar.rs`), không chạy với model.
- **Đường "gate từ chối bản vá nới test" không được chạy với model thật** (Kết luận, ý 3).
- **Kiểm tra ẩn là của eval.** Một job thật chỉ có gate, kiểm tra data contract và Golden Master.

## 5. Việc tiếp theo

- #781: ACI cần cách xóa một file agent đã tạo trong job.
- Kiểm tra ẩn dùng profile của gate khi repo có sidecar. Việc này chỉ cần cho eval, và chỉ khi có repo đo như vậy.
- Theo dõi lần gate hỏng rồi qua của `dbt-04`. Nếu nó lặp lại trên repo thật, cần lưu log của mọi lần chạy gate chứ không chỉ lần cuối.

## Chạy lại

Cần Docker và image `aegis-sandbox-dbt` (`docker build -t aegis-sandbox-dbt docker/dbt`), các repo dựng bằng `scripts/eval/data_pipeline_repos.py`, và `ANTHROPIC_API_KEY`.

```bash
cargo build --release -p aegis-cli -p aegis-aci
for pass in 1 2; do
  target/release/aegis-local eval --config config/dbt-shop-sandbox.toml \
    --set eval/data-pipeline/issues --no-pr \
    --only dbt-01-upstream-column-rename --only dbt-02-upstream-date-format \
    --only dbt-03-mart-grain --only dbt-04-lifetime-value-rule \
    --only dbt-05-broken-ref --only dbt-07-new-source-status
done
target/release/aegis-local report --config config/dbt-shop-sandbox.toml --set eval/data-pipeline/issues
```

`state_dir` của config là `.workspace/state-766`. Xóa thư mục đó nếu muốn đánh số lượt lại từ r1.
