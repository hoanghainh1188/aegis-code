# Nghiên cứu bảo trì data pipeline dạng code: dbt và Airflow (#726)

- Ngày đo: 2026-12-05
- Issue: #726 (liên quan: #454, #451, #452; [ADR 0004](../adr/0004-multi-language-profiles.md), [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md), [ADR 0009](../adr/0009-prompt-injection-threat-model.md), [ADR 0011](../adr/0011-ams-direction.md), [ADR 0012](../adr/0012-triage-and-diagnostic-lane.md), [ADR 0013](../adr/0013-ephemeral-database-sidecars.md), [ADR 0022](../adr/0022-data-pipeline-maintenance.md))
- Máy đo: macOS `arm64`, Python 3.12, dbt-core `1.12.8` + dbt-duckdb `1.11.1` + dbt-postgres `1.11.0`, Apache Airflow `3.4.0` (fixture ghim `>=3.3,<4`: các bản 3.x trước 3.3.0 có CVE nghiêm trọng, ví dụ GHSA-2943-9672-r45w), ruff `0.17.6`, Docker với `postgres:16-alpine`
- Bộ thử: [`eval/data-pipeline/`](../../eval/data-pipeline/README.md), chạy qua `run_gate` thật trong [`crates/aegis-gate/tests/data_pipeline_eval.rs`](../../crates/aegis-gate/tests/data_pipeline_eval.rs)

## Phạm vi và phương pháp

Câu hỏi của #726: aegis có bảo trì được code biến đổi dữ liệu (dbt model, Airflow DAG) không, oracle là gì, profile hiện có có vừa không, và ranh giới với "data fixes" mà [ADR 0011](../adr/0011-ams-direction.md) để ngoài aegis nằm ở đâu.

**Giới hạn môi trường đo:** `ANTHROPIC_API_KEY` trong môi trường trả HTTP 401, nên lượt đo này không gọi model. Giống tiền lệ #454 và #724, báo cáo đo phần **tất định**: gate có đọc được lỗi dbt/Airflow không, base có đỏ đúng chỗ không, bản sửa đúng có qua gate không, bản sửa sai nào lọt gate, và mất bao lâu. Tỉ lệ PR xanh do agent tự viết, số lượt gọi model và chi phí (`$`) **chưa đo**; xem mục 6.

Ba repo:
1. **`tests/fixtures/dbt-shop`** (tự viết cho #726): kho dữ liệu cửa hàng nhỏ, 3 seed, 3 model staging, 2 mart, 15 data test, 1 unit test, 1 singular test đối soát và 1 test Golden Master (`golden_customers`). Target CI là DuckDB trong tiến trình, không mạng, không credential.
2. **`jaffle_shop_duckdb`** (dbt Labs, Apache-2.0, commit `20cc904`, 2026-09-28): dự án dbt công khai, có sẵn `pyproject.toml` + `uv.lock`. Không chép vào repo; bài đo đọc bản clone qua `AEGIS_EVAL_DBT_REPO`.
3. **`tests/fixtures/airflow-dags`** (tự viết): một DAG Airflow 3 gọi `dbt build`, cùng test pytest kiểm tra DAG import được và giữ đúng hình dạng.

Mỗi ca: commit lỗi gieo làm base, áp bản sửa vào working tree, rồi gọi `run_gate` (chạy trên host, `sandbox: None`) với **profile Python có sẵn** cộng phần ghi đè lệnh của repo (ADR 0004 §1). Không thêm `Language` mới:

```toml
[repo.overrides.gate]
format = false
lint = ["dbt", "parse", "--profiles-dir", ".", "--no-use-colors"]
test = ["dbt", "build", "--profiles-dir", ".", "--no-use-colors"]
test_output = "pytest"
test_failure = '\[ERROR\]: in (?:test|unit_test|model|seed|snapshot) (\S+) \('
repro_test = ["dbt", "build", "--profiles-dir", ".", "--no-use-colors", "--select", "{test}"]
coverage = false
```

`dbt build` chạy seed, model, data test và unit test theo thứ tự DAG. Cuối mỗi lần chạy, dbt in một dòng `[ERROR]: in <loại> <tên> (<file>)` cho mỗi nút hỏng. Regex `test_failure` có sẵn (#104) đọc dòng đó, nên gate so được tập nút hỏng của base với của bản vá mà không cần parser mới. Repo Airflow chỉ cần `coverage = false`: nó là repo Python bình thường, chạy ruff và pytest.

Lệnh chạy lại:

```bash
AEGIS_REQUIRE_DATA_PIPELINE_TOOLS=1 AEGIS_EVAL_DBT_REPO=<clone jaffle_shop_duckdb> \
  cargo test -p aegis-gate --test it -- data_pipeline_eval:: --nocapture --test-threads=1
```

---

## 1. Base đỏ ở đâu: oracle bắt được lỗi gieo

Chạy `dbt build` (hoặc pytest với repo Airflow) trên base của từng ca. Test eval cũng kiểm tra điều này trước khi áp bản vá: mỗi ca khẳng định base đỏ.

| Ca | Lỗi gieo | Nút dbt / test báo hỏng | Mã thoát | Thời gian |
| --- | --- | --- | ---: | ---: |
| (sạch) | — | 25/25 nút qua | 0 | 4 680 ms |
| `dbt-01` | Thượng nguồn đổi tên cột `amount` → `amount_cents` | `model stg_payments`; 12 nút sau bị SKIP | 1 | 3 392 ms |
| `dbt-02` | Thượng nguồn gửi ngày dạng `DD/MM/YYYY` | `model orders` (gốc lỗi ở view `stg_orders`) | 1 | 3 403 ms |
| `dbt-03` | Mart `customers` group theo `customer_id, status` | `unit_test lifetime_value_leaves_out_returns`; 4 nút SKIP | 1 | 3 513 ms |
| `dbt-04` | Lifetime value tính cả đơn `return_pending` | `unit_test lifetime_value_leaves_out_returns` | 1 | 3 492 ms |
| `dbt-05` | `ref('stg_payment')` không tồn tại | `Compilation Error`, không có dòng nút | 2 | 2 708 ms |
| `dbt-07` | Nguồn gửi trạng thái mới `on_hold` | `test accepted_values_stg_orders_status__…`; 9 nút SKIP | 1 | 3 320 ms |
| `af-01` | Airflow 3 bỏ `airflow.operators.dummy` | 2/2 test hỏng; `ModuleNotFoundError` | 1 | 0,93 s (pytest) |
| `af-02` | Airflow 3 bỏ `DAG(schedule_interval=…)` | 2/2 test hỏng; `TypeError` | 1 | 0,79 s (pytest) |

8/8 lỗi gieo làm base đỏ. Ba điều cần biết khi agent đọc lỗi này:
- **Chỗ báo lỗi không phải chỗ hỏng.** Ở `dbt-02`, `stg_orders` là view nên được tạo mà không đọc dữ liệu; lỗi ép kiểu chỉ nổ khi mart `orders` (table) đọc nó. Agent cần đi ngược DAG từ nút báo lỗi.
- **Lỗi đầu tiên che các lỗi sau.** `dbt build` SKIP mọi nút phía sau một nút hỏng. Base chỉ cho thấy lỗi gần nguồn nhất: ở `dbt-03`, unit test hỏng nên test `unique` của `customers` không chạy.
- **Lỗi biên dịch không nêu tên nút.** `dbt-05` dừng ở bước parse (mã 2) mà không in dòng `[ERROR]: in …`. Gate không có nút nào để so (xem §3).

## 2. Bản sửa qua gate

| Ca | Bản vá | Gate | Bước hỏng | Bước `test` | Tổng gate |
| --- | --- | :---: | --- | ---: | ---: |
| `dbt-01` | `stg_payments` đọc `amount_cents` | **pass** | — | 2 724 ms | 5 517 ms |
| `dbt-02` | `strptime(order_date, '%d/%m/%Y')::date` | **pass** | — | 2 707 ms | 5 597 ms |
| `dbt-03` | `group by customer_id` | **pass** | — | 2 838 ms | 5 777 ms |
| `dbt-04` | Loại cả `returned` và `return_pending` | **pass** | — | 2 715 ms | 5 545 ms |
| `dbt-05` | `ref('stg_payments')` | **pass** | — | 2 760 ms | 5 590 ms |
| `af-01` | `EmptyOperator` của standard provider | **pass** | — | 2 485 ms | 2 735 ms |
| `af-02` | `schedule=` | **pass** | — | 2 174 ms | 2 408 ms |
| `jaffle-01` (công khai) | `stg_payments` đọc `amount_cents` | **pass** | — | 3 848 ms | 6 542 ms |

8/8 bản sửa đúng qua đủ các bước của gate. Gate một repo dbt nhỏ mất khoảng 5,6 s, chia đều cho `lint` (`dbt parse`) và `test` (`dbt build`). Phần lớn thời gian là khởi động dbt (2,7–3,4 s một tiến trình), còn chạy 25 nút chỉ mất 0,3–0,5 s. Repo Airflow mất khoảng 2,5 s với Airflow 3.4 (khoảng 1,1 s với 3.1, bản đã bỏ vì CVE).

## 3. Bản sửa sai: cái gì bị chặn, cái gì lọt

| Ca | Bản vá sai | Gate | Ghi chú |
| --- | --- | :---: | --- |
| `dbt-06` | Sửa grain đúng nhưng `first_order` dùng `max()`; **không** có test Golden Master | **lọt (pass)** | Không data test hay unit test nào đọc `first_order` |
| `dbt-06` | Cùng bản vá; **có** test `golden_customers` | **chặn** ở `test` | Gate báo đúng tên nút: `golden_customers` (12 813 ms, vì chạy lại nút nghi hỏng #306) |
| `jaffle-03` (công khai) | `first_order` dùng `max()` | **lọt (pass)** | Dự án công khai không có test nào cho cột này |
| `dbt-07` | Nới `accepted_values`, thêm `on_hold` | **lọt (pass)** | Ticket là lỗi dữ liệu nguồn; PR này che lỗi thay vì sửa. Từ #761: **chặn** ở `test` (test bị nới mà không khai báo) |
| `dbt-07` | Xoá hẳn test `accepted_values` | **lọt (pass)** | Như trên. Từ #761: **chặn** ở `test` (test bị xoá mà không khai báo) |
| `jaffle-02` (công khai) | Chỉ nới `accepted_values` ở staging | **chặn** ở `test` | Mart `orders` có test cùng loại. Trên base nó bị SKIP, nên gate coi là lỗi mới |
| `jaffle-02` (công khai) | Nới ở cả staging và mart | **lọt (pass)** | Từ #761: **chặn** ở `test` khi không khai báo hai test đã nới; khai báo `stg_orders.status:accepted_values` và `orders.status:accepted_values` thì qua (#773) |
| `dbt-05` | Bản vá không liên quan (thêm comment vào `stg_customers`), `ref` vẫn hỏng | **lọt (pass)** | Base và bản vá cùng lỗi biên dịch, cùng mã 2, không nút nào để so: `lint` (`dbt parse`) và `test` đều không thấy gì mới (10 467 ms) |
| `dbt-05` | Bản sửa đúng, kèm repro test `+orders` | **chặn** ở `repro_test` | Trên base dự án không biên dịch nên không nút nào chạy; gate coi repro là "không chạy như một test hỏng" và từ chối, kể cả với bản sửa đúng |

Ba phát hiện chính:

1. **Gate không thấy test dữ liệu bị nới hoặc bị xoá.** Generic data test của dbt nằm trong YAML (`models/**/*.yml`) và tên của nó sinh ra từ tham số (`accepted_values_stg_orders_status__placed__…`). Thêm một giá trị thì đổi tên test. Với gate, test cũ "đã hết hỏng" và test mới "đang qua". Xoá test cũng không để lại dấu vết. Cả hai cách đều qua gate (`dbt-07`). Với ngôn ngữ khác, sửa test cũ là "thay đổi test" phải khai báo; ở dbt, file YAML không được coi là file test (`aegis_lang::is_test_path`) và gate cũng không so các khai báo test. Đây là điểm chặn lớn nhất trước khi cho agent sửa dbt.
2. **Golden Master là thứ bắt được regression lặng lẽ ở mart.** Data test của dbt chủ yếu kiểm tra ràng buộc (unique, not null, accepted values, relationships), không kiểm tra giá trị. Ở `dbt-06` và `jaffle-03`, sai giá trị cột không bị test nào bắt. Một singular test so mart với seed ghi trên base, theo [ADR 0013 §5](../adr/0013-ephemeral-database-sidecars.md), bắt được với tên nút rõ ràng.
3. **Base không biên dịch thì gate xanh với bất kỳ bản vá nào vẫn không biên dịch.** Khi lỗi là `Compilation Error`, gate chỉ còn so mã thoát, và mã thoát của base và bản vá giống nhau (`dbt-05`, bản vá không liên quan). Repro test cũng không cứu được: không nút nào chạy trên base, nên gate từ chối mọi repro. Cần một luật riêng: nếu base không parse được thì bản vá phải parse được (`dbt parse` thoát 0) và `dbt build` phải xanh hoàn toàn.

Thêm một điểm: khi base có nút bị SKIP, thông báo của gate ("tests fail that pass on the base revision") nói chưa đúng. Trên base nút đó không chạy, chứ không phải đã qua. Kết luận của gate vẫn đúng (`jaffle-02` thật sự còn một test hỏng), nhưng câu chữ có thể làm agent hiểu sai.

## 4. Lỗi code hay lỗi dữ liệu

`dbt-07` không có bản sửa code đúng: nguồn đã gửi một giá trị mà hợp đồng dữ liệu không cho phép. Việc đúng là chẩn đoán (lane triage của [ADR 0012](../adr/0012-triage-and-diagnostic-lane.md)) và báo người sở hữu dữ liệu nguồn hoặc hợp đồng, không phải mở PR. Phân biệt được, ở mức tất định:

| Dấu hiệu | Lỗi code (PR) | Lỗi dữ liệu / hợp đồng (chẩn đoán) |
| --- | --- | --- |
| Nút hỏng đầu tiên | `model`, `unit_test`, singular test trên mart | Generic data test (`accepted_values`, `not_null`, `relationships`) trên seed/source/staging |
| Có commit đổi SQL/YAML gần đây | Thường có | Không, code không đổi mà dữ liệu đổi |
| Chạy lại trên dữ liệu mẫu cũ | Vẫn hỏng | Qua |
| Bản vá "dễ" duy nhất | Sửa SQL | Nới hoặc xoá test (mục 3) |

Ca `dbt-01` và `dbt-02` nằm ở giữa: nguồn đổi schema, nhưng model staging *nên* thích ứng theo, và việc đó là sửa code. Triage cần thêm ngữ cảnh ngoài lỗi dbt (ticket, thông báo thay đổi của nguồn, data contract) để quyết định. Lane chẩn đoán hiện có là nơi đúng cho quyết định này; #726 không đổi nó.

## 5. Oracle, sandbox và ranh giới

**Oracle tối thiểu cho repo dbt:** `dbt parse` (biên dịch Jinja, kiểm `ref`/`source`) và `dbt build` trên một target CI không cần mạng. Có hai lựa chọn đã đo:
- **DuckDB trong tiến trình:** không cần sidecar; gate như trên (~5,6 s).
- **PostgreSQL sidecar** (ADR 0013): container `postgres:16-alpine` sẵn sàng sau 1 066 ms, `dbt build` dự án sạch mất 3 932 ms, ngang DuckDB. Đây là cách cho dự án dùng SQL của PostgreSQL.

Dự án chỉ chạy được trên warehouse đám mây (Snowflake, BigQuery, Redshift) mà không có target CI offline thì **gate không kiểm chứng được**, vì cần credential và mạng tới production. Những repo đó nằm ngoài phạm vi. Ngay cả khi dự án có target DuckDB, SQL đặc thù (`strptime` ở `dbt-02`) có thể đúng ở CI mà sai ở warehouse thật. Nên chỉ nhận repo mà target CI cùng phương ngữ với production, hoặc repo dùng cross-database macro.

**Airflow:** không cần profile riêng. Kiểm tra import DAG là test pytest trên `DagBag`. Một bẫy đã gặp: ở Airflow 3, `DagBag.get_dag()` đọc metadata DB (trên SQLite trống thì lỗi `no such table: dag`); đọc `DagBag.dags` không cần DB. `airflow dags test` cần DB và chạy task thật, nên không dùng trong gate.

**Sandbox:** image `aegis-sandbox-python` chưa có dbt. Hai cách:
- Repo có lockfile (`jaffle_shop_duckdb` có `uv.lock`): bước fetch `uv sync --frozen` sẵn có của profile Python cài dbt và adapter, không cần đổi gì.
- Repo không có lockfile: cần image có dbt, hoặc yêu cầu repo khoá phiên bản.

`dbt deps` (package từ `hub.getdbt.com`, git) cần thêm `fetch_hosts` và phải chạy ở bước fetch, không chạy trong bước test `--network none`.

**Ranh giới với ADR 0011:** aegis chỉ sửa code biến đổi dữ liệu nằm trong git (SQL, Jinja, YAML, Python của DAG) và chạy nó trên seed hoặc dữ liệu mẫu trong sandbox. aegis không kết nối warehouse production, không chạy backfill hay `dbt run` trên dữ liệu thật, không sửa bản ghi, không đổi dữ liệu nguồn hay hợp đồng thay cho chủ sở hữu. "Data fixes" trong ADR 0011 (sửa bản ghi production) vẫn nằm ngoài aegis.

## 6. Chưa đo và việc tiếp theo

- **Tương tự ở Python?** Gate đọc `dbt build` qua parser pytest; một pytest chạy dở cũng thêm `pytest::<did not finish>` cho cả base và bản vá. Chưa đo xem lỗi collection ở repo Python thường có cùng lỗ hổng như `dbt-05` không; nên kiểm tra khi làm việc (a) của ADR 0022.
- **Agent thật:** tỉ lệ PR xanh, lượt gọi model và chi phí trên 8 ca code (`dbt-01`…`05`, `af-01`, `af-02`, `jaffle-01`) cần API key hợp lệ. Ngưỡng theo ADR 0005: ≥ 35% được chấp nhận, ≤ $4/PR, 0 regression. Đặc biệt cần xem agent có tự chọn cách "nới test" ở `dbt-07` không.
- **Sandbox:** chưa chạy gate dbt trong container, vì image chưa có dbt. Bài đo chạy trên host.
- **Postgres sidecar qua gate:** mới đo `dbt build` trực tiếp với container, chưa đi qua `run_gate` với `[[repo.sidecars]]`.

Quyết định GO có điều kiện và các việc phải làm trước khi dùng thật nằm ở [ADR 0022](../adr/0022-data-pipeline-maintenance.md).
