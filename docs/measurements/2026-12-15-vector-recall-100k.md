# Độ trễ và recall của truy vấn vector memory ở 100k (#829)

**Kết luận:** ở 100k vector, truy vấn `nearest_memories` (`crates/aegis-store/src/memory/vector.rs`) nhanh và đúng: p50 ~13 ms, p95 ≤ 15 ms, recall 1,0. Lý do là nó **không dùng HNSW index**. Với `LIMIT 50`, planner lọc theo repo trước rồi tính khoảng cách chính xác trên ~1.400 ứng viên. Bỏ hẳn index thì kết quả và độ trễ không đổi.

Rủi ro nằm ở chỗ planner có thể đổi plan:

- **Khi planner chọn HNSW,** tức index trước rồi lọc repo sau:
	- độ trễ lên ~250 ms;
	- với `hnsw.iterative_scan = off` (pgvector < 0.8), kết quả bị hụt: còn 33 % (768 chiều) và 51 % (1536 chiều) số memory đúng;
	- `relaxed_order`, chế độ server đang bật, giữ đủ kết quả, nhưng vẫn ~250 ms.
- **Plan đổi theo `LIMIT`:** cùng dữ liệu, với `LIMIT 10` planner đã tự chọn HNSW.

Vì vậy không cần đổi cột `vector(d)`, index riêng hay `ef_search`. Việc cần làm là viết lại truy vấn để nó luôn lọc theo repo trước: [#854](https://github.com/hoanghainh1188/aegis-code/issues/854). Phép đo cũng lộ ra một chi phí của RLS (+50 % ở scope system, ~5× theo tenant): [#855](https://github.com/hoanghainh1188/aegis-code/issues/855).

Kênh semantic và lý do của nó ở #655; phép đo hit rate của kênh này (#659) cần dữ liệu thật và chưa làm.

## Cách đo

- **Máy:** Apple M4 Pro, Docker Desktop 29.10.1 (VM 12 CPU, 7,7 GB RAM).
- **Postgres:** image `pgvector/pgvector:pg17`, PostgreSQL 17.12, pgvector 1.0.0. Tham số: `shared_buffers = 1GB`, `work_mem = 64MB`, `maintenance_work_mem = 1GB`. Schema là toàn bộ migration của `aegis-store` tại thời điểm đo, đã gồm RLS của #832, #848 và #849.
- **Dữ liệu** (`scripts/vector-bench/seed.sql`):
	- 20 tenant, 5 repo mỗi tenant, 1.000 memory mỗi repo, tổng 100k;
	- 10 % memory có `scope = 'tenant'`, 2 % đã `obsolete`;
	- hai không gian: `A` 768 chiều (60 repo, 60k vector) và `B` 1536 chiều (40 repo, 40k vector);
	- mỗi memory thuộc một trong 500 chủ đề chung của không gian; vector = tâm chủ đề + nhiễu. Hai memory cùng chủ đề giống nhau khoảng 0,73 (cosine), khác chủ đề khoảng 0.
	- Vì chủ đề trải đều mọi repo, phần lớn hàng xóm gần nhất của một truy vấn nằm ở repo khác. Đây là ca khó nhất cho cách "HNSW trước, lọc repo sau". Mỗi truy vấn có trung bình 1.366 ứng viên (memory của repo cộng memory chia sẻ trong tenant), tức 2,3 % không gian A và 3,4 % không gian B.
- **Index:** đúng DDL mà `prepare_vector_index` tạo, `hnsw ((embedding::vector(d)) vector_cosine_ops) WHERE dimensions = d`, tham số mặc định `m = 16`, `ef_construction = 64`.
	- Thời gian build: 5,2 s (768 chiều) và 6,6 s (1536 chiều).
	- Kích thước: 234 MB và 313 MB. Riêng bảng là 562 MB.
- **Truy vấn** (`scripts/vector-bench/bench.sql`):
	- câu SQL của `vector.rs`, nguyên văn, với `LIMIT 50` (`VECTOR_DEPTH`);
	- 400 truy vấn (200 mỗi không gian), mỗi truy vấn là một memory mới cùng chủ đề với một memory có sẵn trong repo;
	- mỗi truy vấn chạy hai lần; lần đầu để làm nóng cache, lần thứ hai được tính giờ;
	- trừ cấu hình có ghi khác, mọi truy vấn chạy như server: role `aegis_tenant`, `app.scope = 'system'` (#849).
- **Hai thước đo:**
	- *top-50*: 50 dòng gần nhất, chưa lọc theo độ giống;
	- *output*: thứ recall thật nhận được, tức top-50 rồi lọc độ giống ≥ 0,5 (`DEFAULT_MIN_SIMILARITY`). Trung bình còn 3,8 dòng (A) và 3,7 dòng (B).
- **Ground truth:** cùng câu SQL với `enable_indexscan = off`, nên không thể dùng HNSW. Recall = tỉ lệ id của ground truth có trong kết quả.
- **Ép dùng HNSW:** tắt hash join, merge join, bitmap scan, seq scan và sort, để mô phỏng plan mà planner có thể chọn ở quy mô khác. `scripts/vector-bench/run.sh` chạy tất cả cấu hình (~30 phút).

## Kết quả

### Recall thật nhận được (output, độ giống ≥ 0,5)

| Cấu hình | Plan | A p50 / p95 | A recall | B p50 / p95 | B recall |
| --- | --- | --- | --- | --- | --- |
| Ground truth (brute force) | hash join, không index | 8,5 / 10,4 ms | 1,000 | 10,1 / 10,6 ms | 1,000 |
| **Như server, `relaxed_order`** | hash join | **12,9 / 13,3 ms** | **1,000** | **12,7 / 13,5 ms** | **1,000** |
| Như server, `iterative_scan = off` | hash join | 12,9 / 13,5 ms | 1,000 | 12,8 / 13,3 ms | 1,000 |
| Như server, không có index | hash join | 12,9 / 13,5 ms | 1,000 | 12,8 / 14,4 ms | 1,000 |
| Superuser (không RLS) | hash join | 8,6 / 9,1 ms | 1,000 | 10,2 / 10,7 ms | 1,000 |
| Ép HNSW, `off`, `ef_search = 40` | HNSW → lọc | 246,7 / 253,6 ms | **0,331** | 245,0 / 249,5 ms | **0,511** |
| Ép HNSW, `off`, `ef_search = 200` | HNSW → lọc | 250,4 / 255,5 ms | 1,000 | 251,3 / 256,7 ms | 1,000 |
| Ép HNSW, `relaxed_order` | HNSW → lọc | 266,2 / 272,9 ms | 1,000 | 263,5 / 271,1 ms | 1,000 |
| Ép HNSW, `strict_order` (mặc định của pgvector 1.0) | HNSW → lọc | 267,6 / 276,2 ms | 0,988 | 263,1 / 270,9 ms | 0,995 |

### Top-50, chưa lọc độ giống

| Cấu hình | A recall | B recall | Số truy vấn bị hụt (A / B, trên 200) |
| --- | --- | --- | --- |
| Như server (mọi `iterative_scan`), không index | 1,000 | 1,000 | 0 / 0 |
| Ép HNSW, `off`, `ef_search = 40` | 0,025 | 0,038 | 200 / 200 |
| Ép HNSW, `off`, `ef_search = 200` | 0,111 | 0,152 | 200 / 200 |
| Ép HNSW, `relaxed_order` | 0,906 | 0,913 | 196 / 198 |
| Ép HNSW, `strict_order` | 0,736 | 0,759 | 200 / 200 |

Độ trễ của top-50 giống bảng trên, vì `LIMIT 50` không đổi. Ở mọi cấu hình "như server", planner không chọn HNSW cho truy vấn nào trong 400 truy vấn (cột `hnsw` trong `bench_result`).

## Đọc kết quả

- **Index không được dùng, và không cần ở quy mô này.**
	- `EXPLAIN (ANALYZE, BUFFERS)` của truy vấn thật, B, repo 84:
		- `Parallel Bitmap Heap Scan` trên `repo_memory_embeddings` theo `(model, dimensions)`, 40k dòng;
		- `Parallel Hash Join` với 1.374 memory của repo và tenant;
		- top-N heapsort theo khoảng cách;
		- tổng 17,5 ms, 9.382 buffer, tất cả đều hit.
	- Khoảng cách chỉ được tính trên ~1.400 dòng đã join, nên plan này luôn chính xác.
	- Phần quét bitmap đi qua mọi vector của model (40k–60k dòng heap; vector nằm trong TOAST và chỉ được đọc cho các dòng đã join). Vì vậy chi phí tăng tuyến tính theo tổng số vector, không theo kích thước repo: ở 1M vector mỗi model, phần này lớn khoảng ×10. Đây là ước tính, chưa đo; #854 sẽ đo.
- **HNSW chỉ hợp khi bộ lọc rộng, mà ở đây bộ lọc rất hẹp.**
	- Ứng viên chỉ chiếm 2–3 % không gian, nên với `ef_search = 40`, index trả 40 hàng xóm gần nhất toàn cục và trung bình chỉ ~1 trong số đó thuộc repo.
	- Tăng `ef_search` lên 200 thì phần output (vài memory cùng chủ đề) đủ, nhưng top-50 vẫn hụt.
	- `relaxed_order` quét tiếp cho đến khi đủ 50 dòng khớp bộ lọc: ~2.000 tuple, số buffer đọc tăng từ ~640 lên ~21.000.
- **Lần gọi cuối vào HNSW scan rất tốn.**
	- Khi bộ lọc khiến `LIMIT 50` không đủ, lần gọi cuối (không trả thêm dòng nào) mất ~140 ms; EXPLAIN không tính phần này vào node Index Scan.
	- Vì vậy cả `ef_search = 40` (dừng sau 40 tuple) cũng ~250 ms.
	- Đây là chi phí thật nếu planner chọn HNSW, không phải do cách ép plan.
- **Plan đổi theo `LIMIT`.**
	- Thử với `LIMIT 10` trên cùng dữ liệu: ở không gian A, planner tự chọn HNSW (5 ms; mặc định `strict_order` giữ đủ 10 dòng); ở không gian B, planner sort brute force cả 40k vector với 2 worker (113 ms).
	- `VECTOR_DEPTH` hiện là 50, nhưng dữ liệu lớn hơn hay thống kê khác cũng có thể làm planner đổi plan.
	- Truy vấn nên đi từ tập ứng viên của repo theo thiết kế, thay vì dựa vào lựa chọn của planner: [#854](https://github.com/hoanghainh1188/aegis-code/issues/854).
- **`iterative_scan`:**
	- server bật `relaxed_order` từ pgvector 0.8 (`iterative_scans`);
	- từ pgvector 1.0, mặc định là `strict_order` (trước đó là `off`);
	- với plan hiện tại, cả ba chế độ cho cùng kết quả. Chúng chỉ khác nhau khi HNSW được dùng: bảng trên cho thấy `relaxed_order` là lựa chọn đúng nếu index còn dùng.

## Quan sát thêm: chi phí của RLS

So với superuser, chạy dưới `aegis_tenant` với `app.scope = 'system'` chậm hơn 4,3 ms ở A (+50 %) và 2,5 ms ở B.

- `EXPLAIN` cho thấy `aegis_tenants()` của policy bị inline thành filter, rồi chạy trên từng dòng của cả hai lần quét bitmap.
- Viết lại ba policy liên quan theo dạng `(SELECT aegis_tenants())` để Postgres tính một lần (InitPlan) thì còn 9,1 ms (A) và 10,0 ms (B), gần bằng superuser (`scripts/vector-bench/rls-initplan.sh`).
- Chạy theo tenant (`app.tenant_ids` gồm đủ 20 tenant, như request web của một user có quyền ở mọi tenant) mất 60–64 ms. Với dạng InitPlan còn 51 ms, vẫn ~5× so với scope system. Nhiều khả năng do `aegis_tenant_repo()` chạy một EXISTS trên từng dòng `repo_memories`.

Cả hai điểm đều nằm ngoài #829, nên được tách ra [#855](https://github.com/hoanghainh1188/aegis-code/issues/855).

## Giới hạn

- **Dữ liệu là vector tổng hợp,** không phải embedding thật. Phân bố "500 chủ đề trải đều mọi repo" là ca xấu cho HNSW có lọc. Embedding thật, nơi memory của một repo tập trung quanh vài chủ đề, sẽ cho recall của HNSW tốt hơn, nhưng không làm thay đổi kết luận về plan hiện tại.
- **Một máy, Postgres trong Docker,** dữ liệu nằm hết trong `shared_buffers`. Ổ đĩa chậm hơn hay cache lạnh sẽ làm số tuyệt đối khác đi.
- **Chưa đo 1M vector.** #854 đo khi viết lại truy vấn.
- **Không đo chất lượng truy hồi của kênh semantic** (hit rate, tỉ lệ chấp nhận PR). Việc đó là của #659, cần dữ liệu pilot.

## Tái hiện

```bash
scripts/vector-bench/up.sh          # container, migrate, seed 100k, index (~2 phút)
scripts/vector-bench/run.sh         # mọi cấu hình (~30 phút)
scripts/vector-bench/rls-initplan.sh   # từ #855: so policy cũ và mới trên truy vấn của #854
psql postgres://postgres:aegis@127.0.0.1:55432/m829 -f scripts/vector-bench/report.sql
docker stop aegis-vector-bench
```
