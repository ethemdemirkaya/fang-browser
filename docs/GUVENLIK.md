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
- Panoya yalnızca Ctrl+C, Ctrl+X ya da menüdeki karşılıklarından sonra yazılır. Sayfadaki şifre alanı kopyalanamaz.
- Açılan liste ve uyarılar sayfa alanının içine çizilir, arayüzün üstüne çıkamaz.
- Form ikinci kez sorulmadan gönderilmez. Geri gitmek ve yeniden açılan sekmeler hiç göndermez.
- Şifreli, dosyalı ya da büyük formlar, sayfasından çıkılınca bellekten silinir. Adresinde şifre olan sayfa geçmişe, oturuma ve önbelleğe yazılmaz.
- `https` sayfadan `http` adrese form göndermeden önce sorulur. Yönlendirme formu şifresiz bir adrese taşıyorsa istek durdurulur.
- Eksik: sayfadaki şifre alanı, ele geçirilmiş kendi sayfasından korunamaz. Bir sayfa "şifre var" demezse tarayıcı bunu bilemez.

## Şifre kasası
Kaydedilen şifreler profil klasöründe iki dosyadadır (`crates/fang-vault`). `vault.key`: rastgele 256 bitlik anahtar; Windows (DPAPI) onu yalnızca o anki Windows kullanıcısı için şifreler. `vault.bin`: kayıtlar; her biri ayrı ayrı, her yazışta yeni bir rastgele sayıyla, AES-256-GCM-SIV ile şifrelenir. Kendi şifreleme yöntemimiz yoktur; bağlantıları da şifreleyen aws-lc kullanılır.

- Site ve kullanıcı adı da şifrelidir. Dosyadan yalnızca kayıt sayısı, türleri ve yaklaşık büyüklükleri anlaşılır.
- Şifre; kaydın numarasına, türüne ve sitesine bağlıdır. Dosyada başka bir siteye taşınan şifre açılmaz.
- Listeyi göstermek için hiçbir şifre çözülmez. Kasa her iş için açılır ve hemen kapatılır; anahtar bellekte beklemez.
- Kasa açılamıyorsa (başka kullanıcı, sıfırlanmış Windows şifresi, bozuk dosya) üzerine yazılmaz, yenisi sessizce başlatılmaz.
- Dosya önce yanına yazılır, sonra eskisinin yerini alır. Çökme yarım dosya bırakmaz.
- Şifreler hata iletilerinde ve hata ayıklama çıktısında görünmez, kullanılan bellek bırakılırken üzerine yazılır.

**Neyi durdurmaz?**
- **Aynı kullanıcının çalıştırdığı bir program.** Windows'tan aynı anahtarı isteyebilir ve bütün şifreleri okuyabilir. Yönetici yetkisi olan bir program da bunu yapabilir. Ana parola yoktur.
- Oturumu açık bilgisayarın başına geçen biri. Şifreyi göstermeden önce Windows'a sormak onu yavaşlatır, ama yukarıdaki yolu kapatmaz.
- Dosyaları yazabilen biri kayıt silebilir ya da eski bir kopyayı geri koyabilir; bu fark edilmez.
- Silinen bir kaydın şifreli hali SSD'de, yedeklerde ya da Windows'un gölge kopyalarında kalabilir. "Hepsini sil" anahtarı da siler; anahtarın eski bir kopyası yoksa bu kalıntılar okunamaz.
- Bellekten silme elden geldiğince yapılır. Arayüzün, Windows'un ve süreçler arasındaki mesajların kopyaları bir süre kalabilir; takas ve hazırda bekletme dosyası bizim elimizde değildir.

### Şifre doldurma
Sayfa süreci düşmandır; "burada giriş formu var" sözü yalnızca menünün nerede açılacağını belirler.

- Sayfa kendiliğinden şifre almaz, var olup olmadığını da öğrenemez. Menü yalnızca o alana yapılan gerçek bir tıklamadan ya da alandaki aşağı ok tuşundan sonra açılır; hesabı kişi seçer. Menü açıldıktan sonraki 0,4 saniyede tıklama kabul etmez.
- Hangi site olduğu, tarayıcı sürecinin kendi yüklediği adresten alınır; sayfanın söylediğinden değil. Şema, ad ve kapı birebir aynı olmalıdır. Aynı alan adının başka adreslerindeki hesaplar ayrı bir tıklamadan sonra, adresleriyle birlikte görünür. `https` hesabı `http` sayfaya hiç önerilmez.
- Aynı denetim kasada ve gönderme anında bir kez daha yapılır. Arada sayfa değiştiyse hiçbir şey gönderilmez.
- Çerçeve (iframe) henüz yoktur; yalnızca en üstteki sayfa doldurulur. Çerçeveler gelince bu kural onlar için ayrıca yazılmalıdır.
- Form gönderilince "Kaydet, Asla, Şimdi değil" sorulur. Yanıt gelene kadar şifre yalnızca bellektedir, en çok 3 dakika. Gizli pencere doldurabilir ama hiçbir şey kaydetmez, sormaz, yeni şifre de önermez.
- Göstermek, kopyalamak, düzenlemek ve dışa aktarmak için Windows Hello, o yoksa Windows şifresi istenir. Onay 60 saniye geçerlidir; dışa aktarma her seferinde yeniden sorar. Windows hesabının şifresi yoksa sorulacak bir şey de yoktur. Doldurmak için sorulmaz.
- Kopyalanan şifre, pano geçmişine ve bulut panosuna girmemesi için işaretlenir; panodan kendiliğinden silinmez.
- Dışa aktarılan dosya (CSV) düz metindir. Kişi önce uyarılır, sonra Windows'a sorulur. Bunun dışında diske düz metin yazılmaz.
- Çökme raporlarına bellek yığını konmaması Windows'tan istenir.

**Neyi durdurmaz?** Seçilen şifreyi alan sayfa onu istediği yere gönderebilir: ele geçirilmiş bir site kendi şifresini çalabilir. Sayfa, girilen şifre için yanlış kullanıcı adı ya da şifre bildirebilir; bu yalnızca kendi sitesinin kaydını etkiler ve kişi onaylamadan kaydedilmez.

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
- Ağ kodu ayrı bir süreçte değil.
- Sayfa sürecinin bütünlük düzeyi "düşük"; "güvenilmez" değil. Kısıtlı kimlik nedeniyle pratik farkı küçüktür.
- Fang'in kendi kodunda CFG yok; Rust'ın standart kütüphanesinin de öyle derlenmesi gerekir.
- iframe henüz yok. Gelince başka sitenin çerçevesi ayrı süreç almalı.
- Mesaj ayrıştırıcısı 200 bin bozuk mesajla denendi, ama sürekli çalışan bir fuzz testi yok.
- Windows'un belgelenmemiş bir ayarı kullanılıyor (DLL'leri tek iş parçacığında yükleme). Değişirse yalıtım zayıflamaz, ama sayfa bazen açılmayabilir.
