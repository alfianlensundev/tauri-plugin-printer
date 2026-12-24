//! What a printer driver offers, and how the print settings map onto it.

use windows::{
    core::{Error as WindowsError, HSTRING, PWSTR},
    Win32::{
        Foundation::POINT,
        Graphics::{
            Gdi::{
                DEVMODEW, DEVMODE_FIELD_FLAGS, DMCOLLATE_FALSE, DMCOLLATE_TRUE, DMCOLOR_COLOR,
                DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL,
                DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DMPAPER_A2, DMPAPER_A3, DMPAPER_A4,
                DMPAPER_A5, DMPAPER_A6, DMPAPER_LEGAL, DMPAPER_LETTER, DMPAPER_STATEMENT,
                DMPAPER_TABLOID, DMPAPER_USER, DMRES_DRAFT, DMRES_HIGH, DMRES_MEDIUM, DM_COLLATE,
                DM_COLOR, DM_COPIES, DM_DEFAULTSOURCE, DM_DUPLEX, DM_FORMNAME, DM_IN_BUFFER,
                DM_MEDIATYPE, DM_ORIENTATION, DM_OUT_BUFFER, DM_PAPERLENGTH, DM_PAPERSIZE,
                DM_PAPERWIDTH, DM_PRINTQUALITY, DM_YRESOLUTION,
            },
            Printing::DocumentPropertiesW,
        },
        Storage::Xps::{
            DeviceCapabilitiesW, DC_BINNAMES, DC_BINS, DC_COLORDEVICE, DC_COPIES, DC_DUPLEX,
            DC_MEDIATYPENAMES, DC_MEDIATYPES, DC_PAPERNAMES, DC_PAPERS, DC_PAPERSIZE,
            PRINTER_DEVICE_CAPABILITIES,
        },
    },
};

use super::spooler::{failed, until_null, wide, Printer};
use crate::{
    desktopapp::print_settings::{ColorMode, Duplex, Orientation, Paper, PrintSettings, Quality},
    Error, PrinterCapabilities, PrinterChoice, PrinterPaper, Result,
};

/// Papers whose sides differ by up to this many millimeters are the same.
const PAPER_TOLERANCE: f64 = 0.5;
/// How far a driver may round a custom size, in millimeters.
const CUSTOM_PAPER_TOLERANCE: f64 = 1.0;

/// Names that version 2.0 reported for the `DMPAPER_*` values, by number.
#[rustfmt::skip]
const PAPER_NAMES: [&str; 119] = [
    "Custom", "Letter", "LetterSmall", "Tabloid", "Ledger", "Legal", "Statement", "Executive",
    "A3", "A4", "A4Small", "A5", "B4", "B5", "Folio", "Quarto", "Sheet10x14", "Sheet11x17",
    "Note", "Envelope9", "Envelope10", "Envelope11", "Envelope12", "Envelope14", "CSheet",
    "DSheet", "ESheet", "EnvelopeDL", "EnvelopeC5", "EnvelopeC3", "EnvelopeC4", "EnvelopeC6",
    "EnvelopeC65", "EnvelopeB4", "EnvelopeB5", "EnvelopeB6", "EnvelopeItaly", "EnvelopeMonarch",
    "EnvelopePersonal", "FanfoldUS", "FanfoldStandardGerman", "FanfoldLegalGerman", "ISOB4",
    "JapanesePostcard", "Sheet9x11", "Sheet10x11", "Sheet15x11", "EnvelopeInvite", "Reserved48",
    "Reserved49", "LetterExtra", "LegalExtra", "TabloidExtra", "A4Extra", "LetterTransverse",
    "A4Transverse", "LetterExtraTransverse", "APlus", "BPlus", "LetterPlus", "A4Plus",
    "A5Transverse", "B5Transverse", "A3Extra", "A5Extra", "B5Extra", "A2", "A3Transverse",
    "A3ExtraTransverse", "JapaneseDoublePostcard", "A6", "JapaneseEnvelopeKaku2",
    "JapaneseEnvelopeKaku3", "JapaneseEnvelopeChou3", "JapaneseEnvelopeChou4", "LetterRotated",
    "A3Rotated", "A4Rotated", "A5Rotated", "B4JISRotated", "B5JISRotated",
    "JapanesePostcardRotated", "JapaneseDoublePostcardRotated", "A6Rotated",
    "JapaneseEnvelopeKaku2Rotated", "JapaneseEnvelopeKaku3Rotated",
    "JapaneseEnvelopeChou3Rotated", "JapaneseEnvelopeChou4Rotated", "B6JIS", "B6JISRotated",
    "Sheet12x11", "JapaneseEnvelopeYou4", "JapaneseEnvelopeYou4Rotated", "PRC16K", "PRC32K",
    "PRC32KBig", "PRCEnvelope1", "PRCEnvelope2", "PRCEnvelope3", "PRCEnvelope4", "PRCEnvelope5",
    "PRCEnvelope6", "PRCEnvelope7", "PRCEnvelope8", "PRCEnvelope9", "PRCEnvelope10",
    "PRC16KRotated", "PRC32KRotated", "PRC32KBigRotated", "PRCEnvelope1Rotated",
    "PRCEnvelope2Rotated", "PRCEnvelope3Rotated", "PRCEnvelope4Rotated", "PRCEnvelope5Rotated",
    "PRCEnvelope6Rotated", "PRCEnvelope7Rotated", "PRCEnvelope8Rotated", "PRCEnvelope9Rotated",
    "PRCEnvelope10Rotated",
];

/// Settings in the form the driver keeps them, including its private part.
pub struct DevMode {
    /// Made of `u64` to be aligned; at least as large as `DEVMODEW`.
    buffer: Vec<u64>,
}

impl DevMode {
    /// The defaults of the current user.
    fn defaults(printer: &Printer) -> Result<Self> {
        let name = wide(printer.name())?;
        // SAFETY: without buffers the call only reports the size it needs.
        let size = unsafe { DocumentPropertiesW(None, printer.handle(), &name, None, None, 0) };
        let size = usize::try_from(size)
            .ok()
            .filter(|size| *size > 0)
            .ok_or_else(|| cannot_configure(printer))?
            .max(size_of::<DEVMODEW>());
        let mut mode = Self {
            buffer: vec![0; size.div_ceil(size_of::<u64>())],
        };
        // SAFETY: the buffer has the size that the driver asked for.
        let result = unsafe {
            DocumentPropertiesW(
                None,
                printer.handle(),
                &name,
                Some(mode.buffer.as_mut_ptr().cast()),
                None,
                DM_OUT_BUFFER.0,
            )
        };
        if result < 0 {
            return Err(cannot_configure(printer));
        }
        Ok(mode)
    }

    /// Lets the driver correct combinations that it does not support.
    fn validate(&mut self, printer: &Printer) -> Result<()> {
        let mode = self.buffer.as_mut_ptr().cast::<DEVMODEW>();
        // SAFETY: the driver filled in the buffer before, and accepts the same
        // one for input and output.
        let result = unsafe {
            DocumentPropertiesW(
                None,
                printer.handle(),
                &wide(printer.name())?,
                Some(mode),
                Some(mode),
                (DM_IN_BUFFER | DM_OUT_BUFFER).0,
            )
        };
        if result < 0 {
            Err(cannot_configure(printer))
        } else {
            Ok(())
        }
    }

    pub fn as_ptr(&self) -> *const DEVMODEW {
        self.buffer.as_ptr().cast()
    }

    fn get(&self) -> &DEVMODEW {
        // SAFETY: the buffer is large enough, aligned, and initialized.
        unsafe { &*self.as_ptr() }
    }

    fn get_mut(&mut self) -> &mut DEVMODEW {
        // SAFETY: as in `get`.
        unsafe { &mut *self.buffer.as_mut_ptr().cast() }
    }

    /// Whether the paper has this size in millimeters.
    fn has_paper(&self, width: f64, height: f64) -> bool {
        // SAFETY: printers use this variant of the union.
        let page = unsafe { &self.get().Anonymous1.Anonymous1 };
        let same = |tenths: i16, side: f64| {
            (f64::from(tenths) / 10.0 - side).abs() <= CUSTOM_PAPER_TOLERANCE
        };
        same(page.dmPaperWidth, width) && same(page.dmPaperLength, height)
    }

    fn has(&self, field: DEVMODE_FIELD_FLAGS) -> bool {
        self.get().dmFields.contains(field)
    }
}

/// How to print a document with the requested number of copies.
pub struct Plan {
    pub mode: DevMode,
    /// More than one if the driver cannot repeat the document itself.
    pub jobs: u16,
}

pub fn plan(printer: &Printer, settings: &PrintSettings) -> Result<Plan> {
    let driver = Driver::new(printer)?;
    let mut mode = DevMode::defaults(printer)?;

    let paper = match &settings.paper {
        Some(paper) => select_paper(&driver.papers(), paper)?,
        None => PaperChoice::Default,
    };
    let tray = settings
        .tray
        .as_deref()
        .map(|tray| find(&driver.trays(), "tray", tray))
        .transpose()?;
    let media_type = settings
        .media_type
        .as_deref()
        .map(|kind| find(&driver.media_types(), "media type", kind))
        .transpose()?;
    let max_copies = driver.number(DC_COPIES).unwrap_or(1).max(1);
    let copies = settings.copies.get();
    let (copies, jobs) = if i32::from(copies) <= max_copies {
        (copies, 1)
    } else {
        (1, copies)
    };

    let raw = mode.get_mut();
    // SAFETY: printers use this variant of the union.
    let page = unsafe { &mut raw.Anonymous1.Anonymous1 };
    let mut set = DM_COPIES;
    let mut unset = DEVMODE_FIELD_FLAGS(0);
    page.dmCopies = copies as i16;
    match paper {
        PaperChoice::Default => {}
        PaperChoice::Form(id) => {
            page.dmPaperSize = id as i16;
            set |= DM_PAPERSIZE;
            unset |= DM_PAPERLENGTH | DM_PAPERWIDTH | DM_FORMNAME;
        }
        PaperChoice::Custom { width, height } => {
            page.dmPaperSize = DMPAPER_USER as i16;
            page.dmPaperWidth = width;
            page.dmPaperLength = height;
            set |= DM_PAPERSIZE | DM_PAPERLENGTH | DM_PAPERWIDTH;
            unset |= DM_FORMNAME;
        }
    }
    if let Some(orientation) = settings.orientation {
        page.dmOrientation = match orientation {
            Orientation::Portrait => DMORIENT_PORTRAIT,
            Orientation::Landscape => DMORIENT_LANDSCAPE,
        } as i16;
        set |= DM_ORIENTATION;
    }
    if let Some(tray) = tray {
        page.dmDefaultSource = tray as i16;
        set |= DM_DEFAULTSOURCE;
    }
    if let Some(quality) = settings.quality {
        page.dmPrintQuality = match quality {
            Quality::Draft => DMRES_DRAFT,
            Quality::Normal => DMRES_MEDIUM,
            Quality::High => DMRES_HIGH,
        } as i16;
        set |= DM_PRINTQUALITY;
        // Otherwise the quality would be read as a horizontal resolution.
        unset |= DM_YRESOLUTION;
    }
    if let Some(media_type) = media_type {
        raw.dmMediaType = media_type;
        set |= DM_MEDIATYPE;
    }
    // As on macOS, what the hardware cannot do is ignored.
    if let Some(duplex) = settings.duplex.filter(|_| driver.supports(DC_DUPLEX)) {
        raw.dmDuplex = match duplex {
            Duplex::Simplex => DMDUP_SIMPLEX,
            Duplex::LongEdge => DMDUP_VERTICAL,
            Duplex::ShortEdge => DMDUP_HORIZONTAL,
        };
        set |= DM_DUPLEX;
    }
    if let Some(color) = settings.color.filter(|_| driver.supports(DC_COLORDEVICE)) {
        raw.dmColor = match color {
            ColorMode::Color => DMCOLOR_COLOR,
            ColorMode::Monochrome => DMCOLOR_MONOCHROME,
        };
        set |= DM_COLOR;
    }
    if let Some(collate) = settings.collate {
        raw.dmCollate = if collate {
            DMCOLLATE_TRUE
        } else {
            DMCOLLATE_FALSE
        };
        set |= DM_COLLATE;
    }
    raw.dmFields = DEVMODE_FIELD_FLAGS((raw.dmFields.0 & !unset.0) | set.0);

    mode.validate(printer)?;
    if let (PaperChoice::Custom { .. }, Some(Paper::Custom { width, height })) =
        (paper, &settings.paper)
    {
        // Drivers replace a size that they cannot print instead of failing.
        if !mode.has_paper(*width, *height) {
            return Err(unsupported_size(*width, *height));
        }
    }
    Ok(Plan { mode, jobs })
}

pub fn capabilities(printer: &Printer) -> Result<PrinterCapabilities> {
    let driver = Driver::new(printer)?;
    let mode = DevMode::defaults(printer)?;
    let papers = driver.papers();
    let raw = mode.get();
    // SAFETY: printers use this variant of the union.
    let paper = unsafe { raw.Anonymous1.Anonymous1.dmPaperSize } as u16;
    let duplexing_mode = match raw.dmDuplex {
        DMDUP_VERTICAL if mode.has(DM_DUPLEX) => "TwoSidedLongEdge",
        DMDUP_HORIZONTAL if mode.has(DM_DUPLEX) => "TwoSidedShortEdge",
        _ => "OneSided",
    };
    Ok(PrinterCapabilities {
        printer_name: printer.name().to_owned(),
        color: mode.has(DM_COLOR).then_some(raw.dmColor == DMCOLOR_COLOR),
        // Some drivers fill this in without marking it as used.
        collate: Some(raw.dmCollate == DMCOLLATE_TRUE),
        duplexing_mode: Some(duplexing_mode.to_owned()),
        paper_size: mode.has(DM_PAPERSIZE).then(|| paper_name(paper, &papers)),
        supports_color: driver.number(DC_COLORDEVICE).map(|value| value == 1),
        supports_duplex: driver.number(DC_DUPLEX).map(|value| value == 1),
        supported_papers: Some(
            papers
                .into_iter()
                .map(|form| PrinterPaper {
                    name: form.name,
                    width: form.width,
                    height: form.height,
                })
                .collect(),
        ),
        supported_trays: Some(names(driver.trays())),
        supported_media_types: Some(names(driver.media_types())),
    })
}

fn names(choices: Vec<Choice>) -> Vec<PrinterChoice> {
    choices
        .into_iter()
        .map(|choice| PrinterChoice {
            name: choice.name,
            label: None,
        })
        .collect()
}

fn paper_name(id: u16, papers: &[Form]) -> String {
    match PAPER_NAMES.get(usize::from(id)) {
        Some(name) => (*name).to_owned(),
        None => papers
            .iter()
            .find(|form| form.id == id)
            .map_or_else(|| PAPER_NAMES[0].to_owned(), |form| form.name.clone()),
    }
}

/// A paper known to the driver, with its size in millimeters.
#[derive(Debug, Clone)]
struct Form {
    id: u16,
    name: String,
    width: f64,
    height: f64,
}

#[derive(Debug, Clone)]
struct Choice {
    id: u32,
    name: String,
}

/// Answers questions about the abilities of a driver.
struct Driver {
    device: HSTRING,
    port: HSTRING,
}

impl Driver {
    fn new(printer: &Printer) -> Result<Self> {
        Ok(Self {
            device: wide(printer.name())?,
            port: wide(&printer.item()?.port_name.unwrap_or_default())?,
        })
    }

    /// `None` if the driver does not know the answer.
    fn number(&self, capability: PRINTER_DEVICE_CAPABILITIES) -> Option<i32> {
        // SAFETY: the names are null-terminated; without a buffer the call only
        // returns a number.
        let number =
            unsafe { DeviceCapabilitiesW(&self.device, &self.port, capability, None, None) };
        (number >= 0).then_some(number)
    }

    fn supports(&self, capability: PRINTER_DEVICE_CAPABILITIES) -> bool {
        self.number(capability) == Some(1)
    }

    /// `width` is the number of elements per entry.
    fn list<T: Copy + Default>(
        &self,
        capability: PRINTER_DEVICE_CAPABILITIES,
        width: usize,
    ) -> Vec<T> {
        let count = self.number(capability).unwrap_or(0) as usize;
        if count == 0 {
            return Vec::new();
        }
        let mut entries = vec![T::default(); count * width];
        // SAFETY: the buffer has room for the number of entries just reported.
        let written = unsafe {
            DeviceCapabilitiesW(
                &self.device,
                &self.port,
                capability,
                Some(PWSTR(entries.as_mut_ptr().cast())),
                None,
            )
        };
        entries.truncate(usize::try_from(written).unwrap_or(0) * width);
        entries
    }

    fn names(&self, capability: PRINTER_DEVICE_CAPABILITIES, width: usize) -> Vec<String> {
        self.list::<u16>(capability, width)
            .chunks(width)
            .map(|name| until_null(name).trim().to_owned())
            .collect()
    }

    fn papers(&self) -> Vec<Form> {
        self.list::<u16>(DC_PAPERS, 1)
            .into_iter()
            .zip(self.names(DC_PAPERNAMES, 64))
            .zip(self.list::<POINT>(DC_PAPERSIZE, 1))
            .filter(|((_, name), _)| !name.is_empty())
            .map(|((id, name), size)| Form {
                id,
                name,
                width: f64::from(size.x) / 10.0,
                height: f64::from(size.y) / 10.0,
            })
            .collect()
    }

    fn trays(&self) -> Vec<Choice> {
        let ids = self.list::<u16>(DC_BINS, 1);
        choices(ids.into_iter().map(u32::from), self.names(DC_BINNAMES, 24))
    }

    fn media_types(&self) -> Vec<Choice> {
        let ids = self.list::<u32>(DC_MEDIATYPES, 1);
        choices(ids.into_iter(), self.names(DC_MEDIATYPENAMES, 64))
    }
}

fn choices(ids: impl Iterator<Item = u32>, names: Vec<String>) -> Vec<Choice> {
    ids.zip(names)
        .filter(|(_, name)| !name.is_empty())
        .map(|(id, name)| Choice { id, name })
        .collect()
}

/// Looks a choice up by name, or else by the number that the driver gave it.
fn find(choices: &[Choice], what: &str, wanted: &str) -> Result<u32> {
    let number = wanted.parse().ok();
    choices
        .iter()
        .find(|choice| choice.name.eq_ignore_ascii_case(wanted))
        .or_else(|| choices.iter().find(|choice| Some(choice.id) == number))
        .map(|choice| choice.id)
        .ok_or_else(|| {
            let known: Vec<_> = choices.iter().map(|choice| choice.name.as_str()).collect();
            Error::InvalidInput(format!(
                "the printer has no {what} {wanted}; available: {}",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ))
        })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PaperChoice {
    Default,
    /// One of the driver's own papers.
    Form(u16),
    /// Sides in tenths of a millimeter.
    Custom {
        width: i16,
        height: i16,
    },
}

fn select_paper(papers: &[Form], wanted: &Paper) -> Result<PaperChoice> {
    let by_size = |width: f64, height: f64| {
        let difference = |form: &Form| (form.width - width).abs().max((form.height - height).abs());
        papers
            .iter()
            .filter(|form| difference(form) <= PAPER_TOLERANCE)
            .min_by(|a, b| difference(a).total_cmp(&difference(b)))
            .map(|form| PaperChoice::Form(form.id))
    };
    // Ids below come with the portrait size in millimeters, because some
    // drivers offer a standard paper under a number of their own.
    let (id, width, height) = match wanted {
        Paper::A2 => (DMPAPER_A2, 420.0, 594.0),
        Paper::A3 => (DMPAPER_A3, 297.0, 420.0),
        Paper::A4 => (DMPAPER_A4, 210.0, 297.0),
        Paper::A5 => (DMPAPER_A5, 148.0, 210.0),
        Paper::A6 => (DMPAPER_A6, 105.0, 148.0),
        Paper::Letter => (DMPAPER_LETTER, 215.9, 279.4),
        Paper::Legal => (DMPAPER_LEGAL, 215.9, 355.6),
        Paper::Tabloid => (DMPAPER_TABLOID, 279.4, 431.8),
        Paper::Statement => (DMPAPER_STATEMENT, 139.7, 215.9),
        Paper::Custom { width, height } => {
            let tenths = |side: f64| (side * 10.0).round() as i16;
            return by_size(*width, *height)
                .or_else(|| {
                    // The field is too small for longer papers.
                    let fits = |side: f64| side * 10.0 <= f64::from(i16::MAX);
                    (fits(*width) && fits(*height)).then(|| PaperChoice::Custom {
                        width: tenths(*width),
                        height: tenths(*height),
                    })
                })
                .ok_or_else(|| unsupported_size(*width, *height));
        }
        Paper::Named(name) => {
            let number = name.parse().ok();
            return papers
                .iter()
                .find(|form| form.name.eq_ignore_ascii_case(name))
                .or_else(|| papers.iter().find(|form| Some(form.id) == number))
                .map(|form| PaperChoice::Form(form.id))
                .ok_or_else(|| {
                    Error::InvalidInput(format!("the printer does not support paper {name}"))
                });
        }
    };
    // guest-js always sends a paper, so a standard size that the printer does
    // not have falls back to the printer's own.
    Ok(
        if papers.is_empty() || papers.iter().any(|form| u32::from(form.id) == id) {
            PaperChoice::Form(id as u16)
        } else {
            by_size(width, height).unwrap_or(PaperChoice::Default)
        },
    )
}

fn unsupported_size(width: f64, height: f64) -> Error {
    Error::InvalidInput(format!(
        "the printer does not support {width} x {height} mm paper"
    ))
}

fn cannot_configure(printer: &Printer) -> Error {
    failed(
        &format!("the driver of {} rejected the settings", printer.name()),
        WindowsError::from_thread(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: u16, name: &str, width: f64, height: f64) -> Form {
        Form {
            id,
            name: name.into(),
            width,
            height,
        }
    }

    fn papers() -> Vec<Form> {
        vec![
            form(9, "A4", 210.0, 297.0),
            form(300, "Label 50 x 30", 50.0, 30.0),
            form(301, "Label 51 x 30", 51.0, 30.0),
            form(302, "Tabloid", 279.4, 431.8),
        ]
    }

    #[test]
    fn selects_a_paper() {
        let select = |paper| select_paper(&papers(), &paper).unwrap();
        let custom = |width, height| Paper::Custom { width, height };
        let named = |name: &str| Paper::Named(name.into());

        assert_eq!(select(Paper::A4), PaperChoice::Form(9));
        assert_eq!(select(Paper::Tabloid), PaperChoice::Form(302));
        assert_eq!(select(Paper::A3), PaperChoice::Default);
        assert_eq!(select(named("label 51 X 30")), PaperChoice::Form(301));
        assert_eq!(select(named("300")), PaperChoice::Form(300));
        assert_eq!(select(custom(50.9, 30.0)), PaperChoice::Form(301));
        assert_eq!(
            select(custom(80.0, 200.5)),
            PaperChoice::Custom {
                width: 800,
                height: 2005
            }
        );
        assert!(select_paper(&papers(), &named("Unknown")).is_err());
        assert!(select_paper(&papers(), &custom(80.0, 4000.0)).is_err());
        // Without a list only the driver can tell.
        assert_eq!(select_paper(&[], &Paper::A3).unwrap(), PaperChoice::Form(8));
    }

    #[test]
    fn finds_a_choice_by_name_or_number() {
        let choice = |id, name: &str| Choice {
            id,
            name: name.into(),
        };
        let trays = [choice(2, "Tray 1"), choice(1, "2"), choice(7, "Auto")];
        assert_eq!(find(&trays, "tray", "tray 1").unwrap(), 2);
        assert_eq!(find(&trays, "tray", "2").unwrap(), 1);
        assert_eq!(find(&trays, "tray", "7").unwrap(), 7);
        let error = find(&trays, "tray", "Tray 9").unwrap_err().to_string();
        assert!(error.contains("Tray 9; available: Tray 1, 2, Auto"));
        assert!(find(&[], "tray", "1").is_err());
    }

    #[test]
    fn names_papers_like_version_2_0() {
        assert_eq!(paper_name(9, &papers()), "A4");
        assert_eq!(paper_name(70, &[]), "A6");
        assert_eq!(paper_name(118, &[]), "PRCEnvelope10Rotated");
        assert_eq!(paper_name(300, &papers()), "Label 50 x 30");
        assert_eq!(paper_name(DMPAPER_USER as u16, &papers()), "Custom");
    }
}
