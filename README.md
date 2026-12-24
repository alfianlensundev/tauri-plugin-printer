# Tauri Plugin Printer v2

Printer discovery, PDF/HTML printing, printer configuration, and print-queue management for Tauri v2 on Windows and macOS.

> Version 2 is a clean Tauri v2 API. The old v1 functions (`printers`, `print`, `print_file`, `jobs`, and the snake_case job actions) are intentionally not exported.

## Features

- List printers and read one printer by its stable base64 id.
- Read or change the default printer.
- Read the printer configuration, and the papers, trays, and media types it supports.
- Print an existing PDF path or in-memory PDF bytes.
- Render structured text, images, tables, QR codes, barcodes, or arbitrary HTML to PDF and print it.
- Send ESC/POS receipts to Bluetooth, network, serial, USB, and installed POS printers.
- List, inspect, pause, resume, restart, and remove spooler jobs.
- Validate printer ids, job ids, PDF signatures, and command failures without panics.
- Tauri v2 permissions separated into read, print, queue-management, and default-printer-management groups.

## Supported platforms

| Platform | PDF rendering | Printers and queues |
|---|---|---|
| Windows 10 or later | `Windows.Data.Pdf` and GDI | Windows print spooler |
| macOS | PDFKit | CUPS |

Everything comes with the operating system, so the plugin bundles no programs. See [Platform differences](#platform-differences) for what to expect when an application runs on both.

Linux is not supported: the plugin fails to start there. In an application that also targets Linux, register it only on the other platforms:

```rust
let builder = tauri::Builder::default();
#[cfg(any(windows, target_os = "macos"))]
let builder = builder.plugin(tauri_plugin_printer::init());
```

## Install

Keep the Rust crate and JavaScript package on the same major and minor version. The crate needs Rust 1.82 or later.

```sh
cargo add tauri-plugin-printer@2.1.0
pnpm add tauri-plugin-printer@2.1.0
```

Register the plugin:

```rust
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_printer::init())
        .run(tauri::generate_context!())
        .expect("error while running Tauri application");
}
```

## Permissions

Read-only commands are included in `printer:default`. Printing and mutations must be enabled explicitly in a capability:

```json
{
  "$schema": "../gen/schemas/desktop-schema.json",
  "identifier": "main",
  "windows": ["main"],
  "permissions": [
    "core:default",
    "printer:default",
    "printer:printing",
    "printer:pos-printing",
    "printer:job-management",
    "printer:default-printer-management"
  ]
}
```

Only grant the groups that the application actually uses. `printer:pos-printing` lets the webview send any data to printers, serial ports, and network hosts, so do not grant it to windows that load untrusted content.

## Printer discovery and configuration

```ts
import {
  getPrinters,
  getPrinter,
  getDefaultPrinter,
  getPrinterCapabilities,
  setDefaultPrinter,
} from 'tauri-plugin-printer'

const printers = await getPrinters()
const printer = await getPrinter(printers[0].id)
const currentDefault = await getDefaultPrinter()
const capabilities = await getPrinterCapabilities(printer.id)

await setDefaultPrinter(printer.id)
// A name can be used explicitly too:
await setDefaultPrinter({ name: 'Office Printer' })
```

`getPrinterCapabilities` returns:

| Field | Meaning |
|---|---|
| `printer_name` | Name of the printer |
| `color`, `collate` | Whether the printer does this by default |
| `duplexing_mode` | Default: `OneSided`, `TwoSidedLongEdge`, or `TwoSidedShortEdge` |
| `paper_size` | Default paper, such as `A4` or `Letter` |
| `supports_color`, `supports_duplex` | What the printer can do |
| `supported_papers` | `{ name, width, height }`, in millimeters. Pass `name` as `paper` |
| `supported_trays` | `{ name, label }`. Pass `name` as `tray` |
| `supported_media_types` | `{ name, label }`. Pass `name` as `media_type` |

Any field except `printer_name` can be `null` if the printer does not report it. Show `label` to the user if there is one, and `name` otherwise.

`get_printers`, `get_printer`, and `print_html` remain available because those names were already part of the in-progress v2 branch. They are not v1 compatibility aliases.

## Print a PDF

Printer selection is optional. If neither `id` nor `name` is supplied, the default printer is used.

```ts
import { printFile } from 'tauri-plugin-printer'

await printFile({
  id: printer.id,
  path: 'C:\\documents\\invoice.pdf',
  print_setting: {
    paper: 'A4',
    orientation: 'portrait',
    method: 'simplex',
    scale: 'fit',
    color_type: 'monochrome',
    repeat: 1,
    range: { from: 1, to: 2 },
  },
})

const response = await fetch('/invoice.pdf')
await printFile({
  file: await response.arrayBuffer(),
  name: 'Office Printer',
})
```

The plugin never deletes a PDF path supplied by the application, and it creates no temporary files.

### Print settings

`printFile`, `printData`, and `printHtml` accept these options in `print_setting`. All are optional.

| Option | Values | Default |
|---|---|---|
| `paper` | `'A2'` to `'A6'`, `'letter'`, `'legal'`, `'tabloid'`, `'statement'`, `'auto'`, `{ width, height }` in millimeters, or a name from `supported_papers` | `'A4'` |
| `orientation` | `'portrait'`, `'landscape'` | `'portrait'` |
| `scale` | `'noscale'`, `'shrink'`, `'fit'`, `'stretch'`, or a percentage such as `75` | `'noscale'` |
| `center` | Centers the page on the paper, with `'noscale'` or a percentage | `false` |
| `offset` | `{ x, y }` in millimeters, to the right and down | none |
| `auto_rotate` | Turns pages whose orientation differs from the paper | `true` |
| `pages_per_sheet` | `1`, `2`, `4`, `6`, `9`, `16` | `1` |
| `range` | `{ from, to }`, or text such as `'1,3,5-7'`. `'5-1'` prints backwards | all pages |
| `page_subset` | `'odd'`, `'even'` | all pages |
| `reverse` | Prints the last page first | `false` |
| `repeat` | Number of copies | `1` |
| `collate` | `true`, `false` | set by the printer |
| `method` | `'simplex'`, `'duplex'` (same as `'duplexlong'`), `'duplexlong'`, `'duplexshort'` | `'simplex'` |
| `color_type` | `'color'`, `'monochrome'` | `'color'` |
| `quality` | `'draft'`, `'normal'`, `'high'` | set by the printer |
| `tray` | A number, or a name from `supported_trays` | set by the printer |
| `media_type` | A name from `supported_media_types` | set by the printer |
| `job_name` | Name in the print queue | file name |

How a page is scaled:

- `'noscale'` keeps the original size and starts at the corner of the paper. This suits labels and receipts, but anything in the margin that the printer cannot reach is cut off.
- `'shrink'` makes pages smaller if they do not fit the printable area. This suits most documents.
- `'fit'` also enlarges small pages, and `'stretch'` fills the printable area without keeping proportions.

What happens if the printer cannot do something:

- A tray, media type, custom size, or paper name that the printer does not have is an error, and so is a range without any page. Nothing is printed.
- A standard size such as `'A4'` falls back to the paper configured in the printer.
- Duplex and color are ignored.

Use `paper: 'auto'` for receipts and labels, so that the roll configured in the printer is used:

```ts
await printFile({
  name: 'Label Printer',
  path: 'C:\\documents\\label.pdf',
  print_setting: { paper: 'auto', scale: 'noscale', offset: { x: 2, y: -1.5 } },
})
```

## Print HTML or structured receipt data

```ts
import { printData, printHtml } from 'tauri-plugin-printer'

await printData(
  [
    { type: 'text', value: 'Receipt #1042', style: { fontSize: '20px', fontWeight: '700' } },
    { type: 'qrCode', value: 'https://example.com/orders/1042', width: 96, height: 96 },
    {
      type: 'table',
      tableHeader: ['Item', 'Total'],
      tableBody: [['Coffee', '$4.00'], ['Cake', '$6.00']],
      tableFooter: ['Grand total', '$10.00'],
    },
  ],
  { id: printer.id, page_size: { width: 300, height: 500 } },
)

await printHtml('<h1>Shipping label</h1><p>Order #1042</p>', {
  name: 'Label Printer',
  page_size: { width: 400, height: 600 },
})
```

Set `preview: true` to open a preview Webview instead of submitting a print job. Preview-window creation may require the corresponding Tauri core webview permission in the application.

## Receipt (POS) printers

`Receipt` builds ESC/POS commands, and `printRaw` sends them without a driver. This is faster and sharper than PDF, and can cut the paper and open the cash drawer.

```ts
import { Receipt, printRaw } from 'tauri-plugin-printer'

const receipt = new Receipt({ columns: 32 }) // 58 mm paper; use 48 or 42 for 80 mm
  .text('WARUNG KOPI', { align: 'center', bold: true, size: 2 })
  .divider()
  .row(['Kopi susu', '2', '36.000'])
  .row(['Total', 'Rp36.000'], { bold: true })
  .qrCode('https://example.com/orders/1042', { align: 'center' })
  .barcode('ORDER-1042', { align: 'center' })
  .feed(2)
  .cut()
  .openDrawer()

await printRaw({ connection: { type: 'network', host: '192.168.1.50' }, data: receipt })
```

| Printer | `connection` |
|---|---|
| Bluetooth Classic | `{ type: 'bluetooth', port: '/dev/cu.MPT-II' }`, or `'COM5'` on Windows |
| Ethernet or Wi-Fi | `{ type: 'network', host: '192.168.1.50', port: 9100 }` |
| Serial, or USB that acts as a serial port | `{ type: 'serial', port: 'COM3', baud_rate: 9600 }` |
| Installed in the operating system, including USB | `{ type: 'system', name: 'Receipt Printer' }` |

Pair a Bluetooth printer in the system settings first. Then let the user pick it:

```ts
import { getPosPorts } from 'tauri-plugin-printer'

const ports = await getPosPorts() // [{ name: 'MPT-II', connection: { type: 'bluetooth', … } }]
await printRaw({ connection: ports[0].connection, data: receipt })
```

- The list also contains ports of other devices, such as headsets.
- Printers that only support Bluetooth Low Energy are not supported yet.
- On Windows, `getPosPorts` recognizes paired Bluetooth devices by their registry entries. If one is listed as `serial` anyway, it works the same.
- On macOS, a printer installed through AirPrint rejects raw data. Use its network address, or install it with its own driver.
- If `printRaw` fails, part of the receipt may have printed. Ask before printing it again.

To design a receipt in HTML, print it as an image:

```ts
import { renderReceipt } from 'tauri-plugin-printer'

const receipt = new Receipt({ columns: 48 })
const canvas = await renderReceipt('<h1>Receipt</h1><p>Order #1042</p>', receipt.dots)
await printRaw({ connection, data: receipt.image(canvas, { dither: false }).cut() })
```

`printRaw` also accepts a `Uint8Array`, for example with ZPL or CPCL for label printers.

## Print queue

```ts
import { getJobs, getJob, pauseJob, resumeJob, restartJob, removeJob } from 'tauri-plugin-printer'

const allJobs = await getJobs()
const printerJobs = await getJobs(printer.id)
const selected = await getJob(printerJobs[0].id)

await pauseJob(selected.id)
await resumeJob(selected.id)
await restartJob(selected.id)
await removeJob(selected.id)
```

Calling a job action without an id applies it to every currently visible print job. With an id, a failed action rejects the promise. Without one, the result has `success: false`. Changing the jobs of other users may need administrator rights.

## Platform differences

| | Windows | macOS |
|---|---|---|
| Printer `name` | Name shown by the system | CUPS queue name, which can differ from the name in the print dialog |
| `print_processor`, `share_name`, `priority` of a printer | Available | Always `null` |
| Names of papers, trays, and media types | Chosen by the driver | IPP keywords, such as `iso_a4_210x297mm` |
| PDF pages | Sent to the printer as images | Stay vector graphics |
| PDF that forbids printing | Not detected, because Windows does not report the restriction | Rejected |
| Copies that the driver cannot make itself | One print job per copy | Handled by CUPS |
| `restartJob` | While the job is in the queue | While CUPS keeps the file of the job |

- Read names of papers, trays, and media types with `getPrinterCapabilities` instead of writing them into the application.
- PDFs that need a password to open are rejected on both platforms.
- Printer and job status use the Windows codes on both platforms.
- "Microsoft Print to PDF" asks where to save the file, once per copy.
- A macOS application that uses App Sandbox needs the `com.apple.security.print` entitlement. The plugin has not been tested in a sandbox yet.

## Why PDF, and when not to use it

PDF is the best general-purpose route for invoices, labels, reports, and documents because it preserves layout and delegates device-specific work to the printer driver.

For high-volume thermal/POS printers, ESC/POS, ZPL, or CPCL is faster and produces sharper device-native text and barcodes. See [Receipt (POS) printers](#receipt-pos-printers).

## License

Plugin source code is MIT licensed. See [LICENSE](LICENSE), and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for a dependency under different terms.
