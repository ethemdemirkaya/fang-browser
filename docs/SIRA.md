# İş sırası

Kalan işlerin tamamı, ajanlara verilecek paketler halinde. 173 özelliğin her biri tam bir pakettedir. Maddelerin açıklaması: [OZELLIKLER.md](OZELLIKLER.md)

- **Şart** (26 paket): olmadan günlük tarayıcı sayılmaz.
- **Önemli** (13 paket): Brave'e denk olmak için gerekir, sonra gelebilir.
- **Sonra** (8 paket): isteğe bağlı büyük modüller.

## Dalga 1: motorun temeli
Bitti.

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 1 | Tablo, flex, grid, konumlandırma, stil kuralları | ENG-03…04 | Şart | - | Bitti (eksik: kutu içi kaydırma, sabit öğeler, arka plan resmi) |
| 2 | Standarda uygun HTML ayrıştırıcı | ENG-02 | Şart | - | Bitti |
| 3 | Ağ: açık bağlantı, çerez, önbellek, HTTP/2; engelleme motoru | ENG-01, SHD-01, SHD-16…17, SHD-22 | Şart | - | Bitti (eksik: HTTP/3, CORS, CSP) |
| 4 | Resim çözme ve yerel veritabanı | ENG-07 | Şart | - | Bitti (AVIF ve hareketli PNG eksik; SVG yazısız) |

## Dalga 2: günlük tarayıcı
JavaScript istemeyen sitelerde rahat gezinme.

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 5 | Dalga 1'i birleştirme: sayfada resim, dış CSS dosyası, çerez, engelleme | RAM-09 | Şart | 1, 2, 3, 4 | Bitti |
| 6 | Yazı: Arapça, emoji, web fontu, doğru satır kırma | ENG-05 | Şart | - | Bitti (eksik: küçük büyük harf, iki yana yaslama, heceleme, noktalı ve dalgalı çizgi, bayrak emojileri, CORS) |
| 7 | Formlar: giriş alanı, seçim, dosya, gönderme | ENG-08 | Şart | 5 | Büyük bölümü bitti (eksik: tarih, renk ve sürgü alanları, IME önizlemesi, sağdan sola yazıda imleç, `::placeholder`, yeniden açılan sekmede alan metni) |
| 8 | Yer imi, geçmiş, oturum, sayfada bul, veri silme, sekme işlemleri | COR-01…03, COR-05, COR-10, TAB-01, TAB-11, TAB-13, TAB-15 | Şart | 4 | Bitti (eksik: geçmişte konu kümeleri, sekmeyi sessize alma, çubuktaki yer imlerini sürükleme) |
| 9 | Adres çubuğu önerileri, arama motorları, site bilgisi | OMN-01…03, OMN-07 | Şart | 8 | Bitti (eksik: Qwant ve elle eklenen motorlarda arama önerisi, listelerde sayfa başına ayrı simge, sayfa tümüyle diskten geldiyse sertifika bilgisi) |
| 10 | Kalkan düğmesi ve paneli, liste güncelleme, HTTPS, çerez denetimi | SHD-02…03, SHD-10…12, SHD-25…26 | Şart | 3, 5 | Büyük bölümü bitti (eksik: SHD-11 yalnızca ayar olarak saklanıyor, JavaScript bağlanınca çalışacak ve tek tek scripte izin o zaman gelecek; parmak izi ayarı da öyle; sıkı kipte verilen izinler kalıcı değil; geliştirici modu yok) |
| 11 | Yeni sekme sayfası: çizimler, saat, istatistik, sık siteler | NTP-01…03 | Önemli | 4, 10 | Büyük bölümü bitti (eksik: kendi resmini seçme, renk seçimi, elle site ekleme) |
| 12 | Sayfaları yetkisiz ayrı süreçte çalıştırma | ENG-20 | Şart | 5 | Bitti (eksik: ağ hâlâ ana süreçte; [GUVENLIK.md](GUVENLIK.md)) |
| 13 | Uyumluluk testleri ve RAM ölçümü, her sürümde | ENG-21 | Şart | 5 | Bekliyor |

## Dalga 3: JavaScript
En büyük ve en belirsiz bölüm. Yalıtım (12) bitmeden JavaScript açılmaz.

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 14 | JavaScript: Boa ile kendi yorumlayıcımızı ölçüp karar verme, sonra motor | ENG-09 | Şart | 12, 13 | Motor bitti, henüz sayfaya bağlı değil (15). Eksikler: [JS.md](JS.md) |
| 15 | DOM bağları ve olaylar | ENG-10 | Şart | 14 | Bekliyor |
| 16 | fetch, WebSocket, zamanlayıcı, History, site depolaması | ENG-11…12 | Şart | 15 | Bekliyor |
| 17 | GPU ile çizim, animasyon, canvas | ENG-06, ENG-13…14 | Şart | 15 | Bekliyor |
| 18 | Worker ve WebAssembly | ENG-15, ENG-19 | Önemli | 16 | Bekliyor |
| 19 | Ses ve video, otomatik oynatma denetimi | ENG-16, SHD-36 | Şart | 16 | Bekliyor |
| 20 | Sekme uyutma ve boşaltma, RAM tavanı ve göstergesi | RAM-01…05 | Şart | 8, 12 | Bitti. Eksik: ses, indirme ve görüşme istisnası (o özelliklerle gelecek), sayfanın küçük resmi |
| 21 | İndirme, sağ tık menüsü, yazdırma ve PDF | COR-04, CMD-04, OMN-04, COR-06 | Şart | 8 | İndirme, sağ tık menüsü ve seçimi arama bitti. Eksik: yazdırma ve PDF (COR-06), fare hareketleri, resmi panoya kopyalama, klavyeyle seçim, sayfayı resimleriyle kaydetme; resimle arama yalnızca Google ve Bing'de |
| 22 | Gizli pencere | PRV-01 | Şart | 8, 10 | Bitti. Eksik: otomatik doldurma seçeneği (29 ile gelecek), Tor, ikinci normal pencere (Ctrl+N) |
| 23 | Geliştirici araçları, basit sürüm | COR-23 | Önemli | 15 | Bekliyor |
| 24 | **`v0.1.0`:** imzalı güncelleme, kurulum, varsayılan tarayıcı, ayar sayfaları | COR-26…28, COR-30 | Şart | 16, 17, 19, 20, 21, 22 | Bekliyor |

## Dalga 4: gizlilik ve güvenlik

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 25 | Gelişmiş kalkanlar: kozmetik filtre, scriptlet, eleman engelleyici, debounce | SHD-04…09, SHD-18…21 | Şart | 10, 15 | Bekliyor |
| 26 | Parmak izi koruması | SHD-13…15, SHD-28, SHD-37 | Şart | 17 | Bekliyor |
| 27 | Geçici depolama, site verisi silme, güvenli gezinme | SHD-23…24, SHD-29, SHD-31, SHD-33, SHD-35, PRV-07 | Önemli | 16, 25 | Bekliyor |
| 28 | İzinler, bildirim, sertifika uyarıları | COR-11, COR-18, COR-32, SHD-34 | Şart | 16 | Bekliyor |
| 29 | Şifreler, geçiş anahtarı, otomatik doldurma | COR-07…09 | Şart | 7, 12 | Sürüyor: şifre kasası ve şifre yöneticisi var. Eksik: adres ve kart, sızıntı denetimi, geçiş anahtarları, adı ve şifreyi ayrı sayfalarda soran girişlerde adın hatırlanması, formu betikle gönderen sitelerde kaydetme önerisi, başarısız girişi ayırt etme, not alanını gösterme, ana parola |
| 30 | DNS over HTTPS ve vekil sunucu | PRV-08…09 | Önemli | 5 | Bekliyor |

## Dalga 5: Brave'in sekme, panel ve eklentileri

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 31 | Dikey ve ağaç sekme, grup, bölünmüş görünüm, çalışma alanı | TAB-02…10, TAB-12, TAB-14 | Önemli | 8, 20 | Bekliyor |
| 32 | Kapsayıcılar ve profiller | PRV-06, COR-15 | Önemli | 16 | Bekliyor |
| 33 | Kenar çubuğu, web panelleri, oynatma listesi | SID-01…04 | Önemli | 19, 20 | Bekliyor |
| 34 | Okuyucu, sesli okuma, ekran görüntüsü, metin alma, arşiv, paylaşma | SID-05…09, SID-11 | Önemli | 8 | Bekliyor |
| 35 | Eklentiler (uBlock Origin dahil) | COR-12…13, SHD-32 | Önemli | 18, 28 | Bekliyor |
| 36 | Temalar (açık tema dahil), araç çubuğu, kısayollar, komut paleti | COR-14, COR-34, CMD-01…03 | Önemli | 8 | Bekliyor |
| 37 | Erişilebilirlik, yazım denetimi, diller | COR-24…25 | Şart | 7 | Bekliyor |
| 38 | Görev yöneticisi, enerji tasarrufu, ön yükleme, güvenlik özeti | RAM-06…08, COR-33 | Önemli | 20 | Bekliyor |
| 39 | İlk açılış, başka tarayıcıdan aktarma, haber akışı, sade kip | NTP-04, NTP-06, COR-16, SRV-07 | Önemli | 11 | Bekliyor |
| 40 | Web uygulaması kurma, küçük video penceresi | COR-17, COR-20 | Sonra | 18, 19 | Bekliyor |

## Dalga 6: büyük ek modüller
İstenmezse yüklenmez, RAM yemez.

| No | Paket | Maddeler | Gerek | Önce bitmeli | Durum |
|---|---|---|---|---|---|
| 41 | WebGL, WebGPU, WebRTC ve görüntülü görüşme | ENG-17…18, SID-10 | Sonra | 17, 19 | Bekliyor |
| 42 | Tor penceresi | PRV-02…05 | Sonra | 22, 26 | Bekliyor |
| 43 | E-posta takma adı ve çeviri | SRV-05, COR-19 | Sonra | 16 | Bekliyor |
| 44 | Eşitleme | SYN-01…04, TAB-16 | Sonra | 29 | Bekliyor |
| 45 | İlkeler, hata raporu, bozuk site bildirimi, PSST | COR-29, COR-31, SHD-27, SHD-30 | Sonra | 24 | Bekliyor |
| 46 | Torrent, IPFS, ekrana yansıtma | SID-12…13, COR-21 | Sonra | 21 | Bekliyor |
| 47 | Cüzdan (yalnızca test ağları, inceleme olmadan ana ağ yok) | WAL-01…14, SRV-02 | Sonra | 29, 35 | Bekliyor |

## Ajan kuralları
1. Aynı anda en fazla dört ajan. Her biri kendi dalında ve kendi klasöründe (`git worktree`) çalışır.
2. Bir paket, "Önce bitmeli" sütunundakiler ana dala girmeden başlamaz. Aynı kodu değiştiren iki paket birlikte başlamaz.
3. Ajan push yapmaz. İnceleme, birleştirme ve push tek elden yapılır.
4. Paketin bitmesi için: `fmt`, `clippy -D warnings` ve testler temiz; özellik uygulamada denenmiş; RAM ölçülmüş olmalı.
5. RAM bütçesini ([PLAN.md](PLAN.md), bölüm 3) aşan paket ana dala girmez.
6. Kısmen biten özellik "bitti" yazılmaz; eksiği bu listede kalır.
