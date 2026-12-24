# Fang'in güvenlik yalıtımı

Web'den gelen her sayfa, hiçbir yetkisi olmayan ayrı bir süreçte işlenir (ENG-20). Sayfa, motordaki bir hatayla bu süreci ele geçirse bile bilgisayara ulaşmaması amaçlanır.

**Durum: deneysel.** Bağımsız bir inceleme yapılmadı. Banka ve önemli hesaplar için kullanma.

## Kim ne yapar?
| Tarayıcı süreci | Sayfa süreci |
|---|---|
| Pencere, sekmeler, ağ, çerezler, engelleme, disk, pano, geçmiş | HTML, CSS, yerleşim, resim çözme, yazı, çizim, sayfada bulma |
| Sayfanın baytlarını yorumlamaz | Dosya, ağ ve pencere göremez |

- Her sayfa yüklemesi yeni bir süreç başlatır. İki site, hatta iki sekme aynı süreci paylaşmaz.
- Sayfa süreci pikselleri paylaşılan belleğe çizer, tarayıcı süreci oradan kopyalar.
- Sayfa süreci profil klasörünü, veritabanını ve önbelleği hiç açmaz; açmaya çalışsa da izni yoktur.
- Aralarında yalnızca kısa bir mesaj listesi vardır (`crates/fang-sandbox/src/message.rs`).

## Sayfa süreci neyi yapamaz?
Hepsini `crates/fang-sandbox/tests/restrictions.rs` sürecin içinden dener. Aynı denemeler yalıtımsız çalıştırılınca çoğunlukla başarılı olur; yani test boşuna geçmez.

| Yapamaz | Engelleyen |
|---|---|
| Dosya ya da klasör okumak, yazmak, listelemek (Windows dosyaları dahil) | Hiçbir şeye yetmeyen kısıtlı kimlik, AppContainer |
| İnternete ya da yerel ağa bağlanmak | AppContainer, ağ izni yok |
| Kayıt defterini okumak | Kısıtlı kimlik |
| Program başlatmak | Süreç kuralı, iş nesnesi (en çok 1 süreç) |
| Başka süreçleri açmak: tarayıcı ya da başka sayfa | Her süreç için ayrı, rastgele AppContainer |
| Panoya ve pencerelere ulaşmak | win32k kapalı, iş nesnesi kuralları |
| Bellekte yeni kod oluşturmak | Dinamik kod yasağı |
| 1 GB'tan fazla bellek almak | İş nesnesi sınırı |
| Tarayıcının açık dosyalarını devralmak | Açık tutamaç listesi (yalnızca iki boru) |
| Aldığı yazı tipi dosyasını değiştirmek ya da çalıştırmak | Yalnızca okuma izinli tutamaç |

Test edilmeyen ama açık olan ek önlemler: yalnızca Microsoft imzalı DLL, sıkı tutamaç denetimi, CFG (yalnızca sistem DLL'leri için), gölge yığın (işlemci destekliyorsa), Spectre önlemleri, uzantı noktaları kapalı.

## Mesajlara güvenilmez
- Boyut, sayı, metin ve adres sınırlıdır. Kuralı bozan sayfa süreci kapatılır.
- Sayfanın adresini tarayıcı kendisi bilir, mesajdan almaz. Engelleme, çerez ve karışık içerik kararları ona göre verilir.
- Çerezler sayfa sürecine hiç gönderilmez.
- Sayfa yalnızca CSS, resim ve yazı tipi isteyebilir. Gelen yanıt gerçekten bunlardan biri değilse verilmez. Böylece ele geçirilmiş bir sayfa, başka sitedeki e-postanı "resim" diye okuyamaz.
- Bilgisayardaki yazı tiplerini yalnızca adıyla isteyebilir (en çok 500 kez, en çok 256 bayt). Ad hiçbir zaman dosya yolu sayılmaz, yalnızca kurulu yazı tiplerinin adlarıyla karşılaştırılır. Sayfa, dosyayı yalnızca okunabilen paylaşılan bellek olarak alır. Windows'un yazı tipi klasöründe olmayan dosyaların yolu kullanıcı adını içerebilir; bu yüzden onların yolsuz bir kopyası verilir.
- Sayfanın getirdiği yazı tipleri (`@font-face`) yalnızca sayfa sürecinde açılır ve yorumlanır.
- Site simgesini de sayfa süreci çözer. Tarayıcıya en çok 32×32 piksel gönderir, sayfa başına bir kez. Tarayıcı bunu kendi yazdığı küçük bir PNG olarak saklar ve sonra yalnızca o dosyayı okur.
- Yalnızca `http` ve `https` bağlantıları açılır. Sayfa, `fang://` sayfalarını açamaz.
- Mesaj yağmuru pencereyi kilitlemez.

## Formlar
- Yazılanlar sayfa sürecinde durur. Neyin, nereye gönderileceğine tarayıcı süreci karar verir: isteği kendisi kurar, sayfa başlık yazamaz.
- Sayfa kendi başına form gönderemez, dosya penceresi açamaz. Tarayıcı bunu yalnızca o sayfaya yapılan bir tıklama ya da tuştan sonraki 5 saniyede ve bir kez kabul eder.
- Seçilen dosyanın yolu sayfaya söylenmez; yalnızca adı ve boyutu gider. İçeriği, gönderirken tarayıcı ekler.
- Panoya yalnızca Ctrl+C ya da Ctrl+X'ten sonra yazılır. Şifre alanı kopyalanamaz.
- Açılan liste ve uyarılar sayfa alanının içine çizilir, arayüzün üstüne çıkamaz.
- Form ikinci kez sorulmadan gönderilmez. Geri gitmek ve yeniden açılan sekmeler hiç göndermez.
- Şifreli, dosyalı ya da büyük formlar, sayfasından çıkılınca bellekten silinir. Adresinde şifre olan sayfa geçmişe, oturuma ve önbelleğe yazılmaz.
- `https` sayfadan `http` adrese form göndermeden önce sorulur. Yönlendirme formu şifresiz bir adrese taşıyorsa istek durdurulur.
- Eksik: sayfadaki şifre alanı, ele geçirilmiş kendi sayfasından korunamaz. Bir sayfa "şifre var" demezse tarayıcı bunu bilemez.

## Kalkanlar
- Neyin engelleneceğine yalnızca tarayıcı süreci karar verir. Sayfa hiçbir mesajla kalkan ayarını değiştiremez, okuyamaz.
- Filtre listeleri başkalarından gelir. Bu yüzden onları da yetkisiz, ayrı bir süreç okur ve iş bitince kapanır (`crates/fang-app/src/compile.rs`). Tarayıcı süreci yalnızca derlenmiş kuralları, yapısını doğruladıktan sonra kullanır.
- Listeler yalnızca `https` ile, çerezsiz indirilir. Bir liste en çok 16 MB, hepsi 48 MB olabilir. Liste olmayan ya da birden yarısından fazlası eksilen dosya alınmaz, eskisi kalır.
- Bir listenin imzası yoktur. Listeyi yayımlayan kişi istediği siteyi engelleyebilir, ama sayfaya kod ekleyemez.
- `http` adresi önce `https` ile denenir. Standart kipte yaklaşık 3 saniye yanıt gelmezse `http` açılır; yani ağı kontrol eden biri yükseltmeyi durdurabilir. Sıkı kip bunun yerine sorar. HSTS isteyen sitede geri dönüş yoktur.
- HSTS yalnızca açılan sayfalardan öğrenilir ve yalnızca onlara uygulanır; yoksa siteler onu kalıcı bir çerez gibi kullanabilir.
- Üçüncü taraf çerezleri varsayılan olarak engellenir. "İzin ver" seçilse bile her sitenin altında ayrı tutulur.
- Bir form yalnızca sunucu onu kesinlikle almadıysa (bağlantı hiç kurulamadıysa) `http` ile yeniden denenir. Zaman aşımından ya da kopan bağlantıdan sonra denenmez. Sıkı kip, formu `http` ile göndermeden önce uyarı sayfasını gösterir.
- Adresinde şifre olan sayfada engellenenler listesine yalnızca site adları yazılır.

## Sorun olursa
- Sayfa çökerse yalnızca o sekme etkilenir, "Yenile" düğmesi çıkar.
- 5 saniye yanıt vermeyen sayfa için "Sayfayı durdur" düğmesi çıkar.
- Yalıtım kurulamazsa sayfa **açılmaz**, hata gösterilir. Sessizce yalıtımsız çalışmaz.
- `--no-sandbox` yalnızca geliştiriciler içindir. Pencerede kırmızı uyarı durur.

## Bedeli
Tek ölçüm, gerçek sürüm derlemesi, özel çalışma kümesi (pencere küçültülmüş):

| | Tek süreç (önce) | Sayfa başına süreç (şimdi) |
|---|---|---|
| example.com | 12,3 MB | 13,3 MB |
| 5 sekme (biri uzun bir Wikipedia sayfası) | 30,7 MB | 38,0 MB |

Pencere boyundaki paylaşılan piksel belleği (yaklaşık 3 MB) bu sayılara dahil değil. Arka plandaki sekmelerin sürecini kapatmak 5 sekmede yaklaşık 10 MB kazandırır; bu iş 20 numaralı pakettedir.

## Neyi durdurmaz?
- **Windows çekirdeğindeki açıklar.** win32k kapalı olduğu için yüzey küçük, ama sıfır değil.
- **Tarayıcı sürecindeki açıklar.** HTTP, TLS, sıkıştırma açma, çerez ve önbellek hâlâ yetkili süreçte işlenir. Derlenmiş filtre kuralları da orada kullanılır; bozuk kurallar en kötü durumda tarayıcıyı kapatmalıdır.
- **Kendi sayfasının verisi.** Ele geçirilen süreç, açtığı sayfayı ve o sayfanın resimlerini okuyabilir.
- **Sahte siteler.** Yalıtım, kandırılmayı engellemez.
- **Dışarı bilgi sızdırma.** Sayfa, resim adresinin içine bilgi koyup kendi sunucusuna gönderebilir.
- **Kurulu yazı tiplerini öğrenme.** Ele geçirilen süreç hangi yazı tiplerinin kurulu olduğunu ad ad sorabilir. Bu, seni tanımaya yarayabilir.
- **Yan kanal saldırıları.** Önlemler açık, garanti değildir.
- **Yerel ağa istek.** Sayfa, evdeki cihazlara resim isteği gönderebilir; yanıtı yalnızca gerçekten resimse görür.

## Eksikler
- Ağ kodu ayrı bir süreçte değil.
- Sayfa sürecinin bütünlük düzeyi "düşük"; "güvenilmez" değil. Kısıtlı kimlik nedeniyle pratik farkı küçüktür.
- Fang'in kendi kodunda CFG yok; Rust'ın standart kütüphanesinin de öyle derlenmesi gerekir.
- iframe henüz yok. Gelince başka sitenin çerçevesi ayrı süreç almalı.
- Mesaj ayrıştırıcısı 200 bin bozuk mesajla denendi, ama sürekli çalışan bir fuzz testi yok.
- Windows'un belgelenmemiş bir ayarı kullanılıyor (DLL'leri tek iş parçacığında yükleme). Değişirse yalıtım zayıflamaz, ama sayfa bazen açılmayabilir.
