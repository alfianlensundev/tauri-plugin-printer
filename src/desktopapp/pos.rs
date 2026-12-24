//! Sends printer commands such as ESC/POS to receipt printers, unchanged.
//!
//! Bluetooth Classic printers need no Bluetooth code here: once paired, the
//! operating system offers them as a serial port.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use serialport::{SerialPort, SerialPortType};

use super::{input::require_non_empty, platform};
use crate::{Error, PosConnection, PosPort, PrintResult, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a printer may accept nothing, for example while its paper is out.
const STALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a network printer to close the connection.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
/// Closing a Bluetooth port drops what the radio has not sent yet, and the
/// system does not report how much that is.
const BLUETOOTH_LINGER: Duration = Duration::from_millis(500);
/// Bluetooth has no such speed. Zero leaves the port as it is, but Windows
/// insists on a valid value.
const BLUETOOTH_BAUD_RATE: u32 = if cfg!(windows) { 9600 } else { 0 };
const CHUNK: usize = 1024;

pub fn get_pos_ports() -> Result<Vec<PosPort>> {
    let ports = serialport::available_ports()
        .map_err(|error| Error::CommandFailed(format!("could not list serial ports: {error}")))?;
    let mut ports: Vec<_> = ports
        .into_iter()
        .filter(|port| is_usable(&port.port_name))
        .map(|port| pos_port(port.port_name, port.port_type))
        .collect();
    #[cfg(windows)]
    mark_bluetooth(&mut ports, &platform::bluetooth_ports());
    ports.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ports)
}

pub fn print_raw(
    connection: &PosConnection,
    data: &[u8],
    job_name: Option<&str>,
) -> Result<PrintResult> {
    if data.is_empty() {
        return Err(Error::InvalidInput("there is no data to print".into()));
    }
    match connection {
        PosConnection::System { name } => {
            let name = name.as_deref().map(str::trim).filter(|it| !it.is_empty());
            platform::print_raw_job(name, job_name.unwrap_or("Receipt"), data)?;
        }
        PosConnection::Network { host, port } => {
            require_non_empty(host, "printer host")?;
            let device = Device::new(&format!("{host}:{port}"));
            let _turn = device.wait();
            send_to_network(host.trim(), *port, data)?;
        }
        PosConnection::Serial { baud_rate: 0, .. } => {
            return Err(Error::InvalidInput(
                "baud rate must be greater than zero".into(),
            ));
        }
        PosConnection::Serial { port, baud_rate } => {
            send_to_serial(port, *baud_rate, Duration::ZERO, data)?;
        }
        PosConnection::Bluetooth { port } => {
            send_to_serial(port, BLUETOOTH_BAUD_RATE, BLUETOOTH_LINGER, data)?;
        }
    }
    Ok(PrintResult {
        success: true,
        message: "Data sent to the printer".into(),
    })
}

/// macOS lists every port twice. The `tty` one waits for an incoming call when
/// opened, so only the `cu` one is useful, and two of those are the system's.
fn is_usable(port: &str) -> bool {
    !port.starts_with("/dev/tty.")
        && !matches!(
            port,
            "/dev/cu.Bluetooth-Incoming-Port" | "/dev/cu.debug-console"
        )
}

fn pos_port(port: String, kind: SerialPortType) -> PosPort {
    let short = port.strip_prefix("/dev/cu.").unwrap_or(&port).to_owned();
    match kind {
        SerialPortType::BluetoothPort => PosPort {
            name: short,
            connection: PosConnection::Bluetooth { port },
        },
        kind => PosPort {
            name: match kind {
                SerialPortType::UsbPort(usb) => usb.product.unwrap_or(short),
                _ => short,
            },
            connection: PosConnection::Serial {
                port,
                baud_rate: crate::models::default_baud_rate(),
            },
        },
    }
}

/// Windows reports Bluetooth ports as ordinary ones. `names` maps ports to devices.
#[cfg(windows)]
fn mark_bluetooth(ports: &mut [PosPort], names: &HashMap<String, String>) {
    for item in ports {
        let PosConnection::Serial { port, .. } = &item.connection else {
            continue;
        };
        if let Some(name) = names.get(port) {
            *item = PosPort {
                name: name.clone(),
                connection: PosConnection::Bluetooth { port: port.clone() },
            };
        }
    }
}

/// Receipt printers accept one connection at a time, so receipts sent at the
/// same moment have to take turns.
struct Device(Arc<Mutex<()>>);

impl Device {
    fn new(address: &str) -> Self {
        static DEVICES: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
        let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
        let devices = devices.get_or_insert_with(HashMap::new);
        Self(devices.entry(address.to_owned()).or_default().clone())
    }

    fn wait(&self) -> MutexGuard<'_, ()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn send_to_network(host: &str, port: u16, data: &[u8]) -> Result<()> {
    let unreachable =
        |error: io::Error| Error::CommandFailed(format!("cannot reach {host}:{port}: {error}"));
    let mut stream = Err(io::ErrorKind::AddrNotAvailable.into());
    for address in (host, port).to_socket_addrs().map_err(unreachable)? {
        stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT);
        if stream.is_ok() {
            break;
        }
    }
    let mut stream = stream.map_err(unreachable)?;
    stream.set_write_timeout(Some(STALL_TIMEOUT))?;
    send(&mut stream, data)?;

    // Closing while a status reply is still unread would reset the connection
    // and discard data on its way, so let the printer close first.
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(CLOSE_TIMEOUT))?;
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    let mut reply = [0; 64];
    while Instant::now() < deadline && matches!(stream.read(&mut reply), Ok(1..)) {}
    Ok(())
}

fn send_to_serial(port: &str, baud_rate: u32, linger: Duration, data: &[u8]) -> Result<()> {
    require_non_empty(port, "printer port")?;
    let port = port.trim();
    let device = Device::new(port);
    let _turn = device.wait();
    let mut connection = serialport::new(port, baud_rate)
        .timeout(STALL_TIMEOUT)
        .open()
        .map_err(|error| Error::CommandFailed(format!("cannot open {port}: {error}")))?;
    send(&mut connection, data)?;
    wait_until_sent(connection.as_ref(), data.len())?;
    thread::sleep(linger);
    Ok(())
}

/// Reports how far it got, because a receipt that printed in part must not be
/// sent again without asking.
fn send(printer: &mut impl Write, data: &[u8]) -> Result<()> {
    let mut sent = 0;
    while sent < data.len() {
        let end = data.len().min(sent + CHUNK);
        match printer.write(&data[sent..end]) {
            Ok(0) => return Err(interrupted(sent, data.len(), "the connection was closed")),
            Ok(count) => sent += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(interrupted(sent, data.len(), error)),
        }
    }
    Ok(())
}

/// `flush` has no time limit, so a printer without paper would block forever.
fn wait_until_sent(port: &dyn SerialPort, total: usize) -> Result<()> {
    let mut waiting = u32::MAX;
    let mut deadline = Instant::now() + STALL_TIMEOUT;
    loop {
        let left = port
            .bytes_to_write()
            .map_err(|error| interrupted(0, total, error))?;
        if left == 0 {
            return Ok(());
        }
        if left < waiting {
            waiting = left;
            deadline = Instant::now() + STALL_TIMEOUT;
        } else if Instant::now() >= deadline {
            // Closing the port would otherwise wait for this data as well.
            let _ = port.clear(serialport::ClearBuffer::Output);
            let sent = total.saturating_sub(left as usize);
            return Err(interrupted(
                sent,
                total,
                "the printer stopped accepting data",
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn interrupted(sent: usize, total: usize, reason: impl std::fmt::Display) -> Error {
    Error::CommandFailed(format!(
        "printing stopped after {sent} of {total} bytes: {reason}"
    ))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    fn network(port: u16) -> PosConnection {
        PosConnection::Network {
            host: "127.0.0.1".into(),
            port,
        }
    }

    #[test]
    fn sends_everything_to_a_network_printer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let printer = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // Printers may send their status without being asked.
            stream.write_all(&[0x14, 0, 0, 0x0f]).unwrap();
            let mut received = Vec::new();
            stream.read_to_end(&mut received).unwrap();
            received
        });
        let data: Vec<u8> = (0..200_000_u32).map(|value| value as u8).collect();
        print_raw(&network(port), &data, None).unwrap();
        assert!(printer.join().unwrap() == data);
    }

    #[test]
    fn receipts_for_one_printer_take_turns() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let printer = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                thread::sleep(Duration::from_millis(50));
                listener.set_nonblocking(true).unwrap();
                assert!(listener.accept().is_err(), "a second receipt overlapped");
                listener.set_nonblocking(false).unwrap();
                stream.set_nonblocking(false).unwrap();
                stream.read_to_end(&mut Vec::new()).unwrap();
            }
        });
        thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| print_raw(&network(port), b"receipt", None).unwrap());
            }
        });
        printer.join().unwrap();
    }

    #[test]
    fn reports_an_unreachable_printer() {
        // Bound and dropped, so nothing listens there.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let error = print_raw(&network(port), b"x", None).unwrap_err();
        assert!(error.to_string().contains("cannot reach 127.0.0.1"));
    }

    #[test]
    fn rejects_incomplete_requests() {
        assert!(print_raw(&network(9100), b"", None).is_err());
        for connection in [
            PosConnection::Network {
                host: " ".into(),
                port: 9100,
            },
            PosConnection::Bluetooth { port: "".into() },
            PosConnection::Serial {
                port: "COM1".into(),
                baud_rate: 0,
            },
        ] {
            assert!(matches!(
                print_raw(&connection, b"x", None),
                Err(Error::InvalidInput(_))
            ));
        }
    }

    #[test]
    fn says_how_much_was_sent() {
        struct Limited(usize);
        impl Write for Limited {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let count = data.len().min(self.0);
                self.0 -= count;
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let error = send(&mut Limited(1500), &[0; 4000]).unwrap_err();
        assert!(error.to_string().contains("after 1500 of 4000 bytes"));
    }

    #[test]
    fn lists_only_ports_that_can_print() {
        assert!(is_usable("/dev/cu.MPT-II"));
        assert!(is_usable("COM5"));
        assert!(!is_usable("/dev/tty.MPT-II"));
        assert!(!is_usable("/dev/cu.Bluetooth-Incoming-Port"));
    }

    #[test]
    fn names_a_bluetooth_printer_after_its_port() {
        let port = pos_port("/dev/cu.MPT-II".into(), SerialPortType::BluetoothPort);
        assert_eq!(port.name, "MPT-II");
        assert_eq!(
            port.connection,
            PosConnection::Bluetooth {
                port: "/dev/cu.MPT-II".into()
            }
        );
    }

    #[test]
    fn reads_connections_from_javascript() {
        let read = |json| serde_json::from_str::<PosConnection>(json).unwrap();
        assert_eq!(
            read(r#"{"type":"network","host":"192.168.1.50"}"#),
            PosConnection::Network {
                host: "192.168.1.50".into(),
                port: 9100
            }
        );
        assert_eq!(
            read(r#"{"type":"serial","port":"COM3"}"#),
            PosConnection::Serial {
                port: "COM3".into(),
                baud_rate: 9600
            }
        );
        assert_eq!(
            read(r#"{"type":"system"}"#),
            PosConnection::System { name: None }
        );
    }
}
