use super::*;

fn identity(t: &Target) -> String {
    format!("{} · {} · 用户 {}", t.model, t.serial, t.user)
}

impl Harmony {
    pub(super) fn show_archive(
        &mut self,
        batches: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(store), Some(target)) = (self.store.clone(), self.target.clone()) else {
            return;
        };
        if self.busy || self.scanning {
            return;
        }
        self.busy = true;
        let previous = (self.status.clone(), self.error);
        self.status = "正在读取本机历史…".into();
        cx.notify();
        let header = identity(&target);
        let snapshot = store.summary();
        let path = store.folder().join("history.jsonl").display().to_string();
        let job = cx.background_spawn(async move {
            store.check(&target)?;
            store.history()
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = job.await;
            weak.update_in(cx, |this, w, cx| {
                let history = match result {
                    Ok(records) => records,
                    Err(e) => {
                        if batches && let Some((_, report)) = this.unsaved_report() {
                            crate::archive_ui::Journal {
                                device: header,
                                baseline: snapshot,
                                warning: e.clone(),
                                content: crate::archive_ui::Content::Batches(vec![report]),
                            }
                            .open(w, cx);
                        }
                        return this.finish(Err(e), cx);
                    }
                };
                this.busy = false;
                (this.status, this.error) = previous;
                cx.notify();
                use crate::archive_ui::{Content, Item, Journal};
                let mut warning = String::new();
                if !history.damaged.is_empty() {
                    let lines = history
                        .damaged
                        .iter()
                        .take(5)
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join("、");
                    warning = format!(
                        "已跳过 {} 条损坏记录（行号 {lines}{}），原文件已保留。",
                        history.damaged.len(),
                        if history.damaged.len() > 5 { "…" } else { "" }
                    );
                }
                let content = if batches {
                    let fallback = this.unsaved_report();
                    let mut reports = history
                        .batches()
                        .into_iter()
                        .filter(|r| {
                            !fallback
                                .as_ref()
                                .is_some_and(|(id, _)| r.id.as_ref() == Some(id))
                        })
                        .map(|r| crate::archive_ui::Report {
                            title: r.operation,
                            note: if r.incomplete {
                                "批次记录不完整，请刷新设备核对实际状态。".into()
                            } else if r.id.is_none() {
                                "旧记录按操作与时间推断分组，可能缺少未执行项。".into()
                            } else {
                                String::new()
                            },
                            rows: r.rows.into_iter().map(Item::from).collect(),
                        })
                        .collect::<Vec<_>>();
                    if let Some((_, report)) = fallback {
                        reports.insert(0, report);
                    }
                    Content::Batches(reports)
                } else {
                    Content::History {
                        rows: history
                            .records
                            .into_iter()
                            .rev()
                            .filter(|r| r.status != "未执行")
                            .map(Item::from)
                            .collect(),
                        file: path,
                        harmony: true,
                    }
                };
                Journal {
                    device: header,
                    baseline: format!("首次快照 · {snapshot}"),
                    warning,
                    content,
                }
                .open(w, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn confirm_snapshot(
        &self,
        delta: Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(store), Some(target)) = (self.store.as_ref(), self.target.clone()) else {
            return;
        };
        let owner = cx.weak_entity();
        let snapshot = store.summary();
        let n = delta.restore.len();
        let counts = format!(
            "拟恢复 {n}　缺失跳过 {}　新增保留 {}　其他变化 {}",
            delta.skipped.len(),
            delta.added.len(),
            delta.changes.len()
        );
        let viewer = cx.new(|_| crate::smart_ui::diff::Viewer::harmony(&delta));
        let mut note = String::from(
            "仅补回系统允许恢复的缺失预装，含手动卸载项。保留新增应用，不回退版本、调整启停或还原数据。",
        );
        if n > 0 {
            note.push_str("请保持手机解锁，勿触碰屏幕。可中途停止。");
        }
        let preview = confirmation::Restore {
            device: format!("HarmonyOS · {}", identity(&target)),
            baseline: format!("首次快照 · {snapshot}"),
            viewer,
            summary: counts,
            note,
        };
        window.open_alert_dialog(cx, move |dialog, w, cx| {
            let owner = owner.clone();
            let approved = delta.restore.clone();
            let device = target.clone();
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
                if n > 0 {
                    owner
                        .update(cx, |view, cx| {
                            view.start_rollback(device.clone(), approved.clone(), cx)
                        })
                        .ok();
                }
                true
            })
        });
    }
}
