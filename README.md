# rs-vram-radar

**Windows için saf Rust ile yazılmış NVIDIA RTX GPU ve yerel LLM VRAM telemetri TUI + CLI aracı.**  
*Pure-Rust NVIDIA RTX GPU & local LLM VRAM telemetry TUI and snapshot CLI for Windows.*

Windows WDDM sürücüleri `nvidia-smi` üzerinde süreç bazlı VRAM değerlerini sık sık `[N/A]` olarak döndürür. `rs-vram-radar`, **NVML** (`nvml.dll` dinamik yükleme, sıfır C++/bindgen) ile **DXGI + İngilizce PDH GPU sayaçlarını** (`VendorId == 0x10DE` LUID eşleşmesi) birleştirerek Türkçe Windows sistemlerde bile süreç başına gerçek **Dedicated / Shared VRAM (MiB)** değerlerini, sıcaklık/güç/saat grafiklerini, LLM boşluk tahminini ve zombi VRAM uyarılarını tek taşınabilir ikili içinde sunar.

---

## Hızlı Kurulum / Quick Install

1. **Taşınabilir ZIP (önerilen):** [Releases](https://github.com/herkunftrlx/rs-vram-radar/releases) sayfasından `rs-vram-radar-windows-x64.zip` dosyasını indirip çıkartın ve `rs-vram-radar.exe` dosyasını çalıştırın.
2. **Kaynak koddan (`cargo`):**
   ```powershell
   cargo install --git https://github.com/herkunftrlx/rs-vram-radar
   ```

---

## Özellikler / Features

- **Gerçek WDDM süreç bazlı VRAM:** DXGI ile yalnızca NVIDIA adaptör LUID'ini (`0x10DE`) eşleştirip `\GPU Process Memory(*)\Dedicated Usage` ve `Shared Usage` İngilizce PDH sayaçlarını okur (yerelleştirme sorununa takılmaz).
- **Canlı Ratatui TUI:** VRAM %, GPU Util %, Sıcaklık (`°C`), Güç (`W`) ve SM/Mem saat hızları için 60 örneklik sparkline grafikleri, sıralanabilir/filtrelenebilir süreç tablosu.
- **LLM/ML & Zombi VRAM tespiti:** `ollama`, `python`, `llama`, `lmstudio`, `vllm`, `whisper`, `comfyui` gibi süreçleri etiketler; yüksek VRAM tutup boşta (`< 1% CPU`) bekleyen korumalı olmayan süreçleri `ZOMBIE` olarak işaretler.
- **OOM erken uyarısı & LLM kapasite ipucu:** `warn_pct` (`80%`), `crit_pct` (`92%`), `min_free_crit_mib` (`400 MiB`) ve sıcaklık eşikleri (`83C` / `87C`) aşıldığında uyarı bandı (isteğe bağlı `--bell`) ve `--once`/`--json` modunda çıkış kodu `2` üretir.
- **Güvenli süreç sonlandırma:** `Shift+K` / `Del` ile `y/N` onay modalı açılır; `dwm.exe`, `explorer.exe`, `csrss.exe`, `winlogon.exe`, `ShellHost.exe`, `PID <= 4` gibi kritik Windows süreçlerinin sonlandırılması engellenir.
- **NVIDIA olmayan ortamlar için `--mock` modu:** Deterministik RTX 4050 6141 MiB simülatörü ile CI ve önizleme ortamlarında çalışır.
- **Sıfır C++ / bindgen:** `nvml-wrapper 0.13.0` (`nvml-wrapper-sys 0.10.0`, `build = false`, yalnızca `libloading`) ile çalışma zamanında `nvml.dll` yükler; JSON çıktısı `serde` olmadan üretilir.

---

## Kullanım / Usage

```powershell
# Etkileşimli TUI
.\rs-vram-radar.exe

# Tek seferlik metin veya JSON anlık görüntüsü (script/CI için)
.\rs-vram-radar.exe --once
.\rs-vram-radar.exe --json

# Özel eşikler ve terminal zili
.\rs-vram-radar.exe --interval-ms 500 --warn-pct 80 --crit-pct 92 --temp-warn 83 --temp-crit 87 --bell

# NVIDIA sürücüsü olmadan önizleme
.\rs-vram-radar.exe --mock
.\rs-vram-radar.exe --mock --once
```

### Klavye Kısayolları (TUI)

| Tuş | İşlev |
| :--- | :--- |
| `↑/↓` veya `j/k` | Süreç listesinde gezinme |
| `v` / `s` / `r` / `p` / `n` | Dedicated VRAM / Shared / RAM / PID / Ad sırasına göre sıralama |
| `/` | Canlı süreç veya PID filtreleme |
| `z` | Yalnızca `LLM/ML` ve `ZOMBIE` süreçlerini göster/gizle |
| `Shift+K` / `Del` | Seçili süreci onaylı sonlandır (sistem süreçleri korumalı) |
| `Space` | Örneklemeyi duraklat/devam ettir |
| `q` / `Esc` | Çıkış |

---

## Doğrulanmış Canlı Ölçüm (RTX 4050 Laptop GPU)

`HP Victus 7Z591EA` | `Windows 11` | `NVIDIA GeForce RTX 4050 Laptop GPU (driver 617.42)` | `x86_64-pc-windows-gnullvm` release ikili (`844.8 KiB`):

- **Kaynak:** `NVML + WDDM PDH (1 NVIDIA adapter LUID)`
- **GPU Telemetri:** `VRAM 1041 / 6141 MiB (17.0%, 4878 MiB free) | Util 0% | Temp 49C | Pwr 18.9W | Clocks SM 2355MHz / Mem 8001MHz`
- **Süreç bazlı VRAM:** `18/18` aktif GPU sürecinin tamamında sıfır olmayan gerçek MiB değerleri (`dwm.exe 553 MiB [SYS]`, `Discord.exe 249 MiB`, `brave.exe 174 MiB`, `explorer.exe 84.8 MiB [SYS]` vb.).
- **Testler:** `12/12` birim/TUI testi geçer (`TestBackend` küçük terminal + CLI doğrulama dahil), `cargo clippy --all-targets -- -D warnings` uyarısız (`0`).
- **v0.1.1 düzeltmeleri:** `--once`/`--json` gerçek normalize `CPU%` ölçümü, kalıcı `PdhVramReader` ve `PDH_MORE_DATA` yeniden denemesi, `System`/çekirdek servislerin `Desktop` sınıflandırması, katı CLI eşik doğrulaması (`--interval-ms >= 100`, `0..=100`, `warn <= crit`), dinamik güç grafiği üst sınırı ve küçük terminal modal koruması.

## Mimari & Sınırlamalar

- `src/telemetry.rs`, `src/alerts.rs`, `src/json.rs`, `src/app.rs`, `src/ui.rs`, `src/nvml_provider.rs`: tamamen güvenli Rust.
- `src/win_vram.rs`: izole edilmiş Windows DXGI/PDH FFI katmanı (`// SAFETY:` açıklamalı ve RAII `Drop` ile handle temizlemeli).
- Dizüstü RTX GPU'larda NVML bazı alanları (`power_limit`, `fan_speed`) `[N/A]` olarak döndürebilir; araç bunları hata vermeden `N/A` / `null` olarak raporlar.

## Lisans / License

[MIT](LICENSE)
