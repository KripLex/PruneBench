use super::*;

fn identity(t: &Target) -> String {
    format!("{} · {} · 用户 {}", t.model, t.serial, t.user)
}

impl Harmony {
    pub(super) fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let path = store.folder().display().to_string();
        let job = cx.background_spawn(async move { store.history() });
        cx.spawn_in(window, async move |weak, cx| {
            let result = job.await;
            weak.update_in(cx, |this, w, cx| {
                let history = match result {
                    Ok(records) => records,
                    Err(e) => return this.finish(Err(e), cx),
                };
                this.busy = false;
                (this.status, this.error) = previous;
                cx.notify();
                let records = history.records;
                let mut count = match records.len() {
                    0 => "暂无操作记录".to_owned(),
                    n if n > 200 => format!("共 {n} 条记录，显示最近 200 条"),
                    n => format!("共 {n} 条记录，最新在前"),
                };
                if !history.damaged.is_empty() {
                    let lines = history
                        .damaged
                        .iter()
                        .take(5)
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join("、");
                    count.push_str(&format!(
                        "。跳过 {} 条损坏记录（行号 {lines}{}），原文件已保留。",
                        history.damaged.len(),
                        if history.damaged.len() > 5 { "…" } else { "" }
                    ));
                }
                w.open_dialog(cx, move |dialog, w, cx| {
                    dialog
                        .centered()
                        .width(w.rem_size() * 41.)
                        .title("操作历史")
                        .child(div().text_sm().child(header.clone()))
                        .child(div().text_sm().child(format!("首次快照 · {snapshot}")))
                        .child(div().text_sm().child(count.clone()))
                        .child(
                            div()
                                .id("hdc-history-list")
                                .max_h(rems(18.))
                                .overflow_y_scroll()
                                .children(records.iter().rev().take(200).map(|r| {
                                    let version = r
                                        .version
                                        .map(|v| format!(" · 版本代码 {v}"))
                                        .unwrap_or_default();
                                    v_flex()
                                        .gap_1()
                                        .py_2()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!(
                                                    "{} · {} · {}",
                                                    r.operation, r.label, r.status
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!(
                                                    "{} · {}{version}",
                                                    r.time, r.package
                                                )),
                                        )
                                        .child(div().text_sm().child(r.detail.clone()))
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("本机目录 · {path}")),
                        )
                });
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
            "可还原 {n} · 缺失但跳过 {} · 新增保留 {} · 其他变化 {}",
            delta.skipped.len(),
            delta.added.len(),
            delta.changes.len()
        );
        let mut rows = delta
            .restore
            .iter()
            .map(|b| format!("还原 · {} · {}", b.label, b.id))
            .collect::<Vec<_>>();
        for (prefix, items) in [
            ("跳过", delta.skipped),
            ("保留", delta.added),
            ("不更改", delta.changes),
        ] {
            rows.extend(items.into_iter().map(|s| format!("{prefix} · {s}")));
        }
        if rows.is_empty() {
            rows.push("未发现应用清单、版本或启用状态差异。".into())
        }
        window.open_alert_dialog(cx,move|dialog,w,cx|{
            let owner=owner.clone();
            let approved=delta.restore.clone();
            let device=target.clone();
            dialog.confirm().centered().width(w.rem_size()*41.)
                .title("还原首次快照")
                .description(v_flex().w_full().gap_2()
                    .child(identity(&target))
                    .child(format!("首次快照 · {snapshot}"))
                    .child(div().text_color(cx.theme().foreground).child(counts.clone()))
                    .child(div().id("hdc-snapshot-diff").max_h(rems(12.)).overflow_y_scroll()
                        .children(rows.iter().map(|row|div().py_2().border_t_1().border_color(cx.theme().border).text_sm().child(row.clone()))))
                    .child("仅补回系统可恢复的缺失预装，包含手动卸载项。不会删除新增应用、回退版本、调整启停状态或还原数据。")
                    .when(n>0,|v|v.child("请保持手机解锁，勿触碰屏幕。将逐项恢复并核验，可中途停止。")))
                .show_cancel(n>0).cancel_text("取消")
                .ok_text(if n>0{"一键还原"}else{"关闭"})
                .on_ok(move|_,_,cx|{
                    if n>0{
                        owner.update(cx,|view,cx|view.start_rollback(device.clone(),approved.clone(),cx)).ok();
                    }
                    true
                })
        });
    }
}
