use super::*;
use crate::hdc::StepError;

impl Scope {
    pub(super) fn has_batch(self) -> bool {
        matches!(
            self,
            Self::Smart | Self::Optional | Self::Recoverable | Self::Review
        )
    }
    fn eligible(self, b: &Bundle) -> bool {
        match self {
            Self::Optional | Self::Review => b.allowed(),
            Self::Recoverable => b.flags.is_none(),
            _ => false,
        }
    }
}

// Keep a frozen copy in display order. The live list changes after every verified step.
#[derive(Clone, PartialEq, Eq)]
struct Plan {
    target: Target,
    restore: bool,
    rollback: bool,
    recheck: bool,
    apps: Vec<Bundle>,
}
impl Plan {
    fn verb(&self) -> &'static str {
        if self.recheck {
            "重新卸载"
        } else if self.rollback {
            "还原"
        } else if self.restore {
            "恢复"
        } else {
            "卸载"
        }
    }
    fn operation(&self) -> &'static str {
        if self.recheck {
            "重新卸载"
        } else if self.rollback {
            "快照还原"
        } else if self.restore {
            "批量恢复"
        } else {
            "批量卸载"
        }
    }
    fn target_label(&self) -> String {
        format!(
            "{} · {} · 用户 {}",
            self.target.model, self.target.serial, self.target.user
        )
    }
}
enum Entry {
    Verified(String),
    Rejected(String),
    Unverified(String),
}
impl Entry {
    fn detail(&self) -> (&'static str, &str) {
        match self {
            Self::Verified(s) => ("已核实", s),
            Self::Rejected(s) => ("未成功", s),
            Self::Unverified(s) => ("未核实", s),
        }
    }
}
pub(super) struct Batch {
    position: crate::hdc::store::Position,
    plan: Plan,
    entries: Vec<Entry>,
    finished: bool,
    warning: Option<String>,
}
impl Batch {
    fn next(&self, stopping: bool) -> Option<Action> {
        if self.finished
            || stopping
            || self.warning.is_some()
            || matches!(self.entries.last(), Some(Entry::Unverified(_)))
        {
            return None;
        }
        let app = self.plan.apps.get(self.entries.len())?.clone();
        Some(if self.plan.restore {
            Action::Restore(app)
        } else {
            Action::Remove(app)
        })
    }
    fn summary(&self) -> String {
        let verified = self
            .entries
            .iter()
            .filter(|e| matches!(e, Entry::Verified(_)))
            .count();
        let pending = self.plan.apps.len() - self.entries.len();
        let failed = self.entries.len() - verified;
        let state = if pending > 0 {
            "已停止"
        } else {
            "已结束"
        };
        format!(
            "批量{}{state} · 已核实 {verified} 项 · 未成功或未核实 {failed} 项 · 未执行 {pending} 项 {}",
            self.plan.verb(),
            self.warning.as_deref().unwrap_or_default()
        )
    }
}

impl Harmony {
    pub(super) fn selectable(&self, b: &Bundle) -> bool {
        if self.scope == Scope::Smart {
            self.suggest(b)
        } else {
            self.scope.eligible(b)
        }
    }
    pub(super) fn running(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| !b.finished)
    }
    fn eligible(&self) -> impl Iterator<Item = &Bundle> {
        self.indices
            .iter()
            .filter_map(|&ix| self.displayed().get(ix))
            .filter(|b| self.selectable(b))
    }
    pub(super) fn eligible_ids(&self) -> BTreeSet<String> {
        self.eligible().map(|b| b.id.clone()).collect()
    }
    fn plan(&self) -> Option<Plan> {
        if self.busy || self.scanning || self.checked.is_empty() {
            return None;
        }
        let apps = self
            .scope_indices
            .iter()
            .filter_map(|&i| self.displayed().get(i))
            .filter(|b| self.selectable(b))
            .filter(|b| self.checked.contains(&b.id))
            .cloned()
            .collect::<Vec<_>>();
        if apps.len() != self.checked.len() {
            return None;
        }
        Some(Plan {
            target: self.target.clone()?,
            restore: self.scope == Scope::Recoverable,
            rollback: false,
            recheck: self.scope == Scope::Review,
            apps,
        })
    }
    pub(super) fn row_check(&self, b: &Bundle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = b.id.clone();
        div().w_6().flex_shrink_0().child(
            Checkbox::new(SharedString::from(format!("hdc-check-{id}")))
                .accessibility_label(format!("选择{} {}", b.label, id))
                .checked(self.checked.contains(&id))
                .disabled(
                    self.busy || self.scanning || self.target.is_none() || !self.selectable(b),
                )
                .on_change(cx.listener(move |this, checked: &bool, w, cx| {
                    w.focus(&this.focus, cx);
                    if this.busy || this.scanning {
                        return;
                    }
                    if *checked && this.eligible_ids().contains(&id) {
                        this.checked.insert(id.clone());
                    } else {
                        this.checked.remove(&id);
                    }
                    this.filter(false, cx);
                })),
        )
    }
    pub(super) fn check_all(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let total = self.eligible().count();
        let count = self
            .eligible()
            .filter(|b| self.checked.contains(&b.id))
            .count();
        div().w_6().flex_shrink_0().child(
            Checkbox::new("hdc-check-all")
                .accessibility_label("全选筛选结果中可操作的应用")
                .tooltip("全选筛选结果中可操作的应用  Ctrl+A")
                .checked(total > 0 && count == total)
                .indeterminate(count > 0 && count < total)
                .disabled(self.busy || self.scanning || self.target.is_none() || total == 0)
                .on_change(cx.listener(|this, _, w, cx| {
                    w.focus(&this.focus, cx);
                    if this.busy || this.scanning {
                        return;
                    }
                    let ids = this.eligible_ids();
                    workspace::toggle_visible(&mut this.checked, ids);
                    this.filter(false, cx);
                })),
        )
    }
    pub(super) fn batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = workspace::batch_bar(cx);
        if let Some(batch) = self.batch.as_ref().filter(|b| !b.finished) {
            let total = batch.plan.apps.len();
            let done = batch.entries.len();
            return bar
                .child(div().flex_1().child(format!(
                    "批量{} · 已处理 {done} / {total}",
                    batch.plan.verb()
                )))
                .child(
                    Button::new("hdc-batch-stop")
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
                            cx.notify()
                        })),
                );
        }
        let count = self.checked.len();
        let restore = self.scope == Scope::Recoverable;
        bar.child(
            Button::new("hdc-uncheck")
                .ghost()
                .small()
                .label("清空选择")
                .tooltip("清空全部勾选，包括筛选外的应用 · Esc")
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.checked.clear();
                    this.filter(false, cx)
                })),
        )
        .child(workspace::selection_summary(
            count,
            self.eligible()
                .filter(|b| self.checked.contains(&b.id))
                .count(),
            cx,
        ))
        .child(
            workspace::selected_toggle(self.only_selected, self.busy, cx).on_click(cx.listener(
                |this, _, w, cx| {
                    this.only_selected = !this.only_selected;
                    this.options.choice = Choice::All;
                    this.search.update(cx, |s, cx| s.set_value("", w, cx));
                    this.filter(true, cx);
                },
            )),
        )
        .child(
            Button::new("hdc-batch")
                .outline()
                .small()
                .label(if self.scope == Scope::Review {
                    "批量重新卸载…"
                } else if restore {
                    "批量恢复…"
                } else {
                    "批量卸载…"
                })
                .disabled(count == 0 || self.busy || self.scanning || self.target.is_none())
                .on_click(cx.listener(|this, _, w, cx| this.confirm_batch(w, cx))),
        )
    }
    fn confirm_batch(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan() else { return };
        use confirmation::{Batch as Preview, Effect};
        let (effect, verb, note) = if plan.recheck {
            (
                Effect::Uninstall,
                "批量重新卸载",
                "这些应用可能由系统或用户恢复，请确认不再需要。将请求保留数据，但无法保证数据保留或应用可恢复，请先备份。",
            )
        } else if plan.restore {
            (
                Effect::Restore,
                "批量恢复",
                "将逐项打开手机设置并恢复应用。请保持手机解锁，勿触碰屏幕。恢复应用不保证找回数据。",
            )
        } else {
            (
                Effect::Uninstall,
                "批量卸载",
                "将请求系统保留数据。数据可能丢失，应用也可能无法恢复，请先备份。",
            )
        };
        let preview = Preview {
            device: format!("HarmonyOS · {}", plan.target_label()),
            effect,
            verb,
            skipped: 0,
            unverified: vec![],
            apps: plan
                .apps
                .iter()
                .map(|b| self.review_app(b, effect))
                .collect(),
            notice: note.into(),
        };
        let owner = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, w, cx| {
            let owner = owner.clone();
            let approved = plan.clone();
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
                owner
                    .update(cx, |this, cx| this.start_batch(approved.clone(), cx))
                    .ok();
                true
            })
        });
    }
    fn start_batch(&mut self, plan: Plan, cx: &mut Context<Self>) {
        if self.plan().as_ref() != Some(&plan) {
            return;
        }
        self.dispatch(plan, cx);
    }
    pub(super) fn start_rollback(
        &mut self,
        target: Target,
        apps: Vec<Bundle>,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.scanning || self.target.as_ref() != Some(&target) || apps.is_empty() {
            return;
        }
        let mut ids = BTreeSet::new();
        if apps.iter().any(|a| {
            a.flags.is_some() || !ids.insert(&a.id) || self.apps.iter().any(|b| b.id == a.id)
        }) {
            self.finish(Err("应用清单已变化，请重新比对。".into()), cx);
            return;
        }
        self.dispatch(
            Plan {
                target,
                apps,
                restore: true,
                rollback: true,
                recheck: false,
            },
            cx,
        )
    }
    fn dispatch(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let (Some(bridge), Some(store)) = (self.bridge.clone(), self.store.clone()) else {
            return;
        };
        let source = if plan.recheck {
            Source::Recheck
        } else if plan.rollback {
            Source::Rollback
        } else {
            Source::Batch
        };
        let target = plan.target.clone();
        let position = crate::hdc::store::Position::new(plan.apps.len());
        self.batch = Some(Batch {
            position: position.clone(),
            plan,
            entries: vec![],
            finished: false,
            warning: None,
        });
        self.busy = true;
        self.error = false;
        self.stopping = false;
        self.checked.clear();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            loop {
                let op = weak
                    .update(cx, |view, cx| {
                        if view.target.as_ref() != Some(&target) {
                            return None;
                        }
                        let batch = view.batch.as_ref()?;
                        let op = batch.next(view.stopping)?;
                        let ix = batch.entries.len();
                        let app = &batch.plan.apps[ix];
                        view.status = format!(
                            "正在{}并核验 {}/{} · {} · {}{}",
                            batch.plan.verb(),
                            ix + 1,
                            batch.plan.apps.len(),
                            app.label,
                            app.id,
                            if batch.plan.restore {
                                " · 请保持解锁，勿触碰手机"
                            } else {
                                ""
                            }
                        );
                        cx.notify();
                        Some((op, ix))
                    })
                    .ok()
                    .flatten();
                let Some((op, ix)) = op else { break };
                let result = Self::run_action(
                    &weak,
                    cx,
                    &bridge,
                    &target,
                    store.for_step(position.at(ix)),
                    &op,
                    source,
                )
                .await;
                let result = match result {
                    Ok(result) => result,
                    Err(reason) => {
                        weak.update(cx, |view, _| {
                            if let Some(batch) = &mut view.batch {
                                batch.warning = Some(reason)
                            }
                        })
                        .ok();
                        break;
                    }
                };
                if weak
                    .update(cx, |view, cx| {
                        let entry = match result.result {
                            Err(StepError::Locked) => unreachable!("handled by run_action"),
                            Ok(value) => Entry::Verified(view.apply_verified(&target, &op, value)),
                            Err(StepError::Rejected(reason)) => Entry::Rejected(reason),
                            Err(StepError::Halt(reason)) => {
                                view.recoverable = None;
                                Entry::Unverified(reason)
                            }
                        };
                        if let Some(batch) = &mut view.batch {
                            batch.warning = result.log_error;
                            batch.entries.push(entry)
                        }
                        view.filter(false, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            let tail = weak
                .update(cx, |view, _| {
                    let batch = view.batch.as_ref()?;
                    let done = batch.entries.len();
                    if done == batch.plan.apps.len() {
                        return None;
                    }
                    let why = batch.warning.clone().unwrap_or_else(|| {
                        if view.stopping {
                            "用户停止批次".into()
                        } else {
                            "前一项未核实，批次已停止".into()
                        }
                    });
                    Some((
                        position.at(done),
                        batch.plan.apps[done..].to_vec(),
                        batch.plan.operation(),
                        why,
                    ))
                })
                .ok()
                .flatten();
            let saved = if let Some((pos, apps, operation, reason)) = tail {
                cx.background_spawn(async move {
                    store.log_remaining(&target, &pos, &apps, operation, &reason)
                })
                .await
            } else {
                Ok(())
            };
            weak.update(cx, |view, cx| {
                let Some(batch) = &mut view.batch else { return };
                if let Err(e) = saved {
                    batch.warning = Some(format!(
                        "{} {e}",
                        batch.warning.as_deref().unwrap_or_default()
                    ));
                }
                batch.finished = true;
                let summary = batch.summary();
                let errors = batch.warning.is_some()
                    || batch
                        .entries
                        .iter()
                        .any(|e| !matches!(e, Entry::Verified(_)));
                view.finish(if errors { Err(summary) } else { Ok(summary) }, cx);
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn unsaved_report(&self) -> Option<(String, crate::archive_ui::Report)> {
        let batch = self.batch.as_ref()?;
        let warning = batch.warning.as_ref()?;
        use crate::archive_ui::{Item, Report};
        let stopped = batch.entries.len() < batch.plan.apps.len();
        let rows = batch
            .plan
            .apps
            .iter()
            .enumerate()
            .map(|(i, app)| {
                let (status, detail) = batch
                    .entries
                    .get(i)
                    .map(Entry::detail)
                    .unwrap_or(("未执行", "批次已停止。"));
                Item {
                    name: app.label.clone(),
                    package: app.id.clone(),
                    operation: batch.plan.verb().into(),
                    status: status.into(),
                    detail: detail.into(),
                    version: app.flags.as_ref().map(|f| f.version.to_string()),
                    time: String::new(),
                    source: String::new(),
                    position: Some(i + 1),
                    batch_id: Some(batch.position.id.clone()),
                }
            })
            .collect();
        let title = format!(
            "最近一次批量{} · {}",
            batch.plan.verb(),
            if stopped { "已停止" } else { "已结束" }
        );
        Some((
            batch.position.id.clone(),
            Report {
                title,
                note: format!("本次会话的结果 · {warning}"),
                rows,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Batch, Bundle, Entry, Plan, Scope, Target};
    fn batch() -> Batch {
        let apps = ["com.example.one", "com.example.two", "com.example.three"]
            .into_iter()
            .map(|id| Bundle {
                id: id.into(),
                label: "同名应用".into(),
                flags: None,
            })
            .collect();
        Batch {
            position: crate::hdc::store::Position::new(3),
            plan: Plan {
                target: Target {
                    serial: "USB".into(),
                    settings_install: None,
                    model: "Phone".into(),
                    user: 100,
                },
                apps,
                restore: true,
                rollback: false,
                recheck: false,
            },
            entries: vec![],
            finished: false,
            warning: None,
        }
    }
    #[test]
    fn log_failure_stops_queue() {
        let mut queue = batch();
        queue.entries.push(Entry::Verified("ok".into()));
        queue.warning = Some("写入失败".into());
        assert!(queue.next(false).is_none());
        assert!(queue.summary().contains("写入失败"));
    }
    #[test]
    fn queue_is_ordered_and_stops_after_unverified_result() {
        let mut queue = batch();
        assert!(matches!(queue.next(false),Some(Action::Restore(b)) if b.id=="com.example.one"));
        queue.entries.push(Entry::Rejected("refused".into()));
        assert!(matches!(queue.next(false),Some(Action::Restore(b)) if b.id=="com.example.two"));
        queue
            .entries
            .push(Entry::Unverified("lost connection".into()));
        assert!(queue.next(false).is_none());
        assert!(queue.summary().contains("未执行 1 项"));
    }
    #[test]
    fn stop_does_not_discard_completed_steps() {
        let mut queue = batch();
        let app = &queue.plan.apps[0];
        assert!(!Scope::Optional.eligible(app));
        assert!(!Scope::All.eligible(app));
        assert!(Scope::Recoverable.eligible(app));
        queue.entries.push(Entry::Verified("restored".into()));
        assert!(queue.next(true).is_none());
        queue.finished = true;
        assert!(queue.next(false).is_none());
        assert!(queue.summary().contains("已核实 1 项"));
        assert!(queue.summary().contains("未执行 2 项"));
    }
}
