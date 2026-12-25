# Uyumluluk ve ölçüm sonuçları

Bütün sonuçlar burada durur ve her sürümde yenilenir. Çalıştırılmayan testler de yazılır.

**Sürüm 0.0.1, 25 Aralık 2026** (Windows 11, tek bilgisayar; aynı anda başka derlemeler de sürüyordu).

## Web Platform Tests: çizim testleri
Sürüm `a505199f31`. Bir test iki sayfadır: resimleri aynı (ya da bilerek farklı) olmalıdır. Pencere 800×600'dür. Yalnızca JavaScript istemeyen testler çalışır.

| Alan | Önce | Şimdi | Geçen | Kalan | Çalışmayan: JavaScript | Baskı | Karşılaştırma sayfası yok |
|---|---|---|---|---|---|---|---|
| CSS2 | %34,2 | %80,7 | 4758 | 1138 | 488 | 150 | 2723 |
| css-backgrounds | %25,9 | %59,4 | 291 | 199 | 165 | 0 | 48 |
| css-cascade | %26,5 | %50,0 | 17 | 17 | 115 | 7 | 4 |
| css-color | %28,5 | %56,6 | 175 | 134 | 87 | 0 | 2 |
| css-flexbox | %43,1 | %63,5 | 609 | 350 | 475 | 16 | 41 |
| css-grid | %22,2 | %28,7 | 496 | 1235 | 955 | 1 | 47 |
| css-position | %18,4 | %25,0 | 34 | 102 | 285 | 3 | 1 |
| css-tables | %31,1 | %49,0 | 74 | 77 | 212 | 6 | 23 |
| css-text | %44,5 | %46,3 | 680 | 789 | 509 | 0 | 58 |
| css-values | %37,1 | %43,4 | 76 | 99 | 365 | 2 | 16 |
| selectors | %21,7 | %36,7 | 44 | 76 | 446 | 0 | 14 |
| html/rendering | %55,4 | %54,7 | 156 | 129 | 256 | 8 | 24 |
| **Toplam** | **%34,1** | **%63,0** | **7410** | **4345** | **4358** | **193** | **3001** |

- Oran, çalıştırılan 11.755 testin oranıdır. Seçilen klasörlerde 7552 test daha vardır ve çalıştırılmadı; hepsi kalan sayılırsa oran %38,4'tür.
- WPT'nin öbür klasörleri (DOM, fetch, canvas, SVG, diğer CSS modülleri) hiç denenmedi. Bu sayılar bütün WPT'nin oranı değildir ve başka tarayıcıların yayımladığı oranlarla karşılaştırılamaz.
- Artışın büyük bölümü tek nedendendir: CSS2 testleri XHTML'dir ve motor XHTML okuyamıyordu. İlk adımda (XHTML, kutu içi kaydırma, sabit öğeler) oran %52,9 oldu, sonraki yerleşim düzeltmeleriyle %58,3, arka plan resimleri, gölgeler ve dönüşümler gelince %61,9, `@import`, SVG çizimleri ve seçici düzeltmeleri gelince %63,0.
- Bazı testler önceden yanlışlıkla geçiyordu: iki sayfa da aynı biçimde yanlış çiziliyordu. Arka plan resimleri çizilmeye başlayınca 52 test geçmez oldu; resimlerine bakılan 8 tanesinden 6'sı böyleydi, 52'nin hepsi incelenmedi. Son birleştirmede 118 test daha geçti, 5'i geçmez oldu; bu 5'in resimlerine bakıldı: ikisi önceden yanlışlıkla geçiyordu, ikisi adlı grid çizgilerinin, biri tablodaki hücresiz içeriğin eksiğidir.
- css-grid'de kalanların çoğu `grid-lanes` ve `subgrid`'dir; ikisi de desteklenmez. Dikey yazı, `::first-line` ve `border-image` de eksiktir.

Çalıştırmak için:
```
sh tools/wpt.sh D:/yol/wpt
cargo run --profile compat -p fang-app --example reftest -- D:/yol/wpt css/css-flexbox
```

CI yalnızca css-flexbox, css-position, css-tables ve html/rendering'i çalıştırır. Beklenen kalanlar `crates/fang-app/examples/reftest/failures.txt` içindedir; listede olmayan 40'tan çok yeni hata CI'ı durdurur. Liste bu bilgisayarın yazı tipleriyle yapıldı.

## test262: JavaScript dili
Sürüm `3bdf15a6e2`, 24 Aralık 2026. Geçen 42.292, kalan 103, çalıştırılmayan 6657: çalıştırılanların %99,8'i, hepsinin %86,2'si. Ayrıntılar: [JS.md](JS.md). Bu pakette yeniden çalıştırılmadı.

## RAM ve hız
`python tools/membench.py` ölçer (yaklaşık bir dakika). RAM, tarayıcının ve bütün sayfa süreçlerinin özel çalışma kümesidir. Sayfaları betik kendi üretir: yalnızca yazı ve kutu vardır, resim ve JavaScript yoktur. Gerçek siteler daha çok ister.

| Durum | RAM | 5 saniyede işlemci (boşta) | Süreç | Bütçe |
|---|---|---|---|---|
| Boş sekme | 15,9 MB | 0 ms | 1 | 30 MB |
| Makale | 17,9 MB | 0 ms | 2 | 80 MB |
| 1500 satırlık tablo | 20,0 MB | 0 ms | 2 | - |
| Flex, grid, yapışkan öğeler | 17,8 MB | 0 ms | 2 | - |
| 5 sekme, hepsi yüklü | 28,5 MB | 16 ms | 6 | 150 MB |

- Kutu içi kaydırma ve sabit öğeler olmadan aynı sürüm bu sayfalarda 15,8 / 17,6 / 20,1 / 17,7 / 28,7 MB kullandı. Fark ölçüm oynaması kadardır.
- Program 16,9 MB'tır.
- Açılıştan resme kadar (`--screenshot`) 5 denemenin en iyisi 97–120 ms'dir (kaydırma olmadan 96–116 ms); fark ölçüm oynaması kadardır.
- 20 sekme ve gerçek siteler bu araçla ölçülmez.
