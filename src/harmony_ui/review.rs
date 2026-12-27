use super::*;

impl Harmony {
    pub(super) fn returned(&self) -> usize {
        self.apps.iter().filter(|b| self.review.contains(b)).count()
    }
    pub(super) fn finish_review(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.review.issue.clone() {
            self.finish(Err(e), cx);
            return;
        }
        if self.review.damaged > 0 {
            self.checked.clear();
            self.finish(
                Ok(format!(
                    "跳过 {} 条损坏记录，跟踪可能不完整。请手动核对后勾选。",
                    self.review.damaged
                )),
                cx,
            );
            return;
        }
        self.checked = self.eligible_ids();
        self.finish(
            Ok(format!(
                "检查完成，{} 项重新出现，已选 {} 项。确认后才会卸载。",
                self.returned(),
                self.checked.len()
            )),
            cx,
        );
    }
    pub(super) fn review_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.returned();
        let eligible = self
            .apps
            .iter()
            .filter(|b| self.review.contains(b) && b.allowed())
            .count();
        let summary = if let Some(e) = &self.review.issue {
            e.clone()
        } else {
            format!(
                "{}　跟踪 {} 项　重新出现 {n} 项　可重新卸载 {eligible} 项",
                self.review.boot,
                self.review.tracked.len()
            )
        };
        v_flex().px_5().pb_3().gap_1().flex_shrink_0()
            .child(summary)
            .when(self.review.damaged > 0, |v| v.child(format!("历史损坏 {} 条，已关闭自动勾选，请核对应用后再操作。", self.review.damaged)))
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("仅检查已核实卸载且仍在跟踪的应用。无法区分系统与手动恢复，选择「保留」可停止跟踪。"))
    }
    pub(super) fn keep_button(
        &self,
        b: &Bundle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let app = b.clone();
        Button::new(SharedString::from(format!("hdc-keep-{}", b.id)))
            .small()
            .outline()
            .label("保留…")
            .accessibility_label(format!("保留{}", b.label))
            .disabled(self.scanning || self.busy || !self.review.contains(b))
            .on_click(cx.listener(move |view, _, w, cx| {
                let Some(target) = view.target.clone() else {
                    return;
                };
                let owner = cx.weak_entity();
                let app = app.clone();
                let effect = confirmation::Effect::Keep;
                let preview = confirmation::Single {
                    device: format!(
                        "HarmonyOS · {} · {} · 用户 {}",
                        target.model, target.serial, target.user
                    ),
                    effect,
                    app: view.review_app(&app, effect),
                    source: None,
                    notice:
                        "仅停止本机的重启跟踪，不更改设备。以后通过剪枝台再次卸载时会重新跟踪。"
                            .into(),
                };
                w.open_alert_dialog(cx, move |dialog, w, cx| {
                    let owner = owner.clone();
                    let app = app.clone();
                    let t = target.clone();
                    preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
                        owner
                            .update(cx, |view, cx| view.keep(t.clone(), app.clone(), cx))
                            .ok();
                        true
                    })
                });
            }))
    }
    fn keep(&mut self, t: Target, b: Bundle, cx: &mut Context<Self>) {
        if self.busy
            || self.scanning
            || self.scope != Scope::Review
            || self.target.as_ref() != Some(&t)
            || !self.review.contains(&b)
        {
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        self.busy = true;
        cx.notify();
        let id = b.id.clone();
        let job = cx.background_spawn(async move { store.keep(&t, &b) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            weak.update(cx, |view, cx| {
                let result = result.map(|_| {
                    view.review.tracked.remove(&id);
                    view.checked.remove(&id);
                    view.filter(false, cx);
                    "已停止跟踪，设备未更改。".into()
                });
                view.finish(result, cx)
            })
            .ok();
        })
        .detach();
    }
}
