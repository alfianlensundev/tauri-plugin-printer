# Changelog

## 2.1.0 (unreleased)

### Added

- macOS support, with the same JavaScript and Rust API.
- Receipt printers: `Receipt` builds ESC/POS commands, `printRaw` sends them over Bluetooth Classic, the network, a serial port, or an installed printer, and `getPosPorts` lists the ports. This needs the new `printer:pos-printing` permission.
- `renderReceipt` draws HTML or structured data as an image for a receipt.
- Print settings: custom paper sizes, paper names of the driver, `media_type`, `quality`, `pages_per_sheet`, `reverse`, `auto_rotate`, `offset`, `job_name`, and a percentage as `scale`.
- `getPrinterCapabilities` reports color and duplex support, and the supported papers, trays, and media types.

### Changed

- Windows prints with the operating system instead of the bundled SumatraPDF, and no longer starts PowerShell. The crate no longer contains a 13 MB program.
- The crate needs Rust 1.82 or later.
- A tray, media type, custom size, or paper name that the printer does not support is an error, instead of printing somewhere else.
- A page range without any page of the document is an error, and so is a malformed range or number of copies, such as `1-2-3` or `0x`.
- `fit` and `shrink` use the printable area, so the result can be slightly smaller than before.
- PDFs that forbid printing are no longer detected on Windows, because the system does not report the restriction.
- On Windows, copies that the driver cannot make itself become separate print jobs.
- `computer_name` of a print job contains the computer that sent it. It was empty on Windows before.

### Fixed

- Console windows can no longer flash while an application reads printers or queues on Windows.
- Document names with characters outside ASCII are read correctly on Windows.
- Printing large files no longer freezes the window while they are encoded.

## 2.0.0

### Breaking changes

- Migrated the Rust plugin and permissions to Tauri v2.
- Removed the Tauri v1 JavaScript API. Use `getPrinters`, `getPrinter`, `printData`, `printFile`, `getJobs`, `getJob`, `restartJob`, `pauseJob`, `resumeJob`, and `removeJob`.
- Windows is now reported as the only supported platform instead of returning placeholder macOS data.
- Printing and mutating the spooler require explicit Tauri capability permissions.

### Added

- Default-printer discovery and mutation.
- Printer capability discovery.
- PDF path and in-memory PDF printing.
- HTML, QR code, barcode, image, text, and table rendering.
- Typed print jobs with composite status support.
- Page range, paper, duplex, scaling, orientation, color, copies, collate, tray, centering, and odd/even settings.
- Structured errors, safe temporary files, renderer exit-code handling, and non-blocking Tauri commands.

### Fixed

- Removed panics and unchecked `unwrap` calls from printer operations.
- Prevented PowerShell injection through printer names and job ids.
- Prevented deletion of application-owned source PDFs.
- Corrected the Windows job status name for code `512` to `Blocked`.
