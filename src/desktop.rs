use std::{marker::PhantomData, path::Path};

use serde::de::DeserializeOwned;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

use crate::{
    PosConnection, PosPort, PrintJob, PrintResult, PrinterCapabilities, PrinterItem, Result,
};

#[cfg(any(target_os = "windows", target_os = "macos"))]
macro_rules! platform {
    ($method:ident($($argument:expr),* $(,)?)) => {
        crate::desktopapp::platform::$method($($argument),*)
    };
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
macro_rules! platform {
    ($method:ident($($argument:expr),* $(,)?)) => {{
        $(let _ = &$argument;)*
        Err(crate::Error::UnsupportedPlatform(std::env::consts::OS.into()))
    }};
}

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> Result<Printer<R>> {
    let ready: Result<()> = platform!(init());
    ready?;
    Ok(Printer {
        runtime: PhantomData,
    })
}

/// Rust-side access to the printer APIs.
///
/// Every method waits for the operating system. Call them from a worker thread,
/// for example with [`tauri::async_runtime::spawn_blocking`], because the
/// window stops responding while the main thread waits. The JavaScript API
/// already does this.
pub struct Printer<R: Runtime> {
    runtime: PhantomData<fn() -> R>,
}

impl<R: Runtime> Printer<R> {
    pub fn get_printers(&self) -> Result<Vec<PrinterItem>> {
        platform!(get_printers())
    }

    pub fn get_printer(&self, id: &str) -> Result<PrinterItem> {
        platform!(get_printer(id))
    }

    pub fn get_printer_by_name(&self, name: &str) -> Result<PrinterItem> {
        platform!(get_printer_by_name(name))
    }

    pub fn get_default_printer(&self) -> Result<Option<PrinterItem>> {
        platform!(get_default_printer())
    }

    pub fn set_default_printer(&self, name: &str) -> Result<PrinterItem> {
        platform!(set_default_printer(name))
    }

    pub fn get_printer_capabilities(&self, name: &str) -> Result<PrinterCapabilities> {
        platform!(get_printer_capabilities(name))
    }

    pub fn get_jobs(&self, printer_name: &str) -> Result<Vec<PrintJob>> {
        platform!(get_jobs(printer_name))
    }

    pub fn get_job(&self, printer_name: &str, job_id: i32) -> Result<PrintJob> {
        platform!(get_job(printer_name, job_id))
    }

    pub fn resume_job(&self, printer_name: &str, job_id: i32) -> Result<PrintResult> {
        platform!(resume_job(printer_name, job_id))
    }

    pub fn restart_job(&self, printer_name: &str, job_id: i32) -> Result<PrintResult> {
        platform!(restart_job(printer_name, job_id))
    }

    pub fn pause_job(&self, printer_name: &str, job_id: i32) -> Result<PrintResult> {
        platform!(pause_job(printer_name, job_id))
    }

    pub fn remove_job(&self, printer_name: &str, job_id: i32) -> Result<PrintResult> {
        platform!(remove_job(printer_name, job_id))
    }

    pub fn print_pdf(
        &self,
        printer_name: Option<&str>,
        path: &Path,
        settings: &str,
        remove_after_print: bool,
    ) -> Result<PrintResult> {
        platform!(print_pdf(printer_name, path, settings, remove_after_print))
    }

    pub fn print_pdf_data(
        &self,
        printer_name: Option<&str>,
        data: &str,
        settings: &str,
    ) -> Result<PrintResult> {
        platform!(print_pdf_data(printer_name, data, settings))
    }

    /// Lists serial ports and paired Bluetooth devices. These are not
    /// necessarily printers, so let the user choose.
    pub fn get_pos_ports(&self) -> Result<Vec<PosPort>> {
        platform!(get_pos_ports())
    }

    /// Sends commands in the printer's own language, such as ESC/POS, unchanged.
    ///
    /// Do not simply repeat a failed call: part of the data may have printed.
    pub fn print_raw(
        &self,
        connection: &PosConnection,
        data: &[u8],
        job_name: Option<&str>,
    ) -> Result<PrintResult> {
        platform!(print_raw(connection, data, job_name))
    }
}
