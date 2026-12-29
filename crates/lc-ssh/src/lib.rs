pub mod client;
pub mod host_key;
pub mod monitor;
pub mod registry;
pub mod session_actor;
pub mod sftp;
pub mod x11;

pub use client::{SshDiagnoseResult, diagnose_connection};
pub use host_key::{HostKeyReject, HostKeyStore, InMemoryHostKeyStore, verify_host_key};
pub use monitor::{MonitorData, MonitorEventSink, MonitorService, measure_ssh_latency};
pub use registry::{
    ExecDetailedOutput, ExecOptions, ExecOutput, RegisterSessionRequest, SessionHandle,
    SessionRegistry,
};
pub use russh::{Channel as SshChannel, ChannelMsg as SshChannelMsg, client::Msg as SshClientMsg};
pub use session_actor::{ActiveSession, SessionInput, TerminalEventSink};
pub use sftp::{
    NoopTransferSink, SftpClient, SftpEditorSaveResult, SftpEditorSnapshot, SftpFileStat,
    SftpTreeItem, TransferEventSink, TransferGuard, TransferTracker,
};
pub use x11::{
    ManagedX11Target, X11AuthPair, X11ForwardTarget, detect_x11_executable, ensure_managed_x11,
    probe_x11_tcp, stop_managed_x11,
};
