use crate::codec::{self, LineEnd, SendMode, TextEnc};
use crate::conn::{self, Cmd, Conn, Ev, Flow, Parity, PortInfo, SerialSettings, Signals};
use crate::lang::{self, tr, Lang};
use crate::view::{Dir, Entry, Renderer, ViewMode, ViewOpts};
use chrono::Local;
use eframe::egui::{self, Color32, FontId, RichText, TextFormat};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BAUDS: [u32; 16] = [
    300, 1200, 2400, 4800, 9600, 14400, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1000000,
    1500000, 2000000,
];
const MAX_RAW_BYTES: usize = 64 * 1024 * 1024;
const MACRO_COUNT: usize = 10;

#[derive(Clone, Serialize, Deserialize)]
struct Macro {
    name: String,
    data: String,
    hex: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    serial: SerialSettings,
    view: ViewOpts,
    show_time: bool,
    autoscroll: bool,
    send_mode: SendMode,
    line_end: LineEnd,
    escapes: bool,
    send_enc: TextEnc,
    repeat: bool,
    repeat_ms: u32,
    input: String,
    history: Vec<String>,
    macros: Vec<Macro>,
    show_macros: bool,
    dark: bool,
    clear_input_after_send: bool,
    show_dir: bool,
    lang: Lang,
}

impl Default for Settings {
    fn default() -> Self {
        let mut macros = vec![
            Macro { name: "AT".into(), data: "AT\\r\\n".into(), hex: false },
            Macro { name: "버전".into(), data: "ATI\\r\\n".into(), hex: false },
            Macro { name: "HEX 예".into(), data: "02 31 32 03".into(), hex: true },
        ];
        while macros.len() < MACRO_COUNT {
            macros.push(Macro { name: format!("M{}", macros.len() + 1), data: String::new(), hex: false });
        }
        Self {
            serial: SerialSettings::default(),
            view: ViewOpts::default(),
            show_time: true,
            autoscroll: true,
            send_mode: SendMode::Text,
            line_end: LineEnd::CrLf,
            escapes: true,
            send_enc: TextEnc::Utf8,
            repeat: false,
            repeat_ms: 1000,
            input: String::new(),
            history: Vec::new(),
            macros,
            show_macros: true,
            dark: false,
            clear_input_after_send: false,
            show_dir: true,
            lang: Lang::Ko,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("SerialMonitor.settings.json"))
}

fn load_settings() -> Settings {
    let mut s: Settings = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    while s.macros.len() < MACRO_COUNT {
        s.macros.push(Macro { name: format!("M{}", s.macros.len() + 1), data: String::new(), hex: false });
    }
    // TX data is always shown now ("송수신" toggles the RX/TX labels instead).
    s.view.show_tx = true;
    s
}

/// Language saved from last time (Korean by default).
pub fn saved_lang(screenshot: bool) -> Lang {
    if screenshot {
        Lang::Ko
    } else {
        load_settings().lang
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum State {
    Idle,
    Opening,
    Open,
    Closing,
}

struct Shot {
    path: PathBuf,
    frame: u32,
    requested: bool,
}

pub struct App {
    s: Settings,
    conn: Option<Conn>,
    state: State,
    conn_desc: String,
    ports: Vec<PortInfo>,
    entries: VecDeque<Entry>,
    raw_bytes: usize,
    r: Renderer,
    rx_count: u64,
    tx_count: u64,
    signals: Option<Signals>,
    hist_pos: Option<usize>,
    last_repeat: Instant,
    notice: Option<(String, bool, Instant)>,
    shot: Option<Shot>,
    saved_json: String,
    focus_input: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let s = if screenshot.is_some() { Settings::default() } else { load_settings() };
        lang::set(s.lang);
        apply_theme(&cc.egui_ctx, s.dark);
        let ports = conn::list_ports();
        let mut s = s;
        if (s.serial.port.is_empty() || !ports.iter().any(|p| p.name == s.serial.port)) && !ports.is_empty() {
            if s.serial.port.is_empty() {
                s.serial.port = ports[0].name.clone();
            }
        }
        let r = Renderer::new(s.view.clone());
        let saved_json = serde_json::to_string(&s).unwrap_or_default();
        let me = Self {
            s,
            conn: None,
            state: State::Idle,
            conn_desc: String::new(),
            ports,
            entries: VecDeque::new(),
            raw_bytes: 0,
            r,
            rx_count: 0,
            tx_count: 0,
            signals: None,
            hist_pos: None,
            last_repeat: Instant::now(),
            notice: None,
            shot: screenshot.map(|path| Shot { path, frame: 0, requested: false }),
            saved_json,
            focus_input: true,
        };
        me
    }

    fn save_settings(&mut self) {
        if self.shot.is_some() {
            return;
        }
        let json = serde_json::to_string_pretty(&self.s).unwrap_or_default();
        if json != self.saved_json {
            if let Some(p) = settings_path() {
                let _ = std::fs::write(p, &json);
            }
            self.saved_json = json;
        }
    }

    fn notify(&mut self, msg: impl Into<String>, error: bool) {
        self.notice = Some((msg.into(), error, Instant::now()));
    }

    fn push_entry(&mut self, dir: Dir, bytes: Vec<u8>, time: chrono::DateTime<Local>) {
        let e = Entry { dir, time, bytes };
        self.r.feed(&e);
        self.raw_bytes += e.bytes.len();
        self.entries.push_back(e);
        while self.raw_bytes > MAX_RAW_BYTES {
            if let Some(old) = self.entries.pop_front() {
                self.raw_bytes -= old.bytes.len();
            } else {
                break;
            }
        }
    }

    fn info(&mut self, msg: String) {
        self.push_entry(Dir::Info, msg.into_bytes(), Local::now());
    }

    fn connect(&mut self, ctx: &egui::Context) {
        if self.state != State::Idle {
            return;
        }
        self.state = State::Opening;
        self.signals = None;
        self.conn = Some(conn::spawn(self.s.serial.clone(), ctx.clone()));
    }

    fn disconnect(&mut self) {
        if let Some(c) = &self.conn {
            c.send(Cmd::Close);
            self.state = State::Closing;
        }
    }

    fn poll(&mut self) {
        let Some(c) = &self.conn else { return };
        let mut evs = Vec::new();
        while let Ok(e) = c.rx.try_recv() {
            evs.push(e);
        }
        for e in evs {
            match e {
                Ev::Opened(d) => {
                    self.state = State::Open;
                    self.info(format!("{}: {d}", tr("연결됨", "Connected")));
                    self.conn_desc = d;
                    self.last_repeat = Instant::now();
                }
                Ev::Rx(t, b) => {
                    self.rx_count += b.len() as u64;
                    self.push_entry(Dir::Rx, b, t);
                }
                Ev::Tx(t, b) => {
                    self.tx_count += b.len() as u64;
                    self.push_entry(Dir::Tx, b, t);
                }
                Ev::Error(m) => {
                    self.push_entry(Dir::Error, m.clone().into_bytes(), Local::now());
                    self.notify(m, true);
                }
                Ev::Signals(sg) => self.signals = Some(sg),
                Ev::Closed => {
                    if self.state == State::Open || self.state == State::Closing {
                        self.info(tr("연결 끊김", "Disconnected").into());
                    }
                    self.state = State::Idle;
                    self.conn = None;
                    self.signals = None;
                    self.s.repeat = false;
                    break;
                }
            }
        }
    }

    fn send_bytes(&mut self, bytes: Vec<u8>) -> bool {
        if self.state != State::Open {
            self.notify(tr("먼저 포트에 연결하세요.", "Connect to a port first."), true);
            return false;
        }
        if bytes.is_empty() {
            return false;
        }
        if let Some(c) = &self.conn {
            c.send(Cmd::Send(bytes));
        }
        true
    }

    fn main_payload(&self) -> Result<Vec<u8>, String> {
        if self.s.input.is_empty() && self.s.line_end == LineEnd::None {
            return Ok(Vec::new());
        }
        if self.s.input.is_empty() && self.s.send_mode == SendMode::Hex {
            return Ok(Vec::new());
        }
        codec::build_payload(&self.s.input, self.s.send_mode, self.s.escapes, self.s.send_enc, self.s.line_end)
    }

    fn send_main(&mut self) {
        match self.main_payload() {
            Ok(b) => {
                if b.is_empty() {
                    return;
                }
                if self.send_bytes(b) {
                    let t = self.s.input.clone();
                    if !t.is_empty() {
                        self.s.history.retain(|h| h != &t);
                        self.s.history.push(t);
                        if self.s.history.len() > 50 {
                            self.s.history.remove(0);
                        }
                    }
                    self.hist_pos = None;
                    if self.s.clear_input_after_send {
                        self.s.input.clear();
                    }
                }
            }
            Err(e) => self.notify(e, true),
        }
    }

    fn send_macro(&mut self, i: usize) {
        let m = self.s.macros[i].clone();
        let r = if m.hex {
            codec::parse_hex(&m.data)
        } else {
            codec::parse_text(&m.data, true, self.s.send_enc)
        };
        match r {
            Ok(b) if b.is_empty() => {
                self.notify(format!("'{}': {}", m.name, tr("보낼 내용이 없습니다.", "nothing to send.")), true)
            }
            Ok(b) => {
                self.send_bytes(b);
            }
            Err(e) => self.notify(format!("'{}': {e}", m.name), true),
        }
    }

    fn view_text(&self) -> String {
        let mut s = String::new();
        for l in &self.r.lines {
            s.push_str(&self.r.line_text(l, self.s.show_time, self.s.show_dir));
            s.push_str("\r\n");
        }
        s
    }

    fn save_log(&mut self) {
        let name = format!("serial_{}.txt", Local::now().format("%Y%m%d_%H%M%S"));
        if let Some(p) = rfd::FileDialog::new().set_file_name(&name).add_filter(tr("텍스트", "Text"), &["txt", "log"]).save_file()
        {
            let mut data = vec![0xEF, 0xBB, 0xBF];
            data.extend(self.view_text().into_bytes());
            match std::fs::write(&p, data) {
                Ok(_) => self.notify(format!("{}: {}", tr("저장됨", "Saved"), p.display()), false),
                Err(e) => self.notify(format!("{}: {e}", tr("저장 실패", "Save failed")), true),
            }
        }
    }

    fn save_raw(&mut self) {
        let name = format!("serial_rx_{}.bin", Local::now().format("%Y%m%d_%H%M%S"));
        if let Some(p) = rfd::FileDialog::new().set_file_name(&name).add_filter(tr("바이너리", "Binary"), &["bin"]).save_file() {
            let data: Vec<u8> =
                self.entries.iter().filter(|e| e.dir == Dir::Rx).flat_map(|e| e.bytes.iter().copied()).collect();
            match std::fs::write(&p, data) {
                Ok(_) => self.notify(format!("{}: {}", tr("수신 원본 저장됨", "Raw RX saved"), p.display()), false),
                Err(e) => self.notify(format!("{}: {e}", tr("저장 실패", "Save failed")), true),
            }
        }
    }

    fn send_file(&mut self) {
        if self.state != State::Open {
            self.notify(tr("먼저 포트에 연결하세요.", "Connect to a port first."), true);
            return;
        }
        if let Some(p) = rfd::FileDialog::new().pick_file() {
            match std::fs::read(&p) {
                Ok(b) => {
                    let n = b.len();
                    if self.send_bytes(b) {
                        self.notify(format!("{}: {} ({} {})", tr("파일 전송 중", "Sending file"), p.display(), n, tr("바이트", "bytes")), false);
                    }
                }
                Err(e) => self.notify(format!("{}: {e}", tr("파일 읽기 실패", "File read failed")), true),
            }
        }
    }

    fn clear_log(&mut self) {
        self.entries.clear();
        self.raw_bytes = 0;
        self.r.clear();
    }

    fn rebuild_view(&mut self) {
        self.r.opts = self.s.view.clone();
        self.r.rebuild(self.entries.iter());
    }

    // ───────────────────────── UI ─────────────────────────

    fn ui_connection(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.ui_connection_inner(ui, ctx);
        });
    }

    fn ui_connection_inner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(6.0);
        ui.label(RichText::new(tr("포트 설정", "Port settings")).strong().size(15.0));
        ui.add_space(4.0);
        let editable = self.state == State::Idle;
        ui.add_enabled_ui(editable, |ui| {
            egui::Grid::new("serial_grid").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
                ui.label(tr("포트", "Port"));
                ui.horizontal(|ui| {
                    let sel = if self.s.serial.port.is_empty() {
                        tr("(없음)", "(none)").to_string()
                    } else {
                        self.s.serial.port.clone()
                    };
                    egui::ComboBox::from_id_salt("port").width(110.0).selected_text(sel).show_ui(ui, |ui| {
                        if self.ports.is_empty() {
                            ui.label(RichText::new(tr("발견된 포트 없음", "No ports found")).weak());
                        }
                        for p in &self.ports {
                            let text =
                                if p.desc.is_empty() { p.name.clone() } else { format!("{}  —  {}", p.name, p.desc) };
                            ui.selectable_value(&mut self.s.serial.port, p.name.clone(), text);
                        }
                    });
                    if ui.button("⟳").on_hover_text(tr("포트 목록 새로고침", "Refresh port list")).clicked() {
                        self.refresh_ports();
                    }
                });
                ui.end_row();

                ui.label(tr("속도", "Baud rate"));
                egui::ComboBox::from_id_salt("baud")
                    .width(110.0)
                    .selected_text(self.s.serial.baud.to_string())
                    .show_ui(ui, |ui| {
                        for b in BAUDS {
                            ui.selectable_value(&mut self.s.serial.baud, b, b.to_string());
                        }
                    });
                ui.end_row();

                ui.label(tr("데이터 비트", "Data bits"));
                egui::ComboBox::from_id_salt("databits")
                    .width(110.0)
                    .selected_text(self.s.serial.data_bits.to_string())
                    .show_ui(ui, |ui| {
                        for d in [8u8, 7, 6, 5] {
                            ui.selectable_value(&mut self.s.serial.data_bits, d, d.to_string());
                        }
                    });
                ui.end_row();

                ui.label(tr("패리티", "Parity"));
                let pl = |p: Parity| match p {
                    Parity::None => tr("없음 (None)", "None"),
                    Parity::Odd => tr("홀수 (Odd)", "Odd"),
                    Parity::Even => tr("짝수 (Even)", "Even"),
                };
                egui::ComboBox::from_id_salt("parity").width(110.0).selected_text(pl(self.s.serial.parity)).show_ui(
                    ui,
                    |ui| {
                        for p in [Parity::None, Parity::Odd, Parity::Even] {
                            ui.selectable_value(&mut self.s.serial.parity, p, pl(p));
                        }
                    },
                );
                ui.end_row();

                ui.label(tr("정지 비트", "Stop bits"));
                egui::ComboBox::from_id_salt("stop")
                    .width(110.0)
                    .selected_text(self.s.serial.stop_bits.to_string())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.s.serial.stop_bits, 1, "1");
                        ui.selectable_value(&mut self.s.serial.stop_bits, 2, "2");
                    });
                ui.end_row();

                ui.label(tr("흐름 제어", "Flow control"));
                let fl = |f: Flow| match f {
                    Flow::None => tr("없음", "None"),
                    Flow::Hardware => "RTS/CTS",
                    Flow::Software => "XON/XOFF",
                };
                egui::ComboBox::from_id_salt("flow").width(110.0).selected_text(fl(self.s.serial.flow)).show_ui(
                    ui,
                    |ui| {
                        for f in [Flow::None, Flow::Hardware, Flow::Software] {
                            ui.selectable_value(&mut self.s.serial.flow, f, fl(f));
                        }
                    },
                );
                ui.end_row();
            });
        });

        ui.add_space(12.0);
        let (label, fill) = match self.state {
            State::Idle => (tr("●  연결", "●  Connect"), Color32::from_rgb(34, 139, 84)),
            State::Opening => (tr("연결 중…", "Connecting…"), Color32::from_rgb(120, 120, 120)),
            State::Open => (tr("■  끊기", "■  Disconnect"), Color32::from_rgb(196, 52, 52)),
            State::Closing => (tr("끊는 중…", "Disconnecting…"), Color32::from_rgb(120, 120, 120)),
        };
        let btn = egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::WHITE))
            .fill(fill)
            .min_size(egui::vec2(ui.available_width(), 38.0));
        let resp = ui.add_enabled(matches!(self.state, State::Idle | State::Open), btn);
        if resp.clicked() {
            match self.state {
                State::Idle => self.connect(ctx),
                State::Open => self.disconnect(),
                _ => {}
            }
        }
        ui.label(RichText::new(tr("단축키: F2 연결/끊기", "Shortcut: F2 connect/disconnect")).weak().small());

        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new(tr("제어 신호", "Control lines")).strong());
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.s.serial.dtr, "DTR").changed() {
                if let Some(c) = &self.conn {
                    c.send(Cmd::SetDtr(self.s.serial.dtr));
                }
            }
            ui.add_enabled_ui(self.s.serial.flow != Flow::Hardware, |ui| {
                if ui.checkbox(&mut self.s.serial.rts, "RTS").changed() {
                    if let Some(c) = &self.conn {
                        c.send(Cmd::SetRts(self.s.serial.rts));
                    }
                }
            });
            if ui
                .add_enabled(self.state == State::Open, egui::Button::new(tr("장치 리셋", "Reset device")))
                .on_hover_text(tr(
                    "DTR/RTS로 장치를 다시 시작합니다 (ESP32·아두이노 등)",
                    "Restarts the device with DTR/RTS (ESP32, Arduino …)",
                ))
                .clicked()
            {
                if let Some(c) = &self.conn {
                    c.send(Cmd::Reset);
                }
            }
        });
        let sig = self.signals;
        ui.horizontal_wrapped(|ui| {
            for (name, on) in [
                ("CTS", sig.map(|s| s.cts)),
                ("DSR", sig.map(|s| s.dsr)),
                ("CD", sig.map(|s| s.cd)),
                ("RI", sig.map(|s| s.ri)),
            ] {
                led(ui, name, on);
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new(tr("카운터", "Counters")).strong());
        let unit = tr("바이트", "bytes");
        egui::Grid::new("counters").num_columns(2).show(ui, |ui| {
            ui.label(tr("수신 (RX)", "Received (RX)"));
            ui.label(RichText::new(format!("{} {unit}", group(self.rx_count))).monospace());
            ui.end_row();
            ui.label(tr("송신 (TX)", "Sent (TX)"));
            ui.label(RichText::new(format!("{} {unit}", group(self.tx_count))).monospace());
            ui.end_row();
        });
        if ui.button(tr("카운터 초기화", "Reset counters")).clicked() {
            self.rx_count = 0;
            self.tx_count = 0;
        }

        ui.add_space(10.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("언어", "Language"));
            let before = self.s.lang;
            egui::ComboBox::from_id_salt("lang")
                .width(90.0)
                .selected_text(if self.s.lang == Lang::Ko { "한국어" } else { "English" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.s.lang, Lang::Ko, "한국어");
                    ui.selectable_value(&mut self.s.lang, Lang::En, "English");
                });
            if before != self.s.lang {
                lang::set(self.s.lang);
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(lang::title().to_string()));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let t = if self.s.dark { tr("☀ 밝은 테마", "☀ Light theme") } else { tr("☾ 어두운 테마", "☾ Dark theme") };
            if ui.button(t).clicked() {
                self.s.dark = !self.s.dark;
                apply_theme(ctx, self.s.dark);
            }
            ui.toggle_value(&mut self.s.show_macros, tr("빠른 전송 창", "Quick send panel"));
        });
        ui.add_space(6.0);
    }

    fn refresh_ports(&mut self) {
        self.ports = conn::list_ports();
        if self.s.serial.port.is_empty() {
            if let Some(p) = self.ports.first() {
                self.s.serial.port = p.name.clone();
            }
        }
        let n = self.ports.len();
        self.notify(if lang::en() { format!("{n} port(s) found") } else { format!("포트 {n}개 발견") }, false);
    }

    fn ui_toolbar(&mut self, ui: &mut egui::Ui) {
        let before = self.s.view.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("보기", "View")).strong());
            for m in ViewMode::ALL {
                ui.selectable_value(&mut self.s.view.mode, m, RichText::new(m.label()).monospace())
                    .on_hover_text(match m {
                        ViewMode::Ascii => tr(
                            "ASCII 텍스트 (0x80 이상·제어문자는 <XX>로 표시)",
                            "ASCII text (bytes 0x80+ and control codes shown as <XX>)",
                        ),
                        ViewMode::Utf8 => tr(
                            "UTF-8 텍스트 (나뉘어 도착한 한글도 깨지지 않게 이어서 해석)",
                            "UTF-8 text (characters split across reads are joined correctly)",
                        ),
                        ViewMode::EucKr => tr("EUC-KR / CP949 한글 텍스트", "EUC-KR / CP949 Korean text"),
                        ViewMode::Hex => tr("HEX 바이트 + ASCII 열", "HEX bytes + ASCII column"),
                    });
            }
            ui.separator();
            ui.checkbox(&mut self.s.show_time, tr("시간", "Time"));
            ui.checkbox(&mut self.s.show_dir, tr("송수신", "RX/TX"))
                .on_hover_text(tr("각 줄 앞에 RX / TX 표시", "Show RX / TX in front of each line"));
            ui.checkbox(&mut self.s.view.gap_split, tr("줄나눔", "Split"))
                .on_hover_text(tr(
                    "데이터가 지정한 시간 이상 끊기면 새 줄에서 표시 (패킷 구분)",
                    "Start a new line when data pauses longer than this (packet split)",
                ));
            ui.add_enabled(
                self.s.view.gap_split,
                egui::DragValue::new(&mut self.s.view.gap_ms).range(1..=60000).suffix(" ms"),
            );
            if self.s.view.mode == ViewMode::Hex {
                ui.label(tr("줄당", "Per line"));
                egui::ComboBox::from_id_salt("perline")
                    .width(46.0)
                    .selected_text(self.s.view.hex_per_line.to_string())
                    .show_ui(ui, |ui| {
                        for n in [8usize, 16, 32] {
                            ui.selectable_value(&mut self.s.view.hex_per_line, n, n.to_string());
                        }
                    });
            }
            ui.checkbox(&mut self.s.autoscroll, tr("자동 스크롤", "Auto scroll"));
            ui.separator();
            if ui
                .button(tr("🗑 지우기", "🗑 Clear"))
                .on_hover_text(tr("화면 지우기 (Ctrl+L)", "Clear the view (Ctrl+L)"))
                .clicked()
            {
                self.clear_log();
            }
            if ui
                .button(tr("복사", "Copy"))
                .on_hover_text(tr("보이는 내용을 모두 클립보드로", "Copy everything shown to the clipboard"))
                .clicked()
            {
                let t = self.view_text();
                ui.ctx().copy_text(t);
                self.notify(tr("클립보드에 복사했습니다.", "Copied to the clipboard."), false);
            }
            ui.menu_button(tr("저장 ▾", "Save ▾"), |ui| {
                if ui.button(tr("화면 내용 저장 (.txt)", "Save view (.txt)")).clicked() {
                    ui.close_menu();
                    self.save_log();
                }
                if ui.button(tr("수신 원본 저장 (.bin)", "Save raw RX (.bin)")).clicked() {
                    ui.close_menu();
                    self.save_raw();
                }
            });
        });
        if before != self.s.view {
            self.rebuild_view();
        }
    }

    fn ui_log(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        let (c_rx, c_tx, c_info, c_err, c_time, c_side) = if dark {
            (
                Color32::from_rgb(140, 220, 150),
                Color32::from_rgb(120, 180, 255),
                Color32::from_gray(150),
                Color32::from_rgb(255, 120, 110),
                Color32::from_gray(115),
                Color32::from_gray(160),
            )
        } else {
            (
                Color32::from_rgb(20, 110, 40),
                Color32::from_rgb(20, 80, 200),
                Color32::from_gray(110),
                Color32::from_rgb(200, 30, 30),
                Color32::from_gray(140),
                Color32::from_gray(100),
            )
        };
        let bg = if dark { Color32::from_gray(22) } else { Color32::from_gray(252) };
        let font = FontId::monospace(13.0);
        let row_h = ui.fonts(|f| f.row_height(&font));
        let n = self.r.lines.len();
        let hex = self.s.view.mode == ViewMode::Hex;
        let hex_w = self.s.view.hex_per_line.clamp(4, 64) * 3 - 1;
        let show_time = self.s.show_time;
        let show_dir = self.s.show_dir;

        egui::Frame::new()
            .fill(bg)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if n == 0 {
                    ui.centered_and_justified(|ui| {
                        let msg = if self.state == State::Open {
                            tr(
                                "수신 대기 중… 데이터가 들어오면 여기에 표시됩니다.",
                                "Waiting for data… received data appears here.",
                            )
                        } else {
                            tr(
                                "포트를 고르고 [연결]을 누르면 수신 데이터가 여기에 표시됩니다.",
                                "Choose a port and press [Connect]; received data appears here.",
                            )
                        };
                        ui.label(RichText::new(msg).color(c_info).size(14.0));
                    });
                    return;
                }
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .stick_to_bottom(self.s.autoscroll)
                    .show_rows(ui, row_h, n, |ui, range| {
                        // rows must be exactly one text line tall (no gap), so block-character
                        // pictures such as QR codes / barcodes stay joined
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        ui.spacing_mut().interact_size.y = 0.0;
                        for i in range {
                            let l = &self.r.lines[i];
                            let fmt = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
                            let col = match l.dir {
                                Dir::Rx => c_rx,
                                Dir::Tx => c_tx,
                                Dir::Info => c_info,
                                Dir::Error => c_err,
                            };
                            ui.horizontal(|ui| {
                                // time and RX/TX labels are not selectable: dragging selects only the data
                                if show_time || show_dir {
                                    let mut pre = egui::text::LayoutJob::default();
                                    if show_time {
                                        pre.append(&format!("{} ", l.ts), 0.0, fmt(c_time));
                                    }
                                    if show_dir {
                                        pre.append(&format!("{}  ", Renderer::line_tag(l.dir)), 0.0, fmt(col));
                                    }
                                    ui.add(
                                        egui::Label::new(pre)
                                            .selectable(false)
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                }
                                let mut job = egui::text::LayoutJob::default();
                                if hex && matches!(l.dir, Dir::Rx | Dir::Tx) {
                                    job.append(&format!("{:<w$}", l.text, w = hex_w), 0.0, fmt(col));
                                    job.append(&format!("   {}", l.side), 0.0, fmt(c_side));
                                } else {
                                    job.append(if l.text.is_empty() { " " } else { &l.text }, 0.0, fmt(col));
                                }
                                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                            });
                        }
                    });
            });
    }

    fn ui_send(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        let payload = self.main_payload();
        let mut do_send = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("전송", "Send")).strong());
            ui.selectable_value(&mut self.s.send_mode, SendMode::Text, tr("텍스트", "Text"));
            ui.selectable_value(&mut self.s.send_mode, SendMode::Hex, "HEX");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can = self.state == State::Open && matches!(&payload, Ok(b) if !b.is_empty());
                let b = egui::Button::new(RichText::new(tr("전송 ▶", "Send ▶")).strong())
                    .min_size(egui::vec2(80.0, 26.0));
                if ui.add_enabled(can, b).clicked() {
                    do_send = true;
                }
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.s.input)
                        .font(egui::TextStyle::Monospace)
                        .hint_text(match self.s.send_mode {
                            SendMode::Text => {
                                tr("보낼 텍스트 (Enter 전송, ↑↓ 이전 기록)", "Text to send (Enter sends, ↑↓ history)")
                            }
                            SendMode::Hex => tr(
                                "예: 02 41 42 0D 0A  또는 0x02,0x41  (Enter 전송)",
                                "e.g. 02 41 42 0D 0A  or 0x02,0x41  (Enter sends)",
                            ),
                        })
                        .desired_width(ui.available_width()),
                );
                if self.focus_input {
                    resp.request_focus();
                    self.focus_input = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    do_send = true;
                    resp.request_focus();
                }
                if resp.has_focus() && !self.s.history.is_empty() {
                    let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
                    let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                    let len = self.s.history.len();
                    if up {
                        let p = match self.hist_pos {
                            None => len - 1,
                            Some(p) => p.saturating_sub(1),
                        };
                        self.hist_pos = Some(p);
                        self.s.input = self.s.history[p].clone();
                    } else if down {
                        match self.hist_pos {
                            Some(p) if p + 1 < len => {
                                self.hist_pos = Some(p + 1);
                                self.s.input = self.s.history[p + 1].clone();
                            }
                            _ => {
                                self.hist_pos = None;
                                self.s.input.clear();
                            }
                        }
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(self.s.send_mode == SendMode::Text, |ui| {
                ui.label(tr("줄끝", "Line end"));
                egui::ComboBox::from_id_salt("lineend")
                    .width(80.0)
                    .selected_text(self.s.line_end.label())
                    .show_ui(ui, |ui| {
                        for le in LineEnd::ALL {
                            ui.selectable_value(&mut self.s.line_end, le, le.label());
                        }
                    });
                ui.checkbox(&mut self.s.escapes, tr("\\r \\n \\xHH 해석", "Use \\r \\n \\xHH"))
                    .on_hover_text(tr(
                        "텍스트 안의 \\r \\n \\t \\0 \\e \\xHH 를 실제 바이트로 바꿔 보냅니다",
                        "Turns \\r \\n \\t \\0 \\e \\xHH in the text into real bytes",
                    ));
                ui.label(tr("인코딩", "Encoding"));
                egui::ComboBox::from_id_salt("enc")
                    .width(110.0)
                    .selected_text(self.s.send_enc.label())
                    .show_ui(ui, |ui| {
                        for e in [TextEnc::Utf8, TextEnc::EucKr] {
                            ui.selectable_value(&mut self.s.send_enc, e, e.label());
                        }
                    });
            });
            ui.separator();
            ui.checkbox(&mut self.s.repeat, tr("반복 전송", "Repeat"));
            ui.add(egui::DragValue::new(&mut self.s.repeat_ms).range(10..=3_600_000).suffix(" ms"));
            ui.separator();
            ui.checkbox(&mut self.s.clear_input_after_send, tr("전송 후 입력 지우기", "Clear after send"));
            ui.separator();
            if ui.button(tr("📁 파일 전송", "📁 Send file")).clicked() {
                self.send_file();
            }
        });
        ui.horizontal(|ui| {
            match &payload {
                Ok(b) if b.is_empty() => {
                    ui.label(RichText::new(tr("보낼 내용 없음", "Nothing to send")).weak().small());
                }
                Ok(b) => {
                    let head = if lang::en() {
                        format!("{} byte(s) to send:  ", b.len())
                    } else {
                        format!("보낼 바이트 {}개:  ", b.len())
                    };
                    ui.label(
                        RichText::new(format!("{head}{}", codec::hex_preview(b, 40))).monospace().weak().small(),
                    );
                }
                Err(e) => {
                    ui.label(RichText::new(format!("⚠ {e}")).color(Color32::from_rgb(210, 60, 50)).small());
                }
            };
        });
        ui.add_space(4.0);
        if do_send {
            self.send_main();
        }
    }

    fn ui_macros(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(RichText::new(tr("빠른 전송", "Quick send")).strong().size(15.0));
        ui.label(
            RichText::new(tr(
                "텍스트는 \\r \\n \\xHH 사용 가능. 줄끝은 자동으로 붙지 않습니다.",
                "Text may use \\r \\n \\xHH. No line end is added automatically.",
            ))
            .weak()
            .small(),
        );
        ui.add_space(4.0);
        let mut clicked = None;
        let open = self.state == State::Open;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, m) in self.s.macros.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(58.0));
                    // right side first (send button, TXT/HEX), then the data box fills the space left
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let send_tip = format!("{} {} (Ctrl+{})", m.name, tr("전송", "send"), (i + 1) % 10);
                        if ui
                            .add_enabled(open && !m.data.is_empty(), egui::Button::new("▶"))
                            .on_hover_text(send_tip)
                            .clicked()
                        {
                            clicked = Some(i);
                        }
                        if ui
                            .selectable_label(m.hex, if m.hex { "HEX" } else { "TXT" })
                            .on_hover_text(tr("클릭해서 텍스트/HEX 전환", "Click to switch text/HEX"))
                            .clicked()
                        {
                            m.hex = !m.hex;
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut m.data)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(ui.available_width())
                                .hint_text(if m.hex { "01 02 03" } else { tr("텍스트", "text") }),
                        );
                    });
                });
                ui.add_space(2.0);
            }
        });
        if let Some(i) = clicked {
            self.send_macro(i);
        }
    }

    fn ui_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (dot, txt) = match self.state {
                State::Open => (Color32::from_rgb(40, 180, 90), format!("{}  {}", tr("연결됨", "Connected"), self.conn_desc)),
                State::Opening => (Color32::from_rgb(230, 170, 30), tr("연결 중…", "Connecting…").to_string()),
                State::Closing => (Color32::from_rgb(230, 170, 30), tr("끊는 중…", "Disconnecting…").to_string()),
                State::Idle => (Color32::from_gray(140), tr("연결 안 됨", "Not connected").to_string()),
            };
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, dot);
            ui.label(txt);
            ui.separator();
            ui.label(RichText::new(format!("RX {}  /  TX {}", group(self.rx_count), group(self.tx_count))).monospace());
            ui.separator();
            ui.label(format!("{} {}", group(self.r.lines.len() as u64), tr("줄", "lines")));
            if let Some((msg, err, t)) = &self.notice {
                if t.elapsed() < Duration::from_secs(8) {
                    ui.separator();
                    let c = if *err { Color32::from_rgb(210, 60, 50) } else { ui.visuals().text_color() };
                    ui.label(RichText::new(msg).color(c));
                }
            }
        });
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (f2, ctrl_l, digit) = ctx.input(|i| {
            let mut digit = None;
            if i.modifiers.command {
                for (k, n) in [
                    (egui::Key::Num1, 0),
                    (egui::Key::Num2, 1),
                    (egui::Key::Num3, 2),
                    (egui::Key::Num4, 3),
                    (egui::Key::Num5, 4),
                    (egui::Key::Num6, 5),
                    (egui::Key::Num7, 6),
                    (egui::Key::Num8, 7),
                    (egui::Key::Num9, 8),
                    (egui::Key::Num0, 9),
                ] {
                    if i.key_pressed(k) {
                        digit = Some(n);
                    }
                }
            }
            (i.key_pressed(egui::Key::F2), i.modifiers.command && i.key_pressed(egui::Key::L), digit)
        });
        if f2 {
            match self.state {
                State::Idle => self.connect(ctx),
                State::Open => self.disconnect(),
                _ => {}
            }
        }
        if ctrl_l {
            self.clear_log();
        }
        if let Some(d) = digit {
            if d < self.s.macros.len() && self.state == State::Open {
                self.send_macro(d);
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frame += 1;
        if shot.frame >= 120 && !shot.requested {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let path = shot.path.clone();
        let img = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = img {
            let [w, h] = img.size;
            let mut buf = Vec::with_capacity(w * h * 4);
            for p in &img.pixels {
                buf.extend_from_slice(&p.to_srgba_unmultiplied());
            }
            if let Some(dir) = path.parent() {
                if !dir.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(dir);
                }
            }
            if let Err(e) = image::save_buffer(&path, &buf, w as u32, h as u32, image::ColorType::Rgba8) {
                eprintln!("screenshot save failed: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.handle_keys(ctx);

        if self.s.repeat && self.state == State::Open {
            let iv = Duration::from_millis(self.s.repeat_ms.max(10) as u64);
            let el = self.last_repeat.elapsed();
            if el >= iv {
                self.last_repeat = Instant::now();
                self.send_main();
                ctx.request_repaint_after(iv);
            } else {
                ctx.request_repaint_after(iv - el);
            }
        }

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.add_space(2.0);
            self.ui_status(ui);
            ui.add_space(2.0);
        });
        egui::TopBottomPanel::bottom("send").resizable(false).show(ctx, |ui| self.ui_send(ui));
        egui::SidePanel::left("conn").resizable(true).default_width(250.0).min_width(150.0).show(ctx, |ui| {
            self.ui_connection(ui, ctx)
        });
        if self.s.show_macros {
            egui::SidePanel::right("macros").resizable(true).default_width(320.0).min_width(150.0).show(ctx, |ui| {
                self.ui_macros(ui)
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            self.ui_toolbar(ui);
            ui.add_space(4.0);
            self.ui_log(ui);
        });

        if let Some((_, _, t)) = &self.notice {
            if t.elapsed() < Duration::from_secs(8) {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            self.disconnect();
            self.save_settings();
        }
        self.handle_screenshot(ctx);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_settings();
    }
}

fn led(ui: &mut egui::Ui, name: &str, on: Option<bool>) {
    let c = match on {
        Some(true) => Color32::from_rgb(40, 200, 90),
        Some(false) => Color32::from_rgb(90, 90, 90),
        None => Color32::from_gray(170),
    };
    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 5.0, c);
    ui.label(RichText::new(name).small());
    ui.add_space(4.0);
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
    ctx.style_mut(|s| {
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
    });
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Korean (and other CJK) glyphs from Windows system fonts, used as fallback after the defaults.
    let candidates = [
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\gulim.ttc",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("korean".into(), Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push("korean".into());
            }
            break;
        }
    }
    // Symbols (arrows, ⟳ etc.) if available
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\seguisym.ttf") {
        fonts.font_data.insert("symbols".into(), Arc::new(egui::FontData::from_owned(bytes)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(fam).or_default().push("symbols".into());
        }
    }
    ctx.set_fonts(fonts);
}
