use super::*;

impl Desk {
    pub(super) fn changed_count(&self) -> usize {
        self.profile.as_ref().map_or(0, |p| {
            self.apps().iter().filter(|app| p.changed(app)).count()
        })
    }

    pub(super) fn navigate(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || (self.filter == filter && filter != Filter::Review) {
            return;
        }
        window.focus(&self.focus, cx);
        if !self.filter.library() || !filter.library() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.checked.clear();
        self.filter = filter;
        self.group = 0;
        self.options.choice = Choice::All;
        self.refilter(true, cx);
        if matches!(filter, Filter::Review | Filter::Smart) {
            self.connect_adb(None, window, cx);
        }
    }

    pub(super) fn selectable(&self) -> BTreeSet<String> {
        self.indices
            .iter()
            .filter_map(|&i| self.apps().get(i))
            .filter(|p| self.markable(p))
            .map(|p| p.id.clone())
            .collect()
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
                .on_change(cx.listener(move |this, value: &bool, w, cx| {
                    w.focus(&this.focus, cx);
                    if *value {
                        this.checked.insert(id.clone());
                    } else {
                        this.checked.remove(&id);
                    }
                    this.refilter(false, cx);
                })),
        )
    }
    pub(super) fn check_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let visible = self.selectable();
        let n = visible.len();
        let count = self.checked.intersection(&visible).count();
        div().w_8().flex_shrink_0().child(
            Checkbox::new("mark-visible")
                .accessibility_label("全选筛选结果中可操作的应用")
                .tooltip("全选筛选结果中可操作的应用  Ctrl+A")
                .checked(n > 0 && count == n)
                .indeterminate(count > 0 && count < n)
                .disabled(self.busy || n == 0)
                .on_change(cx.listener(|this, _, w, cx| {
                    w.focus(&this.focus, cx);
                    let visible = this.selectable();
                    workspace::toggle_visible(&mut this.checked, visible);
                    this.refilter(false, cx);
                })),
        )
    }
    pub(super) fn group_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = workspace::tabs();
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
            tabs = tabs.child(
                workspace::tab(
                    ("batch-tab", group as usize),
                    format!("{label}  {n}"),
                    active,
                    cx,
                )
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.group == group {
                        return;
                    }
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
    fn planned(&self, mode: Mode) -> (Vec<String>, Vec<&Package>) {
        batch::preflight(self.apps(), &self.scope_indices, &self.checked, mode)
    }
    pub(super) fn batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bar = workspace::batch_bar(cx);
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
        let (on, on_unknown) = self.planned(Mode::Disable);
        let (off, off_unknown) = self.planned(Mode::Restore);
        let (on, off) = (on.len(), off.len());
        let disabled = self.busy || self.profile.is_none();
        bar.child(
            Button::new("choose-visible")
                .small()
                .ghost()
                .disabled(self.busy)
                .label("清空选择")
                .tooltip("清空全部勾选，包括筛选外的应用 · Esc")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.checked.clear();
                    this.refilter(false, cx)
                })),
        )
        .child(workspace::selection_summary(
            n,
            self.selectable().intersection(&self.checked).count(),
            cx,
        ))
        .child(
            workspace::selected_toggle(self.only_selected, self.busy, cx).on_click(cx.listener(
                |this, _, w, cx| {
                    this.only_selected = !this.only_selected;
                    this.options.choice = Choice::All;
                    this.search.update(cx, |s, cx| s.set_value("", w, cx));
                    this.refilter(true, cx);
                },
            )),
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
                    .label(if off == 0 && !off_unknown.is_empty() {
                        "恢复受限…".to_owned()
                    } else {
                        format!("批量恢复  {off}")
                    })
                    .disabled(disabled || (off == 0 && off_unknown.is_empty()))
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
                .label(if on == 0 && !on_unknown.is_empty() {
                    "停用受限…".to_owned()
                } else if review {
                    format!("重新停用  {on}")
                } else {
                    format!("批量停用  {on}")
                })
                .disabled(disabled || (on == 0 && on_unknown.is_empty()))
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
        let (ids, unknown) = self.planned(mode);
        let n = ids.len();
        if n == 0 {
            if !unknown.is_empty() {
                confirmation::unverified(window, cx, &unknown);
            }
            return;
        }
        use confirmation::{Batch, Effect};
        let Some(plan) = batch::Approval::capture(device, s, &ids) else {
            return;
        };
        let (effect, verb, mut note) = match mode {
            Mode::Disable if self.filter == Filter::Review => (
                Effect::Disable,
                "重新停用",
                "这些应用可能由系统或用户重新启用。请确认仍要停用，应用和数据会保留。".to_owned(),
            ),
            Mode::Disable => (
                Effect::Disable,
                "批量停用",
                "暂停相关服务，保留应用和数据。之后可以重新启用。".to_owned(),
            ),
            Mode::Restore => (
                Effect::Enable,
                "批量恢复",
                "重新启用清单中的应用，并将它们移出重启检查记录。".to_owned(),
            ),
            Mode::Keep => (
                Effect::Keep,
                "保留启用",
                "仅从本机的重启检查记录中移除这些应用，设备上的启用状态不变。".to_owned(),
            ),
        };
        if ids.iter().any(|p| p == "com.baidu.input_huawei") {
            match mode {
                Mode::Disable => note.push_str("将同步停用百度键盘，默认输入法受保护。"),
                Mode::Restore => note.push_str("百度键盘将重新加入可选输入法。"),
                Mode::Keep => {}
            }
        }
        let preview = Batch {
            device: format!(
                "Android · {} · {} · 用户 {}",
                s.model, device.serial, s.user
            ),
            effect,
            verb,
            skipped: self.checked.len() - n,
            unverified: unknown
                .iter()
                .map(|p| (p.name.to_owned(), p.id.clone()))
                .collect(),
            apps: plan
                .apps
                .iter()
                .map(|p| self.review_app(p, effect))
                .collect(),
            notice: note,
        };
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, w, cx| {
            let (weak, approved) = (weak.clone(), ids.clone());
            let frozen = plan.clone();
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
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
        if self.busy || ids.is_empty() || self.planned(mode).0 != ids {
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
        if let Some(p) = plan.apps.iter().find(|p| !p.version_known()) {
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
