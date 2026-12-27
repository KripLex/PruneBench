//! Presentation options shared by the two application lists. Filters never change approval scope.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Choice {
    #[default]
    All,
    Suggested,
    Keep,
    Disabled,
    Restricted,
    Allowed,
}

impl Choice {
    pub fn matches(self, category: Self) -> bool {
        self == Self::All
            || self == category
            || (self == Self::Allowed && matches!(category, Self::Keep | Self::Suggested))
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Options {
    pub compact: bool,
    pub by_package: bool,
    pub choice: Choice,
}

impl Options {
    pub fn height(self, smart: bool) -> Rems {
        rems(match (smart, self.compact) {
            (true, false) => 4.75,
            (_, true) => 3.125,
            _ => 3.875,
        })
    }

    pub fn heading<T: 'static>(
        self,
        busy: bool,
        cx: &Context<T>,
        set: fn(&mut T, Self, &mut Context<T>),
    ) -> Div {
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .pr_3()
            .child(div().flex_1().truncate().child("应用 / 包名"))
            .child(
                workspace::tab("package-sort", "按包名", self.by_package, cx)
                    .disabled(busy)
                    .tooltip(if self.by_package {
                        "恢复默认顺序"
                    } else {
                        "按包名升序排列，确认清单使用相同顺序"
                    })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        set(
                            view,
                            Self {
                                by_package: !self.by_package,
                                ..self
                            },
                            cx,
                        )
                    })),
            )
            .child(
                workspace::tab("compact", "紧凑", self.compact, cx)
                    .disabled(busy)
                    .tooltip(if self.compact {
                        "恢复标准行距"
                    } else {
                        "缩小行距，保留名称和包名"
                    })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        set(
                            view,
                            Self {
                                compact: !self.compact,
                                ..self
                            },
                            cx,
                        )
                    })),
            )
    }

    pub fn filters<T: 'static>(
        self,
        items: &[(Choice, &'static str, usize)],
        busy: bool,
        cx: &Context<T>,
        set: fn(&mut T, Self, &mut Context<T>),
    ) -> Div {
        h_flex()
            .gap_1()
            .flex_wrap()
            .children(items.iter().map(|&(choice, label, count)| {
                workspace::tab(
                    ("decision", choice as usize),
                    format!("{label}  {count}"),
                    self.choice == choice,
                    cx,
                )
                .disabled(busy)
                .on_click(cx.listener(move |view, _, _, cx| set(view, Self { choice, ..self }, cx)))
            }))
    }
}

pub(super) fn scenes<T: 'static>(
    scene: usize,
    busy: bool,
    cx: &Context<T>,
    set: fn(&mut T, usize, &mut Context<T>),
) -> Div {
    h_flex()
        .gap_1()
        .flex_wrap()
        .child(
            div()
                .pr_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("使用场景"),
        )
        .children(analysis::SCENES.iter().enumerate().map(|(i, &name)| {
            workspace::tab(("scene", i), name, i == scene, cx)
                .disabled(busy)
                .tooltip("切换场景时重新评估并清空勾选")
                .on_click(cx.listener(move |view, _, _, cx| {
                    if i != scene {
                        set(view, i, cx)
                    }
                }))
        }))
}

pub(super) fn package_copy(id: &str) -> Button {
    let package = id.to_owned();
    Button::new(SharedString::from(format!("copy-{id}")))
        .small()
        .ghost()
        .icon(IconName::Copy)
        .accessibility_label(format!("复制包名 {id}"))
        .tooltip(format!("复制包名  {id}"))
        .on_click(move |_, w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(package.clone()));
            w.push_notification(
                gpui_kit::component::notification::Notification::success("已复制包名"),
                cx,
            );
        })
}

pub(super) fn row(checked: bool, height: Rems, cx: &App) -> Div {
    let t = cx.theme();
    let hover = if checked {
        t.info.opacity(0.16)
    } else {
        t.muted
    };
    h_flex()
        .w_full()
        .h(height)
        .px_5()
        .border_b_1()
        .border_color(t.border)
        .when(checked, |r| r.bg(t.info.opacity(0.09)))
        .hover(move |r| r.bg(hover))
}

pub(super) fn identity(name: &str, package: &str, extra: Option<String>, cx: &App) -> Div {
    let secondary = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_owned()),
        )
        .child(
            div()
                .truncate()
                .text_size(rems(0.8125))
                .text_color(secondary)
                .child(package.to_owned()),
        )
        .when_some(extra, |v, text| {
            v.child(div().truncate().text_size(rems(0.8125)).child(text))
        })
}

pub(super) fn link(serial: &str) -> &'static str {
    if serial.starts_with("emulator-") {
        "模拟器"
    } else if serial.contains(':') || serial.contains("._adb-tls-connect.") {
        "无线"
    } else {
        "USB"
    }
}
pub(super) fn short_id(serial: &str) -> String {
    if serial.chars().count() <= 11 {
        return serial.to_owned();
    }
    let tail = serial
        .chars()
        .skip(serial.chars().count() - 6)
        .collect::<String>();
    format!("{}…{tail}", serial.chars().take(4).collect::<String>())
}

pub(super) fn device_info(
    w: &mut Window,
    cx: &mut App,
    model: String,
    serial: String,
    fields: Vec<(&'static str, String)>,
) {
    w.open_dialog(cx, move |dialog, w, cx| {
        let muted = cx.theme().muted_foreground;
        let body = v_flex()
            .w_full()
            .text_sm()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(gpui_kit::assets::IconName::Smartphone)
                            .text_color(workspace::accent(cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(model.clone()),
                    )
                    .child(panels::copy("copy-device", "复制标识", serial.clone())),
            )
            .child(
                v_flex().children(
                    std::iter::once(("设备标识", &serial))
                        .chain(fields.iter().map(|(k, v)| (*k, v)))
                        .map(|(key, value)| {
                            h_flex()
                                .w_full()
                                .items_start()
                                .py_2()
                                .gap_3()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .child(div().w_20().text_color(muted).child(key))
                                .child(div().flex_1().min_w_0().child(value.clone()))
                        }),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("设备信息来自最近一次读取。更换设备或用户后请刷新。"),
            );
        use gpui_kit::component::scroll::ScrollableElement;
        dialog
            .centered()
            .title("设备信息")
            .width(w.rem_size() * 34.)
            .child(
                div()
                    .max_h(panels::list_height(w, 9., 29.))
                    .pr_2()
                    .child(body)
                    .overflow_y_scrollbar()
                    .id("device-details"),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::{Choice::*, link, short_id};
    #[test]
    fn permissions_and_recommendations_are_distinct() {
        assert!(Allowed.matches(Suggested) && Allowed.matches(Keep));
        assert!(!Allowed.matches(Restricted) && !Suggested.matches(Keep));
        assert!(All.matches(Disabled) && !Keep.matches(Disabled));
    }
    #[test]
    fn recognizable_connections_and_serial_suffix() {
        assert_eq!(link("192.168.1.1:18001"), "无线");
        assert_eq!(link("adb-test._adb-tls-connect._tcp"), "无线");
        assert_eq!(link("emulator-5554"), "模拟器");
        assert_eq!(link("TEST01"), "USB");
        assert_eq!(short_id("1234567890123456789"), "1234…456789");
    }
}
