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
        let linked = if self.facts.linked.contains(&id) {
            "检测到其他进程绑定"
        } else {
            "未观察到跨进程绑定，不排除其他依赖"
        };
        let mut fields = vec![
            ("主要用途", purpose.to_owned()),
            ("停用影响", impact.to_owned()),
            (
                "精简建议",
                if p.off {
                    "已停用，若需恢复此功能可在应用库中启用。".to_owned()
                } else if protected || self.facts.linked.contains(&id) || !p.can_change() {
                    decision.to_owned()
                } else {
                    tip.to_owned()
                },
            ),
        ];
        if let Some(detail) = d.filter(|d| d.risk != a.risk) {
            fields.push((
                "风险调整",
                format!("基础风险为{}，{}。", detail.risk.text(), a.reason),
            ));
        } else if a.reason != tip {
            fields.push(("判断依据", a.reason.to_owned()));
        }
        fields.extend([
            ("设备采样", a.activity.to_string()),
            ("服务依赖", linked.to_owned()),
        ]);
        let owner = cx.weak_entity();
        let selected = self.markable(p).then(|| self.checked.contains(&id));
        let package = p.clone();
        let device = self.selected.clone();
        let scope = self.filter;
        panels::Detail {
            name: title,
            package: id,
            meta,
            risk: a.risk,
            scene: analysis::SCENES[self.scene],
            decision,
            fields,
        }
        .open(window, cx, selected, move |cx| {
            owner
                .update(cx, |view, cx| {
                    if view.busy
                        || view.selected != device
                        || view.filter != scope
                        || !view
                            .indices
                            .iter()
                            .any(|&ix| view.apps().get(ix) == Some(&package))
                        || !view.markable(&package)
                    {
                        return;
                    }
                    if selected == Some(true) {
                        view.checked.remove(&package.id);
                    } else {
                        view.checked.insert(package.id.clone());
                    }
                    view.refilter(false, cx);
                })
                .ok();
        });
    }
}
