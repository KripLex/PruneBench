use super::*;
use crate::analysis::SCENES;

impl Harmony {
    pub(super) fn suggest(&self, b: &Bundle) -> bool {
        b.allowed() && self.facts.assess(b, self.scene).priority > 0
    }
    pub(super) fn matches_advice(&self, b: &Bundle, q: &str) -> bool {
        let a = self.facts.assess(b, self.scene);
        [
            a.rule.purpose,
            a.rule.tip,
            a.rule.impact,
            a.risk.text(),
            a.reason,
        ]
        .iter()
        .any(|s| s.to_lowercase().contains(q))
    }
    pub(super) fn smart_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let info = cx.theme().info;
        let count = self.apps.iter().filter(|b| self.suggest(b)).count();
        let mut scenes = h_flex().gap_1();
        for (i, &name) in SCENES.iter().enumerate() {
            scenes = scenes.child(
                Button::new(("hdc-scene", i))
                    .small()
                    .ghost()
                    .label(name)
                    .aria_selected(self.scene == i)
                    .when(self.scene == i, |b| b.bg(info.opacity(0.13)))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scene = i;
                        this.checked.clear();
                        this.filter(true, cx);
                    })),
            );
        }
        let note = if self.scanning {
            "扫描完成后生成建议。当前仅展示已读取的预装应用。".into()
        } else if self.target.is_none() {
            "连接鸿蒙设备后可查看用途、卸载影响和建议。".into()
        } else if !self.facts.complete {
            "需重新完整扫描以核对依赖。点「刷新」后等待扫描完成。".into()
        } else {
            let running = self
                .facts
                .running
                .as_ref()
                .map_or("进程未知".into(), |set| {
                    format!("{} 项有进程", set.len())
                });
            let allowed = self.apps.iter().filter(|a| a.allowed()).count();
            format!(
                "用户权限通过 {allowed} 项 · {running} · 内存采样含交换部分，不代表可节省的内存。"
            )
        };
        v_flex()
            .px_5()
            .pb_3()
            .gap_2()
            .flex_shrink_0()
            .child(
                scenes.child(div().flex_1()).child(
                    Button::new("hdc-suggested")
                        .small()
                        .outline()
                        .label(if self.only_suggested {
                            "显示全部".to_string()
                        } else {
                            format!("只看建议  {count}")
                        })
                        .disabled(self.busy || self.scanning || !self.facts.complete)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.only_suggested = !this.only_suggested;
                            this.checked.clear();
                            this.filter(true, cx)
                        })),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
    }
    pub(super) fn smart_row(&self, b: &Bundle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let a = self.facts.assess(b, self.scene);
        let color = match a.risk {
            Risk::Low => cx.theme().success,
            Risk::Optional => cx.theme().info,
            Risk::Medium => cx.theme().warning,
            Risk::High => cx.theme().danger,
            Risk::Unknown => muted,
        };
        let choice = if !b.allowed() {
            "只读"
        } else if a.priority > 0 {
            "可考虑"
        } else if !self.facts.complete && a.risk < Risk::Medium {
            "待核实"
        } else if a.rule.keep.contains(&SCENES[self.scene]) {
            "场景保留"
        } else {
            "保留"
        };
        let memory = self
            .facts
            .pss_kib
            .get(&b.id)
            .map(|n| format!("{:.1} MiB", *n as f64 / 1024.))
            .unwrap_or_else(|| "—".into());
        let app = b.clone();
        h_flex()
            .w_full()
            .px_5()
            .gap_2()
            .h(rems(5.75))
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(|v| v.bg(cx.theme().muted))
            .child(self.row_check(b, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(b.label.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .truncate()
                                    .text_color(muted)
                                    .child(a.rule.purpose),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(b.id.clone()),
                    )
                    .child(div().text_xs().truncate().child(a.rule.tip)),
            )
            .child(
                v_flex()
                    .w_24()
                    .gap_1()
                    .child(div().text_color(color).child(a.risk.text()))
                    .child(div().text_xs().text_color(muted).child(choice)),
            )
            .child(
                v_flex()
                    .w_24()
                    .gap_1()
                    .child(self.facts.activity(&b.id))
                    .child(div().text_xs().text_color(muted).child(memory)),
            )
            .child(
                h_flex().w_24().justify_end().child(
                    Button::new(SharedString::from(format!("hdc-advice-{}", b.id)))
                        .small()
                        .outline()
                        .label("详情…")
                        .accessibility_label(format!("{}精简详情", b.label))
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, w, cx| this.explain(&app, w, cx))),
                ),
            )
    }
    fn explain(&self, b: &Bundle, w: &mut Window, cx: &mut Context<Self>) {
        let a = self.facts.assess(b, self.scene);
        let label = b.label.clone();
        let id = b.id.clone();
        let activity = self.facts.activity(&b.id);
        let memory = self
            .facts
            .pss_kib
            .get(&id)
            .map(|n| format!(" · 总 PSS {:.1} MiB（含交换部分）", *n as f64 / 1024.))
            .unwrap_or_default();
        let dependencies = if let Some(clients) = self.facts.clients.get(&id) {
            let names = clients
                .iter()
                .map(|s| {
                    self.apps
                        .iter()
                        .find(|app| app.id == *s)
                        .map_or(s.as_str(), |app| app.label.as_str())
                })
                .collect::<Vec<_>>();
            format!("声明依赖此包的应用有 {}。", names.join("、"))
        } else if self.facts.complete {
            "未发现其他包声明模块依赖，仍可能存在运行时调用。".into()
        } else {
            "依赖信息未核实，请完整扫描。".into()
        };
        let permission = match b.flags.as_ref().and_then(|f| f.user_allowed) {
            Some(false) => "当前用户不允许卸载",
            None => "未核实当前用户的卸载权限",
            _ if !b.allowed() => "受保护或权限未核实",
            _ => "用户标记允许卸载，不保证可恢复",
        };
        let decision = format!("{} · {} · {}", a.risk.text(), SCENES[self.scene], a.reason);
        let note = format!("{activity}{memory} · {permission}");
        w.open_dialog(cx, move |dialog, w, cx| {
            let field = |name: &'static str, content: String| {
                h_flex()
                    .gap_3()
                    .items_start()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .w_20()
                            .text_color(cx.theme().muted_foreground)
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().child(content))
            };
            dialog
                .centered()
                .width(w.rem_size() * 36.)
                .title(label.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(id.clone()),
                )
                .child(
                    div()
                        .id("hdc-detail")
                        .max_h(rems(22.))
                        .overflow_y_scroll()
                        .text_sm()
                        .child(field("主要用途", a.rule.purpose.into()))
                        .child(field("卸载影响", a.rule.impact.into()))
                        .child(field("风险判断", decision.clone()))
                        .child(field("精简建议", a.rule.tip.into()))
                        .child(field("设备采样", note.clone()))
                        .child(field("模块依赖", dependencies.clone())),
                )
        });
    }
}
