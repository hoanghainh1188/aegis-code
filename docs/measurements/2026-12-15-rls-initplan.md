# Policy RLS tính tenant một lần mỗi truy vấn (#855)

**Kết luận:** migration `20261219090000_rls_initplan` viết lại cả 27 policy `tenant_isolation`. Hàm `aegis_tenants()` giờ được tính một lần mỗi truy vấn (dạng InitPlan). Phép kiểm tra repo được hash một lần, thay cho một lần `EXISTS` trên mỗi dòng.

Số đo trên truy vấn vector của memory (#854), 100k dòng:
- **Request theo tenant:** 14–20 ms còn 6–10 ms, ngang với superuser (không qua RLS).
- **Scope `system`:** bằng superuser trong biên nhiễu của phép đo (±0,7 ms).

Quy tắc của policy giữ nguyên:
- `NULL`: thấy mọi dòng;
- `'{}'`: không thấy dòng nào;
- một mảng: chỉ thấy dòng của các tenant trong mảng;
- dòng không gắn repo: không thuộc tenant nào.

Báo cáo trước đó: [vector-recall-100k](2026-12-15-vector-recall-100k.md) (#829) và [vector-filter-first](2026-12-15-vector-filter-first.md) (#854).

## Cách đo

Máy, image và dữ liệu giống #829 (100k memory, 20 tenant, 100 repo).

Truy vấn đo là truy vấn production v3 của #854, 400 truy vấn. Mỗi truy vấn chạy hai lần, lấy số của lần thứ hai. Script là `scripts/vector-bench/rls-initplan.sh`. Nó đặt ba policy mà truy vấn này đọc (`repos`, `repo_memories`, `repo_memory_embeddings`) lần lượt ở dạng cũ và dạng mới, rồi chạy truy vấn với role `aegis_tenant` trong ba scope:

| Scope | Thiết lập | Tương ứng với |
| --- | --- | --- |
| system | `app.scope = 'system'` | worker, webhook |
| mọi tenant | `app.tenant_ids` = cả 20 tenant | user web có quyền ở mọi tenant |
| một tenant | `app.tenant_ids` = tenant của repo được hỏi | user web thông thường |

Mốc so sánh là superuser, vốn không đi qua RLS.

## Kết quả

Số liệu là p50 / p95 của top-50, đơn vị ms. Recall đều là 1,0 ở mọi cấu hình.

| Scope | A (768 chiều), cũ | A, mới | B (1536 chiều), cũ | B, mới |
| --- | --- | --- | --- | --- |
| Superuser (không RLS) | 5,2 / 5,8 | (cùng) | 9,3 / 10,6 | (cùng) |
| system | 5,5 / 6,1 | 5,4–5,9 / 6,0–6,6 | 8,4 / 9,0 | 8,5–8,7 / 9,5–9,9 |
| mọi tenant | 16,6 / 17,7 | **6,0 / 6,7** | 20,1 / 22,5 | **9,4 / 10,0** |
| một tenant | 14,2 / 16,7 | **6,0 / 6,3** | 17,0 / 17,9 | **9,4 / 9,8** |

- **Scope `system` gần như không thay đổi:** truy vấn #854 chỉ đọc khoảng 1.400 dòng, nên lần gọi `aegis_tenants()` trên mỗi dòng ở dạng cũ chỉ tốn khoảng 0,3 ms. Với truy vấn #829 (bitmap scan cả 60k vector), chính phần này là khoản +50 % (12,9 ms so với 8,6 ms), và dạng InitPlan đã xoá được nó. Kết quả ở hai lượt chạy mới lệch nhau tới 0,7 ms, cùng cỡ với chênh lệch so với superuser.
- **Đường theo tenant nhanh hơn 2–3 lần,** và giờ chỉ chậm hơn superuser chưa đến 1 ms.

## Nguyên nhân "5×" ở đường theo tenant

Số đo #829 chạy theo tenant mất 60–64 ms, trong khi system scope chỉ 13 ms. `EXPLAIN ANALYZE` cho thấy hai khoản chi phí, cả hai đều chạy trên từng dòng:

1. Policy của `repo_memories` gọi `aegis_tenant_repo(repo_id)`. Postgres không inline hàm này: plan giữ nguyên lời gọi `aegis_tenant_repo(repo_id)` trong filter, nên mỗi memory được quét là một lần gọi hàm, và mỗi lần gọi lại chạy một truy vấn `EXISTS` trên `repos`. Truy vấn đó cũng phải đi qua policy của `repos`. Ở truy vấn #854, index scan trên 1.000 memory của repo mất 7,4 ms; với policy mới, chính lần quét đó chỉ còn khoảng 0,2 ms.
2. `aegis_tenants()` bị inline thành `COALESCE(current_setting(…)…)` và được tính lại trên từng dòng của mỗi lần quét.

Dạng mới (`repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[]))`) cho ra một `hashed SubPlan`. Danh sách repo của các tenant được dựng một lần, sau đó mỗi dòng chỉ cần tra trong bảng hash. Còn `aegis_tenants()` được tính một lần dưới dạng `InitPlan`.

Ở truy vấn #854, phần lớn chênh lệch đã biến mất từ trước vì truy vấn chỉ đọc ứng viên của một repo. Phần còn lại (8–11 ms ở dạng cũ) đúng là chi phí của `aegis_tenant_repo` trên khoảng 1.400 memory.

Hàm `aegis_tenant_repo` vẫn được giữ lại trong schema, nhưng không còn policy nào gọi nó.

## Giới hạn

- **Chỉ đo truy vấn vector của memory.** Các bảng khác (`jobs`, ledger, audit…) dùng cùng mẫu policy, nên cũng hưởng lợi theo cùng cơ chế, nhưng chưa được đo riêng.
- **Chỉ đo ở 100k dòng.**

## Tái hiện

```bash
DB=m100k scripts/vector-bench/up.sh
DB=m100k scripts/vector-bench/rls-initplan.sh
psql postgres://postgres:aegis@127.0.0.1:55432/m100k -f scripts/vector-bench/report.sql
docker stop aegis-vector-bench
```
