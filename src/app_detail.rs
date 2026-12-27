use super::*;
impl Desk {
    pub(super) fn matches_detail(&self, p: &Package, q: &str) -> bool {
        let a = assess(p, &self.facts, self.scene);
        if a.risk.text().contains(q) || a.reason.to_lowercase().contains(q) {
            return true;
        }
        self.facts.detail(p).is_some_and(|d| {
            let risk = if d.risk == Risk::Unknown {
                "待核实"
            } else {
                d.risk.text()
            };
            [d.purpose, d.impact, d.tip, risk]
                .iter()
                .any(|s| s.to_lowercase().contains(q))
        })
    }
    pub(super) fn app_detail(&self, p: &Package, window: &mut Window, cx: &mut Context<Self>) {
        let a = assess(p, &self.facts, self.scene);
        let d = self.facts.detail(p);
        let title = p.title().to_owned();
        let kind = if p.system {
            "系统应用"
        } else {
            "第三方应用"
        };
        let state = if p.off { "已停用" } else { "已启用" };
        let version = if p.version.is_empty() {
            "未知"
        } else {
            &p.version
        };
        let meta = format!("{kind} · {state} · 版本代码 {version}");
        let id = p.id.clone();
        let mut purpose = if p.name.is_empty() {
            "未匹配用途，请先核实应用来源"
        } else {
            p.name
        };
        let mut impact = "应用及其后台功能可能无法使用，依赖它的其他应用也可能受影响";
        let mut tip = "没有足够依据建议停用，请保留";
        if let Some(d) = d {
            purpose = d.purpose;
            impact = d.impact;
            tip = d.tip;
        } else if let Some(rule) = analysis::rule(&self.facts.brand, &id) {
            impact = rule.2;
            tip = if a.priority > 0 {
                "确认不用该功能后再考虑停用"
            } else {
                "建议保留，先核实关联功能"
            };
        }
        let protected = self.facts.protected.contains(&id) || analysis::critical(&id);
        let decision = if p.off {
            "已经停用，不重复推荐。需要此功能时再检查是否可启用。"
        } else if protected {
            "受系统或默认服务保护，建议保留。"
        } else if self.facts.linked.contains(&id) {
            "检测到跨进程服务绑定，建议保留。"
        } else if !p.can_change() {
            "当前仅供查看，建议保留。"
        } else if self.suggest(p) {
            "可考虑停用，请先确认不需要相关功能。"
        } else {
            "当前场景不推荐停用。"
        };
        let risk = if a.risk == Risk::Unknown {
            "待核实"
        } else {
            a.risk.text()
        };
        let base = d
            .map(|d| {
                if d.risk == Risk::Unknown {
                    "待核实"
                } else {
                    d.risk.text()
                }
            })
            .unwrap_or(risk);
        let risk_text = if base != risk {
            format!("基础{base} · 当前{risk} · {}", a.reason)
        } else if a.reason != tip {
            format!("{risk} · {}", a.reason)
        } else {
            risk.to_owned()
        };
        let linked = if self.facts.linked.contains(&id) {
            "检测到其他进程绑定"
        } else {
            "未观察到跨进程绑定，不排除其他依赖"
        };
        let fields = [
            ("应用状态", meta),
            ("主要用途", purpose.to_owned()),
            ("停用影响", impact.to_owned()),
            ("风险判断", risk_text),
            ("精简建议", tip.to_owned()),
            (
                "当前场景",
                format!("{} · {decision}", analysis::SCENES[self.scene]),
            ),
            ("设备采样", format!("{} · {linked}", a.activity)),
        ];
        window.open_dialog(cx, move |dialog, w, cx| {
            dialog
                .centered()
                .width(w.rem_size() * 38.)
                .title(title.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(id.clone()),
                )
                .child(
                    div()
                        .id("adb-app-detail")
                        .max_h(rems(22.))
                        .overflow_y_scroll()
                        .text_sm()
                        .children(fields.iter().map(|(label, value)| {
                            h_flex()
                                .items_start()
                                .gap_3()
                                .py_2()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .child(
                                    div()
                                        .w_20()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(*label),
                                )
                                .child(div().flex_1().min_w_0().child(value.clone()))
                        })),
                )
        });
    }
}
