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
- Sayfa süreci yalnızca `document.cookie` ile görülebilen çerezleri, yalnızca kendi adresi için alır. `HttpOnly` çerezler ona hiç gönderilmez.
- Sayfanın istediği CSS, betik, resim ve yazı tipi gerçekten bunlardan biri değilse verilmez. Böylece ele geçirilmiş bir sayfa, başka sitedeki e-postanı "resim" diye okuyamaz.
- Bilgisayardaki yazı tiplerini yalnızca adıyla isteyebilir (en çok 500 kez, en çok 256 bayt). Ad hiçbir zaman dosya yolu sayılmaz, yalnızca kurulu yazı tiplerinin adlarıyla karşılaştırılır. Sayfa, dosyayı yalnızca okunabilen paylaşılan bellek olarak alır. Windows'un yazı tipi klasöründe olmayan dosyaların yolu kullanıcı adını içerebilir; bu yüzden onların yolsuz bir kopyası verilir.
- Sayfanın getirdiği yazı tipleri (`@font-face`) yalnızca sayfa sürecinde açılır ve yorumlanır.
- Site simgesini de sayfa süreci çözer. Tarayıcıya en çok 32×32 piksel gönderir, sayfa başına bir kez. Tarayıcı bunu kendi yazdığı küçük bir PNG olarak saklar ve sonra yalnızca o dosyayı okur.
- Yalnızca `http` ve `https` bağlantıları açılır. Sayfa, `fang://` sayfalarını açamaz.
- Mesaj yağmuru pencereyi kilitlemez.

## Betikler
- Betikler yalnızca sayfa sürecinde çalışır. Kalkanlarda betikleri kapalı olan sayfa çerez, istek ya da depolama mesajı gönderirse kapatılır.
- **İstekler.** `fetch` ve `XMLHttpRequest` isteğini tarayıcı süreci kurar. `Origin`, `Referer`, `Cookie` ve `Host` gibi başlıkları sayfa yazamaz. Kalkanlar ve üçüncü taraf çerez kuralları aynen geçerlidir.
- Başka kaynağa giden istekte CORS kuralı tarayıcı sürecinde denetlenir, gerekiyorsa önce sorulur (`OPTIONS`). İzin yoksa sayfa süreci yalnızca "olmadı" bilgisini alır. `no-cors` yanıtından da durum, başlık ya da içerik gelmez. `Set-Cookie` hiçbir zaman gösterilmez.
- Aynı anda en çok 16 istek çalışır, sayfa başına 1000 istek bekleyebilir.
- **Depolama.** Sayfa hangi kaynağın verisini istediğini söyleyemez; tarayıcı kendi bildiği adrese bakar. Veriler üst siteye göre ayrıdır. Çerezler tamamen engelliyse depolama da kapalıdır. Boyutlar tarayıcı sürecinde yeniden denetlenir.
- "Çerezler" silinince, site balonundaki "Sil" ile ve "Siteyi kapatınca beni unut" ile depolama da silinir; açık sayfalar da boşaltılır. Gizli pencerede her şey bellekte kalır.
- **Adres çubuğu.** Betik adresi yalnızca aynı şema, site, kapı ve kullanıcı adı içinde değiştirebilir. Başka bir adres gönderen sayfa süreci kapatılır. Adımla saklanan nesne, başka kaynağa yönlenen sayfaya verilmez.
- **Gitmek.** Kişi dokunmadan betik, 10 saniyede en çok 10 kez başka sayfaya gidebilir, yeni pencere açamaz, sorulmadan dosya indiremez. Geri düğmesi, sayfanın kişi dokunmadan eklediği adımları atlar; böylece geri yolu kapatılamaz.
- Bitmeyen betik adım bütçesiyle durdurulur, pencere donmaz.
- Eksik: CSP uygulanmaz. Bir siteye kod sokulursa sitenin kendi CSP koruması Fang'de işlemez.

## Formlar
- Yazılanlar sayfa sürecinde durur. Neyin, nereye gönderileceğine tarayıcı süreci karar verir: isteği kendisi kurar, sayfa başlık yazamaz.
- Sayfa kendi başına form gönderemez, dosya penceresi açamaz. Tarayıcı bunu yalnızca o sayfaya yapılan bir tıklama ya da tuştan sonraki 5 saniyede ve bir kez kabul eder.
- Seçilen dosyanın yolu sayfaya söylenmez; yalnızca adı ve boyutu gider. İçeriği, gönderirken tarayıcı ekler.
- Panoya yalnızca Ctrl+C, Ctrl+X ya da menüdeki karşılıklarından sonra yazılır. Şifre alanı kopyalanamaz.
- Açılan liste ve uyarılar sayfa alanının içine çizilir, arayüzün üstüne çıkamaz.
- Form ikinci kez sorulmadan gönderilmez. Geri gitmek ve yeniden açılan sekmeler hiç göndermez.
- Şifreli, dosyalı ya da büyük formlar, sayfasından çıkılınca bellekten silinir. Adresinde şifre olan sayfa geçmişe, oturuma ve önbelleğe yazılmaz.
- `https` sayfadan `http` adrese form göndermeden önce sorulur. Yönlendirme formu şifresiz bir adrese taşıyorsa istek durdurulur.
- Eksik: sayfadaki şifre alanı, ele geçirilmiş kendi sayfasından korunamaz. Bir sayfa "şifre var" demezse tarayıcı bunu bilemez.

## İndirmeler
- İndirme tıklamayla başlar: bir tıklama ya da tuş, en çok bir dosya. `download` özniteliği yalnızca aynı sitedeki bağlantıda dikkate alınır.
- Dosya parça parça diske yazılır, RAM'de tutulmaz. Bitene kadar adı `.fangdownload` ile biter.
- Sunucunun verdiği ada güvenilmez: klasörler, `CON` gibi Windows adları, sondaki noktalar, görünmeyen ve yazı yönünü çeviren harfler temizlenir. Var olan dosyanın üzerine hiçbir zaman yazılmaz; yeni dosya numara alır.
- Her dosyaya "internetten geldi" işareti (`Zone.Identifier`) konur. İşarette sitenin adresi yazmaz. İşaret konamazsa dosya gerçek adını almaz; indirme başarısız sayılır.
- Hiçbir dosya kendiliğinden açılmaz. Programlar, betikler ve `https` sayfadan şifresiz gelen dosyalar, kişi "Sakla" diyene kadar gerçek adını almaz.
- Kalan bölüm yalnızca sunucu dosyanın aynı olduğunu kesin olarak kanıtlarsa istenir; yoksa baştan başlanır. Form yanıtı olan dosya ikinci kez istenmez.
- Kalkanlar, `https` önceliği ve sıkı kip indirmelere de uygulanır.
- Eksik: arada `http` adresten geçip `https` ile biten yönlendirmede uyarı çıkmaz. Dosyalar virüs için taranmaz; bunu Windows yapar.

## Seçim ve sağ tık menüsü
- Fare altında ne olduğunu sayfa süreci söyler ve yalan söyleyebilir. Bu yüzden menü yalnızca sağ tıktan sonra ve bir kez açılır, yalnızca `http` ve `https` adresler alınır, satırda görünmeyen harfler gösterilmez.
- Seçilen yazı ya da resim adresi, kişi "ara" satırına tıklayana kadar hiçbir yere gönderilmez. Resimle aramada resmin kendisi değil, adresi gider.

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

## Gizli pencere
Gizli pencere ayrı bir tarayıcı sürecidir (`fang --private`). Çerez, HSTS, önbellek (en çok 8 MB), geçmiş, oturum, kapatılan sekmeler, simgeler, izinler ve form içerikleri yalnızca o sürecin belleğinde durur. Kapanışta silinecek dosya olmadığı için çökme ya da elektrik kesintisi de profilde iz bırakmaz. Bu, gerçek süreçlerle, hem kapatarak hem öldürerek test edilir: profil ve geçici klasördeki bütün dosyalarda adres, başlık ve çerez aranır.

- Normal pencereyle hiçbir çerez, önbellek ya da oturum paylaşılmaz. Aynı profilin bütün gizli sekmeleri tek süreçtedir ve birbirinin çerezini görür; son gizli pencere kapanınca hepsi biter.
- Açılırken profilden ayarlar, yer imleri, arama motorları, filtre kuralları ve sitelere özel yakınlaştırma, kalkan ve uyutma ayarları okunur. Verilmiş izinler, geçmiş ve engellenen sayısı okunmaz.
- Profile yalnızca kişinin kendi yaptığı yazılır: yer imi ve ayar değişikliği. Siteye özel ayar değişiklikleri pencereyle birlikte unutulur, çünkü site adını açığa çıkarırlar.
- Adres, "gizli pencerede aç" denince yeni sürece komut satırından değil, borudan verilir; komut satırını başka programlar görebilir.
- Arama önerileri varsayılan olarak kapalıdır. Varsayılan arama motoru ayrıca seçilir.
- İndirme listesi yalnızca bellektedir. Biten dosya kalır. Bitmemiş ya da "Sakla" denmemiş indirmeler pencere kapanınca silinir, çünkü onları kimse sürdüremez; pencere kapanmadan önce bunu sorar. Çıkışta verileri silme ayarı açıksa normal pencere de aynısını yapar. Pencere öldürülürse ya da elektrik kesilirse yarım `.fangdownload` dosyası indirme klasöründe kalır.
- Windows'a, klavyenin yazılanı öğrenmemesi ve ekranın Recall'a alınmaması söylenir. Kopyalanan yazı, pano geçmişine ve bulut panosuna girmemesi için işaretlenir. Bunlar rica niteliğindedir; uymak Windows'a kalır.

Bedeli (özel çalışma kümesi, gerçek sürüm derlemesi, normal pencerenin yanında): boş gizli pencere 12,7 MB, uzun bir Wikipedia sayfasıyla 27,9 MB. Aynı profilin normal penceresi 15,8 ve 27,9 MB. Boştayken ikisi de işlemci kullanmaz.

**Neyi gizlemez?** İnternet sağlayıcısı, ağ yöneticisi ve siteler ziyareti görür (Tor yok). İndirilen dosyalar ve eklenen yer imleri kalır. Windows; site adını DNS önbelleğinde, belleği ise takas ya da hazırda bekletme dosyasında tutabilir. Bir çökmede Windows küçük bir hata raporu saklayabilir (rapora bellek yığını konmaz). Dosya seçme penceresi son kullanılan klasörleri hatırlar. İndirilen bir dosya açılırsa Windows ve dosyayı açan program onun adını saklayabilir. Pencere başlığını, bilgisayardaki başka programlar okuyabilir.

## DNS ve vekil sunucu
Başta ikisi de Windows'taki gibidir. Güvenli DNS'i kendiliğinden açmak, bütün site adlarını kişinin seçmediği bir şirkete verirdi; şirket ağlarındaki adları ve aile filtrelerini de bozardı. Bu yüzden kişi seçer. Windows 11'de şifreli DNS ayarlıysa Fang ona zaten uyar.

**Güvenli DNS** (DNS over HTTPS) kipleri:
- **Kapalı:** Adresleri Windows bulur.
- **Otomatik:** Önce seçilen servise sorulur. Servis 3 saniyede yanıt vermezse Windows'a sorulur ve servis bir dakika rahat bırakılır. "Böyle bir ad yok" da bir yanıttır, Windows'a yeniden sorulmaz; yoksa filtreleyen servisler işe yaramazdı.
- **Sıkı:** Yalnızca servise sorulur. Servis yoksa site açılmaz, nedeni sayfada yazar. Tek istisna, kişinin yazdığı servisin kendi adıdır; onun adresi Windows'a sorulur. Listedeki servislerin adresleri programda yazılıdır.

Kurallar:
- Servis kimin sorduğunu öğrenmez: çerez ve sürüm gitmez, soru 128 baytın katına doldurulur, ağ bölümünü başkalarına iletmemesi istenir. Servis yine de IP adresini ve site adlarını görür.
- `localhost` ve Windows'un `hosts` dosyası her kipte geçerlidir. Noktasız adlar, `.local` ve bilinmeyen uzantılar servise hiç gönderilmez: otomatik kip Windows'a sorar, sıkı kip açmaz.
- Yanıt düşman girdisidir: en çok 64 KB, 256 kayıt, 16 takma ad; işaretçiler yalnızca geriye gidebilir. 200 bin bozuk mesajla denenir.
- Yanıtlar en az 30 saniye, en çok 1 saat, yalnızca bellekte ve her üst site için ayrı tutulur. Yoksa bir sunucu herkese ayrı adres verip kişiyi siteler arasında tanıyabilirdi.

**DNS rebinding** (bir sitenin kendi adını sonradan evdeki modeme yöneltmesi):
- Servisten gelen özel adres kabul edilmez. Otomatik kip Windows'a sorar (şirket içi adlar için), sıkı kip açmaz.
- Bir ad açılıştan beri bir kez internete götürdüyse, bir sayfanın parçaları için artık özel adrese götüremez. Bu, Windows'tan gelen yanıtlarda da geçerlidir. Son 4096 ad hatırlanır.
- Karışık yanıtta özel adresler atılır.
- Kişinin kendi açtığı sayfaya izin verilir: evdeki sunucunun adı evde ve dışarıda farklı yere götürebilir. En baştan özel adrese götüren adlar da engellenmez; bunun için izin sorusu 28. paketin işidir.

**Vekil sunucu** Windows'taki gibi, yok ya da kişinin kendi HTTP veya SOCKS5 sunucusu olabilir:
- Site adını her zaman vekil çözer, başka kimseye sorulmaz. İstisnalar yazıldığı gibi karşılaştırılır; onlar için de DNS'e bakılmaz.
- Vekil kullanılamıyorsa hiçbir şey onun dışından gönderilmez.
- `https` için vekil yalnızca site adını görür. Vekilin hata sayfası gösterilmez, çünkü sitenin sayfası sanılabilir.
- Parola, Windows'un şifrelemesiyle (DPAPI) yalnızca bu kullanıcı için saklanır. HTTP ve SOCKS5 vekile ise şifresiz gider; bu protokollerin kendisi böyledir.
- Bu bilgisayar (`localhost`) `<-loopback>` yazılmadıkça vekilsizdir.

**Eksikler:** kurulum betiği (PAC) ve otomatik bulma (WPAD) çalışmaz; betik ağdan gelen JavaScript'tir, yalnızca sayfa sürecinde çalıştırılabilir. Ayarlar sayfası bunu söyler, bağlantı vekilsiz kurulur. NTLM/Kerberos girişi, SOCKS4 ve `https` ile konuşulan vekil de yok. DNS'in HTTPS kayıtları okunmaz, bu yüzden site adını TLS'te gizleyen ECH de yok.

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

Pencere boyundaki paylaşılan piksel belleği (yaklaşık 3 MB) bu sayılara dahil değil. Arka plandaki sekme uyuyunca süreci kapanır; ölçümü [PLAN.md](PLAN.md), bölüm 3'tedir.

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
- İçerik güvenliği kuralları (CSP) uygulanmaz.
- Ağ kodu ayrı bir süreçte değil.
- Sayfa sürecinin bütünlük düzeyi "düşük"; "güvenilmez" değil. Kısıtlı kimlik nedeniyle pratik farkı küçüktür.
- Fang'in kendi kodunda CFG yok; Rust'ın standart kütüphanesinin de öyle derlenmesi gerekir.
- iframe henüz yok. Gelince başka sitenin çerçevesi ayrı süreç almalı.
- Mesaj ayrıştırıcısı 200 bin bozuk mesajla denendi, ama sürekli çalışan bir fuzz testi yok.
- Windows'un belgelenmemiş bir ayarı kullanılıyor (DLL'leri tek iş parçacığında yükleme). Değişirse yalıtım zayıflamaz, ama sayfa bazen açılmayabilir.
