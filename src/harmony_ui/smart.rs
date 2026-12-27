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
    pub(super) fn category(&self, b: &Bundle) -> Choice {
        if !b.allowed() {
            Choice::Restricted
        } else if self.suggest(b) {
            Choice::Suggested
        } else {
            Choice::Keep
        }
    }
    pub(super) fn smart_bar(&self, cx: &mut Context<Self>) -> Div {
        let smart = self.scope == Scope::Smart;
        let total = self.scope_indices.len();
        let allowed = self.apps.iter().filter(|a| a.allowed()).count();
        let count = self.apps.iter().filter(|b| self.suggest(b)).count();
        let busy = self.busy || self.scanning;
        let complete = self.facts.complete && !self.scanning;
        let mut items = vec![(Choice::All, "全部", total)];
        if !smart {
            items.push((Choice::Allowed, "权限通过", allowed));
        }
        if complete {
            items.push((Choice::Suggested, "建议卸载", count));
            if smart {
                items.push((Choice::Keep, "建议保留", allowed - count));
            }
        }
        items.push((Choice::Restricted, "受限", total - allowed));
        let note = if self.scanning {
            "正在核对权限与依赖，数量会更新".into()
        } else if !complete {
            "请完整扫描后查看场景建议".into()
        } else if smart {
            format!("权限通过 {allowed} 项 · 仅建议项可选")
        } else {
            format!("{}场景 · 权限通过仍需核对风险", SCENES[self.scene])
        };
        v_flex()
            .px_5()
            .pb_3()
            .gap_2()
            .flex_shrink_0()
            .when(smart, |v| {
                v.child(list_ui::scenes(self.scene, self.busy, cx, |this, i, cx| {
                    this.scene = i;
                    this.checked.clear();
                    this.filter(true, cx);
                }))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .justify_between()
                    .child(self.options.filters(&items, busy, cx, Self::set_options))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    ),
            )
    }
    pub(super) fn smart_row(&self, b: &Bundle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let a = self.facts.assess(b, self.scene);
        let color = workspace::risk_color(a.risk, cx);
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
        let extra = (!self.options.compact).then(|| {
            let reason = if a.priority > 0 { a.rule.tip } else { a.reason };
            format!("{}  ·  {reason}", a.rule.purpose)
        });
        list_ui::row(self.checked.contains(&b.id), self.options.height(true), cx)
            .gap_2()
            .child(self.row_check(b, cx))
            .child(list_ui::identity(&b.label, &b.id, extra, cx))
            .child(list_ui::package_copy(&b.id))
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
                h_flex()
                    .w_24()
                    .justify_end()
                    .child(self.detail_button(b, cx)),
            )
    }
    pub(super) fn detail_button(&self, b: &Bundle, cx: &Context<Self>) -> Button {
        let app = b.clone();
        Button::new(SharedString::from(format!("hdc-detail-{}", b.id)))
            .small()
            .outline()
            .label("详情…")
            .accessibility_label(format!("{}应用详情", b.label))
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, w, cx| this.explain(&app, w, cx)))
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
        let recover = self.scope == Scope::Recoverable;
        let tracked = b.marked_removable();
        let permission = if recover {
            "系统提供恢复入口，恢复后再核实卸载权限"
        } else if b.flags.is_none() {
            "未核实，请完整扫描"
        } else if !tracked {
            "不属于可卸载预装清单，仅供查看"
        } else if b.allowed() {
            "当前用户可卸载，不保证可恢复"
        } else if b
            .flags
            .as_ref()
            .is_some_and(|f| f.user_allowed == Some(false))
        {
            "当前用户不允许卸载"
        } else {
            "受保护或卸载权限未核实"
        };
        let meta = b.flags.as_ref().map_or_else(
            || {
                if recover {
                    "可恢复预装 · 恢复后核实版本".into()
                } else {
                    "类型与版本未核实".into()
                }
            },
            |flags| {
                let kind = match (flags.preinstalled, flags.system) {
                    (true, true) => "系统预装",
                    (true, false) => "预装应用",
                    (false, true) => "系统应用",
                    _ => "普通应用",
                };
                format!("{kind} · 版本代码 {}", flags.version)
            },
        );
        let mut fields = vec![("主要用途", a.rule.purpose.to_string())];
        if recover {
            fields.push((
                "恢复说明",
                "通过系统设置恢复。无法保证找回原有应用数据。".into(),
            ));
        } else if tracked {
            fields.extend([
                ("卸载影响", a.rule.impact.into()),
                ("精简建议", a.rule.tip.into()),
                ("设备采样", format!("{activity}{memory}")),
                ("模块依赖", dependencies),
            ]);
        }
        fields.push(("卸载权限", permission.into()));
        let selected = (!self.scanning && self.target.is_some() && self.selectable(b))
            .then(|| self.checked.contains(&id));
        let owner = cx.weak_entity();
        let app = b.clone();
        let scope = self.scope;
        let target = self.target.clone();
        panels::Detail {
            name: label,
            package: id,
            meta,
            risk: if tracked { a.risk } else { Risk::Unknown },
            scene: SCENES[self.scene],
            decision: if recover {
                "此应用可恢复，确认后才会操作。"
            } else if !tracked {
                "只读，当前不提供卸载建议。"
            } else {
                a.reason
            },
            fields,
        }
        .open(w, cx, selected, move |cx| {
            owner
                .update(cx, |view, cx| {
                    if view.busy
                        || view.scanning
                        || view.target != target
                        || view.scope != scope
                        || !view
                            .indices
                            .iter()
                            .any(|&ix| view.displayed().get(ix) == Some(&app))
                        || !view.selectable(&app)
                    {
                        return;
                    }
                    if selected == Some(true) {
                        view.checked.remove(&app.id);
                    } else {
                        view.checked.insert(app.id.clone());
                    }
                    view.filter(false, cx);
                })
                .ok();
        });
    }
}
