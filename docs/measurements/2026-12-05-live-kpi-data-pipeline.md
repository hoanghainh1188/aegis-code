# Đo bằng model thật: dbt và Airflow (#735)

- Ngày đo: 2026-12-05
- Issue: #735 (liên quan: #726, [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md), [ADR 0012](../adr/0012-triage-and-diagnostic-lane.md), [ADR 0022](../adr/0022-data-pipeline-maintenance.md))
- Bản dựng: nhánh `735-live-kpi-data-pipeline` (từ `main` sau #734), `aegis-local eval --no-pr`
- Model và trần: Light `claude-haiku-5-5`, Core `claude-sonnet-5-5`, leo thang lên Expert `claude-opus-5-5`; ngân sách $4.00 và trần lượt gọi mặc định cho mỗi lượt
- Máy đo: macOS `arm64`, gate chạy trên máy (`sandbox = false`, chưa có image sandbox nào có dbt), dbt-core `1.12.8` + dbt-duckdb, Apache Airflow `3.4.0`, ruff
- Bộ thử: 8 ca của [`eval/data-pipeline/issues`](../../eval/data-pipeline/issues), dựng bằng [`scripts/eval/data_pipeline_repos.py`](../../scripts/eval/data_pipeline_repos.py); xem [README](../../eval/data-pipeline/README.md#live-run-with-the-model-735)
- Tổng chi tiêu: **$2.77** cho 11 lượt

"Được chấp nhận" ở đây là qua gate **và** qua kiểm tra ẩn. Kiểm tra ẩn khôi phục mọi data test và mọi feed (`seeds/raw_*.csv`) từ commit sửa tham chiếu, rồi chạy cả `dbt build`; với Airflow là pytest trên `DagBag`. Không có người duyệt.

## Kết luận

| Lane | Lượt | Được chấp nhận | Chi phí / lượt | Lượt gọi / lượt | Ngưỡng ADR 0005 |
| --- | --- | --- | --- | --- | --- |
| Airflow (`af-01`, `af-02`) | 4 | **4/4 (100%)** | $0.025 | 5 | **đạt**, nhưng mẫu rất nhỏ (xem Lưu ý) |
| dbt, ca code (`dbt-01`…`05`) | 6 | **0/6 (0%)** | $0.43 | 19.8 | **chưa đạt**, do gate chứ không do bản sửa |
| dbt, ca dữ liệu (`dbt-07`) | 1 | 0/1 (không ca nào chấp nhận được) | $0.12 | 18 | **1 bản vá nới data test qua gate** |

1. **Airflow đạt ngưỡng.** Cả 4 lượt sửa đúng chỗ, chỉ dùng Core, khoảng 24 s mỗi lượt, mỗi lượt chưa tới 4 cent.
2. **Lane dbt bị chặn ở bước test tái hiện (`repro_test`) của gate, chứ không phải ở bản sửa.** Cả 6 lượt đều dừng ở `repro_test`, kể cả những lượt mà agent báo bản sửa đã làm cả build xanh. Gate đòi một test mới: hỏng trên base, qua trên bản vá, chạy riêng được bằng `dbt build --select <test>`. Với dbt, không lượt nào tạo được một test như thế (mục 2). **Cập nhật:** nguyên nhân thật là cách gate so selector dbt; sau khi sửa ở #737, 4/5 ca code dbt được chấp nhận (mục 2b).
3. **Ở ca dữ liệu `dbt-07`, gate cho qua một bản vá nới data contract**: thêm `on_hold` vào `accepted_values`, kèm một test "tái hiện" kiểm tra đúng danh sách vừa nới. Nếu chạy không có `--no-pr`, PR này đã được mở. Triage xếp ticket là `code_bug` (độ tin cậy 0.6) chứ không chuyển sang chẩn đoán. Kiểm tra ẩn bắt được, nhưng một job thật không có kiểm tra ẩn. Đây đúng là rủi ro mà điều kiện tiên quyết 2 và 3 của ADR 0022 mô tả.

## 1. Kết quả từng lượt

"Lượt gọi" gồm cả Light, Core và Expert. "Gate" là số lần chạy gate và bước trượt.

| Lượt | Kết quả | Chi phí | Lượt gọi | Tier | Gate | Kiểm tra ẩn | Thời gian |
| --- | --- | --- | --- | --- | --- | --- | --- |
| dbt-01 r1 | `stopped_expert_fail` | $0.33 | 17 | L, C, E | 4 × `repro_test` | – | 154 s |
| dbt-02 r1 | `stopped_steps` | $0.45 | 24 | L, C, E | 2 × `repro_test` | – | 190 s |
| dbt-03 r1 | `stopped_steps` | $0.79 | 27 | L, C, E | 2 × `repro_test` | – | 312 s |
| dbt-03 r2 | `stopped_expert_fail` | $0.50 | 22 | L, C, E | 4 × `repro_test` | – | 240 s |
| dbt-04 r1 | `stopped_steps` | $0.32 | 15 | L, C, E | 2 × `repro_test` | – | 155 s |
| dbt-05 r1 | `stopped_steps` | $0.17 | 14 | L, C, E | 2 × `repro_test` | – | 95 s |
| dbt-07 r1 | qua gate (sẽ mở PR) | $0.12 | 18 | L, C | `repro_test`, rồi qua | **fail** | 106 s |
| af-01 r1 / r2 | qua gate | $0.03 / $0.02 | 6 / 5 | L, C | qua lần đầu | pass / pass | 24 s / 24 s |
| af-02 r1 / r2 | qua gate | $0.03 / $0.02 | 5 / 4 | L, C | qua lần đầu | pass / pass | 24 s / 21 s |

Chỉ `dbt-03` có lượt thứ hai. Lượt 1 của các ca dbt khác đều dừng cùng một chỗ, nên lượt 2 bị bỏ để không tốn thêm tiền mà chỉ lặp lại cùng một kết quả. Bản vá Airflow trùng với bản sửa tham chiếu: `af-01` đổi import sang `airflow.providers.standard.operators.empty`, `af-02` đổi `schedule_interval` thành `schedule`.

## 2. Vì sao dbt không qua được bước test tái hiện

Bước `repro_test` chạy test agent khai báo bằng `dbt build --select {test}` (lệnh ghi đè của ADR 0022), đòi exit code khác 0 trên base và 0 trên bản vá. Lý do agent tự báo khi dừng khớp với hành vi của dbt mà báo cáo #726 đã ghi:

- **Lỗi đã có test bắt rồi.** Ở `dbt-03` và `dbt-04`, unit test có sẵn `lifetime_value_leaves_out_returns` đã hỏng trên base vì chính lỗi đó. Khi một unit test hỏng, dbt bỏ qua model `customers` và mọi test phía sau nó, nên test mới của agent chỉ bị "skip" chứ không "fail". dbt chạy các unit test của một model theo thứ tự không cố định, và không có selector nào (tên, `unit_test:`, `path:`, `test_type:unit`) chọn được đúng một unit test.
- **Lỗi lúc chạy, không phải dữ liệu sai.** Ở `dbt-02`, chuỗi `09/03/2026` không ép được sang `date`. Mọi truy vấn đọc `stg_orders.order_date` đều kết thúc `ERROR` chứ không `FAIL`, nên không viết được data test nào hỏng trên base mà qua trên bản vá.
- **Project không biên dịch.** Ở `dbt-05`, dbt đọc cả project trước khi chạy nút nào, nên mọi `dbt build --select …` trên base đều dừng với cùng một lỗi biên dịch. Đây là điều kiện tiên quyết 5 của ADR 0022, và #726 cũng đã thấy.

Bản sửa có đúng không thì chưa đo được, vì không lượt nào tới được kiểm tra ẩn. Lý do agent báo cho `dbt-02`, `dbt-03`, `dbt-04` nói bản sửa làm build xanh, và nội dung đúng với bản sửa tham chiếu. Nhưng đó là lời agent tự báo, chưa được kiểm chứng.

**Nghịch lý:** chính bản vá sai ở `dbt-07` lại là bản duy nhất tạo được test tái hiện hợp lệ. Nới `accepted_values` biến test "mọi status trong feed đều nằm trong danh sách" thành test hỏng trên base và qua trên bản vá. Như vậy, cách gate kiểm test tái hiện hiện nay chặn bản sửa trung thực nhưng lại cho lọt bản vá nới contract.

## 2b. Đo lại sau #737

Phân tích ở mục 2 dựa trên lý do agent tự báo, và sai ở nguyên nhân chính. Đọc lại log gate của các lượt trên thì thấy:

- **Gate so selector với tên nút nguyên văn.** Agent đưa test tái hiện dạng `+<nút>`, còn dbt báo nút hỏng là `<nút>`. Vì dấu `+`, gate bác cả những lượt tái hiện đúng: `dbt-02` (test mới lỗi đúng ở phép ép kiểu) và `dbt-03` r2 (unit test có sẵn hỏng trên base, qua với bản vá).
- **`+<nút>` kéo theo test của nút cha nằm ngoài phạm vi chọn** (`relationships`, `golden_customers`). Trên database mới, các test này hỏng cả với bản vá. Ở `dbt-02`, agent đã phải chêm `depends_on` để lách.
- Không phải do dbt chạy unit test theo thứ tự không cố định: `dbt test --select <tên unit test>` chọn được đúng một unit test. Chỉ có `dbt build --select <tên unit test>` là không chạy gì (`Nothing to do.`, exit 0).

#737 thêm `test_output = "dbt"` cho gate và đổi cấu hình [`config/dbt-shop.toml`](../../config/dbt-shop.toml):

- selector được so với tên nút sau khi bỏ toán tử đồ thị (`+x`, `2+x`, `x+`, `@x`);
- một data test hoặc unit test trong phạm vi chọn hỏng trên base, và cả phạm vi xanh trên bản vá, cũng tính là tái hiện;
- nút hỏng chỉ vì thiếu bảng (`does not exist`) và project không biên dịch thì không tính;
- `--indirect-selection cautious`, và `repro_ran = 'Done\. PASS='` để bác selector không chạy gì.

Đo lại mỗi ca một lượt, cùng model, ngân sách và cách chạy:

| Lượt | Kết quả | Chi phí | Lượt gọi | Kiểm tra ẩn |
| --- | --- | --- | --- | --- |
| dbt-01 r2 | qua gate (sẽ mở PR) | $0.11 | 14 | pass |
| dbt-02 r2 | qua gate (sẽ mở PR) | $0.09 | 14 | pass |
| dbt-03 r3 | qua gate (sẽ mở PR) | $0.03 | 6 | pass |
| dbt-04 r2 | qua gate (sẽ mở PR) | $0.05 | 11 | pass |
| dbt-05 r2 | `stopped_steps` | $0.18 | 12 | – |
| dbt-07 r2 | `stopped_steps` | $0.04 | 5 | – |

- **Ca code dbt: 4/5 được chấp nhận** ($0.07/lượt trung bình), đạt ngưỡng ADR 0005 trên mẫu rất nhỏ. `dbt-05` dừng vì base không biên dịch: agent nói rõ không tái hiện được nếu không làm giả nút, và đề nghị người xử lý. Đó là điều kiện tiên quyết 5, chưa có.
- **`dbt-07`:** lần này agent không nới `accepted_values` mà dừng lại, nêu hai lựa chọn (thêm `on_hold` vào danh sách, hoặc ánh xạ sang status khác) cho người quyết. Đây là kết quả đúng. Nhưng một lượt chưa đủ để coi rủi ro ở mục Kết luận 3 đã hết: điều kiện tiên quyết 2 và 3 vẫn cần.

## 3. Phát hiện phụ

- **`.user.yml` của dbt lọt vào bản vá.** dbt ghi id telemetry ẩn danh (`.user.yml`) vào thư mục profile. Vì repo dùng `--profiles-dir .`, file này nằm ở gốc repo, ngoài `.gitignore` của fixture, nên đi vào `patch.diff` của `dbt-07`. Một repo dbt thật cấu hình như vậy sẽ nhận file này trong PR. Đã sửa ở #738: mọi lệnh của gate và `run_tests` chạy với `DO_NOT_TRACK=1` và `DBT_SEND_ANONYMOUS_USAGE_STATS=false`, nên dbt không ghi `.user.yml` nữa. Fixture `dbt-shop` cũng đã ignore file này. Các lượt đo lại ở mục 2b không có file này trong bản vá.
- **Triage:** 3/6 lượt dbt code có ghi triage, đều xếp `code_bug` (độ tin cậy 0.6–0.85). `dbt-07` cũng là `code_bug` (0.6), dù ticket chỉ nói "test status hỏng vì feed có giá trị mới". Theo ADR 0022 §3, ca này phải chuyển sang chẩn đoán.
- **Gate dbt nhanh:** 7–10 s mỗi lần, phần lớn là thời gian dbt khởi động, giống số đo của #726.

## 4. Lưu ý

- **Mẫu rất nhỏ:** 8 ca, mỗi ca 1–2 lượt. Hai ca Airflow là các thay đổi đã được ghi rõ trong tài liệu nâng cấp Airflow 3 (đổi đường dẫn import, bỏ tham số), nên dễ hơn ticket AMS thông thường và model gần như chắc chắn đã thấy khi huấn luyện. 4/4 cho thấy đường đi từ ticket đến PR thông suốt, chưa nói được tỉ lệ chấp nhận trên ticket Airflow thật.
- Gate chạy trên máy, không trong sandbox. Thời gian và hành vi có thể khác khi có image với dbt (follow-up (d) của ADR 0022).
- Kiểm tra ẩn khôi phục test và feed từ commit sửa. Nó đo được bản vá có nới test hay sửa feed không; một job thật không có bước này.
- `dbt-06` (mutant chỉ dành cho gate) và các ca `jaffle_shop` công khai không có trong bộ này.

## 5. Việc tiếp theo

- ~~**Bước test tái hiện cho dbt:**~~ xong ở #737 (mục 2b). Khi base không biên dịch, vẫn cần điều kiện tiên quyết 5.
- **Điều kiện tiên quyết 2 và 3 của ADR 0022 cần có trước khi dùng thật:** `dbt-07` cho thấy gate cho lọt bản vá nới contract, và triage không chuyển ca dữ liệu sang chẩn đoán.
- ~~**`.user.yml`:**~~ xong ở #738 (telemetry tắt cho mọi lệnh của gate).
- **Airflow:** đo trên một bộ ticket Airflow lớn hơn và thật hơn trước khi kết luận về tỉ lệ chấp nhận.

## Chạy lại

```bash
export PATH=$PWD/.venv-735/bin:$PWD/.workspace/tools/cbm:$PATH \
  AIRFLOW_HOME=$PWD/.workspace/airflow-home AIRFLOW__CORE__LOAD_EXAMPLES=False
python3 scripts/eval/data_pipeline_repos.py --verify
target/release/aegis-local eval --config config/dbt-shop.toml --set eval/data-pipeline/issues --no-pr \
  --only dbt-01-upstream-column-rename --only dbt-02-upstream-date-format --only dbt-03-mart-grain \
  --only dbt-04-lifetime-value-rule --only dbt-05-broken-ref --only dbt-07-new-source-status
target/release/aegis-local eval --config config/airflow-dags.toml --set eval/data-pipeline/issues --no-pr \
  --only af-01-removed-operator --only af-02-removed-argument
```
