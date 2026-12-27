use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::net::TcpStream;
use tracing::{debug, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11ForwardTarget {
    pub host: String,
    pub port: u16,
    pub cookie_hex: String,
}

/// Maps an X11 display number (e.g. `0`, `10`, `50`) to its TCP port (`6000 + display`).
pub const fn x11_tcp_port(display: u16) -> u16 {
    6000u16.saturating_add(display)
}

/// Generates a random 16-byte MIT-MAGIC-COOKIE-1 token and its lowercase hex encoding.
pub fn generate_x11_cookie() -> ([u8; 16], String) {
    let bytes = *Uuid::new_v4().as_bytes();
    let hex = bytes.iter().fold(String::with_capacity(32), |mut acc, b| {
        use std::fmt::Write;
        let _ = write!(acc, "{b:02x}");
        acc
    });
    (bytes, hex)
}

/// Encodes a single `FamilyWild` MIT-MAGIC-COOKIE-1 record for `Xauthority`.
pub fn build_xauthority(display: u16, cookie: &[u8; 16]) -> Vec<u8> {
    const FAMILY_WILD: u16 = 0xFFFF;
    const PROTO: &[u8] = b"MIT-MAGIC-COOKIE-1";
    let display_str = display.to_string();
    let display_bytes = display_str.as_bytes();

    let mut out = Vec::with_capacity(10 + display_bytes.len() + PROTO.len() + cookie.len());
    out.extend_from_slice(&FAMILY_WILD.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // empty address matches any host
    write_len_prefixed(&mut out, display_bytes);
    write_len_prefixed(&mut out, PROTO);
    write_len_prefixed(&mut out, cookie);
    out
}

fn write_len_prefixed(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes[..usize::from(len)]);
}

/// Returns candidate local X11 server executable paths (`VcXsrv` / `Xming`).
pub fn candidate_x11_executables(custom_path: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(custom) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(PathBuf::from(custom));
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        push_bundled_candidates(&mut out, dir);
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_bundled_candidates(&mut out, &cwd);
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

    out
}

fn push_bundled_candidates(out: &mut Vec<PathBuf>, base: &Path) {
    out.push(base.join("third-party").join("vcxsrv-runtime").join("vcxsrv.exe"));
    out.push(base.join("assets").join("vcxsrv").join("vcxsrv.exe"));
}

/// Returns the first existing local X11 server executable, if installed or bundled.
pub fn detect_x11_executable(custom_path: Option<&str>) -> Option<PathBuf> {
    candidate_x11_executables(custom_path)
        .into_iter()
        .find(|p| p.is_file())
}

/// Probes whether a TCP X11 listener is reachable at `host:port`.
pub async fn probe_x11_tcp(host: &str, port: u16) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_millis(300), TcpStream::connect((host, port))).await,
        Ok(Ok(_))
    )
}

/// Ensures a local X11 server is reachable (starting `VcXsrv`/`Xming` if configured) and returns
/// the forwarding target with its MIT-MAGIC-COOKIE-1 credential.
pub async fn prepare_x11_target(
    host: &str,
    display_num: u16,
    auto_start: bool,
    custom_exe: Option<&str>,
) -> Option<X11ForwardTarget> {
    let port = x11_tcp_port(display_num);
    let (cookie_bytes, cookie_hex) = generate_x11_cookie();

    if probe_x11_tcp(host, port).await {
        debug!(host, port, display_num, "reusing existing X11 server listener");
        return Some(X11ForwardTarget {
            host: host.to_owned(),
            port,
            cookie_hex,
        });
    }

    let is_loopback = host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost");
    if auto_start
        && is_loopback
        && let Some(exe) = detect_x11_executable(custom_exe)
    {
        let auth_path =
            std::env::temp_dir().join(format!("liteconnect-x11-{display_num}.Xauthority"));
        if let Err(err) = std::fs::write(&auth_path, build_xauthority(display_num, &cookie_bytes)) {
            warn!(%err, path = %auth_path.display(), "failed to write Xauthority file");
            return None;
        }
        let mut cmd = Command::new(&exe);
        cmd.arg(format!(":{display_num}"))
            .arg("-multiwindow")
            .arg("-clipboard")
            .arg("-wgl")
            .arg("-auth")
            .arg(&auth_path)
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
        match cmd.spawn() {
            Ok(_) => {
                info!(exe = %exe.display(), display_num, port, "spawned local X11 server");
                for _ in 0..20 {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if probe_x11_tcp("127.0.0.1", port).await {
                        return Some(X11ForwardTarget {
                            host: "127.0.0.1".to_owned(),
                            port,
                            cookie_hex,
                        });
                    }
                }
                warn!(display_num, port, "local X11 server did not become ready in time");
            }
            Err(err) => {
                warn!(%err, exe = %exe.display(), "failed to spawn local X11 server");
            }
        }
    } else {
        warn!(
            host,
            port,
            display_num,
            "no reachable local X11 server found; skipping X11 forwarding"
        );
    }

    None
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
    fn generates_32_char_hex_cookie() {
        let (bytes, hex) = generate_x11_cookie();
        assert_eq!(bytes.len(), 16);
        assert_eq!(hex.len(), 32);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn encodes_family_wild_xauthority_record() {
        let cookie = [0x11u8; 16];
        let data = build_xauthority(10, &cookie);
        // FamilyWild (0xFFFF)
        assert_eq!(&data[0..2], &[0xFF, 0xFF]);
        // Empty host address length = 0
        assert_eq!(&data[2..4], &[0x00, 0x00]);
        // Display "10" (len=2)
        assert_eq!(&data[4..8], &[0x00, 0x02, b'1', b'0']);
        // Protocol "MIT-MAGIC-COOKIE-1" (len=18)
        assert_eq!(&data[8..10], &18u16.to_be_bytes());
        assert_eq!(&data[10..28], b"MIT-MAGIC-COOKIE-1");
        // Cookie (len=16)
        assert_eq!(&data[28..30], &16u16.to_be_bytes());
        assert_eq!(&data[30..46], &cookie);
        assert_eq!(data.len(), 46);
    }
}
