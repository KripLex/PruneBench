//! Shared layout for read-only inspectors and the contents of review dialogs.
use super::*;
use gpui_kit::component::scroll::ScrollableElement;

pub(super) fn list_height(w: &Window, reserved: f32, maximum: f32) -> Pixels {
    let rem = w.rem_size();
    (w.viewport_size().height - rem * reserved).clamp(rem * 7., rem * maximum)
}

pub(super) fn context(device: &str, snapshot: &str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .gap_1()
        .text_sm()
        .text_color(cx.theme().foreground)
        .child(
            h_flex()
                .gap_2()
                .child(
                    Icon::new(gpui_kit::assets::IconName::Smartphone)
                        .small()
                        .text_color(muted),
                )
                .child(div().flex_1().min_w_0().child(device.to_owned())),
        )
        .child(
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(Icon::new(gpui_kit::assets::IconName::Database).small())
                .child(div().flex_1().min_w_0().child(snapshot.to_owned())),
        )
}

pub(super) fn copy(id: &'static str, label: &'static str, text: String) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(IconName::Copy)
        .label(label)
        .tooltip(text.clone())
        .on_click(move |_, w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            w.push_notification(
                gpui_kit::component::notification::Notification::success(format!("已{label}")),
                cx,
            );
        })
}

pub(super) fn heading(cx: &App) -> Div {
    h_flex()
        .px_3()
        .h_8()
        .gap_3()
        .flex_shrink_0()
        .bg(cx.theme().muted)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
}

pub(super) fn row(cx: &App) -> Div {
    h_flex()
        .px_3()
        .py_2()
        .gap_3()
        .flex_shrink_0()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_sm()
        .text_color(cx.theme().foreground)
}

pub(super) fn app(name: &str, package: &str, cx: &App) -> Div {
    let named = !name.is_empty() && name != package;
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .when(named, |v| {
            v.child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
        })
        .child(
            div()
                .text_xs()
                .when(named, |v| v.text_color(cx.theme().muted_foreground))
                .child(package.to_owned()),
        )
}

pub(super) fn empty(message: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_h_24()
        .items_center()
        .justify_center()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(IconName::Inbox).large())
        .child(message.into())
}

pub(super) struct Detail {
    pub name: String,
    pub package: String,
    pub meta: String,
    pub risk: Risk,
    pub scene: &'static str,
    pub decision: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

impl Detail {
    pub fn open(
        self,
        window: &mut Window,
        cx: &mut App,
        selection: Option<bool>,
        toggle: impl Fn(&mut App) + 'static,
    ) {
        let toggle = std::rc::Rc::new(toggle);
        window.open_dialog(cx, move |dialog, w, cx| {
            let toggle = toggle.clone();
            let muted = cx.theme().muted_foreground;
            let risk = if self.risk == Risk::Unknown {
                "待核实"
            } else {
                self.risk.text()
            };
            let title = if self.name.is_empty() || self.name == self.package {
                "应用详情".to_owned()
            } else {
                self.name.clone()
            };
            let scene = format!("{}场景", self.scene);
            let decision = self
                .decision
                .strip_prefix(&scene)
                .or_else(|| self.decision.strip_prefix("当前场景"))
                .unwrap_or(self.decision);
            let fields = v_flex()
                .w_full()
                .gap_3()
                .text_sm()
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .text_xs()
                                .text_color(muted)
                                .child(self.package.clone())
                                .child(self.meta.clone()),
                        )
                        .child(copy("copy-package", "复制包名", self.package.clone())),
                )
                .child(
                    h_flex()
                        .px_3()
                        .py_3()
                        .gap_3()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().muted)
                        .child(
                            h_flex()
                                .gap_1()
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(workspace::risk_color(self.risk, cx))
                                .child(
                                    Icon::new(if matches!(self.risk, Risk::High | Risk::Medium) {
                                        IconName::CircleAlert
                                    } else {
                                        IconName::Info
                                    })
                                    .small(),
                                )
                                .child(risk),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(format!("{scene} · {decision}")),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .children(self.fields.iter().map(|(key, value)| {
                            h_flex()
                                .items_start()
                                .py_2()
                                .gap_4()
                                .when(*key == "设备采样", |v| {
                                    v.mt_2().pt_3().border_t_1().border_color(cx.theme().border)
                                })
                                .child(div().w_20().flex_shrink_0().text_color(muted).child(*key))
                                .child(div().flex_1().min_w_0().child(value.clone()))
                        })),
                );
            dialog
                .centered()
                .width(w.rem_size() * 40.)
                .title(title)
                .child(
                    div()
                        .max_h(list_height(w, 13., 29.))
                        .pr_2()
                        .child(fields)
                        .overflow_y_scrollbar()
                        .id("detail-fields"),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("close-detail")
                                .outline()
                                .label("关闭")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .when_some(selection, |bar, checked| {
                            bar.child(
                                Button::new("toggle-detail")
                                    .primary()
                                    .label(if checked {
                                        "移出选择"
                                    } else {
                                        "加入选择"
                                    })
                                    .tooltip("只更改本页勾选，不修改设备")
                                    .on_click(move |_, w, cx| {
                                        toggle(cx);
                                        w.close_dialog(cx);
                                    }),
                            )
                        }),
                )
        });
    }
}
