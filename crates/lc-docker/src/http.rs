use crate::types::{
    DockerContainerInspectResult, DockerContainerMount, DockerContainerOverview,
    DockerContainerPort, DockerContainerState, DockerContainerSummary,
};
use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::SessionRegistry;
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::debug;

const DOCKER_SOCKET_PATH: &str = "/var/run/docker.sock";
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct DockerHttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Executes a Docker Engine HTTP/1.1 request over SSH.
///
/// Transport strategy:
/// 1. Primary: OpenSSH `direct-streamlocal@openssh.com` forwarding to `/var/run/docker.sock`.
/// 2. Fallback: `curl --unix-socket /var/run/docker.sock` via multiplexed SSH `exec` when
///    the remote `sshd` disables `AllowStreamLocalForwarding`.
pub async fn docker_api_request(
    registry: &SessionRegistry,
    session_id: &SessionId,
    method: &str,
    path: &str,
) -> LcResult<DockerHttpResponse> {
    let channel = match tokio::time::timeout(
        HTTP_TIMEOUT,
        registry.open_unix_socket(session_id.clone(), DOCKER_SOCKET_PATH),
    )
    .await
    {
        Ok(Ok(ch)) => ch,
        Ok(Err(LcError::SessionClosed(id))) => return Err(LcError::SessionClosed(id)),
        Ok(Err(streamlocal_err)) => {
            debug!(%session_id, error = %streamlocal_err, "streamlocal open failed; falling back to curl --unix-socket");
            return request_via_curl_exec(registry, session_id, method, path)
                .await
                .map_err(|curl_err| match curl_err {
                    LcError::SessionClosed(id) => LcError::SessionClosed(id),
                    other => LcError::Ssh(format!(
                        "docker socket request failed (streamlocal: {streamlocal_err}; fallback: {other})"
                    )),
                });
        }
        Err(_) => {
            return Err(LcError::ConnectTimeout(
                "docker unix socket open timed out".to_owned(),
            ));
        }
    };
    request_via_open_channel(channel, method, path).await
}

async fn request_via_open_channel(
    channel: lc_ssh::SshChannel<lc_ssh::SshClientMsg>,
    method: &str,
    path: &str,
) -> LcResult<DockerHttpResponse> {
    let mut stream = channel.into_stream();

    let raw_req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: LiteConnect-Rust\r\nConnection: close\r\n\r\n"
    );

    let io_work = async {
        stream
            .write_all(raw_req.as_bytes())
            .await
            .map_err(|err| LcError::Ssh(format!("docker socket write failed: {err}")))?;
        stream
            .flush()
            .await
            .map_err(|err| LcError::Ssh(format!("docker socket flush failed: {err}")))?;

        let mut buf = Vec::with_capacity(8192);
        stream
            .read_to_end(&mut buf)
            .await
            .map_err(|err| LcError::Ssh(format!("docker socket read failed: {err}")))?;
        parse_http_response(&buf)
    };

    tokio::time::timeout(HTTP_TIMEOUT, io_work)
        .await
        .map_err(|_| LcError::ConnectTimeout("docker API request timed out".to_owned()))?
}

async fn request_via_curl_exec(
    registry: &SessionRegistry,
    session_id: &SessionId,
    method: &str,
    path: &str,
) -> LcResult<DockerHttpResponse> {
    // Path is strictly constructed from validated constants / container IDs.
    let cmd = format!(
        "curl -sS --unix-socket {DOCKER_SOCKET_PATH} -X {method} -w '\\n%{{http_code}}' 'http://localhost{path}'"
    );
    let out = registry
        .exec_command(session_id.clone(), cmd, HTTP_TIMEOUT)
        .await?;

    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(LcError::Ssh(if stderr.is_empty() {
            format!("curl exited with {:?}", out.exit_code)
        } else {
            stderr
        }));
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, status_part) = text
        .rsplit_once('\n')
        .ok_or_else(|| LcError::Ssh("unexpected curl docker response format".to_owned()))?;
    let status = status_part
        .trim()
        .parse::<u16>()
        .map_err(|_| LcError::Ssh(format!("invalid HTTP status `{status_part}`")))?;

    Ok(DockerHttpResponse {
        status,
        body: body_part.as_bytes().to_vec(),
    })
}

/// Parses an HTTP/1.1 response supporting both `Content-Length` and `Transfer-Encoding: chunked`.
pub fn parse_http_response(raw: &[u8]) -> LcResult<DockerHttpResponse> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| LcError::Ssh("malformed HTTP response from docker daemon".to_owned()))?;
    let header_text = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = header_text.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| LcError::Ssh("missing HTTP status line".to_owned()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| LcError::Ssh(format!("invalid HTTP status line `{status_line}`")))?;

    let is_chunked = lines.any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });

    let body_raw = &raw[header_end + 4..];
    let body = if is_chunked {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };

    Ok(DockerHttpResponse { status, body })
}

fn decode_chunked_body(mut data: &[u8]) -> LcResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut saw_terminator = false;
    while let Some(crlf) = data.windows(2).position(|w| w == b"\r\n") {
        let size_line = String::from_utf8_lossy(&data[..crlf]);
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| LcError::Ssh(format!("invalid HTTP chunk size `{hex_part}`")))?;
        data = &data[crlf + 2..];
        if chunk_len == 0 {
            saw_terminator = true;
            break;
        }
        if data.len() < chunk_len + 2 {
            return Err(LcError::Ssh("truncated chunked HTTP body".to_owned()));
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = &data[chunk_len..];
        if !data.starts_with(b"\r\n") {
            return Err(LcError::Ssh("missing CRLF after HTTP chunk".to_owned()));
        }
        data = &data[2..];
    }
    if !saw_terminator {
        return Err(LcError::Ssh(
            "incomplete chunked HTTP body (missing terminating 0 chunk)".to_owned(),
        ));
    }
    Ok(out)
}

/// Parses Docker Engine `GET /containers/json?all=true` into `DockerContainerSummary` list.
pub fn parse_container_summaries(body: &[u8]) -> LcResult<Vec<DockerContainerSummary>> {
    let items: Vec<Value> = serde_json::from_slice(body)
        .map_err(|err| LcError::Ssh(format!("invalid docker containers JSON: {err}")))?;

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = str_field(&item, "Id");
        let names: Vec<String> = item
            .get("Names")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let display_name = names
            .first()
            .map(|n| n.trim_start_matches('/').to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.chars().take(12).collect());

        let ports = item
            .get("Ports")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|p| DockerContainerPort {
                        ip: str_field(p, "IP"),
                        private_port: u16::try_from(
                            p.get("PrivatePort").and_then(Value::as_u64).unwrap_or(0),
                        )
                        .unwrap_or(0),
                        public_port: p
                            .get("PublicPort")
                            .and_then(Value::as_u64)
                            .and_then(|v| u16::try_from(v).ok()),
                        kind: str_field(p, "Type"),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mounts = parse_mounts(item.get("Mounts"));

        out.push(DockerContainerSummary {
            id,
            names,
            display_name,
            image: str_field(&item, "Image"),
            image_id: str_field(&item, "ImageID"),
            command: str_field(&item, "Command"),
            created: item.get("Created").and_then(Value::as_i64).unwrap_or(0),
            state: str_field(&item, "State").to_ascii_lowercase(),
            status: str_field(&item, "Status"),
            ports,
            mounts,
        });
    }
    Ok(out)
}

/// Parses Docker Engine `GET /containers/{id}/json` into `DockerContainerInspectResult`.
pub fn parse_container_inspect(body: &[u8]) -> LcResult<DockerContainerInspectResult> {
    let raw: Value = serde_json::from_slice(body)
        .map_err(|err| LcError::Ssh(format!("invalid docker inspect JSON: {err}")))?;
    let inspect_json = serde_json::to_string_pretty(&raw)
        .unwrap_or_else(|_| String::from_utf8_lossy(body).into_owned());

    let id = str_field(&raw, "Id");
    let name = str_field(&raw, "Name");
    let display_name = {
        let stripped = name.trim_start_matches('/');
        if stripped.is_empty() {
            id.chars().take(12).collect()
        } else {
            stripped.to_owned()
        }
    };

    let state_obj = raw.get("State");
    let state = DockerContainerState {
        status: state_obj
            .map(|s| str_field(s, "Status").to_ascii_lowercase())
            .unwrap_or_default(),
        running: state_obj
            .and_then(|s| s.get("Running"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        paused: state_obj
            .and_then(|s| s.get("Paused"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        restarting: state_obj
            .and_then(|s| s.get("Restarting"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        started_at: state_obj
            .map(|s| str_field(s, "StartedAt"))
            .unwrap_or_default(),
        finished_at: state_obj
            .map(|s| str_field(s, "FinishedAt"))
            .unwrap_or_default(),
        exit_code: state_obj
            .and_then(|s| s.get("ExitCode"))
            .and_then(Value::as_i64),
        error: state_obj.map(|s| str_field(s, "Error")).unwrap_or_default(),
    };

    let ports = parse_inspect_ports(&raw);

    let networks = raw
        .get("NetworkSettings")
        .and_then(|ns| ns.get("Networks"))
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    let args = raw
        .get("Args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let image = raw
        .get("Config")
        .map(|c| str_field(c, "Image"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| str_field(&raw, "Image"));

    let restart_policy = raw
        .get("HostConfig")
        .and_then(|hc| hc.get("RestartPolicy"))
        .map(|rp| str_field(rp, "Name"))
        .unwrap_or_default();

    Ok(DockerContainerInspectResult {
        overview: DockerContainerOverview {
            id,
            name,
            display_name,
            image,
            image_id: str_field(&raw, "Image"),
            created: str_field(&raw, "Created"),
            path: str_field(&raw, "Path"),
            args,
            state,
            ports,
            mounts: parse_mounts(raw.get("Mounts")),
            networks,
            restart_policy,
        },
        inspect_json,
    })
}

fn parse_inspect_ports(raw: &Value) -> Vec<DockerContainerPort> {
    let mut ports = Vec::new();
    let Some(port_map) = raw
        .get("NetworkSettings")
        .and_then(|ns| ns.get("Ports"))
        .and_then(Value::as_object)
    else {
        return ports;
    };
    for (spec, bindings) in port_map {
        let (port_str, proto) = spec.split_once('/').unwrap_or((spec.as_str(), "tcp"));
        let private_port = port_str.parse::<u16>().unwrap_or(0);
        if let Some(arr) = bindings.as_array()
            && !arr.is_empty()
        {
            for b in arr {
                ports.push(DockerContainerPort {
                    ip: str_field(b, "HostIp"),
                    private_port,
                    public_port: str_field(b, "HostPort").parse::<u16>().ok(),
                    kind: proto.to_owned(),
                });
            }
        } else {
            ports.push(DockerContainerPort {
                ip: String::new(),
                private_port,
                public_port: None,
                kind: proto.to_owned(),
            });
        }
    }
    ports
}

fn parse_mounts(raw: Option<&Value>) -> Vec<DockerContainerMount> {
    raw.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|m| DockerContainerMount {
                    kind: str_field(m, "Type"),
                    name: str_field(m, "Name"),
                    source: str_field(m, "Source"),
                    destination: str_field(m, "Destination"),
                    mode: str_field(m, "Mode"),
                    rw: m.get("RW").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chunked_http_response_and_container_summary() -> LcResult<()> {
        let json = r#"[{"Id":"abc123def456","Names":["/web"],"Image":"nginx:latest","ImageID":"sha256:1","Command":"nginx","Created":1700000000,"State":"running","Status":"Up 2 hours","Ports":[{"IP":"0.0.0.0","PrivatePort":80,"PublicPort":8080,"Type":"tcp"}],"Mounts":[]}]"#;
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            json.len(),
            json
        );
        let resp = parse_http_response(raw.as_bytes())?;
        assert_eq!(resp.status, 200);

        let list = parse_container_summaries(&resp.body)?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].display_name, "web");
        assert_eq!(list[0].state, "running");
        assert_eq!(list[0].ports.len(), 1);
        assert_eq!(list[0].ports[0].public_port, Some(8080));
        Ok(())
    }
}
