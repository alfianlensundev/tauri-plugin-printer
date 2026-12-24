//! Finds out which serial ports belong to paired Bluetooth devices.
//!
//! Windows lists them as ordinary serial ports, named after their number only.
//! Its registry connects the number to the address of the device, and the
//! address to a name.

use std::collections::HashMap;

use windows::{
    core::{Owned, HSTRING, PWSTR},
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE,
            KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, RRF_RT_REG_SZ,
        },
    },
};

use super::spooler::until_null;

const DEVICES: &str = r"SYSTEM\CurrentControlSet\Enum\BTHENUM";
/// Class of the serial port service.
const SERIAL_PORT: &str = "{00001101-0000-1000-8000-00805f9b34fb}";
/// Longest name of a registry key, with its terminating null.
const MAX_KEY_NAME: usize = 256;

/// Device names by port, such as `COM5`. Empty if anything goes wrong, because
/// the ports work as serial ports too.
pub fn bluetooth_ports() -> HashMap<String, String> {
    Key::open(HKEY_LOCAL_MACHINE, DEVICES)
        .map(|devices| ports(&devices))
        .unwrap_or_default()
}

fn ports(devices: &Key) -> HashMap<String, String> {
    let mut ports = HashMap::new();
    for service in devices.children() {
        if !is_serial_port(&service) {
            continue;
        }
        let Some(service) = devices.child(&service) else {
            continue;
        };
        for instance in service.children() {
            // Ports without a device wait for one to connect.
            let Some(address) = device_address(&instance) else {
                continue;
            };
            if let Some(port) = service.text(&format!(r"{instance}\Device Parameters"), "PortName")
            {
                let name = device_name(devices, address).unwrap_or_else(|| port.clone());
                ports.insert(port, name);
            }
        }
    }
    ports
}

fn device_name(devices: &Key, address: &str) -> Option<String> {
    let device = devices.child(&format!("Dev_{address}"))?;
    device
        .children()
        .iter()
        .find_map(|instance| device.text(instance, "FriendlyName"))
}

fn is_serial_port(service: &str) -> bool {
    service
        .get(..SERIAL_PORT.len())
        .is_some_and(|class| class.eq_ignore_ascii_case(SERIAL_PORT))
}

/// Takes `98D331F5A1B2` out of `7&2f5b1f0&0&98D331F5A1B2_C00000000`.
fn device_address(instance: &str) -> Option<&str> {
    let address = instance.rsplit('&').next()?.split('_').next()?;
    let valid = address.len() == 12
        && address.bytes().all(|byte| byte.is_ascii_hexdigit())
        && address.bytes().any(|byte| byte != b'0');
    valid.then_some(address)
}

struct Key(Owned<HKEY>);

impl Key {
    fn open(parent: HKEY, path: &str) -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: the path is null-terminated and `key` is writable.
        let result = unsafe {
            RegOpenKeyExW(
                parent,
                &HSTRING::from(path),
                None,
                KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
                &mut key,
            )
        };
        // SAFETY: the key was just opened and has no other owner.
        (result == ERROR_SUCCESS).then(|| Self(unsafe { Owned::new(key) }))
    }

    fn child(&self, path: &str) -> Option<Self> {
        Self::open(*self.0, path)
    }

    fn children(&self) -> Vec<String> {
        (0..)
            .map_while(|index| {
                let mut name = [0; MAX_KEY_NAME];
                let mut length = name.len() as u32;
                // SAFETY: `name` has room for `length` characters.
                let result = unsafe {
                    RegEnumKeyExW(
                        *self.0,
                        index,
                        Some(PWSTR(name.as_mut_ptr())),
                        &mut length,
                        None,
                        None,
                        None,
                        None,
                    )
                };
                (result == ERROR_SUCCESS).then(|| until_null(&name))
            })
            .collect()
    }

    fn text(&self, path: &str, value: &str) -> Option<String> {
        let mut text = [0_u16; 512];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: `text` has room for `size` bytes, and the result is always
        // null-terminated.
        let result = unsafe {
            RegGetValueW(
                *self.0,
                &HSTRING::from(path),
                &HSTRING::from(value),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (result == ERROR_SUCCESS)
            .then(|| until_null(&text))
            .filter(|text| !text.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::{
        RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY_CURRENT_USER, KEY_ALL_ACCESS,
        REG_OPTION_VOLATILE, REG_SZ,
    };

    use super::*;

    #[test]
    fn reads_the_address_of_a_device() {
        let address = device_address("7&2f5b1f0&0&98D331F5A1B2_C00000000");
        assert_eq!(address, Some("98D331F5A1B2"));
        assert_eq!(device_address("7&2f5b1f0&0&000000000000_00000000"), None);
        assert_eq!(device_address("7&2f5b1f0&0&BluetoothDevice"), None);
        assert_eq!(device_address(""), None);
    }

    #[test]
    fn recognizes_the_serial_port_service() {
        assert!(is_serial_port(
            "{00001101-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002"
        ));
        assert!(!is_serial_port(
            "{0000110b-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002"
        ));
        assert!(!is_serial_port("Dev_98D331F5A1B2"));
    }

    /// Imitates the registry of a computer with paired devices.
    #[test]
    fn names_ports_after_their_device() {
        let root = format!(r"Software\tauri-plugin-printer-test-{}", std::process::id());
        let set = |path: &str, name: &str, value: &str| {
            let mut key = HKEY::default();
            let value: Vec<u8> = value
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(format!(r"{root}\{path}")),
                    None,
                    None,
                    REG_OPTION_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut key,
                    None,
                )
                .ok()
                .unwrap();
                let key = Owned::new(key);
                RegSetValueExW(*key, &HSTRING::from(name), None, REG_SZ, Some(&value))
                    .ok()
                    .unwrap();
            }
        };
        let service = format!("{SERIAL_PORT}_LOCALMFG&0002");
        for (instance, port) in [
            ("7&1&0&98D331F5A1B2_C00000000", "COM5"),
            ("7&1&0&98D331F5A1B3_C00000000", "COM6"),
            ("7&1&0&000000000000_00000000", "COM7"),
        ] {
            let path = format!(r"{service}\{instance}\Device Parameters");
            set(&path, "PortName", port);
        }
        set(r"Dev_98D331F5A1B2\7&1&0&x", "FriendlyName", "MPT-II");

        let found = Key::open(HKEY_CURRENT_USER, &root).map(|key| ports(&key));
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(root)) };

        let found = found.unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["COM5"], "MPT-II");
        assert_eq!(found["COM6"], "COM6");
    }
}
