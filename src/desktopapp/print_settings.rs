//! Platform-independent interpretation of the print settings string.
//!
//! Nothing in this module calls the operating system, so every backend shares
//! the same behavior and the tests run on any host.

use crate::{Error, Result};

/// Page sides closer than this (in points) count as equal, so that rounding in
/// a square label never triggers a rotation.
const SQUARE_TOLERANCE: f64 = 1.0;

/// Print settings parsed from the comma-separated string built by `guest-js`.
///
/// `None` means the setting was not given and the printer default applies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrintSettings {
    pub ranges: Vec<PageRange>,
    pub subset: Option<PageSubset>,
    pub paper: Option<Paper>,
    pub duplex: Option<Duplex>,
    pub scale: Scale,
    pub orientation: Option<Orientation>,
    pub color: Option<ColorMode>,
    pub collate: Option<bool>,
    /// Tray number or name, exactly as the caller wrote it.
    pub tray: Option<String>,
    pub center: bool,
    pub copies: Copies,
}

/// Inclusive, 1-based page range. `from > to` prints in descending order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRange {
    pub from: u32,
    pub to: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSubset {
    Odd,
    Even,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paper {
    A2,
    A3,
    A4,
    A5,
    A6,
    Letter,
    Legal,
    Tabloid,
    Statement,
    /// A name or number that only the printer driver can resolve.
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duplex {
    Simplex,
    LongEdge,
    ShortEdge,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scale {
    None,
    #[default]
    Shrink,
    Fit,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Color,
    Monochrome,
}

/// Number of copies, always between 1 and `i16::MAX` (the Windows limit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Copies(u16);

impl Copies {
    pub fn get(self) -> u16 {
        self.0
    }
}

impl Default for Copies {
    fn default() -> Self {
        Self(1)
    }
}

impl PrintSettings {
    /// Parses the settings string. Unknown tokens are ignored and the last of
    /// several conflicting tokens wins. Malformed page ranges and copy counts
    /// are errors, because ignoring them would print the wrong pages.
    pub fn parse(settings: &str) -> Result<Self> {
        let settings = settings.trim();
        let settings = settings.strip_prefix("-print-settings").unwrap_or(settings);

        let mut parsed = Self::default();
        for token in settings.split(',').map(str::trim) {
            parsed.apply(token)?;
        }
        Ok(parsed)
    }

    fn apply(&mut self, token: &str) -> Result<()> {
        if let Some((key, value)) = token.split_once('=') {
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "paper" => self.paper = parse_paper(value),
                "bin" => self.tray = (!value.is_empty()).then(|| value.to_owned()),
                _ => {}
            }
            return Ok(());
        }

        let token = token.to_ascii_lowercase();
        match token.as_str() {
            "odd" => self.subset = Some(PageSubset::Odd),
            "even" => self.subset = Some(PageSubset::Even),
            "simplex" => self.duplex = Some(Duplex::Simplex),
            "duplex" | "duplexlong" => self.duplex = Some(Duplex::LongEdge),
            "duplexshort" => self.duplex = Some(Duplex::ShortEdge),
            "noscale" => self.scale = Scale::None,
            "shrink" => self.scale = Scale::Shrink,
            "fit" => self.scale = Scale::Fit,
            "stretch" => self.scale = Scale::Stretch,
            "portrait" => self.orientation = Some(Orientation::Portrait),
            "landscape" => self.orientation = Some(Orientation::Landscape),
            "color" => self.color = Some(ColorMode::Color),
            "monochrome" => self.color = Some(ColorMode::Monochrome),
            "collate" => self.collate = Some(true),
            "nocollate" => self.collate = Some(false),
            "center" => self.center = true,
            _ => {
                if let Some(count) = token.strip_suffix('x').filter(|count| is_digits(count)) {
                    self.copies = parse_copies(count)?;
                } else if token.contains(|character: char| character.is_ascii_digit())
                    && token
                        .chars()
                        .all(|character| character.is_ascii_digit() || character == '-')
                {
                    self.ranges.push(parse_range(&token)?);
                }
            }
        }
        Ok(())
    }

    /// Returns the 1-based pages to print, in order. Pages beyond the end of
    /// the document are skipped; selecting nothing at all is an error.
    pub fn select_pages(&self, page_count: u32) -> Result<Vec<u32>> {
        let everything = [PageRange {
            from: 1,
            to: u32::MAX,
        }];
        let ranges = if self.ranges.is_empty() {
            &everything[..]
        } else {
            &self.ranges[..]
        };

        let mut pages = Vec::new();
        for range in ranges {
            // Clamp first, so that a range like 1-4000000000 stays cheap.
            let ascending = range.from.min(range.to)..=range.from.max(range.to).min(page_count);
            let wanted = ascending.filter(|page| match self.subset {
                Some(PageSubset::Odd) => page % 2 == 1,
                Some(PageSubset::Even) => page % 2 == 0,
                None => true,
            });
            if range.from <= range.to {
                pages.extend(wanted);
            } else {
                pages.extend(wanted.rev());
            }
        }

        if pages.is_empty() {
            return Err(Error::InvalidInput(format!(
                "the print settings select no page of this {page_count}-page document"
            )));
        }
        Ok(pages)
    }
}

/// Width and height in points (1/72 inch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// Rectangle in points, relative to the top-left corner of the physical sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The paper as it is fed, with orientation already applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    pub size: Size,
    pub printable: Area,
}

/// Clockwise rotation applied to the page before it is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    None,
    Clockwise90,
    Clockwise270,
}

/// Where a page goes. `area` is what the page covers after `rotation`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub area: Area,
    pub rotation: Rotation,
}

/// Places a page on a sheet. `page` is the visible page size, with the
/// document's own `/Rotate` entry already applied.
pub fn place_page(page: Size, sheet: &Sheet, scale: Scale, center: bool) -> Result<Placement> {
    require_positive(page.width, page.height, "PDF page")?;
    require_positive(sheet.size.width, sheet.size.height, "paper")?;
    let printable = sheet.printable;
    require_positive(printable.width, printable.height, "printable area")?;

    let rotation = match (is_landscape(page), is_landscape(sheet.size)) {
        (Some(true), Some(false)) => Rotation::Clockwise270,
        (Some(false), Some(true)) => Rotation::Clockwise90,
        _ => Rotation::None,
    };
    let page = match rotation {
        Rotation::None => page,
        Rotation::Clockwise90 | Rotation::Clockwise270 => Size {
            width: page.height,
            height: page.width,
        },
    };

    let fit = (printable.width / page.width).min(printable.height / page.height);
    let area = match scale {
        // Unscaled pages start at the corner of the physical sheet, not of the
        // printable area, so labels and receipts land where they were designed.
        Scale::None if center => centered(
            page,
            1.0,
            Area {
                x: 0.0,
                y: 0.0,
                width: sheet.size.width,
                height: sheet.size.height,
            },
        ),
        Scale::None => Area {
            x: 0.0,
            y: 0.0,
            width: page.width,
            height: page.height,
        },
        Scale::Shrink => centered(page, fit.min(1.0), printable),
        Scale::Fit => centered(page, fit, printable),
        Scale::Stretch => printable,
    };
    Ok(Placement { area, rotation })
}

fn centered(page: Size, zoom: f64, within: Area) -> Area {
    let width = page.width * zoom;
    let height = page.height * zoom;
    Area {
        x: within.x + (within.width - width) / 2.0,
        y: within.y + (within.height - height) / 2.0,
        width,
        height,
    }
}

/// Returns `None` for a square.
fn is_landscape(size: Size) -> Option<bool> {
    let difference = size.width - size.height;
    (difference.abs() > SQUARE_TOLERANCE).then_some(difference > 0.0)
}

fn require_positive(width: f64, height: f64, label: &str) -> Result<()> {
    let valid = |value: f64| value.is_finite() && value > 0.0;
    if valid(width) && valid(height) {
        Ok(())
    } else {
        Err(Error::InvalidInput(format!(
            "{label} has an invalid size: {width} x {height}"
        )))
    }
}

fn parse_paper(value: &str) -> Option<Paper> {
    Some(match value.to_ascii_lowercase().as_str() {
        "" | "auto" => return None,
        "a2" => Paper::A2,
        "a3" => Paper::A3,
        "a4" => Paper::A4,
        "a5" => Paper::A5,
        "a6" => Paper::A6,
        "letter" => Paper::Letter,
        "legal" => Paper::Legal,
        "tabloid" => Paper::Tabloid,
        "statement" => Paper::Statement,
        _ => Paper::Named(value.to_owned()),
    })
}

fn parse_copies(count: &str) -> Result<Copies> {
    count
        .parse::<u16>()
        .ok()
        .filter(|count| (1..=i16::MAX as u16).contains(count))
        .map(Copies)
        .ok_or_else(|| Error::InvalidInput(format!("invalid number of copies: {count}")))
}

fn parse_range(token: &str) -> Result<PageRange> {
    let (from, to) = token.split_once('-').unwrap_or((token, token));
    match (parse_page(from), parse_page(to)) {
        (Some(from), Some(to)) => Ok(PageRange { from, to }),
        _ => Err(Error::InvalidInput(format!("invalid page range: {token}"))),
    }
}

fn parse_page(value: &str) -> Option<u32> {
    value.parse().ok().filter(|page| *page > 0)
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: Size = Size {
        width: 595.0,
        height: 842.0,
    };

    fn parse(settings: &str) -> PrintSettings {
        PrintSettings::parse(settings).unwrap()
    }

    fn pages(settings: &str, count: u32) -> Vec<u32> {
        parse(settings).select_pages(count).unwrap()
    }

    /// Sheet with a 10-point margin on the left/right and 20 on the top/bottom.
    fn sheet(width: f64, height: f64) -> Sheet {
        Sheet {
            size: Size { width, height },
            printable: Area {
                x: 10.0,
                y: 20.0,
                width: width - 20.0,
                height: height - 40.0,
            },
        }
    }

    fn place(page: Size, sheet: &Sheet, scale: Scale) -> Placement {
        place_page(page, sheet, scale, false).unwrap()
    }

    fn assert_area(actual: Area, x: f64, y: f64, width: f64, height: f64) {
        let expected = [x, y, width, height];
        let actual = [actual.x, actual.y, actual.width, actual.height];
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| (actual - expected).abs() < 1e-6),
            "expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn parses_the_string_sent_by_guest_js() {
        // The default of `buildSettings` in guest-js/index.ts.
        let defaults = parse("paper=A4,simplex,noscale,portrait,color,1x");
        assert_eq!(
            defaults,
            PrintSettings {
                paper: Some(Paper::A4),
                duplex: Some(Duplex::Simplex),
                scale: Scale::None,
                orientation: Some(Orientation::Portrait),
                color: Some(ColorMode::Color),
                ..PrintSettings::default()
            }
        );

        let everything = parse(
            "1-3,even,paper=letter,duplexshort,fit,landscape,monochrome,nocollate,bin=Tray 1,center,12x",
        );
        assert_eq!(everything.ranges, [PageRange { from: 1, to: 3 }]);
        assert_eq!(everything.subset, Some(PageSubset::Even));
        assert_eq!(everything.paper, Some(Paper::Letter));
        assert_eq!(everything.duplex, Some(Duplex::ShortEdge));
        assert_eq!(everything.scale, Scale::Fit);
        assert_eq!(everything.orientation, Some(Orientation::Landscape));
        assert_eq!(everything.color, Some(ColorMode::Monochrome));
        assert_eq!(everything.collate, Some(false));
        assert_eq!(everything.tray.as_deref(), Some("Tray 1"));
        assert!(everything.center);
        assert_eq!(everything.copies.get(), 12);
    }

    #[test]
    fn empty_settings_use_defaults() {
        assert_eq!(parse(""), PrintSettings::default());
        assert_eq!(parse("  -print-settings  "), PrintSettings::default());
        assert_eq!(PrintSettings::default().scale, Scale::Shrink);
        assert_eq!(PrintSettings::default().copies.get(), 1);
    }

    #[test]
    fn accepts_prefix_spacing_and_case() {
        let settings = parse(" -print-settings FIT , Paper=a5, 2X ");
        assert_eq!(settings.scale, Scale::Fit);
        assert_eq!(settings.paper, Some(Paper::A5));
        assert_eq!(settings.copies.get(), 2);
    }

    #[test]
    fn ignores_unknown_tokens() {
        assert_eq!(
            parse("something,x,-,key=value,1.5x"),
            PrintSettings::default()
        );
    }

    #[test]
    fn treats_auto_paper_and_blank_values_as_printer_default() {
        assert_eq!(parse("paper=auto").paper, None);
        assert_eq!(parse("paper=").paper, None);
        assert_eq!(parse("bin=").tray, None);
        assert_eq!(
            parse("paper=80 x 297 mm").paper,
            Some(Paper::Named("80 x 297 mm".into()))
        );
    }

    #[test]
    fn rejects_malformed_ranges_and_copies() {
        for settings in ["0", "0-2", "1-2-3", "-3", "3-", "99999999999"] {
            assert!(PrintSettings::parse(settings).is_err(), "{settings}");
        }
        for settings in ["0x", "32768x", "99999999999x"] {
            assert!(PrintSettings::parse(settings).is_err(), "{settings}");
        }
        assert_eq!(parse("32767x").copies.get(), 32767);
    }

    #[test]
    fn selects_pages_in_requested_order() {
        assert_eq!(pages("", 3), [1, 2, 3]);
        assert_eq!(pages("4,1-2,1", 5), [4, 1, 2, 1]);
        assert_eq!(pages("4-2", 5), [4, 3, 2]);
        assert_eq!(pages("odd", 5), [1, 3, 5]);
        assert_eq!(pages("2-5,even", 5), [2, 4]);
        assert_eq!(pages("5-2,even", 5), [4, 2]);
    }

    #[test]
    fn skips_pages_past_the_end() {
        assert_eq!(pages("2-4294967295", 3), [2, 3]);
        assert_eq!(pages("4294967295-2", 3), [3, 2]);
        assert_eq!(pages("1,9", 3), [1]);
    }

    #[test]
    fn rejects_an_empty_selection() {
        assert!(parse("9").select_pages(3).is_err());
        assert!(parse("even").select_pages(1).is_err());
        assert!(parse("").select_pages(0).is_err());
    }

    #[test]
    fn unscaled_page_starts_at_the_physical_corner() {
        let receipt = Size {
            width: 200.0,
            height: 400.0,
        };
        let placement = place(receipt, &sheet(595.0, 842.0), Scale::None);
        assert_eq!(placement.rotation, Rotation::None);
        assert_area(placement.area, 0.0, 0.0, 200.0, 400.0);

        let centered = place_page(receipt, &sheet(595.0, 842.0), Scale::None, true).unwrap();
        assert_area(centered.area, 197.5, 221.0, 200.0, 400.0);
    }

    #[test]
    fn fit_enlarges_but_shrink_does_not() {
        let small = Size {
            width: 100.0,
            height: 200.0,
        };
        let sheet = sheet(420.0, 640.0); // printable: 400 x 600
        assert_area(
            place(small, &sheet, Scale::Fit).area,
            60.0,
            20.0,
            300.0,
            600.0,
        );
        assert_area(
            place(small, &sheet, Scale::Shrink).area,
            160.0,
            220.0,
            100.0,
            200.0,
        );
    }

    #[test]
    fn shrink_keeps_a_full_page_inside_the_printable_area() {
        let sheet = sheet(A4.width, A4.height);
        let area = place(A4, &sheet, Scale::Shrink).area;
        assert!(area.x >= sheet.printable.x - 1e-6);
        assert!(area.y >= sheet.printable.y - 1e-6);
        assert!(area.width <= sheet.printable.width + 1e-6);
        assert!(area.height <= sheet.printable.height + 1e-6);
        assert!((area.width / area.height - A4.width / A4.height).abs() < 1e-9);
    }

    #[test]
    fn stretch_fills_the_printable_area() {
        let square = Size {
            width: 100.0,
            height: 100.0,
        };
        let sheet = sheet(420.0, 640.0);
        assert_eq!(place(square, &sheet, Scale::Stretch).area, sheet.printable);
    }

    #[test]
    fn rotates_only_when_orientation_differs() {
        let landscape = Size {
            width: 842.0,
            height: 595.0,
        };
        let portrait_sheet = sheet(595.0, 842.0);
        let landscape_sheet = sheet(842.0, 595.0);

        let rotated = place(landscape, &portrait_sheet, Scale::None);
        assert_eq!(rotated.rotation, Rotation::Clockwise270);
        assert_area(rotated.area, 0.0, 0.0, 595.0, 842.0);
        assert_eq!(
            place(A4, &landscape_sheet, Scale::None).rotation,
            Rotation::Clockwise90
        );
        assert_eq!(
            place(landscape, &landscape_sheet, Scale::None).rotation,
            Rotation::None
        );
    }

    #[test]
    fn never_rotates_nearly_square_labels() {
        let label = Size {
            width: 283.5,
            height: 283.4,
        };
        let placement = place(label, &sheet(300.0, 500.0), Scale::None);
        assert_eq!(placement.rotation, Rotation::None);
    }

    #[test]
    fn rejects_unusable_sizes() {
        let valid = sheet(595.0, 842.0);
        for width in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let page = Size {
                width,
                height: 100.0,
            };
            assert!(place_page(page, &valid, Scale::Fit, false).is_err());
        }
        // Margins larger than the paper leave nothing to print on.
        assert!(place_page(A4, &sheet(15.0, 842.0), Scale::Fit, false).is_err());
    }
}
