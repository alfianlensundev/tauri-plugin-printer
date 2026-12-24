//! Renders a PDF with the operating system and sends it to a printer with GDI.

use std::{marker::PhantomData, thread};

use windows::{
    core::{Array, Error as WindowsError, Result as WindowsResult, HSTRING, PCWSTR},
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat, BitmapRotation,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::{
        Foundation::ERROR_WRONG_PASSWORD,
        Graphics::Gdi::{
            CreateDCW, DeleteDC, GetDeviceCaps, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
            BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, GET_DEVICE_CAPS_INDEX, HALFTONE,
            HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY,
            PHYSICALWIDTH, SRCCOPY, VERTRES,
        },
        Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW},
        System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    },
    UI::Color,
};

use super::{
    device::{self, DevMode},
    spooler::{failed, wide, Printer},
};
use crate::{
    desktopapp::print_settings::{
        place_pages, Area, Placement, PrintSettings, Rotation, Sheet, Size,
    },
    Error, Result,
};

/// `PdfPage::Size` counts in 1/96 inch.
const POINTS_PER_PDF_UNIT: f64 = 72.0 / 96.0;
/// A4 at 1200 DPI would need more than 500 MB, so larger pages are rendered at
/// a lower resolution and enlarged by GDI.
const MAX_PIXELS: f64 = 40_000_000.0;
const MAX_SIDE: f64 = 8192.0;
/// Drivers handle several small bitmaps better than a huge one.
const BAND_BYTES: usize = 4 * 1024 * 1024;
const BYTES_PER_PIXEL: usize = 4;

/// Prints on a thread of its own, because waiting for the operating system on
/// the thread of a window could block both forever. `output` is a file that
/// receives the result instead of the printer's port.
pub fn print(
    printer_name: Option<&str>,
    title: &str,
    pdf: &[u8],
    settings: &PrintSettings,
    output: Option<&str>,
) -> Result<()> {
    on_worker(|| {
        let printer = Printer::open_or_default(printer_name)?;
        let document = Document::open(pdf)?;
        let pages = settings.select_pages(document.page_count()?)?;
        let plan = device::plan(&printer, settings)?;
        let device = Device::open(&printer, &plan.mode)?;
        let sheet = device.sheet();
        for _ in 0..plan.jobs {
            let job = device.start_job(title, output)?;
            for numbers in pages.chunks(settings.pages_per_sheet.get()) {
                let pages = numbers
                    .iter()
                    .map(|number| document.page(*number))
                    .collect::<Result<Vec<_>>>()?;
                let sizes: Vec<_> = pages.iter().map(|(_, size)| *size).collect();
                let bitmaps = pages
                    .iter()
                    .zip(place_pages(&sizes, &sheet, settings)?)
                    .map(|((page, _), placement)| {
                        let area = device.pixels(placement.area);
                        Ok((area, render(page, area, placement)?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                job.print_sheet(&bitmaps)?;
            }
            job.finish()?;
        }
        Ok(())
    })
}

fn on_worker<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    thread::scope(|scope| {
        scope
            .spawn(|| {
                let _runtime = Runtime::start()?;
                work()
            })
            .join()
    })
    .unwrap_or_else(|_| Err(Error::CommandFailed("printing stopped unexpectedly".into())))
}

/// Keeps the Windows Runtime available to the thread that started it.
struct Runtime(PhantomData<*const ()>);

impl Runtime {
    fn start() -> Result<Self> {
        // SAFETY: matched by the call in `drop`, on the same thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|error| failed("the Windows Runtime could not be started", error))?;
        Ok(Self(PhantomData))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: `start` succeeded on this thread.
        unsafe { RoUninitialize() };
    }
}

struct Document(PdfDocument);

impl Document {
    fn open(pdf: &[u8]) -> Result<Self> {
        let load = || -> WindowsResult<PdfDocument> {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
            writer.WriteBytes(pdf)?;
            writer.StoreAsync()?.join()?;
            writer.DetachStream()?;
            PdfDocument::LoadFromStreamAsync(&stream)?.join()
        };
        load().map(Self).map_err(|error| {
            if error.code() == ERROR_WRONG_PASSWORD.to_hresult() {
                Error::CommandFailed("the PDF is protected with a password".into())
            } else {
                failed("the PDF could not be opened", error)
            }
        })
    }

    fn page_count(&self) -> Result<u32> {
        self.0
            .PageCount()
            .map_err(|error| failed("the PDF could not be read", error))
    }

    /// A page by its 1-based number, and its size with `/Rotate` applied.
    fn page(&self, number: u32) -> Result<(PdfPage, Size)> {
        let read = || -> WindowsResult<(PdfPage, Size)> {
            let page = self.0.GetPage(number - 1)?;
            let size = page.Size()?;
            Ok((
                page,
                Size {
                    width: f64::from(size.Width) * POINTS_PER_PDF_UNIT,
                    height: f64::from(size.Height) * POINTS_PER_PDF_UNIT,
                },
            ))
        };
        read().map_err(|error| failed(&format!("cannot read page {number}"), error))
    }
}

/// Position on the printable area, in device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PixelArea {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

/// Rows from top to bottom, four bytes per pixel: blue, green, red, unused.
struct Bitmap {
    pixels: Array<u8>,
    width: usize,
    height: usize,
}

/// Renders a page the way it lies on the sheet, rotation included.
fn render(page: &PdfPage, area: PixelArea, placement: Placement) -> Result<Bitmap> {
    let (width, height) = render_size(area.width.into(), area.height.into());
    let sideways = matches!(
        placement.rotation,
        Rotation::Clockwise90 | Rotation::Clockwise270
    );
    let render = || -> WindowsResult<Bitmap> {
        let options = PdfPageRenderOptions::new()?;
        // The page itself is rendered upright and turned afterwards.
        let (upright_width, upright_height) = if sideways {
            (height, width)
        } else {
            (width, height)
        };
        options.SetDestinationWidth(upright_width)?;
        options.SetDestinationHeight(upright_height)?;
        options.SetBackgroundColor(Color {
            A: 255,
            R: 255,
            G: 255,
            B: 255,
        })?;
        options.SetIsIgnoringHighContrast(true)?;
        // Compressing a large page as PNG, the default, takes much longer.
        options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?
            .join()?;

        let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
        // Windows may round the size, or scale it with the display.
        let (mut width, mut height) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
        if sideways {
            (width, height) = (height, width);
        }
        let transform = BitmapTransform::new()?;
        transform.SetRotation(match placement.rotation {
            Rotation::None => BitmapRotation::None,
            Rotation::Clockwise90 => BitmapRotation::Clockwise90Degrees,
            Rotation::Clockwise180 => BitmapRotation::Clockwise180Degrees,
            Rotation::Clockwise270 => BitmapRotation::Clockwise270Degrees,
        })?;
        let pixels = decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Ignore,
                &transform,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?
            .join()?
            .DetachPixelData()?;
        Ok(Bitmap {
            pixels,
            width: width as usize,
            height: height as usize,
        })
    };
    let bitmap = render().map_err(|error| failed("a page could not be rendered", error))?;
    if bitmap.width == 0 || bitmap.pixels.len() != bitmap.width * bitmap.height * BYTES_PER_PIXEL {
        return Err(Error::CommandFailed(
            "a page was rendered with an unexpected size".into(),
        ));
    }
    Ok(bitmap)
}

/// Reduces both sides alike until the bitmap has an acceptable size.
fn render_size(width: f64, height: f64) -> (u32, u32) {
    let scale = (MAX_SIDE / width)
        .min(MAX_SIDE / height)
        .min((MAX_PIXELS / (width * height)).sqrt())
        .min(1.0);
    let side = |length: f64| (length * scale).round().max(1.0) as u32;
    (side(width), side(height))
}

/// A printer as a drawing surface.
struct Device(HDC);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the context came from `CreateDCW` and is deleted only here.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

impl Device {
    fn open(printer: &Printer, mode: &DevMode) -> Result<Self> {
        // SAFETY: the name is null-terminated and the driver filled in the mode.
        let context = unsafe {
            CreateDCW(
                PCWSTR::null(),
                &wide(printer.name())?,
                PCWSTR::null(),
                Some(mode.as_ptr()),
            )
        };
        if context.is_invalid() {
            return Err(last_error("the printer driver could not be started"));
        }
        Ok(Self(context))
    }

    fn number(&self, index: GET_DEVICE_CAPS_INDEX) -> f64 {
        // SAFETY: the context is alive.
        unsafe { GetDeviceCaps(Some(self.0), index) }.into()
    }

    /// Orientation is already part of what the driver reports.
    fn sheet(&self) -> Sheet {
        let x = |index| self.number(index) * 72.0 / self.number(LOGPIXELSX);
        let y = |index| self.number(index) * 72.0 / self.number(LOGPIXELSY);
        Sheet {
            size: Size {
                width: x(PHYSICALWIDTH),
                height: y(PHYSICALHEIGHT),
            },
            printable: Area {
                x: x(PHYSICALOFFSETX),
                y: y(PHYSICALOFFSETY),
                width: x(HORZRES),
                height: y(VERTRES),
            },
        }
    }

    /// GDI counts from the corner of the printable area, not of the paper.
    fn pixels(&self, area: Area) -> PixelArea {
        let x = |points: f64| points * self.number(LOGPIXELSX) / 72.0;
        let y = |points: f64| points * self.number(LOGPIXELSY) / 72.0;
        PixelArea {
            left: (x(area.x) - self.number(PHYSICALOFFSETX)).round() as i32,
            top: (y(area.y) - self.number(PHYSICALOFFSETY)).round() as i32,
            width: x(area.width).round().max(1.0) as i32,
            height: y(area.height).round().max(1.0) as i32,
        }
    }

    fn start_job(&self, title: &str, output: Option<&str>) -> Result<Job<'_>> {
        let title = wide(title)?;
        let output = output.map(wide).transpose()?;
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(title.as_ptr()),
            lpszOutput: output
                .as_ref()
                .map_or(PCWSTR::null(), |path: &HSTRING| PCWSTR(path.as_ptr())),
            ..DOCINFOW::default()
        };
        // SAFETY: the context is alive, and `info` and its strings outlive the
        // call.
        if unsafe { StartDocW(self.0, &info) } <= 0 {
            return Err(last_error("the print job was not started"));
        }
        Ok(Job {
            device: self,
            finished: false,
        })
    }

    fn draw(&self, area: PixelArea, bitmap: &Bitmap) -> Result<()> {
        // SAFETY: the context is alive. Windows wants a new brush origin after
        // choosing this mode.
        unsafe {
            SetStretchBltMode(self.0, HALFTONE);
            let _ = SetBrushOrgEx(self.0, 0, 0, None);
        }
        let paper_height = self.number(VERTRES) as i32;
        for band in bands(area, bitmap) {
            // The call reports failure for a band that is not on the paper.
            if band.top + band.height <= 0 || band.top >= paper_height {
                continue;
            }
            let start = band.first_row * bitmap.width * BYTES_PER_PIXEL;
            let pixels = &bitmap.pixels[start..][..band.rows * bitmap.width * BYTES_PER_PIXEL];
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: bitmap.width as i32,
                    // Negative, because the first row is the top one.
                    biHeight: -(band.rows as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..BITMAPINFOHEADER::default()
                },
                ..BITMAPINFO::default()
            };
            // SAFETY: `info` describes exactly the bytes in `pixels`.
            let copied = unsafe {
                StretchDIBits(
                    self.0,
                    area.left,
                    band.top,
                    area.width,
                    band.height,
                    0,
                    0,
                    bitmap.width as i32,
                    band.rows as i32,
                    Some(pixels.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            };
            if copied == 0 {
                return Err(last_error("a page could not be sent to the printer"));
            }
        }
        Ok(())
    }
}

/// Part of a bitmap, and where its rows go on the printable area.
#[derive(Debug, PartialEq)]
struct Band {
    first_row: usize,
    rows: usize,
    top: i32,
    height: i32,
}

/// Cuts a bitmap into bands that meet without gaps, even when it is enlarged.
fn bands(area: PixelArea, bitmap: &Bitmap) -> Vec<Band> {
    let rows = (BAND_BYTES / (bitmap.width * BYTES_PER_PIXEL)).max(1);
    let position =
        |row: usize| area.top + (row as i64 * i64::from(area.height) / bitmap.height as i64) as i32;
    (0..bitmap.height)
        .step_by(rows)
        .map(|first_row| {
            let end = (first_row + rows).min(bitmap.height);
            Band {
                first_row,
                rows: end - first_row,
                top: position(first_row),
                height: position(end) - position(first_row),
            }
        })
        .filter(|band| band.height > 0)
        .collect()
}

/// A started print job, which is discarded unless it is finished.
struct Job<'a> {
    device: &'a Device,
    finished: bool,
}

impl Job<'_> {
    fn print_sheet(&self, bitmaps: &[(PixelArea, Bitmap)]) -> Result<()> {
        // SAFETY: the context is alive and has a started document.
        if unsafe { StartPage(self.device.0) } <= 0 {
            return Err(last_error("a page could not be started"));
        }
        for (area, bitmap) in bitmaps {
            self.device.draw(*area, bitmap)?;
        }
        // SAFETY: as above, with a started page.
        if unsafe { EndPage(self.device.0) } <= 0 {
            return Err(last_error("a page could not be sent to the printer"));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        // SAFETY: the context is alive and has a started document.
        if unsafe { EndDoc(self.device.0) } <= 0 {
            return Err(last_error("the print job was not completed"));
        }
        self.finished = true;
        Ok(())
    }
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // SAFETY: the context is alive and has a started document.
            unsafe { AbortDoc(self.device.0) };
        }
    }
}

fn last_error(what: &str) -> Error {
    failed(what, WindowsError::from_thread())
}

#[cfg(test)]
mod tests {
    use std::{env, fs, path::PathBuf, process};

    use super::*;

    const PDF_PRINTER: &str = "Microsoft Print to PDF";
    /// Red in the top-left and blue in the bottom-left corner of a page of
    /// 100 x 200 points, as seen by a reader that ignores `/Rotate`.
    const CORNERS: &str = "1 0 0 rg 0 180 20 20 re f 0 0 1 rg 0 0 20 20 re f";
    const PORTRAIT: &str = "/MediaBox [0 0 100 200]";

    fn sample(pages: &[(&str, &str)]) -> Vec<u8> {
        let kids: Vec<_> = (0..pages.len())
            .map(|index| format!("{} 0 R", 3 + index * 2))
            .collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!(
                "<< /Type /Pages /Count {} /Kids [{}] >>",
                pages.len(),
                kids.join(" ")
            ),
        ];
        for (index, (attributes, content)) in pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents {} 0 R {attributes} >>",
                4 + index * 2
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
        }
        let mut pdf = "%PDF-1.7\n".to_owned();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let start = pdf.len();
        pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets {
            pdf += &format!("{offset:010} 00000 n \n");
        }
        pdf += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
            objects.len() + 1
        );
        pdf.into_bytes()
    }

    fn color(bitmap: &Bitmap, x: usize, y: usize) -> &'static str {
        assert!(x < bitmap.width && y < bitmap.height);
        let offset = (y * bitmap.width + x) * BYTES_PER_PIXEL;
        match bitmap.pixels[offset..offset + 3] {
            [255, 255, 255] => "white",
            [b, g, r] if r > 200 && g < 60 && b < 60 => "red",
            [b, g, r] if b > 200 && r < 60 && g < 60 => "blue",
            _ => "other",
        }
    }

    /// Colors near the corners: top left, top right, bottom left, bottom right.
    fn corners(bitmap: &Bitmap) -> [&'static str; 4] {
        let (right, bottom) = (bitmap.width - 6, bitmap.height - 6);
        [(5, 5), (right, 5), (5, bottom), (right, bottom)].map(|(x, y)| color(bitmap, x, y))
    }

    fn render_first(pdf: &[u8], width: i32, height: i32, rotation: Rotation) -> Bitmap {
        let (page, _) = Document::open(pdf).unwrap().page(1).unwrap();
        let area = PixelArea {
            left: 0,
            top: 0,
            width,
            height,
        };
        let placement = Placement {
            area: Area {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            rotation,
        };
        render(&page, area, placement).unwrap()
    }

    #[test]
    fn renders_and_turns_a_page() {
        on_worker(|| {
            let pdf = sample(&[(PORTRAIT, CORNERS)]);
            for (rotation, expected) in [
                (Rotation::None, ["red", "white", "blue", "white"]),
                (Rotation::Clockwise90, ["blue", "red", "white", "white"]),
                (Rotation::Clockwise180, ["white", "blue", "white", "red"]),
                (Rotation::Clockwise270, ["white", "white", "red", "blue"]),
            ] {
                let sideways = matches!(expected, ["blue", ..] | [_, _, "red", _]);
                let (width, height) = if sideways { (400, 200) } else { (200, 400) };
                let bitmap = render_first(&pdf, width, height, rotation);
                assert_eq!((bitmap.width, bitmap.height), (width as _, height as _));
                assert_eq!(corners(&bitmap), expected, "{rotation:?}");
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn renders_without_keeping_proportions() {
        on_worker(|| {
            let bitmap = render_first(&sample(&[(PORTRAIT, CORNERS)]), 300, 200, Rotation::None);
            assert_eq!((bitmap.width, bitmap.height), (300, 200));
            assert_eq!(corners(&bitmap), ["red", "white", "blue", "white"]);
            // The square is a fifth of the width and a tenth of the height.
            assert_eq!(color(&bitmap, 56, 5), "red");
            assert_eq!(color(&bitmap, 64, 5), "white");
            assert_eq!(color(&bitmap, 5, 24), "white");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reads_the_visible_size_in_points() {
        on_worker(|| {
            let pdf = sample(&[
                (PORTRAIT, CORNERS),
                ("/MediaBox [0 0 100 200] /Rotate 90", CORNERS),
                ("/MediaBox [0 0 300 300] /CropBox [50 50 150 250]", ""),
            ]);
            let document = Document::open(&pdf)?;
            assert_eq!(document.page_count()?, 3);
            for (number, width, height) in [(1, 100.0, 200.0), (2, 200.0, 100.0), (3, 100.0, 200.0)]
            {
                let size = document.page(number)?.1;
                assert!((size.width - width).abs() < 0.01, "page {number}: {size:?}");
                assert!(
                    (size.height - height).abs() < 0.01,
                    "page {number}: {size:?}"
                );
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reports_a_damaged_document() {
        let error = on_worker(|| Document::open(b"%PDF-1.7 nothing else").map(|_| ())).unwrap_err();
        assert!(error.to_string().contains("the PDF could not be opened"));
    }

    #[test]
    fn limits_the_size_of_a_bitmap() {
        assert_eq!(render_size(4960.0, 7016.0), (4960, 7016));
        let (width, height) = render_size(9921.0, 14031.0);
        assert!(f64::from(width) * f64::from(height) <= MAX_PIXELS * 1.001);
        assert!((f64::from(width) / f64::from(height) - 9921.0 / 14031.0).abs() < 0.001);
        assert_eq!(render_size(640.0, 16384.0), (320, 8192));
        assert_eq!(render_size(0.2, 0.2), (1, 1));
    }

    #[test]
    fn bands_cover_an_enlarged_bitmap_without_gaps() {
        let bitmap = Bitmap {
            pixels: Array::new(),
            width: 4000,
            height: 1001,
        };
        let area = PixelArea {
            left: 0,
            top: -7,
            width: 9000,
            height: 2503,
        };
        let bands = bands(area, &bitmap);
        assert!(bands.len() > 1);
        let (mut row, mut top) = (0, -7);
        for band in &bands {
            assert_eq!((band.first_row, band.top), (row, top));
            row += band.rows;
            top += band.height;
        }
        assert_eq!((row, top), (1001, 2496));
    }

    /// Prints to a file and returns its pages, rendered at 72 DPI.
    fn printed(name: &str, pdf: &[u8], settings: &str) -> Result<Vec<Bitmap>> {
        let path: PathBuf = env::temp_dir().join(format!("tpp-{}-{name}.pdf", process::id()));
        let _ = fs::remove_file(&path);
        let settings = PrintSettings::parse(settings)?;
        print(Some(PDF_PRINTER), name, pdf, &settings, path.to_str())?;
        // The spooler writes the file after the job was handed over.
        let mut result = Vec::new();
        for _ in 0..100 {
            thread::sleep(std::time::Duration::from_millis(100));
            result = fs::read(&path).unwrap_or_default();
            if result.trim_ascii_end().ends_with(b"%%EOF") {
                break;
            }
        }
        let _ = fs::remove_file(&path);
        let _runtime = Runtime::start()?;
        let document = Document::open(&result)?;
        (1..=document.page_count()?)
            .map(|number| {
                let (page, size) = document.page(number)?;
                let area = PixelArea {
                    left: 0,
                    top: 0,
                    width: size.width.round() as i32,
                    height: size.height.round() as i32,
                };
                let placement = Placement {
                    area: Area {
                        x: 0.0,
                        y: 0.0,
                        width: 1.0,
                        height: 1.0,
                    },
                    rotation: Rotation::None,
                };
                render(&page, area, placement)
            })
            .collect()
    }

    fn close(actual: usize, expected: usize) -> bool {
        actual.abs_diff(expected) <= 1
    }

    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn prints_with_the_requested_layout() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let pdf = sample(&[(PORTRAIT, CORNERS)]);

        // Original size, from the corner of the sheet.
        let pages = printed("noscale", &pdf, "paper=A4,portrait,noscale").unwrap();
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert!(close(page.width, 595) && close(page.height, 842));
        assert_eq!(color(page, 10, 10), "red");
        assert_eq!(color(page, 24, 10), "white");
        assert_eq!(color(page, 10, 190), "blue");
        assert_eq!(color(page, 10, 204), "white");

        // One inch to the right and half an inch down.
        let pages = printed(
            "offset",
            &pdf,
            "paper=A4,noscale,offset-x=25.4,offset-y=12.7",
        )
        .unwrap();
        assert_eq!(color(&pages[0], 10, 10), "white");
        assert_eq!(color(&pages[0], 82, 46), "red");

        // 842 / 200 = 4.21, so the page is 421 points wide and centered.
        let pages = printed("fit", &pdf, "paper=A4,portrait,fit").unwrap();
        assert_eq!(color(&pages[0], 80, 20), "white");
        assert_eq!(color(&pages[0], 95, 20), "red");
        assert_eq!(color(&pages[0], 95, 820), "blue");

        let pages = printed("stretch", &pdf, "paper=A4,portrait,stretch").unwrap();
        assert_eq!(corners(&pages[0]), ["red", "white", "blue", "white"]);
        assert_eq!(color(&pages[0], 110, 10), "red");

        let pages = printed("letter", &pdf, "paper=letter,fit").unwrap();
        assert!(close(pages[0].width, 612) && close(pages[0].height, 792));
    }

    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn prints_selected_and_turned_pages() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let wide = "/MediaBox [0 0 200 100]";
        let wide_corners = "1 0 0 rg 0 80 20 20 re f 0 0 1 rg 0 0 20 20 re f";
        let pdf = sample(&[(PORTRAIT, CORNERS), (wide, wide_corners), (PORTRAIT, "")]);

        // A wide page on upright paper is turned counterclockwise.
        let pages = printed("turned", &pdf, "paper=A4,portrait,2,stretch").unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(corners(&pages[0]), ["white", "white", "red", "blue"]);

        let pages = printed("landscape", &pdf, "paper=A4,landscape,2,stretch").unwrap();
        assert!(close(pages[0].width, 842) && close(pages[0].height, 595));
        assert_eq!(corners(&pages[0]), ["red", "white", "blue", "white"]);

        let pages = printed("reverse", &pdf, "paper=A4,noscale,reverse,1,3").unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(color(&pages[0], 10, 10), "white");
        assert_eq!(color(&pages[1], 10, 10), "red");

        let pages = printed("nup", &pdf, "paper=A4,portrait,nup=4,stretch,norotate").unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(color(&pages[0], 10, 10), "red");
        assert_eq!(color(&pages[0], 305, 10), "red");
        assert_eq!(color(&pages[0], 10, 430), "white");
    }

    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn refuses_what_the_printer_does_not_have() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let pdf = sample(&[(PORTRAIT, CORNERS)]);
        for settings in [
            "bin=Tray 99",
            "type=gold",
            "paper=Unknown",
            "paper=80x200mm",
            "9-12",
        ] {
            let error = printed("refused", &pdf, settings).err();
            assert!(
                matches!(error, Some(Error::InvalidInput(_))),
                "{settings}: {error:?}"
            );
        }
        let missing = print(
            Some("No such printer"),
            "x",
            &pdf,
            &PrintSettings::default(),
            None,
        );
        assert!(matches!(missing, Err(Error::PrinterNotFound(_))));
    }
}
