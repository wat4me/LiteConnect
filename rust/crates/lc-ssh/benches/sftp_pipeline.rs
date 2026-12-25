use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use lc_protocol::TransferOptions;
use lc_ssh::{NoopTransferSink, SftpClient};
use russh_sftp::protocol::{
    Attrs, Data, FileAttributes, Handle, OpenFlags, SftpHandle, Status, StatusCode, Version,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const FILE_BYTES: usize = 512 * 1024;
const ONE_WAY_LATENCY: Duration = Duration::from_millis(1);

struct BenchSftpServer {
    data: Arc<Vec<u8>>,
}

impl russh_sftp::server::Handler for BenchSftpServer {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version {
            version,
            extensions: HashMap::new(),
        })
    }

    async fn stat(&mut self, id: u32, _path: String) -> Result<Attrs, Self::Error> {
        Ok(Attrs {
            id,
            attrs: FileAttributes {
                size: Some(u64::try_from(self.data.len()).unwrap_or(0)),
                ..FileAttributes::empty()
            },
        })
    }

    async fn open(
        &mut self,
        id: u32,
        _filename: String,
        _pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: SftpHandle::from("h0"),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        if start >= self.data.len() {
            return Err(StatusCode::Eof);
        }
        let end = start
            .saturating_add(usize::try_from(len).unwrap_or(0))
            .min(self.data.len());
        Ok(Data {
            id,
            data: self.data[start..end].to_vec(),
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: "en-US".to_owned(),
        })
    }
}

/// Bridges two duplex streams with a realistic one-way propagation delay while preserving
/// pipelined throughput (bandwidth-delay product).
fn spawn_delayed_bridge(
    left: tokio::io::DuplexStream,
    right: tokio::io::DuplexStream,
    one_way_delay: Duration,
) {
    let (lr, lw) = tokio::io::split(left);
    let (rr, rw) = tokio::io::split(right);
    spawn_one_way_delay(lr, rw, one_way_delay);
    spawn_one_way_delay(rr, lw, one_way_delay);
}

fn spawn_one_way_delay<R, W>(mut reader: R, mut writer: W, delay: Duration)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<(tokio::time::Instant, Vec<u8>)>(512);
    tokio::spawn(async move {
        let mut buf = vec![0_u8; 64 * 1024];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let deliver_at = tokio::time::Instant::now() + delay;
                    if tx.send((deliver_at, buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    tokio::spawn(async move {
        while let Some((deliver_at, chunk)) = rx.recv().await {
            tokio::time::sleep_until(deliver_at).await;
            if writer.write_all(&chunk).await.is_err() {
                break;
            }
        }
    });
}

fn bench_sftp_download_windows(c: &mut Criterion) {
    let Ok(rt) = tokio::runtime::Runtime::new() else {
        return;
    };
    let payload = Arc::new(vec![0x5A_u8; FILE_BYTES]);

    let mut group = c.benchmark_group("sftp_pipelined_download_512k_2ms_rtt");
    group.sample_size(15);
    group.throughput(Throughput::Bytes(u64::try_from(FILE_BYTES).unwrap_or(0)));

    for max_in_flight in [1_usize, 8, 32] {
        group.bench_with_input(
            BenchmarkId::new("window", max_in_flight),
            &max_in_flight,
            |b, &window| {
                let data = Arc::clone(&payload);
                b.to_async(&rt).iter(|| {
                    let data = Arc::clone(&data);
                    async move {
                        let (client_end, bridge_left) = tokio::io::duplex(512 * 1024);
                        let (bridge_right, server_end) = tokio::io::duplex(512 * 1024);
                        spawn_delayed_bridge(bridge_left, bridge_right, ONE_WAY_LATENCY);
                        russh_sftp::server::run(server_end, BenchSftpServer { data }).await;

                        let Ok(sftp) = SftpClient::from_stream(client_end).await else {
                            return;
                        };
                        let Ok(dir) = tempfile::tempdir() else {
                            return;
                        };
                        let dst = dir.path().join("bench.bin");
                        let _ = sftp
                            .pipelined_download(
                                "bench",
                                "/bench.bin",
                                &dst,
                                TransferOptions {
                                    chunk_size: 32 * 1024,
                                    max_in_flight: window,
                                },
                                CancellationToken::new(),
                                Arc::new(NoopTransferSink),
                            )
                            .await;
                    }
                });
            },
        );
    }

    group.finish();
}

criterion_group!(benches, bench_sftp_download_windows);
criterion_main!(benches);
