use crate::app::{DockerDetailTab, DockerStateFilter, LiteConnectGpuiApp, fmt_bytes};
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, success, text_primary, text_secondary,
    warning,
};
use crate::ui::spx;
use crate::ui::{badge_pill, make_tooltip, metrics};
use gpui::{
    ClipboardItem, Context, FontWeight, Hsla, SharedString, canvas, div, prelude::*, px, svg,
};
use lc_docker::{
    DockerAvailability, DockerContainerAction, DockerContainerPort, DockerContainerSummary,
    DockerExecShell,
};

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_monitor_drawer(&self, connection_id: &str) -> impl IntoElement {
        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .gap(spx(metrics::GAP))
            .child(
                div()
                    .pb(spx(6.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .text_size(spx(metrics::BODY))
                    .text_color(text_primary())
                    .child("服务器监控"),
            );

        let Some(data) = self.monitors.get(connection_id) else {
            return root.child(
                div()
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child("正在采集系统指标..."),
            );
        };

        #[allow(clippy::cast_possible_truncation)]
        let cpu_pct = (data.cpu.usage / 100.0).clamp(0.0, 1.0) as f32;
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
        let mem_pct = if data.memory.total > 0 {
            (data.memory.used as f64 / data.memory.total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        let mut body = div()
            .id("monitor-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(spx(metrics::GAP))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child(data.hostname.clone()),
                    )
                    .child(
                        div()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .child(format!("{} · {}", data.kernel, data.uptime)),
                    ),
            )
            .child(render_metric_bar(
                &format!("CPU {:.1}%", data.cpu.usage),
                cpu_pct,
                accent(),
            ))
            .child(
                div()
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child(format!(
                        "Load: {:.2} / {:.2} / {:.2}",
                        data.cpu.load_avg[0], data.cpu.load_avg[1], data.cpu.load_avg[2]
                    )),
            )
            .child(render_metric_bar(
                &format!(
                    "内存 {} / {}",
                    fmt_bytes(data.memory.used),
                    fmt_bytes(data.memory.total)
                ),
                mem_pct,
                success(),
            ))
            .child(
                div()
                    .pt(spx(4.0))
                    .text_size(spx(metrics::CAPTION))
                    .text_color(text_secondary())
                    .child("磁盘挂载"),
            );

        for d in &data.disk {
            #[allow(clippy::cast_possible_truncation)]
            let pct = (d.usage_percent / 100.0).clamp(0.0, 1.0) as f32;
            body = body.child(render_metric_bar(
                &format!("{}  {:.0}%", d.mount_point, d.usage_percent),
                pct,
                warning(),
            ));
        }

        body = body.child(
            div()
                .pt(spx(4.0))
                .text_size(spx(metrics::CAPTION))
                .text_color(text_secondary())
                .child("Top 进程"),
        );
        for p in &data.processes {
            body = body.child(
                div()
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.0))
                    .text_color(text_primary())
                    .child(format!("{:>5.1}%  {:>4.1}%  {}", p.cpu, p.mem, p.command)),
            );
        }

        root = root.child(body);
        root
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_docker_view(
        &self,
        idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = &self.sessions[idx];
        let sid_refresh = sess.session_id.clone();

        let (status_label, status_color, avail_ok, banner_text) = match &sess.docker_avail {
            Some(DockerAvailability::Available {
                engine_version,
                api_version,
            }) => (
                format!("Engine {engine_version} · API {api_version}"),
                success(),
                true,
                None,
            ),
            Some(DockerAvailability::NotInstalled) => (
                "未安装".to_owned(),
                warning(),
                false,
                Some("远端未检测到 Docker，请确认已安装 docker CLI。".to_owned()),
            ),
            Some(DockerAvailability::PermissionDenied { message }) => (
                "无权限".to_owned(),
                danger(),
                false,
                Some(format!("当前用户无权访问 Docker Socket：{message}")),
            ),
            Some(DockerAvailability::DaemonUnavailable { message }) => (
                "服务不可用".to_owned(),
                danger(),
                false,
                Some(format!("Docker 守护进程不可用：{message}")),
            ),
            Some(DockerAvailability::SshDisconnected) => (
                "SSH 已断开".to_owned(),
                danger(),
                false,
                Some("SSH 连接已断开，请先重新连接。".to_owned()),
            ),
            Some(DockerAvailability::TransportUnsupported { message }) => {
                ("不支持".to_owned(), warning(), false, Some(message.clone()))
            }
            None => ("正在检测…".to_owned(), text_secondary(), false, None),
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px(spx(16.0))
            .h(spx(44.0))
            .flex_shrink_0()
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(10.0))
                    .child(
                        svg()
                            .path("icons/docker.svg")
                            .size(spx(16.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(spx(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("Docker"),
                    )
                    .child(badge_pill(status_label, status_color)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(
                        div()
                            .id("docker-refresh-all")
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .px(spx(10.0))
                            .h(spx(26.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(11.5))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.backend.load_docker(sid_refresh.clone());
                                if let Some(sess) = this
                                    .sessions
                                    .iter_mut()
                                    .find(|s| s.session_id == sid_refresh)
                                    && let Some(cid) = sess.docker_selected_id.clone()
                                {
                                    sess.docker_inspect_loading = true;
                                    this.backend
                                        .inspect_docker_container(sid_refresh.clone(), cid);
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/refresh.svg")
                                    .size(spx(12.0))
                                    .text_color(icon_muted()),
                            )
                            .child("刷新"),
                    )
                    .child(
                        div()
                            .id("docker-back-terminal")
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .px(spx(10.0))
                            .h(spx(26.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(11.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.sessions.get_mut(idx) {
                                    s.docker_selected = false;
                                }
                                cx.notify();
                            }))
                            .child("返回终端"),
                    ),
            );

        let selected_container = sess
            .docker_selected_id
            .as_ref()
            .and_then(|id| sess.docker_containers.iter().find(|c| &c.id == id))
            .cloned();
        let has_detail = selected_container.is_some();

        let left_col = self.render_docker_list_column(idx, avail_ok, has_detail, cx);

        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(spx(14.0))
            .gap(spx(12.0))
            .child(left_col);

        if let Some(container) = selected_container {
            body = body.child(self.render_docker_detail_pane(idx, &container, avail_ok, cx));
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .child(header)
            .when_some(banner_text, |d, msg| {
                d.child(
                    div()
                        .mx(spx(14.0))
                        .mt(spx(10.0))
                        .px(spx(12.0))
                        .py(spx(8.0))
                        .rounded(spx(6.0))
                        .bg(Hsla::from(status_color).alpha(0.12))
                        .border_1()
                        .border_color(Hsla::from(status_color).alpha(0.35))
                        .text_size(spx(12.0))
                        .text_color(text_primary())
                        .child(msg),
                )
            })
            .child(body)
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_list_column(
        &self,
        idx: usize,
        avail_ok: bool,
        has_detail: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[idx];
        let total = sess.docker_containers.len();
        let running_cnt = sess
            .docker_containers
            .iter()
            .filter(|c| matches_docker_filter(c, DockerStateFilter::Running, ""))
            .count();
        let stopped_cnt = sess
            .docker_containers
            .iter()
            .filter(|c| matches_docker_filter(c, DockerStateFilter::Stopped, ""))
            .count();
        let cur_filter = sess.docker_filter;
        let query = self.docker.search_query.trim();

        let filtered: Vec<&DockerContainerSummary> = sess
            .docker_containers
            .iter()
            .filter(|c| matches_docker_filter(c, cur_filter, query))
            .collect();

        let filter_btn = |id: &'static str, f: DockerStateFilter, label: String| {
            let active = cur_filter == f;
            div()
                .id(id)
                .px(spx(9.0))
                .h(spx(26.0))
                .flex()
                .items_center()
                .rounded(spx(5.0))
                .cursor_pointer()
                .text_size(spx(11.5))
                .when(active, |d| {
                    d.bg(bg_active_pill())
                        .text_color(text_primary())
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.text_color(text_secondary())
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.sessions.get_mut(idx) {
                        s.docker_filter = f;
                    }
                    this.docker.list_scroll.scroll_to_top_of_item(0);
                    cx.notify();
                }))
                .child(label)
        };

        let toolbar = div()
            .flex()
            .items_center()
            .gap(spx(8.0))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(spx(6.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(border_subtle())
                    .child(filter_btn(
                        "docker-filter-all",
                        DockerStateFilter::All,
                        format!("全部 {total}"),
                    ))
                    .child(filter_btn(
                        "docker-filter-running",
                        DockerStateFilter::Running,
                        format!("运行中 {running_cnt}"),
                    ))
                    .child(filter_btn(
                        "docker-filter-stopped",
                        DockerStateFilter::Stopped,
                        format!("已停止 {stopped_cnt}"),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(spx(140.0))
                    .child(self.input_view(InputId::DockerSearch)),
            );

        let table_head = div()
            .flex()
            .items_center()
            .h(spx(28.0))
            .px(spx(10.0))
            .gap(spx(10.0))
            .flex_shrink_0()
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .text_size(spx(11.0))
            .text_color(text_secondary())
            .child(div().min_w(spx(72.0)).flex_shrink_0().child("状态"))
            .child(div().flex_1().min_w_0().child("容器 / 镜像"))
            .when(!has_detail, |d| {
                d.child(div().w(spx(190.0)).flex_shrink_0().child("端口 / 运行状态"))
            })
            .child(div().w(spx(68.0)).flex_shrink_0().child("操作"));

        let mut list = div()
            .id("docker-scroll")
            .track_scroll(&self.docker.list_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();

        if filtered.is_empty() {
            let empty_msg = if sess.docker_avail.is_none() {
                "正在检测远端 Docker Engine…"
            } else if !avail_ok {
                "Docker 当前不可用"
            } else if total == 0 {
                "当前主机没有容器"
            } else {
                "没有匹配的容器"
            };
            list = list.child(
                div()
                    .py(spx(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(spx(12.5))
                    .text_color(text_secondary())
                    .child(empty_msg),
            );
        } else {
            for (i, c) in filtered.iter().enumerate() {
                let running = c.state.eq_ignore_ascii_case("running");
                let is_sel = sess.docker_selected_id.as_deref() == Some(c.id.as_str());
                let state_col = docker_state_color(&c.state);
                let state_lbl = docker_state_label(&c.state);
                let ports_str = format_docker_ports(&c.ports);
                let runtime_top = if ports_str.is_empty() {
                    "无端口映射".to_owned()
                } else {
                    ports_str
                };
                let row_tip = format!(
                    "{}\n{}\n{}\n{}",
                    c.display_name,
                    if c.image.is_empty() {
                        "—"
                    } else {
                        c.image.as_str()
                    },
                    runtime_top,
                    c.status
                );
                let cid_select = c.id.clone();
                let sid_act = sess.session_id.clone();
                let cid_act = c.id.clone();
                let sid_restart = sess.session_id.clone();
                let cid_restart = c.id.clone();

                list = list.child(
                    div()
                        .id(("docker-row", i))
                        .tooltip(crate::ui::make_tooltip(row_tip))
                        .flex()
                        .items_center()
                        .px(spx(10.0))
                        .py(spx(8.0))
                        .gap(spx(10.0))
                        .cursor_pointer()
                        .border_b_1()
                        .border_color(border_subtle())
                        .when(is_sel, |d| {
                            d.bg(bg_active_pill()).border_l_2().border_color(accent())
                        })
                        .when(!is_sel, |d| d.hover(|s| s.bg(bg_hover())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_docker_container(idx, cid_select.clone());
                            cx.notify();
                        }))
                        .child(
                            div().min_w(spx(72.0)).flex_shrink_0().child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(5.0))
                                    .px(spx(6.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(Hsla::from(state_col).alpha(0.14))
                                    .child(div().size(spx(6.0)).rounded_full().bg(state_col))
                                    .child(
                                        div()
                                            .text_size(spx(10.5))
                                            .text_color(state_col)
                                            .child(state_lbl),
                                    ),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(spx(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(text_primary())
                                        .truncate()
                                        .child(c.display_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(spx(11.0))
                                        .text_color(text_secondary())
                                        .truncate()
                                        .child(if c.image.is_empty() {
                                            "—".to_owned()
                                        } else {
                                            c.image.clone()
                                        }),
                                ),
                        )
                        .when(!has_detail, |d| {
                            d.child(
                                div()
                                    .w(spx(190.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .font_family(metrics::mono_font())
                                            .text_size(spx(10.5))
                                            .text_color(text_primary())
                                            .child(runtime_top),
                                    )
                                    .child(
                                        div()
                                            .text_size(spx(10.5))
                                            .text_color(text_secondary())
                                            .child(c.status.clone()),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .w(spx(68.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(spx(4.0))
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .id(("docker-row-toggle", i))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(spx(26.0))
                                        .rounded(spx(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_hover()))
                                        .cursor_pointer()
                                        .tooltip(make_tooltip(if running {
                                            "停止容器"
                                        } else {
                                            "启动容器"
                                        }))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let act = if running {
                                                DockerContainerAction::Stop
                                            } else {
                                                DockerContainerAction::Start
                                            };
                                            this.backend.docker_action(
                                                sid_act.clone(),
                                                cid_act.clone(),
                                                act,
                                            );
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path(if running {
                                                    "icons/stop.svg"
                                                } else {
                                                    "icons/play.svg"
                                                })
                                                .size(spx(12.0))
                                                .text_color(if running {
                                                    danger()
                                                } else {
                                                    success()
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("docker-row-restart", i))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(spx(26.0))
                                        .rounded(spx(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_hover()))
                                        .cursor_pointer()
                                        .tooltip(make_tooltip("重启容器"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.backend.docker_action(
                                                sid_restart.clone(),
                                                cid_restart.clone(),
                                                DockerContainerAction::Restart,
                                            );
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/refresh.svg")
                                                .size(spx(12.0))
                                                .text_color(icon_muted()),
                                        ),
                                ),
                        ),
                );
            }
        }

        let table_card = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_color())
            .overflow_hidden()
            .child(table_head)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(crate::ui::vertical_scrollbar(
                        "docker-list-sb",
                        self.docker.list_scroll.clone(),
                    )),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .gap(spx(10.0))
            .child(toolbar)
            .child(table_card);

        if has_detail {
            col = col.w(gpui::relative(0.4)).min_w(spx(280.0)).flex_shrink_0();
        } else {
            col = col.flex_1();
        }
        col
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_detail_pane(
        &self,
        idx: usize,
        container: &DockerContainerSummary,
        avail_ok: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[idx];
        let running = container.state.eq_ignore_ascii_case("running");
        let state_col = docker_state_color(&container.state);
        let state_lbl = docker_state_label(&container.state);
        let active_tab = sess.docker_detail_tab;
        let sid_act = sess.session_id.clone();
        let cid_act = container.id.clone();
        let sid_restart = sess.session_id.clone();
        let cid_restart = container.id.clone();

        let tab_btn = |id: &'static str, tab: DockerDetailTab, label: &'static str| {
            let active = active_tab == tab;
            div()
                .id(id)
                .px(spx(12.0))
                .h(spx(32.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(spx(12.0))
                .border_b_2()
                .when(active, |d| {
                    d.border_color(accent())
                        .text_color(text_primary())
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.border_color(gpui::transparent_black())
                        .text_color(text_secondary())
                        .hover(|s| s.text_color(text_primary()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_docker_detail_tab(idx, tab);
                    cx.notify();
                }))
                .child(label)
        };

        let header = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(14.0))
                    .pt(spx(10.0))
                    .pb(spx(6.0))
                    .gap(spx(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(spx(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(text_primary())
                                    .truncate()
                                    .child(container.display_name.clone()),
                            )
                            .child(badge_pill(state_lbl, state_col)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .flex_shrink_0()
                            .when(avail_ok, |d| {
                                d.child(
                                    div()
                                        .id("docker-detail-toggle")
                                        .px(spx(10.0))
                                        .h(spx(26.0))
                                        .flex()
                                        .items_center()
                                        .rounded(spx(5.0))
                                        .cursor_pointer()
                                        .text_size(spx(11.5))
                                        .bg(if running { bg_tertiary() } else { accent() })
                                        .text_color(if running {
                                            text_primary()
                                        } else {
                                            accent_text()
                                        })
                                        .hover(|s| s.opacity(0.9))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let act = if running {
                                                DockerContainerAction::Stop
                                            } else {
                                                DockerContainerAction::Start
                                            };
                                            this.backend.docker_action(
                                                sid_act.clone(),
                                                cid_act.clone(),
                                                act,
                                            );
                                            cx.notify();
                                        }))
                                        .child(if running { "停止" } else { "启动" }),
                                )
                                .child(
                                    div()
                                        .id("docker-detail-restart")
                                        .px(spx(10.0))
                                        .h(spx(26.0))
                                        .flex()
                                        .items_center()
                                        .rounded(spx(5.0))
                                        .cursor_pointer()
                                        .bg(bg_tertiary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .text_size(spx(11.5))
                                        .text_color(text_primary())
                                        .hover(|s| s.bg(bg_hover()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.docker_action(
                                                sid_restart.clone(),
                                                cid_restart.clone(),
                                                DockerContainerAction::Restart,
                                            );
                                            cx.notify();
                                        }))
                                        .child("重启"),
                                )
                            })
                            .child(
                                div()
                                    .id("docker-detail-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(26.0))
                                    .rounded(spx(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .tooltip(make_tooltip("关闭详情"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_docker_detail(idx);
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(spx(12.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(spx(8.0))
                    .gap(px(2.0))
                    .child(tab_btn(
                        "docker-tab-overview",
                        DockerDetailTab::Overview,
                        "概览",
                    ))
                    .child(tab_btn("docker-tab-logs", DockerDetailTab::Logs, "日志"))
                    .child(tab_btn(
                        "docker-tab-terminal",
                        DockerDetailTab::Terminal,
                        "终端",
                    ))
                    .child(tab_btn(
                        "docker-tab-inspect",
                        DockerDetailTab::Inspect,
                        "检查",
                    )),
            );

        let body = match active_tab {
            DockerDetailTab::Overview => self
                .render_docker_overview_tab(idx, container, cx)
                .into_any_element(),
            DockerDetailTab::Logs => self
                .render_docker_logs_tab(idx, &container.id, cx)
                .into_any_element(),
            DockerDetailTab::Terminal => self
                .render_docker_terminal_tab(idx, container, cx)
                .into_any_element(),
            DockerDetailTab::Inspect => self
                .render_docker_inspect_tab(idx, container, cx)
                .into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_color())
            .overflow_hidden()
            .child(header)
            .child(body)
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_overview_tab(
        &self,
        idx: usize,
        container: &DockerContainerSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[idx];
        let inspect = sess.docker_inspect.as_ref().map(|r| &r.overview);
        let id_copy = container.id.clone();

        let kv_row = |label: &'static str, value: String| {
            div()
                .flex()
                .items_start()
                .gap(spx(12.0))
                .py(spx(4.0))
                .border_b_1()
                .border_color(border_subtle())
                .child(
                    div()
                        .w(spx(86.0))
                        .flex_shrink_0()
                        .text_size(spx(11.5))
                        .text_color(text_secondary())
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.5))
                        .text_color(text_primary())
                        .child(value),
                )
        };

        let mut content = div()
            .id("docker-overview-scroll")
            .track_scroll(&self.docker.overview_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(spx(14.0))
            .gap(spx(12.0))
            .overflow_y_scroll();

        if let Some(err) = &sess.docker_inspect_error {
            content = content.child(
                div()
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(6.0))
                    .bg(Hsla::from(danger()).alpha(0.12))
                    .text_size(spx(11.5))
                    .text_color(danger())
                    .child(format!("加载详情失败：{err}")),
            );
        }

        let cmd_text = inspect.map_or_else(
            || container.command.clone(),
            |ov| {
                let mut parts = Vec::new();
                if !ov.path.is_empty() {
                    parts.push(ov.path.clone());
                }
                parts.extend(ov.args.clone());
                parts.join(" ")
            },
        );
        let state_detail = inspect.map_or_else(
            || container.status.clone(),
            |ov| match ov.state.exit_code {
                Some(code) => format!("{} (exit {code})", ov.state.status),
                None => ov.state.status.clone(),
            },
        );

        let mut info_card = div()
            .flex()
            .flex_col()
            .p(spx(12.0))
            .rounded(spx(8.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(spx(6.0))
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("基本信息"),
                    )
                    .child(
                        div()
                            .id("docker-copy-id")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(id_copy.clone()));
                                "已复制容器 ID".clone_into(&mut this.status_line);
                                cx.notify();
                            }))
                            .child("复制 ID"),
                    ),
            )
            .child(kv_row("容器 ID", container.id.chars().take(12).collect()))
            .child(kv_row("镜像", container.image.clone()))
            .child(kv_row("状态", state_detail));

        if let Some(ov) = inspect {
            if !ov.state.started_at.is_empty() {
                info_card = info_card.child(kv_row("启动时间", ov.state.started_at.clone()));
            }
            if !ov.restart_policy.is_empty() {
                info_card = info_card.child(kv_row("重启策略", ov.restart_policy.clone()));
            }
        }
        if !cmd_text.is_empty() {
            info_card = info_card.child(kv_row("命令", cmd_text));
        }
        content = content.child(info_card);

        if let Some(ov) = inspect
            && !ov.networks.is_empty()
        {
            let mut nets = div().flex().flex_wrap().gap(spx(6.0));
            for n in &ov.networks {
                nets = nets.child(badge_pill(n.clone(), accent()));
            }
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .p(spx(12.0))
                    .rounded(spx(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("网络"),
                    )
                    .child(nets),
            );
        }

        let ports = inspect.map_or(&container.ports, |ov| &ov.ports);
        if !ports.is_empty() {
            let mut rows = div().flex().flex_col().gap(spx(4.0));
            for p in ports {
                let mapping = match p.public_port {
                    Some(pub_p) => {
                        let host = if p.ip.is_empty() { "0.0.0.0" } else { &p.ip };
                        format!("{host}:{pub_p} -> {}/{}", p.private_port, p.kind)
                    }
                    None => format!("{}/{}", p.private_port, p.kind),
                };
                rows = rows.child(
                    div()
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.0))
                        .text_color(text_primary())
                        .child(mapping),
                );
            }
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .p(spx(12.0))
                    .rounded(spx(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("端口映射"),
                    )
                    .child(rows),
            );
        }

        let mounts = inspect.map_or(&container.mounts, |ov| &ov.mounts);
        if !mounts.is_empty() {
            let mut rows = div().flex().flex_col().gap(spx(6.0));
            for m in mounts {
                let src = if m.source.is_empty() {
                    &m.name
                } else {
                    &m.source
                };
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(8.0))
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(11.0))
                                .text_color(text_primary())
                                .flex_1()
                                .min_w_0()
                                .child(format!("{src} -> {}", m.destination)),
                        )
                        .child(badge_pill(
                            if m.rw { "rw" } else { "ro" },
                            if m.rw { success() } else { text_secondary() },
                        )),
                );
            }
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .p(spx(12.0))
                    .rounded(spx(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("挂载卷"),
                    )
                    .child(rows),
            );
        }

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(content)
            .child(crate::ui::vertical_scrollbar(
                "docker-overview-sb",
                self.docker.overview_scroll.clone(),
            ))
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_logs_tab(
        &self,
        idx: usize,
        container_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use crate::docker_state::{DockerLogLevel, LineLevel, line_level};
        let sess = &self.sessions[idx];
        let sid_logs = sess.session_id.clone();
        let cur_tail = sess.docker_log_tail;
        let follow = sess.docker_log_follow;
        let lines: &[String] = sess
            .docker_logs
            .as_ref()
            .filter(|p| p.container_id == container_id)
            .map_or(&[], |p| p.lines.as_slice());
        let total = lines.len();

        // Lines that pass the text filter and level filter, as indices into `lines`.
        let needle = self.docker.log_filter.trim().to_ascii_lowercase();
        let level = self.docker.log_level;
        let filtering = !needle.is_empty() || level != DockerLogLevel::All;
        let visible: std::rc::Rc<Vec<usize>> = std::rc::Rc::new(if filtering {
            lines
                .iter()
                .enumerate()
                .filter(|(_, l)| match level {
                    DockerLogLevel::All => true,
                    DockerLogLevel::Warn => line_level(l) >= LineLevel::Warn,
                    DockerLogLevel::Error => line_level(l) == LineLevel::Error,
                })
                .filter(|(_, l)| needle.is_empty() || l.to_ascii_lowercase().contains(&needle))
                .map(|(i, _)| i)
                .collect()
        } else {
            (0..total).collect()
        });
        let line_count = visible.len();

        // Stick to the newest line until the user scrolls away; then count new lines.
        let handle = &self.docker.logs_scroll;
        let at_end = handle.is_scrolled_to_end().unwrap_or(true);
        let seen = self.docker.logs_seen.get();
        if self.docker.logs_pinned.get() {
            if line_count != seen {
                handle.scroll_to_bottom();
                self.docker.logs_seen.set(line_count);
            } else if !at_end {
                self.docker.logs_pinned.set(false);
            }
        } else if at_end {
            self.docker.logs_pinned.set(true);
            self.docker.logs_seen.set(line_count);
        }
        let pinned = self.docker.logs_pinned.get();
        let unseen = line_count.saturating_sub(self.docker.logs_seen.get());

        let cid_copy = container_id.to_owned();
        let cid_list = container_id.to_owned();
        let sid_copy = sid_logs.clone();
        let visible_copy = visible.clone();

        let chip = |id: SharedString, label: String, active: bool| {
            div()
                .id(id)
                .px(spx(6.0))
                .py(px(2.0))
                .rounded(spx(4.0))
                .cursor_pointer()
                .text_size(spx(10.5))
                .when(active, |d| {
                    d.bg(bg_active_pill()).text_color(text_primary())
                })
                .when(!active, |d| {
                    d.text_color(text_secondary())
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                })
                .child(label)
        };

        let mut tail_group = div().flex().items_center().gap(spx(3.0));
        for tail_opt in [100u32, 200, 500, 1000] {
            tail_group = tail_group.child(
                chip(
                    SharedString::from(format!("docker-tail-{tail_opt}")),
                    format!("{tail_opt} 行"),
                    cur_tail == tail_opt,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.sessions.get_mut(idx) {
                        s.docker_log_tail = tail_opt;
                    }
                    this.docker.logs_pinned.set(true);
                    this.restart_docker_logs_for_selected(idx);
                    cx.notify();
                })),
            );
        }

        let mut level_group = div().flex().items_center().gap(spx(3.0));
        for (lv, label) in [
            (DockerLogLevel::All, "全部"),
            (DockerLogLevel::Warn, "警告及以上"),
            (DockerLogLevel::Error, "仅错误"),
        ] {
            level_group = level_group.child(
                chip(
                    SharedString::from(format!("docker-level-{label}")),
                    label.to_owned(),
                    level == lv,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.docker.log_level = lv;
                    this.docker.logs_pinned.set(true);
                    cx.notify();
                })),
            );
        }

        let small_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(spx(7.0))
                .py(px(2.0))
                .rounded(spx(4.0))
                .bg(bg_tertiary())
                .hover(|s| s.bg(bg_hover()))
                .cursor_pointer()
                .text_size(spx(10.5))
                .text_color(text_secondary())
                .child(label)
        };

        let toolbar = div()
            .flex()
            .flex_col()
            .gap(spx(6.0))
            .px(spx(12.0))
            .py(spx(6.0))
            .flex_shrink_0()
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tail_group)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .child(
                                div()
                                    .id("docker-log-follow")
                                    .px(spx(7.0))
                                    .py(px(2.0))
                                    .rounded(spx(4.0))
                                    .cursor_pointer()
                                    .text_size(spx(10.5))
                                    .when(follow, |d| {
                                        d.bg(Hsla::from(accent()).alpha(0.18)).text_color(accent())
                                    })
                                    .when(!follow, |d| {
                                        d.bg(bg_tertiary()).text_color(text_secondary())
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(s) = this.sessions.get_mut(idx) {
                                            s.docker_log_follow = !s.docker_log_follow;
                                        }
                                        this.restart_docker_logs_for_selected(idx);
                                        cx.notify();
                                    }))
                                    .child(if follow {
                                        "实时跟随: 开"
                                    } else {
                                        "实时跟随: 关"
                                    }),
                            )
                            .child(
                                small_btn(
                                    "docker-logs-copy",
                                    if filtering {
                                        "复制筛选结果"
                                    } else {
                                        "复制"
                                    },
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let copy_text = this
                                            .sessions
                                            .iter()
                                            .find(|s| s.session_id == sid_copy)
                                            .and_then(|s| s.docker_logs.as_ref())
                                            .filter(|p| p.container_id == cid_copy)
                                            .map(|p| {
                                                visible_copy
                                                    .iter()
                                                    .filter_map(|i| p.lines.get(*i))
                                                    .map(String::as_str)
                                                    .collect::<Vec<_>>()
                                                    .join("\n")
                                            })
                                            .unwrap_or_default();
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text));
                                        "已复制容器日志".clone_into(&mut this.status_line);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(small_btn("docker-logs-clear", "清空").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(sess) =
                                        this.sessions.iter_mut().find(|s| s.session_id == sid_logs)
                                        && let Some(p) = &mut sess.docker_logs
                                    {
                                        p.lines.clear();
                                    }
                                    this.docker.logs_seen.set(0);
                                    this.docker.logs_pinned.set(true);
                                    cx.notify();
                                },
                            ))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .child(
                        div()
                            .w(spx(220.0))
                            .child(self.input_view(InputId::DockerLogFilter)),
                    )
                    .child(level_group)
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child(if filtering {
                                format!("匹配 {line_count} / {total} 行")
                            } else {
                                format!("{total} 行")
                            }),
                    ),
            );

        let base_scroll = self.docker.logs_scroll.0.borrow().base_handle.clone();
        let log_body = if line_count == 0 {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .p(spx(12.0))
                .bg(bg_primary())
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(if total > 0 {
                    "没有匹配的日志行"
                } else {
                    "暂无日志输出…"
                })
                .into_any_element()
        } else {
            let sid_list = sess.session_id.clone();
            let visible_list = visible.clone();
            let needle_list = needle.clone();
            gpui::uniform_list(
                "docker-logs-scroll",
                line_count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, _cx| {
                    let Some(lines) = this
                        .sessions
                        .iter()
                        .find(|s| s.session_id == sid_list)
                        .and_then(|s| s.docker_logs.as_ref())
                        .filter(|p| p.container_id == cid_list)
                        .map(|p| &p.lines)
                    else {
                        return Vec::new();
                    };
                    let mut out = Vec::with_capacity(range.len());
                    for i in range {
                        let Some(line) = visible_list.get(i).and_then(|li| lines.get(*li)) else {
                            continue;
                        };
                        out.push(
                            div()
                                .h(spx(18.0))
                                .px(spx(12.0))
                                .flex()
                                .items_center()
                                .whitespace_nowrap()
                                .font_family(metrics::mono_font())
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .child(styled_log_line(line, &needle_list, &this.highlight_rules))
                                .into_any_element(),
                        );
                    }
                    out
                }),
            )
            .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(&self.docker.logs_scroll)
            .flex_1()
            .w_full()
            .h_full()
            .bg(bg_primary())
            .into_any_element()
        };

        let jump = (!pinned && line_count > 0).then(|| {
            div()
                .id("docker-logs-jump")
                .absolute()
                .right(spx(18.0))
                .bottom(spx(14.0))
                .px(spx(10.0))
                .py(spx(4.0))
                .rounded(spx(99.0))
                .bg(accent())
                .text_color(accent_text())
                .text_size(spx(11.0))
                .cursor_pointer()
                .shadow_md()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.docker.logs_pinned.set(true);
                    this.docker.logs_scroll.scroll_to_bottom();
                    cx.notify();
                }))
                .child(if unseen > 0 {
                    format!("↓ {unseen} 条新日志")
                } else {
                    "↓ 回到最新".to_owned()
                })
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(log_body)
                    .child(crate::ui::vertical_scrollbar(
                        "docker-logs-sb",
                        base_scroll.clone(),
                    ))
                    .child(crate::ui::horizontal_scrollbar(
                        "docker-logs-hsb",
                        base_scroll,
                    ))
                    .children(jump),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_terminal_tab(
        &self,
        idx: usize,
        container: &DockerContainerSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[idx];
        let running = container.state.eq_ignore_ascii_case("running");
        let shell = sess.docker_exec_shell;
        let sid_exec = sess.session_id.clone();
        let cid_exec = container.id.clone();

        if let Some(exec_pane) = &sess.docker_exec
            && exec_pane.container_id == container.id
        {
            let tid_close = exec_pane.terminal_id.clone();
            let ime_handle = self.focus_handle.clone();
            let ime_entity = cx.entity();
            let entity_weak = cx.entity().downgrade();
            let scroll_entity = entity_weak.clone();
            let (scroll_offset, max_scrollback, visible_rows) =
                exec_pane.terminal.scrollback_metrics();
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(spx(12.0))
                        .py(spx(6.0))
                        .flex_shrink_0()
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .text_size(spx(11.5))
                                .text_color(text_secondary())
                                .child(format!("已连接容器终端 ({})", shell.as_str())),
                        )
                        .child(
                            div()
                                .id("docker-exec-close")
                                .px(spx(8.0))
                                .py(px(2.0))
                                .rounded(spx(4.0))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(bg_hover()))
                                .cursor_pointer()
                                .text_size(spx(11.0))
                                .text_color(text_primary())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.stop_docker_exec(&tid_close);
                                    if let Some(sess) =
                                        this.sessions.iter_mut().find(|s| s.session_id == sid_exec)
                                    {
                                        sess.docker_exec = None;
                                    }
                                    cx.notify();
                                }))
                                .child("断开终端"),
                        ),
                )
                .child(
                    div()
                        .id(("docker-exec-pane", idx))
                        .relative()
                        .flex_1()
                        .size_full()
                        .min_h_0()
                        .overflow_hidden()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.blur_inputs(window, cx);
                                cx.notify();
                            }),
                        )
                        .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                            let Some(ex) = this
                                .sessions
                                .get_mut(idx)
                                .and_then(|s| s.docker_exec.as_mut())
                            else {
                                return;
                            };
                            let dy = match ev.delta {
                                gpui::ScrollDelta::Lines(pt) => pt.y,
                                gpui::ScrollDelta::Pixels(pt) => {
                                    f32::from(pt.y) / ex.terminal.line_height()
                                }
                            };
                            #[allow(clippy::cast_possible_truncation)]
                            let lines = (dy * 3.0).round() as isize;
                            if lines != 0 {
                                ex.terminal.scroll_lines(lines);
                                cx.notify();
                            }
                        }))
                        .child(exec_pane.terminal.render_lines())
                        .child(crate::ui::terminal_scrollbar(
                            format!("docker-exec-scroll-{idx}"),
                            scroll_offset,
                            max_scrollback,
                            visible_rows,
                            move |offset, _, cx| {
                                let _ = scroll_entity.update(cx, |this, cx| {
                                    if let Some(ex) = this
                                        .sessions
                                        .get_mut(idx)
                                        .and_then(|s| s.docker_exec.as_mut())
                                    {
                                        ex.terminal.set_scroll_offset(offset);
                                        cx.notify();
                                    }
                                });
                            },
                        ))
                        .child(
                            canvas(
                                move |bounds, window, cx| {
                                    let _ = entity_weak.update(cx, |this, cx| {
                                        if let Some(sess) = this.sessions.get_mut(idx)
                                            && let Some(ex) = &mut sess.docker_exec
                                        {
                                            let (cols, rows) =
                                                ex.terminal.layout_grid(bounds, window);
                                            if let Some((c, r)) =
                                                ex.terminal.resize_if_needed(cols, rows)
                                            {
                                                this.backend.resize_docker_exec(
                                                    ex.terminal_id.clone(),
                                                    c,
                                                    r,
                                                );
                                                cx.notify();
                                            }
                                        }
                                    });
                                },
                                move |bounds, (), window, cx| {
                                    if ime_handle.is_focused(window) {
                                        window.handle_input(
                                            &ime_handle,
                                            gpui::ElementInputHandler::new(
                                                bounds,
                                                ime_entity.clone(),
                                            ),
                                            cx,
                                        );
                                    }
                                },
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .into_any_element();
        }

        let shell_btn = |id: &'static str, s_kind: DockerExecShell, label: &'static str| {
            let active = shell == s_kind;
            div()
                .id(id)
                .px(spx(10.0))
                .py(spx(4.0))
                .rounded(spx(5.0))
                .cursor_pointer()
                .text_size(spx(12.0))
                .when(active, |d| {
                    d.bg(bg_active_pill())
                        .text_color(text_primary())
                        .border_1()
                        .border_color(accent())
                })
                .when(!active, |d| {
                    d.bg(bg_tertiary())
                        .text_color(text_secondary())
                        .border_1()
                        .border_color(border_subtle())
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.sessions.get_mut(idx) {
                        s.docker_exec_shell = s_kind;
                    }
                    cx.notify();
                }))
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(spx(12.0))
            .p(spx(24.0))
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(text_secondary())
                    .child(if running {
                        "选择 Shell 并连接容器交互终端"
                    } else {
                        "容器当前未运行，启动后可打开交互终端"
                    }),
            )
            .when(running, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(6.0))
                        .child(shell_btn("docker-shell-sh", DockerExecShell::Sh, "sh"))
                        .child(shell_btn(
                            "docker-shell-bash",
                            DockerExecShell::Bash,
                            "bash",
                        )),
                )
                .child(
                    div()
                        .id("docker-exec-connect")
                        .px(spx(16.0))
                        .py(spx(6.0))
                        .rounded(spx(6.0))
                        .bg(accent())
                        .text_size(spx(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent_text())
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.backend.start_docker_exec(
                                sid_exec.clone(),
                                cid_exec.clone(),
                                shell,
                            );
                            cx.notify();
                        }))
                        .child("连接容器终端"),
                )
            })
            .into_any_element()
    }

    fn render_docker_inspect_tab(
        &self,
        idx: usize,
        container: &DockerContainerSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[idx];
        let raw_json = sess
            .docker_inspect
            .as_ref()
            .map(|r| r.inspect_json.clone())
            .unwrap_or_default();
        let copy_json = raw_json.clone();
        let sid_re = sess.session_id.clone();
        let cid_re = container.id.clone();

        let toolbar = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(spx(6.0))
            .px(spx(12.0))
            .py(spx(6.0))
            .flex_shrink_0()
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("docker-inspect-refresh")
                    .px(spx(8.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) =
                            this.sessions.iter_mut().find(|s| s.session_id == sid_re)
                        {
                            sess.docker_inspect_loading = true;
                        }
                        this.backend
                            .inspect_docker_container(sid_re.clone(), cid_re.clone());
                        cx.notify();
                    }))
                    .child("刷新"),
            )
            .child(
                div()
                    .id("docker-inspect-copy")
                    .px(spx(8.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_json.clone()));
                        "已复制 Inspect JSON".clone_into(&mut this.status_line);
                        cx.notify();
                    }))
                    .child("复制 JSON"),
            );

        let body = div()
            .id("docker-inspect-scroll")
            .track_scroll(&self.docker.inspect_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(spx(12.0))
            .bg(bg_primary())
            .font_family(metrics::mono_font())
            .text_size(spx(11.0))
            .text_color(text_primary())
            .overflow_y_scroll()
            .child(if sess.docker_inspect_loading {
                "正在加载 Inspect JSON…".to_owned()
            } else if let Some(err) = &sess.docker_inspect_error {
                format!("加载失败：{err}")
            } else if raw_json.is_empty() {
                "暂无 Inspect 数据".to_owned()
            } else {
                raw_json
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(crate::ui::vertical_scrollbar(
                        "docker-inspect-sb",
                        self.docker.inspect_scroll.clone(),
                    )),
            )
    }
}

fn docker_state_label(state: &str) -> &'static str {
    match state.to_ascii_lowercase().as_str() {
        "running" => "运行中",
        "exited" | "dead" => "已停止",
        "created" => "已创建",
        "paused" => "已暂停",
        "restarting" => "重启中",
        "removing" => "移除中",
        _ => "未知",
    }
}

fn docker_state_color(state: &str) -> gpui::Rgba {
    match state.to_ascii_lowercase().as_str() {
        "running" => success(),
        "paused" | "restarting" => warning(),
        "dead" => danger(),
        _ => text_secondary(),
    }
}

fn format_docker_ports(ports: &[DockerContainerPort]) -> String {
    let mut labels: Vec<String> = Vec::with_capacity(ports.len());
    for p in ports {
        let entry = match p.public_port {
            Some(pub_p) => format!("{pub_p}:{}", p.private_port),
            None => format!("{}/{}", p.private_port, p.kind),
        };
        if !labels.contains(&entry) {
            labels.push(entry);
        }
    }
    labels.join(", ")
}

fn matches_docker_filter(
    c: &DockerContainerSummary,
    filter: DockerStateFilter,
    query: &str,
) -> bool {
    let state = c.state.to_ascii_lowercase();
    let state_ok = match filter {
        DockerStateFilter::All => true,
        DockerStateFilter::Running => state == "running",
        DockerStateFilter::Stopped => matches!(state.as_str(), "exited" | "created" | "dead"),
    };
    if !state_ok {
        return false;
    }
    if query.is_empty() {
        return true;
    }
    let q = query.to_ascii_lowercase();
    c.display_name.to_ascii_lowercase().contains(&q)
        || c.image.to_ascii_lowercase().contains(&q)
        || c.id.to_ascii_lowercase().contains(&q)
}

fn render_metric_bar(label: &str, ratio: f32, color: gpui::Rgba) -> impl IntoElement {
    let pct = (ratio.clamp(0.0, 1.0) * 100.0).round();
    div()
        .flex()
        .flex_col()
        .gap(spx(4.0))
        .child(
            div()
                .text_size(spx(metrics::CAPTION))
                .text_color(text_primary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .w_full()
                .h(spx(6.0))
                .rounded(spx(3.0))
                .bg(bg_tertiary())
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(pct / 100.0))
                        .rounded(spx(3.0))
                        .bg(color),
                ),
        )
}

/// A log line styled with the terminal keyword-highlight rules (Settings > Terminal)
/// and the search matches of the logs filter on top.
fn styled_log_line(
    line: &str,
    needle: &str,
    rules: &crate::terminal_highlight::HighlightRules,
) -> gpui::AnyElement {
    let keyword = rules.spans(line);
    let hits: Vec<std::ops::Range<usize>> = if needle.is_empty() {
        Vec::new()
    } else {
        line.to_ascii_lowercase()
            .match_indices(needle)
            .map(|(i, m)| i..i + m.len())
            .collect()
    };
    if keyword.is_empty() && hits.is_empty() {
        return line.to_owned().into_any_element();
    }
    // Split at every span edge so keyword colors and search backgrounds can combine.
    let mut edges: Vec<usize> = keyword
        .iter()
        .flat_map(|s| [s.range.start, s.range.end])
        .chain(hits.iter().flat_map(|r| [r.start, r.end]))
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let hit_bg = Hsla::from(accent()).alpha(0.35);
    let mut runs = Vec::new();
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end || !line.is_char_boundary(start) || !line.is_char_boundary(end) {
            continue;
        }
        let kw = keyword
            .iter()
            .find(|s| s.range.start <= start && end <= s.range.end);
        let hit = hits.iter().any(|r| r.start <= start && end <= r.end);
        if kw.is_none() && !hit {
            continue;
        }
        let mut style = gpui::HighlightStyle::default();
        if let Some(s) = kw {
            let c = crate::terminal_highlight::color_hsla(s.color);
            if s.background {
                style.background_color = Some(c);
                style.color = Some(crate::theme::bg_primary().into());
            } else {
                style.color = Some(c);
            }
            if s.bold {
                style.font_weight = Some(FontWeight::BOLD);
            }
        }
        if hit {
            style.background_color = Some(hit_bg);
        }
        runs.push((start..end, style));
    }
    gpui::StyledText::new(line.to_owned())
        .with_highlights(runs)
        .into_any_element()
}
#[cfg(test)]
mod tests {
    use super::{DockerStateFilter, format_docker_ports, matches_docker_filter};
    use lc_docker::{DockerContainerPort, DockerContainerSummary};

    fn sample_container(id: &str, name: &str, image: &str, state: &str) -> DockerContainerSummary {
        DockerContainerSummary {
            id: id.to_owned(),
            names: vec![format!("/{name}")],
            display_name: name.to_owned(),
            image: image.to_owned(),
            image_id: String::new(),
            command: String::new(),
            created: 0,
            state: state.to_owned(),
            status: state.to_owned(),
            ports: Vec::new(),
            mounts: Vec::new(),
        }
    }

    #[test]
    fn filters_docker_containers_by_state_and_query() {
        let running = sample_container("abc123", "web-nginx", "nginx:1.27", "running");
        let exited = sample_container("def456", "old-redis", "redis:7", "exited");
        assert!(matches_docker_filter(&running, DockerStateFilter::All, ""));
        assert!(matches_docker_filter(
            &running,
            DockerStateFilter::Running,
            "nginx"
        ));
        assert!(!matches_docker_filter(
            &exited,
            DockerStateFilter::Running,
            ""
        ));
        assert!(matches_docker_filter(
            &exited,
            DockerStateFilter::Stopped,
            "def"
        ));
    }

    #[test]
    fn formats_docker_port_summaries_deduplicated() {
        let ports = vec![
            DockerContainerPort {
                ip: "0.0.0.0".to_owned(),
                private_port: 80,
                public_port: Some(8080),
                kind: "tcp".to_owned(),
            },
            DockerContainerPort {
                ip: "::".to_owned(),
                private_port: 80,
                public_port: Some(8080),
                kind: "tcp".to_owned(),
            },
            DockerContainerPort {
                ip: String::new(),
                private_port: 443,
                public_port: None,
                kind: "tcp".to_owned(),
            },
        ];
        assert_eq!(format_docker_ports(&ports), "8080:80, 443/tcp");
    }
}
