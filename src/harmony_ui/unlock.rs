use super::*;
use crate::hdc::{StepError, store::Execution};
use std::time::Duration;

impl Harmony {
    fn waiting(
        weak: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        t: &Target,
        value: bool,
    ) -> Result<(), String> {
        weak.update(cx, |view, cx| {
            if !view.busy || view.target.as_ref() != Some(t) {
                return Err("设备或用户已切换，已停止。".into());
            }
            if view.stopping {
                return Err("已取消等待，未提交当前恢复请求。".into());
            }
            if view.waiting_for_unlock != value {
                view.waiting_for_unlock = value;
                cx.notify();
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?
    }

    // The retry boundary excludes the final tap. Each resumed attempt checks
    // the HDC target, snapshot and installed packages again, using fresh UI data.
    pub(super) async fn with_unlock<R: Send + 'static>(
        weak: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        h: &Hdc,
        t: &Target,
        mut attempt: impl Fn(&Hdc, &Target) -> Result<R, StepError> + Send + 'static,
    ) -> Result<R, String> {
        loop {
            let (bridge, target) = (h.clone(), t.clone());
            let (result, next) = cx
                .background_spawn(async move { (attempt(&bridge, &target), attempt) })
                .await;
            match result {
                Err(StepError::Locked) => attempt = next,
                other => return other.map_err(StepError::message),
            }
            Self::waiting(weak, cx, t, true)?;
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                Self::waiting(weak, cx, t, true)?;
                let (bridge, target) = (h.clone(), t.clone());
                let ready = cx
                    .background_spawn(async move { bridge.settings_ready(&target) })
                    .await;
                // The user may cancel even while an HDC probe is in flight.
                Self::waiting(weak, cx, t, true)?;
                if ready.map_err(StepError::message)? {
                    Self::waiting(weak, cx, t, false)?;
                    break;
                }
            }
        }
    }

    pub(super) async fn run_action(
        weak: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        h: &Hdc,
        t: &Target,
        store: Store,
        op: &Action,
        source: Source,
    ) -> Result<Execution, String> {
        let op = op.clone();
        Self::with_unlock(weak, cx, h, t, move |bridge, target| {
            let result = store.execute(bridge, target, &op, source);
            if matches!(result.result, Err(StepError::Locked)) {
                return Err(StepError::Locked);
            }
            Ok(result)
        })
        .await
    }

    pub(super) fn unlock_notice(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .mx_5()
            .mb_3()
            .px_3()
            .py_2()
            .gap_3()
            .rounded_md()
            .flex_shrink_0()
            .bg(cx.theme().warning.opacity(0.13))
            .child(Icon::new(IconName::CircleAlert).text_color(cx.theme().warning))
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("手机已锁屏，请在手机上解锁"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child("解锁后将自动继续。请保持 HDC 连接，解锁后暂勿触碰屏幕。"),
                    ),
            )
            .child(
                Button::new("hdc-unlock-cancel")
                    .outline()
                    .small()
                    .label(if self.stopping {
                        "正在取消…"
                    } else {
                        "取消等待"
                    })
                    .disabled(self.stopping)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stopping = true;
                        cx.notify();
                    })),
            )
    }
}
