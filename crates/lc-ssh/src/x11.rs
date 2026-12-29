use lc_protocol::X11Mode;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::{debug, info, warn};
use uuid::Uuid;

const X11_AUTH_PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
const X11_START_COOLDOWN: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11AuthPair {
    pub remote_cookie: [u8; 16],
    /// If `Some(local_cookie)`, rewrites the incoming auth cookie to `local_cookie`.
    /// If `None`, verifies `remote_cookie` and strips auth bytes (for custom X11 servers
    /// without matching local authority cookies).
    pub local_cookie: Option<[u8; 16]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedX11Target {
    pub host: String,
    pub display: u16,
    pub port: u16,
    pub local_cookie: [u8; 16],
    pub executable_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11ForwardTarget {
    pub host: String,
    pub port: u16,
    pub display: u16,
    pub remote_cookie_hex: String,
    pub auth_rewrite: Option<X11AuthPair>,
    pub executable_path: Option<PathBuf>,
}

struct ManagedX11State {
    child: Option<Child>,
    target: Option<ManagedX11Target>,
    auth_dir: Option<PathBuf>,
    failed_until: Option<(Instant, String)>,
}

impl Default for ManagedX11State {
    fn default() -> Self {
        Self {
            child: None,
            target: None,
            auth_dir: None,
            failed_until: None,
        }
    }
}

impl ManagedX11State {
    fn release(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(dir) = self.auth_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.target = None;
    }
}

static MANAGED_X11_ASYNC: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static MANAGED_X11_STATE: OnceLock<Mutex<ManagedX11State>> = OnceLock::new();
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

fn x11_start_lock() -> &'static tokio::sync::Mutex<()> {
    MANAGED_X11_ASYNC.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn x11_state() -> &'static Mutex<ManagedX11State> {
    MANAGED_X11_STATE.get_or_init(|| Mutex::new(ManagedX11State::default()))
}

/// Maps an X11 display number (e.g. `0`, `10`, `50`) to its TCP port (`6000 + display`).
pub const fn x11_tcp_port(display: u16) -> u16 {
    6000u16.saturating_add(display)
}

/// Encodes a 16-byte cookie as lowercase hex.
pub fn encode_cookie_hex(cookie: &[u8; 16]) -> String {
    cookie.iter().fold(String::with_capacity(32), |mut acc, b| {
        use std::fmt::Write;
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

/// Generates a 16-byte cookie safe for VcXsrv reading `Xauthority` in Windows text mode.
/// Excludes `0x0A` (LF), `0x0D` (CR), and `0x1A` (SUB/EOF) which corrupt the authority file.
pub fn create_xauthority_cookie() -> [u8; 16] {
    let mut cookie = [0u8; 16];
    let mut filled = 0usize;
    while filled < 16 {
        for byte in *Uuid::new_v4().as_bytes() {
            if filled == 16 {
                break;
            }
            if !matches!(byte, 0x0A | 0x0D | 0x1A) {
                cookie[filled] = byte;
                filled += 1;
            }
        }
    }
    cookie
}

/// Encodes a single `FamilyWild` `MIT-MAGIC-COOKIE-1` record for `Xauthority`.
pub fn build_xauthority(display_num: u16, cookie: &[u8; 16]) -> Vec<u8> {
    const FAMILY_WILD: u16 = 0xFFFF;
    let display_str = display_num.to_string();
    let display_bytes = display_str.as_bytes();

    let mut out =
        Vec::with_capacity(10 + display_bytes.len() + X11_AUTH_PROTOCOL.len() + cookie.len());
    out.extend_from_slice(&FAMILY_WILD.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // empty address matches any host
    write_len_prefixed(&mut out, display_bytes);
    write_len_prefixed(&mut out, X11_AUTH_PROTOCOL.as_bytes());
    write_len_prefixed(&mut out, cookie);
    out
}

fn write_len_prefixed(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes[..usize::from(len)]);
}

const fn padded4(len: usize) -> usize {
    (len + 3) & !3
}

/// Builds a little-endian (`0x6c`) X11 v11 connection setup probe packet.
pub fn build_x11_setup_packet(cookie: Option<&[u8]>) -> Vec<u8> {
    let (proto, data): (&[u8], &[u8]) = match cookie {
        Some(c) => (X11_AUTH_PROTOCOL.as_bytes(), c),
        None => (&[], &[]),
    };
    let mut pkt = vec![0u8; 12 + padded4(proto.len()) + padded4(data.len())];
    pkt[0] = 0x6c; // LSBFirst
    pkt[2..4].copy_from_slice(&11u16.to_le_bytes()); // protocol major 11
    let proto_len = u16::try_from(proto.len()).unwrap_or(0);
    let data_len = u16::try_from(data.len()).unwrap_or(0);
    pkt[6..8].copy_from_slice(&proto_len.to_le_bytes());
    pkt[8..10].copy_from_slice(&data_len.to_le_bytes());
    pkt[12..12 + proto.len()].copy_from_slice(proto);
    let data_off = 12 + padded4(proto.len());
    pkt[data_off..data_off + data.len()].copy_from_slice(data);
    pkt
}

/// Validates an X11 setup prefix against `auth.remote_cookie` and substitutes `auth.local_cookie`.
/// Returns `Ok(None)` when more bytes are needed from the stream.
pub fn rewrite_x11_setup_prefix(
    packet: &[u8],
    auth: &X11AuthPair,
) -> Result<Option<Vec<u8>>, &'static str> {
    if packet.len() < 12 {
        return Ok(None);
    }
    let little = match packet[0] {
        0x6c => true,
        0x42 => false,
        _ => return Err("Invalid X11 byte order"),
    };
    let read_u16 = |off: usize| -> u16 {
        let pair = [packet[off], packet[off + 1]];
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    };
    let major = read_u16(2);
    let name_len = usize::from(read_u16(6));
    let data_len = usize::from(read_u16(8));
    if major != 11 || name_len != X11_AUTH_PROTOCOL.len() || data_len != auth.remote_cookie.len() {
        return Err("Invalid X11 authorization header");
    }
    let cookie_off = 12 + padded4(name_len);
    let total = cookie_off + padded4(data_len);
    if packet.len() < total {
        return Ok(None);
    }
    if &packet[12..12 + name_len] != X11_AUTH_PROTOCOL.as_bytes() {
        return Err("Unsupported X11 authentication protocol");
    }
    let incoming_cookie = &packet[cookie_off..cookie_off + data_len];
    if !bool::from(incoming_cookie.ct_eq(&auth.remote_cookie)) {
        return Err("Invalid X11 session cookie");
    }
    let mut out = packet.to_vec();
    if let Some(local_cookie) = auth.local_cookie {
        out[cookie_off..cookie_off + data_len].copy_from_slice(&local_cookie);
    } else {
        // Verified remote_cookie; strip auth name/data for custom target.
        out[6..8].copy_from_slice(&0u16.to_le_bytes());
        out[8..10].copy_from_slice(&0u16.to_le_bytes());
        out.drain(12..total);
    }
    Ok(Some(out))
}

/// Returns candidate local X11 server executable paths (`VcXsrv` / `Xming`).
pub fn candidate_x11_executables(custom_path: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(custom) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(PathBuf::from(custom));
    }

    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for depth in 0..4 {
            let Some(dir) = cur else {
                break;
            };
            if depth == 0 {
                out.push(dir.join("vcxsrv-runtime").join("vcxsrv.exe"));
            }
            push_bundled_candidates(&mut out, dir);
            cur = dir.parent();
        }
    }

    #[cfg(windows)]
    {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            let p = PathBuf::from(pf);
            out.push(p.join("VcXsrv").join("vcxsrv.exe"));
            out.push(p.join("Xming").join("Xming.exe"));
        }
        if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
            let p = PathBuf::from(pf86);
            out.push(p.join("VcXsrv").join("vcxsrv.exe"));
            out.push(p.join("Xming").join("Xming.exe"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            out.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("VcXsrv")
                    .join("vcxsrv.exe"),
            );
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        push_bundled_candidates(&mut out, &cwd);
    }

    out
}

fn push_bundled_candidates(out: &mut Vec<PathBuf>, base: &Path) {
    out.push(
        base.join("third-party")
            .join("vcxsrv-runtime")
            .join("vcxsrv.exe"),
    );
    out.push(base.join("assets").join("vcxsrv").join("vcxsrv.exe"));
}

/// Returns the first existing local X11 server executable, if installed or bundled.
pub fn detect_x11_executable(custom_path: Option<&str>) -> Option<PathBuf> {
    candidate_x11_executables(custom_path)
        .into_iter()
        .find(|p| p.is_file())
}

/// Probes whether a TCP listener accepts connections at `host:port`.
pub async fn probe_x11_tcp(host: &str, port: u16) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_millis(250), TcpStream::connect((host, port))).await,
        Ok(Ok(_))
    )
}

/// Probes whether an X11 listener accepts the given setup packet (reply byte 0 == `1`).
pub async fn probe_x11_setup(host: &str, port: u16, packet: &[u8]) -> bool {
    let Ok(Ok(mut stream)) =
        tokio::time::timeout(Duration::from_millis(800), TcpStream::connect((host, port))).await
    else {
        return false;
    };
    let _ = stream.set_nodelay(true);
    if tokio::time::timeout(Duration::from_millis(800), stream.write_all(packet))
        .await
        .is_err()
    {
        return false;
    }
    let mut byte = [0u8; 1];
    matches!(
        tokio::time::timeout(Duration::from_millis(800), stream.read_exact(&mut byte)).await,
        Ok(Ok(_)) if byte[0] == 1
    )
}

/// Probes an authenticated X11 v11 setup handshake with `MIT-MAGIC-COOKIE-1`.
pub async fn probe_authenticated_x11(host: &str, port: u16, cookie: &[u8; 16]) -> bool {
    let pkt = build_x11_setup_packet(Some(cookie));
    probe_x11_setup(host, port, &pkt).await
}

fn port_free_loopback(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Ensures the shared managed portable VcXsrv server is running on a free display (50..=99)
/// with text-mode-safe cookie authentication enabled.
pub async fn ensure_managed_x11(
    custom_exe: Option<&str>,
    retry_now: bool,
) -> Result<ManagedX11Target, String> {
    if SHUTTING_DOWN.load(Ordering::SeqCst) {
        return Err("应用正在退出，跳过 X11 启动".to_owned());
    }
    let _guard = x11_start_lock().lock().await;
    if SHUTTING_DOWN.load(Ordering::SeqCst) {
        return Err("应用正在退出，跳过 X11 启动".to_owned());
    }

    let trimmed_custom = custom_exe.map(str::trim).filter(|s| !s.is_empty());
    let resolved_exe = if let Some(custom) = trimmed_custom {
        let path = PathBuf::from(custom);
        if !path.is_file() {
            return Err(format!("指定的 X11 可执行文件不存在: {}", path.display()));
        }
        path
    } else {
        let Some(exe) = detect_x11_executable(None) else {
            let msg = "未找到内置或已安装的 X11 运行时（可运行 scripts/prepare-x11-runtime.ps1 或安装 VcXsrv）".to_owned();
            set_start_failure(&msg);
            return Err(msg);
        };
        exe
    };

    let cached = {
        let Ok(mut st) = x11_state().lock() else {
            return Err("X11 state lock poisoned".to_owned());
        };
        if retry_now {
            st.failed_until = None;
        }
        if let Some((until, ref msg)) = st.failed_until
            && Instant::now() < until
        {
            return Err(msg.clone());
        }
        let alive = st
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if alive {
            st.target
                .clone()
                .filter(|t| t.executable_path == resolved_exe)
        } else {
            None
        }
    };

    if let Some(target) = cached
        && probe_authenticated_x11(&target.host, target.port, &target.local_cookie).await
    {
        return Ok(target);
    }

    if let Ok(mut st) = x11_state().lock() {
        st.release();
    }

    let exe = resolved_exe;

    for display_num in 50u16..=99 {
        let port = x11_tcp_port(display_num);
        if probe_x11_tcp("127.0.0.1", port).await || !port_free_loopback(port) {
            continue;
        }
        let auth_dir = std::env::temp_dir().join(format!("liteconnect-x11-{}", Uuid::new_v4()));
        if let Err(err) = std::fs::create_dir_all(&auth_dir) {
            let msg = format!("创建临时 Xauthority 目录失败: {err}");
            set_start_failure(&msg);
            return Err(msg);
        }
        let local_cookie = create_xauthority_cookie();
        let auth_file = auth_dir.join("Xauthority");
        if let Err(err) = std::fs::write(&auth_file, build_xauthority(display_num, &local_cookie)) {
            let _ = std::fs::remove_dir_all(&auth_dir);
            let msg = format!("写入 Xauthority 失败: {err}");
            set_start_failure(&msg);
            return Err(msg);
        }

        let mut cmd = Command::new(&exe);
        cmd.arg(format!(":{display_num}"))
            .arg("-multiwindow")
            .arg("-clipboard")
            .arg("-wgl")
            .arg("-auth")
            .arg(&auth_file)
            .arg("-listen")
            .arg("tcp")
            .arg("-silent-dup-error")
            .arg("-noreset")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&auth_dir);
                let msg = format!("启动 X11 服务失败 ({}): {err}", exe.display());
                set_start_failure(&msg);
                return Err(msg);
            }
        };
        if SHUTTING_DOWN.load(Ordering::SeqCst) {
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
            let _ = std::fs::remove_dir_all(&auth_dir);
            return Err("应用正在退出，已取消 X11 启动".to_owned());
        }

        let target = ManagedX11Target {
            host: "127.0.0.1".to_owned(),
            display: display_num,
            port,
            local_cookie,
            executable_path: exe.clone(),
        };

        if let Ok(mut st) = x11_state().lock() {
            st.child = Some(child);
            st.auth_dir = Some(auth_dir);
            st.target = Some(target.clone());
        }

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let exited = x11_state()
                .lock()
                .ok()
                .and_then(|mut st| st.child.as_mut().and_then(|c| c.try_wait().ok().flatten()))
                .is_some();
            if exited {
                break;
            }
            if probe_authenticated_x11("127.0.0.1", port, &local_cookie).await {
                // Verify anonymous and wrong-cookie setups are rejected.
                let wrong = create_xauthority_cookie();
                let wrong_ok = probe_authenticated_x11("127.0.0.1", port, &wrong).await;
                let anon_ok =
                    probe_x11_setup("127.0.0.1", port, &build_x11_setup_packet(None)).await;
                if wrong_ok || anon_ok {
                    stop_managed_x11();
                    let msg = format!(
                        "X11 服务安全校验失败：accepted {}",
                        if wrong_ok {
                            "invalid cookie"
                        } else {
                            "anonymous client"
                        }
                    );
                    set_start_failure(&msg);
                    return Err(msg);
                }
                if let Ok(mut st) = x11_state().lock() {
                    st.failed_until = None;
                }
                info!(exe = %exe.display(), display_num, port, "managed portable X11 server ready");
                return Ok(target);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        stop_managed_x11();
        if !probe_x11_tcp("127.0.0.1", port).await && port_free_loopback(port) {
            let msg = format!("X11 服务未在 10 秒内就绪 (display :{display_num})");
            set_start_failure(&msg);
            return Err(msg);
        }
    }

    let msg = "没有可用的本地 X11 端口 (50–99)".to_owned();
    set_start_failure(&msg);
    Err(msg)
}

fn set_start_failure(msg: &str) {
    if let Ok(mut st) = x11_state().lock() {
        st.failed_until = Some((Instant::now() + X11_START_COOLDOWN, msg.to_owned()));
    }
}

/// Stops the managed portable X11 server and deletes its temporary `Xauthority` directory.
pub fn stop_managed_x11() {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
    if let Ok(mut st) = x11_state().lock() {
        st.release();
    }
}

/// Prepares the X11 forwarding target for an SSH session (`Auto` managed server or `Manual` host:display).
pub async fn prepare_x11_target(
    mode: X11Mode,
    host: &str,
    display_num: u16,
    auto_start: bool,
    custom_exe: Option<&str>,
) -> Option<X11ForwardTarget> {
    match mode {
        X11Mode::Auto => {
            if !auto_start {
                warn!("X11 automatic start is disabled in settings; skipping X11 forwarding");
                return None;
            }
            match ensure_managed_x11(custom_exe, false).await {
                Ok(managed) => {
                    let remote_cookie = create_xauthority_cookie();
                    Some(X11ForwardTarget {
                        host: managed.host,
                        port: managed.port,
                        display: managed.display,
                        remote_cookie_hex: encode_cookie_hex(&remote_cookie),
                        auth_rewrite: Some(X11AuthPair {
                            remote_cookie,
                            local_cookie: Some(managed.local_cookie),
                        }),
                        executable_path: Some(managed.executable_path),
                    })
                }
                Err(err) => {
                    warn!(%err, "failed to prepare managed X11 server; continuing without X11");
                    None
                }
            }
        }
        X11Mode::Off => None,
        X11Mode::Custom => {
            let port = x11_tcp_port(display_num);
            if probe_x11_tcp(host, port).await {
                let remote_cookie = create_xauthority_cookie();
                debug!(host, port, display_num, "using manual X11 server target");
                Some(X11ForwardTarget {
                    host: host.to_owned(),
                    port,
                    display: display_num,
                    remote_cookie_hex: encode_cookie_hex(&remote_cookie),
                    auth_rewrite: Some(X11AuthPair {
                        remote_cookie,
                        local_cookie: None,
                    }),
                    executable_path: None,
                })
            } else {
                warn!(
                    host,
                    port,
                    display_num,
                    "manual X11 target is not reachable; skipping X11 forwarding"
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_display_to_tcp_port() {
        assert_eq!(x11_tcp_port(0), 6000);
        assert_eq!(x11_tcp_port(10), 6010);
        assert_eq!(x11_tcp_port(50), 6050);
    }

    #[test]
    fn xauthority_cookie_excludes_windows_text_mode_bytes() {
        for _ in 0..64 {
            let c = create_xauthority_cookie();
            assert!(!c.iter().any(|&b| matches!(b, 0x0A | 0x0D | 0x1A)));
            assert_eq!(encode_cookie_hex(&c).len(), 32);
        }
    }

    #[test]
    fn encodes_family_wild_xauthority_record() {
        let cookie = [0x11u8; 16];
        let data = build_xauthority(10, &cookie);
        assert_eq!(&data[0..2], &[0xFF, 0xFF]);
        assert_eq!(&data[2..4], &[0x00, 0x00]);
        assert_eq!(&data[4..8], &[0x00, 0x02, b'1', b'0']);
        assert_eq!(&data[8..10], &18u16.to_be_bytes());
        assert_eq!(&data[10..28], b"MIT-MAGIC-COOKIE-1");
        assert_eq!(&data[28..30], &16u16.to_be_bytes());
        assert_eq!(&data[30..46], &cookie);
        assert_eq!(data.len(), 46);
    }

    #[test]
    fn rewrites_le_and_be_setup_packets_and_rejects_wrong_cookie() {
        let remote = [0x22u8; 16];
        let local = [0x33u8; 16];
        let auth = X11AuthPair {
            remote_cookie: remote,
            local_cookie: Some(local),
        };

        // Little-endian setup + trailing payload
        let mut le = build_x11_setup_packet(Some(&remote));
        le.extend_from_slice(b"TAIL");
        assert_eq!(rewrite_x11_setup_prefix(&le[..8], &auth), Ok(None));
        assert_eq!(rewrite_x11_setup_prefix(&le[..20], &auth), Ok(None));
        let Ok(Some(rewritten)) = rewrite_x11_setup_prefix(&le, &auth) else {
            return;
        };
        let off = 12 + padded4(X11_AUTH_PROTOCOL.len());
        assert_eq!(&rewritten[off..off + 16], &local);
        assert_eq!(&rewritten[rewritten.len() - 4..], b"TAIL");

        // Big-endian setup
        let mut be = vec![0u8; 12 + padded4(X11_AUTH_PROTOCOL.len()) + 16];
        be[0] = 0x42;
        be[2..4].copy_from_slice(&11u16.to_be_bytes());
        be[6..8].copy_from_slice(&18u16.to_be_bytes());
        be[8..10].copy_from_slice(&16u16.to_be_bytes());
        be[12..30].copy_from_slice(X11_AUTH_PROTOCOL.as_bytes());
        be[off..off + 16].copy_from_slice(&remote);
        let Ok(Some(be_out)) = rewrite_x11_setup_prefix(&be, &auth) else {
            return;
        };
        assert_eq!(&be_out[off..off + 16], &local);

        // Wrong cookie rejected
        let bad = build_x11_setup_packet(Some(&[0x44u8; 16]));
        assert!(rewrite_x11_setup_prefix(&bad, &auth).is_err());
    }
}
