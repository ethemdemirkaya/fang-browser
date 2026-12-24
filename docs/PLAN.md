# Fang planı

Rust ile yazılmış, Brave'in özelliklerini hedefleyen, az RAM kullanan Windows tarayıcısı.

- Özellikler, tek tek: [OZELLIKLER.md](OZELLIKLER.md)
- Kalan işler, sırasıyla: [SIRA.md](SIRA.md)
- Brave'deki her adın karşılığı: [KAPSAMA.md](KAPSAMA.md)

## 1. Kurallar
1. **Az RAM birinci kuraldır.** RAM bütçesini aşan özellik ana dala girmez.
2. Telemetri yok, zorunlu hesap yok, reklam yok, yapay zeka yok, VPN yok.
3. Kullanılmayan modül belleğe yüklenmez.
4. Her özellik testiyle birlikte gelir.
5. Brave adı, logosu ve metinleri kullanılmaz. Alınan MPL-2.0 kod varsa lisans notu korunur.

## 2. Motor kararı
**Fang kendi motorunu kullanır. WebView2, CEF ya da Chromium yoktur.**

24 Aralık 2026'da bu bilgisayarda ölçüldü. Tek ölçümdür, sayfalar değişkendir. Değerler sürece özel RAM'dir.

| Durum | RAM |
|---|---|
| Brave, boş sayfa | 130 MB |
| Servo 0.9 (Rust motoru), boş sayfa | 29 MB |
| Brave, Wikipedia (İstanbul) | 216 MB |
| Servo 0.9, Wikipedia (İstanbul) | 312 MB |
| Brave, 5 sekme | 419 MB |
| Rust + WebView2 denemesi, 5 sekmenin 4'ü boşaltılmış | 179 MB |

Çıkan ders: motoru Rust ile yazmak tek başına RAM düşürmez. Fang'in farkı baştan RAM sınırıyla tasarlanması olacak.

**Sıfırdan yazılacaklar:** HTML ve CSS işleme, yerleşim, çizim listesi, DOM, Web API bağları, sekme ve RAM yönetimi, arayüz.

**Hazır kütüphane kullanılacaklar:** TLS ve kriptografi (`rustls`), resim çözücüler, font şekillendirme, video (Windows Media Foundation), SQLite, `adblock`. Kriptografiyi elle yazmak güvenli değildir.

**JavaScript:** En büyük iş. Faz 2 başında Rust ile yazılmış Boa denenir, uyum ve RAM yetmezse kendi yorumlayıcımız yazılır. Karar ölçümle verilir.

### Bu kararın bedeli
- YouTube, Gmail, Instagram gibi ağır siteler uzun süre **açılmaz ya da bozuk açılır**. Hepsinin bir gün çalışacağı garanti değildir.
- DRM'li yayınlar (Netflix vb.) Google'dan Widevine lisansı alınmadan çalışmaz.
- Açılmayan sitede "kurulu tarayıcıda aç" düğmesi çıkar.
- Yeni motorda güvenlik açığı çıkması beklenir. Bağımsız inceleme yapılana kadar sürümler "deneysel" etiketi taşır; banka ve önemli hesaplar için önerilmez.

## 3. RAM bütçesi
| Ölçüt | Hedef |
|---|---|
| Boş sayfa, arayüz dahil | en fazla 30 MB |
| Makale sayfası | en fazla 80 MB |
| Reklam engelleme motoru | en fazla 40 MB |
| 5 sekme (1 etkin) | en fazla 150 MB |
| 20 sekme (1 etkin) | en fazla 200 MB |

Bunlar hedeftir, henüz ölçülmedi. Yöntem:
- Her sekmenin RAM sınırı olur; aşınca önce önbellek ve ekran dışı resimler atılır.
- DOM ve stil bilgisi sıkışık dizilerde tutulur, aynı stiller paylaşılır.
- Arka plan sekmesi önce durdurulur, sonra boşaltılır. Dönünce sayfa yeniden yüklenir.
- Form, ses, indirme ve görüşme varsa boşaltılmaz.
- Reklamlar indirilmeden kesilir.
- `membench` her commit'te çalışır; bütçeyi aşan değişiklik girmez.

Sekme uyutma ölçümü (gerçek sürüm derlemesi, tarayıcı ve tüm sayfa süreçleri, özel çalışma kümesi; diske indirilmiş 5 sayfa, 2'si Wikipedia, 1 etkin, tek ölçüm):

| Durum | RAM | Süreç |
|---|---|---|
| 5 sekme, 4'ü gizli ama yüklü | 34,2 MB | 6 |
| 4'ü uyumuş | 19,6 MB | 2 |

İki durumda da 8 saniyede en çok 16 ms işlemci kullanıldı. Sayfalarda JavaScript çalışmıyor; çalışınca sayılar büyüyecek.

## 4. Yapı
```
crates/
  fang-app       pencere, olay döngüsü, süreç başlatma
  fang-ui        arayüz, tema
  fang-net       HTTP, TLS, önbellek, çerez, DoH, vekil
  fang-html      HTML ayrıştırıcı
  fang-dom       belge ağacı, olaylar
  fang-css       CSS ayrıştırma, basamaklama
  fang-layout    yerleşim
  fang-text      font, şekillendirme, satır kırma
  fang-paint     çizim listesi, GPU ve yazılım çizimi
  fang-js        JavaScript motoru ve Web API bağları
  fang-media     resim, ses, video
  fang-sandbox   yetkisi kısılmış sayfa süreçleri, IPC
  fang-tabs      sekme, grup, çalışma alanı, RAM yöneticisi
  fang-shields   reklam engelleme, parametre, parmak izi
  fang-store     geçmiş, yer imi, ayar, izin
  fang-vault     şifre ve gizli veri
  fang-ext       eklentiler
  fang-tor / -sync / -wallet   isteğe bağlı, istenince yüklenir
tools/membench    RAM ölçümü
tools/wpt         uyumluluk testleri
```

Lisans: MPL-2.0. `adblock` kütüphanesiyle aynıdır.

## 5. Fazlar
| Faz | İçerik | Bitti sayılması için |
|---|---|---|
| 0 | Depo, CI, `membench`, test altyapısı | CI yeşil |
| 1 | Motor: ağ, HTML, CSS, yerleşim, yazı, çizim, resim, form, yalıtım | example.com, Hacker News ve Wikipedia doğru görünüyor |
| 2 | JavaScript, DOM, temel Web API | Basit etkileşimli siteler çalışıyor |
| 3 | Sekme, adres çubuğu, geçmiş, yer imi, indirme, RAM yöneticisi, worker, video | Oturum geri geliyor, bütçe ölçüldü: `v0.1.0` |
| 4 | Kalkanlar | Filtre testleri geçiyor |
| 5 | Gizlilik, izinler, şifreler | Parmak izi test sayfaları, kasa testleri |
| 6 | Dikey/ağaç sekme, grup, bölünmüş görünüm, kapsayıcı, profil | Tamamı klavyeyle kullanılabiliyor |
| 7 | Eklenti, okuyucu, oynatma listesi, ekran görüntüsü, yeni sekme, haber | Seçilen eklentiler denendi |
| 8 | Tor, e-posta takma adı, çeviri | Tor sızıntı testi temiz |
| 9 | Eşitleme, imzalı güncelleme, kurulum, ilkeler | Temiz Windows'ta kurulum |
| 10 | Cüzdan | Yalnızca test ağları; bağımsız inceleme olmadan ana ağ kapalı |

Faz 1 ve 2'de sayfalar basit bir pencerede gösterilir; asıl arayüz Faz 3'tedir. Motor geliştikçe Faz 1-3 maddelerine sürekli geri dönülür.

## 6. Riskler
1. **JavaScript uyumu ve hızı.** Projenin başarısını en çok bu belirler.
2. **Güvenlik.** Sayfa kodu yalnızca yetkisiz süreçte çalışır; `unsafe` kod sınırlı tutulur, ayrıştırıcılar fuzz testinden geçer.
3. **Bot denetimleri.** Cloudflare gibi servisler tanımadığı tarayıcıyı engelleyebilir. Başka tarayıcı taklidi yapılmaz.
4. **Tor.** Sızıntı testi temiz çıkmadan "Tor" adıyla yayımlanmaz.
5. **Kapsam.** Her fazda çalışan bir şey çıkar; olmayan özellik varmış gibi gösterilmez.

## 7. Birebir yapılamayacaklar
Brave'in şirket altyapısına bağlı olanlar: BAT kazanma ve reklam ağı, Premium abonelikler, Brave VPN sunucuları, Brave eşitleme zinciri, Brave Search'ün iç özellikleri. Widevine DRM de lisans ister. Karşılıkları özellik listesinde yazar. Mobil sürümler bu planın dışındadır.

## 8. Commit düzeni
- Her commit tek iş yapar ve derlenir: `shields: strip tracking query parameters`
- Her commit'ten önce: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`
- Her commit'ten sonra push. Etiketler: `v0.1.0` = Faz 3 sonu
- Commit mesajında özellik numarası geçer: `(SHD-17)`

Faz 0 ve 1 commit sırası:
1. Çalışma alanı, lisans, README, logo, CI
2. `membench`
3. Pencere ve boş çizim yüzeyi
4. URL ve HTTP/1.1 + TLS istemcisi
5. HTML belirteçleyici, sonra ağaç kurucu
6. DOM ağacı
7. CSS belirteçleyici ve ayrıştırıcı
8. Seçici eşleme ve basamaklama
9. Blok yerleşimi
10. Yazı ölçme, şekillendirme, satır kırma
11. Çizim listesi ve ekrana çizim: **ilk sayfa, example.com**
12. Bağlantı tıklama, kaydırma, geri/ileri
13. Resimler
14. Satır içi ayrıntılar, liste, tablo: **Hacker News**
15. Konumlandırma, float, flex, grid: **Wikipedia**
16. Formlar
17. HTTP/2, önbellek, çerez
18. Yalıtılmış sayfa süreci
19. Uyumluluk test koşucusu ve ilk oran
20. RAM ölçümü

## 9. Araştırmanın sınırları
- Brave'e özgü özellikler; bileşen, komut, bayrak ve ayar adlarından otomatik çıkarıldı. Eşleme ad üzerinden yapıldı.
- Chromium'dan gelen temel özellikler (bölüm 13) elle yazıldı, otomatik denetlenmedi.
- Brave'in deposu ana daldan, program dosyaları kurulu sürümden okundu; aralarında küçük fark olabilir.
- Kullanıcı profili (şifre, geçmiş, çerez) okunmadı.
