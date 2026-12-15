# Truy vấn vector memory lọc theo repo trước, đo ở 100k và 1M (#854)

**Kết luận:** truy vấn `near_memories` mới (`crates/aegis-store/src/memory/vector.rs`) chạy với độ trễ gần như không đổi khi bảng lớn lên. p50 là 5,4 ms (768 chiều) và 7,9–8,2 ms (1536 chiều), cả ở 100k lẫn 1M vector. Recall là 1,0 ở mọi truy vấn.

Truy vấn cũ ở 1M mất 68–80 ms và tăng theo kích thước toàn bảng. Bản mới không dùng vector index nào. Migration `20261218090000_drop_memory_hnsw` xoá các HNSW index mà bản cũ đã tạo lúc chạy: chúng chiếm 547 MB ở 100k và 5,5 GB ở 1M, và trong mọi lượt đo không plan nào dùng đến chúng.

Báo cáo trước: [vector-recall-100k](2026-12-15-vector-recall-100k.md) (#829).

## Cách đo

Môi trường, dữ liệu và câu truy vấn đo giống [#829](2026-12-15-vector-recall-100k.md#cách-đo):
- **Máy:** Apple M4 Pro, Docker Desktop. Image `pgvector/pgvector:pg17` (PostgreSQL 17.12, pgvector 1.0.0), `shared_buffers = 1GB`.
- **Truy vấn:** 400 truy vấn, chạy như server (role `aegis_tenant`, `app.scope = 'system'`), `LIMIT 50`. Recall so với brute force.

Hai quy mô (`scripts/vector-bench/up.sh`):

| | Tenant | Repo | Memory mỗi repo | Vector (768 / 1536 chiều) | Ứng viên mỗi truy vấn |
| --- | --- | --- | --- | --- | --- |
| 100k | 20 | 100 | 1.000 | 60k / 40k | ~1.370 |
| 1M (`TENANTS=200`) | 200 | 1.000 | 1.000 | 600k / 400k | ~1.370 |

Số ứng viên (memory của repo cộng memory chia sẻ trong tenant) giữ nguyên giữa hai quy mô; chỉ tổng số vector tăng 10 lần. Vì vậy truy vấn nào tăng theo kích thước repo sẽ có độ trễ không đổi, còn truy vấn tăng theo kích thước bảng sẽ chậm đi khoảng 10 lần.

`scripts/vector-bench/compare.sh` chạy các biến thể sau, lần đầu khi còn các HNSW index bản cũ đã tạo, lần sau khi đã xoá chúng:
- **v1:** truy vấn cũ;
- **v2:** bản thử đầu, có CTE `MATERIALIZED`;
- **v3:** bản được giữ lại.

## Kết quả

Recall thật nhận được (top-50 rồi lọc độ giống ≥ 0,5), p50 / p95:

| Truy vấn | 100k, A (768) | 100k, B (1536) | 1M, A (768) | 1M, B (1536) | Recall |
| --- | --- | --- | --- | --- | --- |
| Brute force (ground truth) | 8,8 / 10,9 ms | 10,6 / 13,5 ms | 51,6 / 53,0 ms | 1.241 / 1.284 ms | 1,000 |
| v1: truy vấn cũ | 12,9 / 13,4 ms | 12,7 / 13,2 ms | 78,9 / 81,5 ms | 67,6 / 70,0 ms | 1,000 |
| v2: CTE `MATERIALIZED` (đã bỏ) | 17,5 / 18,6 ms | 17,3 / 17,8 ms | 127,0 / 136,6 ms | 100,4 / 103,1 ms | 1,000 |
| **v3: bản được giữ lại** | **5,4 / 5,5 ms** | **7,9 / 8,1 ms** | **5,4 / 5,7 ms** | **8,2 / 8,5 ms** | **1,000** |

- Top-50 chưa lọc độ giống cho cùng con số: recall 1,0 ở mọi biến thể, độ trễ chênh dưới 0,2 ms.
- Có hay không có HNSW index sót lại, kết quả của mỗi biến thể đều như nhau. Ở 100k, v3 khi còn index là 5,4 ms (A) và 8,0 ms (B). Không plan nào trong 4.800 lần chạy dùng HNSW.
- Brute force ở 1M, không gian B, mất 1,2 s, vì `enable_indexscan = off` khiến planner sort toàn bộ 400k vector. Con số này chỉ dùng làm ground truth, không phải phương án nào.

## Vì sao v1 và v2 tăng theo kích thước bảng

`EXPLAIN (ANALYZE, BUFFERS)` ở 1M cho thấy hai phần tăng tuyến tính theo kích thước bảng:

1. **Memory chia sẻ trong tenant.** Điều kiện `m.repo_id = $1 OR (m.scope = 'tenant' AND m.repo_id IN (…))` được tính bằng `BitmapOr`: một nhánh là index theo repo (1.000 dòng), nhánh kia là `repo_memories_tenant_scope_idx` không có điều kiện repo, tức **mọi** memory `scope = 'tenant'` của mọi tenant (100k dòng ở 1M). Lọc theo tenant chạy sau đó.
2. **Join sang embedding.** Với v2, planner không biết CTE `MATERIALIZED` chỉ có ~1.400 dòng, nên chọn hash join và quét cả 600k embedding của model qua `repo_memory_embeddings_model_idx` (98 ms). Với v1 cũng là cùng kiểu quét này. Filter RLS còn chạy trên từng dòng của lần quét đó (#855).

v3 xử lý cả hai:
- tách ứng viên thành `UNION` của memory của repo (index `repo_id`) và memory chia sẻ của từng repo trong tenant (index `repo_memories_tenant_scope_idx`, giờ có điều kiện `repo_id`);
- tra embedding của từng ứng viên theo khoá chính qua `CROSS JOIN LATERAL (… OFFSET 0)`. `OFFSET 0` trong `LATERAL` ngăn planner gộp subquery thành join thường, rồi quay lại quét cả model.

Plan ở 1M chỉ còn index scan theo repo và 1.359 lần tra khoá chính: 8,1 ms, đọc 1.457 dòng memory. `OFFSET 0` thứ hai giữ `ORDER BY distance LIMIT` ở ngoài, nên một HNSW index còn sót lại cũng không thể được tìm trước khi lọc theo repo.

## Quyết định về HNSW index

Bỏ:
- **Không truy vấn nào dùng.** Truy vấn duy nhất là `near_memories`, và nó lọc theo repo trước. #829 đo rằng tìm theo HNSW trước rồi lọc sau thì hoặc hụt kết quả, hoặc chậm ~20 lần.
- **Chi phí:** 547 MB ở 100k và 5,5 GB ở 1M. Build ở 1M không còn vừa `maintenance_work_mem = 1GB`. Mọi lần ghi embedding đều phải cập nhật index.
- **Bớt DDL lúc chạy:** server không còn tạo index lúc khởi động, nên `vector_search_ready` chỉ còn kiểm tra (hoặc tạo) extension `vector`. Phép toán `<=>` vẫn cần extension này.
- **Có cách quay lại:** nếu sau này một repo có hàng trăm nghìn memory, có thể thêm lại một index, nhưng lọc theo repo phải nằm trong index (chẳng hạn một index riêng cho mỗi repo), chứ không phải lọc sau.

## Giới hạn

- **Mỗi repo có 1.000 memory.** Chi phí của v3 tỉ lệ với số ứng viên: một repo có 10.000 memory sẽ tốn khoảng 10 lần (ước tính, chưa đo).
- **Vector tổng hợp,** như ở #829.
- **Chỉ đo scope system.** Chi phí RLS khi truy vấn theo tenant thuộc #855.

## Tái hiện

```bash
DB=m100k scripts/vector-bench/up.sh
TENANTS=200 DB=m1m scripts/vector-bench/up.sh      # ~20 phút, ~12 GB đĩa
DB=m100k scripts/vector-bench/compare.sh
DB=m1m scripts/vector-bench/compare.sh
psql postgres://postgres:aegis@127.0.0.1:55432/m1m -f scripts/vector-bench/report.sql
docker stop aegis-vector-bench
```
