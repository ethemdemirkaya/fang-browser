# Fang özellik listesi

Kaynak: Brave 159.1.101.68 (Windows) program dosyaları ve `brave/brave-core` deposu, 24 Aralık 2026.
Hangi Brave bileşeninin hangi maddeye bağlandığı [KAPSAMA.md](KAPSAMA.md) dosyasındadır.

**Durum**
- **A**: Aynısı yapılabilir.
- **B**: Yapılır ama Brave'in sunucusu yerine başka bir servis ya da kullanıcının kendi hesabı/sunucusu gerekir.
- **C**: Kısmi olabilir ya da önce denenmesi gerekir.
- **D**: Olmayacak. Brave'in şirket altyapısına bağlı ya da proje kararıyla çıkarıldı.

**Faz** sütunu [PLAN.md](PLAN.md) içindeki fazdır.

## 1. Kalkanlar (SHD)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| SHD-01 | Reklam ve izleyici engelleme | Standart / agresif / kapalı; `adblock` kütüphanesi (Brave'in kendi motoru, MPL-2.0) | A | 4 |
| SHD-02 | Filtre listeleri | EasyList, EasyPrivacy, uBlock listeleri, bölgesel listeler (Türkçe dahil), otomatik güncelleme | A | 4 |
| SHD-03 | Liste aboneliği ve özel kurallar | URL ile liste ekleme, elle kural yazma, geliştirici modu | A | 4 |
| SHD-04 | Kozmetik filtre | Boş reklam kutularını gizleme, prosedürel filtreler, engellenen öğeyi daraltma | A | 4 |
| SHD-05 | Scriptlet ve kaynak değiştirme | Sayfa scriptlerinden önce çalışan enjeksiyon | A | 4 |
| SHD-06 | CNAME maskesi açma | Alt alan adı arkasına gizlenen izleyiciler; kendi DNS sorgumuzla | A | 5 |
| SHD-07 | Eleman engelleyici | Sağ tıkla öğe seçip gizleme; gizli pencerede ayrı izin | A | 4 |
| SHD-08 | Çerez uyarısı ve bildirim istemi listeleri | "Çerezleri kabul et" kutularını ve bildirim isteklerini gizleme | A | 4 |
| SHD-09 | Sosyal medya gömüleri | Facebook, X, LinkedIn gömülerini ayrı ayrı aç/kapat | A | 4 |
| SHD-10 | HTTPS'ye yükseltme | Standart / sıkı / kapalı, site istisnaları | A | 4 |
| SHD-11 | Script engelleme | Site bazında JavaScript kapatma, tek tek scripte izin | A | 4 |
| SHD-12 | Çerez denetimi | Üçüncü taraf engelleme, hepsini engelleme, site istisnası | A | 4 |
| SHD-13 | Parmak izi koruması | Canvas, WebGL, WebGPU, ses, font, ekran, dil, eklenti, donanım, bellek, klavye, medya aygıtı, USB seri no, konuşma sesi, user-agent değerlerini site başına değiştirme | A | 5 |
| SHD-14 | Site bazında uyumluluk ayarı | Bozulan sitede yalnızca bir parmak izi korumasını kapatma | A | 5 |
| SHD-15 | Dil azaltma | Sitelere yalnızca ana dili bildirme | A | 5 |
| SHD-16 | Referrer kırpma | Siteler arası yönlendiren adresini kısaltma | A | 4 |
| SHD-17 | İzleme parametresi temizleme | `utm_`, `fbclid`, `gclid` vb. | A | 4 |
| SHD-18 | Temiz bağlantı kopyalama | Menü komutu, varsayılan yapma seçeneği | A | 4 |
| SHD-19 | Debounce | Yönlendirme izleyicilerini atlayıp doğrudan hedefe gitme | A | 4 |
| SHD-20 | De-AMP | AMP sayfası yerine asıl sayfayı açma | A | 4 |
| SHD-21 | Alan adı engelleme ekranı | Bilinen izleyici alana girerken uyarı sayfası | A | 4 |
| SHD-22 | Global Privacy Control | `Sec-GPC` başlığı ve `navigator` değeri | A | 4 |
| SHD-23 | Geçici depolama | Üçüncü taraf ve birinci taraf depolamayı sekme kapanınca silme | A | 5 |
| SHD-24 | Beni unut / Shred | Site kapanınca ya da düğmeyle site verisini ve geçmişini silme | A | 5 |
| SHD-25 | Kalkan paneli ve sayaç | Site bazında aç/kapat, gelişmiş görünüm, engellenen sayısı, araç çubuğu rozeti | A | 4 |
| SHD-26 | Yalnızca reklam engelleme modu | Sade kip | A | 4 |
| SHD-27 | Bozuk site bildirimi | Kendi GitHub deposuna taslak açar; kullanıcı onaylamadan bir şey gitmez | B | 9 |
| SHD-28 | Google/Facebook giriş izni | Eski tip Google girişi için çerez izni sorma | A | 5 |
| SHD-29 | Resim üstverisi silme | Yüklenen resimdeki EXIF/konum bilgisini temizleme | A | 5 |
| SHD-30 | PSST | Bilinen sitelerde gizlilik ayarlarını otomatik önerme | A | 9 |
| SHD-31 | Trafik kuralları | Kullanıcının istek engelleme/yönlendirme kuralları | A | 5 |
| SHD-32 | Zararlı eklenti ve indirme listesi | Kötü eklenti kimlik listesi, tehlikeli indirme uyarısı | A | 7 |
| SHD-33 | Güvenli gezinme | Zararlı site uyarısı; indirilen yerel listeyle, adres dışarı gönderilmez | A | 5 |
| SHD-34 | İzin yaşam süresi | Kamera/konum iznini "kapanana kadar", "24 saat", "1 hafta" verme | A | 5 |
| SHD-35 | Windows Recall engeli | Pencereyi ekran kaydından/Recall'dan gizleme | A | 5 |
| SHD-36 | Otomatik oynatma denetimi | Site bazında | A | 5 |
| SHD-37 | V8 jitsiz mod | JavaScript yorumlayıcısını JIT olmadan çalıştırma; başlangıçta zaten tek kip | A | 5 |

## 2. Gizli pencere ve Tor (PRV)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| PRV-01 | Gizli pencere | Kapanınca iz bırakmaz, ayrı varsayılan arama motoru, otomatik doldurma seçeneği | A | 3 |
| PRV-02 | Tor penceresi | `arti` (Tor projesinin Rust sürümü) | C | 8 |
| PRV-03 | Tor köprüleri | Hazır ve elle girilen köprü, bağlantı durumu, siteye yeni devre | C | 8 |
| PRV-04 | .onion desteği | Adres açma, "Tor'da aç" düğmesi ve sağ tık komutu | C | 8 |
| PRV-05 | Tor ağına gönüllü katkı | Snowflake eklentisi bağlantısı | B | 8 |
| PRV-06 | Kapsayıcılar | Sekmeleri ayrı kimliklere bölme, geçici kapsayıcı, bağlantıyı kapsayıcıda açma, renk/simge | A | 6 |
| PRV-07 | Hassas site önerisi (Request OTR) | Hassas sitede geçmişe yazmama teklifi | A | 5 |
| PRV-08 | DNS over HTTPS | Sağlayıcı seçme, özel adres | A | 5 |
| PRV-09 | Vekil sunucu | Sistem ya da profil bazında | A | 5 |

## 3. Sekmeler ve pencereler (TAB)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| TAB-01 | Temel sekme işlemleri | Aç, kapat, taşı, sabitle, çoğalt, sessize al, geri aç, orta tıkla kapat | A | 3 |
| TAB-02 | Dikey sekmeler | Daraltma, üstüne gelince açılma, tamamen gizleme, sağda gösterme, genişlik, kaydırma çubuğu | A | 6 |
| TAB-03 | Ağaç sekmeler | Açan sekmenin altında dallanma | A | 6 |
| TAB-04 | Sekme grupları | Ad, renk, daralt, kaydet, siteye göre grupla, yeni pencereye taşı | A | 6 |
| TAB-05 | Bölünmüş görünüm | Yan yana ve üst üste, yer değiştirme, bağlantıyı bölünmüş açma, sabitleme | A | 6 |
| TAB-06 | Çalışma alanları | Kaydet, adlandır, geri yükle | A | 6 |
| TAB-07 | Sekme arama ve filtre | Açık ve kapanan sekmelerde arama | A | 6 |
| TAB-08 | Toplu komutlar | Kopyaları kapat, soldakileri/sağdakileri/gruplanmamışları kapat, hepsini sessize al, tüm pencereleri birleştir | A | 6 |
| TAB-09 | Kaydırılabilir ve kompakt şerit | En az genişlik, kaydırma düğmeleri, kapatma düğmesini gizleme | A | 6 |
| TAB-10 | Üstüne gelme önizlemesi | Kart, küçük resim | A | 6 |
| TAB-11 | Son kullanılana göre geçiş | Ctrl+Tab sırası | A | 3 |
| TAB-12 | Ortak sabit sekmeler | Tüm pencerelerde aynı sabit sekme | A | 6 |
| TAB-13 | Oturum geri yükleme | Çökme sonrası dahil | A | 3 |
| TAB-14 | Odak modu | Araç çubuklarını gizleyen sade görünüm | A | 6 |
| TAB-15 | Pencere kapatma onayı, son sekme davranışı | Ayarlanabilir | A | 3 |
| TAB-16 | Pencere adı ve sekme gönderme | Pencereyi adlandırma, sekmeyi başka cihaza gönderme (SYN ile) | A | 9 |

## 4. RAM ve hız (RAM)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| RAM-01 | Sekme uyutma | Arka plan sekmesini dondurma, düşük bellek kipi | A | 3 |
| RAM-02 | Sekme boşaltma | Süre ve toplam RAM sınırına göre sekmeyi bellekten atma; adres, kaydırma yeri ve küçük resim kalır | A | 3 |
| RAM-03 | İstisnalar | Ses çalan, indirme yapan, form doldurulan, görüşmedeki ve seçilen siteler boşaltılmaz | A | 3 |
| RAM-04 | RAM tavanı | "En fazla X MB" ayarı (Brave'de yok) | A | 3 |
| RAM-05 | Canlı RAM göstergesi | Sekme bazında kullanım ve kazanç (Brave'de yok) | A | 3 |
| RAM-06 | Görev yöneticisi | Süreç, CPU, RAM, sonlandırma | A | 7 |
| RAM-07 | Enerji tasarrufu | Pilde arka planı kısma | A | 7 |
| RAM-08 | Ön yükleme denetimi | Varsayılan kapalı | A | 7 |
| RAM-09 | Lite kip | JavaScript kapalı, en az RAM; makale, belge ve RSS için (Brave'de yok) | A | 1 |

## 5. Yan panel ve araçlar (SID)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| SID-01 | Kenar çubuğu | Her zaman / üstüne gelince / asla, sol-sağ, öğe ekleme-çıkarma-sıralama | A | 6 |
| SID-02 | Web panelleri | Seçilen siteyi yan panelde açma | A | 6 |
| SID-03 | Yer imi, geçmiş, okuma listesi panelleri | Yan panel görünümü | A | 6 |
| SID-04 | Oynatma listesi | Sayfadaki video/sesi kaydetme, çevrimdışı oynatma, liste düzenleme, yan panel; DRM'li içerik hariç | A | 7 |
| SID-05 | Hızlı okuyucu | Sade okuma, her sitede otomatik, yazı tipi, boyut, tema, genişlik | A | 7 |
| SID-06 | Sesli okuma | Windows sesleriyle, hız ve ses seçimi | A | 7 |
| SID-07 | Ekran görüntüsü | Görünen alan, seçim, tüm sayfa | A | 7 |
| SID-08 | Resimden metin alma | Windows OCR | A | 7 |
| SID-09 | Wayback Machine | 404 sayfasında arşiv önerme | A | 7 |
| SID-10 | Görüntülü görüşme (Talk) | Brave Talk yerine Jitsi odası | B | 7 |
| SID-11 | Dosya paylaşma, QR | Bağlantı paylaşma menüsü, QR kodu üretme | A | 7 |
| SID-12 | Torrent | Brave bunu bıraktı, ayarda izi var; istenirse `librqbit` | A | 9 |
| SID-13 | IPFS | Brave bunu bıraktı, ayarda izi var; istenirse geçit üzerinden | B | 9 |

## 6. Komut ve kısayollar (CMD)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| CMD-01 | Kısayol düzenleyici | Her komuta tuş atama, sıfırlama, çakışma uyarısı | A | 7 |
| CMD-02 | Komut paleti | Adres çubuğundan komut, sekme, yer imi arama; sık kullanılan öne çıkar | A | 7 |
| CMD-03 | Zorla yapıştır | Yapıştırmayı engelleyen sitede yapıştırma | A | 7 |
| CMD-04 | Fare hareketleri ve sağ tık menüsü | Tüm sağ tık komutları | A | 3 |

## 7. Adres çubuğu ve arama (OMN)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| OMN-01 | Adres çubuğu | Geçmiş, yer imi, sık site, açık sekme önerileri; her biri kapatılabilir | A | 3 |
| OMN-02 | Arama motorları | Brave Search, DuckDuckGo, Google, Bing, Startpage, Qwant, Ecosia; özel motor, `!bang`, kısayol | A | 3 |
| OMN-03 | Arama önerileri | Varsayılan kapalı | A | 3 |
| OMN-04 | Seçimi / resmi arama | Sağ tık | A | 3 |
| OMN-05 | Yedek arama sonuçları | Brave Search'ün Google'dan sonuç tamamlaması; arama motorunun iç işi | D | - |
| OMN-06 | Web Discovery | Anonim arama verisi toplama; **veri toplanmayacak** | D | - |
| OMN-07 | Geniş adres çubuğu ve site bilgisi | Sertifika, izin, çerez özeti | A | 3 |

## 8. Yeni sekme ve haberler (NTP)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| NTP-01 | Arka plan | Hazır resim, kendi resmin, düz renk, geçişli renk | A | 7 |
| NTP-02 | Saat, istatistik, sık siteler, arama kutusu | Engellenen reklam, tasarruf edilen veri/zaman | A | 7 |
| NTP-03 | Bileşen kartları | Her biri açılıp kapanır | A | 7 |
| NTP-04 | Haber akışı | RSS/Atom kaynakları, kanallar, gizlenen kaynak, yan panel; Brave'in düzenlediği akış yerine doğrudan RSS | B | 7 |
| NTP-05 | Sponsorlu resim ve tam sayfa reklam | **Konmayacak** | D | - |
| NTP-06 | Hoş geldin ekranı ve yenilikler | İlk açılış, tarayıcıdan içe aktarma, "yenilikler" | A | 7 |

## 9. Yapay zeka (AIC)
**Fang'de olmayacak.** Leo ve benzeri yapay zeka özellikleri proje kararıyla çıkarıldı. Liste, Brave ile karşılaştırma için duruyor.

| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| AIC-01 | Sohbet | Yan panel ve tam sayfa, geçmiş, geçici sohbet, dışa aktarma, başlık | D | - |
| AIC-02 | Model seçimi | Kendi API anahtarın (OpenAI uyumlu servisler) ya da yerel Ollama | D | - |
| AIC-03 | Sayfayla konuşma | Sayfa, PDF, video metni, seçim, birden çok sekme | D | - |
| AIC-04 | Yazma araçları | Özetle, açıkla, yeniden yaz, kısalt, uzat, ton değiştir, sosyal medya metni | D | - |
| AIC-05 | Dosya ve resim ekleme, matematik, grafik | Sohbette gösterim | D | - |
| AIC-06 | Kişiselleştirme ve hafıza | Ad, ton, tercihler; yerelde durur, silinebilir | D | - |
| AIC-07 | Beceriler / akıllı kipler | Kayıtlı istemler, `/` ile çağırma | D | - |
| AIC-08 | Sekme düzenleme | Konuya göre gruplama ve odak önerisi | D | - |
| AIC-09 | Ajan modu | Ayrı profilde sayfa üzerinde işlem; her adım izinli | D | - |
| AIC-10 | Web arama ve kod çalıştırma | Yalıtılmış sayfada | D | - |
| AIC-11 | Yerel yapay zeka | Geçmişte anlama göre arama, cihazda konuşma tanıma; model yalnızca istenince iner | D | - |
| AIC-12 | Leo Premium | Brave aboneliği; yerine kendi anahtarın | D | - |

## 10. Cüzdan ve Web3 (WAL)
Varsayılan kapalı, ayrı modül. Bağımsız güvenlik incelemesi olmadan gerçek parayla kullanılmaz.

| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| WAL-01 | Cüzdan oluşturma ve kurtarma | 12/24 kelime, şifreli saklama, otomatik kilit, yedek uyarısı | A | 10 |
| WAL-02 | Ethereum ve EVM ağları | Ağ ekleme, token, ENS, işlem ücreti | A | 10 |
| WAL-03 | Solana | SPL token, SNS | A | 10 |
| WAL-04 | Bitcoin | SegWit, içe aktarma | A | 10 |
| WAL-05 | Zcash | Şeffaf ve korumalı | A | 10 |
| WAL-06 | Cardano, Polkadot, Filecoin | Temel hesap ve gönderim | A | 10 |
| WAL-07 | Donanım cüzdanı | Ledger, Trezor | A | 10 |
| WAL-08 | Site bağlantısı | EIP-1193/6963, Solana sağlayıcısı, SIWE, izin yönetimi | A | 10 |
| WAL-09 | Takas ve köprü | Herkese açık fiyat servisleri | B | 10 |
| WAL-10 | Satın alma | Dış sağlayıcı bağlantısı | B | 10 |
| WAL-11 | NFT | Görüntüleme, spam gizleme | A | 10 |
| WAL-12 | Portföy ve piyasa | Fiyat servisi | B | 10 |
| WAL-13 | İşlem benzetimi ve uyarılar | İmzadan önce sonucu gösterme | B | 10 |
| WAL-14 | Web3 alan adları | ENS, SNS, Unstoppable Domains | A | 10 |

## 11. Brave servisleri (SRV)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| SRV-01 | Rewards ve BAT kazanma | Brave'in reklam ağı ve ödeme ortaklarıyla çalışır; konmayacak | D | - |
| SRV-02 | İçerik üreticisine bahşiş | Yerine üreticinin yayımladığı adrese cüzdandan doğrudan gönderim | B | 10 |
| SRV-03 | Brave Ads, arama reklamı, yakalama testi | Konmayacak | D | - |
| SRV-04 | VPN | **Olmayacak** (proje kararı) | D | - |
| SRV-05 | E-posta takma adı | Brave hesabı yerine SimpleLogin, addy.io, DuckDuckGo hesabı | B | 8 |
| SRV-06 | Brave hesabı ve Premium | Hesap zorunluluğu olmayacak | D | - |
| SRV-07 | Brave Origin | Ücretli sade sürüm; Fang zaten sade gelir, her modül kapatılabilir | A | 7 |
| SRV-08 | Kullanım istatistiği (P3A, günlük ping) | Konmayacak, telemetri sıfır | D | - |
| SRV-09 | Yönlendirme kodları ve deneyler | Konmayacak | D | - |

## 12. Eşitleme (SYN)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| SYN-01 | Uçtan uca şifreli eşitleme | Brave sunucusu yerine klasör, WebDAV ya da kendi sunucun | B | 9 |
| SYN-02 | Eşitleme kodu | 24 kelime ve QR | A | 9 |
| SYN-03 | Kapsam | Yer imi, şifre, geçmiş, açık sekme, ayar, eklenti, otomatik doldurma, tema | A | 9 |
| SYN-04 | Cihaz yönetimi | Listeleme, çıkarma, zinciri silme | A | 9 |
| SYN-05 | Brave eşitleme zincirine katılma | Sunucu Brave'e ait, izin gerekir; dosyayla içe aktarma var | D | - |

## 13. Temel tarayıcı (COR)
| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| COR-01 | Gezinme | Geri, ileri, yenile, durdur, sabit yenileme, yakınlaştırma, tam ekran | A | 3 |
| COR-02 | Yer imleri | Çubuk, klasör, yönetici, içe/dışa aktarma (HTML), hızlı düğme | A | 3 |
| COR-03 | Geçmiş | Arama, günlere göre, saklama süresi, konu kümeleri | A | 3 |
| COR-04 | İndirmeler | Duraklat, sürdür, klasör seçimi, balon, geçmiş | A | 3 |
| COR-05 | Sayfada bul | Sayaç, büyük/küçük harf | A | 3 |
| COR-06 | Yazdırma ve PDF | Önizleme, PDF kaydetme, PDF görüntüleyici | A | 3 |
| COR-07 | Şifre yöneticisi | Şifreli saklama, üretme, içe/dışa aktarma, sızıntı denetimi, Windows Hello | A | 5 |
| COR-08 | Geçiş anahtarları | Windows Hello, güvenlik anahtarı; Windows WebAuthn arayüzüyle | A | 5 |
| COR-09 | Otomatik doldurma | Adres ve kart | A | 5 |
| COR-10 | Tarama verisi silme | Süre seçimi, çıkışta silme | A | 3 |
| COR-11 | Site izinleri | Kamera, mikrofon, konum, bildirim, USB, Bluetooth, seri port, HID, açılır pencere | A | 5 |
| COR-12 | Eklentiler | Mağaza adresinden CRX indirip kurma, simge, izin, güncelleme; `chrome.*` arayüzleri tek tek yazılır | C | 7 |
| COR-13 | Eski tip (MV2) eklentiler | uBlock Origin, NoScript, uMatrix, AdGuard; eklenti arayüzünü biz yazarız | C | 7 |
| COR-14 | Temalar | Açık, koyu, gece siyahı, renk, yuvarlak köşe | A | 7 |
| COR-15 | Profiller | Çoklu profil, resim, misafir | A | 6 |
| COR-16 | Başka tarayıcıdan aktarma | Chrome, Edge, Firefox, Brave; yalnızca kullanıcı isterse | A | 7 |
| COR-17 | Web uygulaması kurma | Ayrı pencere, kısayol | A | 7 |
| COR-18 | Bildirimler | Windows bildirimi | A | 5 |
| COR-19 | Çeviri | Yerel model ya da LibreTranslate; Brave'in kendi sunucusu yerine | B | 8 |
| COR-20 | Resim içinde resim, medya tuşları | Küçük video penceresi | A | 7 |
| COR-21 | Ekrana yansıtma | Chromecast/DLNA; ayrı yazılır | C | 9 |
| COR-22 | DRM video (Widevine) | Netflix vb.; Widevine lisansı Google'dan alınmadan olmaz. Site kurulu başka tarayıcıda açılır | D | - |
| COR-23 | Geliştirici araçları | Öğe, konsol, ağ sekmeleri; başta basit sürüm | A | 3 |
| COR-24 | Erişilebilirlik | Ekran okuyucu (UIA), klavye, yazı boyutu, canlı altyazı | A | 7 |
| COR-25 | Yazım denetimi ve diller | Türkçe dahil, arayüz çevirileri | A | 7 |
| COR-26 | Varsayılan tarayıcı ve dış uygulama bağlantıları | Windows kaydı, `mailto:` vb. | A | 7 |
| COR-27 | Güncelleme | İmzalı paket, GitHub sürümleri | A | 9 |
| COR-28 | Kurulum | Kurulumlu ve taşınabilir sürüm | A | 9 |
| COR-29 | Yönetici ilkeleri | JSON ve kayıt defteri; modülleri kapatma | A | 9 |
| COR-30 | Deneysel bayraklar ve iç sayfalar | `fang://ayarlar`, `fang://bayraklar`, `fang://surum`, `fang://reklam-engelleme` | A | 7 |
| COR-31 | Hata raporu | Yalnızca yerel dosya; kullanıcı isterse elle gönderir | A | 9 |
| COR-32 | Güvenlik uyarı sayfaları, sertifika yönetimi | Hatalı sertifika, HTTP uyarısı, ağ girişi (captive portal) | A | 5 |
| COR-33 | Güvenlik denetimi ve ayarları sıfırlama | Tek ekranda özet | A | 7 |
| COR-34 | Araç çubuğu özelleştirme | Düğme göster/gizle, yer imi çubuğu davranışı | A | 7 |

## 14. Fang motoru (ENG)
Brave'de bunların hepsi Chromium'dan hazır gelir; Fang'te bizim yazdığımız koddur.

| No | Özellik | Ayrıntı | Durum | Faz |
|---|---|---|---|---|
| ENG-01 | Ağ ve TLS | HTTP/1.1, HTTP/2, sonra HTTP/3; sıkıştırma, önbellek, çerez, CORS, CSP | A | 1 |
| ENG-02 | HTML ayrıştırma | Standarttaki hata düzeltme kuralları dahil, akış halinde | A | 1 |
| ENG-03 | CSS ayrıştırma ve basamaklama | Seçiciler, değişkenler, medya ve kapsayıcı sorguları, katmanlar | A | 1 |
| ENG-04 | Yerleşim | Blok, satır içi, tablo, flex, grid, konumlandırma, taşma | A | 1 |
| ENG-05 | Yazı | Türkçe, Arapça gibi yazılar, emoji, web fontu, satır kırma | A | 1 |
| ENG-06 | Çizim | GPU ile, yalnızca değişen bölge; GPU yoksa yazılımla | A | 1 |
| ENG-07 | Resim | PNG, JPEG, GIF, WebP, AVIF, SVG; ekranda değilse bellekten atılır | A | 1 |
| ENG-08 | Formlar | Giriş alanları, seçim, dosya, doğrulama, Türkçe klavye/IME | A | 1 |
| ENG-09 | JavaScript | Dil, modüller, async, çöp toplama, kapsayıcı bellek sınırı | C | 2 |
| ENG-10 | DOM ve olaylar | Web IDL bağları, gözlemciler, özel öğeler, gölge DOM | A | 2 |
| ENG-11 | Web API temel | fetch, WebSocket, zamanlayıcı, History, URL, Crypto, Intl | A | 2 |
| ENG-12 | Depolama | localStorage, IndexedDB, Cache; site başına ayrı | A | 2 |
| ENG-13 | Animasyon ve kaydırma | CSS geçişleri, dönüşümler, yapışkan öğeler | A | 2 |
| ENG-14 | Canvas 2D | Parmak izi korumasıyla birlikte | A | 2 |
| ENG-15 | Worker ve service worker | Ayrı iş parçacığı, çevrimdışı önbellek | A | 3 |
| ENG-16 | Ses ve video | Windows Media Foundation; MP4, WebM, MSE (YouTube için gerekli) | C | 3 |
| ENG-17 | WebGL ve WebGPU | Sonradan, isteğe bağlı | C | 7 |
| ENG-18 | WebRTC | Görüntülü görüşme siteleri | C | 8 |
| ENG-19 | WebAssembly | Hazır Rust yorumlayıcı/derleyicisiyle | C | 3 |
| ENG-20 | Süreç yalıtımı | Her site ayrı, yetkisi kısılmış süreçte; Windows AppContainer | A | 1 |
| ENG-21 | Uyumluluk testleri | Web Platform Tests ve test262 oranı her sürümde yayımlanır | A | 1 |
