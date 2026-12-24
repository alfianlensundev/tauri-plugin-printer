//! Platform-independent interpretation of the print settings string.
//!
//! Nothing in this module calls the operating system, so every backend shares
//! the same behavior and the tests run on any host.

use crate::{Error, Result};

/// Page sides closer than this (in points) count as equal, so that rounding in
/// a square label never triggers a rotation.
const SQUARE_TOLERANCE: f64 = 1.0;
const POINTS_PER_MILLIMETER: f64 = 72.0 / 25.4;
/// Longest accepted paper side in millimeters.
const MAX_PAPER_SIDE: f64 = 5000.0;
const MAX_SCALE_PERCENT: f64 = 1000.0;

/// Print settings parsed from the comma-separated string built by `guest-js`.
///
/// `None` means the setting was not given and the printer default applies.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintSettings {
    pub ranges: Vec<PageRange>,
    pub subset: Option<PageSubset>,
    /// Print the selected pages last to first.
    pub reverse: bool,
    pub paper: Option<Paper>,
    /// Kind of paper (plain, photo, labels), exactly as the caller wrote it.
    pub media_type: Option<String>,
    pub duplex: Option<Duplex>,
    pub scale: Scale,
    pub orientation: Option<Orientation>,
    pub color: Option<ColorMode>,
    pub collate: Option<bool>,
    /// Tray number or name, exactly as the caller wrote it.
    pub tray: Option<String>,
    pub center: bool,
    /// Turn pages whose orientation differs from the paper.
    pub auto_rotate: bool,
    /// Moves the content right and down, in points.
    pub offset: Offset,
    pub pages_per_sheet: PagesPerSheet,
    pub quality: Option<Quality>,
    pub copies: Copies,
    /// Name of the job in the print queue.
    pub title: Option<String>,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            ranges: Vec::new(),
            subset: None,
            reverse: false,
            paper: None,
            media_type: None,
            duplex: None,
            scale: Scale::default(),
            orientation: None,
            color: None,
            collate: None,
            tray: None,
            center: false,
            auto_rotate: true,
            offset: Offset::default(),
            pages_per_sheet: PagesPerSheet::default(),
            quality: None,
            copies: Copies::default(),
            title: None,
        }
    }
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

#[derive(Debug, Clone, PartialEq)]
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
    /// Size in millimeters, as the paper is fed.
    Custom {
        width: f64,
        height: f64,
    },
    /// A name or number that only the printer driver can resolve.
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duplex {
    Simplex,
    LongEdge,
    ShortEdge,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Scale {
    None,
    /// Factor of the original size, 1.0 being the same as `None`.
    Factor(f64),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Draft,
    Normal,
    High,
}

/// Distance in points; negative values move left and up.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Offset {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PagesPerSheet {
    #[default]
    One,
    Two,
    Four,
    Six,
    Nine,
    Sixteen,
}

impl PagesPerSheet {
    pub fn get(self) -> usize {
        let (columns, rows) = self.portrait_grid();
        columns * rows
    }

    /// Columns and rows on a portrait sheet; a landscape sheet swaps them.
    fn portrait_grid(self) -> (usize, usize) {
        match self {
            Self::One => (1, 1),
            Self::Two => (1, 2),
            Self::Four => (2, 2),
            Self::Six => (2, 3),
            Self::Nine => (3, 3),
            Self::Sixteen => (4, 4),
        }
    }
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
    /// several conflicting tokens wins. Malformed numbers are errors, because
    /// ignoring them would print something else than requested.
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
            let text = || (!value.is_empty()).then(|| value.to_owned());
            match key.trim().to_ascii_lowercase().as_str() {
                "paper" => self.paper = parse_paper(value)?,
                "bin" => self.tray = text(),
                "type" => self.media_type = text(),
                "scale" => self.scale = parse_scale(value)?,
                "offset-x" => self.offset.x = parse_offset(value)?,
                "offset-y" => self.offset.y = parse_offset(value)?,
                "nup" => self.pages_per_sheet = parse_pages_per_sheet(value)?,
                "quality" => self.quality = parse_quality(value)?,
                "title" => self.title = parse_title(value),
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
            "norotate" => self.auto_rotate = false,
            "reverse" => self.reverse = true,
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
        if self.reverse {
            pages.reverse();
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
    Clockwise180,
    Clockwise270,
}

impl Rotation {
    pub fn degrees(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Clockwise90 => 90,
            Self::Clockwise180 => 180,
            Self::Clockwise270 => 270,
        }
    }

    /// Both rotations, one after the other.
    pub fn then(self, next: Self) -> Self {
        match (self.degrees() + next.degrees()) % 360 {
            90 => Self::Clockwise90,
            180 => Self::Clockwise180,
            270 => Self::Clockwise270,
            _ => Self::None,
        }
    }
}

/// Where a page goes. `area` is what the page covers after `rotation`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub area: Area,
    pub rotation: Rotation,
}

impl Placement {
    /// Follows a sheet that is turned clockwise and becomes `width` wide.
    pub fn turned_clockwise(self, width: f64) -> Self {
        let Area { x, y, .. } = self.area;
        Self {
            area: Area {
                x: width - y - self.area.height,
                y: x,
                width: self.area.height,
                height: self.area.width,
            },
            rotation: self.rotation.then(Rotation::Clockwise90),
        }
    }

    /// Follows a sheet that is turned counterclockwise and becomes `height`
    /// high.
    pub fn turned_counterclockwise(self, height: f64) -> Self {
        let Area { x, y, .. } = self.area;
        Self {
            area: Area {
                x: y,
                y: height - x - self.area.width,
                width: self.area.height,
                height: self.area.width,
            },
            rotation: self.rotation.then(Rotation::Clockwise270),
        }
    }
}

/// Places up to `settings.pages_per_sheet` pages on one sheet. Page sizes are
/// the visible ones, with the document's own `/Rotate` entry already applied.
pub fn place_pages(
    pages: &[Size],
    sheet: &Sheet,
    settings: &PrintSettings,
) -> Result<Vec<Placement>> {
    let mut placements = if settings.pages_per_sheet == PagesPerSheet::One {
        pages
            .iter()
            .map(|page| {
                place_page(
                    *page,
                    sheet,
                    settings.scale,
                    settings.center,
                    settings.auto_rotate,
                )
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        place_in_grid(pages, sheet, settings)?
    };
    for placement in &mut placements {
        placement.area.x += settings.offset.x;
        placement.area.y += settings.offset.y;
    }
    Ok(placements)
}

/// Fills a grid row by row, in reading order. The whole grid is turned when
/// that makes its cells match the orientation of the pages, so two portrait
/// pages end up side by side.
fn place_in_grid(
    pages: &[Size],
    sheet: &Sheet,
    settings: &PrintSettings,
) -> Result<Vec<Placement>> {
    require_positive(sheet.size.width, sheet.size.height, "paper")?;
    let printable = sheet.printable;
    require_positive(printable.width, printable.height, "printable area")?;

    let sheet_is_landscape = is_landscape(sheet.size) == Some(true);
    let cell = |landscape: bool| {
        let (columns, rows) = grid(settings.pages_per_sheet, landscape);
        let (width, height) = if landscape == sheet_is_landscape {
            (printable.width, printable.height)
        } else {
            (printable.height, printable.width)
        };
        Size {
            width: width / columns as f64,
            height: height / rows as f64,
        }
    };
    let wanted = pages.first().copied().and_then(is_landscape);
    let matches = |landscape: bool| is_landscape(cell(landscape)) == wanted;
    let turn = settings.auto_rotate
        && wanted.is_some()
        && !matches(sheet_is_landscape)
        && matches(!sheet_is_landscape);

    let landscape = sheet_is_landscape != turn;
    let (columns, _) = grid(settings.pages_per_sheet, landscape);
    let cell = cell(landscape);
    // Pages have to fit their cell, so an unscaled page may still shrink.
    let scale = match settings.scale {
        Scale::Fit | Scale::Stretch => settings.scale,
        Scale::None | Scale::Factor(_) | Scale::Shrink => Scale::Shrink,
    };
    pages
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let area = Area {
                x: (index % columns) as f64 * cell.width,
                y: (index / columns) as f64 * cell.height,
                width: cell.width,
                height: cell.height,
            };
            let cell = Sheet {
                size: cell,
                printable: area,
            };
            // Positions are relative to the printable area until here.
            let mut placement = place_page(*page, &cell, scale, false, settings.auto_rotate)?;
            if turn && sheet_is_landscape {
                placement = placement.turned_clockwise(printable.width);
            } else if turn {
                placement = placement.turned_counterclockwise(printable.height);
            }
            placement.area.x += printable.x;
            placement.area.y += printable.y;
            Ok(placement)
        })
        .collect()
}

fn grid(pages: PagesPerSheet, landscape: bool) -> (usize, usize) {
    let (columns, rows) = pages.portrait_grid();
    if landscape {
        (rows, columns)
    } else {
        (columns, rows)
    }
}

fn place_page(
    page: Size,
    sheet: &Sheet,
    scale: Scale,
    center: bool,
    auto_rotate: bool,
) -> Result<Placement> {
    require_positive(page.width, page.height, "PDF page")?;
    require_positive(sheet.size.width, sheet.size.height, "paper")?;
    let printable = sheet.printable;
    require_positive(printable.width, printable.height, "printable area")?;

    let rotation = match (is_landscape(page), is_landscape(sheet.size)) {
        _ if !auto_rotate => Rotation::None,
        (Some(true), Some(false)) => Rotation::Clockwise270,
        (Some(false), Some(true)) => Rotation::Clockwise90,
        _ => Rotation::None,
    };
    let page = match rotation {
        Rotation::None | Rotation::Clockwise180 => page,
        Rotation::Clockwise90 | Rotation::Clockwise270 => Size {
            width: page.height,
            height: page.width,
        },
    };

    // Pages with a fixed scale start at the corner of the physical sheet, not
    // of the printable area, so labels and receipts land where they were
    // designed.
    let fixed = |zoom: f64| {
        if center {
            let whole = Area {
                x: 0.0,
                y: 0.0,
                width: sheet.size.width,
                height: sheet.size.height,
            };
            centered(page, zoom, whole)
        } else {
            Area {
                x: 0.0,
                y: 0.0,
                width: page.width * zoom,
                height: page.height * zoom,
            }
        }
    };
    let fit = (printable.width / page.width).min(printable.height / page.height);
    let area = match scale {
        Scale::None => fixed(1.0),
        Scale::Factor(zoom) => fixed(zoom),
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

fn parse_paper(value: &str) -> Result<Option<Paper>> {
    let lowercase = value.to_ascii_lowercase();
    Ok(Some(match lowercase.as_str() {
        "" | "auto" => return Ok(None),
        "a2" => Paper::A2,
        "a3" => Paper::A3,
        "a4" => Paper::A4,
        "a5" => Paper::A5,
        "a6" => Paper::A6,
        "letter" => Paper::Letter,
        "legal" => Paper::Legal,
        "tabloid" => Paper::Tabloid,
        "statement" => Paper::Statement,
        // Only a plain `80x200mm` is a size; anything else is a driver name.
        size => match size
            .strip_suffix("mm")
            .and_then(|size| size.split_once('x'))
            .and_then(|(width, height)| Some((number(width)?, number(height)?)))
        {
            Some((width, height)) => {
                let valid = |side: f64| side > 0.0 && side <= MAX_PAPER_SIDE;
                if !valid(width) || !valid(height) {
                    return Err(invalid("paper size", value));
                }
                Paper::Custom { width, height }
            }
            None => Paper::Named(value.to_owned()),
        },
    }))
}

/// Accepts a percentage, with or without the sign.
fn parse_scale(value: &str) -> Result<Scale> {
    number(value.strip_suffix('%').unwrap_or(value))
        .filter(|percent| *percent > 0.0 && *percent <= MAX_SCALE_PERCENT)
        .map(|percent| Scale::Factor(percent / 100.0))
        .ok_or_else(|| invalid("scale", value))
}

/// Converts millimeters to points.
fn parse_offset(value: &str) -> Result<f64> {
    number(value)
        .filter(|offset| offset.abs() <= MAX_PAPER_SIDE)
        .map(|offset| offset * POINTS_PER_MILLIMETER)
        .ok_or_else(|| invalid("offset", value))
}

fn parse_pages_per_sheet(value: &str) -> Result<PagesPerSheet> {
    Ok(match value {
        "1" => PagesPerSheet::One,
        "2" => PagesPerSheet::Two,
        "4" => PagesPerSheet::Four,
        "6" => PagesPerSheet::Six,
        "9" => PagesPerSheet::Nine,
        "16" => PagesPerSheet::Sixteen,
        _ => return Err(invalid("number of pages per sheet", value)),
    })
}

fn parse_quality(value: &str) -> Result<Option<Quality>> {
    Ok(Some(match value.to_ascii_lowercase().as_str() {
        "" => return Ok(None),
        "draft" => Quality::Draft,
        "normal" => Quality::Normal,
        "high" => Quality::High,
        _ => return Err(invalid("print quality", value)),
    }))
}

/// Titles are percent-encoded, because they may contain commas.
fn parse_title(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let [first, tail @ ..] = rest {
        let escaped = tail
            .get(..2)
            .filter(|digits| *first == b'%' && digits.iter().all(u8::is_ascii_hexdigit))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = &tail[2..];
            }
            None => {
                bytes.push(*first);
                rest = tail;
            }
        }
    }
    let title = String::from_utf8_lossy(&bytes).trim().to_owned();
    (!title.is_empty()).then_some(title)
}

/// Unlike `f64::from_str`, rejects `inf`, `nan`, and exponents.
fn number(value: &str) -> Option<f64> {
    let plain = |byte: u8| byte.is_ascii_digit() || b"+-.".contains(&byte);
    value
        .bytes()
        .all(plain)
        .then(|| value.parse().ok())
        .flatten()
}

fn invalid(what: &str, value: &str) -> Error {
    Error::InvalidInput(format!("invalid {what}: {value}"))
}

fn parse_copies(count: &str) -> Result<Copies> {
    count
        .parse::<u16>()
        .ok()
        .filter(|count| (1..=i16::MAX as u16).contains(count))
        .map(Copies)
        .ok_or_else(|| invalid("number of copies", count))
}

fn parse_range(token: &str) -> Result<PageRange> {
    let (from, to) = token.split_once('-').unwrap_or((token, token));
    match (parse_page(from), parse_page(to)) {
        (Some(from), Some(to)) => Ok(PageRange { from, to }),
        _ => Err(invalid("page range", token)),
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
        place_page(page, sheet, scale, false, true).unwrap()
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

        let centered = place_page(receipt, &sheet(595.0, 842.0), Scale::None, true, true).unwrap();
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
            assert!(place_page(page, &valid, Scale::Fit, false, true).is_err());
        }
        // Margins larger than the paper leave nothing to print on.
        assert!(place_page(A4, &sheet(15.0, 842.0), Scale::Fit, false, true).is_err());
    }

    #[test]
    fn parses_the_extended_options() {
        let settings = parse(
            "paper=80x200.5mm,type=Labels,scale=75,offset-x=25.4,offset-y=-12.7,nup=4,quality=HIGH,norotate,reverse,title=Struk%20%231%2C%20kasir",
        );
        assert_eq!(
            settings.paper,
            Some(Paper::Custom {
                width: 80.0,
                height: 200.5
            })
        );
        assert_eq!(settings.media_type.as_deref(), Some("Labels"));
        assert_eq!(settings.scale, Scale::Factor(0.75));
        assert!((settings.offset.x - 72.0).abs() < 1e-9);
        assert!((settings.offset.y + 36.0).abs() < 1e-9);
        assert_eq!(settings.pages_per_sheet.get(), 4);
        assert_eq!(settings.quality, Some(Quality::High));
        assert!(!settings.auto_rotate && settings.reverse);
        assert_eq!(settings.title.as_deref(), Some("Struk #1, kasir"));
    }

    #[test]
    fn rejects_malformed_extended_options() {
        for settings in [
            "paper=0x200mm",
            "paper=80x99999mm",
            "scale=0",
            "scale=-5",
            "scale=nan",
            "scale=1001",
            "offset-x=abc",
            "offset-y=1e9",
            "nup=3",
            "quality=best",
        ] {
            assert!(PrintSettings::parse(settings).is_err(), "{settings}");
        }
    }

    #[test]
    fn decodes_titles_leniently() {
        assert_eq!(parse("title=100%").title.as_deref(), Some("100%"));
        assert_eq!(parse("title=%zz%C3%A9").title.as_deref(), Some("%zz\u{e9}"));
        assert_eq!(parse("title=%20").title, None);
    }

    #[test]
    fn reverses_the_final_order() {
        assert_eq!(pages("reverse", 3), [3, 2, 1]);
        assert_eq!(pages("1-4,even,reverse", 4), [4, 2]);
    }

    fn place_all(count: usize, page: Size, sheet: &Sheet, settings: &str) -> Vec<Placement> {
        place_pages(&vec![page; count], sheet, &parse(settings)).unwrap()
    }

    #[test]
    fn scales_by_percentage_and_moves_by_offset() {
        let page = Size {
            width: 200.0,
            height: 300.0,
        };
        let sheet = sheet(420.0, 640.0);
        let placed = place_all(1, page, &sheet, "scale=50,offset-x=25.4,offset-y=-25.4");
        assert_area(placed[0].area, 72.0, -72.0, 100.0, 150.0);
        let placed = place_all(1, page, &sheet, "scale=50,center");
        assert_area(placed[0].area, 160.0, 245.0, 100.0, 150.0);
    }

    #[test]
    fn norotate_keeps_wide_receipts_upright() {
        let page = Size {
            width: 200.0,
            height: 100.0,
        };
        let placed = place_all(1, page, &sheet(227.0, 800.0), "noscale,norotate");
        assert_eq!(placed[0].rotation, Rotation::None);
        assert_area(placed[0].area, 0.0, 0.0, 200.0, 100.0);
    }

    #[test]
    fn puts_two_portrait_pages_side_by_side() {
        // Printable: 400 x 600 at (10, 20). Turned, that is 600 x 400 with two
        // cells of 300 x 400, which fit 200 x 400 pages without scaling.
        let page = Size {
            width: 200.0,
            height: 400.0,
        };
        let placed = place_all(2, page, &sheet(420.0, 640.0), "noscale,nup=2");
        // The reader turns the sheet clockwise, so the first page is at the
        // bottom of the portrait sheet.
        assert_eq!(placed[0].rotation, Rotation::Clockwise270);
        assert_area(placed[0].area, 10.0, 370.0, 400.0, 200.0);
        assert_area(placed[1].area, 10.0, 70.0, 400.0, 200.0);
    }

    #[test]
    fn stacks_two_landscape_pages_without_turning() {
        let page = Size {
            width: 400.0,
            height: 300.0,
        };
        let placed = place_all(2, page, &sheet(420.0, 640.0), "nup=2");
        assert_eq!(placed[0].rotation, Rotation::None);
        assert_area(placed[0].area, 10.0, 20.0, 400.0, 300.0);
        assert_area(placed[1].area, 10.0, 320.0, 400.0, 300.0);
    }

    #[test]
    fn fills_four_cells_in_reading_order() {
        let page = Size {
            width: 200.0,
            height: 300.0,
        };
        // An incomplete last sheet keeps the same cells.
        let placed = place_all(3, page, &sheet(420.0, 640.0), "nup=4");
        assert_area(placed[0].area, 10.0, 20.0, 200.0, 300.0);
        assert_area(placed[1].area, 210.0, 20.0, 200.0, 300.0);
        assert_area(placed[2].area, 10.0, 320.0, 200.0, 300.0);
    }

    #[test]
    fn grid_never_leaves_the_printable_area() {
        for sheet in [sheet(420.0, 640.0), sheet(640.0, 420.0)] {
            for (width, height) in [(595.0, 842.0), (842.0, 595.0), (300.0, 300.0)] {
                for count in [2, 4, 6, 9, 16] {
                    for mode in ["noscale", "fit", "stretch", "fit,norotate"] {
                        let placed = place_all(
                            count,
                            Size { width, height },
                            &sheet,
                            &format!("nup={count},{mode}"),
                        );
                        for Placement { area, .. } in &placed {
                            let printable = sheet.printable;
                            assert!(
                                area.x >= printable.x - 1e-6
                                    && area.y >= printable.y - 1e-6
                                    && area.x + area.width <= printable.x + printable.width + 1e-6
                                    && area.y + area.height
                                        <= printable.y + printable.height + 1e-6,
                                "nup={count},{mode}: {area:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn turning_a_sheet_back_and_forth_changes_nothing() {
        let original = Placement {
            area: Area {
                x: 5.0,
                y: 7.0,
                width: 11.0,
                height: 13.0,
            },
            rotation: Rotation::Clockwise180,
        };
        // 100 x 200 becomes 200 x 100 and back.
        let turned = original.turned_clockwise(200.0);
        assert_eq!(turned.rotation, Rotation::Clockwise270);
        assert_eq!(turned.turned_counterclockwise(200.0), original);
    }
}
