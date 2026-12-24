//! Printers, queues, and raw jobs through the Windows spooler.

use std::slice;

use base64::{engine::general_purpose, Engine as _};
use sysinfo::System;
use windows::{
    core::{Error as WindowsError, Result as WindowsResult, BOOL, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PRINTER_NAME, FILETIME, SYSTEMTIME},
        Graphics::Printing::{
            AbortPrinter, ClosePrinter, EndDocPrinter, EndPagePrinter, EnumJobsW, EnumPrintersW,
            GetDefaultPrinterW, GetJobW, GetPrinterDriverW, GetPrinterW, OpenPrinterW,
            SetDefaultPrinterW, SetJobW, StartDocPrinterW, StartPagePrinter, WritePrinter,
            DOC_INFO_1W, DRIVER_INFO_2W, JOB_INFO_2W, PRINTER_ATTRIBUTE_NETWORK,
            PRINTER_ATTRIBUTE_SHARED, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_HANDLE,
            PRINTER_INFO_2W,
        },
        System::Time::{SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime},
    },
};

use crate::{desktopapp::input::require_non_empty, Error, PrintJob, PrinterItem, Result};

/// `FILETIME` counts in steps of 100 nanoseconds.
const FILETIME_UNITS_PER_MINUTE: i64 = 60 * 10_000_000;

/// An open connection to one printer.
pub struct Printer {
    handle: PRINTER_HANDLE,
    name: String,
}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: the handle came from `OpenPrinterW` and is closed only here.
        let _ = unsafe { ClosePrinter(self.handle) };
    }
}

impl Printer {
    pub fn open(name: &str) -> Result<Self> {
        // Without a name, Windows would open the print server itself.
        require_non_empty(name, "printer name")?;
        let mut handle = PRINTER_HANDLE::default();
        // SAFETY: the name is null-terminated and `handle` is writable.
        unsafe { OpenPrinterW(&wide(name)?, &mut handle, None) }.map_err(|error| {
            if error.code() == ERROR_INVALID_PRINTER_NAME.to_hresult() {
                Error::PrinterNotFound(name.to_owned())
            } else {
                failed(&format!("cannot open printer {name}"), error)
            }
        })?;
        Ok(Self {
            handle,
            name: name.to_owned(),
        })
    }

    /// Opens the default printer if there is no name.
    pub fn open_or_default(name: Option<&str>) -> Result<Self> {
        match name.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => Self::open(name),
            None => Self::open(
                &default_printer()
                    .ok_or_else(|| Error::PrinterNotFound("no default printer is set".into()))?,
            ),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn handle(&self) -> PRINTER_HANDLE {
        self.handle
    }

    pub fn item(&self) -> Result<PrinterItem> {
        // SAFETY: `query` passes a buffer that is large enough and aligned.
        let buffer = query(|buffer, needed| unsafe { GetPrinterW(self.handle, 2, buffer, needed) })
            .map_err(|error| failed(&format!("cannot read printer {}", self.name), error))?;
        let default = default_printer();
        // SAFETY: a successful call fills in one structure, whose strings point
        // into the same buffer.
        unsafe { printer_item(&*buffer.as_ptr().cast(), default.as_deref()) }
    }

    pub fn jobs(&self) -> Result<Vec<PrintJob>> {
        let mut count = 0;
        // SAFETY: `query` passes a buffer that is large enough and aligned.
        let buffer = query(|buffer, needed| unsafe {
            EnumJobsW(self.handle, 0, u32::MAX, 2, buffer, needed, &mut count)
        })
        .map_err(|error| failed(&format!("cannot read the queue of {}", self.name), error))?;
        // SAFETY: as in `item`, with `count` structures.
        let jobs: &[JOB_INFO_2W] = unsafe { structures(&buffer, count) };
        Ok(jobs
            .iter()
            .map(|job| unsafe { print_job(job, &self.name) })
            .collect())
    }

    pub fn job(&self, id: i32) -> Result<PrintJob> {
        // SAFETY: `query` passes a buffer that is large enough and aligned.
        let buffer = query(|buffer, needed| unsafe {
            checked(GetJobW(self.handle, id as u32, 2, buffer, needed))
        })
        .map_err(|error| {
            failed(
                &format!("print job {id} was not found on {}", self.name),
                error,
            )
        })?;
        // SAFETY: as in `item`.
        Ok(unsafe { print_job(&*buffer.as_ptr().cast(), &self.name) })
    }

    /// `command` is one of the `JOB_CONTROL_*` values.
    pub fn control_job(&self, id: i32, command: u32) -> Result<()> {
        // SAFETY: the handle is open; level 0 takes no job data.
        checked(unsafe { SetJobW(self.handle, id as u32, 0, None, command) })
            .map_err(|error| failed(&format!("cannot change print job {id}"), error))
    }

    /// Data type that reaches the printer unchanged. Version 4 drivers would
    /// try to interpret `RAW` data as an XPS document.
    fn raw_data_type(&self) -> &'static str {
        // SAFETY: `query` passes a buffer that is large enough and aligned.
        let driver = query(|buffer, needed| unsafe {
            checked(GetPrinterDriverW(
                self.handle,
                PCWSTR::null(),
                2,
                buffer,
                needed,
            ))
        });
        // SAFETY: a successful call fills in one structure.
        let version = driver
            .map(|buffer| unsafe { (*buffer.as_ptr().cast::<DRIVER_INFO_2W>()).cVersion })
            .unwrap_or_default();
        if version == 4 {
            "XPS_PASS"
        } else {
            "RAW"
        }
    }

    /// Queues data that is already in the printer's own language. `output` is
    /// a file that receives it instead of the printer.
    fn print_raw(&self, title: &str, data: &[u8], output: Option<&str>) -> Result<()> {
        let stopped = |error| failed("the print job was not accepted", error);
        let title = wide(title)?;
        let data_type = HSTRING::from(self.raw_data_type());
        let output = output.map(wide).transpose()?;
        // The structure is only read, although its strings are declared mutable.
        let text = |value: &HSTRING| PWSTR(value.as_ptr().cast_mut());
        let info = DOC_INFO_1W {
            pDocName: text(&title),
            pOutputFile: output.as_ref().map_or(PWSTR::null(), text),
            pDatatype: text(&data_type),
        };
        // SAFETY: the handle is open, and `info` and its strings outlive the call.
        if unsafe { StartDocPrinterW(self.handle, 1, &info) } == 0 {
            return Err(stopped(WindowsError::from_thread()));
        }
        let result = self.write_page(data).and_then(|()| {
            // SAFETY: the handle is open and has a started document.
            checked(unsafe { EndDocPrinter(self.handle) })
        });
        result.map_err(|error| {
            // Do not print half a receipt.
            // SAFETY: the handle is open.
            let _ = unsafe { AbortPrinter(self.handle) };
            stopped(error)
        })
    }

    fn write_page(&self, data: &[u8]) -> WindowsResult<()> {
        // SAFETY: the handle is open and has a started document.
        checked(unsafe { StartPagePrinter(self.handle) })?;
        for chunk in data.chunks(64 * 1024) {
            let mut rest = chunk;
            while !rest.is_empty() {
                let mut written = 0;
                // SAFETY: the pointer and length describe `rest`.
                checked(unsafe {
                    WritePrinter(
                        self.handle,
                        rest.as_ptr().cast(),
                        rest.len() as u32,
                        &mut written,
                    )
                })?;
                if written == 0 {
                    return Err(WindowsError::new(
                        windows::Win32::Foundation::E_FAIL,
                        "the spooler accepted no data",
                    ));
                }
                rest = &rest[(written as usize).min(rest.len())..];
            }
        }
        // SAFETY: as above.
        checked(unsafe { EndPagePrinter(self.handle) })
    }
}

pub fn print_raw_job(printer: Option<&str>, title: &str, data: &[u8]) -> Result<()> {
    Printer::open_or_default(printer)?.print_raw(title, data, None)
}

/// Installed printers and connections to print servers.
pub fn printers() -> Result<Vec<PrinterItem>> {
    let mut count = 0;
    // SAFETY: `query` passes a buffer that is large enough and aligned.
    let buffer = query(|buffer, needed| unsafe {
        EnumPrintersW(
            PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS,
            PCWSTR::null(),
            2,
            buffer,
            needed,
            &mut count,
        )
    })
    .map_err(|error| failed("cannot list the printers", error))?;
    let default = default_printer();
    // SAFETY: as in `Printer::item`, with `count` structures.
    let printers: &[PRINTER_INFO_2W] = unsafe { structures(&buffer, count) };
    printers
        .iter()
        .map(|printer| unsafe { printer_item(printer, default.as_deref()) })
        .collect()
}

pub fn default_printer() -> Option<String> {
    let mut length = 0;
    // SAFETY: without a buffer the call only reports the length it needs.
    let _ = unsafe { GetDefaultPrinterW(None, &mut length) };
    let mut name = vec![0_u16; length as usize];
    if name.is_empty() {
        return None;
    }
    // SAFETY: `name` has room for `length` characters.
    unsafe { GetDefaultPrinterW(Some(PWSTR(name.as_mut_ptr())), &mut length) }
        .as_bool()
        .then(|| until_null(&name))
}

pub fn set_default_printer(name: &str) -> Result<()> {
    // SAFETY: the name is null-terminated.
    checked(unsafe { SetDefaultPrinterW(&wide(name)?) })
        .map_err(|error| failed(&format!("cannot make {name} the default printer"), error))
}

/// Adds what was attempted to the message of the system.
pub fn failed(what: &str, error: WindowsError) -> Error {
    let message = error.message();
    Error::CommandFailed(if message.is_empty() {
        format!("{what}: error {}", error.code())
    } else {
        format!("{what}: {}", message.trim_end())
    })
}

pub fn checked(succeeded: BOOL) -> WindowsResult<()> {
    succeeded.ok()
}

/// A null-terminated string for the system.
pub fn wide(value: &str) -> Result<HSTRING> {
    if value.contains('\0') {
        return Err(Error::InvalidInput(
            "text cannot contain a null character".into(),
        ));
    }
    Ok(HSTRING::from(value))
}

/// Text in a fixed-size field, which has no terminator if it fills the field.
pub fn until_null(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&text[..end.unwrap_or(text.len())])
}

/// Repeats a call with a larger buffer until its result fits. The buffer is
/// made of `u64`, because the structures in it contain pointers.
fn query(
    mut call: impl FnMut(Option<&mut [u8]>, &mut u32) -> WindowsResult<()>,
) -> WindowsResult<Vec<u64>> {
    let mut buffer: Vec<u64> = Vec::new();
    loop {
        let size = buffer.len() * size_of::<u64>();
        // SAFETY: the bytes are exactly those of the initialized buffer.
        let bytes = unsafe { slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), size) };
        let mut needed = 0;
        match call((size > 0).then_some(bytes), &mut needed) {
            // The queue may have grown since the size was reported.
            Err(error)
                if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
                    && needed as usize > size =>
            {
                buffer = vec![0; (needed as usize).div_ceil(size_of::<u64>())];
            }
            result => return result.map(|()| buffer),
        }
    }
}

/// # Safety
///
/// The buffer must start with `count` structures of this type.
unsafe fn structures<T>(buffer: &[u64], count: u32) -> &[T] {
    if count == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(buffer.as_ptr().cast(), count as usize) }
    }
}

/// # Safety
///
/// The pointer must be null or point to a null-terminated string.
unsafe fn text(value: PWSTR) -> Option<String> {
    (!value.is_null()).then(|| String::from_utf16_lossy(unsafe { value.as_wide() }))
}

/// # Safety
///
/// The strings of the structure must be valid.
unsafe fn printer_item(printer: &PRINTER_INFO_2W, default: Option<&str>) -> Result<PrinterItem> {
    let name = unsafe { text(printer.pPrinterName) }
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::InvalidInput("printer response did not contain a name".into()))?;
    let shared = printer.Attributes & PRINTER_ATTRIBUTE_SHARED != 0;
    let connection = printer.Attributes & PRINTER_ATTRIBUTE_NETWORK != 0;
    Ok(PrinterItem {
        id: general_purpose::STANDARD.encode(name.as_bytes()),
        is_default: default.is_some_and(|default| default.eq_ignore_ascii_case(&name)),
        name,
        driver_name: unsafe { text(printer.pDriverName) },
        job_count: Some(printer.cJobs as i32),
        print_processor: unsafe { text(printer.pPrintProcessor) },
        port_name: unsafe { text(printer.pPortName) },
        // Never null, so that applications see the same as in version 2.0.
        share_name: Some(unsafe { text(printer.pShareName) }.unwrap_or_default()),
        computer_name: unsafe { text(printer.pServerName) }
            .map(|server| server.trim_start_matches('\\').to_owned())
            .filter(|server| !server.is_empty())
            .or_else(|| (!shared).then(System::host_name).flatten()),
        printer_status: Some(printer.Status as i32),
        shared,
        // 0 is a local queue, 1 a connection to a print server.
        printer_type: Some(connection.into()),
        priority: Some(printer.Priority as i32),
    })
}

/// # Safety
///
/// The strings of the structure must be valid.
unsafe fn print_job(job: &JOB_INFO_2W, printer: &str) -> PrintJob {
    let printer_name = unsafe { text(job.pPrinterName) }.unwrap_or_else(|| printer.to_owned());
    PrintJob {
        id: general_purpose::STANDARD.encode(format!("{printer_name}_@_{}", job.JobId)),
        job_id: job.JobId as i32,
        document_name: unsafe { text(job.pDocument) },
        total_pages: Some(job.TotalPages as i32),
        position: Some(job.Position as i32),
        size: Some(job.Size.into()),
        username: unsafe { text(job.pUserName) },
        pages_printed: Some(job.PagesPrinted as i32),
        job_time: Some(job.Time.into()),
        computer_name: unsafe { text(job.pMachineName) }
            .map(|computer| computer.trim_start_matches('\\').to_owned())
            .filter(|computer| !computer.is_empty()),
        data_type: unsafe { text(job.pDatatype) },
        printer_name,
        priority: Some(job.Priority as i32),
        submitted_time: local_time(&job.Submitted),
        job_status: job.Status as i32,
    }
}

/// Formats a UTC time as ISO 8601 in the time zone of the computer.
fn local_time(utc: &SYSTEMTIME) -> Option<String> {
    let mut local = SYSTEMTIME::default();
    // SAFETY: both structures are valid, and no zone means the current one.
    unsafe { SystemTimeToTzSpecificLocalTime(None, utc, &mut local) }.ok()?;
    let units = |time: &SYSTEMTIME| {
        let mut units = FILETIME::default();
        // SAFETY: both structures are valid.
        unsafe { SystemTimeToFileTime(time, &mut units) }.ok()?;
        Some((i64::from(units.dwHighDateTime) << 32) | i64::from(units.dwLowDateTime))
    };
    Some(iso_time(
        &local,
        (units(&local)? - units(utc)?) / FILETIME_UNITS_PER_MINUTE,
    ))
}

fn iso_time(time: &SYSTEMTIME, offset_minutes: i64) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}0000{}{:02}:{:02}",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds,
        if offset_minutes < 0 { '-' } else { '+' },
        offset_minutes.abs() / 60,
        offset_minutes.abs() % 60,
    )
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process, process::Command, thread, time::Duration};

    use serde_json::Value;
    use windows::Win32::Graphics::Printing::{
        JOB_CONTROL_DELETE, JOB_CONTROL_PAUSE, JOB_CONTROL_RESUME, JOB_STATUS_PAUSED,
    };

    use super::*;

    const PDF_PRINTER: &str = "Microsoft Print to PDF";

    #[test]
    fn formats_a_time_with_its_offset() {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDay: 5,
            wHour: 7,
            wMinute: 8,
            wSecond: 9,
            wMilliseconds: 12,
            ..SYSTEMTIME::default()
        };
        assert_eq!(iso_time(&time, 420), "2026-03-05T07:08:09.0120000+07:00");
        assert_eq!(iso_time(&time, -210), "2026-03-05T07:08:09.0120000-03:30");
        assert!(local_time(&time).is_some());
        assert_eq!(local_time(&SYSTEMTIME::default()), None);
    }

    #[test]
    fn reads_text_in_a_fixed_size_field() {
        let text: Vec<u16> = "A4\0junk".encode_utf16().collect();
        assert_eq!(until_null(&text), "A4");
        assert_eq!(until_null(&text[..2]), "A4");
    }

    #[test]
    fn reports_a_missing_printer() {
        assert!(matches!(
            Printer::open("No such printer"),
            Err(Error::PrinterNotFound(_))
        ));
        assert!(matches!(Printer::open(" "), Err(Error::InvalidInput(_))));
    }

    fn powershell(script: &str) -> Value {
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn assert_same(ours: Value, theirs: &Value, fields: &[(&str, &str)]) {
        for (our_field, their_field) in fields {
            assert_eq!(ours[our_field], theirs[their_field], "{our_field}");
        }
    }

    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn lists_the_printers() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let printers = printers().unwrap();
        assert!(printers.iter().any(|printer| printer.name == PDF_PRINTER));
        let default = printers.iter().find(|printer| printer.is_default);
        assert_eq!(
            default.map(|printer| printer.name.clone()),
            default_printer()
        );
        if let Some(default) = default {
            assert_eq!(Printer::open_or_default(None).unwrap().name(), default.name);
        }
    }

    /// This printer has a version 4 driver, for which `RAW` is not enough.
    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn passes_raw_data_through_unchanged() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let printer = Printer::open(PDF_PRINTER).unwrap();
        let output = env::temp_dir().join(format!("tpp-{}-raw.bin", process::id()));
        let data: Vec<u8> = (0..100_000_u32).map(|value| value as u8).collect();
        printer.print_raw("Struk", &data, output.to_str()).unwrap();
        // The spooler writes the file after the job was handed over.
        let mut received = Vec::new();
        for _ in 0..50 {
            thread::sleep(Duration::from_millis(100));
            received = fs::read(&output).unwrap_or_default();
            if received.len() >= data.len() {
                break;
            }
        }
        let _ = fs::remove_file(&output);
        assert!(received == data);
    }

    /// Version 2.0 read everything with these commands.
    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer and PowerShell"]
    fn agrees_with_powershell() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let printer = Printer::open(PDF_PRINTER).unwrap();
        let theirs = powershell(&format!(
            "$p = Get-Printer -Name '{PDF_PRINTER}'; $c = Get-PrintConfiguration -PrinterName $p.Name; \
             [PSCustomObject]@{{ Printer = $p | Select-Object Name, DriverName, JobCount, PrintProcessor, \
             PortName, ShareName, PrinterStatus, Shared, Type, Priority; Color = $c.Color; Collate = $c.Collate; \
             Duplex = $c.DuplexingMode.ToString(); Paper = $c.PaperSize.ToString() }} | ConvertTo-Json -Depth 3"
        ));
        assert_same(
            serde_json::to_value(printer.item().unwrap()).unwrap(),
            &theirs["Printer"],
            &[
                ("name", "Name"),
                ("driver_name", "DriverName"),
                ("print_processor", "PrintProcessor"),
                ("port_name", "PortName"),
                ("share_name", "ShareName"),
                ("printer_status", "PrinterStatus"),
                ("shared", "Shared"),
                ("printer_type", "Type"),
                ("priority", "Priority"),
            ],
        );
        let capabilities = super::super::device::capabilities(&printer).unwrap();
        assert_same(
            serde_json::to_value(capabilities).unwrap(),
            &theirs,
            &[
                ("color", "Color"),
                ("collate", "Collate"),
                ("duplexing_mode", "Duplex"),
                ("paper_size", "Paper"),
            ],
        );
    }

    /// Keeps a job in the queue that is never completed, so nothing is printed.
    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer and PowerShell"]
    fn manages_a_job_like_powershell() {
        let _turn = crate::desktopapp::windows::printer_turn();
        let printer = Printer::open(PDF_PRINTER).unwrap();
        let output = env::temp_dir().join(format!("tpp-{}-queue.pdf", process::id()));
        let (title, file) = (
            wide("Struk – 1042").unwrap(),
            wide(output.to_str().unwrap()).unwrap(),
        );
        let info = DOC_INFO_1W {
            pDocName: PWSTR(title.as_ptr().cast_mut()),
            pOutputFile: PWSTR(file.as_ptr().cast_mut()),
            pDatatype: PWSTR::null(),
        };
        let id = unsafe { StartDocPrinterW(printer.handle(), 1, &info) } as i32;
        assert!(id > 0);
        let paused = || printer.job(id).unwrap().job_status as u32 & JOB_STATUS_PAUSED != 0;
        printer.control_job(id, JOB_CONTROL_PAUSE).unwrap();
        assert!(paused());
        printer.control_job(id, JOB_CONTROL_RESUME).unwrap();
        assert!(!paused());
        printer.control_job(id, JOB_CONTROL_PAUSE).unwrap();
        printer.write_page(b"%PDF-").unwrap();

        let ours = printer.job(id).unwrap();
        let listed = printer.jobs().unwrap();
        let theirs = powershell(&format!(
            "$j = Get-PrintJob -PrinterName '{PDF_PRINTER}' -ID {id}; [PSCustomObject]@{{ \
             DocumentName=$j.DocumentName; Id=$j.Id; TotalPages=$j.TotalPages; Position=$j.Position; \
             Size=$j.Size; UserName=$j.UserName; PagesPrinted=$j.PagesPrinted; JobTime=$j.JobTime; \
             ComputerName=$j.ComputerName; Datatype=$j.Datatype; PrinterName=$j.PrinterName; \
             Priority=$j.Priority; SubmittedTime=$j.SubmittedTime.ToString('o'); \
             JobStatus=[int]$j.JobStatus }} | ConvertTo-Json"
        ));
        let removed = printer.control_job(id, JOB_CONTROL_DELETE);
        // Ending the document instead would wait until the job is resumed.
        let _ = unsafe { AbortPrinter(printer.handle()) };
        let _ = fs::remove_file(&output);
        removed.unwrap();
        assert!(printer.job(id).is_err());
        assert_eq!(ours.document_name.as_deref(), Some("Struk – 1042"));

        assert!(listed.iter().any(|job| job.job_id == id));
        assert_ne!(ours.job_status as u32 & JOB_STATUS_PAUSED, 0);
        assert_same(
            serde_json::to_value(ours).unwrap(),
            &theirs,
            &[
                ("job_id", "Id"),
                ("total_pages", "TotalPages"),
                ("position", "Position"),
                ("size", "Size"),
                ("username", "UserName"),
                ("pages_printed", "PagesPrinted"),
                ("job_time", "JobTime"),
                ("data_type", "Datatype"),
                ("printer_name", "PrinterName"),
                ("priority", "Priority"),
                ("submitted_time", "SubmittedTime"),
                ("job_status", "JobStatus"),
            ],
        );
    }
}
