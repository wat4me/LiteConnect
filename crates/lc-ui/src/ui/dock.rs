use gpui::{Pixels, Point};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WorkspaceEdge {
    #[default]
    Left,
    Right,
}

impl WorkspaceEdge {
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkspaceTool {
    Ai,
    Sftp,
    Monitor,
    Batch,
    Sync,
    Snippets,
    Docker,
}

impl WorkspaceTool {
    pub const ALL: [Self; 7] = [
        Self::Ai,
        Self::Sftp,
        Self::Monitor,
        Self::Batch,
        Self::Sync,
        Self::Snippets,
        Self::Docker,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::Sftp => "sftp",
            Self::Monitor => "monitor",
            Self::Batch => "batch",
            Self::Sync => "sync",
            Self::Snippets => "snippets",
            Self::Docker => "docker",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "ai" => Some(Self::Ai),
            "sftp" => Some(Self::Sftp),
            "monitor" => Some(Self::Monitor),
            "batch" => Some(Self::Batch),
            "sync" => Some(Self::Sync),
            "snippets" => Some(Self::Snippets),
            "docker" => Some(Self::Docker),
            _ => None,
        }
    }

    pub const fn btn_id(self) -> &'static str {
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

    pub const fn icon(self) -> &'static str {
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

    pub const fn label(self) -> &'static str {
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

    pub const fn tooltip(self) -> &'static str {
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

    pub const fn is_panel(self) -> bool {
        matches!(
            self,
            Self::Ai | Self::Sftp | Self::Monitor | Self::Batch | Self::Snippets
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPlacement {
    pub id: WorkspaceTool,
    pub edge: WorkspaceEdge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDockLayout {
    pub tools: Vec<ToolPlacement>,
    pub locked: bool,
}

impl Default for WorkspaceDockLayout {
    fn default() -> Self {
        Self {
            tools: WorkspaceTool::ALL
                .into_iter()
                .map(|id| ToolPlacement {
                    id,
                    edge: WorkspaceEdge::Left,
                })
                .collect(),
            locked: false,
        }
    }
}

impl WorkspaceDockLayout {
    pub fn edge_of(&self, id: WorkspaceTool) -> WorkspaceEdge {
        self.tools
            .iter()
            .find(|t| t.id == id)
            .map_or(WorkspaceEdge::Left, |t| t.edge)
    }

    pub fn tools_on(&self, edge: WorkspaceEdge) -> Vec<WorkspaceTool> {
        self.tools
            .iter()
            .filter(|t| t.edge == edge)
            .map(|t| t.id)
            .collect()
    }

    pub fn move_tool(
        &mut self,
        id: WorkspaceTool,
        edge: WorkspaceEdge,
        before: Option<WorkspaceTool>,
    ) {
        self.tools.retain(|t| t.id != id);
        let item = ToolPlacement { id, edge };
        if let Some(target) = before.filter(|&b| b != id)
            && let Some(pos) = self
                .tools
                .iter()
                .position(|t| t.id == target && t.edge == edge)
        {
            self.tools.insert(pos, item);
            return;
        }
        if let Some(last_pos) = self.tools.iter().rposition(|t| t.edge == edge) {
            self.tools.insert(last_pos + 1, item);
        } else {
            self.tools.push(item);
        }
    }

    pub fn reorder_step(&mut self, id: WorkspaceTool, delta: isize) -> bool {
        let edge = self.edge_of(id);
        let siblings = self.tools_on(edge);
        let Some(pos) = siblings.iter().position(|&t| t == id) else {
            return false;
        };
        let next = if delta < 0 {
            let Some(prev) = pos.checked_sub(1) else {
                return false;
            };
            siblings[prev]
        } else if delta > 0 {
            let target_pos = pos + 1;
            if target_pos >= siblings.len() {
                return false;
            }
            if target_pos + 1 < siblings.len() {
                self.move_tool(id, edge, Some(siblings[target_pos + 1]));
            } else {
                self.move_tool(id, edge, None);
            }
            return true;
        } else {
            return false;
        };
        self.move_tool(id, edge, Some(next));
        true
    }

    pub fn to_json(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|t| {
                json!({
                    "id": t.id.key(),
                    "edge": match t.edge {
                        WorkspaceEdge::Left => "left",
                        WorkspaceEdge::Right => "right",
                    }
                })
            })
            .collect();
        json!({
            "tools": tools,
            "locked": self.locked,
        })
    }

    pub fn from_json(v: &Value) -> Self {
        let mut tools: Vec<ToolPlacement> = Vec::with_capacity(WorkspaceTool::ALL.len());
        if let Some(arr) = v.get("tools").and_then(Value::as_array) {
            for item in arr {
                let Some(id) = item
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(WorkspaceTool::from_key)
                else {
                    continue;
                };
                if tools.iter().any(|t| t.id == id) {
                    continue;
                }
                let edge = match item.get("edge").and_then(Value::as_str) {
                    Some("right") => WorkspaceEdge::Right,
                    _ => WorkspaceEdge::Left,
                };
                tools.push(ToolPlacement { id, edge });
            }
        }
        for id in WorkspaceTool::ALL {
            if !tools.iter().any(|t| t.id == id) {
                tools.push(ToolPlacement {
                    id,
                    edge: WorkspaceEdge::Left,
                });
            }
        }
        let locked = v.get("locked").and_then(Value::as_bool).unwrap_or(false);
        Self { tools, locked }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_tool_reorders_and_switches_edges() {
        let mut layout = WorkspaceDockLayout::default();
        layout.move_tool(
            WorkspaceTool::Docker,
            WorkspaceEdge::Left,
            Some(WorkspaceTool::Ai),
        );
        assert_eq!(
            layout.tools_on(WorkspaceEdge::Left)[0],
            WorkspaceTool::Docker
        );

        layout.move_tool(WorkspaceTool::Ai, WorkspaceEdge::Right, None);
        layout.move_tool(
            WorkspaceTool::Monitor,
            WorkspaceEdge::Right,
            Some(WorkspaceTool::Ai),
        );
        assert_eq!(
            layout.tools_on(WorkspaceEdge::Right),
            vec![WorkspaceTool::Monitor, WorkspaceTool::Ai]
        );
        assert_eq!(layout.edge_of(WorkspaceTool::Ai), WorkspaceEdge::Right);
    }

    #[test]
    fn reorder_step_swaps_with_neighbors() {
        let mut layout = WorkspaceDockLayout::default();
        assert!(!layout.reorder_step(WorkspaceTool::Ai, -1));
        assert!(layout.reorder_step(WorkspaceTool::Ai, 1));
        assert_eq!(layout.tools_on(WorkspaceEdge::Left)[0], WorkspaceTool::Sftp);
        assert_eq!(layout.tools_on(WorkspaceEdge::Left)[1], WorkspaceTool::Ai);
        assert!(layout.reorder_step(WorkspaceTool::Ai, -1));
        assert_eq!(layout.tools_on(WorkspaceEdge::Left)[0], WorkspaceTool::Ai);
        assert!(!layout.reorder_step(WorkspaceTool::Docker, 1));
    }

    #[test]
    fn json_round_trip_fills_missing_and_deduplicates() {
        let mut layout = WorkspaceDockLayout::default();
        layout.locked = true;
        layout.move_tool(WorkspaceTool::Ai, WorkspaceEdge::Right, None);
        let parsed = WorkspaceDockLayout::from_json(&layout.to_json());
        assert_eq!(parsed, layout);

        let partial = json!({
            "tools": [
                { "id": "docker", "edge": "right" },
                { "id": "docker", "edge": "left" },
                { "id": "unknown", "edge": "right" }
            ],
            "locked": false
        });
        let filled = WorkspaceDockLayout::from_json(&partial);
        assert_eq!(filled.tools.len(), WorkspaceTool::ALL.len());
        assert_eq!(filled.edge_of(WorkspaceTool::Docker), WorkspaceEdge::Right);
        assert_eq!(filled.edge_of(WorkspaceTool::Ai), WorkspaceEdge::Left);
    }
}
