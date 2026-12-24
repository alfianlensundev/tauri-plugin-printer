//! Raw print jobs through the Windows spooler.

use std::{ffi::c_void, io, ptr};

use crate::{Error, Result};

type Handle = *mut c_void;

#[repr(C)]
struct DocInfo1 {
    name: *const u16,
    output_file: *const u16,
    data_type: *const u16,
}

#[link(name = "winspool")]
extern "system" {
    fn GetDefaultPrinterW(name: *mut u16, length: *mut u32) -> i32;
    fn OpenPrinterW(name: *const u16, printer: *mut Handle, defaults: *const c_void) -> i32;
    fn StartDocPrinterW(printer: Handle, level: u32, info: *const DocInfo1) -> u32;
    fn StartPagePrinter(printer: Handle) -> i32;
    fn WritePrinter(printer: Handle, data: *const c_void, length: u32, written: *mut u32) -> i32;
    fn EndPagePrinter(printer: Handle) -> i32;
    fn EndDocPrinter(printer: Handle) -> i32;
    fn AbortPrinter(printer: Handle) -> i32;
    fn ClosePrinter(printer: Handle) -> i32;
}

struct Printer(Handle);

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: the handle came from `OpenPrinterW` and is closed only here.
        unsafe { ClosePrinter(self.0) };
    }
}

pub fn print_raw_job(printer: Option<&str>, title: &str, data: &[u8]) -> Result<()> {
    let (name, name_utf16) = match printer {
        Some(name) => (name.to_owned(), utf16(name)?),
        None => {
            let name = default_printer()?;
            (String::from_utf16_lossy(&name), {
                let mut name = name;
                name.push(0);
                name
            })
        }
    };
    let mut handle = ptr::null_mut();
    // SAFETY: the name is null-terminated and `handle` is writable.
    if unsafe { OpenPrinterW(name_utf16.as_ptr(), &mut handle, ptr::null()) } == 0 {
        return Err(Error::PrinterNotFound(name));
    }
    let printer = Printer(handle);

    let title = utf16(title)?;
    let data_type = utf16("RAW")?;
    let info = DocInfo1 {
        name: title.as_ptr(),
        output_file: ptr::null(),
        data_type: data_type.as_ptr(),
    };
    // SAFETY: the handle is open, and `info` and its strings outlive the call.
    check(unsafe { StartDocPrinterW(printer.0, 1, &info) } != 0)?;
    let result = write_page(&printer, data);
    // SAFETY: the handle is open and has a started document.
    unsafe {
        if result.is_err() {
            // Do not print half a receipt.
            AbortPrinter(printer.0);
            return result;
        }
        check(EndDocPrinter(printer.0) != 0)
    }
}

fn write_page(printer: &Printer, data: &[u8]) -> Result<()> {
    // SAFETY: the handle is open and has a started document.
    check(unsafe { StartPagePrinter(printer.0) } != 0)?;
    for chunk in data.chunks(64 * 1024) {
        let mut rest = chunk;
        while !rest.is_empty() {
            let mut written = 0;
            // SAFETY: the pointer and length describe `rest`.
            check(
                unsafe {
                    WritePrinter(
                        printer.0,
                        rest.as_ptr().cast(),
                        rest.len() as u32,
                        &mut written,
                    )
                } != 0,
            )?;
            if written == 0 {
                return Err(Error::CommandFailed("the spooler accepted no data".into()));
            }
            rest = &rest[(written as usize).min(rest.len())..];
        }
    }
    // SAFETY: as above.
    check(unsafe { EndPagePrinter(printer.0) } != 0)
}

/// The name without its terminating null.
fn default_printer() -> Result<Vec<u16>> {
    let missing = || Error::PrinterNotFound("no default printer is set".into());
    let mut length = 0;
    // SAFETY: without a buffer the call only reports the length it needs.
    unsafe { GetDefaultPrinterW(ptr::null_mut(), &mut length) };
    if length == 0 {
        return Err(missing());
    }
    let mut name = vec![0; length as usize];
    // SAFETY: `name` has room for `length` characters.
    if unsafe { GetDefaultPrinterW(name.as_mut_ptr(), &mut length) } == 0 {
        return Err(missing());
    }
    name.truncate(name.iter().position(|unit| *unit == 0).unwrap_or(0));
    Ok(name)
}

fn check(succeeded: bool) -> Result<()> {
    if succeeded {
        Ok(())
    } else {
        Err(io::Error::last_os_error().into())
    }
}

fn utf16(value: &str) -> Result<Vec<u16>> {
    if value.contains('\0') {
        return Err(Error::InvalidInput(
            "text cannot contain a null character".into(),
        ));
    }
    Ok(value.encode_utf16().chain([0]).collect())
}
