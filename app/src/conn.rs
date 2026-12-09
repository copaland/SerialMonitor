//! Serial port worker thread: owns the port, reads continuously, writes queued data.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use crate::lang::tr;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Parity {
    None,
    Odd,
    Even,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Flow {
    None,
    Hardware,
    Software,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SerialSettings {
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
    pub dtr: bool,
    pub rts: bool,
}

impl Default for SerialSettings {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 115200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow: Flow::None,
            dtr: true,
            rts: true,
        }
    }
}

impl SerialSettings {
    pub fn short(&self) -> String {
        let p = match self.parity {
            Parity::None => 'N',
            Parity::Odd => 'O',
            Parity::Even => 'E',
        };
        let f = match self.flow {
            Flow::None => "",
            Flow::Hardware => " RTS/CTS",
            Flow::Software => " XON/XOFF",
        };
        format!("{} {} {}{}{}{}", self.port, self.baud, self.data_bits, p, self.stop_bits, f)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Signals {
    pub cts: bool,
    pub dsr: bool,
    pub cd: bool,
    pub ri: bool,
}

pub enum Cmd {
    Send(Vec<u8>),
    SetDtr(bool),
    SetRts(bool),
    /// Restart the attached board through DTR/RTS (ESP32 auto-reset, Arduino DTR reset).
    Reset,
    Close,
}

pub enum Ev {
    Opened(String),
    Rx(DateTime<Local>, Vec<u8>),
    Tx(DateTime<Local>, Vec<u8>),
    Error(String),
    Signals(Signals),
    Closed,
}

pub struct Conn {
    tx: Sender<Cmd>,
    pub rx: Receiver<Ev>,
}

impl Conn {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

pub struct PortInfo {
    pub name: String,
    pub desc: String,
}

pub fn list_ports() -> Vec<PortInfo> {
    let mut v: Vec<PortInfo> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let desc = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let mut d = u.product.clone().unwrap_or_default();
                    if d.is_empty() {
                        d = u.manufacturer.clone().unwrap_or_else(|| "USB".into());
                    }
                    format!("{d} (USB {:04X}:{:04X})", u.vid, u.pid)
                }
                serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                serialport::SerialPortType::PciPort => "PCI".into(),
                serialport::SerialPortType::Unknown => String::new(),
            };
            PortInfo { name: p.port_name, desc }
        })
        .collect();
    // COM2 before COM10
    v.sort_by_key(|p| {
        let num: u32 = p.name.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(u32::MAX);
        (p.name.trim_end_matches(|c: char| c.is_ascii_digit()).to_string(), num)
    });
    v.dedup_by(|a, b| a.name == b.name);
    v
}

struct EvTx {
    tx: Sender<Ev>,
    ctx: eframe::egui::Context,
}

impl EvTx {
    fn send(&self, e: Ev) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }
}

pub fn spawn(s: SerialSettings, ctx: eframe::egui::Context) -> Conn {
    let (ctx_tx, cmd_rx) = channel();
    let (ev_tx, ev_rx) = channel();
    thread::Builder::new()
        .name("serial".into())
        .spawn(move || {
            let ev = EvTx { tx: ev_tx, ctx };
            if let Err(e) = run(&s, &cmd_rx, &ev) {
                ev.send(Ev::Error(e));
            }
            ev.send(Ev::Closed);
        })
        .expect("thread");
    Conn { tx: ctx_tx, rx: ev_rx }
}

fn is_timeout(k: ErrorKind) -> bool {
    matches!(k, ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

fn run(s: &SerialSettings, cmds: &Receiver<Cmd>, ev: &EvTx) -> Result<(), String> {
    if s.port.trim().is_empty() {
        return Err(tr("포트를 선택하세요.", "Select a port.").into());
    }
    let mut port = serialport::new(s.port.trim(), s.baud)
        .data_bits(match s.data_bits {
            5 => serialport::DataBits::Five,
            6 => serialport::DataBits::Six,
            7 => serialport::DataBits::Seven,
            _ => serialport::DataBits::Eight,
        })
        .parity(match s.parity {
            Parity::None => serialport::Parity::None,
            Parity::Odd => serialport::Parity::Odd,
            Parity::Even => serialport::Parity::Even,
        })
        .stop_bits(if s.stop_bits == 2 { serialport::StopBits::Two } else { serialport::StopBits::One })
        .flow_control(match s.flow {
            Flow::None => serialport::FlowControl::None,
            Flow::Hardware => serialport::FlowControl::Hardware,
            Flow::Software => serialport::FlowControl::Software,
        })
        .timeout(Duration::from_millis(5))
        .open()
        .map_err(|e| {
            let msg = e.to_string();
            let hint = if msg.contains("denied") || msg.contains("거부") || msg.contains("Access") {
                tr(" (다른 프로그램이 이 포트를 사용 중일 수 있습니다)", " (another program may be using this port)")
            } else {
                ""
            };
            format!("{} {}: {msg}{hint}", s.port, tr("열기 실패", "open failed"))
        })?;

    let hw = s.flow == Flow::Hardware;
    // DTR first, then RTS: never passes through "RTS on + DTR off", which resets ESP32 boards.
    let _ = port.write_data_terminal_ready(s.dtr);
    if !hw {
        let _ = port.write_request_to_send(s.rts);
    }
    let _ = port.clear(serialport::ClearBuffer::All);
    ev.send(Ev::Opened(s.short()));

    let mut lines = (s.dtr, s.rts);
    let result = session(&mut port, s, cmds, ev, &mut lines);
    release_lines(&mut port, hw);
    result
}

/// Lower RTS before DTR before closing. If Windows drops them in the other order when the
/// handle closes, an ESP32 (USB-Serial/JTAG or auto-reset circuit) sees "RTS on + DTR off"
/// right after DTR was on, restarts into firmware-download mode and stops sending data.
fn release_lines(port: &mut Box<dyn serialport::SerialPort>, hw: bool) {
    if !hw {
        let _ = port.write_request_to_send(false);
    }
    let _ = port.write_data_terminal_ready(false);
    if !hw {
        // Windows' usbser driver may only pass DTR on with the next RTS change.
        let _ = port.write_request_to_send(false);
    }
    thread::sleep(Duration::from_millis(30));
}

/// Normal restart: ESP32 via an RTS pulse with DTR off (boots the program, not download mode),
/// Arduino-style boards via the DTR edge, then the user's DTR/RTS state again.
fn reset_device(port: &mut Box<dyn serialport::SerialPort>, hw: bool, lines: (bool, bool)) {
    release_lines(port, hw);
    thread::sleep(Duration::from_millis(50));
    if !hw {
        let _ = port.write_request_to_send(true);
        thread::sleep(Duration::from_millis(200));
        let _ = port.write_request_to_send(false);
    }
    thread::sleep(Duration::from_millis(100));
    let _ = port.write_data_terminal_ready(true);
    if !hw {
        let _ = port.write_request_to_send(false);
    }
    thread::sleep(Duration::from_millis(50));
    let _ = port.write_data_terminal_ready(lines.0);
    if !hw {
        let _ = port.write_request_to_send(lines.1);
    }
}

fn session(
    port: &mut Box<dyn serialport::SerialPort>,
    s: &SerialSettings,
    cmds: &Receiver<Cmd>,
    ev: &EvTx,
    lines: &mut (bool, bool),
) -> Result<(), String> {
    let hw = s.flow == Flow::Hardware;

    let mut out: VecDeque<Vec<u8>> = VecDeque::new();
    let mut off = 0usize;
    let mut buf = vec![0u8; 8192];
    let mut last_sig_check = Instant::now() - Duration::from_secs(1);
    let mut last_sig: Option<Signals> = None;

    loop {
        loop {
            match cmds.try_recv() {
                Ok(Cmd::Send(b)) => {
                    if !b.is_empty() {
                        out.push_back(b)
                    }
                }
                Ok(Cmd::SetDtr(v)) => {
                    lines.0 = v;
                    if let Err(e) = port.write_data_terminal_ready(v) {
                        ev.send(Ev::Error(format!("{}: {e}", tr("DTR 설정 실패", "DTR setting failed"))));
                    }
                }
                Ok(Cmd::SetRts(v)) => {
                    lines.1 = v;
                    if let Err(e) = port.write_request_to_send(v) {
                        ev.send(Ev::Error(format!("{}: {e}", tr("RTS 설정 실패", "RTS setting failed"))));
                    }
                }
                Ok(Cmd::Reset) => reset_device(port, hw, *lines),
                Ok(Cmd::Close) | Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }

        // write a piece of the queue (never blocks reading for long)
        if let Some(front) = out.front() {
            let end = (off + 4096).min(front.len());
            match port.write(&front[off..end]) {
                Ok(n) => {
                    ev.send(Ev::Tx(Local::now(), front[off..off + n].to_vec()));
                    off += n;
                    if off >= front.len() {
                        out.pop_front();
                        off = 0;
                    }
                }
                Err(e) if is_timeout(e.kind()) => {}
                Err(e) => return Err(format!("{}: {e}", tr("전송 오류", "Send error"))),
            }
        }

        match port.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => ev.send(Ev::Rx(Local::now(), buf[..n].to_vec())),
            Err(e) if is_timeout(e.kind()) => {}
            Err(e) => return Err(format!("{}: {e} {}", tr("수신 오류", "Receive error"), tr("(장치가 분리되었을 수 있습니다)", "(the device may have been unplugged)"))),
        }

        if last_sig_check.elapsed() >= Duration::from_millis(200) {
            last_sig_check = Instant::now();
            let sig = Signals {
                cts: port.read_clear_to_send().unwrap_or(false),
                dsr: port.read_data_set_ready().unwrap_or(false),
                cd: port.read_carrier_detect().unwrap_or(false),
                ri: port.read_ring_indicator().unwrap_or(false),
            };
            if last_sig != Some(sig) {
                last_sig = Some(sig);
                ev.send(Ev::Signals(sig));
            }
        }
    }
}
