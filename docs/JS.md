# JavaScript motoru

**Karar: Fang kendi motorunu kullanır (`crates/fang-js`). Boa bağımlılık olarak alınmadı.**

24 Aralık 2026'da bu bilgisayarda ölçüldü. İki program da aynı ayarlarla derlendi (`lto`, tek birim, `panic = abort`). İki motor sırayla, üçer kez çalıştırıldı ve aralık yazıldı. Bilgisayarda başka derlemeler de sürüyordu: süreler yalnızca karşılaştırma içindir, boş bilgisayarda ikisi de yaklaşık iki kat hızlıdır.

| Ölçüt | Boa 0.22.0 | fang-js |
|---|---|---|
| Boş dünya, ilk (sürece özel RAM artışı) | 352–380 KB | 56–68 KB |
| Sonraki her boş dünya | 370–379 KB | 87–88 KB |
| Release programa eklediği boyut | 7,3 MB | 1,7 MB |
| Derlenen paket sayısı | 145 | 31 |
| İlk dünyanın açılışı | 0,87–1,40 ms | 0,15–0,37 ms |
| `array` | 361–509 ms | 140–170 ms |
| `closure` | 84–151 ms | 42–51 ms |
| `fib(27)` | 132–180 ms | 47–63 ms |
| `loop` | 182–246 ms | 176–206 ms |
| `objects` | 777–1295 ms | 151–250 ms |
| `string` | 2706–3079 ms | 113–141 ms |
| Altı denemeden sonra süreç | 9,2–9,5 MB | 11,5 MB, çöp toplanınca 4,0 MB |

- Düz döngüde anlamlı fark yoktur. Diğerlerinde kendi motorumuz 2–25 kat hızlıdır.
- Boa'nın süreci çöp toplanmadan ölçüldü; 4,0 MB ile doğrudan karşılaştırılmamalıdır.
- Çöp 1 MB'a kadar toplanmaz. Tarayıcı, sayfa boşta kalınca ya da gizlenince `collect_garbage` çağırır.

## test262
Sürüm `3bdf15a6e2`. Sıkı ve gevşek kip gereken testler ikisinde de geçerse bir test sayılır.

| Alan | Geçen | Kalan | Çalıştırılmayan |
|---|---|---|---|
| Dil (`language`) | 23212 | 1 | 774 |
| Ek B (`annexB`) | 1066 | 0 | 8 |
| Yerleşik nesneler, RegExp dışında | 16241 | 0 | 5853 |
| RegExp | 1773 | 102 | 22 |
| **Toplam** | **42292** | **103** | **6657** |

- Çalıştırılan testlerin %99,8'i geçer. Çalıştırılmayanlar kalan sayılırsa oran %86,2'dir.
- Çalıştırılmayanların 4628'i Temporal'dır. Diğerleri: Atomics, SharedArrayBuffer, ShadowRealm, birden çok dünya isteyen testler, `using`, `import defer`, dekoratörler ve benzeri öneriler.
- RegExp'te kalan 90 test yalnızca Unicode sürümü farkıdır: ICU 2.4'ün tabloları testlerin beklediği 17.0'dan yenidir. ICU 2.3 ile bu testler geçti. 12 test, `\p{RGI_Emoji}` gibi dizi özelliklerini ister; tabloları büyük olduğu için eklenmedi.
- `intl402` klasörü hiç çalıştırılmadı, çünkü `Intl` yoktur.
- Boa 0.22 kendi sayfasında %95,6 yazar. Sayım yöntemi ve test sürümü farklı olduğundan bu iki oran doğrudan karşılaştırılamaz.
- Testlerin çoğu, her adımda çöp toplanarak da çalıştırıldı. Bu, birkaç gerçek bellek hatasını buldu; hepsi düzeltildi.
- Testlerin her biri rastgele bozularak da bir kez çalıştırıldı (yaklaşık 50 bin betik). Hiçbiri motoru çökertmedi.

Çalıştırmak için: `cargo run -p fang-js --example test262 -- D:/yol/test262 built-ins/Map`

## Nasıl çalışır
- Sözcükler → ağaç → bayt kodu → yorumlayıcı. JIT yoktur; çalıştırılabilir bellek de gerekmez.
- Fonksiyonların gövdesi ilk çağrıda derlenir. Yerleşik nesneler ilk bakışta doldurulur. Boş dünyanın küçük olması bundandır.
- Değerler 64 bittir. Nesneler düzenlerini paylaşır, özelliklerin yeri hatırlanır.
- Nesneler dizilerde numarayla tutulur, bu yüzden `unsafe` kod yoktur. Bir hata yanlış belleği okuyamaz, ama süreci durdurabilir; motor bu yüzden sekme sürecinde çalışmalıdır.
- Çöp toplayıcı işaretler ve süpürür, döngüsel çöpü de bulur.

## Sayfada
Bağlar `crates/fang-script` içindedir. Motor yalnızca betiği ya da `onclick` gibi bir özniteliği olan sayfada açılır.

- Az kullanılan sınıflar JavaScript ile yazılıdır (`src/js`) ve ilk kullanımda okunur.
- `fetch`, `XMLHttpRequest`, `EventSource` ve `sendBeacon` isteği tarayıcı sürecinden ister. Başka sitenin izin vermediği yanıt sayfa sürecine hiç gelmez, bkz. [GUVENLIK.md](GUVENLIK.md).
- `localStorage` profilde `storage.db` dosyasındadır, `sessionStorage` yalnızca sekmenin belleğindedir. Her kaynağa 5 MB, bir sitenin bütün kaynaklarına (ya da bir sekmeye) 20 MB.
- `history.pushState` sayfayı yeniden yüklemeden adım ekler. Adımla saklanan nesne en çok 512 KB metin olur, bir sekmede toplam 2 MB kalır.
- `FANG_CONSOLE=1` ortam değişkeni, betiklerin yazdığı satırları gösterir.

## Sınırlar
| Sınır | Aşılınca |
|---|---|
| Bellek (varsayılan 256 MB) | Bir kez yakalanabilir `RangeError`, sürerse betik durur |
| Adım bütçesi | Betik durur, `catch` ve `finally` çalışmaz |
| Başka iş parçacığından durdurma | Aynı |
| Çağrı derinliği ve yığın | `RangeError` (ayrıştırıcıda, JSON'da ve RegExp'te de) |

RegExp aynı bütçeyi kullanır. Bellek sınırı bir hedeftir: tek bir yerleşik işlem onu kısa süre yaklaşık iki katına kadar aşabilir (8 MB sınırla 16,5 MB görüldü).

## Eksikler
- `Intl`, Temporal, Atomics, SharedArrayBuffer, ShadowRealm, `using`, dekoratörler yok. `toLocaleString` yalnızca İngilizce biçim verir.
- Bir `Runtime` tek dünyadır; aynı kaynaktan iframe'ler henüz nesne paylaşamaz.
- Gevşek kipteki bir fonksiyonun içinde, sınıfın `extends` ifadesi ve hesaplanan adları sıkı kipte çalışmaz.
- `fonksiyon.caller` ve `fonksiyon.arguments` yok.
- Çöp toplama tek seferde yapılır; çok büyük yığında duraklama olur. Ölçülmedi.
- Sayfada: iframe, WebSocket, IndexedDB, Cache ve Worker yok. İçerik güvenliği kuralları (CSP) uygulanmaz.
- `sendBeacon` ve `keepalive` istekleri sayfayla birlikte biter. Betiğin ürettiği (`blob:`) dosyalar indirilemez.
- `history.length` en çok 100'dür. Eski yerine kaydırmayı her zaman tarayıcı yapar; `scrollRestoration` değiştirilemez.
