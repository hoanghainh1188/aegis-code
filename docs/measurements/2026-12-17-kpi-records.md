# `kpi_records` chỉ đọc phần việc trong phạm vi (#877)

**Kết luận:** khi có phạm vi (danh sách repo, hoặc mốc `since`), `kpi_records` giờ đi từ các job trong phạm vi đó. Truy vấn cũ đọc mọi ledger rồi mới lọc ở cuối.

- **Dashboard của một tenant (10 repo):** 52–68 ms còn 20–22 ms.
- **Báo cáo pilot 60 ngày, cả fleet:** 320–475 ms còn 28–32 ms.
- **Báo cáo pilot 60 ngày, một repo:** 35–52 ms còn 0,4–9 ms.
- **Dashboard toàn fleet (không phạm vi):** vẫn dùng truy vấn cũ. Thời gian không đổi (320–475 ms).

Ledger có record cũ hơn `finished`/`reviewed` (lần lưu record bị lỗi) giờ được đọc gộp. Trước đây mỗi ledger là một truy vấn (N+1). Giờ là một truy vấn cho tất cả, phân trang theo `(ledger_key, id)`.

Migration `20261220090000_ledger_events_ends` thêm partial index `ledger_events (ledger_key, recorded_at) WHERE kind IN ('finished','reviewed')`. Nó cho phép hỏi "record của ledger này có cũ không" bằng index, theo từng ledger trong phạm vi.

## Cách đo

Script ở `scripts/kpi-bench/`:

- `up.sh`: dựng Postgres 17 (`shared_buffers=512MB`, `work_mem=16MB`), chạy mọi migration, nạp `seed.sql`.
- `seed.sql`: 20 tenant × 10 repo, 60k job rải trong 2 năm, mỗi job 15 event và 1–2 run. Có 97 % record mới, 2 % record cũ hơn `finished`, 1 % không có record. Thêm 3.000 ledger CLI nằm ngoài job. Tổng 945k event.
- `old.sql` / `new.sql`: truy vấn cũ và truy vấn có phạm vi mới (`kpi_rows_scoped`).
- `bench.sh old.sql|new.sql`: trung vị `Execution Time` của 5 lần `EXPLAIN ANALYZE` sau một lần chạy làm nóng. Đo với cả custom plan và generic plan.

Bốn trường hợp:

| Tên | `within` | `since` | Tương ứng với |
| --- | --- | --- | --- |
| fleet | NULL | NULL | dashboard của admin |
| tenant | 10 repo | NULL | dashboard của user một tenant |
| fleet-60d | NULL | 60 ngày trước | báo cáo pilot toàn fleet (2 kỳ × 30 ngày) |
| repo-60d | 1 repo | 60 ngày trước | báo cáo pilot một repo |

## Kết quả

Đơn vị ms. Số dòng trả về đặt trong ngoặc.

| Trường hợp | Cũ, custom | Cũ, generic | Mới, custom | Mới, generic |
| --- | --- | --- | --- | --- |
| fleet | 474 (63.000) | 362 | không đổi (*) | không đổi (*) |
| tenant | 57 (3.000) | 68 | **22** (3.000) | **21** |
| fleet-60d | 475 (63.000) | 374 | **32** (5.023) | **28** |
| repo-60d | 35 (300) | 52 | **0,4** (24) | **9** |

(*) Không có phạm vi thì vẫn chạy truy vấn cũ: nó phải gồm cả ledger ngoài job. Hàng "fleet" của `new.sql` (167–319 ms, 60.000 dòng) không phải là thứ chạy thật.

Truy vấn cũ với `since` trả về mọi ledger (63.000 dòng). Lọc theo kỳ được làm sau đó trong `pilot_report.rs`. Truy vấn mới chỉ trả job tạo từ đầu kỳ trước.

### Vì sao truy vấn cũ chậm khi có phạm vi

Plan cũ của trường hợp `tenant`:

- CTE `keys` là UNION của `issue_records`, `stale` và `jobs`: 124k dòng, hash-aggregate còn 63k, khoảng 45 ms.
- CTE `stale` quét mọi event `finished`/`reviewed` (63k) và join với toàn bộ `issue_records`: khoảng 19 ms.
- Bộ lọc repo chỉ áp dụng ở `WHERE` cuối, sau khi các CTE đã chạy xong.

Truy vấn mới bắt đầu từ `jobs` qua index `jobs_repo_status`. "Có stale không" là một `EXISTS` theo từng job, đi qua index `ledger_events_ends`.

Không có partial index thì truy vấn mới chậm hơn đáng kể: trường hợp tenant 39–56 ms, fleet-60d 62–80 ms.

### Đọc gộp ledger stale

Toàn fleet có 1.770 ledger stale (26.550 event). Một tenant có 103.

| Cách đọc | Thời gian (client psql, localhost) |
| --- | --- |
| Mỗi ledger một truy vấn (cũ) | 0,50–0,53 s, 1.770 lượt |
| Gộp, trang 1.000 event (mới) | 0,37–0,39 s, 27 trang |

Đo trên localhost nên độ trễ mạng gần bằng 0. Với database qua mạng, mỗi lượt cộng thêm một round-trip. Khi đó cách cũ tốn thêm khoảng 1.770 × RTT, cách mới thêm 27 × RTT.

## Những gì không đổi

- Dashboard vẫn hiện tổng của mọi thời gian, nên vẫn gọi `kpi_records(within, None)`.
- Báo cáo pilot truyền `since` = ngày đầu của kỳ trước. Nó vốn chỉ dùng job tạo trong hai kỳ. Review round có PR gốc tạo trước `since` bị bỏ qua, đúng như trước (`fold_rounds` bỏ round không có PR gốc trong tập dòng).
- Kết quả từng record giống hệt folding ledger. Test `kpi_records_in_a_scope_are_the_folded_ones` và `stale_ledgers_are_read_in_one_go_across_pages` kiểm tra điều này.
