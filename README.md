<p align="center">
  <img src="src-tauri/icons/icon.png" width="96" alt="fasttr" />
</p>

<h1 align="center">fasttr</h1>

<p align="center">
  Windows ve macOS için tamamen <b>yerel</b> çalışan Türkçe bas-konuş dikte uygulaması.<br/>
  Tuşa bas, konuş, bırak — metin odaklanmış uygulamaya yapışır.<br/>
  <sub>fully local Turkish push-to-talk dictation for Windows and macOS</sub>
</p>

<p align="center">
  <img src="docs/overlay-bars.webp" alt="bars temalı overlay" />
</p>

## Neler var

- **Bas-konuş ya da dokun-konuş** — yapılandırılabilir global kısayol; kısa dokunuş toggle moduna geçer; iki tetik biçimi ayrı ayrı açılıp kapatılabilir
- **Tamamen çevrimdışı** — streaming sherpa-onnx zipformer transducer; hiçbir ses verisi cihazdan çıkmaz
- **Canlı overlay kapsülü** — konuşurken dalga formu, kısmi transkript ve durum; 9 noktaya konumlandırılabilir, imlecin bulunduğu monitörü takip eder
- **İki dalga teması** — klasik `bars` ve `string` (merkez hattı etrafında aynalı genlik zarfı — ses dalgası formu, uçları sabitlenmiş lens)

<p align="center">
  <img src="docs/overlay-string.webp" alt="string temalı overlay" />
</p>

- **Kişisel sözlük** — iki tür kural:
  - *kelime*: decoder seviyesinde hotword biasing — modelin bilmediği isimleri/terimleri duymaya yatkınlaştırır
  - *değiştirme*: tutarlı telaffuz farklarını düzeltir (`merchleyelim → merge'leyelim`), uygulamaya özel kural desteğiyle
- **Sesli komutlar** — hold modunda tek söylemle `geri al` → Ctrl+Z; ayarlardan kapatılabilir, komut listesi ayarlarda görünür
- **Transkript geçmişi** — aranabilir günlük, tıkla-kopyala
- **Uygulama profilleri** — odaktaki uygulamaya göre model + izolasyon motoru değişimi (arka planda önyükleme)
- **Ses izolasyonu** — kayıt öncesi hedef-konuşmacı ayıklama; iki motor: **Voice Isolator** (hafif, önerilen) ve **VoxLock**
- **Ses kalibrasyonu** — 6 saniyelik kayıtla kişisel ses profili; profil yeniden oluşturulabilir/silinebilir
- **Model yöneticisi** — STT ve izolasyon modelleri uygulama içinden Hugging Face'den indirilir
- **Tema** — vurgu rengi (hue + beyaz/siyah), overlay modu (full/mini), pozisyon ızgarası, kapsül zemini (**Cam**: şekilli blur / **Düz**: opak) ve iç-dalga parlama (glow) anahtarı
- **Metin ekleme yöntemi** — **Yapıştır** (pano + Ctrl/Cmd+V, isteğe bağlı pano geri yükleme) veya **Doğrudan yaz** (pano hiç dokunulmadan Unicode tuş vuruşlarıyla ekleme)

<p align="center">
  <img src="docs/settings-modeller.webp" alt="modeller sayfası" width="760" />
</p>

## Modeller

Hiçbir model dosyası repoda yok — ilk kurulumda uygulama içi **Modeller** sayfasından indirilir:

| Model | Tür | Kaynak | Boyut |
|---|---|---|---|
| Turkish STT 66M v2 | konuşma tanıma | [mihuai/turkish-stt-66m-v2](https://huggingface.co/mihuai/turkish-stt-66m-v2) | ~72 MB |
| Turkish STT Devs | konuşma tanıma | [mihuai/turkish-stt-devs](https://huggingface.co/mihuai/turkish-stt-devs) | ~72 MB |
| TinyASR Türkçe | konuşma tanıma | [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) (tr-az) | ~32 MB |
| Voice Isolator | ses izolasyonu | [Scicom-intl/voice-isolator-cpu](https://huggingface.co/Scicom-intl/voice-isolator-cpu) | ~28 MB |
| VoxLock | ses izolasyonu | [arbazsiddiqui/voxlock](https://huggingface.co/arbazsiddiqui/voxlock) | ~79 MB |

İndirilenler Windows'ta `%APPDATA%/fasttr/models/`, macOS'ta `~/Library/Application Support/fasttr/models/` altına yerleşir.

## Kaynak kodla çalıştırma

Gereksinimler: Rust toolchain, Windows 10/11 veya macOS (Apple Silicon).

```bash
cd src-tauri
cargo run
```

Debug build'lerde (`cargo run`, `target/debug/fasttr.exe`) exe konsol
subsystem ile derlenir — yanında bir terminal penceresi açılır ve loglar
oraya düşer; bu bilinçlidir. Release pakette terminal açılmaz:

```bash
cargo build --release          # yalnızca exe → target/release/fasttr.exe
npx @tauri-apps/cli@2 build    # exe + msi/nsis kurulum paketleri → target/release/bundle/
```

Windows'ta uygulamanın başlattığı yardımcı süreçler (model indirme ve
güncelleme için `curl.exe`, link/kurulum açmak için `cmd`)
`CREATE_NO_WINDOW` ile spawn edilir — arka planda konsol penceresi açılıp
kapanmaz.

Windows ve macOS arm64 `sherpa-onnx` kütüphaneleri `deps/` altında repoya
dahildir; build script target'a göre doğrusunu kopyalar ve macOS bundle'a da
gömülür. macOS'ta ilk açılışta **Erişilebilirlik** izni ister — global
kısayol ve metin enjeksiyonu buna bağlı.

## Mimari

Rust + Tauri 2.x. Üç ana iş parçacığı:

- **hook thread** — Windows'da `WH_KEYBOARD_LL`, macOS'ta `CGEventTap` global kısayol; swallow destekli
- **audio thread** — cpal capture → ring buffer → engine
- **engine thread** — sherpa-onnx streaming recognizer ya da TinyASR (hotwords, per-app model swap, kalibrasyon) + opsiyonel ses izolasyonu (Rust port'u: STFT + streaming KV-transformer + overlap-add)

Metin enjeksiyonu iki yöntemle yapılır: varsayılan **Yapıştır** panoya yazıp platform kısayoluyla yapıştırır (Windows `SendInput` Ctrl+V, macOS `CGEventPost` Cmd+V) ve istenirse eski panoyu geri yükler; **Doğrudan yaz** ise panoya hiç dokunmadan Unicode tuş vuruşları gönderir (Windows `SendInput` `KEYEVENTF_UNICODE`, macOS `CGEventKeyboardSetUnicodeString`).

Windows'ta overlay penceresi hiçbir zaman giriş almaz: `WS_EX_TRANSPARENT`
arka planda sürekli yeniden uygulanır (show yolu exstyle'ı ara ara sıfırlar)
ve `SetWindowRgn` pencerenin hit-test bölgesini kapsül silüetine kırpar —
`WS_EX_TRANSPARENT` yalnızca aynı thread'in pencerelerine karşı saydamdır,
region ise tıklamayı sistem genelinde alta geçirir. Blur, pencere
dikdörtgeninin tamamını bulanıklaştıran acrylic yerine
`Windows.UI.Composition` host-backdrop brush + yuvarlak-geometri clip ile
kapsülün şeklini birebir takip eder. Windows 10'da da aynı yol denenir; blur
ancak composition ağacı gerçekten kurulamazsa devre dışı kalır ve kapsül
otomatik olarak mat zeminle çizilir. Overlay penceresi her sürümde çerçevesiz
`WS_POPUP` + `DWMNCRP_DISABLED` ve 2 px içeriden kırpılmış bölgeyle tamamen
çerçevesiz kalır; görünürlük `ShowWindow` yerine DWM cloak + boş region ile
yönetilir, böylece WebView2'nin ilk boyama beyazlığı hiç görünmez.

## Gizlilik

Her şey cihazda: model ağırlıkları, ses profili (`voice-enrollment.bin`), transkript geçmişi (`%APPDATA%/fasttr/`). Tek ağ trafiği, sen istediğinde Hugging Face'den model indirmek.

## Teşekkür

- [k2-fsa/sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) — streaming STT runtime
- [mihuai](https://huggingface.co/mihuai) — Türkçe zipformer modelleri
- [Scicom-intl](https://huggingface.co/Scicom-intl) — voice-isolator-cpu
- [arbazsiddiqui/voxlock](https://huggingface.co/arbazsiddiqui/voxlock) — VoxLock
- [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) / [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) — TinyASR INT4 konuşma tanıma (GPL-3.0-or-later)
