//! macOS backend skeleton. Commands fail with `UnsupportedPlatform` until they
//! are implemented on top of CUPS; see docs/native-printing-plan.md, phase 1.

use std::path::Path;

use crate::{Error, PrintJob, PrintResult, PrinterCapabilities, PrinterItem, Result};

pub fn init() -> Result<()> {
    Ok(())
}

pub fn get_printers() -> Result<Vec<PrinterItem>> {
    unsupported()
}

pub fn get_printer(_id: &str) -> Result<PrinterItem> {
    unsupported()
}

pub fn get_printer_by_name(_name: &str) -> Result<PrinterItem> {
    unsupported()
}

pub fn get_default_printer() -> Result<Option<PrinterItem>> {
    unsupported()
}

pub fn set_default_printer(_name: &str) -> Result<PrinterItem> {
    unsupported()
}

pub fn get_printer_capabilities(_name: &str) -> Result<PrinterCapabilities> {
    unsupported()
}

pub fn get_jobs(_printer_name: &str) -> Result<Vec<PrintJob>> {
    unsupported()
}

pub fn get_job(_printer_name: &str, _job_id: i32) -> Result<PrintJob> {
    unsupported()
}

pub fn resume_job(_printer_name: &str, _job_id: i32) -> Result<PrintResult> {
    unsupported()
}

pub fn restart_job(_printer_name: &str, _job_id: i32) -> Result<PrintResult> {
    unsupported()
}

pub fn pause_job(_printer_name: &str, _job_id: i32) -> Result<PrintResult> {
    unsupported()
}

pub fn remove_job(_printer_name: &str, _job_id: i32) -> Result<PrintResult> {
    unsupported()
}

pub fn print_pdf(
    _printer_name: Option<&str>,
    _path: &Path,
    _settings: &str,
    _remove_after_print: bool,
) -> Result<PrintResult> {
    unsupported()
}

pub fn print_pdf_data(
    _printer_name: Option<&str>,
    _data: &str,
    _settings: &str,
) -> Result<PrintResult> {
    unsupported()
}

fn unsupported<T>() -> Result<T> {
    Err(Error::UnsupportedPlatform(std::env::consts::OS.into()))
}
