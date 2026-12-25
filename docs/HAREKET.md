# Hareket kuralları

Fang'da neyin, ne kadar sürede ve nasıl hareket ettiği. Değerler Brave'in de kullandığı Chromium'un açık kaynak kodundan okundu; kod oradan alınmadı, yalnızca süreler ve eğriler aynı. Kod: `crates/fang-ui/src/motion.rs` (eğriler ve süreler) ve `crates/fang-app/src/app/motion.rs` (nerede kullanıldıkları).

## Sekmeler

| Ne olunca | Ne olur | Süre | Eğri | Chromium'daki yeri |
|---|---|---|---|---|
| Sekme açılınca | Sıfır genişlikten büyür, diğerleri yer açar | 200 ms | hızlı başlar | `bounds_animator.h` |
| Sekme kapanınca | Daralarak yok olur, diğerleri kayar | 200 ms | hızlı başlar | `tab_container.cc` |
| Sekme sürüklenince | Fareyi gecikmesiz izler, diğerleri kayarak yer açar | 200 ms | hızlı başlar | `tab_container.cc` |
| Sekme bırakılınca | Yerine kayar | 200 ms | hızlı başlar | `tab_container.cc` |
| Fareyle sekme kapatınca | Kalan sekmeler genişlemez, sıradaki çarpı farenin altına gelir. Fare sekmelerden ayrılınca genişlerler | 200 ms | hızlı başlar | `horizontal_tab_closing_helper.cc` |
| Fare sekmeye gelince | Işık yavaşça gelir, ayrılınca yavaşça söner | 200 ms | gelirken hızlı, giderken yavaş başlar | `glow_hover_controller.cc` |
| Başka açık sekmeye geçince | Hemen değişir, geçiş yok | - | - | - |
| Sekme uyuyunca | Simgesi hemen küçülür ve solar, çevresine kesik bir halka gelir | - | - | Görünüş Brave'deki gibi, geçişsiz olması bizim tercihimiz |
| Pencere boyu değişince | Sekmeler hemen yerine oturur | - | - | `tab_container.cc` |
| Sayfa yüklenirken | Yay döner: 5 ile 270 derece arasında uzayıp kısalır, bir tur 1568 ms | 667 ms'de uzar, 667 ms'de kısalır | (0,4 0 0,2 1) | `paint_throbber.cc` |
| Fare sekmenin üstünde bekleyince | Tam başlığı, siteyi ve sayfanın RAM'ini (uyuyorsa boşalan RAM'i) gösteren kart belirir. Dar sekmede 300 ms, geniş sekmede 800 ms bekler | 200 ms gelir, 150 ms gider | (0,4 0 0,2 1) | `tab_hover_card_controller.cc`, `widget_fade_animator.h` |
| Kart açıkken yandaki sekmeye geçince | Beklemeden o sekmenin altına kayar. Kapandıktan sonra 300 ms içinde dönülürse de beklemez | 200 ms | (0,4 0 0,2 1) | `bubble_slide_animator.cc` |

## Düğmeler

| Ne olunca | Ne olur | Süre | Chromium'daki yeri |
|---|---|---|---|
| Fare araç çubuğu, pencere ya da yer imi düğmesine gelince | Işık yavaşça gelir ve söner | 250 ms | `ink_drop_impl.cc` |
| Fare kendi sayfalarımızdaki düğme ve satırlara gelince | Işık yavaşça gelir ve söner | 250 ms | `toggle_button.cc` |
| Ayarlardaki anahtara basınca | Topuz kayar, renk değişir | 80 ms | `toggle_button.cc` |

## Kaydırma

| Ne olunca | Ne olur | Süre | Chromium'daki yeri |
|---|---|---|---|
| Tekerlek | Yumuşak kayar. Kısa yol 200 ms, uzun yol 100 ms | 100-200 ms | `scroll_offset_animation_curve.cc` |
| Tekerlek kayma bitmeden yine dönünce | Hız sıçramaz, tek bir hareket gibi sürer | 100-200 ms | aynı dosya, `UpdateTarget` |
| Ok, boşluk, Page Up/Down, Home, End, kaydırma çubuğunun boş yeri | Yumuşak kayar | 150 ms | aynı dosya |
| Yazı seçerken fare pencerenin üstüne ya da altına çıkınca | Fare hareket ettikçe sayfa o yöne kayar, uzaklaştıkça hızlanır | 150 ms | Bizim tercihimiz |
| Dokunmatik yüzey, çubuğu sürükleme | Parmağı ya da fareyi gecikmesiz izler | - | - |

## Sayfalar ve menüler

| Ne olunca | Ne olur | Süre | Kaynak |
|---|---|---|---|
| Siteye gidince | Yenisinden görülecek bir şey gelene kadar eski sayfa ekranda kalır, boş ekran görünmez | - | Chromium'daki davranış |
| Yeni sayfanın ilk hali gelince | Eskisinin içinden belirir | 120 ms | **Bizim tercihimiz.** Chromium burada geçiş yapmaz |
| Yeni sekme, menü ve pencereler açılınca | Yumuşakça belirir (yeni sekme koyu zeminden) | 120 ms | Süre `slide_animation.h`, kullanım yeri bizim tercihimiz |
| Menü ya da pencere kapanınca | Yumuşakça söner | 100 ms | Bizim tercihimiz |
| Menüde satır değişince | Işık fareyi gecikmesiz izler | - | - |

## Genel kurallar

- Windows'ta "animasyon efektleri" kapalıysa hiçbir şey hareket etmez.
- Resimler ekranın yenilenmesini bekleyerek çizilir; 60, 120 ve 144 Hz ekranlarda adımlar eşittir.
- Hiçbir şey hareket etmiyorken hiçbir şey çizilmez, işlemci kullanılmaz.
- Yalnızca sekme ya da düğme hareket ediyorsa yalnızca üst şerit yeniden çizilir.
- Tıklama, ekranda son görülen yere göre değerlendirilir.

## Henüz yok

- Kartta sayfanın küçük resmi.
- Sayfaların kendi CSS geçişleri ve animasyonları (iş sırasında 17. paket).
