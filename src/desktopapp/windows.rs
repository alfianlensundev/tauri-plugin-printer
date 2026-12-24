//! Windows backend, built on the spooler for the queues, `Windows.Data.Pdf` for
//! the documents, and GDI for printing them.

mod bluetooth;
mod device;
mod document;
mod spooler;

use std::{fs, path::Path};

use base64::{engine::general_purpose, Engine as _};
use windows::Win32::Graphics::Printing::{
    JOB_CONTROL_DELETE, JOB_CONTROL_PAUSE, JOB_CONTROL_RESTART, JOB_CONTROL_RESUME,
};

use self::spooler::Printer;
pub use self::{bluetooth::bluetooth_ports, spooler::print_raw_job};
pub use super::pos::{get_pos_ports, print_raw};
use super::{
    input::{decode_id, validate_job_id, validate_pdf_bytes},
    print_settings::PrintSettings,
};
use crate::{Error, PrintJob, PrintResult, PrinterCapabilities, PrinterItem, Result};

pub fn init() -> Result<()> {
    Ok(())
}

pub fn get_printers() -> Result<Vec<PrinterItem>> {
    spooler::printers()
}

pub fn get_printer(id: &str) -> Result<PrinterItem> {
    get_printer_by_name(&decode_id(id, "printer")?)
}

pub fn get_printer_by_name(name: &str) -> Result<PrinterItem> {
    Printer::open(name)?.item()
}

pub fn get_default_printer() -> Result<Option<PrinterItem>> {
    match spooler::default_printer().map(|name| get_printer_by_name(&name)) {
        // The saved default may name a printer that was removed since.
        None | Some(Err(Error::PrinterNotFound(_))) => Ok(None),
        Some(printer) => printer.map(Some),
    }
}

pub fn set_default_printer(name: &str) -> Result<PrinterItem> {
    get_printer_by_name(name)?;
    spooler::set_default_printer(name)?;
    get_printer_by_name(name)
}

pub fn get_printer_capabilities(name: &str) -> Result<PrinterCapabilities> {
    device::capabilities(&Printer::open(name)?)
}

pub fn get_jobs(printer_name: &str) -> Result<Vec<PrintJob>> {
    Printer::open(printer_name)?.jobs()
}

pub fn get_job(printer_name: &str, job_id: i32) -> Result<PrintJob> {
    validate_job_id(job_id)?;
    Printer::open(printer_name)?.job(job_id)
}

pub fn resume_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(JOB_CONTROL_RESUME, "resumed", printer_name, job_id)
}

pub fn restart_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(JOB_CONTROL_RESTART, "restarted", printer_name, job_id)
}

pub fn pause_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(JOB_CONTROL_PAUSE, "paused", printer_name, job_id)
}

pub fn remove_job(printer_name: &str, job_id: i32) -> Result<PrintResult> {
    run_job_action(JOB_CONTROL_DELETE, "removed", printer_name, job_id)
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
    let title = settings.title.as_deref().unwrap_or(title);
    document::print(printer_name, title, pdf, &settings, None)?;
    Ok(PrintResult {
        success: true,
        message: "Print job submitted".into(),
    })
}

fn run_job_action(
    command: u32,
    verb: &str,
    printer_name: &str,
    job_id: i32,
) -> Result<PrintResult> {
    validate_job_id(job_id)?;
    let printer = Printer::open(printer_name)?;
    // Says that the job is missing, instead of that it cannot be changed.
    printer.job(job_id)?;
    printer.control_job(job_id, command)?;
    Ok(PrintResult {
        success: true,
        message: format!("Print job {verb}"),
    })
}

/// Tests that use the real printer take turns, because they share its queue.
#[cfg(test)]
fn printer_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
