//! Shared desktop layout. The two views own their selections and device commands.
use super::*;
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::Colorize;

actions!(workspace, [FindApp]);

pub(super) fn accent(cx: &App) -> Hsla {
    let info = cx.theme().info;
    if cx.theme().is_dark() {
        info.lighten(0.25)
    } else {
        info.darken(0.38)
    }
}

pub(super) fn risk_color(risk: Risk, cx: &App) -> Hsla {
    let t = cx.theme();
    let color = match risk {
        Risk::Low => t.success,
        Risk::Optional => return accent(cx),
        Risk::Medium => t.warning,
        Risk::High => t.danger,
        Risk::Unknown => return t.muted_foreground,
    };
    if t.is_dark() {
        color.lighten(0.18)
    } else {
        color.darken(0.3)
    }
}

pub(super) fn shell<T: 'static>(
    focus: &FocusHandle,
    search: Option<&Entity<InputState>>,
    cx: &Context<T>,
) -> Div {
    let search = search.cloned();
    h_flex()
        .items_stretch()
        .size_full()
        .text_sm()
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
        .track_focus(focus)
        .key_context("Workspace")
        .on_action(move |_: &FindApp, w, cx| {
            if let Some(input) = &search {
                input.update(cx, |s, cx| s.focus(w, cx));
            }
        })
}

pub(super) fn sidebar(hdc: bool, switch: Button, cx: &App) -> Div {
    let t = cx.theme();
    let current = Button::new("active-platform")
        .ghost()
        .flex_1()
        .aria_selected(true)
        .bg(t.background)
        .text_color(accent(cx))
        .label(if hdc { "HarmonyOS" } else { "Android" });
    let switch = switch
        .ghost()
        .flex_1()
        .label(if hdc { "Android" } else { "HarmonyOS" });
    let (android, harmony) = if hdc {
        (switch, current)
    } else {
        (current, switch)
    };
    v_flex()
        .w(rems(14.5))
        .flex_shrink_0()
        .h_full()
        .bg(t.sidebar)
        .border_r_1()
        .border_color(t.border)
        .child(
            h_flex()
                .h_16()
                .px_5()
                .gap_3()
                .flex_shrink_0()
                .child(
                    h_flex()
                        .justify_center()
                        .size_8()
                        .rounded(t.radius)
                        .bg(accent(cx))
                        .text_color(t.background)
                        .child(Icon::new(IconName::SquareTerminal).large()),
                )
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .child("DroidDesk"),
                ),
        )
        .child(
            h_flex()
                .mx_3()
                .p_1()
                .gap_1()
                .flex_shrink_0()
                .rounded(t.radius)
                .bg(t.border.opacity(0.62))
                .child(android)
                .child(harmony),
        )
}

pub(super) fn devices(protocol: &'static str, empty: bool, busy: bool, cx: &App) -> Stateful<Div> {
    v_flex()
        .id("connected-devices")
        .mx_3()
        .mt_2()
        .mb_2()
        .max_h(rems(9.5))
        .flex_shrink_0()
        .overflow_y_scroll()
        .when(empty, |v| {
            v.child(
                h_flex()
                    .px_2()
                    .h_12()
                    .gap_2()
                    .text_color(cx.theme().muted_foreground)
                    .child(Icon::new(Glyph::Smartphone).small())
                    .child(if busy {
                        format!("{protocol} 检测中…")
                    } else {
                        format!("{protocol} 未连接")
                    }),
            )
        })
}

pub(super) fn device(
    id: &str,
    name: &str,
    detail: String,
    selected: bool,
    online: bool,
    cx: &App,
) -> Button {
    Button::new(SharedString::from(format!("target-{id}")))
        .ghost()
        .w_full()
        .h(rems(4.625))
        .flex_shrink_0()
        .aria_selected(selected)
        .accessibility_label(format!("{name} {detail} {id}"))
        .tooltip(if selected {
            format!("查看设备信息 · {id}")
        } else {
            format!("{name} · {id}")
        })
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .min_w_0()
                .child(Icon::new(Glyph::Smartphone).text_color(if selected {
                    accent(cx)
                } else {
                    cx.theme().muted_foreground
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name.to_owned()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(if selected {
                                    accent(cx)
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(format!(
                                    "{} · {}",
                                    list_ui::link(id),
                                    list_ui::short_id(id)
                                )),
                        ),
                )
                .when(selected || !online, |v| {
                    v.child(
                        Icon::new(if online {
                            IconName::Check
                        } else {
                            IconName::CircleAlert
                        })
                        .small()
                        .text_color(if online {
                            cx.theme().success
                        } else {
                            cx.theme().warning
                        }),
                    )
                }),
        )
}

pub(super) fn navigation(cx: &App) -> Stateful<Div> {
    v_flex()
        .id("navigation")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .border_t_1()
        .border_color(cx.theme().border)
        .px_3()
        .pb_3()
        .gap_1()
}

pub(super) fn section(name: &'static str, cx: &App) -> Div {
    div()
        .px_2()
        .pt_3()
        .pb_1()
        .text_xs()
        .flex_shrink_0()
        .text_color(cx.theme().muted_foreground)
        .child(name)
}

pub(super) fn destination(
    id: &'static str,
    icon: Glyph,
    label: &'static str,
    count: Option<String>,
    active: bool,
    reason: Option<&'static str>,
    cx: &App,
) -> Button {
    let fg = if reason.is_some() {
        cx.theme().muted_foreground
    } else if active {
        accent(cx)
    } else {
        cx.theme().foreground
    };
    Button::new(id)
        .ghost()
        .w_full()
        .h_8()
        .flex_shrink_0()
        .aria_selected(active)
        .accessibility_label(
            reason.map_or_else(|| label.to_owned(), |why| format!("{label}，{why}")),
        )
        .disabled(reason.is_some())
        .when_some(reason, |b, why| b.tooltip(why).opacity(0.7))
        .when(active, |b| b.bg(cx.theme().info.opacity(0.12)))
        .child(
            h_flex()
                .w_full()
                .gap_3()
                .text_color(fg)
                .child(Icon::new(icon).small())
                .child(
                    div()
                        .flex_1()
                        .when(active, |v| v.font_weight(FontWeight::SEMIBOLD))
                        .child(label),
                )
                .when_some(count, |v, count| {
                    v.child(
                        div()
                            .text_xs()
                            .text_color(if active {
                                fg
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(count),
                    )
                }),
        )
}

pub(super) fn archives(history: Button, results: Button, cx: &App) -> Div {
    v_flex()
        .flex_shrink_0()
        .gap_1()
        .child(section("记录", cx))
        .child(history)
        .child(results)
}

pub(super) fn header(
    title: &'static str,
    search: Option<(&Entity<InputState>, usize, bool)>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .px_5()
        .h_16()
        .gap_2()
        .flex_shrink_0()
        .child(
            div()
                .text_xl()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when_some(search, |v, (_, count, _)| {
            v.child(
                div()
                    .text_sm()
                    .flex_shrink_0()
                    .text_color(muted)
                    .child(format!("{count} 项")),
            )
        })
        .child(div().flex_1())
        .when_some(search, |v, (input, _, disabled)| {
            v.child(
                div().w(rems(21.)).min_w_0().child(
                    Input::new(input)
                        .disabled(disabled)
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
        })
}

pub(super) fn tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    cx: &App,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .aria_selected(active)
        .when(active, |b| {
            b.bg(cx.theme().info.opacity(0.12)).text_color(accent(cx))
        })
}

pub(super) fn tabs() -> Div {
    h_flex().px_5().pb_3().gap_1().flex_wrap().flex_shrink_0()
}

/// The header acts on visible rows only. A search must never replace the full plan.
pub(super) fn toggle_visible(checked: &mut BTreeSet<String>, visible: BTreeSet<String>) {
    if visible.is_subset(checked) {
        checked.retain(|id| !visible.contains(id));
    } else {
        checked.extend(visible);
    }
}

pub(super) fn selection_summary(total: usize, visible: usize, cx: &App) -> Div {
    let hidden = total.saturating_sub(visible);
    div().flex_1().text_color(accent(cx)).child(if hidden == 0 {
        format!("已选 {total} 项")
    } else {
        format!("已选 {total} 项 · 筛选外 {hidden} 项")
    })
}

pub(super) fn selected_toggle(active: bool, busy: bool, cx: &App) -> Button {
    tab(
        "selected-only",
        if active {
            "返回列表"
        } else {
            "仅看已选"
        },
        active,
        cx,
    )
    .disabled(busy)
    .tooltip("清除搜索并切换列表，保留勾选")
}

pub(super) fn batch_bar(cx: &App) -> Div {
    h_flex()
        .px_5()
        .h_10()
        .gap_2()
        .flex_shrink_0()
        .border_t_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().sidebar)
}

pub(super) fn scan_progress(
    message: String,
    progress: Option<(usize, usize)>,
    waiting: bool,
    stop: Button,
    cx: &App,
) -> Div {
    let color = if waiting {
        cx.theme().warning
    } else {
        cx.theme().info
    };
    let icon = if waiting {
        IconName::CircleAlert
    } else {
        IconName::RefreshCw
    };
    v_flex()
        .mx_5()
        .mb_3()
        .gap_2()
        .flex_shrink_0()
        .child(
            h_flex()
                .gap_2()
                .px_3()
                .py_2()
                .rounded(cx.theme().radius)
                .bg(color.opacity(0.1))
                .child(Icon::new(icon).small().text_color(color))
                .child(div().flex_1().child(message))
                .child(stop),
        )
        .when_some(
            progress.filter(|&(_, total)| total > 0),
            |v, (done, total)| {
                v.child(
                    div()
                        .h_1()
                        .rounded_full()
                        .bg(cx.theme().border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(color)
                                .w(relative(done.min(total) as f32 / total as f32)),
                        ),
                )
            },
        )
}

pub(super) fn footer(status: &str, error: bool, cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .min_h_10()
        .px_5()
        .py_2()
        .gap_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(if error {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        })
        .child(
            Icon::new(if error {
                IconName::CircleAlert
            } else {
                IconName::Info
            })
            .small(),
        )
        .child(div().flex_1().min_w_0().child(status.to_owned()))
}

pub(super) fn empty(title: &'static str, detail: &str, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .px_6()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(IconName::Inbox).size_8())
        .child(
            div()
                .text_base()
                .text_color(cx.theme().foreground)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .max_w(rems(34.))
                .text_center()
                .child(detail.to_owned()),
        )
}

pub(super) fn snapshot(
    device: String,
    current: String,
    baseline: String,
    summary: Div,
    scope: &'static str,
    action: Button,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    let field = |key, value: String| {
        h_flex()
            .items_start()
            .gap_4()
            .py_3()
            .child(
                div()
                    .w_24()
                    .flex_shrink_0()
                    .text_color(t.muted_foreground)
                    .child(key),
            )
            .child(div().flex_1().min_w_0().child(value))
    };
    v_flex()
        .id("snapshot-page")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .border_t_1()
        .border_color(t.border)
        .child(
            v_flex()
                .flex_shrink_0()
                .px_5()
                .py_4()
                .max_w(rems(60.))
                .child(field("当前设备", device))
                .child(field("应用清单", current))
                .child(field("首次快照", baseline))
                .child(summary)
                .child(
                    v_flex()
                        .border_t_1()
                        .border_color(t.border)
                        .mt_1()
                        .pt_3()
                        .gap_2()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("还原范围"),
                        )
                        .child(scope)
                        .child(
                            div()
                                .text_color(t.muted_foreground)
                                .child("快照只记录应用清单和属性，不包含安装包或应用数据。"),
                        )
                        .child(
                            h_flex().pt_2().gap_3().child(action).child(
                                div()
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child("先重新扫描并预览差异，确认后才会执行。"),
                            ),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, toggle_visible};
    #[test]
    fn select_all_is_local_to_search_and_does_not_erase_other_choices() {
        let mut checked = BTreeSet::from(["compass".to_owned()]);
        let filtered = BTreeSet::from(["calculator".to_owned(), "clock".to_owned()]);
        toggle_visible(&mut checked, filtered.clone());
        assert_eq!(checked.len(), 3);
        checked.remove("clock");
        toggle_visible(&mut checked, filtered.clone());
        assert_eq!(checked.len(), 3);
        toggle_visible(&mut checked, filtered);
        toggle_visible(&mut checked, BTreeSet::new());
        assert_eq!(checked, BTreeSet::from(["compass".to_owned()]));
    }
}
