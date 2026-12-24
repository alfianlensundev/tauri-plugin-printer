//! macOS backend, built on CUPS for the queues and PDFKit for the documents.

mod cups;
mod document;

use std::{ffi::CStr, fs, path::Path};

use base64::{engine::general_purpose, Engine as _};
use sysinfo::System;

use self::cups::{Attributes, Destination, Group, Media, Operation, Request};
pub use super::pos::{get_pos_ports, print_raw};
use super::{
    input::{decode_id, require_non_empty, validate_job_id, validate_pdf_bytes},
    print_settings::{ColorMode, Duplex, Paper, PrintSettings, Quality},
};
use crate::{
    Error, PrintJob, PrintResult, PrinterCapabilities, PrinterChoice, PrinterItem, PrinterPaper,
    Result,
};

const PRINTER_ATTRIBUTES: &[&CStr] = &[
    c"color-supported",
    c"device-uri",
    c"media-default",
    c"multiple-document-handling-default",
    c"print-color-mode-default",
    c"printer-is-shared",
    c"printer-make-and-model",
    c"printer-name",
    c"printer-state",
    c"printer-state-reasons",
    c"printer-type",
    c"queued-job-count",
    c"sides-default",
];

const JOB_ATTRIBUTES: &[&CStr] = &[
    c"date-time-at-creation",
    c"document-format",
    c"document-format-supplied",
    c"job-id",
    c"job-impressions",
    c"job-impressions-completed",
    c"job-k-octets",
    c"job-media-sheets",
    c"job-media-sheets-completed",
    c"job-name",
    c"job-originating-host-name",
    c"job-originating-user-name",
    c"job-printer-up-time",
    c"job-printer-uri",
    c"job-priority",
    c"job-state",
    c"time-at-completed",
    c"time-at-processing",
];

/// `CUPS_PRINTER_REMOTE` in `printer-type`.
const PRINTER_TYPE_REMOTE: i32 = 0x0002;

pub fn init() -> Result<()> {
    Ok(())
}

pub fn get_printers() -> Result<Vec<PrinterItem>> {
    let default = cups::default_printer();
    let printers = Request::new(Operation::CupsGetPrinters)?
        .requested_attributes(PRINTER_ATTRIBUTES)
        .send(c"/", Group::Printer);
    match printers {
        Ok(printers) => printers
            .iter()
            .map(|printer| printer_item(printer, default.as_deref()))
            .collect(),
        // CUPS answers "not found" when no queue exists at all.
        Err(failure) if failure.is_not_found() => Ok(Vec::new()),
        Err(failure) => Err(failure.into()),
    }
}

pub fn get_printer(id: &str) -> Result<PrinterItem> {
    get_printer_by_name(&decode_id(id, "printer")?)
}

pub fn get_printer_by_name(name: &str) -> Result<PrinterItem> {
    printer_item(
        &printer_attributes(name)?,
        cups::default_printer().as_deref(),
    )
}

pub fn get_default_printer() -> Result<Option<PrinterItem>> {
    match cups::default_printer().map(|name| get_printer_by_name(&name)) {
        // The saved default may name a queue that was removed since.
        None | Some(Err(Error::PrinterNotFound(_))) => Ok(None),
        Some(printer) => printer.map(Some),
    }
}

pub fn set_default_printer(name: &str) -> Result<PrinterItem> {
    get_printer_by_name(name)?;
    cups::set_default_printer(name)?;
    get_printer_by_name(name)
}

pub fn get_printer_capabilities(name: &str) -> Result<PrinterCapabilities> {
    let mut capabilities = printer_capabilities(name, &printer_attributes(name)?);
    let destination = Destination::open(name)?;
    capabilities.supports_duplex = Some(destination.supports(c"sides", c"two-sided-long-edge"));
    capabilities.supported_papers = Some(
        destination
            .all_media()
            .into_iter()
            .map(|media| PrinterPaper {
                width: f64::from(media.dimensions.0) / 100.0,
                height: f64::from(media.dimensions.1) / 100.0,
                name: media.name,
            })
            .collect(),
    );
    capabilities.supported_trays = Some(choices(&destination, c"media-source"));
    capabilities.supported_media_types = Some(choices(&destination, c"media-type"));
    Ok(capabilities)
}

pub fn get_jobs(printer_name: &str) -> Result<Vec<PrintJob>> {
    require_non_empty(printer_name, "printer name")?;
    Request::new(Operation::GetJobs)?
        .uri(c"printer-uri", &printer_uri(printer_name))?
        .requesting_user()?
        .keyword(c"which-jobs", "not-completed")?
        .requested_attributes(JOB_ATTRIBUTES)
        .send(c"/", Group::Job)
        .map_err(|failure| printer_error(failure, printer_name))?
        .iter()
        .zip(1..)
        .map(|(job, position)| print_job(job, printer_name, Some(position)))
        .collect()
}

pub fn get_job(printer_name: &str, job_id: i32) -> Result<PrintJob> {
    validate_job_id(job_id)?;
    // The position is only known from the whole queue.
    if let Some(job) = get_jobs(printer_name)?
        .into_iter()
        .find(|job| job.job_id == job_id)
    {
        return Ok(job);
    }

    // Finished jobs are kept for a while and can still be restarted.
    let missing = || {
        Error::CommandFailed(format!(
            "print job {job_id} was not found on {printer_name}"
        ))
    };
    let jobs = job_request(Operation::GetJobAttributes, printer_name, job_id)?
        .requested_attributes(JOB_ATTRIBUTES)
        .send(c"/", Group::Job)
        .map_err(|failure| {
            if failure.is_not_found() {
                missing()
            } else {
                failure.into()
            }
        })?;
    // CUPS looks the job up by id alone, whatever printer the request names.
    let job = jobs
        .first()
        .filter(|job| {
            job.string("job-printer-uri")
                .is_some_and(|uri| uri.ends_with(&printer_path(printer_name)))
        })
        .ok_or_else(missing)?;
    print_job(job, printer_name, None)
}

pub fn resume_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(Operation::ReleaseJob, "resumed", printer_name, job_id)
}

pub fn restart_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(Operation::RestartJob, "restarted", printer_name, job_id)
}

pub fn pause_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(Operation::HoldJob, "paused", printer_name, job_id)
}

pub fn remove_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(Operation::CancelJob, "removed", printer_name, job_id)
}

/// `_remove_after_print` only concerns temporary files owned by the plugin, and
/// this backend never creates any.
pub fn print_pdf(
    printer_name: Option<&str>,
    path: &Path,
    settings: &str,
    _remove_after_print: bool,
) -> Result<PrintResult> {
    if !path.is_file() {
        return Err(Error::InvalidInput(format!(
            "PDF file does not exist: {}",
            path.display()
        )));
    }
    let title = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    submit(printer_name, &title, &fs::read(path)?, settings)
}

pub fn print_pdf_data(
    printer_name: Option<&str>,
    data: &str,
    settings: &str,
) -> Result<PrintResult> {
    let pdf = general_purpose::STANDARD.decode(data)?;
    submit(printer_name, "document.pdf", &pdf, settings)
}

fn submit(
    printer_name: Option<&str>,
    title: &str,
    pdf: &[u8],
    settings: &str,
) -> Result<PrintResult> {
    validate_pdf_bytes(pdf)?;
    let settings = PrintSettings::parse(settings)?;
    let printer = existing_printer(printer_name)?;

    let destination = Destination::open(&printer)?;
    let media = select_media(&destination, settings.paper.as_ref())?;
    let options = job_options(&destination, &settings, &media)?;
    let document = document::prepare(pdf, &settings, &media)?;
    let title = settings.title.as_deref().unwrap_or(title);
    cups::submit(&printer, title, c"application/pdf", &document, &options)?;
    Ok(PrintResult {
        success: true,
        message: "Print job submitted".into(),
    })
}

/// Queues data that is already in the printer's own language.
pub fn print_raw_job(printer_name: Option<&str>, title: &str, data: &[u8]) -> Result<()> {
    let printer = existing_printer(printer_name)?;
    let uri = printer_attributes(&printer)?.string("device-uri");
    if uri.is_some_and(|uri| is_driverless(&uri)) {
        return Err(Error::InvalidInput(format!(
            "{printer} is installed as an AirPrint printer, which cannot receive raw data; \
             connect to it directly, or install it again with its own driver"
        )));
    }
    cups::submit(&printer, title, c"application/vnd.cups-raw", data, &[])?;
    Ok(())
}

/// Whether the queue speaks IPP to the printer itself. CUPS reports raw jobs on
/// such queues as completed even though the printer refuses them. Queues shared
/// by another CUPS server also use IPP, but do pass raw data on.
fn is_driverless(device_uri: &str) -> bool {
    let ipp = ["ipp://", "ipps://"]
        .iter()
        .any(|scheme| device_uri.starts_with(scheme))
        || device_uri.contains("._ipp._tcp")
        || device_uri.contains("._ipps._tcp");
    let shared = device_uri.contains("/printers/")
        || device_uri
            .split('?')
            .next()
            .is_some_and(|uri| uri.ends_with("/cups"));
    ipp && !shared
}

/// Resolves the default printer, and makes sure that the queue exists.
fn existing_printer(name: Option<&str>) -> Result<String> {
    let printer = match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => name.to_owned(),
        None => cups::default_printer()
            .ok_or_else(|| Error::PrinterNotFound("no default printer is set".into()))?,
    };
    // Submitting would also accept network printers without a local queue.
    printer_attributes(&printer)?;
    Ok(printer)
}

fn select_media(destination: &Destination, paper: Option<&Paper>) -> Result<Media> {
    let default = || {
        destination
            .default_media()
            .ok_or_else(|| Error::CommandFailed("the printer does not report a paper size".into()))
    };
    match paper {
        None => default(),
        Some(Paper::Named(name)) => destination.media_by_name(name).ok_or_else(|| {
            Error::InvalidInput(format!("the printer does not support paper {name}"))
        }),
        Some(Paper::Custom { width, height }) => {
            destination.media_by_size(*width, *height).ok_or_else(|| {
                Error::InvalidInput(format!(
                    "the printer does not support {width} x {height} mm paper"
                ))
            })
        }
        // guest-js always sends a paper, so an unsupported standard size falls
        // back to the printer's own, just as Windows drivers do.
        Some(paper) => {
            let (width, height) = paper_size(paper);
            destination
                .media_by_size(width, height)
                .map_or_else(default, Ok)
        }
    }
}

/// Portrait size in millimeters.
fn paper_size(paper: &Paper) -> (f64, f64) {
    match paper {
        Paper::A2 => (420.0, 594.0),
        Paper::A3 => (297.0, 420.0),
        Paper::A5 => (148.0, 210.0),
        Paper::A6 => (105.0, 148.0),
        Paper::Letter => (215.9, 279.4),
        Paper::Legal => (215.9, 355.6),
        Paper::Tabloid => (279.4, 431.8),
        Paper::Statement => (139.7, 215.9),
        Paper::Custom { width, height } => (*width, *height),
        Paper::A4 | Paper::Named(_) => (210.0, 297.0),
    }
}

/// Everything CUPS still has to do itself. Pages are already laid out.
fn job_options(
    destination: &Destination,
    settings: &PrintSettings,
    media: &Media,
) -> Result<Vec<(&'static CStr, String)>> {
    let tray = settings
        .tray
        .as_deref()
        .map(|tray| select(destination, c"media-source", "tray", tray))
        .transpose()?;
    let media_type = settings
        .media_type
        .as_deref()
        .map(|media_type| select(destination, c"media-type", "media type", media_type))
        .transpose()?;
    let mut options = vec![
        media_option(media, tray.as_deref(), media_type.as_deref()),
        (c"print-scaling", "none".to_owned()),
        (c"copies", settings.copies.get().to_string()),
    ];

    // Drivers ignore what the hardware cannot do; asking for it anyway may
    // make a printer hold the job.
    let mut add_if_supported = |option: &'static CStr, value: &'static CStr| {
        if destination.supports(option, value) {
            options.push((option, value.to_string_lossy().into_owned()));
        }
    };
    match settings.duplex {
        Some(Duplex::Simplex) => add_if_supported(c"sides", c"one-sided"),
        Some(Duplex::LongEdge) => add_if_supported(c"sides", c"two-sided-long-edge"),
        Some(Duplex::ShortEdge) => add_if_supported(c"sides", c"two-sided-short-edge"),
        None => {}
    }
    match settings.color {
        Some(ColorMode::Color) => add_if_supported(c"print-color-mode", c"color"),
        Some(ColorMode::Monochrome) => add_if_supported(c"print-color-mode", c"monochrome"),
        None => {}
    }
    // Not checked first: CUPS reports only normal quality for queues whose
    // driver offers more, and ignores a quality that really is unavailable.
    if let Some(quality) = settings.quality {
        let value = match quality {
            Quality::Draft => "3",
            Quality::Normal => "4",
            Quality::High => "5",
        };
        options.push((c"print-quality", value.to_owned()));
    }
    if let Some(collate) = settings.collate {
        options.push((
            c"multiple-document-handling",
            if collate {
                "separate-documents-collated-copies"
            } else {
                "separate-documents-uncollated-copies"
            }
            .to_owned(),
        ));
    }
    Ok(options)
}

/// The short `media` form cannot carry a tray: CUPS drops it for printers with
/// a driver, whereas it maps `media-col` to the driver's own option.
fn media_option(
    media: &Media,
    tray: Option<&str>,
    media_type: Option<&str>,
) -> (&'static CStr, String) {
    if tray.is_none() && media_type.is_none() {
        return (c"media", media.name.clone());
    }
    let (width, length) = media.dimensions;
    let mut value = format!("{{media-size={{x-dimension={width} y-dimension={length}}}");
    for (name, choice) in [("media-source", tray), ("media-type", media_type)] {
        if let Some(choice) = choice {
            value.push_str(&format!(" {name}={choice}"));
        }
    }
    value.push('}');
    (c"media-col", value)
}

fn choices(destination: &Destination, option: &CStr) -> Vec<PrinterChoice> {
    destination
        .supported_values(option)
        .into_iter()
        .map(|name| PrinterChoice {
            label: destination.localized(option, &name),
            name,
        })
        .collect()
}

fn select(destination: &Destination, option: &CStr, what: &str, wanted: &str) -> Result<String> {
    let choices = choices(destination, option);
    find_choice(&choices, wanted).ok_or_else(|| {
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

/// Matches by IPP keyword, by label, or by tray number (`tray-N`).
fn find_choice(choices: &[PrinterChoice], wanted: &str) -> Option<String> {
    let matches = |wanted: &str| {
        choices
            .iter()
            .find(|choice| {
                choice.name.eq_ignore_ascii_case(wanted)
                    || choice
                        .label
                        .as_deref()
                        .is_some_and(|label| label.eq_ignore_ascii_case(wanted))
            })
            .map(|choice| choice.name.clone())
    };
    matches(wanted).or_else(|| matches(&format!("tray-{wanted}")))
}

fn run_job_action(
    operation: Operation,
    verb: &str,
    printer_name: &str,
    job_id: i32,
) -> Result<PrintResult> {
    get_job(printer_name, job_id)?;
    job_request(operation, printer_name, job_id)?.send(c"/jobs/", Group::Job)?;
    Ok(PrintResult {
        success: true,
        message: format!("Print job {verb}"),
    })
}

fn job_request(operation: Operation, printer_name: &str, job_id: i32) -> Result<Request> {
    Request::new(operation)?
        .uri(c"printer-uri", &printer_uri(printer_name))?
        .integer(c"job-id", job_id)
        .requesting_user()
}

fn printer_attributes(name: &str) -> Result<Attributes> {
    require_non_empty(name, "printer name")?;
    Request::new(Operation::GetPrinterAttributes)?
        .uri(c"printer-uri", &printer_uri(name))?
        .requested_attributes(PRINTER_ATTRIBUTES)
        .send(c"/", Group::Printer)
        .map_err(|failure| printer_error(failure, name))?
        .into_iter()
        .next()
        .ok_or_else(|| Error::PrinterNotFound(name.to_owned()))
}

fn printer_error(failure: cups::Failure, name: &str) -> Error {
    if failure.is_not_found() {
        Error::PrinterNotFound(name.to_owned())
    } else {
        failure.into()
    }
}

fn printer_uri(name: &str) -> String {
    format!("ipp://localhost{}", printer_path(name))
}

fn printer_path(name: &str) -> String {
    let mut path = "/printers/".to_owned();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            path.push(byte.into());
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    path
}

fn printer_item(printer: &Attributes, default: Option<&str>) -> Result<PrinterItem> {
    let name = printer
        .string("printer-name")
        .ok_or_else(|| Error::InvalidInput("printer response did not contain a name".into()))?;
    let remote = printer
        .integer("printer-type")
        .is_some_and(|kind| kind & PRINTER_TYPE_REMOTE != 0);
    Ok(PrinterItem {
        id: general_purpose::STANDARD.encode(name.as_bytes()),
        is_default: default == Some(name.as_str()),
        name,
        driver_name: printer.string("printer-make-and-model"),
        job_count: printer.integer("queued-job-count"),
        print_processor: None,
        port_name: printer.string("device-uri"),
        share_name: None,
        computer_name: System::host_name(),
        printer_status: printer_status(printer),
        shared: printer.boolean("printer-is-shared").unwrap_or(false),
        // As on Windows: 0 is a local queue, 1 a connection to a print server.
        printer_type: Some(remote.into()),
        priority: None,
    })
}

/// Translates the state into the Windows `PRINTER_STATUS_*` flags, so that
/// applications can treat both platforms alike.
fn printer_status(printer: &Attributes) -> Option<i32> {
    let mut status = match printer.integer("printer-state")? {
        4 => 0x0400, // printing
        5 => 0x0001, // paused
        _ => 0,
    };
    for reason in printer.strings("printer-state-reasons") {
        // Reasons carry a severity suffix, as in `media-empty-error`.
        for (prefix, flag) in [
            ("media-jam", 0x0008),
            ("media-empty", 0x0010),
            ("offline", 0x0080),
        ] {
            if reason.starts_with(prefix) {
                status |= flag;
            }
        }
    }
    Some(status)
}

/// Reports the defaults of the queue, using the Windows names for the values.
fn printer_capabilities(name: &str, printer: &Attributes) -> PrinterCapabilities {
    let color = printer
        .string("print-color-mode-default")
        .map(|mode| mode != "monochrome")
        .filter(|_| printer.boolean("color-supported") != Some(false))
        .or_else(|| printer.boolean("color-supported"));
    let collate = printer
        .string("multiple-document-handling-default")
        .map(|handling| handling == "separate-documents-collated-copies");
    let duplexing_mode = printer.string("sides-default").map(|sides| {
        match sides.as_str() {
            "one-sided" => "OneSided",
            "two-sided-long-edge" => "TwoSidedLongEdge",
            "two-sided-short-edge" => "TwoSidedShortEdge",
            other => other,
        }
        .to_owned()
    });
    let paper_size = printer.string("media-default").map(|media| {
        match media.as_str() {
            "iso_a2_420x594mm" => "A2",
            "iso_a3_297x420mm" => "A3",
            "iso_a4_210x297mm" => "A4",
            "iso_a5_148x210mm" => "A5",
            "iso_a6_105x148mm" => "A6",
            "na_letter_8.5x11in" => "Letter",
            "na_legal_8.5x14in" => "Legal",
            "na_ledger_11x17in" => "Tabloid",
            "na_invoice_5.5x8.5in" => "Statement",
            other => other,
        }
        .to_owned()
    });
    PrinterCapabilities {
        printer_name: name.to_owned(),
        color,
        collate,
        duplexing_mode,
        paper_size,
        supports_color: printer.boolean("color-supported"),
        ..PrinterCapabilities::default()
    }
}

fn print_job(job: &Attributes, printer_name: &str, position: Option<i32>) -> Result<PrintJob> {
    let job_id = job
        .integer("job-id")
        .ok_or_else(|| Error::InvalidInput("print job response did not contain an id".into()))?;
    // Unknown counts are reported as zero or left out, depending on the job.
    let count = |names: [&str; 2]| {
        names
            .into_iter()
            .filter_map(|name| job.integer(name))
            .find(|count| *count > 0)
    };
    // Still running jobs have no completion time yet.
    let job_time = job
        .integer("time-at-processing")
        .zip(
            job.integer("time-at-completed")
                .or_else(|| job.integer("job-printer-up-time")),
        )
        .map(|(started, ended)| i64::from(ended.saturating_sub(started).max(0)) * 1000);
    Ok(PrintJob {
        id: general_purpose::STANDARD.encode(format!("{printer_name}_@_{job_id}")),
        job_id,
        document_name: job.string("job-name"),
        total_pages: count(["job-impressions", "job-media-sheets"]),
        position,
        size: job
            .integer("job-k-octets")
            .map(|kilobytes| i64::from(kilobytes) * 1024),
        username: job.string("job-originating-user-name"),
        pages_printed: count(["job-impressions-completed", "job-media-sheets-completed"]),
        job_time,
        computer_name: job.string("job-originating-host-name"),
        data_type: job
            .string("document-format-supplied")
            .or_else(|| job.string("document-format")),
        printer_name: printer_name.to_owned(),
        priority: job.integer("job-priority"),
        submitted_time: job.date("date-time-at-creation").map(iso_date),
        job_status: job_status(job.integer("job-state")),
    })
}

/// Translates an IPP job state into the codes known by `guest-js/consts.ts`.
fn job_status(state: Option<i32>) -> i32 {
    match state {
        Some(3) => 8,   // pending: Spooling
        Some(4) => 1,   // held: Paused
        Some(5) => 16,  // processing: Printing
        Some(6) => 512, // stopped: Blocked
        Some(7) => 256, // canceled: Deleted
        Some(8) => 2,   // aborted: Error
        Some(9) => 128, // completed: Printed
        _ => 0,
    }
}

/// Formats an IPP date (RFC 2579 `DateAndTime`) as ISO 8601.
fn iso_date(date: &[u8; 11]) -> String {
    let [year_high, year_low, month, day, hour, minute, second, _, sign, offset_hour, offset_minute] =
        *date;
    let year = u16::from_be_bytes([year_high, year_low]);
    let sign = char::from(sign);
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{offset_hour:02}:{offset_minute:02}"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        super::print_settings::{Area, Size},
        cups::Value,
        *,
    };

    fn strings(values: &[&str]) -> Value {
        Value::Strings(values.iter().map(|value| (*value).to_owned()).collect())
    }

    #[test]
    fn maps_a_printer() {
        let printer = Attributes::from([
            ("printer-name", strings(&["kasir"])),
            ("printer-make-and-model", strings(&["EPSON TM-T88IV"])),
            ("device-uri", strings(&["ipp://10.0.0.2/ipp/print"])),
            ("printer-state", Value::Integer(5)),
            (
                "printer-state-reasons",
                strings(&["offline-report", "media-empty-error"]),
            ),
            ("printer-type", Value::Integer(0x0009_0004)),
            ("printer-is-shared", Value::Boolean(true)),
            ("queued-job-count", Value::Integer(2)),
        ]);
        let item = printer_item(&printer, Some("kasir")).unwrap();
        assert_eq!(decode_id(&item.id, "printer").unwrap(), "kasir");
        assert_eq!(item.driver_name.as_deref(), Some("EPSON TM-T88IV"));
        assert_eq!(item.job_count, Some(2));
        assert_eq!(item.printer_status, Some(0x91));
        assert_eq!(item.printer_type, Some(0));
        assert!(item.shared && item.is_default);
        assert!(!printer_item(&printer, None).unwrap().is_default);
        assert!(printer_item(&Attributes::default(), None).is_err());
    }

    #[test]
    fn maps_capabilities_to_windows_names() {
        let printer = Attributes::from([
            ("print-color-mode-default", strings(&["color"])),
            ("color-supported", Value::Boolean(true)),
            ("sides-default", strings(&["two-sided-long-edge"])),
            ("media-default", strings(&["iso_a4_210x297mm"])),
            (
                "multiple-document-handling-default",
                strings(&["separate-documents-uncollated-copies"]),
            ),
        ]);
        let capabilities = printer_capabilities("kasir", &printer);
        assert_eq!(capabilities.color, Some(true));
        assert_eq!(capabilities.collate, Some(false));
        assert_eq!(
            capabilities.duplexing_mode.as_deref(),
            Some("TwoSidedLongEdge")
        );
        assert_eq!(capabilities.paper_size.as_deref(), Some("A4"));

        let monochrome = Attributes::from([
            ("print-color-mode-default", strings(&["auto"])),
            ("color-supported", Value::Boolean(false)),
            ("media-default", strings(&["custom_80x297mm_80x297mm"])),
        ]);
        let capabilities = printer_capabilities("struk", &monochrome);
        assert_eq!(capabilities.color, Some(false));
        assert_eq!(capabilities.collate, None);
        assert_eq!(
            capabilities.paper_size.as_deref(),
            Some("custom_80x297mm_80x297mm")
        );
    }

    #[test]
    fn maps_a_job() {
        let job = Attributes::from([
            ("job-id", Value::Integer(42)),
            ("job-name", strings(&["struk.pdf"])),
            ("job-state", Value::Integer(5)),
            ("job-k-octets", Value::Integer(3)),
            ("job-impressions", Value::Integer(0)),
            ("job-media-sheets-completed", Value::Integer(1)),
            ("time-at-processing", Value::Integer(100)),
            ("job-printer-up-time", Value::Integer(103)),
            (
                "date-time-at-creation",
                Value::Date([0x07, 0xea, 12, 24, 9, 5, 7, 0, b'+', 8, 0]),
            ),
        ]);
        let job = print_job(&job, "kasir", Some(1)).unwrap();
        assert_eq!(decode_id(&job.id, "job").unwrap(), "kasir_@_42");
        assert_eq!(job.job_status, 16);
        assert_eq!(job.size, Some(3072));
        assert_eq!(job.total_pages, None);
        assert_eq!(job.pages_printed, Some(1));
        assert_eq!(job.job_time, Some(3000));
        assert_eq!(
            job.submitted_time.as_deref(),
            Some("2026-12-24T09:05:07+08:00")
        );

        let finished = Attributes::from([
            ("job-id", Value::Integer(42)),
            ("job-state", Value::Integer(9)),
            ("time-at-processing", Value::Integer(100)),
            ("time-at-completed", Value::Integer(102)),
            ("job-printer-up-time", Value::Integer(900)),
        ]);
        let finished = print_job(&finished, "kasir", None).unwrap();
        assert_eq!(finished.job_status, 128);
        assert_eq!(finished.job_time, Some(2000));
    }

    #[test]
    fn finds_trays_by_keyword_label_and_number() {
        let choice = |name: &str, label: Option<&str>| PrinterChoice {
            name: name.to_owned(),
            label: label.map(str::to_owned),
        };
        let trays = [choice("main", Some("Kaset Utama")), choice("tray-2", None)];
        assert_eq!(find_choice(&trays, "MAIN").as_deref(), Some("main"));
        assert_eq!(find_choice(&trays, "kaset utama").as_deref(), Some("main"));
        assert_eq!(find_choice(&trays, "2").as_deref(), Some("tray-2"));
        assert_eq!(find_choice(&trays, "3"), None);
    }

    #[test]
    fn selects_a_tray_through_media_col() {
        let size = Size {
            width: 595.0,
            height: 842.0,
        };
        let a4 = Media {
            name: "iso_a4_210x297mm".into(),
            dimensions: (21000, 29700),
            size,
            printable: Area {
                x: 0.0,
                y: 0.0,
                width: size.width,
                height: size.height,
            },
        };
        assert_eq!(
            media_option(&a4, None, None),
            (c"media", "iso_a4_210x297mm".to_owned())
        );
        assert_eq!(
            media_option(&a4, Some("tray-2"), Some("labels")),
            (
                c"media-col",
                "{media-size={x-dimension=21000 y-dimension=29700} media-source=tray-2 media-type=labels}".to_owned()
            )
        );
    }

    #[test]
    fn escapes_queue_names_in_uris() {
        assert_eq!(
            printer_uri("Kasir_1-a"),
            "ipp://localhost/printers/Kasir_1-a"
        );
        assert_eq!(
            printer_uri("50%é?"),
            "ipp://localhost/printers/50%25%C3%A9%3F"
        );
    }

    #[test]
    fn recognizes_queues_that_refuse_raw_data() {
        for uri in [
            "ipp://192.168.1.20/ipp/print",
            "ipps://printer.local:631/ipp/print",
            "dnssd://EPSON%20TM-m30._ipps._tcp.local./?uuid=1",
        ] {
            assert!(is_driverless(uri), "{uri}");
        }
        for uri in [
            "usb://EPSON/TM-T88IV?serial=1",
            "socket://192.168.1.20:9100",
            "dnssd://EPSON._pdl-datastream._tcp.local./",
            "ipp://server.local:631/printers/receipt",
            "dnssd://receipt%20%40%20server._ipp._tcp.local./cups?uuid=1",
        ] {
            assert!(!is_driverless(uri), "{uri}");
        }
    }

    #[test]
    fn unknown_printer_is_reported_as_such() {
        let name = "tauri-plugin-printer-does-not-exist";
        for result in [
            get_printer_by_name(name).map(drop),
            get_jobs(name).map(drop),
            print_pdf_data(Some(name), "JVBERi0xLjc=", "").map(drop),
        ] {
            assert!(
                matches!(&result, Err(Error::PrinterNotFound(found)) if found == name),
                "{result:?}"
            );
        }
    }
}
