//! Status-bar control and SSH-host panel for application MCP bridges.

use gpui::{
    AnyElement, ClipboardItem, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, rgb, svg,
};

use super::bridge::{BridgeInfo, BridgePhase};
use crate::app::{
    AppView,
    ui::{self, ButtonKind},
};

const CLAUDE_COMMAND: &str =
    "claude mcp add --transport stdio rustgrid -- ~/.rustgrid_server/rustgrid-mcp mcp";
const CODEX_COMMAND: &str = "codex mcp add rustgrid -- ~/.rustgrid_server/rustgrid-mcp mcp";

impl AppView {
    pub(in crate::app) fn render_mcp_status(&self, cx: &mut gpui::Context<'_, Self>) -> AnyElement {
        if !self
            .connections
            .iter()
            .any(|node| node.profile.settings.allow_ai_agents)
        {
            return div().into_any_element();
        }
        let theme = self.theme;
        let count = self.mcp.count();
        let infos = self.mcp.bridge_infos();
        let phase = if infos.iter().any(|info| info.phase == BridgePhase::Ready) {
            t!("mcp.state.ready").to_string()
        } else if infos
            .iter()
            .any(|info| info.phase == BridgePhase::Connecting)
        {
            t!("mcp.state.connecting").to_string()
        } else if infos.iter().any(|info| info.phase == BridgePhase::Failed) {
            t!("mcp.state.failed").to_string()
        } else {
            t!("mcp.state.off").to_string()
        };
        div()
            .id("mcp-status-button")
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(22.0))
            .px_2()
            .rounded(px(4.0))
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(rgb(theme.text_muted))
            .hover(move |style| {
                style
                    .bg(rgb(theme.tree_hover_bg))
                    .text_color(rgb(theme.text))
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.mcp.bridges.panel_open = !this.mcp.bridges.panel_open;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/bot.svg")
                    .w(px(13.0))
                    .h(px(13.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .child(format!("{}: {count} · {phase}", t!("mcp.status.label")))
            .into_any_element()
    }

    /// The open panel over the whole window: a click anywhere else closes it.
    pub(in crate::app) fn render_mcp_layer(
        &self,
        cx: &mut gpui::Context<'_, Self>,
    ) -> Option<AnyElement> {
        self.mcp.bridges.panel_open.then(|| {
            let infos = self.mcp.bridge_infos();
            let enabled_ssh = self.connections.iter().any(|node| {
                node.profile.settings.allow_ai_agents && node.profile.settings.remote.enabled
            });
            div()
                .id("mcp-status-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.mcp.bridges.panel_open = false;
                    cx.notify();
                }))
                .child(self.render_mcp_panel(&infos, enabled_ssh, cx))
                .into_any_element()
        })
    }

    fn render_mcp_panel(
        &self,
        infos: &[BridgeInfo],
        enabled_ssh: bool,
        cx: &mut gpui::Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let mut panel = ui::popup_panel(theme)
            .absolute()
            .right(px(30.0))
            .bottom(px(28.0))
            .w(px(430.0))
            .max_h(px(520.0))
            .p_3()
            .gap_2()
            .rounded(px(6.0))
            .id("mcp-status-panel")
            .overflow_y_scroll()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.text))
                    .child(t!("mcp.panel.title").to_string()),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("mcp.panel.provider_notice").to_string()),
            );
        if !enabled_ssh {
            panel = panel.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("mcp.panel.ssh_only").to_string()),
            );
        } else if infos.is_empty() {
            panel = panel.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("mcp.state.off").to_string()),
            );
        }
        for info in infos {
            panel = panel.child(self.render_bridge_row(info, cx));
        }
        panel = panel.child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(rgb(theme.border))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.text))
                .child(t!("mcp.panel.commands").to_string()),
        );
        for (name, command) in [("claude", CLAUDE_COMMAND), ("codex", CODEX_COMMAND)] {
            let copy = command.to_owned();
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(10.5))
                            .text_color(rgb(theme.text_muted))
                            .child(command.to_owned()),
                    )
                    .child(ui::button(
                        format!("mcp-copy-{name}"),
                        t!("mcp.panel.copy").to_string(),
                        ButtonKind::Normal,
                        theme,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        },
                    )),
            );
        }
        panel
    }

    fn render_bridge_row(
        &self,
        info: &BridgeInfo,
        cx: &mut gpui::Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let label = info.key.label();
        let phase = match info.phase {
            BridgePhase::Off => t!("mcp.state.off").to_string(),
            BridgePhase::Connecting => t!("mcp.state.connecting").to_string(),
            BridgePhase::Ready => t!("mcp.state.ready").to_string(),
            BridgePhase::Failed => t!("mcp.state.failed").to_string(),
        };
        let error = info.error.clone();
        let key = info.key.clone();
        let retry_key = key.clone();
        let runtime = self.runtime.clone();
        let retry = info.phase == BridgePhase::Failed || info.phase == BridgePhase::Off;
        let weak = cx.weak_entity();
        let mut row = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded(px(5.0))
            .border_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text))
                            .child(format!("{label} · {phase}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("mcp.panel.agents", count = info.agents).to_string()),
                    ),
            );
        if let Some(error) = error {
            row = row.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.danger))
                    .child(error),
            );
        }
        let disconnect_weak = weak.clone();
        let controls = div().flex().items_center().gap_2();
        let controls = if retry {
            controls.child(ui::button(
                format!("mcp-retry-{}", label),
                t!("mcp.panel.retry").to_string(),
                ButtonKind::Normal,
                theme,
                move |_, _, cx| {
                    let _ = disconnect_weak.update(cx, |app, cx| {
                        app.mcp.retry_bridge(&retry_key, &runtime);
                        cx.notify();
                    });
                },
            ))
        } else {
            controls
        };
        let controls = if info.phase == BridgePhase::Ready || info.phase == BridgePhase::Connecting
        {
            controls.child(ui::button(
                format!("mcp-disconnect-{}", label),
                t!("mcp.panel.disconnect_agents").to_string(),
                ButtonKind::Normal,
                theme,
                move |_, _, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.mcp.disconnect_bridge(&key);
                        cx.notify();
                    });
                },
            ))
        } else {
            controls
        };
        row.child(controls)
    }
}
