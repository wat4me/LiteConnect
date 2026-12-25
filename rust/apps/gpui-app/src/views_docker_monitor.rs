use crate::app::{LiteConnectGpuiApp, fmt_bytes};
use crate::theme::{
    accent, bg_active_pill, bg_panel, bg_secondary, bg_tertiary, border_subtle, danger, icon_muted,
    success, text_primary, text_secondary, warning,
};
use gpui::{Context, canvas, div, prelude::*, px, svg};
use lc_docker::{DockerAvailability, DockerContainerAction, DockerExecShell};

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_monitor_drawer(&self, connection_id: &str) -> impl IntoElement {
        let mut root = div().flex().flex_col().size_full().gap(px(8.0)).child(
            div()
                .pb(px(6.0))
                .border_b_1()
                .border_color(border_subtle())
                .text_size(px(12.5))
                .text_color(text_primary())
                .child("服务器监控"),
        );

        let Some(data) = self.monitors.get(connection_id) else {
            return root.child(
                div()
                    .text_size(px(12.0))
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
            .gap(px(8.0))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child(data.hostname.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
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
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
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
                    .pt(px(4.0))
                    .text_size(px(11.5))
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
                .pt(px(4.0))
                .text_size(px(11.5))
                .text_color(text_secondary())
                .child("Top 进程"),
        );
        for p in &data.processes {
            body = body.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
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

        // If an interactive container terminal is active, render it full-pane with a return header.
        if let Some(exec_pane) = &sess.docker_exec {
            let tid_close = exec_pane.terminal_id.clone();
            let cname = exec_pane.container_name.clone();
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .child(format!("容器终端 · {cname}")),
                        )
                        .child(
                            div()
                                .id("docker-exec-close")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(bg_active_pill()))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(text_primary())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.stop_docker_exec(&tid_close);
                                    this.sessions[idx].docker_exec = None;
                                    cx.notify();
                                }))
                                .child("返回容器列表"),
                        ),
                )
                .child({
                    let entity_weak = cx.entity().downgrade();
                    let last_px = self.last_term_px;
                    div()
                        .relative()
                        .flex_1()
                        .size_full()
                        .overflow_hidden()
                        .child(exec_pane.terminal.render_lines())
                        .child(
                            canvas(
                                move |bounds, _window, cx| {
                                    let w = f32::from(bounds.size.width);
                                    let h = f32::from(bounds.size.height);
                                    if (w - last_px.0).abs() > 8.0 || (h - last_px.1).abs() > 14.0 {
                                        let _ = entity_weak.update(cx, |this, cx| {
                                            this.last_term_px = (w, h);
                                            if let Some(sess) = this.sessions.get_mut(idx)
                                                && let Some(ex) = &mut sess.docker_exec
                                            {
                                                let (cw, ch) = ex.terminal.cell_metrics();
                                                #[allow(
                                                    clippy::cast_possible_truncation,
                                                    clippy::cast_sign_loss
                                                )]
                                                let cols =
                                                    (((w - 24.0).max(160.0)) / cw).floor() as u16;
                                                #[allow(
                                                    clippy::cast_possible_truncation,
                                                    clippy::cast_sign_loss
                                                )]
                                                let rows =
                                                    (((h - 16.0).max(100.0)) / ch).floor() as u16;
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
                                    }
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                });
        }

        // If a live container log stream is active, render the log viewer with stop/back header.
        if let Some(log_pane) = &sess.docker_logs {
            let sid_stop = log_pane.stream_id.clone();
            let cname = log_pane.container_name.clone();
            let mut log_scroll = div()
                .id("docker-logs-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .p(px(12.0))
                .gap(px(2.0))
                .bg(bg_secondary())
                .font_family("Cascadia Mono")
                .text_size(px(12.0))
                .text_color(text_primary())
                .overflow_y_scroll();
            for line in &log_pane.lines {
                log_scroll = log_scroll.child(div().whitespace_nowrap().child(line.clone()));
            }
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .child(format!("实时日志 · {cname} ({} 行)", log_pane.lines.len())),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("docker-logs-clear")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(bg_tertiary())
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(text_secondary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(p) = &mut this.sessions[idx].docker_logs {
                                                p.lines.clear();
                                            }
                                            cx.notify();
                                        }))
                                        .child("清空"),
                                )
                                .child(
                                    div()
                                        .id("docker-logs-close")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.stop_docker_logs(&sid_stop);
                                            this.sessions[idx].docker_logs = None;
                                            cx.notify();
                                        }))
                                        .child("返回容器列表"),
                                ),
                        ),
                )
                .child(log_scroll);
        }

        let status_label = match &sess.docker_avail {
            Some(DockerAvailability::Available {
                engine_version,
                api_version,
            }) => format!("Engine {engine_version} · API {api_version}"),
            Some(DockerAvailability::NotInstalled) => "远端未检测到 Docker".to_owned(),
            Some(DockerAvailability::PermissionDenied { .. }) => {
                "当前用户无权访问 Docker Socket".to_owned()
            }
            Some(DockerAvailability::DaemonUnavailable { message }) => message.clone(),
            Some(_) => "Docker 暂不可用".to_owned(),
            None => "正在检测远端 Docker Engine…".to_owned(),
        };

        let mut list = div()
            .id("docker-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(7.0))
            .overflow_y_scroll();

        for (i, c) in sess.docker_containers.iter().enumerate() {
            let running = c.state == "running";
            let sid_act = sess.session_id.clone();
            let cid_act = c.id.clone();
            let sid_restart = sess.session_id.clone();
            let cid_restart = c.id.clone();
            let sid_logs = sess.session_id.clone();
            let cid_logs = c.id.clone();
            let cname_logs = c.display_name.clone();
            let sid_exec = sess.session_id.clone();
            let cid_exec = c.id.clone();
            let cname_exec = c.display_name.clone();

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().size(px(8.0)).rounded_full().bg(if running {
                                success()
                            } else {
                                text_secondary()
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .child(c.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(text_secondary())
                                            .child(format!("{} · {}", c.image, c.status)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(("docker-logs", i))
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.backend.start_docker_logs(
                                            sid_logs.clone(),
                                            cid_logs.clone(),
                                            cname_logs.clone(),
                                        );
                                        cx.notify();
                                    }))
                                    .child("日志"),
                            )
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .id(("docker-exec", i))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(accent())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.start_docker_exec(
                                                sid_exec.clone(),
                                                cid_exec.clone(),
                                                cname_exec.clone(),
                                                DockerExecShell::Sh,
                                            );
                                            cx.notify();
                                        }))
                                        .child("终端"),
                                )
                            })
                            .child(
                                div()
                                    .id(("docker-toggle", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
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
                                    .child(
                                        svg()
                                            .path(if running {
                                                "icons/stop.svg"
                                            } else {
                                                "icons/play.svg"
                                            })
                                            .size(px(13.0))
                                            .text_color(if running { danger() } else { success() }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("docker-restart", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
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
                                            .size(px(13.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .p(px(16.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("docker-refresh-all")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.backend.load_docker(sid_refresh.clone());
                                cx.notify();
                            }))
                            .child("刷新"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(success())
                            .child(status_label),
                    ),
            )
            .child(list)
    }
}

fn render_metric_bar(label: &str, ratio: f32, color: gpui::Rgba) -> impl IntoElement {
    let pct = (ratio.clamp(0.0, 1.0) * 100.0).round();
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(text_primary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .w_full()
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(bg_tertiary())
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(pct / 100.0))
                        .rounded(px(3.0))
                        .bg(color),
                ),
        )
}
