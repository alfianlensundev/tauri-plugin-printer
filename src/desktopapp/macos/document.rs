//! Rewrites a PDF so that every page is exactly one sheet of paper.
//!
//! Page selection, scaling, and rotation happen here instead of in CUPS filters,
//! because those differ between drivers. Pages stay vector graphics.

use objc2::{rc::autoreleasepool, AnyThread};
use objc2_core_foundation::{CFMutableData, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGContext, CGDataConsumer, CGPDFContextBeginPage, CGPDFContextClose, CGPDFContextCreate,
    CGPDFContextEndPage,
};
use objc2_foundation::NSData;
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument, PDFPage};

use super::cups::Media;
use crate::{
    desktopapp::print_settings::{
        place_pages, Area, Orientation, Placement, PrintSettings, Sheet, Size,
    },
    Error, Result,
};

pub fn prepare(pdf: &[u8], settings: &PrintSettings, media: &Media) -> Result<Vec<u8>> {
    autoreleasepool(|_| {
        let data = NSData::with_bytes(pdf);
        // SAFETY: plain initializer; the document stays on this thread.
        let document = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
            .ok_or_else(|| Error::CommandFailed("the PDF could not be opened".into()))?;
        // SAFETY: simple property reads.
        let (locked, printable, page_count) = unsafe {
            (
                document.isLocked(),
                document.allowsPrinting(),
                document.pageCount(),
            )
        };
        if locked {
            return Err(Error::CommandFailed(
                "the PDF is protected with a password".into(),
            ));
        }
        if !printable {
            return Err(Error::CommandFailed(
                "the PDF does not allow printing".into(),
            ));
        }
        let pages = settings.select_pages(u32::try_from(page_count).unwrap_or(u32::MAX))?;

        let landscape = settings.orientation == Some(Orientation::Landscape);
        let sheet = oriented_sheet(media, landscape);
        let output = CFMutableData::new(None, 0).ok_or_else(cannot_write)?;
        let consumer = CGDataConsumer::with_cf_data(Some(&output)).ok_or_else(cannot_write)?;
        let media_box = rect(media.size);
        // SAFETY: `media_box` outlives the call, which copies it.
        let context = unsafe { CGPDFContextCreate(Some(&consumer), &media_box, None) }
            .ok_or_else(cannot_write)?;

        for numbers in pages.chunks(settings.pages_per_sheet.get()) {
            // Large documents would otherwise keep every page in memory.
            autoreleasepool(|_| {
                let pages = numbers
                    .iter()
                    .map(|number| {
                        // SAFETY: `select_pages` only returns existing pages.
                        unsafe { document.pageAtIndex(*number as usize - 1) }.ok_or_else(|| {
                            Error::CommandFailed(format!("cannot read page {number}"))
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let sizes: Vec<_> = pages.iter().map(|page| visible_size(page)).collect();
                let placements = place_pages(&sizes, &sheet, settings)?;

                // SAFETY: the context is alive, and the page is always ended.
                unsafe { CGPDFContextBeginPage(Some(&context), None) };
                for ((page, size), placement) in pages.iter().zip(sizes).zip(placements) {
                    let placement = if landscape {
                        placement.turned_counterclockwise(media.size.height)
                    } else {
                        placement
                    };
                    draw(page, &context, size, transform(size, placement, media.size));
                }
                CGPDFContextEndPage(Some(&context));
                Ok::<_, Error>(())
            })?;
        }
        CGPDFContextClose(Some(&context));
        Ok(output.to_vec())
    })
}

fn draw(page: &PDFPage, context: &CGContext, visible: Size, transform: CGAffineTransform) {
    // SAFETY: the page and the context are alive, and the graphics state is
    // restored again.
    unsafe {
        // Some annotations, such as buttons and notes, are for the screen only.
        for annotation in page.annotations() {
            if !annotation.shouldPrint() {
                annotation.setShouldDisplay(false);
            }
        }
        CGContext::save_g_state(Some(context));
        CGContext::concat_ctm(Some(context), transform);
        CGContext::clip_to_rect(Some(context), rect(visible));
        page.drawWithBox_toContext(PDFDisplayBox::CropBox, context);
        CGContext::restore_g_state(Some(context));
    }
}

/// Size of the page as a reader shows it, with `/Rotate` applied.
fn visible_size(page: &PDFPage) -> Size {
    // SAFETY: simple property reads.
    let (bounds, rotation) = unsafe {
        (
            page.boundsForBox(PDFDisplayBox::CropBox),
            page.rotation().rem_euclid(180),
        )
    };
    let (width, height) = (bounds.size.width, bounds.size.height);
    if rotation == 90 {
        Size {
            width: height,
            height: width,
        }
    } else {
        Size { width, height }
    }
}

/// The sheet as the page layout sees it. A landscape sheet is the physical one
/// turned clockwise, so its right edge is the top edge of the paper feed.
fn oriented_sheet(media: &Media, landscape: bool) -> Sheet {
    let Media {
        size, printable, ..
    } = media;
    if !landscape {
        return Sheet {
            size: *size,
            printable: *printable,
        };
    }
    Sheet {
        size: Size {
            width: size.height,
            height: size.width,
        },
        printable: Area {
            x: size.height - printable.y - printable.height,
            y: printable.x,
            width: printable.height,
            height: printable.width,
        },
    }
}

/// Maps the visible page (origin bottom left, y up) onto the physical sheet.
fn transform(visible: Size, placement: Placement, physical: Size) -> CGAffineTransform {
    let Placement { area, rotation } = placement;
    let left = area.x;
    let bottom = physical.height - area.y - area.height;
    let (right, top) = (left + area.width, bottom + area.height);
    let (page_width, page_height) = (visible.width, visible.height);
    let (a, b, c, d, tx, ty) = match rotation.degrees() {
        90 => (
            0.0,
            -area.height / page_width,
            area.width / page_height,
            0.0,
            left,
            top,
        ),
        180 => (
            -area.width / page_width,
            0.0,
            0.0,
            -area.height / page_height,
            right,
            top,
        ),
        270 => (
            0.0,
            area.height / page_width,
            -area.width / page_height,
            0.0,
            right,
            bottom,
        ),
        _ => (
            area.width / page_width,
            0.0,
            0.0,
            area.height / page_height,
            left,
            bottom,
        ),
    };
    CGAffineTransform { a, b, c, d, tx, ty }
}

fn rect(size: Size) -> CGRect {
    CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: size.width,
            height: size.height,
        },
    }
}

fn cannot_write() -> Error {
    Error::CommandFailed("the print document could not be created".into())
}

#[cfg(test)]
mod tests {
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGImageAlphaInfo, CGPDFDocument, CGPDFPage,
    };

    use super::*;
    use crate::desktopapp::print_settings::Rotation;

    /// A page with a red square in its top-left and a blue one in its
    /// bottom-left corner, as seen by a reader that ignores `/Rotate`.
    fn sample(pages: &[(&str, &str)]) -> Vec<u8> {
        let mut objects = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned()];
        let kids: Vec<_> = (0..pages.len())
            .map(|index| format!("{} 0 R", 3 + index * 2))
            .collect();
        objects.push(format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        ));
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
        assemble(&objects, "")
    }

    fn assemble(objects: &[String], trailer: &str) -> Vec<u8> {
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
            "trailer\n<< /Size {} /Root 1 0 R {trailer} >>\nstartxref\n{start}\n%%EOF\n",
            objects.len() + 1
        );
        pdf.into_bytes()
    }

    const CORNERS: &str = "1 0 0 rg 0 180 20 20 re f 0 0 1 rg 0 0 20 20 re f";
    const PORTRAIT: &str = "/MediaBox [0 0 100 200]";

    fn media(width: f64, height: f64) -> Media {
        Media {
            name: "test".into(),
            dimensions: (0, 0),
            size: Size { width, height },
            printable: Area {
                x: 10.0,
                y: 20.0,
                width: width - 20.0,
                height: height - 40.0,
            },
        }
    }

    struct Rendered {
        pixels: Vec<u8>,
        width: usize,
        height: usize,
    }

    impl Rendered {
        /// Color at a position measured from the top-left corner.
        fn at(&self, x: usize, y: usize) -> &'static str {
            assert!(x < self.width && y < self.height);
            let offset = (y * self.width + x) * 4;
            match self.pixels[offset..offset + 3] {
                [255, 255, 255] => "white",
                [r, g, b] if r > 200 && g < 60 && b < 60 => "red",
                [r, g, b] if b > 200 && r < 60 && g < 60 => "blue",
                [r, g, b] if g > 200 && r < 60 && b < 60 => "green",
                _ => "other",
            }
        }
    }

    /// Renders one page of the prepared document at 72 DPI.
    fn render(pdf: &[u8], number: usize) -> Rendered {
        let data = CFMutableData::new(None, 0).unwrap();
        unsafe { CFMutableData::append_bytes(Some(&data), pdf.as_ptr(), pdf.len() as isize) };
        let provider = objc2_core_graphics::CGDataProvider::with_cf_data(Some(&data)).unwrap();
        let document = CGPDFDocument::with_provider(Some(&provider)).unwrap();
        let page = CGPDFDocument::page(Some(&document), number).unwrap();
        let size = CGPDFPage::box_rect(Some(&page), objc2_core_graphics::CGPDFBox::MediaBox).size;
        let (width, height) = (size.width.round() as usize, size.height.round() as usize);
        let mut pixels = vec![255_u8; width * height * 4];
        let space = CGColorSpace::new_device_rgb().unwrap();
        let context = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
        }
        .unwrap();
        CGContext::draw_pdf_page(Some(&context), Some(&page));
        drop(context);
        Rendered {
            pixels,
            width,
            height,
        }
    }

    fn page_count(pdf: &[u8]) -> usize {
        let data = NSData::with_bytes(pdf);
        unsafe {
            PDFDocument::initWithData(PDFDocument::alloc(), &data)
                .unwrap()
                .pageCount()
        }
    }

    fn prepared(pdf: &[u8], settings: &str, media: &Media) -> Vec<u8> {
        prepare(pdf, &PrintSettings::parse(settings).unwrap(), media).unwrap()
    }

    #[test]
    fn unscaled_page_lands_in_the_physical_corner() {
        let output = prepared(
            &sample(&[(PORTRAIT, CORNERS)]),
            "noscale",
            &media(300., 400.),
        );
        let page = render(&output, 1);
        assert_eq!((page.width, page.height), (300, 400));
        assert_eq!(page.at(5, 5), "red");
        assert_eq!(page.at(25, 5), "white");
        assert_eq!(page.at(5, 195), "blue");
        assert_eq!(page.at(5, 205), "white");
    }

    #[test]
    fn fit_scales_into_the_printable_area() {
        // Printable area: 200 x 400 at (10, 20), so the page is doubled.
        let output = prepared(&sample(&[(PORTRAIT, CORNERS)]), "fit", &media(220., 440.));
        let page = render(&output, 1);
        assert_eq!(page.at(12, 22), "red");
        assert_eq!(page.at(47, 57), "red");
        assert_eq!(page.at(52, 22), "white");
        assert_eq!(page.at(12, 417), "blue");
        assert_eq!(page.at(5, 22), "white");
    }

    #[test]
    fn respects_the_rotate_entry() {
        // Rotated clockwise, the top-left corner moves to the top right.
        let pdf = sample(&[("/MediaBox [0 0 100 200] /Rotate 90", CORNERS)]);
        // The page is now 200 x 100, the same orientation as the sheet.
        let page = render(&prepared(&pdf, "noscale", &media(400., 300.)), 1);
        assert_eq!(page.at(195, 5), "red");
        assert_eq!(page.at(5, 5), "blue");
        assert_eq!(page.at(5, 95), "white");
    }

    #[test]
    fn respects_an_offset_crop_box() {
        let pdf = sample(&[(
            "/MediaBox [0 0 500 500] /CropBox [50 60 150 260]",
            "0 1 0 rg 0 0 500 500 re f 1 0 0 rg 50 240 20 20 re f 0 0 1 rg 50 60 20 20 re f",
        )]);
        let page = render(&prepared(&pdf, "noscale", &media(300., 400.)), 1);
        assert_eq!(page.at(5, 5), "red");
        assert_eq!(page.at(5, 195), "blue");
        assert_eq!(page.at(95, 100), "green");
        // Nothing outside the crop box may show.
        assert_eq!(page.at(105, 100), "white");
        assert_eq!(page.at(50, 205), "white");
    }

    #[test]
    fn turns_landscape_pages_counterclockwise_on_portrait_paper() {
        let pdf = sample(&[(
            "/MediaBox [0 0 200 100]",
            "1 0 0 rg 0 80 20 20 re f 0 0 1 rg 0 0 20 20 re f",
        )]);
        let page = render(&prepared(&pdf, "noscale", &media(300., 400.)), 1);
        // Top left moves to bottom left, bottom left to bottom right.
        assert_eq!(page.at(5, 195), "red");
        assert_eq!(page.at(95, 195), "blue");
        assert_eq!(page.at(5, 5), "white");
    }

    #[test]
    fn landscape_orientation_uses_the_long_edge_as_width() {
        let pdf = sample(&[(
            "/MediaBox [0 0 200 100]",
            "1 0 0 rg 0 80 20 20 re f 0 0 1 rg 0 0 20 20 re f",
        )]);
        let page = render(&prepared(&pdf, "noscale,landscape", &media(300., 400.)), 1);
        // The paper feed stays portrait, and the top-left corner of the
        // landscape sheet is the bottom-left corner of the paper.
        assert_eq!((page.width, page.height), (300, 400));
        assert_eq!(page.at(5, 395), "red");
        assert_eq!(page.at(95, 395), "blue");
    }

    #[test]
    fn landscape_sheet_keeps_the_physical_margins() {
        let media = Media {
            printable: Area {
                x: 1.0,
                y: 2.0,
                width: 300.0 - 1.0 - 3.0,
                height: 400.0 - 2.0 - 4.0,
            },
            ..media(300., 400.)
        };
        let sheet = oriented_sheet(&media, true);
        assert_eq!(
            sheet.printable,
            Area {
                x: 4.0,
                y: 1.0,
                width: 394.0,
                height: 296.0,
            }
        );
        // Stretching over the sheet must cover exactly the physical area.
        let page = Size {
            width: 200.0,
            height: 100.0,
        };
        let placement = Placement {
            area: sheet.printable,
            rotation: Rotation::None,
        }
        .turned_counterclockwise(media.size.height);
        let matrix = transform(page, placement, media.size);
        let map = |x: f64, y: f64| {
            (
                matrix.a * x + matrix.c * y + matrix.tx,
                matrix.b * x + matrix.d * y + matrix.ty,
            )
        };
        // Bottom left of the page to bottom right of the printable area, and
        // top right to top left. PDF coordinates start at the bottom.
        assert_eq!(map(0.0, 0.0), (297.0, 4.0));
        let (x, y) = map(200.0, 100.0);
        assert!((x - 1.0).abs() < 1e-9 && (y - 398.0).abs() < 1e-9);
    }

    #[test]
    fn selects_and_orders_pages() {
        let pdf = sample(&[
            (PORTRAIT, "1 0 0 rg 0 0 100 200 re f"),
            (PORTRAIT, "0 1 0 rg 0 0 100 200 re f"),
            (PORTRAIT, "0 0 1 rg 0 0 100 200 re f"),
        ]);
        let output = prepared(&pdf, "3-2,noscale", &media(300., 400.));
        assert_eq!(page_count(&output), 2);
        assert_eq!(render(&output, 1).at(50, 50), "blue");
        assert_eq!(render(&output, 2).at(50, 50), "green");
    }

    #[test]
    fn puts_several_pages_on_one_sheet() {
        let pdf = sample(&[
            (PORTRAIT, "1 0 0 rg 0 0 100 200 re f"),
            (PORTRAIT, "0 1 0 rg 0 0 100 200 re f"),
            (PORTRAIT, "0 0 1 rg 0 0 100 200 re f"),
        ]);
        // Printable area: 200 x 400 at (10, 20).
        let output = prepared(&pdf, "nup=4", &media(220., 440.));
        assert_eq!(page_count(&output), 1);
        let page = render(&output, 1);
        assert_eq!(page.at(60, 120), "red");
        assert_eq!(page.at(160, 120), "green");
        assert_eq!(page.at(60, 320), "blue");
        assert_eq!(page.at(160, 320), "white");

        let output = prepared(&pdf, "nup=2,noscale", &media(320., 440.));
        assert_eq!(page_count(&output), 2);
        let page = render(&output, 1);
        // Turned clockwise by the reader, red is left and green right.
        assert_eq!(page.at(160, 320), "red");
        assert_eq!(page.at(160, 120), "green");
    }

    #[test]
    fn offset_moves_the_page() {
        let output = prepared(
            &sample(&[(PORTRAIT, CORNERS)]),
            "scale=50,offset-x=25.4,offset-y=12.7",
            &media(300., 400.),
        );
        let page = render(&output, 1);
        assert_eq!(page.at(75, 39), "red");
        assert_eq!(page.at(69, 39), "white");
        assert_eq!(page.at(75, 48), "white");
    }

    #[test]
    fn draws_only_printable_annotations() {
        let annotation = |flags: u32, x: u32| {
            format!(
                "<< /Type /Annot /Subtype /Stamp /F {flags} /Rect [{x} 0 {} 20] /AP << /N 5 0 R >> >>",
                x + 20
            )
        };
        let appearance = "1 0 0 rg 0 0 20 20 re f";
        let pdf = assemble(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
                format!(
                    "<< /Type /Page /Parent 2 0 R {PORTRAIT} /Contents 4 0 R /Annots [{} {}] >>",
                    annotation(4, 0),
                    annotation(0, 50)
                ),
                "<< /Length 0 >>\nstream\n\nendstream".into(),
                format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length {} >>\nstream\n{appearance}\nendstream",
                    appearance.len()
                ),
            ],
            "",
        );
        let page = render(&prepared(&pdf, "noscale", &media(300., 400.)), 1);
        assert_eq!(page.at(10, 190), "red");
        assert_eq!(page.at(60, 190), "white");
    }

    #[test]
    fn rejects_broken_documents_and_empty_selections() {
        let settings = PrintSettings::parse("").unwrap();
        assert!(prepare(b"%PDF-1.7 broken", &settings, &media(300., 400.)).is_err());

        let settings = PrintSettings::parse("5").unwrap();
        let pdf = sample(&[(PORTRAIT, CORNERS)]);
        assert!(prepare(&pdf, &settings, &media(300., 400.)).is_err());
    }
}
