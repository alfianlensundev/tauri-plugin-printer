//! Small safe wrapper around the parts of the system libcups we need.
//!
//! Every call uses the default connection (`http == NULL`), which libcups keeps
//! per thread, as it does the last error. That makes the wrapper safe to use
//! from any worker thread.

use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_uint, c_void, CStr, CString},
    ptr::{null, null_mut, NonNull},
};

use crate::{
    desktopapp::print_settings::{Area, Size},
    Error, Result,
};

/// Points per hundredth of a millimeter, the unit of `cups_size_t`.
const POINTS_PER_UNIT: f64 = 72.0 / 2540.0;
const FIRST_ERROR_STATUS: c_int = 0x0400;
const STATUS_NOT_FOUND: c_int = 0x0406;
const HTTP_CONTINUE: c_int = 100;

mod ffi {
    use super::*;

    #[repr(C)]
    pub struct Http {
        _private: [u8; 0],
    }
    #[repr(C)]
    pub struct Ipp {
        _private: [u8; 0],
    }
    #[repr(C)]
    pub struct Attribute {
        _private: [u8; 0],
    }
    #[repr(C)]
    pub struct DestInfo {
        _private: [u8; 0],
    }
    #[repr(C)]
    pub struct CupsOption {
        pub name: *mut c_char,
        pub value: *mut c_char,
    }
    #[repr(C)]
    pub struct Dest {
        pub name: *mut c_char,
        pub instance: *mut c_char,
        pub is_default: c_int,
        pub num_options: c_int,
        pub options: *mut CupsOption,
    }
    #[repr(C)]
    pub struct MediaSize {
        pub media: [c_char; 128],
        pub width: c_int,
        pub length: c_int,
        pub bottom: c_int,
        pub left: c_int,
        pub right: c_int,
        pub top: c_int,
    }

    pub type PasswordCallback = extern "C" fn(
        *const c_char,
        *mut Http,
        *const c_char,
        *const c_char,
        *mut c_void,
    ) -> *const c_char;

    #[link(name = "cups")]
    extern "C" {
        pub fn cupsUser() -> *const c_char;
        pub fn cupsLastError() -> c_int;
        pub fn cupsLastErrorString() -> *const c_char;
        pub fn cupsSetPasswordCB2(callback: Option<PasswordCallback>, data: *mut c_void);
        pub fn cupsDoRequest(
            http: *mut Http,
            request: *mut Ipp,
            resource: *const c_char,
        ) -> *mut Ipp;

        pub fn cupsGetDefault2(http: *mut Http) -> *const c_char;
        pub fn cupsGetDests2(http: *mut Http, dests: *mut *mut Dest) -> c_int;
        pub fn cupsSetDests2(http: *mut Http, count: c_int, dests: *mut Dest) -> c_int;
        pub fn cupsGetDest(
            name: *const c_char,
            instance: *const c_char,
            count: c_int,
            dests: *mut Dest,
        ) -> *mut Dest;
        pub fn cupsSetDefaultDest(
            name: *const c_char,
            instance: *const c_char,
            count: c_int,
            dests: *mut Dest,
        );
        pub fn cupsFreeDests(count: c_int, dests: *mut Dest);
        pub fn cupsGetNamedDest(
            http: *mut Http,
            name: *const c_char,
            instance: *const c_char,
        ) -> *mut Dest;

        pub fn cupsCopyDestInfo(http: *mut Http, dest: *mut Dest) -> *mut DestInfo;
        pub fn cupsFreeDestInfo(info: *mut DestInfo);
        pub fn cupsCheckDestSupported(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            option: *const c_char,
            value: *const c_char,
        ) -> c_int;
        pub fn cupsFindDestSupported(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            option: *const c_char,
        ) -> *mut Attribute;
        pub fn cupsLocalizeDestValue(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            option: *const c_char,
            value: *const c_char,
        ) -> *const c_char;
        pub fn cupsGetDestMediaDefault(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            flags: c_uint,
            size: *mut MediaSize,
        ) -> c_int;
        pub fn cupsGetDestMediaCount(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            flags: c_uint,
        ) -> c_int;
        pub fn cupsGetDestMediaByIndex(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            index: c_int,
            flags: c_uint,
            size: *mut MediaSize,
        ) -> c_int;
        pub fn cupsGetDestMediaByName(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            media: *const c_char,
            flags: c_uint,
            size: *mut MediaSize,
        ) -> c_int;
        pub fn cupsGetDestMediaBySize(
            http: *mut Http,
            dest: *mut Dest,
            info: *mut DestInfo,
            width: c_int,
            length: c_int,
            flags: c_uint,
            size: *mut MediaSize,
        ) -> c_int;

        pub fn cupsAddOption(
            name: *const c_char,
            value: *const c_char,
            count: c_int,
            options: *mut *mut CupsOption,
        ) -> c_int;
        pub fn cupsFreeOptions(count: c_int, options: *mut CupsOption);
        pub fn cupsCreateJob(
            http: *mut Http,
            name: *const c_char,
            title: *const c_char,
            num_options: c_int,
            options: *mut CupsOption,
        ) -> c_int;
        pub fn cupsStartDocument(
            http: *mut Http,
            name: *const c_char,
            job_id: c_int,
            document_name: *const c_char,
            format: *const c_char,
            last_document: c_int,
        ) -> c_int;
        pub fn cupsWriteRequestData(http: *mut Http, buffer: *const c_char, length: usize)
            -> c_int;
        pub fn cupsFinishDocument(http: *mut Http, name: *const c_char) -> c_int;
        pub fn cupsCancelJob2(
            http: *mut Http,
            name: *const c_char,
            job_id: c_int,
            purge: c_int,
        ) -> c_int;

        pub fn ippNewRequest(operation: c_int) -> *mut Ipp;
        pub fn ippDelete(ipp: *mut Ipp);
        pub fn ippAddInteger(
            ipp: *mut Ipp,
            group: c_int,
            value_tag: c_int,
            name: *const c_char,
            value: c_int,
        ) -> *mut Attribute;
        pub fn ippAddString(
            ipp: *mut Ipp,
            group: c_int,
            value_tag: c_int,
            name: *const c_char,
            language: *const c_char,
            value: *const c_char,
        ) -> *mut Attribute;
        pub fn ippAddStrings(
            ipp: *mut Ipp,
            group: c_int,
            value_tag: c_int,
            name: *const c_char,
            count: c_int,
            language: *const c_char,
            values: *const *const c_char,
        ) -> *mut Attribute;
        pub fn ippFirstAttribute(ipp: *mut Ipp) -> *mut Attribute;
        pub fn ippNextAttribute(ipp: *mut Ipp) -> *mut Attribute;
        pub fn ippGetName(attribute: *mut Attribute) -> *const c_char;
        pub fn ippGetGroupTag(attribute: *mut Attribute) -> c_int;
        pub fn ippGetValueTag(attribute: *mut Attribute) -> c_int;
        pub fn ippGetCount(attribute: *mut Attribute) -> c_int;
        pub fn ippGetInteger(attribute: *mut Attribute, element: c_int) -> c_int;
        pub fn ippGetBoolean(attribute: *mut Attribute, element: c_int) -> c_int;
        pub fn ippGetDate(attribute: *mut Attribute, element: c_int) -> *const u8;
        pub fn ippGetString(
            attribute: *mut Attribute,
            element: c_int,
            language: *mut *const c_char,
        ) -> *const c_char;
    }
}

mod tag {
    use std::ffi::c_int;

    pub const OPERATION: c_int = 0x01;
    pub const JOB: c_int = 0x02;
    pub const PRINTER: c_int = 0x04;
    pub const INTEGER: c_int = 0x21;
    pub const BOOLEAN: c_int = 0x22;
    pub const ENUM: c_int = 0x23;
    pub const DATE: c_int = 0x31;
    pub const TEXT_WITH_LANGUAGE: c_int = 0x35;
    pub const NAME_WITH_LANGUAGE: c_int = 0x36;
    pub const FIRST_STRING: c_int = 0x41;
    pub const NAME: c_int = 0x42;
    pub const KEYWORD: c_int = 0x44;
    pub const URI: c_int = 0x45;
    pub const MIME_TYPE: c_int = 0x49;
}

/// IPP operations sent by this backend.
#[derive(Debug, Clone, Copy)]
#[repr(i32)]
pub enum Operation {
    CancelJob = 0x0008,
    GetJobAttributes = 0x0009,
    GetJobs = 0x000a,
    GetPrinterAttributes = 0x000b,
    HoldJob = 0x000c,
    ReleaseJob = 0x000d,
    RestartJob = 0x000e,
    CupsGetPrinters = 0x4002,
}

/// Attribute group to read from a response.
#[derive(Debug, Clone, Copy)]
#[repr(i32)]
pub enum Group {
    Job = tag::JOB,
    Printer = tag::PRINTER,
}

/// Why a CUPS request failed.
#[derive(Debug)]
pub struct Failure {
    status: c_int,
    message: String,
}

impl Failure {
    /// Reads the error of the call that just failed on this thread.
    fn last() -> Self {
        // SAFETY: both functions only read thread-local state.
        let (status, message) = unsafe { (ffi::cupsLastError(), ffi::cupsLastErrorString()) };
        Self {
            status,
            message: text(message).unwrap_or_else(|| format!("CUPS error {status:#06x}")),
        }
    }

    pub fn is_not_found(&self) -> bool {
        self.status == STATUS_NOT_FOUND
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Error::CommandFailed(failure.message)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Integer(i32),
    Boolean(bool),
    Date([u8; 11]),
    Strings(Vec<String>),
}

/// One printer or job from an IPP response, copied into Rust memory.
#[derive(Debug, Clone, Default)]
pub struct Attributes(HashMap<String, Value>);

impl Attributes {
    pub fn integer(&self, name: &str) -> Option<i32> {
        match self.0.get(name)? {
            Value::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn boolean(&self, name: &str) -> Option<bool> {
        match self.0.get(name)? {
            Value::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    pub fn date(&self, name: &str) -> Option<&[u8; 11]> {
        match self.0.get(name)? {
            Value::Date(value) => Some(value),
            _ => None,
        }
    }

    pub fn strings(&self, name: &str) -> &[String] {
        match self.0.get(name) {
            Some(Value::Strings(values)) => values,
            _ => &[],
        }
    }

    /// First value, or `None` if it is missing or empty.
    pub fn string(&self, name: &str) -> Option<String> {
        self.strings(name)
            .first()
            .filter(|value| !value.is_empty())
            .cloned()
    }
}

#[cfg(test)]
impl<const N: usize> From<[(&str, Value); N]> for Attributes {
    fn from(values: [(&str, Value); N]) -> Self {
        Self(
            values
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }
}

/// An IPP request under construction.
pub struct Request(NonNull<ffi::Ipp>);

impl Request {
    pub fn new(operation: Operation) -> Result<Self> {
        // SAFETY: allocates a request that `self` owns from here on.
        let ipp = unsafe { ffi::ippNewRequest(operation as c_int) };
        NonNull::new(ipp).map(Self).ok_or_else(out_of_memory)
    }

    pub fn uri(self, name: &CStr, value: &str) -> Result<Self> {
        self.string(tag::URI, name, value)
    }

    pub fn keyword(self, name: &CStr, value: &str) -> Result<Self> {
        self.string(tag::KEYWORD, name, value)
    }

    pub fn integer(self, name: &CStr, value: i32) -> Self {
        // SAFETY: the request is alive and CUPS copies the name.
        unsafe {
            ffi::ippAddInteger(
                self.0.as_ptr(),
                tag::OPERATION,
                tag::INTEGER,
                name.as_ptr(),
                value,
            )
        };
        self
    }

    /// Identifies the current user, which CUPS needs to authorize job changes.
    pub fn requesting_user(self) -> Result<Self> {
        // SAFETY: returns a thread-local string or NULL.
        let user = text(unsafe { ffi::cupsUser() }).unwrap_or_default();
        self.string(tag::NAME, c"requesting-user-name", &user)
    }

    pub fn requested_attributes(self, names: &[&CStr]) -> Self {
        let pointers: Vec<_> = names.iter().map(|name| name.as_ptr()).collect();
        // SAFETY: `pointers` holds `count` valid strings, which CUPS copies.
        unsafe {
            ffi::ippAddStrings(
                self.0.as_ptr(),
                tag::OPERATION,
                tag::KEYWORD,
                c"requested-attributes".as_ptr(),
                pointers.len() as c_int,
                null(),
                pointers.as_ptr(),
            )
        };
        self
    }

    fn string(self, value_tag: c_int, name: &CStr, value: &str) -> Result<Self> {
        let value = c_string(value)?;
        // SAFETY: the request is alive and CUPS copies both strings.
        unsafe {
            ffi::ippAddString(
                self.0.as_ptr(),
                tag::OPERATION,
                value_tag,
                name.as_ptr(),
                null(),
                value.as_ptr(),
            )
        };
        Ok(self)
    }

    /// Sends the request and returns one entry per `group` in the response.
    pub fn send(
        self,
        resource: &CStr,
        group: Group,
    ) -> std::result::Result<Vec<Attributes>, Failure> {
        disable_password_prompt();
        let request = self.0.as_ptr();
        // `cupsDoRequest` frees the request, even when it fails.
        std::mem::forget(self);
        // SAFETY: `request` is a valid request that we no longer use.
        let response = unsafe { ffi::cupsDoRequest(null_mut(), request, resource.as_ptr()) };
        // SAFETY: only reads thread-local state.
        let failed = unsafe { ffi::cupsLastError() } >= FIRST_ERROR_STATUS;
        let Some(response) = NonNull::new(response).map(Self) else {
            return Err(Failure::last());
        };
        if failed {
            return Err(Failure::last());
        }
        Ok(response.groups(group as c_int))
    }

    fn groups(&self, group: c_int) -> Vec<Attributes> {
        let mut groups = Vec::new();
        let mut current = Attributes::default();
        // SAFETY: `self` is alive for the whole loop, and attribute pointers
        // stay valid as long as the message they belong to.
        unsafe {
            let mut attribute = ffi::ippFirstAttribute(self.0.as_ptr());
            while !attribute.is_null() {
                let name = text(ffi::ippGetName(attribute));
                match name {
                    Some(name) if ffi::ippGetGroupTag(attribute) == group => {
                        if let Some(value) = read_value(attribute) {
                            current.0.insert(name, value);
                        }
                    }
                    // Nameless separators and other groups end the current one.
                    _ if !current.0.is_empty() => groups.push(std::mem::take(&mut current)),
                    _ => {}
                }
                attribute = ffi::ippNextAttribute(self.0.as_ptr());
            }
        }
        if !current.0.is_empty() {
            groups.push(current);
        }
        groups
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: `self` owns the message.
        unsafe { ffi::ippDelete(self.0.as_ptr()) };
    }
}

/// # Safety
/// `attribute` must belong to a live IPP message.
unsafe fn read_value(attribute: *mut ffi::Attribute) -> Option<Value> {
    if ffi::ippGetCount(attribute) < 1 {
        return None;
    }
    match ffi::ippGetValueTag(attribute) {
        tag::INTEGER | tag::ENUM => Some(Value::Integer(ffi::ippGetInteger(attribute, 0))),
        tag::BOOLEAN => Some(Value::Boolean(ffi::ippGetBoolean(attribute, 0) != 0)),
        tag::DATE => {
            let date = ffi::ippGetDate(attribute, 0);
            (!date.is_null()).then(|| Value::Date(*date.cast()))
        }
        tag::TEXT_WITH_LANGUAGE | tag::NAME_WITH_LANGUAGE | tag::FIRST_STRING..=tag::MIME_TYPE => {
            Some(Value::Strings(read_strings(attribute)))
        }
        _ => None,
    }
}

/// # Safety
/// `attribute` must belong to a live IPP message.
unsafe fn read_strings(attribute: *mut ffi::Attribute) -> Vec<String> {
    (0..ffi::ippGetCount(attribute))
        .filter_map(|index| text(ffi::ippGetString(attribute, index, null_mut())))
        .collect()
}

/// Name of the user's default queue, if there is one.
pub fn default_printer() -> Option<String> {
    disable_password_prompt();
    // SAFETY: returns a thread-local string or NULL, copied immediately.
    text(unsafe { ffi::cupsGetDefault2(null_mut()) })
}

/// Makes `name` the default queue of the current user.
pub fn set_default_printer(name: &str) -> Result<()> {
    disable_password_prompt();
    let c_name = c_string(name)?;
    let mut dests = null_mut();
    // SAFETY: `dests` receives an array that is only used with its own count
    // and freed exactly once.
    unsafe {
        let count = ffi::cupsGetDests2(null_mut(), &mut dests);
        let result = if ffi::cupsGetDest(c_name.as_ptr(), null(), count, dests).is_null() {
            Err(Error::PrinterNotFound(name.to_owned()))
        } else {
            ffi::cupsSetDefaultDest(c_name.as_ptr(), null(), count, dests);
            // All entries are written back, because the user's saved options
            // for the other queues live in the same file.
            if ffi::cupsSetDests2(null_mut(), count, dests) == 0 {
                Ok(())
            } else {
                Err(Failure::last().into())
            }
        };
        ffi::cupsFreeDests(count, dests);
        result
    }
}

/// Paper size of a queue. Lengths are in points.
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    /// PWG media name, e.g. `iso_a4_210x297mm`.
    pub name: String,
    /// Width and length in hundredths of a millimeter, as CUPS reported them.
    pub dimensions: (i32, i32),
    pub size: Size,
    pub printable: Area,
}

impl From<&ffi::MediaSize> for Media {
    fn from(size: &ffi::MediaSize) -> Self {
        let points = |value: c_int| f64::from(value) * POINTS_PER_UNIT;
        Self {
            // SAFETY: CUPS always terminates the name inside the array.
            name: text(size.media.as_ptr()).unwrap_or_default(),
            dimensions: (size.width, size.length),
            size: Size {
                width: points(size.width),
                height: points(size.length),
            },
            printable: Area {
                x: points(size.left),
                y: points(size.top),
                width: points(size.width - size.left - size.right),
                height: points(size.length - size.top - size.bottom),
            },
        }
    }
}

/// A queue together with what its driver supports.
pub struct Destination {
    dest: NonNull<ffi::Dest>,
    info: NonNull<ffi::DestInfo>,
}

impl Destination {
    pub fn open(name: &str) -> Result<Self> {
        disable_password_prompt();
        let c_name = c_string(name)?;
        // SAFETY: both results are owned by `Self`, or freed before returning.
        unsafe {
            let dest = ffi::cupsGetNamedDest(null_mut(), c_name.as_ptr(), null());
            let dest = NonNull::new(dest).ok_or_else(|| Error::PrinterNotFound(name.to_owned()))?;
            let info = ffi::cupsCopyDestInfo(null_mut(), dest.as_ptr());
            match NonNull::new(info) {
                Some(info) => Ok(Self { dest, info }),
                None => {
                    let failure = Failure::last();
                    ffi::cupsFreeDests(1, dest.as_ptr());
                    Err(failure.into())
                }
            }
        }
    }

    pub fn supports(&self, option: &CStr, value: &CStr) -> bool {
        // SAFETY: `self` keeps both pointers alive.
        unsafe {
            ffi::cupsCheckDestSupported(
                null_mut(),
                self.dest.as_ptr(),
                self.info.as_ptr(),
                option.as_ptr(),
                value.as_ptr(),
            ) != 0
        }
    }

    pub fn supported_values(&self, option: &CStr) -> Vec<String> {
        // SAFETY: the attribute belongs to `self.info` and is copied at once.
        unsafe {
            let attribute = ffi::cupsFindDestSupported(
                null_mut(),
                self.dest.as_ptr(),
                self.info.as_ptr(),
                option.as_ptr(),
            );
            if attribute.is_null() {
                Vec::new()
            } else {
                read_strings(attribute)
            }
        }
    }

    /// Human-readable name of an option value, as shown in print dialogs.
    pub fn localized(&self, option: &CStr, value: &str) -> Option<String> {
        let value = c_string(value).ok()?;
        // SAFETY: the string belongs to `self.info` and is copied at once.
        text(unsafe {
            ffi::cupsLocalizeDestValue(
                null_mut(),
                self.dest.as_ptr(),
                self.info.as_ptr(),
                option.as_ptr(),
                value.as_ptr(),
            )
        })
    }

    pub fn default_media(&self) -> Option<Media> {
        self.media(|dest, info, size| unsafe {
            ffi::cupsGetDestMediaDefault(null_mut(), dest, info, 0, size)
        })
    }

    /// Every paper the queue offers.
    pub fn all_media(&self) -> Vec<Media> {
        let (dest, info) = (self.dest.as_ptr(), self.info.as_ptr());
        // SAFETY: `self` keeps both pointers alive.
        let count = unsafe { ffi::cupsGetDestMediaCount(null_mut(), dest, info, 0) };
        (0..count)
            .filter_map(|index| {
                self.media(|dest, info, size| unsafe {
                    ffi::cupsGetDestMediaByIndex(null_mut(), dest, info, index, 0, size)
                })
            })
            .collect()
    }

    pub fn media_by_name(&self, name: &str) -> Option<Media> {
        let name = c_string(name).ok()?;
        self.media(|dest, info, size| unsafe {
            ffi::cupsGetDestMediaByName(null_mut(), dest, info, name.as_ptr(), 0, size)
        })
    }

    /// Looks up a paper by its size in millimeters.
    pub fn media_by_size(&self, width: f64, length: f64) -> Option<Media> {
        let units = |millimeters: f64| (millimeters * 100.0).round() as c_int;
        self.media(|dest, info, size| unsafe {
            ffi::cupsGetDestMediaBySize(
                null_mut(),
                dest,
                info,
                units(width),
                units(length),
                0,
                size,
            )
        })
    }

    fn media(
        &self,
        query: impl FnOnce(*mut ffi::Dest, *mut ffi::DestInfo, *mut ffi::MediaSize) -> c_int,
    ) -> Option<Media> {
        let mut size = ffi::MediaSize {
            media: [0; 128],
            width: 0,
            length: 0,
            bottom: 0,
            left: 0,
            right: 0,
            top: 0,
        };
        let found = query(self.dest.as_ptr(), self.info.as_ptr(), &mut size) != 0;
        (found && size.width > 0 && size.length > 0).then(|| Media::from(&size))
    }
}

impl Drop for Destination {
    fn drop(&mut self) {
        // SAFETY: `self` owns both allocations.
        unsafe {
            ffi::cupsFreeDestInfo(self.info.as_ptr());
            ffi::cupsFreeDests(1, self.dest.as_ptr());
        }
    }
}

/// Queues a document and returns the job id.
pub fn submit(
    printer: &str,
    title: &str,
    format: &CStr,
    data: &[u8],
    options: &[(&CStr, String)],
) -> Result<i32> {
    disable_password_prompt();
    let printer = c_string(printer)?;
    let title = c_string(shorten(title))?;
    let mut list = OptionList::default();
    for (name, value) in options {
        list.add(name, value)?;
    }

    // SAFETY: every string outlives the calls, and `list` owns the options.
    unsafe {
        let job_id = ffi::cupsCreateJob(
            null_mut(),
            printer.as_ptr(),
            title.as_ptr(),
            list.count,
            list.options,
        );
        if job_id == 0 {
            return Err(Failure::last().into());
        }

        if let Err(failure) = send_document(&printer, job_id, &title, format, data) {
            // Do not leave an empty job waiting in the queue.
            ffi::cupsCancelJob2(null_mut(), printer.as_ptr(), job_id, 0);
            return Err(failure.into());
        }
        Ok(job_id)
    }
}

/// # Safety
/// `job_id` must be a job this thread just created on `printer`.
unsafe fn send_document(
    printer: &CStr,
    job_id: c_int,
    title: &CStr,
    format: &CStr,
    data: &[u8],
) -> std::result::Result<(), Failure> {
    let mut status = ffi::cupsStartDocument(
        null_mut(),
        printer.as_ptr(),
        job_id,
        title.as_ptr(),
        format.as_ptr(),
        1,
    );
    for chunk in data.chunks(64 * 1024) {
        if status != HTTP_CONTINUE {
            break;
        }
        status = ffi::cupsWriteRequestData(null_mut(), chunk.as_ptr().cast(), chunk.len());
    }
    // Always finish, so that the connection is usable again.
    let finished = ffi::cupsFinishDocument(null_mut(), printer.as_ptr());
    if status != HTTP_CONTINUE || finished >= FIRST_ERROR_STATUS {
        return Err(Failure::last());
    }
    Ok(())
}

struct OptionList {
    count: c_int,
    options: *mut ffi::CupsOption,
}

impl Default for OptionList {
    fn default() -> Self {
        Self {
            count: 0,
            options: null_mut(),
        }
    }
}

impl OptionList {
    fn add(&mut self, name: &CStr, value: &str) -> Result<()> {
        let value = c_string(value)?;
        // SAFETY: CUPS copies both strings and updates the array it owns.
        self.count = unsafe {
            ffi::cupsAddOption(name.as_ptr(), value.as_ptr(), self.count, &mut self.options)
        };
        Ok(())
    }
}

impl Drop for OptionList {
    fn drop(&mut self) {
        // SAFETY: the array was built by `cupsAddOption` only.
        unsafe { ffi::cupsFreeOptions(self.count, self.options) };
    }
}

/// By default libcups asks for a password on the terminal, which would block
/// the calling thread forever. The setting is per thread.
fn disable_password_prompt() {
    extern "C" fn no_password(
        _prompt: *const c_char,
        _http: *mut ffi::Http,
        _method: *const c_char,
        _resource: *const c_char,
        _data: *mut c_void,
    ) -> *const c_char {
        null()
    }
    // SAFETY: the callback is a plain function without state.
    unsafe { ffi::cupsSetPasswordCB2(Some(no_password), null_mut()) };
}

/// Copies a C string returned by CUPS. All callers pass NULL or a valid string.
fn text(pointer: *const c_char) -> Option<String> {
    // SAFETY: see above.
    (!pointer.is_null()).then(|| {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    })
}

/// CUPS rejects jobs whose name is longer than 255 bytes.
fn shorten(title: &str) -> &str {
    let mut end = title.len().min(255);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    &title[..end]
}

fn c_string(value: &str) -> Result<CString> {
    CString::new(value)
        .map_err(|_| Error::InvalidInput("text must not contain a NUL character".into()))
}

fn out_of_memory() -> Error {
    Error::CommandFailed("CUPS could not allocate a request".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_titles_between_characters() {
        assert_eq!(shorten("struk"), "struk");
        // Each character takes two bytes, so 255 falls inside one.
        assert_eq!(shorten(&"\u{e9}".repeat(200)).len(), 254);
    }
}
