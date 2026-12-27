use super::*;
use adb::progress::{Progress, STAGES, State};
use std::time::Duration;

impl Desk {
    pub(super) fn watch_adb(
        &mut self,
        mut bridge: Bridge,
        scan: bool,
        cx: &mut Context<Self>,
    ) -> Bridge {
        let task = Progress::default();
        if scan {
            task.scanning()
        }
        self.progress = Some(task.clone());
        bridge.1 = task.clone();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let mut last = State::default();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let state = task.state();
                let keep = weak.update(cx, |view, cx| {
                    if !view.progress.as_ref().is_some_and(|p| p.same(&task)) {
                        return false;
                    }
                    if state != last {
                        cx.notify();
                        last = state;
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    task.stop();
                    break;
                }
            }
        })
        .detach();
        bridge
    }
    pub(super) fn cancelled(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.state().cancelled)
    }
    pub(super) fn progress_bar(
        &self,
        s: State,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let waiting = s.waiting;
        let total = STAGES.len();
        let color = if waiting {
            cx.theme().warning
        } else {
            cx.theme().info
        };
        let message = if s.cancelled {
            "正在停止，等待当前查询返回…".to_owned()
        } else if waiting {
            "设备已锁定，请在设备上解锁。解锁后将自动继续。".into()
        } else {
            let count = if s.packages == 0 {
                String::new()
            } else {
                format!(" · {} 个应用", s.packages)
            };
            format!("正在{}　{}/{total}{count}", STAGES[s.stage - 1], s.stage)
        };
        v_flex()
            .mx_5()
            .mb_2()
            .gap_2()
            .flex_shrink_0()
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(color.opacity(0.1))
                    .child(
                        Icon::new(if waiting {
                            IconName::CircleAlert
                        } else {
                            IconName::RefreshCw
                        })
                        .small()
                        .text_color(color),
                    )
                    .child(div().flex_1().child(message))
                    .child(
                        Button::new("adb-stop-scan")
                            .small()
                            .outline()
                            .label(if waiting {
                                "取消等待"
                            } else {
                                "停止扫描"
                            })
                            .disabled(s.cancelled || s.stage == total)
                            .on_click(cx.listener(|view, _, _, cx| {
                                if let Some(task) = &view.progress {
                                    task.stop();
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(s.stage > 0, |v| {
                v.child(
                    div()
                        .h_1()
                        .rounded_full()
                        .bg(cx.theme().border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .bg(color)
                                .w(relative(s.stage as f32 / total as f32)),
                        ),
                )
            })
    }
}
