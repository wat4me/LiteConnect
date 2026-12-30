use crate::app::{LiteConnectGpuiApp, SftpInlineOp};
use crate::ui::{TextInput, TextInputEvent};
use gpui::{App, Context, Entity, Focusable, SharedString, Subscription, Window, div, prelude::*};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputId {
    ConnSearch,
    GroupSearch,
    GroupNew,
    GroupRename,
    QuickConnect,
    SnippetSearch,
    JumpSearch,
    TermSearch,
    DockerSearch,
    DockerLogFilter,
    ModalName,
    ModalHost,
    ModalPort,
    ModalUsername,
    ModalPassword,
    ModalPrivateKey,
    ModalNote,
    SftpFilter,
    SftpPath,
    SftpMkdir,
    SftpRename,
    SftpBookmarkRename,
    SftpChmodOctal,
    HighlightPattern,
    SftpEditor,
    SnippetName,
    SnippetCmd,
    BatchCommand,
    McpPort,
    AiPrompt,
    AiBaseUrl,
    AiModel,
    AiApiKey,
    AiProviderName,
    AiNewModel,
    PasteConfirm,
    KnowledgeTitle,
    KnowledgeContent,
    DbSql,
    DbNavSearch,
    DbTableFilter,
    DbResultFilter,
    DbFilterValue,
    DbCellEdit,
    DbTabRename,
    DbPickerSearch,
    DbPageJump,
    DbCreateDbName,
    DbModalName,
    DbModalGroup,
    DbModalHost,
    DbModalPort,
    DbModalUser,
    DbModalPassword,
    DbModalDatabase,
    DbModalUrlImport,
}

#[allow(clippy::too_many_lines)]
pub(crate) fn init_inputs(
    app: &LiteConnectGpuiApp,
    window: &mut Window,
    cx: &mut Context<LiteConnectGpuiApp>,
) -> (HashMap<InputId, Entity<TextInput>>, Vec<Subscription>) {
    let mut map = HashMap::new();
    let mut subs = Vec::new();

    let mut items: Vec<(InputId, Entity<TextInput>)> = Vec::with_capacity(36);
    let mut reg = |id: InputId, entity: Entity<TextInput>| {
        items.push((id, entity));
    };

    // Connections & Groups
    reg(
        InputId::ConnSearch,
        cx.new(|cx| {
            TextInput::new(cx, "搜索全部连接：名称、主机、备注、标签…")
                .with_icon("icons/search.svg")
        }),
    );
    reg(
        InputId::GroupSearch,
        cx.new(|cx| TextInput::new(cx, "定位分组或连接…")),
    );
    reg(
        InputId::GroupNew,
        cx.new(|cx| TextInput::new(cx, "分组名称，回车确认…").with_compact(true)),
    );
    reg(
        InputId::GroupRename,
        cx.new(|cx| {
            TextInput::new(cx, "新分组名称…")
                .with_compact(true)
                .with_clearable(false)
        }),
    );

    // Global & Terminal
    reg(
        InputId::SnippetSearch,
        cx.new(|cx| TextInput::new(cx, "搜索命令片段名称或内容").with_icon("icons/search.svg")),
    );
    reg(
        InputId::QuickConnect,
        cx.new(|cx| {
            TextInput::new(cx, "搜索名称、主机、用户、备注或标签").with_icon("icons/search.svg")
        }),
    );
    reg(
        InputId::JumpSearch,
        cx.new(|cx| TextInput::new(cx, "搜索连接、设置或操作…").with_icon("icons/search.svg")),
    );
    reg(
        InputId::TermSearch,
        cx.new(|cx| {
            TextInput::new(cx, "搜索终端输出…")
                .with_compact(true)
                .with_monospace(true)
        }),
    );
    reg(
        InputId::DockerLogFilter,
        cx.new(|cx| {
            TextInput::new(cx, "过滤日志…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );
    reg(
        InputId::DockerSearch,
        cx.new(|cx| {
            TextInput::new(cx, "搜索容器名、镜像、ID…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );

    // Connection Modal
    reg(
        InputId::ModalName,
        cx.new(|cx| TextInput::new(cx, "如 生产 Web 节点")),
    );
    reg(
        InputId::ModalHost,
        cx.new(|cx| TextInput::new(cx, "IP 或域名").with_monospace(true)),
    );
    reg(
        InputId::ModalPort,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "22").with_monospace(true);
            t.set_value("22", cx);
            t
        }),
    );
    reg(
        InputId::ModalUsername,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "root").with_monospace(true);
            t.set_value("root", cx);
            t
        }),
    );
    reg(
        InputId::ModalPassword,
        cx.new(|cx| TextInput::new(cx, "本地加密保存 (支持 Ctrl+V)").with_masked(true)),
    );
    reg(
        InputId::ModalPrivateKey,
        cx.new(|cx| {
            TextInput::new(cx, "可选，粘贴 OpenSSH / PEM 私钥 (Ctrl+V)")
                .with_monospace(true)
                .with_multiline(true)
                .with_height(56.0)
        }),
    );
    reg(
        InputId::ModalNote,
        cx.new(|cx| TextInput::new(cx, "可选备注说明")),
    );

    // SFTP
    reg(
        InputId::SftpFilter,
        cx.new(|cx| {
            TextInput::new(cx, "搜索已展开的文件和目录…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );
    reg(
        InputId::SftpPath,
        cx.new(|cx| {
            TextInput::new(cx, "/path/to/dir")
                .with_compact(true)
                .with_monospace(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::SftpMkdir,
        cx.new(|cx| TextInput::new(cx, "新目录名，回车创建…").with_compact(true)),
    );
    reg(
        InputId::HighlightPattern,
        cx.new(|cx| TextInput::new(cx, "新关键字，如 timeout 或 deploy").with_compact(true)),
    );
    reg(
        InputId::SftpChmodOctal,
        cx.new(|cx| {
            TextInput::new(cx, "755")
                .with_compact(true)
                .with_monospace(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::SftpBookmarkRename,
        cx.new(|cx| TextInput::new(cx, "书签名称…").with_compact(true)),
    );
    reg(
        InputId::SftpRename,
        cx.new(|cx| {
            TextInput::new(cx, "新名称…")
                .with_compact(true)
                .with_monospace(true)
        }),
    );
    reg(
        InputId::SftpEditor,
        cx.new(|cx| {
            TextInput::new(cx, "")
                .with_monospace(true)
                .with_multiline(true)
                .with_fill_height(true)
        }),
    );

    reg(
        InputId::PasteConfirm,
        cx.new(|cx| {
            TextInput::new(cx, "")
                .with_monospace(true)
                .with_multiline(true)
                .with_height(260.0)
        }),
    );
    // Snippets / Batch / MCP
    reg(
        InputId::SnippetName,
        cx.new(|cx| TextInput::new(cx, "片段名称…").with_compact(true)),
    );
    reg(
        InputId::SnippetCmd,
        cx.new(|cx| {
            TextInput::new(cx, "命令内容，回车保存…")
                .with_compact(true)
                .with_monospace(true)
        }),
    );
    reg(
        InputId::BatchCommand,
        cx.new(|cx| {
            TextInput::new(cx, "输入要批量执行的 Shell 命令，回车发送…").with_monospace(true)
        }),
    );
    let mcp_port = app.mcp_port_draft.clone();
    reg(
        InputId::McpPort,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "18921")
                .with_compact(true)
                .with_monospace(true)
                .with_clearable(false);
            t.set_value(mcp_port, cx);
            t
        }),
    );

    // AI
    reg(
        InputId::AiPrompt,
        cx.new(|cx| {
            TextInput::new(cx, "问点什么…")
                .with_multiline(true)
                .with_height(60.0)
                .with_borderless(true)
        }),
    );
    reg(
        InputId::KnowledgeTitle,
        cx.new(|cx| TextInput::new(cx, "文档标题…").with_compact(true)),
    );
    reg(
        InputId::KnowledgeContent,
        cx.new(|cx| {
            TextInput::new(cx, "输入 Markdown 知识内容…")
                .with_multiline(true)
                .with_height(320.0)
        }),
    );
    let ai_url = app.ai.profile.base_url.clone();
    reg(
        InputId::AiBaseUrl,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "https://api.openai.com/v1")
                .with_compact(true)
                .with_monospace(true);
            t.set_value(ai_url, cx);
            t
        }),
    );
    let ai_model = app.ai.profile.model.clone();
    reg(
        InputId::AiModel,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "gpt-4o-mini")
                .with_compact(true)
                .with_monospace(true);
            t.set_value(ai_model, cx);
            t
        }),
    );
    let ai_key = app.ai.profile.api_key.clone();
    reg(
        InputId::AiApiKey,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "sk-...")
                .with_compact(true)
                .with_monospace(true)
                .with_masked(true);
            t.set_value(ai_key, cx);
            t
        }),
    );

    reg(
        InputId::AiProviderName,
        cx.new(|cx| TextInput::new(cx, "如 OpenAI、DeepSeek、公司网关").with_compact(true)),
    );
    reg(
        InputId::AiNewModel,
        cx.new(|cx| {
            TextInput::new(cx, "输入模型 ID 后回车，如 gpt-4o-mini")
                .with_compact(true)
                .with_monospace(true)
        }),
    );

    // Database
    reg(
        InputId::DbSql,
        cx.new(|cx| {
            let mut t = TextInput::new(cx, "输入 SQL 查询，Ctrl+Enter 执行…")
                .with_monospace(true)
                .with_multiline(true)
                .with_fill_height(true);
            t.set_value("SELECT 1;", cx);
            t
        }),
    );
    reg(
        InputId::DbNavSearch,
        cx.new(|cx| {
            TextInput::new(cx, "搜索连接、库或表名…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );
    reg(
        InputId::DbTableFilter,
        cx.new(|cx| {
            TextInput::new(cx, "附加 WHERE 条件，回车筛选…")
                .with_compact(true)
                .with_monospace(true)
        }),
    );
    reg(
        InputId::DbResultFilter,
        cx.new(|cx| {
            TextInput::new(cx, "筛选当前结果集…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );
    reg(
        InputId::DbFilterValue,
        cx.new(|cx| {
            TextInput::new(cx, "筛选值，回车添加…")
                .with_compact(true)
                .with_monospace(true)
        }),
    );
    reg(
        InputId::DbCellEdit,
        cx.new(|cx| {
            TextInput::new(cx, "NULL")
                .with_compact(true)
                .with_monospace(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::DbTabRename,
        cx.new(|cx| {
            TextInput::new(cx, "查询标签名称…")
                .with_compact(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::DbPickerSearch,
        cx.new(|cx| {
            TextInput::new(cx, "搜索数据库…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        }),
    );
    reg(
        InputId::DbPageJump,
        cx.new(|cx| {
            TextInput::new(cx, "页码")
                .with_compact(true)
                .with_monospace(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::DbCreateDbName,
        cx.new(|cx| TextInput::new(cx, "例如 app_db").with_monospace(true)),
    );
    reg(
        InputId::DbModalName,
        cx.new(|cx| TextInput::new(cx, "如 业务主库")),
    );
    reg(
        InputId::DbModalGroup,
        cx.new(|cx| TextInput::new(cx, "可选分组，如 生产环境")),
    );
    reg(
        InputId::DbModalHost,
        cx.new(|cx| TextInput::new(cx, "127.0.0.1").with_monospace(true)),
    );
    reg(
        InputId::DbModalPort,
        cx.new(|cx| {
            TextInput::new(cx, "3306")
                .with_monospace(true)
                .with_clearable(false)
        }),
    );
    reg(
        InputId::DbModalUser,
        cx.new(|cx| TextInput::new(cx, "root").with_monospace(true)),
    );
    reg(
        InputId::DbModalPassword,
        cx.new(|cx| TextInput::new(cx, "密码").with_masked(true)),
    );
    reg(
        InputId::DbModalDatabase,
        cx.new(|cx| TextInput::new(cx, "默认数据库名称").with_monospace(true)),
    );
    reg(
        InputId::DbModalUrlImport,
        cx.new(|cx| {
            TextInput::new(cx, "mysql://user:pass@host:3306/db 或 postgres://...")
                .with_monospace(true)
        }),
    );

    for (id, entity) in items {
        let sub = cx.subscribe_in(
            &entity,
            window,
            move |this, _, ev: &TextInputEvent, w, cx| {
                on_input_event(this, id, ev, w, cx);
            },
        );
        subs.push(sub);
        map.insert(id, entity);
    }

    (map, subs)
}

#[allow(clippy::too_many_lines)]
fn on_input_event(
    app: &mut LiteConnectGpuiApp,
    id: InputId,
    ev: &TextInputEvent,
    window: &mut Window,
    cx: &mut Context<LiteConnectGpuiApp>,
) {
    match ev {
        TextInputEvent::Change(val) => {
            match id {
                InputId::ConnSearch => {
                    app.search_query.clone_from(val);
                    app.conn.cursor = None;
                    app.conn.scroll.scroll_to_top_of_item(0);
                }
                InputId::GroupSearch => app.group_panel.search_query.clone_from(val),
                InputId::GroupNew => app.new_group_name.clone_from(val),
                InputId::GroupRename => app.group_panel.rename_draft.clone_from(val),
                InputId::QuickConnect | InputId::SnippetSearch => {
                    if let Some(picker) = &mut app.quick_connect {
                        picker.search(val);
                    }
                }
                InputId::JumpSearch => app.jump_query.clone_from(val),
                InputId::TermSearch => {
                    app.term.search_query.clone_from(val);
                    app.clear_term_matches();
                }
                InputId::DockerLogFilter => {
                    app.docker.log_filter.clone_from(val);
                    app.docker.logs_pinned.set(true);
                }
                InputId::DockerSearch => {
                    app.docker.search_query.clone_from(val);
                    app.docker.list_scroll.scroll_to_top_of_item(0);
                }
                InputId::ModalName => app.conn.modal.name.clone_from(val),
                InputId::ModalHost => app.conn.modal.host.clone_from(val),
                InputId::ModalPort => app.conn.modal.port.clone_from(val),
                InputId::ModalUsername => app.conn.modal.username.clone_from(val),
                InputId::ModalPassword => app.conn.modal.password.clone_from(val),
                InputId::ModalPrivateKey => app.conn.modal.private_key.clone_from(val),
                InputId::ModalNote => app.conn.modal.note.clone_from(val),
                InputId::SftpFilter => {
                    app.sftp.filter_query.clone_from(val);
                    app.sftp.scroll.scroll_to_top_of_item(0);
                }
                InputId::SftpPath => app.sftp.path_draft.clone_from(val),
                InputId::SftpMkdir => app.sftp.mkdir_name.clone_from(val),
                InputId::SftpRename => {
                    if let Some(SftpInlineOp::Rename { value, .. }) = &mut app.sftp.inline_op {
                        value.clone_from(val);
                    }
                }
                InputId::SftpBookmarkRename => app.sftp.bookmark_rename_draft.clone_from(val),
                InputId::HighlightPattern => {
                    app.term.hl_draft.clone_from(val);
                    app.term.hl_error = None;
                }
                InputId::SftpChmodOctal => {
                    if let Some(m) = app.sftp.props_modal.as_mut() {
                        match crate::backend::parse_chmod_mode(val) {
                            Some(bits) => {
                                m.mode_bits = bits;
                                m.draft_valid = true;
                            }
                            None => m.draft_valid = false,
                        }
                    }
                }
                InputId::SftpEditor => {
                    if let Some(ed) = &mut app.sftp.editor {
                        ed.content.clone_from(val);
                    }
                }
                InputId::SnippetName => app.snippet_name_draft.clone_from(val),
                InputId::SnippetCmd => app.snippet_cmd_draft.clone_from(val),
                InputId::BatchCommand => app.batch_command.clone_from(val),
                InputId::McpPort => app.mcp_port_draft.clone_from(val),
                InputId::AiPrompt => app.ai.prompt.clone_from(val),
                InputId::AiBaseUrl => match app.ai.provider_draft.as_mut() {
                    Some(d) => d.base_url.clone_from(val),
                    None => app.ai.profile.base_url.clone_from(val),
                },
                InputId::AiModel => app.ai.profile.model.clone_from(val),
                InputId::AiApiKey => match app.ai.provider_draft.as_mut() {
                    Some(d) => d.api_key.clone_from(val),
                    None => app.ai.profile.api_key.clone_from(val),
                },
                InputId::AiProviderName => {
                    if let Some(d) = app.ai.provider_draft.as_mut() {
                        d.name.clone_from(val);
                    }
                }
                InputId::AiNewModel => {
                    if let Some(d) = app.ai.provider_draft.as_mut() {
                        d.new_model.clone_from(val);
                    }
                }
                InputId::PasteConfirm => {
                    if app.paste_confirm.is_some() {
                        app.paste_confirm =
                            Some(crate::paste_guard::PendingPaste::new(val.clone()));
                    }
                }
                InputId::KnowledgeTitle => app.ai.knowledge_title_draft.clone_from(val),
                InputId::KnowledgeContent => app.ai.knowledge_content_draft.clone_from(val),
                InputId::DbSql => app.set_active_db_sql(val.clone()),
                InputId::DbNavSearch => app.db_ui.nav_search.clone_from(val),
                InputId::DbTableFilter => app.set_active_db_table_where(val.clone()),
                InputId::DbResultFilter => app.set_active_db_result_filter(val.clone()),
                InputId::DbFilterValue => app.set_active_db_filter_value(val.clone()),
                InputId::DbCellEdit => app.set_active_db_cell_edit_draft(val.clone()),
                InputId::DbTabRename => app.db_ui.rename_draft.clone_from(val),
                InputId::DbPickerSearch => app.set_active_db_picker_filter(val.clone()),
                InputId::DbPageJump => app.db_ui.page_jump_draft.clone_from(val),
                InputId::DbCreateDbName => {
                    if let Some(m) = &mut app.db_ui.create_db_modal {
                        m.name.clone_from(val);
                    }
                }
                InputId::DbModalName => app.db_ui.modal.name.clone_from(val),
                InputId::DbModalGroup => app.db_ui.modal.group.clone_from(val),
                InputId::DbModalHost => app.db_ui.modal.host.clone_from(val),
                InputId::DbModalPort => app.db_ui.modal.port.clone_from(val),
                InputId::DbModalUser => app.db_ui.modal.username.clone_from(val),
                InputId::DbModalPassword => app.db_ui.modal.password.clone_from(val),
                InputId::DbModalDatabase => app.db_ui.modal.database.clone_from(val),
                InputId::DbModalUrlImport => app.db_ui.modal.url_import.clone_from(val),
            }
            cx.notify();
        }
        TextInputEvent::Submit { shift } => {
            match id {
                InputId::ConnSearch => app.navigate_connections("enter", window, cx),
                InputId::GroupNew => {
                    app.submit_new_group();
                    app.set_input_value(InputId::GroupNew, "", cx);
                    app.blur_inputs(window, cx);
                }
                InputId::GroupRename => {
                    app.submit_group_rename();
                    app.blur_inputs(window, cx);
                }
                InputId::QuickConnect | InputId::SnippetSearch => {
                    app.quick_connect_key("enter", window, cx)
                }
                InputId::TermSearch => app.step_term_search(!*shift),
                InputId::AiNewModel => app.add_draft_model_from_input(cx),
                InputId::ModalName
                | InputId::ModalHost
                | InputId::ModalPort
                | InputId::ModalUsername
                | InputId::ModalPassword
                | InputId::ModalNote => {
                    app.commit_new_connection();
                    app.blur_inputs(window, cx);
                }
                InputId::DbModalName
                | InputId::DbModalGroup
                | InputId::DbModalHost
                | InputId::DbModalPort
                | InputId::DbModalUser
                | InputId::DbModalPassword
                | InputId::DbModalDatabase => {
                    app.commit_db_connection_modal();
                    app.blur_inputs(window, cx);
                }
                InputId::DbModalUrlImport => {
                    app.apply_db_modal_url_import(cx);
                }
                InputId::DbCreateDbName => {
                    app.submit_create_database();
                    app.blur_inputs(window, cx);
                }
                InputId::DbTabRename => {
                    app.commit_rename_db_tab();
                    app.blur_inputs(window, cx);
                }
                InputId::DbCellEdit => {
                    app.commit_db_cell_edit();
                    app.blur_inputs(window, cx);
                }
                InputId::DbFilterValue => {
                    app.add_active_db_column_filter(cx);
                }
                InputId::DbPageJump => {
                    app.jump_active_db_page(cx);
                    app.blur_inputs(window, cx);
                }
                InputId::SftpPath => {
                    app.submit_sftp_path_draft();
                    app.blur_inputs(window, cx);
                }
                InputId::SftpMkdir => {
                    app.submit_sftp_mkdir();
                    app.set_input_value(InputId::SftpMkdir, "", cx);
                    app.blur_inputs(window, cx);
                }
                InputId::HighlightPattern => app.add_highlight_rule(window, cx),
                InputId::SftpBookmarkRename => {
                    app.commit_sftp_bookmark_rename();
                    app.blur_inputs(window, cx);
                }
                InputId::SftpRename => {
                    app.submit_sftp_inline_op();
                    app.blur_inputs(window, cx);
                }
                InputId::SnippetName | InputId::SnippetCmd => {
                    app.submit_new_snippet();
                    app.set_input_value(InputId::SnippetName, "", cx);
                    app.set_input_value(InputId::SnippetCmd, "", cx);
                    app.blur_inputs(window, cx);
                }
                InputId::BatchCommand => app.run_batch_command(),
                InputId::AiPrompt => {
                    app.submit_ai_prompt();
                    app.set_input_value(InputId::AiPrompt, "", cx);
                }
                InputId::DbSql => app.execute_current_sql(),
                InputId::DbTableFilter => app.apply_db_table_filter(),
                InputId::DbPickerSearch => app.pick_single_matching_db(cx),
                _ => app.blur_inputs(window, cx),
            }
            cx.notify();
        }
        TextInputEvent::Tab => {
            let next = match id {
                InputId::ModalName => Some(InputId::ModalHost),
                InputId::ModalHost => Some(InputId::ModalPort),
                InputId::ModalPort => Some(InputId::ModalUsername),
                InputId::ModalUsername => Some(InputId::ModalPassword),
                InputId::ModalPassword => Some(InputId::ModalPrivateKey),
                InputId::ModalPrivateKey => Some(InputId::ModalNote),
                InputId::ModalNote => Some(InputId::ModalName),
                InputId::DbModalName => Some(InputId::DbModalGroup),
                InputId::DbModalGroup => Some(InputId::DbModalHost),
                InputId::DbModalHost => Some(InputId::DbModalPort),
                InputId::DbModalPort => Some(InputId::DbModalUser),
                InputId::DbModalUser => Some(InputId::DbModalPassword),
                InputId::DbModalPassword => Some(InputId::DbModalDatabase),
                InputId::DbModalDatabase => Some(InputId::DbModalName),
                InputId::SnippetName => Some(InputId::SnippetCmd),
                InputId::SnippetCmd => Some(InputId::SnippetName),
                _ => None,
            };
            if let Some(target) = next {
                app.focus_input(target, window, cx);
            }
        }
        TextInputEvent::Escape => {
            if app.conn.modal.open
                || app.db_ui.modal.open
                || app.db_ui.create_db_modal.is_some()
                || app.db_ui.drop_confirm_modal.is_some()
                || app.db_ui.dangerous_sql_modal.is_some()
            {
                app.dismiss_connection_form(window, cx);
                return;
            }
            match id {
                InputId::DbTabRename => {
                    app.cancel_rename_db_tab();
                }
                InputId::DbCellEdit => {
                    app.cancel_db_cell_edit();
                }
                InputId::DbPickerSearch => {
                    app.close_active_db_popovers();
                }
                InputId::SftpFilter => return app.close_sftp_search(window, cx),
                InputId::SftpPath => app.sftp.path_editing = false,
                InputId::SftpMkdir => app.sftp.mkdir_open = false,
                InputId::SftpRename => app.sftp.inline_op = None,
                InputId::SftpBookmarkRename => app.sftp.bookmark_rename = None,
                InputId::GroupNew => app.new_group_open = false,
                InputId::GroupRename => {
                    app.group_panel.rename_id = None;
                    app.group_panel.rename_draft.clear();
                }
                InputId::QuickConnect | InputId::SnippetSearch => app.quick_connect = None,
                InputId::JumpSearch => {
                    app.jump_open = false;
                    app.jump_query.clear();
                    app.set_input_value(InputId::JumpSearch, "", cx);
                }
                InputId::TermSearch => {
                    app.term.search_open = false;
                    app.clear_term_matches();
                }
                _ => {}
            }
            app.blur_inputs(window, cx);
            cx.notify();
        }
    }
}

impl LiteConnectGpuiApp {
    pub(crate) fn input_view(&self, id: InputId) -> gpui::AnyElement {
        if let Some(entity) = self.inputs.get(&id) {
            entity.clone().into_any_element()
        } else {
            div().into_any_element()
        }
    }

    pub(crate) fn focus_input(&self, id: InputId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entity) = self.inputs.get(&id) {
            entity.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    pub(crate) fn set_input_value(
        &self,
        id: InputId,
        val: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(entity) = self.inputs.get(&id) {
            let v = val.into();
            entity.update(cx, |input, cx| input.set_value(v, cx));
        }
    }

    pub(crate) fn set_input_placeholder(
        &self,
        id: InputId,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if let Some(entity) = self.inputs.get(&id) {
            let p = placeholder.into();
            entity.update(cx, |input, cx| input.set_placeholder(p, cx));
        }
    }

    pub(crate) fn set_input_masked(&self, id: InputId, masked: bool, cx: &mut Context<Self>) {
        if let Some(entity) = self.inputs.get(&id) {
            entity.update(cx, |input, cx| input.set_masked(masked, cx));
        }
    }

    pub(crate) fn blur_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn any_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.inputs.values().any(|e| e.read(cx).is_focused(window))
    }

    pub(crate) fn sync_conn_modal_inputs(&self, cx: &mut Context<Self>) {
        let is_edit = self.conn.modal.editing_id.is_some();
        self.set_input_value(InputId::ModalName, self.conn.modal.name.clone(), cx);
        self.set_input_value(InputId::ModalHost, self.conn.modal.host.clone(), cx);
        self.set_input_value(InputId::ModalPort, self.conn.modal.port.clone(), cx);
        self.set_input_value(InputId::ModalUsername, self.conn.modal.username.clone(), cx);
        self.set_input_value(InputId::ModalPassword, self.conn.modal.password.clone(), cx);
        self.set_input_placeholder(
            InputId::ModalPassword,
            if is_edit {
                "留空保留已保存密码"
            } else {
                "本地加密保存 (支持 Ctrl+V)"
            },
            cx,
        );
        self.set_input_value(
            InputId::ModalPrivateKey,
            self.conn.modal.private_key.clone(),
            cx,
        );
        self.set_input_value(InputId::ModalNote, self.conn.modal.note.clone(), cx);
    }

    pub(crate) fn sync_db_modal_inputs(&self, cx: &mut Context<Self>) {
        let is_edit = self.db_ui.modal.editing_id.is_some();
        self.set_input_value(InputId::DbModalName, self.db_ui.modal.name.clone(), cx);
        self.set_input_value(InputId::DbModalGroup, self.db_ui.modal.group.clone(), cx);
        self.set_input_value(InputId::DbModalHost, self.db_ui.modal.host.clone(), cx);
        self.set_input_value(InputId::DbModalPort, self.db_ui.modal.port.clone(), cx);
        self.set_input_value(InputId::DbModalUser, self.db_ui.modal.username.clone(), cx);
        self.set_input_value(
            InputId::DbModalPassword,
            self.db_ui.modal.password.clone(),
            cx,
        );
        self.set_input_placeholder(
            InputId::DbModalPassword,
            if is_edit {
                "留空保留已保存密码"
            } else {
                "密码"
            },
            cx,
        );
        self.set_input_value(
            InputId::DbModalDatabase,
            self.db_ui.modal.database.clone(),
            cx,
        );
        self.set_input_value(
            InputId::DbModalUrlImport,
            self.db_ui.modal.url_import.clone(),
            cx,
        );
        self.set_input_masked(
            InputId::DbModalPassword,
            !self.db_ui.modal.show_password,
            cx,
        );
    }
}
