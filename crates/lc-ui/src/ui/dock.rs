use gpui::{Pixels, Point};
pub use lc_protocol::workspace_layout::{
    ToolPlacement, WorkspaceDockLayout, WorkspaceEdge, WorkspaceTool,
};

/// Presentation of a workspace tool (rail button id, icon, labels).
pub trait WorkspaceToolUi {
    fn btn_id(self) -> &'static str;
    fn icon(self) -> &'static str;
    fn label(self) -> &'static str;
    fn tooltip(self) -> &'static str;
}

impl WorkspaceToolUi for WorkspaceTool {
    fn btn_id(self) -> &'static str {
        match self {
            Self::Ai => "tool-ai",
            Self::Sftp => "tool-sftp",
            Self::Monitor => "tool-monitor",
            Self::Batch => "tool-batch",
            Self::Sync => "tool-sync",
            Self::Snippets => "tool-snippets",
            Self::Docker => "tool-docker",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Ai => "icons/ai.svg",
            Self::Sftp => "icons/folder.svg",
            Self::Monitor => "icons/monitor.svg",
            Self::Batch => "icons/batch-command.svg",
            Self::Sync => "icons/terminal-sync.svg",
            Self::Snippets => "icons/snippets.svg",
            Self::Docker => "icons/docker.svg",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ai => "AI 助手",
            Self::Sftp => "SFTP 文件管理",
            Self::Monitor => "系统监控",
            Self::Batch => "批量命令",
            Self::Sync => "同步输入",
            Self::Snippets => "命令片段",
            Self::Docker => "Docker 容器",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Ai => "AI 助手 · Ctrl+Shift+A",
            Self::Sftp => "SFTP 文件管理 · Ctrl+B",
            Self::Monitor => "系统监控 · Ctrl+Shift+M",
            Self::Batch => "批量命令 · Ctrl+Shift+B",
            Self::Sync => "同步输入",
            Self::Snippets => "命令片段 · Ctrl+Shift+S",
            Self::Docker => "Docker 容器管理 · Ctrl+Shift+D",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolDragState {
    pub tool: WorkspaceTool,
    pub start: Point<Pixels>,
    pub current: Point<Pixels>,
    pub active: bool,
    pub target_edge: WorkspaceEdge,
    /// `(target_tool, insert_after)`
    pub drop_marker: Option<(WorkspaceTool, bool)>,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolContextMenu {
    pub tool: WorkspaceTool,
    pub pos: Point<Pixels>,
}

#[derive(Debug, Clone)]
pub struct ConnDragState {
    pub conn_id: String,
    pub label: String,
    pub start: Point<Pixels>,
    pub current: Point<Pixels>,
    pub active: bool,
    /// `(target_conn_id, insert_after)`
    pub hover_conn: Option<(String, bool)>,
    pub hover_group_id: Option<String>,
}
