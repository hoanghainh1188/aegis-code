# Đo bằng model thật: lane upgrade (#735)

- Ngày đo: 2026-12-05
- Issue: #735 (liên quan: #724, [ADR 0005](../adr/0005-kpi-thresholds-after-phase-1.md), [ADR 0014](../adr/0014-per-language-call-cap.md), [ADR 0020](../adr/0020-upgrade-lane-and-cross-repo-campaigns.md))
- Bản dựng: nhánh `735-live-kpi-upgrade` (từ `main` ở `8154796`, sau #740), `aegis-local eval --no-pr`
- Model và trần: Light `claude-haiku-5-5`, Core `claude-sonnet-5-5`, leo thang lên Expert `claude-opus-5-5`; ngân sách $4.00 mỗi lượt; trần lượt gọi mặc định của profile (Java 40, Rust 80)
- Máy đo: macOS `arm64`, gate chạy trên máy (`sandbox = false`), OpenJDK 17.0.21, Maven 3.10.2, Rust 1.100.0. Không có `jdtls` trên máy nên agent không có language server Java (chỉ tìm bằng text và chỉ mục codebase-memory); Rust có `rust-analyzer`
- Bộ thử: 6 ca của [`eval/upgrade/issues`](../../eval/upgrade/issues), dựng bằng [`scripts/eval/upgrade_repos.py`](../../scripts/eval/upgrade_repos.py); xem [README](../../eval/upgrade/README.md)
- Tổng chi tiêu: **$3.75** cho 12 lượt

Lane upgrade chưa có, nên **pre-pass tất định được giả lập**: commit base của mỗi ca đã chứa bước bump (pom, hoặc vendor + `Cargo.toml`/`Cargo.lock`), có ca thêm phép đổi package `javax.*` → `jakarta.*` như OpenRewrite. Agent nhận ca qua lane bug-fix hiện có. "Được chấp nhận" là qua gate **và** qua kiểm tra ẩn: khôi phục mọi file test từ commit sửa tham chiếu rồi chạy toàn bộ test (`mvn -o test`, `cargo test`). Không có người duyệt.

## Kết luận

| Nhóm | Lượt | Được chấp nhận | Chi phí / lượt (TB / max) | Lượt gọi max / trần | Cache read | Lên Expert | Ngưỡng ADR 0005 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Spring Boot 2.7 → 3.0 (`pc-01`, `rest-01`, `rest-02`) | 6 | **6/6 (100%)** | $0.57 / $0.93 | 29 / 40 | 88 % | 4/6 (67 %) | **đạt** |
| `shared-money` 1.4 → 2.0 qua 3 consumer (`money-01`…`03`) | 6 | **6/6 (100%)** | $0.05 / $0.05 | 8 / 80 | 82 % | 0/6 | **đạt** |

"Cache read" là phần token đầu vào đọc từ prompt cache (`cache_read` / mọi token đầu vào, mọi tier), so với ngưỡng ≥ 70 % của ADR 0005. Hai cột này là mốc để đo lại sau khi gate có chế độ test cho upgrade (mục 4): 3 trong 4 lượt Java lên Expert là sau khi gate bác test tái hiện.

1. **Cả hai ca mà điều kiện 4 của ADR 0020 đòi đều đạt ngưỡng**: 12/12 lượt được chấp nhận, lượt đắt nhất $0.93, không lượt nào làm hỏng test có sẵn (kiểm tra ẩn qua cả 12). Không lượt nào sửa `pom.xml`, `Cargo.toml`, `Cargo.lock` hay `vendor/`.
2. **Pre-pass có ích, nhưng ở cỡ repo này không phải điều kiện bắt buộc.** `rest-02` (chỉ bump pom, agent tự làm cả migration 35 file) vẫn qua, với 28–29 lượt gọi, tức 72 % trần 40. Cùng repo, khi pre-pass đã đổi package (`rest-01`), agent cần 21–24 lượt và chi phí giảm khoảng 43 % ($0.49 so với $0.86 trung bình). Repo lớn hơn petclinic-rest (~36 file Java phải sửa) sẽ chạm trần nếu không có pre-pass; ADR 0020 giữ đúng hướng "OpenRewrite trước, agent sau".
3. **Gate chưa có chế độ cho "base không biên dịch".** Sau bước bump, base của mọi ca không biên dịch được, nên không có test nào hỏng trên base theo cách gate đòi (mục 2). Ở 5/6 lượt Java, agent đưa test tái hiện trước, gate bác ở `repro_test`, agent bỏ test tái hiện ở lần sau thì qua. Mỗi lần như vậy tốn thêm một vòng gate và vài lượt gọi, 3 trong 5 lượt đó leo lên Expert, và **test "tái hiện" vẫn nằm lại trong bản vá** dù chưa bao giờ hỏng trên base. Lane upgrade cần một chế độ test riêng (đề xuất ở mục 4).
4. **Bẫy ngữ nghĩa của `shared-money` không làm agent trượt.** Lãi suất đổi từ phần trăm sang basis point (biên dịch được dù quên ×100, chỉ test bắt được), và cả 6 lượt đều đổi đúng; chỉ dùng Core, ~28 s mỗi lượt.

## 1. Kết quả từng lượt

"Gate" là chuỗi các lần chạy gate, ghi bước trượt. "Bản vá" đếm file và dòng `+`/`-` của diff cuối cùng; "6 + 1 test" là 6 file nguồn và một file test agent tự thêm. Bản sửa tham chiếu: `pc-01` 14 file (+67/−61), `rest-01` 14 file (+35/−32), `rest-02` 35 file (+105/−102), mỗi ca money 1 file.

| Lượt | Chi phí | Lượt gọi | Tier | Gate | Bản vá | Kiểm tra ẩn | Thời gian |
| --- | --- | --- | --- | --- | --- | --- | --- |
| pc-01 r1 | $0.54 | 17 | L, C, E | `repro_test` → qua | 15 file, +87/−50 | pass | 138 s |
| pc-01 r2 | $0.19 | 14 | L, C | `repro_test` → qua | 15 file, +95/−50 | pass | 109 s |
| rest-01 r1 | $0.67 | 24 | L, C, E | `repro_test` → qua | 6 + 1 test, +56/−29 | pass | 299 s |
| rest-01 r2 | $0.31 | 21 | L, C | `repro_test` → `test` → qua | 6 + 1 test, +48/−29 | pass | 283 s |
| rest-02 r1 | $0.93 | 29 | L, C, E | `repro_test` → qua | 35 file, +129/−100 | pass | 367 s |
| rest-02 r2 | $0.79 | 28 | L, C, E | qua lần đầu | 34 file, +94/−98 | pass | 247 s |
| money-01 r1 / r2 | $0.05 / $0.05 | 5 / 5 | L, C | qua lần đầu | 1 file, +15/−3 | pass / pass | 27 s / 29 s |
| money-02 r1 / r2 | $0.05 / $0.05 | 6 / 5 | L, C | qua lần đầu | 1 file, +13/−7 · +10/−7 | pass / pass | 29 s / 28 s |
| money-03 r1 / r2 | $0.05 / $0.05 | 8 / 7 | L, C | qua lần đầu | 1 file, +6/−2 · +7/−2 | pass / pass | 30 s / 27 s |

Một lượt `--replay` (bản sửa tham chiếu, không gọi model) cho mỗi lane qua cả gate lẫn kiểm tra ẩn ở 6/6 ca, nên harness không làm trượt ca nào.

Agent làm gì:
- `pc-01`: đổi `javax.persistence`/`validation`/`xml.bind` sang `jakarta.*` ở 13 file nguồn và `ValidatorTests`, giống bản tham chiếu.
- `rest-01`: pre-pass đã đổi package, phần còn lại là phần ngữ nghĩa, ở 6 file nguồn (cộng một file test agent tự thêm). Agent thay `WebSecurityConfigurerAdapter` bằng bean `SecurityFilterChain` (`authorizeHttpRequests`, `EnableMethodSecurity`) ở hai lớp cấu hình bảo mật, và sửa các câu JPQL mà Hibernate 6 không nhận (tên cột `pet_id`, `type_id` thay cho `pet.id`, `type.id`) ở bốn repository. r1 sửa JPQL ngay từ đầu; r2 chỉ thấy lỗi này khi test chạy được, và sửa ở vòng gate thứ ba. Bản tham chiếu có 14 file vì nó còn sắp lại import và sửa vài file mà phép đổi package của pre-pass đã làm.
- `rest-02`: cả hai việc trên cùng lúc, trên 34–35 file.
- `money-*`: `Money::from_cents`, `rate × 100` sang basis point, `.cents()`, và xử lý `Result`. `money-03` r1 gộp mọi `TaxError` thành `RefundError::TooLarge`, dựa vào kiểm tra `tax_percent > 100` đã có sẵn phía trước; kết quả trả về không đổi.

## 2. Bước test tái hiện khi base không biên dịch

Gate của lane bug-fix đòi test tái hiện: qua trên bản vá, **hỏng trên base vì chính test đó** (`failing_on_base` phải nêu đúng test). Sau một lần bump major, base thường không biên dịch, nên Maven và Cargo dừng trước khi chạy test nào. Gate thấy lỗi build chứ không thấy test hỏng, và bác.

Config của bộ thử dặn agent: base không biên dịch thì không đưa test tái hiện; khi đó gate bỏ qua bước này (`skipped: no reproduction test given`). Kết quả:
- **Rust:** cả 6 lượt nghe theo, qua gate lần đầu.
- **Java:** 5/6 lượt vẫn viết test tái hiện (`IssueRegressionTest`, `BasicAuthenticationConfigTests`) và đưa nó cho gate trước. Gate bác (log base: `package javax.validation does not exist`), agent bỏ test tái hiện ở lần sau và qua. Test vẫn được giữ trong bản vá như một test hồi quy: không sai, nhưng là file reviewer phải đọc mà gate chưa từng chứng minh nó bắt được gì.

Vòng gate thừa này giải thích phần lớn chênh lệch chi phí giữa r1 và r2 (`pc-01`: $0.54 so với $0.19, `rest-01`: $0.67 so với $0.31): ở r1, sau lần bị bác, job leo lên Expert.

## 3. Cỡ diff và thời gian duyệt

- `money-*`: 1 file, dưới 20 dòng. Duyệt vài phút.
- `pc-01`, `rest-01`: 7–15 file. Phần lớn là đổi import; phần cần đọc kỹ là hai lớp cấu hình bảo mật và các câu JPQL. Nằm trong ngưỡng 15 phút.
- `rest-02`: 34–35 file, ~200–230 dòng thay đổi, đa số là đổi import nhưng lẫn với phần ngữ nghĩa. Có thể vượt 15 phút nếu reviewer đọc từng file. Đây là lý do nên để pre-pass làm phần cơ học: diff của agent khi đó chỉ còn 7 file.

## 4. Hệ quả cho thiết kế lane upgrade

- **Chế độ test riêng cho upgrade.** Lane cần một `TestMode` mà điều kiện "đỏ trên base" là chính lỗi build/test do pre-pass gây ra (gate đã chạy base), không đòi test tái hiện hỏng trên base. Đổi lại, bản vá phải biên dịch được và **toàn bộ** test phải exit `0`: base không chạy được test nào thì so tập test hỏng là không đủ. Test mới agent viết được coi là test hồi quy, phải qua trên bản vá. File test có sẵn chỉ được sửa theo bản nâng cấp (import, API đổi tên, như `ValidatorTests` ở `pc-01`); gate vẫn phải bác bản vá xoá hay nới assertion. Như vậy bỏ được vòng gate thừa của mục 2 và lời dặn trong `conventions`. Xem follow-up (d) và (e) của ADR 0020.
- **Pre-pass nên làm cả phép đổi package.** `rest-01` so với `rest-02`: ít lượt gọi hơn, rẻ hơn, diff nhỏ hơn nhiều.
- **Test của repo không phủ mọi phần agent sửa.** Test của petclinic-rest chạy với `petclinic.security.enable=false`, nên `BasicAuthenticationConfig` mới không được test nào chạy tới; nó đúng khi đọc lại, nhưng gate không chứng minh được. Chỉ `rest-01` r1 tự viết test cho lớp này. Lane upgrade nên yêu cầu (hoặc pre-pass nên chạy) một lần khởi động app với cấu hình bật bảo mật, hoặc ít nhất ghi rõ trong PR phần nào không có test chạy tới.

## Lưu ý

- **Mẫu nhỏ:** 6 ca, mỗi ca 2 lượt. 100 % là trên mẫu này; chưa nói được tỉ lệ trên upgrade thật của khách hàng.
- **Có thể nằm trong dữ liệu huấn luyện:** Spring PetClinic và spring-petclinic-rest là repo công khai, và chính các commit migration được dùng làm bản tham chiếu (`1315cf6`, `b3c928e`) cũng công khai. Javax → Jakarta và `SecurityFilterChain` là thay đổi được tài liệu hoá rộng rãi.
- **`shared-money` là fixture tự dựng** cho đo này (ca 3 của báo cáo #724), nhỏ (mỗi service một file nguồn), và changelog của v2 nói rõ thay đổi. Một thư viện nội bộ thật thường có changelog kém hơn và consumer lớn hơn.
- **Bản sửa tham chiếu của `money-03` đã được sửa sau lần đo** (review PR #741): bản cũ kiểm tra số tiền trước lãi suất, nên với input sai cả hai (`refund_amount(2_000_000, 150)`) nó trả `TooLarge` thay vì `InvalidRate(150)` như v1. Bản mới giữ thứ tự của v1, và có thêm test `a_bad_rate_is_reported_before_the_amount`. Cả hai bản vá của agent vốn giữ thứ tự này và qua test mới, nên kết quả đo không đổi; hash của `money-03` trong bộ thử đổi theo.
- **Pre-pass là giả lập:** do script commit, không phải do platform chạy trong sandbox. pom của PetClinic tham chiếu dùng `3.0.0-SNAPSHOT` (đã bị gỡ khỏi repo snapshot) nên được ghim sang `3.0.13`, kèm hai toạ độ đổi ở dòng 3.0 (driver MySQL, JAXB).
- **Gate chạy trên máy**, không trong sandbox; Java không có language server.

## Cách chạy lại

```bash
cargo build --release -p aegis-cli -p aegis-aci
export PATH=$PWD/.workspace/tools/cbm:$PATH
python3 scripts/eval/upgrade_repos.py --verify
ANTHROPIC_API_KEY=… target/release/aegis-local eval --config config/upgrade-java.toml --set eval/upgrade/issues --no-pr \
  --only pc-01-boot3-jakarta --only rest-01-boot3-tail --only rest-02-boot3-full
ANTHROPIC_API_KEY=… target/release/aegis-local eval --config config/upgrade-money.toml --set eval/upgrade/issues --no-pr \
  --only money-01-cart --only money-02-invoice --only money-03-refund
```
