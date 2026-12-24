# Rencana: cetak native di Windows dan macOS

Tujuan:

1. Windows tidak lagi bergantung pada SumatraPDF (`bin/sm`, 13 MB, GPLv3/AGPLv3).
2. macOS didukung, dengan API JavaScript dan Rust yang sama.

Status: **Fase 0 dan 1 sudah di `main`, sisa Fase 1 adalah uji fisik. Fase 2 sudah ditulis di `feat/windows-native`, sisa uji fisik, pembanding dengan versi 2.0.3, dan CI.** Dokumen ini adalah satu-satunya serah terima antara laptop Mac dan PC Windows, jadi centang tugasnya di sini setiap kali selesai.

## Ringkasan

| | Windows | macOS |
|---|---|---|
| Baca dan render PDF | `Windows.Data.Pdf` (WinRT, bawaan OS) | PDFKit dan CoreGraphics (bawaan OS) |
| Kirim ke printer | GDI + winspool | libcups (bawaan OS) |
| Daftar printer dan antrean | winspool, menggantikan PowerShell | libcups |
| Dependensi baru | crate `windows` | crate `objc2-pdf-kit` dan `objc2-core-graphics`, `extern "C"` ke libcups |
| File `.exe` yang dibundel | tidak ada | tidak ada |

## Urutan kerja

| Fase | Dikerjakan di | Branch | Syarat mulai |
|---|---|---|---|
| 0. Fondasi bersama | Mac | `feat/native-core` | - |
| 1. Backend macOS | Mac | `feat/macos-cups` | Fase 0 sudah di `main` |
| 2. Backend Windows | PC Windows | `feat/windows-native` | Fase 0 sudah di `main` |
| 3. Dokumentasi dan rilis | bebas | `chore/native-release` | Fase 1 dan 2 sudah di `main` |

Fase 1 dan 2 boleh berjalan bersamaan. Supaya tidak bentrok, tiap fase hanya menyentuh filenya sendiri:

| File | Pemilik |
|---|---|
| `src/desktop.rs`, `src/models.rs`, `src/lib.rs`, `src/desktopapp/mod.rs`, `src/desktopapp/print_settings.rs`, `src/desktopapp/input.rs`, `.github/workflows/ci.yml` | Fase 0 |
| `src/desktopapp/macos.rs`, `src/desktopapp/macos/*` | Fase 1 |
| `src/desktopapp/windows.rs`, `src/desktopapp/windows/*`, `bin/sm`, `THIRD_PARTY_LICENSES.md` | Fase 2 |
| `Cargo.toml` | Fase 1 dan 2, masing-masing hanya di bagian `[target.'cfg(...)'.dependencies]` miliknya |
| `README.md`, `CHANGELOG.md`, `package.json`, `publish.yml` | Fase 3 |

Jika Fase 1 atau 2 ternyata perlu mengubah file milik Fase 0, buat perubahan itu sebagai commit kecil tersendiri ke `main`, lalu rebase kedua branch.

## Kontrak yang tidak boleh berubah

- Nama command, payload, dan bentuk hasil di `src/models.rs` serta `guest-js/types.ts`. Menambah field opsional boleh.
- Tidak ada kerja berat di thread UI. Command berjalan lewat `spawn_blocking`, dan `guest-js` memakai API browser yang asinkron untuk encode.
- Signature method publik `Printer<R>` di `src/desktop.rs`.
- Varian enum `Error`. Enum ini tidak `non_exhaustive`, jadi menambah varian merusak kompatibilitas. Bungkus kesalahan OS ke `Error::CommandFailed` dengan pesan yang jelas.
- PDF milik aplikasi tidak pernah dihapus oleh plugin.

### Format string `settings`

`guest-js/index.ts` (`buildSettings`) mengirim daftar yang dipisah koma, dan kedua platform harus mengartikannya sama:

| Token | Arti |
|---|---|
| `3`, `1-5` | halaman atau rentang halaman; boleh lebih dari satu. `5-1` mencetak dari belakang |
| `odd`, `even` | hanya halaman ganjil atau genap |
| `paper=A4` | `A2`, `A3`, `A4`, `A5`, `A6`, `letter`, `legal`, `tabloid`, `statement`, atau `auto` (bawaan printer) |
| `paper=80x200mm` | ukuran bebas dalam milimeter |
| `paper=<nama>` | nama kertas dari driver |
| `type=labels` | jenis kertas, berdasarkan nama |
| `simplex`, `duplex`, `duplexlong`, `duplexshort` | `duplex` sama dengan `duplexlong` |
| `noscale`, `shrink`, `fit`, `stretch` | lihat aturan layout; jika tidak ada, `shrink` |
| `scale=75` | persen dari ukuran asli, posisi seperti `noscale` |
| `offset-x=2`, `offset-y=-1.5` | geser isi ke kanan dan ke bawah, dalam milimeter |
| `nup=4` | halaman per lembar: 1, 2, 4, 6, 9, 16 |
| `norotate` | matikan rotasi otomatis |
| `portrait`, `landscape` | orientasi kertas |
| `color`, `monochrome` | mode warna |
| `collate`, `nocollate` | jika tidak ada, ikuti bawaan printer |
| `bin=2`, `bin=Tray 1` | baki, berdasarkan nomor atau nama |
| `center` | posisikan di tengah kertas |
| `quality=high` | `draft`, `normal`, `high` |
| `reverse` | urutan halaman dibalik |
| `title=Struk%201` | nama pekerjaan, dengan percent-encoding |
| `2x` | jumlah salinan |

Pemanggil Rust bisa mengirim string sendiri, termasuk dengan awalan `-print-settings`. Awalan itu tetap diterima, dan token yang tidak dikenal tetap diabaikan.

### Aturan layout

Semua hitungan memakai satuan fisik, lalu dikalikan DPI horizontal dan vertikal secara terpisah.

- `noscale`: ukuran asli, dimulai dari pojok kiri atas **kertas fisik**, bukan area cetak. Ini penting untuk label dan struk.
- `fit`: skala proporsional agar seluruh halaman masuk area cetak, lalu ditengahkan.
- `shrink`: seperti `fit`, tetapi tidak pernah memperbesar.
- `stretch`: penuhi area cetak tanpa menjaga proporsi.
- `nup`: halaman disusun dalam kisi di area cetak dan selalu dikecilkan agar muat. Seluruh kisi diputar bila itu membuat selnya searah dengan halaman.
- Rotasi otomatis: jika orientasi halaman berbeda dari kertas, putar 90 derajat. Halaman landscape di kertas portrait diputar 270 derajat searah jarum jam; sebaliknya 90 derajat. Halaman persegi (selisih sisi sampai 1 poin) tidak diputar.

### Perubahan perilaku yang disengaja

Catat semuanya di `CHANGELOG.md` pada Fase 3.

- Nama baki, jenis kertas, atau ukuran khusus yang tidak didukung menghasilkan error, bukan tercetak di tempat lain.
- Rentang yang tidak memuat satu pun halaman menghasilkan error, begitu juga rentang atau jumlah salinan yang salah tulis (`1-2-3`, `0x`).
- `fit` dan `shrink` mengacu pada area cetak, jadi hasilnya bisa sedikit lebih kecil dibanding SumatraPDF.
- Larangan cetak di dalam izin PDF kemungkinan tidak lagi ditegakkan di Windows, karena `Windows.Data.Pdf` tidak menyediakan informasinya.

## Fase 0: fondasi bersama (Mac)

- [x] Buat `src/desktopapp/print_settings.rs`, murni Rust tanpa panggilan OS:
  - [x] parser string `settings` menjadi struct bertipe
  - [x] pemilihan halaman dari rentang, ganjil/genap, dan jumlah halaman
  - [x] perhitungan layout: ukuran halaman + kertas + area cetak menjadi posisi, ukuran, dan rotasi
- [x] Unit test untuk ketiganya. Modul harus ikut terkompilasi di semua OS supaya testnya jalan di Mac dan Linux.
- [x] Pindahkan validasi input (id printer, id pekerjaan, tanda tangan PDF) dari `windows.rs` ke `src/desktopapp/input.rs`, supaya Fase 1 bisa memakainya tanpa menyentuh `windows.rs`.
- [x] Hapus field `executable` dari `Printer<R>` di `src/desktop.rs`. Untuk sementara `windows.rs` memanggil `init()` miliknya sendiri, sehingga SumatraPDF tetap bekerja sampai Fase 2 selesai.
- [x] Perluas macro `platform!` agar memilih `windows` atau `macos`. Setup plugin tidak lagi gagal di macOS; command-nya mengembalikan `UnsupportedPlatform` sampai Fase 1 selesai.
- [x] Buat kerangka `src/desktopapp/macos.rs` dengan signature yang sama seperti `windows.rs`.
- [x] Tambahkan `/docs` ke `exclude` di `Cargo.toml`.
- [x] Buat `.github/workflows/ci.yml` untuk pull request dan push ke `main`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` di `windows-latest`, `macos-latest`, dan `ubuntu-22.04`. Saat ini CI hanya jalan ketika rilis.

Selesai bila: CI hijau di ketiga OS dan perilaku cetak Windows belum berubah.

## Fase 1: backend macOS (Mac)

Pakai libcups lewat FFI, bukan mem-parsing keluaran `lp` atau `lpstat`, karena teksnya mengikuti bahasa sistem.

- `src/desktopapp/macos.rs`: perintah plugin dan pemetaan data
- `src/desktopapp/macos/cups.rs`: pembungkus libcups
- `src/desktopapp/macos/document.rs`: penyusunan PDF

`#[allow(dead_code)]` di `src/desktopapp/mod.rs` boleh dihapus setelah backend Windows juga memakai `print_settings`. Linux tetap membutuhkannya.

### Printer dan antrean

- [x] `get_printers`, `get_printer`, `get_printer_by_name`: request IPP `CUPS-Get-Printers` dan `Get-Printer-Attributes`. Hanya antrean yang terpasang, sama seperti Windows; printer jaringan yang sekadar ditemukan tidak ikut.
- [x] `get_default_printer`: `cupsGetDefault2`
- [x] `set_default_printer`: `cupsSetDefaultDest` lalu `cupsSetDests2`. Ini mengubah default milik pengguna, bukan default sistem.
- [x] `get_printer_capabilities`: nilai bawaan antrean dengan nama nilai seperti di Windows, ditambah daftar kertas, baki, dan jenis kertas yang didukung
- [x] `get_jobs`, `get_job`, `pause_job`, `resume_job`, `restart_job`, `remove_job`: request IPP. `Restart-Job` hanya berhasil selama CUPS masih menyimpan file pekerjaannya.

| Status pekerjaan CUPS | `job_status` |
|---|---|
| pending | 8 (Spooling) |
| held | 1 (Paused) |
| processing | 16 (Printing) |
| stopped | 512 (Blocked) |
| canceled | 256 (Deleted) |
| aborted | 2 (Error) |
| completed | 128 (Printed) |

| Status printer CUPS | `printer_status` |
|---|---|
| idle | 0 |
| processing | 1024 |
| stopped | 1 |
| alasan `media-jam`, `media-empty`, `offline` | ditambah 8, 16, 128 |

`print_processor`, `share_name`, dan `priority` printer selalu `None`. `name` adalah nama antrean CUPS, bukan nama yang tampil di dialog cetak.

### Mencetak

CUPS menerima PDF langsung, tetapi rentang, skala, dan rotasi tidak dijamin sama di semua driver. Karena itu plugin menyusun PDF baru dulu, satu halaman per lembar kertas:

- [x] Buka PDF dengan PDFKit. `CGContextDrawPDFPage` tidak dipakai karena tidak menggambar anotasi, sehingga isian formulir bisa hilang. PDF yang terkunci atau melarang cetak ditolak.
- [x] Ukuran kertas dan margin dari `cupsGetDestMedia*`. Ukuran standar yang tidak didukung printer memakai kertas bawaannya; nama kertas khusus yang tidak dikenal menghasilkan error.
- [x] Gambar halaman terpilih ke `CGPDFContext` memakai layout dari `print_settings.rs`. Hasilnya tetap vektor.
- [x] Kirim dengan `cupsCreateJob`, `cupsStartDocument`, `cupsWriteRequestData`, `cupsFinishDocument`, tanpa file sementara.
- [x] Salinan, collate, duplex, warna, dan media diserahkan ke CUPS, dengan `print-scaling=none`.
- [x] Baki dan jenis kertas dikirim lewat `media-col`. Bentuk `media=<kertas>,<baki>` diterima CUPS, tetapi bakinya tidak pernah sampai ke printer.

Untuk struk di gulungan, pakai `paper: 'auto'`. `guest-js` mengirim `paper=A4` jika tidak diisi, dan sebagian printer struk mengaku mendukung A4.

### Pengujian

- [x] Unit test, termasuk pemeriksaan piksel untuk `/Rotate`, crop box, orientasi, dan anotasi.
- [x] Uji dengan printer IPP virtual (`ippeveprinter -k -d <folder>` dan antrean `lpadmin -m everywhere`): layout, duplex, salinan, baki, jenis kertas, beberapa halaman per lembar, jeda, lanjut, ulang, hapus, dan pembacaan antrean saat pekerjaan dari aplikasi lain sedang berjalan.
- [ ] Uji fisik di printer struk: `noscale`, lebar kertas, barcode, dan QR terbaca.
- [ ] Uji aplikasi dengan App Sandbox. Aplikasi yang memakai sandbox butuh entitlement `com.apple.security.print`.
- [ ] Jalankan `examples/app` di macOS. Sejauh ini plugin diuji lewat API Rust, belum lewat JavaScript.

Hati-hati saat menguji `set_default_printer`: macOS menyimpan "printer terakhir dipakai" di preferensi pengguna, dan mengganti `HOME` tidak mengisolasinya.

Selesai bila: semua command bekerja di macOS dan `cargo test` serta `clippy` bersih.

## Fase 2: backend Windows (PC Windows)

- `src/desktopapp/windows.rs`: perintah plugin
- `src/desktopapp/windows/spooler.rs`: printer, antrean, dan data mentah lewat winspool
- `src/desktopapp/windows/device.rs`: kemampuan driver dan `DEVMODEW`
- `src/desktopapp/windows/document.rs`: render PDF dan pengiriman lewat GDI
- `src/desktopapp/windows/bluetooth.rs`: nama perangkat untuk port Bluetooth

Dua bagian: jalur cetak PDF, lalu daftar printer dan antrean.

Opsi cetak sudah di-parse dan dihitung oleh `print_settings.rs`. Backend Windows cukup memanggil `PrintSettings::parse`, `select_pages`, dan `place_pages`, lalu memakai hasilnya. Contoh pemakaiannya ada di `src/desktopapp/macos/document.rs`.

### Dependensi

Gunakan `windows` 0.62, versi yang sama dengan yang ditarik Tauri 2.13, supaya tidak terkompilasi dua kali. Versi ini butuh Rust 1.82, jadi naikkan `rust-version` di `Cargo.toml` dari 1.77.2. Fitur yang dibutuhkan:

```toml
[target.'cfg(windows)'.dependencies]
windows = { version = "0.62", features = [
  "Data_Pdf", "Foundation", "Graphics_Imaging", "Storage_Streams", "UI",
  "Win32_Foundation", "Win32_Graphics_Gdi", "Win32_Graphics_Printing",
  "Win32_Storage_Xps", "Win32_Security", "Win32_System_Registry",
  "Win32_System_Time", "Win32_System_WinRT",
] }
```

### Alur cetak

- [x] Jalankan seluruh proses di thread khusus dengan `RoInitialize(RO_INIT_MULTITHREADED)`. API Rust bisa dipanggil dari thread UI, dan menunggu operasi async WinRT di sana berisiko macet.
- [x] Nama printer: pakai yang diberikan, atau `GetDefaultPrinterW`. Validasi dengan `OpenPrinterW`; kode 1801 menjadi `Error::PrinterNotFound`.
- [x] Ambil `DEVMODEW` lewat `DocumentPropertiesW`, terapkan setting, lalu panggil lagi dengan `DM_IN_BUFFER | DM_OUT_BUFFER` agar driver memvalidasinya. Buffer harus sejajar (misalnya `Vec<u64>`) dan memuat `dmDriverExtra`.
  - Saat mengisi `dmPaperSize`, hapus bit `DM_PAPERLENGTH`, `DM_PAPERWIDTH`, dan `DM_FORMNAME`.
  - Nama baki dicari lewat `DeviceCapabilitiesW` dengan `DC_BINNAMES` dan `DC_BINS`.
  - Jika jumlah salinan melebihi `DC_COPIES`, kirim satu pekerjaan per salinan.
- [x] Muat PDF dari byte ke `InMemoryRandomAccessStream`, lalu `PdfDocument::LoadFromStreamAsync`. Dengan begitu `print_pdf_data` tidak lagi butuh file sementara.
- [x] `CreateDCW`, lalu baca `LOGPIXELSX/Y`, `PHYSICALWIDTH/HEIGHT`, `PHYSICALOFFSETX/Y`, dan `HORZRES/VERTRES`.
- [x] Render tiap halaman dengan `RenderWithOptionsToStreamAsync` pada ukuran piksel tujuan, latar putih, dan encoder BMP (PNG lambat untuk halaman besar). Baca hasilnya dengan `BitmapDecoder` sebagai BGRA8, dan pakai dimensi yang dilaporkan decoder.
- [x] Batasi render sekitar 40 juta piksel dan 8192 piksel per sisi. A4 pada 1200 DPI tanpa batas memakan lebih dari 500 MB; biarkan GDI yang memperbesar sisanya.
- [x] Render dulu, baru `StartPage`. Kirim lewat `StretchDIBits` per pita agar driver tidak menerima satu bitmap raksasa.
- [x] Panggil `AbortDoc` bila gagal di tengah, dan lepaskan semua handle lewat `Drop`.

Catatan: `PdfPage::Size` memakai satuan 1/96 inci dan sudah memperhitungkan `/Rotate`. Sudah dipastikan dengan test.

### Opsi ke `DEVMODEW`

| Opsi | Field |
|---|---|
| `paper=<lebar>x<tinggi>mm` | `dmPaperSize = DMPAPER_USER`, `dmPaperWidth`, `dmPaperLength` (sepersepuluh milimeter) |
| `paper=<nama>` | dicari lewat `DC_PAPERNAMES` dan `DC_PAPERS` |
| `type` | `dmMediaType`, dicari lewat `DC_MEDIATYPENAMES` dan `DC_MEDIATYPES` |
| `quality` | `dmPrintQuality`: `DMRES_DRAFT`, `DMRES_MEDIUM`, `DMRES_HIGH` |
| `collate` | `dmCollate` |
| `title` | `DOCINFOW.lpszDocName` |

- [x] Isi field baru `PrinterCapabilities` dari `DeviceCapabilitiesW`: `supports_color`, `supports_duplex`, `supported_papers` (`DC_PAPERNAMES` dan `DC_PAPERSIZE`), `supported_trays`, `supported_media_types`.

### Printer dan antrean tanpa PowerShell

Setiap panggilan sekarang menjalankan `powershell.exe`. Itu lambat, dan karena dijalankan tanpa `CREATE_NO_WINDOW`, jendela konsol bisa berkedip di aplikasi GUI. Ganti dengan API winspool:

- [x] `get_printers`, `get_printer_by_name`: `EnumPrintersW` dan `GetPrinterW`, level 2
- [x] `get_default_printer`, `set_default_printer`: `GetDefaultPrinterW`, `SetDefaultPrinterW`
- [x] `get_jobs`, `get_job`: `EnumJobsW` dan `GetJobW`, level 2
- [x] `pause_job`, `resume_job`, `restart_job`, `remove_job`: `SetJobW`
- [x] Bandingkan setiap field dengan hasil PowerShell sebelum menghapusnya, terutama `printer_status`, `job_status`, dan `submitted_time`. Hasilnya sama, dengan dua perbedaan yang disengaja: `computer_name` pekerjaan kini berisi nama komputer pengirim (dulu kosong), dan nama dokumen dengan huruf non-ASCII tidak lagi rusak.

### Pembersihan

- [x] Hapus `bin/sm`, `init()`, `renderer_error_message` beserta testnya, dan `create_temp_pdf` bila tidak terpakai.
- [x] Hapus bagian SumatraPDF dari `THIRD_PARTY_LICENSES.md`. Filenya tetap ada karena memuat lisensi `serialport`.
- [x] Jangan otomatis menghapus `%TEMP%\tauri-plugin-printer\sm.exe`. Aplikasi lain dengan versi plugin lama mungkin masih memakainya.

### Perilaku yang ditemukan saat pengujian

- Driver mengganti ukuran kertas khusus yang tidak didukung tanpa melapor, misalnya menjadi A4. Karena itu `device.rs` membandingkan ukurannya lagi setelah validasi driver.
- "Microsoft Print to PDF" tidak mendukung salinan (`DC_COPIES` = 1), jadi setiap salinan menjadi pekerjaan dan dialog simpan tersendiri.
- `EndDocPrinter` pada printer itu menunggu selama pekerjaannya dijeda.
- Belum diuji: `restart_job`, `set_default_printer`, dan PDF berkata sandi.

### Pengujian

- [x] Test otomatis: PDF kecil dirender, lalu ukuran dan pikselnya diperiksa.
- [x] Test ujung ke ujung, ditandai `#[ignore]`: cetak ke "Microsoft Print to PDF" dengan `DOCINFOW.lpszOutput` berisi path file, sehingga tidak muncul dialog simpan. Jalankan dengan `cargo test -- --ignored`.
- [ ] Bandingkan dengan versi 2.0.3 memakai PDF yang sama: A4 biasa, landscape, struk 80 mm, dan label.
- [ ] Uji fisik di printer struk: teks kecil, barcode, dan QR. Hasil render memakai anti-alias, dan driver hitam-putih bisa membuat tepinya kabur. Jika barcode sulit terbaca, tambahkan ambang hitam-putih untuk printer 1-bit.

Selesai bila: `git grep -i sumatra` hanya menemukan `README.md` (diperbarui di Fase 3), `CHANGELOG.md`, dan dokumen ini, dan CI Windows hijau.

## Printer POS

Struk dikirim sebagai perintah ESC/POS tanpa driver. `guest-js/receipt.ts` menyusun perintahnya, dan `src/desktopapp/pos.rs` mengirimkannya lewat antrean sistem, jaringan, port serial, atau Bluetooth Classic. Printer Bluetooth Classic yang sudah dipasangkan muncul sebagai port serial di kedua sistem operasi.

- [x] macOS: diuji dengan printer tiruan lewat jaringan, port serial tiruan, dan antrean CUPS. Byte yang diterima sama persis.
- [x] Antrean AirPrint ditolak dengan error, karena CUPS melaporkan sukses padahal printer menolak data mentah.
- [ ] Windows:
  - [x] Cetak lewat `{ type: 'system' }` (`src/desktopapp/windows/spooler.rs`). Byte yang diterima sama persis, diuji dengan "Microsoft Print to PDF" yang berdriver v4.
  - [x] Driver v4 memakai tipe data `XPS_PASS`. Dengan `RAW`, datanya tidak sampai.
  - [ ] Cetak ke port COM Bluetooth dan USB.
  - [x] `getPosPorts` menandai port Bluetooth sebagai `bluetooth` dengan nama perangkatnya, dari registry. Baru diuji dengan registry tiruan.
- [ ] Uji dengan printer Bluetooth sungguhan di Mac dan Windows.
- [ ] Bluetooth Low Energy dengan crate `btleplug`, sebagai varian baru `PosConnection`. Aplikasi macOS perlu `NSBluetoothAlwaysUsageDescription` di `Info.plist`.

## Fase 3: dokumentasi dan rilis

- [ ] `README.md`: tabel semua opsi `print_setting` dan field `getPrinterCapabilities`, platform yang didukung, hapus bagian Third-party software, jelaskan entitlement macOS dan perbedaan antarplatform.
- [ ] `package.json`: perbarui `description` dan `keywords`.
- [ ] `.npmignore`: hapus baris `bin`.
- [ ] `permissions/default.toml`: ganti "Windows default printer" menjadi "default printer".
- [ ] `CHANGELOG.md`: fitur baru dan daftar perubahan perilaku di atas.
- [ ] `publish.yml`: tambahkan verifikasi macOS sebagai syarat publish.
- [ ] Rilis sebagai `2.1.0` lewat `scripts/release.sh`.

## Memulai di PC Windows

Tunggu sampai Fase 0 ada di `main`, lalu:

```sh
git clone https://github.com/alfianlensundev/tauri-plugin-printer.git
cd tauri-plugin-printer
git switch -c feat/windows-native
cargo test
```

Yang dibutuhkan: Rust stable dengan target MSVC, serta Visual Studio Build Tools dengan "Desktop development with C++" dan Windows SDK.

Backend Windows harus diuji di Windows. Dari Mac, kode Windows hanya bisa diperiksa tipenya, tidak bisa dijalankan. Pakai ini di Fase 0 dan 1 untuk memastikan Windows tidak rusak:

```sh
cargo check --target x86_64-pc-windows-msvc
```
