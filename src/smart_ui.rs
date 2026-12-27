use super::*;
use analysis::{Delta, SCENES};
impl Desk {
    pub(super) fn suggest(&self, p: &Package) -> bool {
        p.can_change() && !p.off && assess(p, &self.facts, self.scene).priority > 0
    }
    pub(super) fn markable(&self, p: &Package) -> bool {
        p.can_change()
            && adb::valid_package(&p.id)
            && (p.off || !self.facts.protected.contains(&p.id))
            && (self.filter != Filter::Smart || self.suggest(p))
    }
    pub(super) fn smart_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let info = cx.theme().info;
        let n = self.apps().iter().filter(|p| self.suggest(p)).count();
        let mut tabs = h_flex().gap_1();
        for (i, scene) in SCENES.iter().enumerate() {
            let selected = i == self.scene;
            tabs = tabs.child(
                Button::new(("scene", i))
                    .small()
                    .ghost()
                    .label(*scene)
                    .aria_selected(selected)
                    .disabled(self.busy)
                    .when(selected, |b| b.bg(info.opacity(0.13)).text_color(info))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scene = i;
                        this.checked.clear();
                        this.refilter(true, cx);
                    })),
            );
        }
        let note = if let Some(o) = &self.original {
            let source = if o.historical {
                "已关联精简前记录"
            } else {
                "首次快照已保存"
            };
            let running = self
                .facts
                .processes
                .as_ref()
                .map(|s| format!("{} 个进程关联包", s.len()))
                .unwrap_or("进程采样不可用".into());
            format!(
                "{source} · {} 项   /   {running}   /   仅低风险和当前场景可选项可勾选",
                o.apps.len()
            )
        } else {
            "连接并解锁设备后自动建立首次快照".into()
        };
        v_flex()
            .px_5()
            .pb_3()
            .gap_2()
            .flex_shrink_0()
            .child(
                tabs.child(div().flex_1()).child(
                    Button::new("recommended")
                        .small()
                        .outline()
                        .disabled(self.busy || self.data.is_none())
                        .label(if self.only_suggested {
                            "显示全部".into()
                        } else {
                            format!("只看建议  {n}")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.only_suggested = !this.only_suggested;
                            this.checked.clear();
                            this.refilter(true, cx);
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
    pub(super) fn preview_original(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(d), Some(s), Some(b), Some(original)) = (
            self.selected.clone(),
            &self.data,
            self.bridge.clone(),
            self.original.clone(),
        ) else {
            return;
        };
        let user = s.user;
        let model = s.model.clone();
        self.start("正在重新读取设备并比对快照…", cx);
        let job = cx.background_spawn(async move {
            b.ensure_ready(&d)?;
            let s = b.scan(&d)?;
            if s.model != model || s.user != user || s.brand != original.facts.brand {
                return Err("设备或用户改变，请刷新后重试。".to_string());
            }
            let f = b.facts(&d, &s);
            let mut delta = original.diff(&s);
            delta.disable.retain(|id| {
                if f.protected.contains(id) {
                    delta.blocked.push(id.clone());
                    false
                } else {
                    true
                }
            });
            Ok((s, f, delta))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            weak.update_in(cx, |this, w, cx| match result {
                Err(e) => this.finish(e, true, cx),
                Ok((s, f, delta)) => {
                    this.data = Some(s);
                    this.facts = f;
                    this.checked.clear();
                    this.refilter(true, cx);
                    this.finish(
                        format!(
                            "快照比对完成，{} 项可还原",
                            delta.enable.len() + delta.disable.len()
                        ),
                        false,
                        cx,
                    );
                    this.confirm_delta(delta, w, cx);
                }
            })
            .ok();
        })
        .detach();
    }
    fn confirm_delta(&self, d: Delta, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(o), Some(s), Some(dev)) = (&self.original, &self.data, &self.selected) else {
            return;
        };
        let count = d.disable.len() + d.enable.len();
        let mut rows = Vec::new();
        for (label, items) in [
            ("启用", &d.enable),
            ("停用", &d.disable),
            ("保护跳过", &d.blocked),
            ("缺失", &d.missing),
        ] {
            for id in items {
                rows.push(format!("{label}   {}   {id}", catalog::describe(id).0));
            }
        }
        let head = format!(
            "{}  ·  {}  ·  用户 {}  ·  快照 {} 项",
            s.model,
            dev.serial,
            s.user,
            o.apps.len()
        );
        let summary = format!(
            "启用 {}    停用 {}    保护跳过 {}    缺失 {}",
            d.enable.len(),
            d.disable.len(),
            d.blocked.len(),
            d.missing.len()
        );
        let weak = cx.weak_entity();
        let note = if o.historical {
            "使用已核实的旧版精简前记录及首次快照。"
        } else {
            "以首次连接时的启停状态为准，包含手动改动。"
        };
        w.open_alert_dialog(cx, move |dialog, _, cx| {
            let action = weak.clone();
            let approved = d.clone();
            dialog
                .centered()
                .width(px(590.))
                .title(if count == 0 {
                    "没有可执行的还原项".to_string()
                } else {
                    format!("还原 {count} 个应用的启停状态？")
                })
                .description(
                    v_flex()
                        .gap_2()
                        .w_full()
                        .child(head.clone())
                        .child(summary.clone())
                        .child(note)
                        .child("不会卸载新增应用、重装缺失应用或回退版本与数据。")
                        .child(
                            div()
                                .id("restore-preview")
                                .max_h(rems(13.))
                                .overflow_y_scroll()
                                .children(rows.iter().map(|line| {
                                    div()
                                        .text_xs()
                                        .py_1()
                                        .border_b_1()
                                        .border_color(cx.theme().border)
                                        .child(line.clone())
                                })),
                        ),
                )
                .show_cancel(count > 0)
                .cancel_text("取消")
                .ok_text(if count == 0 { "关闭" } else { "一键还原" })
                .on_ok(move |_, _, cx| {
                    if count > 0 {
                        action
                            .update(cx, |v, cx| {
                                if v.busy {
                                    return;
                                }
                                let mut ids = approved.enable.clone();
                                ids.extend(approved.disable.clone());
                                v.dispatch_batch(
                                    Mode::Restore,
                                    ids,
                                    approved.disable.iter().cloned().collect(),
                                    true,
                                    cx,
                                )
                            })
                            .ok();
                    }
                    true
                })
        });
    }
}
