use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub port: u16,
    pub access_code: String,
    pub bind_mode: String, // "ipv6" or "ipv4"
    pub encoder: String,   // "cpu", "nvenc", "mf", "qsv", "amf"
    pub auto_start: bool,
    pub selected_ip: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: 18081,
            access_code: "888888".to_string(),
            bind_mode: "ipv6".to_string(),
            encoder: "cpu".to_string(),
            auto_start: true,
            selected_ip: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusInfo {
    pub running: bool,
    pub url: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IpOption {
    pub ip: String,
    pub label: String,
}

#[derive(Default)]
pub struct AppState {
    pub child: Mutex<Option<Child>>,
}

fn run_hidden(program: &str, args: &[&str]) {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.status();
}

fn sibling_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位程序路径: {e}"))?;
    exe.parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| "无法获取程序所在目录".to_string())
}

fn settings_file_path() -> Result<PathBuf, String> {
    Ok(sibling_dir()?.join("WeylusControl.settings.json"))
}

fn load_settings() -> Settings {
    if let Ok(path) = settings_file_path() {
        if let Ok(text) = fs::read_to_string(path) {
            if let Ok(s) = serde_json::from_str::<Settings>(&text) {
                return s;
            }
        }
    }
    Settings::default()
}

fn save_settings_to_disk(s: &Settings) -> Result<(), String> {
    let path = settings_file_path()?;
    let json = serde_json::to_string_pretty(s).map_err(|e| format!("配置序列化失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存配置失败: {e}"))
}

fn url_encode(input: &str) -> String {
    let mut out = String::new();
    for b in input.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn format_url_host(ip: &str) -> String {
    if ip.contains(':') && !ip.starts_with('[') {
        format!("[{}]", ip)
    } else {
        ip.to_string()
    }
}

fn all_ips() -> Vec<IpOption> {
    #[cfg(windows)]
    return win_ip_list();
    #[cfg(not(windows))]
    return Vec::new();
}

fn choose_display_ip(s: &Settings, ips: &[IpOption]) -> String {
    if !s.selected_ip.is_empty() && ips.iter().any(|i| i.ip == s.selected_ip) {
        return s.selected_ip.clone();
    }
    if s.bind_mode == "ipv6" {
        if let Some(found) = ips.iter().find(|i| i.ip.starts_with("2") || i.ip.starts_with("3")) {
            return found.ip.clone();
        }
    } else if let Some(found) = ips.iter().find(|i| i.ip.contains('.')) {
        return found.ip.clone();
    }
    ips.first().map(|i| i.ip.clone()).unwrap_or_else(|| "127.0.0.1".to_string())
}

fn build_url_for(s: &Settings) -> String {
    let ips = all_ips();
    let ip = choose_display_ip(s, &ips);
    let code_part = if s.access_code.is_empty() {
        String::new()
    } else {
        format!("?access_code={}", url_encode(&s.access_code))
    };
    format!("http://{}:{}{}", format_url_host(&ip), s.port, code_part)
}

fn is_listening(port: u16) -> bool {
    let targets: [String; 2] = ["::1".to_string(), "127.0.0.1".to_string()];
    for h in targets {
        if let Ok(addrs) = (h.as_str(), port).to_socket_addrs() {
            for sa in addrs.take(2) {
                if TcpStream::connect_timeout(&sa, Duration::from_millis(120)).is_ok() {
                    return true;
                }
            }
        }
    }
    false
}

fn compute_status(_app: &AppHandle) -> StatusInfo {
    let s = load_settings();
    let url = build_url_for(&s);
    let running = is_listening(s.port);
    StatusInfo {
        running,
        url,
        detail: if running {
            format!("端口 {} 正在监听服务", s.port)
        } else {
            "服务未运行".to_string()
        },
    }
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(c) = chars.next() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

static LOG_FILE_SLOT: std::sync::OnceLock<Mutex<Option<fs::File>>> = std::sync::OnceLock::new();

fn log_file_slot() -> &'static Mutex<Option<fs::File>> {
    LOG_FILE_SLOT.get_or_init(|| Mutex::new(None))
}

fn write_log_line_to_file(line: &str) {
    if let Ok(mut guard) = log_file_slot().lock() {
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "{}", line);
            let _ = f.flush();
        }
    }
}

fn start_log_reader<R: Read + Send + 'static>(reader: R, app: AppHandle) {
    std::thread::spawn(move || {
        // Read raw bytes so non-UTF8 codec output can never kill the reader thread and back up the pipe.
        let mut buf = BufReader::new(reader);
        let mut raw: Vec<u8> = Vec::with_capacity(512);
        loop {
            raw.clear();
            match buf.read_until(b'\n', &mut raw) {
                Ok(0) => break, // EOF: child closed stream
                Ok(_) => {
                    while raw.last() == Some(&b'\n') || raw.last() == Some(&b'\r') {
                        raw.pop();
                    }
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let clean = strip_ansi(&text);
                    write_log_line_to_file(&clean);
                    let _ = app.emit("server-log", clean);
                }
                Err(_) => {
                    // Transient read error: keep draining rather than abandoning the pipe.
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    });
}

fn stop_tracked_child(state: &AppState) {
    if let Ok(mut guard) = state.child.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn stop_server_inner(app: &AppHandle) -> StatusInfo {
    let state = app.state::<AppState>();
    stop_tracked_child(&state);
    #[cfg(windows)]
    run_hidden("taskkill.exe", &["/F", "/IM", "weylus.exe"]);
    std::thread::sleep(Duration::from_millis(350));
    write_log_line_to_file("[控制台] 服务已停止");
    let st = compute_status(app);
    let _ = app.emit("server-status", st.clone());
    let _ = app.emit("server-log", "[控制台] 服务已停止".to_string());
    if let Ok(mut guard) = log_file_slot().lock() {
        *guard = None;
    }
    st
}

fn start_server_inner(app: AppHandle, s: Settings) -> Result<StatusInfo, String> {
    if s.port == 0 {
        return Err("端口不能为 0".to_string());
    }
    save_settings_to_disk(&s)?;

    let dir = sibling_dir()?;
    let server_exe = dir.join("weylus.exe");
    if !server_exe.exists() {
        return Err(format!(
            "在控制台同级目录找不到 weylus.exe（期望路径: {}）。请把控制台放到 weylus 发行目录内运行。",
            server_exe.display()
        ));
    }

    stop_server_inner(&app);

    let bind_addr = if s.bind_mode == "ipv4" { "0.0.0.0" } else { "::" };
    let mut args: Vec<String> = vec![
        "--no-gui".to_string(),
        "--web-port".to_string(),
        s.port.to_string(),
        "--bind-address".to_string(),
        bind_addr.to_string(),
    ];
    if !s.access_code.trim().is_empty() {
        args.push("--access-code".to_string());
        args.push(s.access_code.trim().to_string());
    }
    match s.encoder.as_str() {
        "nvenc" => args.push("--try-nvenc".to_string()),
        "mf" => args.push("--try-mediafoundation".to_string()),
        "qsv" => args.push("--try-qsv".to_string()),
        "amf" => args.push("--try-amf".to_string()),
        _ => {} // "cpu": Constrained Baseline libx264
    }

    let mut cmd = Command::new(&server_exe);
    cmd.args(&args)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    // Reset and open a fresh per-run server log file beside the executable for easy inspection.
    if let Ok(mut guard) = log_file_slot().lock() {
        *guard = fs::File::create(dir.join("WeylusControl-server.log")).ok();
    }

    let mut child = cmd.spawn().map_err(|e| format!("启动 weylus.exe 失败: {e}"))?;
    let pid = child.id();
    if let Some(out) = child.stdout.take() {
        start_log_reader(out, app.clone());
    }
    if let Some(err) = child.stderr.take() {
        start_log_reader(err, app.clone());
    }

    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.child.lock() {
        *guard = Some(child);
    }

    let start_msg = format!(
        "[控制台] 已启动 Weylus 服务 PID={}，编码模式={}，绑定={}，端口={}",
        pid, s.encoder, bind_addr, s.port
    );
    write_log_line_to_file(&start_msg);
    let _ = app.emit("server-log", start_msg);

    // Give the server a moment to bind sockets before computing status.
    std::thread::sleep(Duration::from_millis(700));
    let st = compute_status(&app);
    let _ = app.emit("server-status", st.clone());
    Ok(st)
}

#[tauri::command]
fn get_settings() -> Settings {
    load_settings()
}

#[tauri::command]
fn save_settings(settings: Settings) -> Result<(), String> {
    save_settings_to_disk(&settings)
}

#[tauri::command]
fn list_ips() -> Vec<IpOption> {
    all_ips()
}

#[tauri::command]
fn get_status(app: AppHandle) -> StatusInfo {
    compute_status(&app)
}

#[tauri::command]
fn start_server(app: AppHandle, settings: Settings) -> Result<StatusInfo, String> {
    start_server_inner(app, settings)
}

#[tauri::command]
fn stop_server(app: AppHandle) -> StatusInfo {
    stop_server_inner(&app)
}

#[tauri::command]
fn get_qr_svg(url: String) -> Result<String, String> {
    let code = qrcode::QrCode::new(url.as_bytes()).map_err(|e| format!("二维码生成失败: {e:?}"))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(236, 236)
        .build())
}

#[tauri::command]
fn open_local_preview(settings: Settings) {
    let code_part = if settings.access_code.is_empty() {
        String::new()
    } else {
        format!("?access_code={}", url_encode(&settings.access_code))
    };
    let url = format!("http://127.0.0.1:{}{}", settings.port, code_part);
    #[cfg(windows)]
    run_hidden("rundll32.exe", &["url.dll,FileProtocolHandler", &url]);
}

pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            list_ips,
            get_status,
            start_server,
            stop_server,
            get_qr_svg,
            open_local_preview
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let settings = load_settings();
            let s_for_start = settings.clone();
            let h_for_start = handle.clone();
            if settings.auto_start {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(700));
                    if let Err(err) = start_server_inner(h_for_start.clone(), s_for_start) {
                        let _ = h_for_start.emit("server-log", format!("[控制台] 自动启动失败: {}", err));
                    }
                });
            } else {
                let _ = handle.emit(
                    "server-log",
                    format!("[控制台] 控制台已打开（自动启动未开启），配置保存在同级 settings 文件"),
                );
            }

            let h_status = handle.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(2));
                let st = compute_status(&h_status);
                let _ = h_status.emit("server-status", st);
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Weylus Control")
        .run(|app_handle, event| match event {
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => {
                let state = app_handle.state::<AppState>();
                stop_tracked_child(&state);
            }
            _ => {}
        });
}

// --- Windows native IP address enumeration via GetAdaptersAddresses (no extra crate needed) ---
#[cfg(windows)]
#[derive(Clone, Copy)]
#[repr(C)]
struct SocketAddress {
    sockaddr: *mut u8,
    _len: i32,
    _pad: i32,
}

#[cfg(windows)]
#[repr(C)]
struct UnicastAddress {
    _align: u64,
    next: *mut UnicastAddress,
    address: SocketAddress,
}

#[cfg(windows)]
#[repr(C)]
struct AdapterAddressesPrefix {
    _len_flags: u64,
    next: *mut AdapterAddressesPrefix,
    _name: *mut i8,
    first_unicast: *mut UnicastAddress,
}

#[cfg(windows)]
#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetAdaptersAddresses(
        family: u32,
        flags: u32,
        reserved: *mut core::ffi::c_void,
        addresses: *mut core::ffi::c_void,
        size_pointer: *mut u32,
    ) -> u32;
}

#[cfg(windows)]
fn win_ip_list() -> Vec<IpOption> {
    unsafe {
        let mut buf_size: u32 = 16384;
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..4 {
            buf = vec![0u64; (buf_size as usize + 7) / 8];
            let rc = GetAdaptersAddresses(
                0,     // AF_UNSPEC
                0x000E, // skip anycast, multicast, dns server addresses
                core::ptr::null_mut(),
                buf.as_mut_ptr() as *mut core::ffi::c_void,
                &mut buf_size,
            );
            if rc == 0 {
                break;
            }
            if rc != 111 {
                return Vec::new();
            }
        }
        if buf.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = buf.as_ptr() as *const AdapterAddressesPrefix;
        while !cur.is_null() {
            let mut u = (*cur).first_unicast;
            while !u.is_null() {
                let sa = (*u).address;
                let p = sa.sockaddr;
                if !p.is_null() {
                    let fam = *(p as *const u16);
                    if fam == 2 {
                        let b = std::slice::from_raw_parts(p.add(4), 4);
                        let ip = Ipv4Addr::new(b[0], b[1], b[2], b[3]);
                        if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() {
                            let text = ip.to_string();
                            if seen.insert(text.clone()) {
                                let kind = if text.starts_with("192.168.")
                                    || text.starts_with("10.")
                                    || text.starts_with("172.20.")
                                    || text.starts_with("172.2")
                                {
                                    "局域网 IPv4"
                                } else {
                                    "IPv4 地址"
                                };
                                out.push(IpOption {
                                    ip: text.clone(),
                                    label: format!("{}（{}）", text, kind),
                                });
                            }
                        }
                    } else if fam == 23 {
                        let b = std::slice::from_raw_parts(p.add(8), 16);
                        let mut arr = [0u8; 16];
                        arr.copy_from_slice(b);
                        let ip6 = Ipv6Addr::from(arr);
                        let seg0 = u16::from_be_bytes([arr[0], arr[1]]);
                        let is_link_local6 = (seg0 & 0xffc0) == 0xfe80;
                        if !ip6.is_loopback() && !is_link_local6 && !ip6.is_unspecified() {
                            let text = ip6.to_string();
                            if seen.insert(text.clone()) {
                                let is_global = text.starts_with('2') || text.starts_with('3');
                                let kind = if is_global { "公网/全局 IPv6" } else { "本地 IPv6" };
                                out.push(IpOption {
                                    ip: text.clone(),
                                    label: format!("{}（{}）", text, kind),
                                });
                            }
                        }
                    }
                }
                u = (*u).next;
            }
            cur = (*cur).next;
        }
        // Global IPv6 first, then IPv4, to match iPad cross-subnet preference.
        out.sort_by(|a, b| {
            let a_v6 = a.ip.contains(':');
            let b_v6 = b.ip.contains(':');
            b_v6.cmp(&a_v6).then_with(|| a.ip.cmp(&b.ip))
        });
        out
    }
}
