use super::*;

impl Desk {
    pub(super) fn changed_count(&self) -> usize {
        self.profile.as_ref().map_or(0, |p| {
            self.apps().iter().filter(|app| p.changed(app)).count()
        })
    }

    pub(super) fn navigate(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.checked.clear();
        self.filter = filter;
        self.group = 0;
        self.only_suggested = false;
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.refilter(true, cx);
        if matches!(filter, Filter::Review | Filter::Smart) {
            self.refresh(None, cx);
        }
    }

    fn selectable(&self) -> BTreeSet<String> {
        self.indices
            .iter()
            .filter_map(|&i| self.apps().get(i))
            .filter(|p| self.markable(p))
            .map(|p| p.id.clone())
            .collect()
    }
    pub(super) fn select_visible(&mut self, yes: bool, cx: &mut Context<Self>) {
        self.checked = if yes {
            self.selectable()
        } else {
            BTreeSet::new()
        };
        cx.notify();
    }
    pub(super) fn row_check(
        &self,
        p: &Package,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = p.id.clone();
        div().w_8().flex_shrink_0().child(
            Checkbox::new(SharedString::from(format!("mark-{id}")))
                .accessibility_label(format!("选择 {id}"))
                .checked(self.checked.contains(&id))
                .disabled(self.busy || !self.markable(p))
                .on_change(cx.listener(move |this, value: &bool, _, cx| {
                    if *value {
                        this.checked.insert(id.clone());
                    } else {
                        this.checked.remove(&id);
                    }
                    cx.notify();
                })),
        )
    }
    pub(super) fn check_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let n = self.selectable().len();
        let count = self.checked.len();
        div().w_8().flex_shrink_0().child(
            Checkbox::new("mark-visible")
                .accessibility_label("全选筛选结果中可操作的应用")
                .tooltip("全选筛选结果中可操作的应用")
                .checked(n > 0 && count == n)
                .indeterminate(count > 0 && count < n)
                .disabled(self.busy || n == 0)
                .on_change(cx.listener(move |this, _, _, cx| this.select_visible(count < n, cx))),
        )
    }
    pub(super) fn group_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = h_flex().px_5().pb_3().flex_shrink_0().gap_1();
        for (group, label) in ["四批合计", "第一批", "第二批", "第三批", "第四批"]
            .iter()
            .enumerate()
        {
            let group = group as u8;
            let n = self
                .apps()
                .iter()
                .filter(|p| p.batch != 0 && (group == 0 || p.batch == group))
                .count();
            let active = self.group == group;
            let info = cx.theme().info;
            tabs = tabs.child(
                Button::new(("batch-tab", group as usize))
                    .small()
                    .ghost()
                    .label(format!("{label}  {n}"))
                    .aria_selected(active)
                    .disabled(self.busy)
                    .when(active, |b| b.bg(info.opacity(0.12)).text_color(info))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.group = group;
                        this.checked.clear();
                        this.refilter(true, cx);
                    })),
            );
        }
        tabs
    }
    pub(super) fn review_summary(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let changed = self.changed_count();
        let msg = match &self.profile {
            None => "请连接设备，解锁后再检查。".to_string(),
            Some(p) => {
                let missing = p.missing(self.apps());
                let off = p.count().saturating_sub(missing + changed);
                format!(
                    "{}    ·    跟踪 {} 项    ·    仍停用 {off}    ·    重新启用 {changed}    ·    未安装 {missing}",
                    p.boot.text(),
                    p.count()
                )
            }
        };
        v_flex().px_5().pb_3().gap_1().flex_shrink_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(msg))
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
            .child("只列出原计划停用、当前却已启用的应用。若是你主动恢复的，可选中后点「保留启用」。"))
    }
    fn planned(&self, mode: Mode) -> Vec<String> {
        batch::plan(self.apps(), &self.indices, &self.checked, mode)
    }
    pub(super) fn batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bar = h_flex().px_5().h_10().flex_shrink_0().gap_2();
        if self.batch_running {
            return bar
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(cx.theme().info)
                        .child(self.status.clone()),
                )
                .child(
                    Button::new("stop")
                        .small()
                        .outline()
                        .label(if self.stopping {
                            "正在停止…"
                        } else {
                            "完成当前项后停止"
                        })
                        .disabled(self.stopping)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stopping = true;
                            if let Some(p) = &this.progress {
                                p.stop();
                            }
                            cx.notify();
                        })),
                );
        }
        let review = self.filter == Filter::Review;
        let n = self.checked.len();
        let total = self.selectable().len();
        let on = self.planned(Mode::Disable).len();
        let off = self.planned(Mode::Restore).len();
        let all = n == total && n > 0;
        let disabled = self.busy || self.profile.is_none();
        bar.child(
            Button::new("choose-visible")
                .small()
                .ghost()
                .disabled(self.busy || total == 0)
                .label(if all {
                    "取消全选"
                } else {
                    "全选可操作项"
                })
                .on_click(cx.listener(move |this, _, _, cx| this.select_visible(!all, cx))),
        )
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("已选 {n} 项")),
        )
        .when(review, |el| {
            el.child(
                Button::new("keep-active")
                    .small()
                    .outline()
                    .disabled(disabled || n == 0)
                    .label("保留启用")
                    .tooltip("只从检查记录中移除选中项，不修改设备")
                    .on_click(cx.listener(|this, _, w, cx| this.confirm_batch(Mode::Keep, w, cx))),
            )
        })
        .when(!review, |el| {
            el.child(
                Button::new("restore-batch")
                    .small()
                    .outline()
                    .icon(IconName::Play)
                    .label(format!("批量恢复  {off}"))
                    .disabled(disabled || off == 0)
                    .on_click(
                        cx.listener(|this, _, w, cx| this.confirm_batch(Mode::Restore, w, cx)),
                    ),
            )
        })
        .child(
            Button::new("stop-batch")
                .small()
                .with_variant(ButtonVariant::Info)
                .icon(IconName::Pause)
                .label(if review {
                    format!("重新停用  {on}")
                } else {
                    format!("批量停用  {on}")
                })
                .disabled(disabled || on == 0)
                .on_click(cx.listener(|this, _, w, cx| this.confirm_batch(Mode::Disable, w, cx))),
        )
    }
    fn confirm_batch(&self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(device), Some(s), Some(_)) = (&self.selected, &self.data, &self.profile) else {
            return;
        };
        if self.busy || (mode == Mode::Keep && self.filter != Filter::Review) {
            return;
        }
        let ids = self.planned(mode);
        let n = ids.len();
        if n == 0 {
            return;
        }
        let target = format!(
            "{}    ·    {}    ·    用户 {}",
            s.model, device.serial, s.user
        );
        let skip = self.checked.len() - n;
        let label = if mode == Mode::Disable && self.filter == Filter::Review {
            "重新停用"
        } else {
            mode.label()
        };
        let note = match mode {
            Mode::Disable => "保留应用数据。相关服务将停止，之后可以恢复。",
            Mode::Restore => "重新启用所选应用，并从重启检查记录中移除。",
            Mode::Keep => "仅从本机检查记录中移除这些应用，不修改设备。",
        };
        let note = if skip > 0 {
            format!("{note} 已跳过 {skip} 个状态相符的应用。")
        } else {
            note.into()
        };
        let Some(plan) = batch::Approval::capture(device, s, &ids) else {
            return;
        };
        let ime = ids.iter().any(|p| p == "com.baidu.input_huawei") && mode != Mode::Keep;
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (weak, approved) = (weak.clone(), ids.clone());
            let frozen = plan.clone();
            dialog
                .confirm()
                .centered()
                .width(px(540.))
                .title(format!("确认{label} {n} 个应用？"))
                .description(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(target.clone())
                        .child(note.clone())
                        .when(ime, |el| {
                            el.child(if mode == Mode::Disable {
                                "将同步停用百度键盘。默认输入法受保护。"
                            } else {
                                "百度键盘将重新加入可选输入法。"
                            })
                        })
                        .child(
                            div()
                                .id("batch-preview")
                                .max_h(rems(13.))
                                .overflow_y_scroll()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .children(plan.apps.iter().map(|p| {
                                    let id = &p.id;
                                    let (name, _) = catalog::describe(id);
                                    v_flex()
                                        .py_1()
                                        .border_b_1()
                                        .border_color(cx.theme().border)
                                        .when(!name.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().foreground)
                                                    .child(name),
                                            )
                                        })
                                        .child(div().text_xs().child(format!(
                                            "{id} · 版本代码 {}",
                                            if p.version.is_empty() {
                                                "未知"
                                            } else {
                                                &p.version
                                            }
                                        )))
                                })),
                        ),
                )
                .ok_text(label)
                .cancel_text("取消")
                .on_ok(move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        this.begin_batch(mode, approved.clone(), frozen.clone(), cx)
                    })
                    .ok();
                    true
                })
        });
    }
    fn begin_batch(
        &mut self,
        mode: Mode,
        ids: Vec<String>,
        plan: batch::Approval,
        cx: &mut Context<Self>,
    ) {
        if self.busy || ids.is_empty() || self.planned(mode) != ids {
            return;
        }
        let Some(mut profile) = self.profile.clone() else {
            return;
        };
        if mode == Mode::Keep {
            self.start("正在更新本机记录…", cx);
            let job = cx.background_spawn(async move {
                let result = profile.keep(&ids);
                (profile, result, ids.len())
            });
            cx.spawn(async move |weak, cx| {
                let (p, result, n) = job.await;
                weak.update(cx, |view, cx| {
                    view.profile = Some(p);
                    view.checked.clear();
                    match result {
                        Ok(()) => {
                            view.finish(format!("已移除 {n} 项检查记录，设备未更改。"), false, cx)
                        }
                        Err(e) => view.finish(e, true, cx),
                    }
                    view.refilter(true, cx);
                })
                .ok();
            })
            .detach();
            return;
        }
        self.dispatch_batch(mode, ids, BTreeSet::new(), false, plan, cx);
    }
    pub(super) fn dispatch_batch(
        &mut self,
        mode: Mode,
        ids: Vec<String>,
        disable: BTreeSet<String>,
        rollback: bool,
        plan: batch::Approval,
        cx: &mut Context<Self>,
    ) {
        let (Some(device), Some(s), Some(bridge), Some(profile)) = (
            self.selected.clone(),
            self.data.as_ref(),
            self.bridge.clone(),
            self.profile.clone(),
        ) else {
            return;
        };
        if batch::Approval::capture(&device, s, &ids).as_ref() != Some(&plan) {
            return self.finish("设备或应用已变化，请重新确认批次。", true, cx);
        }
        if let Some(p) = plan.apps.iter().find(|p| p.version.parse::<u64>().is_err()) {
            return self.finish(
                format!(
                    "无法核实 {} 的版本代码，未开始批次，请刷新或单独核对。",
                    p.id
                ),
                true,
                cx,
            );
        }
        let name = if rollback {
            "还原快照"
        } else if mode == Mode::Restore {
            "批量恢复"
        } else {
            "批量停用"
        };
        let mut run = batch::Run {
            group: batch::archive::Group::new(name),
            bridge,
            device,
            user: s.user,
            model: s.model.clone(),
            mode,
            profile,
        };
        let total = ids.len();
        let target = format!("{} · 用户 {}", run.device.serial, run.user);
        self.start("正在核对设备…", cx);
        run.bridge = self.watch_adb(run.bridge, false, cx);
        self.batch_running = true;
        self.stopping = false;
        cx.spawn(async move |weak, cx| {
            let mut done = 0;
            let mut failures = 0;
            let mut lines = Vec::new();
            let mut halted = false;
            for (i, approved) in plan.apps.into_iter().enumerate() {
                let id = approved.id.clone();
                if rollback {
                    run.mode = if disable.contains(&id) {
                        Mode::Disable
                    } else {
                        Mode::Restore
                    };
                }
                let verb = run.mode.label();
                let label = catalog::describe(&id).0;
                let go = weak
                    .update(cx, |view, cx| {
                        view.status = format!(
                            "正在{}  {}/{}    {}",
                            verb,
                            i + 1,
                            total,
                            if label.is_empty() { &id } else { label }
                        );
                        cx.notify();
                        !view.stopping
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
                let (current, step) = cx
                    .background_spawn(async move {
                        let result = run.step(&approved);
                        (run, result)
                    })
                    .await;
                run = current;
                if run.bridge.1.state().cancelled {
                    break;
                }
                halted = step.halt;
                if step.verified {
                    done += 1;
                } else {
                    failures += 1;
                }
                lines.push(step.message);
                if weak
                    .update(cx, |view, cx| {
                        view.data = step.snapshot;
                        view.profile = Some(run.profile.clone());
                        view.refilter(false, cx);
                    })
                    .is_err()
                {
                    return;
                }
                if halted {
                    break;
                }
            }
            let remaining = total - done - failures;
            if remaining > 0 {
                let reason = if halted {
                    "前序操作中断"
                } else {
                    "用户停止批次"
                };
                let skipped = ids
                    .into_iter()
                    .skip(done + failures)
                    .map(|id| {
                        let op = if disable.contains(&id) || (!rollback && mode == Mode::Disable) {
                            Operation::Disable(id)
                        } else {
                            Operation::Enable(id)
                        };
                        lines.push(format!("{} 未执行 · {reason}", op.id()));
                        batch::archive::Record::new(
                            &op,
                            Some(&run.group),
                            batch::archive::Status::Skipped,
                            reason,
                            None,
                        )
                    })
                    .collect::<Vec<_>>();
                if let Err(e) = cx
                    .background_spawn(async move { run.profile.append(&skipped) })
                    .await
                {
                    lines.push(e)
                }
            }
            let summary = format!(
                "批量{}    已完成 {done}    未通过 {failures}    未执行 {remaining}",
                if rollback {
                    "还原快照"
                } else {
                    mode.label()
                }
            );
            weak.update(cx, |view, cx| {
                view.batch_running = false;
                view.stopping = false;
                view.checked.clear();
                view.finish(
                    format!("{summary}    ·    详见记录"),
                    failures > 0 || halted || remaining > 0,
                    cx,
                );
                view.history[0] = format!("{summary}    ·    {target}\n{}", lines.join("\n"));
                view.refilter(false, cx);
            })
            .ok();
        })
        .detach();
    }
}
