use super::*;
pub(crate) mod diff;
use analysis::Delta;
impl Desk {
    pub(super) fn suggest(&self, p: &Package) -> bool {
        p.can_change() && !p.off && assess(p, &self.facts, self.scene).priority > 0
    }
    pub(super) fn markable(&self, p: &Package) -> bool {
        self.profile.is_some()
            && p.can_change()
            && adb::valid_package(&p.id)
            && (p.off || !self.facts.protected.contains(&p.id))
            && (self.filter != Filter::Smart || self.suggest(p))
    }
    pub(super) fn category(&self, p: &Package) -> Choice {
        if p.off {
            Choice::Disabled
        } else if self.suggest(p) {
            Choice::Suggested
        } else {
            Choice::Keep
        }
    }

    pub(super) fn smart_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let total = self.apps().len();
        let off = self.apps().iter().filter(|p| p.off).count();
        let n = self.apps().iter().filter(|p| self.suggest(p)).count();
        let filters = [
            (Choice::All, "全部", total),
            (Choice::Suggested, "建议停用", n),
            (Choice::Keep, "建议保留", total - off - n),
            (Choice::Disabled, "已停用", off),
        ];
        let hint = if self.profile.is_none() {
            "设备档案不可用，当前只读".into()
        } else if let Some(running) = &self.facts.processes {
            format!("{} 项关联进程 · 仅建议项可选", running.len())
        } else {
            "进程未知 · 仅建议项可选".into()
        };
        v_flex()
            .px_5()
            .pb_3()
            .gap_2()
            .flex_shrink_0()
            .child(list_ui::scenes(self.scene, self.busy, cx, |this, i, cx| {
                this.scene = i;
                this.checked.clear();
                this.refilter(true, cx);
            }))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        self.options
                            .filters(&filters, self.busy, cx, Self::set_options),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(hint),
                    ),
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
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let user = s.user;
        let model = s.model.clone();
        self.start("正在重新读取设备并比对快照…", cx);
        let b = self.watch_adb(b, true, cx);
        let job = cx.background_spawn(async move {
            b.ensure_ready(&d)?;
            // Wait before collecting defaults and preparing a rollback plan.
            // No state change is issued by this preview.
            b.1.stage(2)?;
            b.access(&d, user, &model, true)?;
            let s = b.scan(&d)?;
            if s.model != model || s.user != user || s.brand != original.facts.brand {
                return Err("设备或用户改变，请刷新后重试。".to_string());
            }
            let f = b.facts(&d, &s);
            b.1.stage(8)?;
            if b.shell(&d, &["am", "get-current-user"])? != user.to_string() {
                return Err("比对时用户已切换，请刷新后重试。".into());
            }
            b.1.stage(9)?;
            let mut delta = original.diff(&s);
            delta.disable.retain(|id| {
                if f.protected.contains(id) {
                    delta.blocked.push(id.clone());
                    false
                } else {
                    true
                }
            });
            profile.check()?;
            let recent = snapshot_ui::save(
                &profile.history_path().with_extension("preview.json"),
                original.time.to_string(),
                snapshot_ui::Counts::android(&delta),
                delta.enable.len() + delta.disable.len(),
            );
            Ok((s, f, delta, recent))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            weak.update_in(cx, |this, w, cx| match result {
                _ if this.cancelled() => this.finish("快照比对已停止，未执行还原。", false, cx),
                Err(e) => this.finish(e, true, cx),
                Ok((s, f, delta, recent)) => {
                    this.recent = recent;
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
        let ids = d
            .enable
            .iter()
            .chain(&d.disable)
            .cloned()
            .collect::<Vec<_>>();
        let Some(plan) = batch::Approval::capture(dev, s, &ids) else {
            return;
        };
        let viewer = cx.new(|_| diff::Viewer::new(o, s, &d));
        let head = format!("Android · {} · {} · 用户 {}", s.model, dev.serial, s.user);
        let identity = format!(
            "首次快照 · {} · {} 个应用　当前设备 · {} 个应用",
            batch::archive::local_time(o.time as i64),
            o.apps.len(),
            s.apps.len()
        );
        let mut summary = format!(
            "拟启用 {}　拟停用 {}　保护跳过 {}",
            d.enable.len(),
            d.disable.len(),
            d.blocked.len()
        );
        if !d.unverified.is_empty() {
            summary.push_str(&format!("　版本未核实跳过 {}", d.unverified.len()));
        }
        let weak = cx.weak_entity();
        let note = if o.historical {
            "使用已核实的旧版精简前记录及首次快照。"
        } else {
            "以首次连接时的启停状态为准，包含手动改动。"
        };
        let mut note = format!("{note} 仅还原启停状态，不安装、卸载或回退版本，不恢复应用数据。");
        if !d.unverified.is_empty() {
            note.push_str("请刷新后重新核对版本未知的应用。");
        }
        if d.enable.iter().any(|id| id == "com.baidu.input_huawei") {
            note.push_str("百度键盘将重新加入可选输入法。");
        } else if d.disable.iter().any(|id| id == "com.baidu.input_huawei") {
            note.push_str("将同步停用百度键盘，默认输入法受保护。");
        }
        let preview = confirmation::Restore {
            device: head,
            baseline: identity,
            viewer,
            summary,
            note,
        };
        w.open_alert_dialog(cx, move |dialog, w, cx| {
            let action = weak.clone();
            let approved = d.clone();
            let frozen = plan.clone();
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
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
                                frozen.clone(),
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
