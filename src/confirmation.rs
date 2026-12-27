//! Confirmation layouts receive an immutable description of the operation.
//! Only the owning view holds the approved command and its execution callback.
use super::*;
use gpui_kit::{
    assets::IconName as Glyph,
    component::{dialog::AlertDialog, scroll::ScrollableElement},
};
use std::path::PathBuf;

pub(super) struct Restore {
    pub viewer: Entity<smart_ui::diff::Viewer>,
    pub device: String,
    pub baseline: String,
    pub summary: String,
    pub note: String,
}

impl Restore {
    pub fn render(&self, dialog: AlertDialog, w: &Window, cx: &App) -> AlertDialog {
        let diff = self.viewer.read(cx);
        let count = diff.planned_count();
        let empty = diff.is_empty();
        let mut body = v_flex()
            .gap_3()
            .w_full()
            .pt_1()
            .child(panels::context(&self.device, &self.baseline, cx))
            .child(self.viewer.clone());
        if !empty {
            let scope = if count == 0 {
                "没有可还原的项目"
            } else {
                "浏览差异不会改变执行清单"
            };
            body = body.child(
                v_flex()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(Icon::new(Glyph::ListChecks).small())
                                    .child(self.summary.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(workspace::accent(cx))
                                    .child(scope),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.note.clone()),
                    ),
            );
        }
        dialog
            .confirm()
            .centered()
            .width(w.rem_size() * if empty { 42. } else { 51. })
            .title(if count > 0 {
                "快照差异与还原"
            } else {
                "快照差异"
            })
            .description(body)
            .show_cancel(count > 0)
            .cancel_text("取消")
            .ok_text(if count == 0 {
                "关闭".to_owned()
            } else {
                format!("还原全部 {count} 项")
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    InstallApk,
    ReplaceApk,
    InstallHap,
    Disable,
    Enable,
    Uninstall,
    Restore,
    Keep,
}
impl Effect {
    fn action(self) -> &'static str {
        match self {
            Self::InstallApk => "安装 APK",
            Self::ReplaceApk => "覆盖安装",
            Self::InstallHap => "安装 HAP",
            Self::Disable => "停用",
            Self::Enable => "启用",
            Self::Uninstall => "卸载",
            Self::Restore => "恢复",
            Self::Keep => "停止跟踪",
        }
    }

    fn states(self) -> (&'static str, &'static str) {
        match self {
            Self::InstallApk | Self::InstallHap => ("未安装", "已安装"),
            Self::ReplaceApk => ("已安装", "替换当前版本"),
            Self::Disable => ("已启用", "已停用"),
            Self::Enable => ("已停用", "已启用"),
            Self::Uninstall => ("已安装", "已卸载"),
            Self::Restore => ("未安装", "已恢复"),
            Self::Keep => ("跟踪中", "停止跟踪"),
        }
    }

    fn transition(self, cx: &App) -> Div {
        let (from, to) = self.states();
        h_flex()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(from)
            .child(Icon::new(Glyph::ArrowRight).small())
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(match self {
                        Self::Uninstall => workspace::risk_color(Risk::High, cx),
                        Self::Disable | Self::ReplaceApk => workspace::risk_color(Risk::Medium, cx),
                        _ => workspace::accent(cx),
                    })
                    .child(to),
            )
    }

    fn variant(self) -> ButtonVariant {
        if self == Self::Uninstall {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Primary
        }
    }
}

pub(super) struct Item {
    pub name: String,
    pub package: String,
    pub kind: &'static str,
    pub version: Option<String>,
    pub risk: Option<Risk>,
    pub impact: Option<&'static str>,
}
impl Item {
    fn version(&self) -> &str {
        self.version
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("未知")
    }
    fn named(&self) -> bool {
        !self.name.is_empty() && self.name != self.package
    }
}

pub(super) struct Single {
    pub device: String,
    pub effect: Effect,
    pub app: Item,
    pub source: Option<PathBuf>,
    pub notice: String,
}
fn device(target: &str, cx: &App) -> Div {
    h_flex()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(Glyph::Smartphone).small())
        .child(div().flex_1().min_w_0().child(target.to_owned()))
}
fn notice(text: &str, effect: Effect, cx: &App) -> Div {
    let (icon, ink) = match effect {
        Effect::Uninstall => (Glyph::TriangleAlert, workspace::risk_color(Risk::High, cx)),
        Effect::Disable | Effect::ReplaceApk => {
            (Glyph::CircleAlert, workspace::risk_color(Risk::Medium, cx))
        }
        _ => (Glyph::Info, workspace::accent(cx)),
    };
    let destructive = effect == Effect::Uninstall;
    h_flex()
        .gap_2()
        .items_start()
        .when(destructive, |v| {
            v.p_3()
                .rounded(cx.theme().radius)
                .bg(cx.theme().danger.opacity(0.08))
        })
        .child(Icon::new(icon).small().text_color(ink))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(text.to_owned()),
        )
}
fn risk_text(risk: Risk, cx: &App) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(workspace::risk_color(risk, cx))
        .child(if risk == Risk::Unknown {
            "待核实"
        } else {
            risk.text()
        })
}
impl Single {
    pub fn render(&self, dialog: AlertDialog, w: &Window, cx: &App) -> AlertDialog {
        let app = &self.app;
        let effect = self.effect;
        let verb = effect.action();
        let title = match effect {
            Effect::InstallApk | Effect::InstallHap => format!("{verb}？"),
            Effect::Keep => "停止跟踪此应用？".to_owned(),
            _ => format!("{verb}此应用？"),
        };
        let version = match effect {
            Effect::InstallApk => app.kind.to_owned(),
            Effect::ReplaceApk => format!("{} · 当前版本代码 {}", app.kind, app.version()),
            Effect::Restore => "系统提供的预装应用 · 恢复后核实版本".into(),
            _ => format!("{} · 版本代码 {}", app.kind, app.version()),
        };
        let muted = cx.theme().muted_foreground;
        let info = v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(device(&self.device, cx))
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if app.named() {
                                app.name.clone()
                            } else {
                                app.package.clone()
                            }),
                    )
                    .when(app.named(), |v| {
                        v.child(div().text_xs().text_color(muted).child(app.package.clone()))
                    })
                    .child(div().text_xs().text_color(muted).child(version)),
            )
            .when_some(self.source.as_ref(), |v, path| {
                v.child(
                    h_flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .w_16()
                                .flex_shrink_0()
                                .text_color(muted)
                                .child("安装文件"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .child(path.display().to_string()),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .w_16()
                            .text_color(muted)
                            .child(if effect == Effect::Keep {
                                "本机记录"
                            } else {
                                "预期变化"
                            }),
                    )
                    .child(effect.transition(cx))
                    .when_some(app.risk, |v, risk| {
                        v.child(div().flex_1())
                            .child(div().text_xs().text_color(muted).child(
                                if effect == Effect::Disable {
                                    "停用风险"
                                } else {
                                    "卸载风险"
                                },
                            ))
                            .child(risk_text(risk, cx))
                    }),
            )
            .when_some(app.impact, |v, impact| {
                v.child(
                    h_flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .w_16()
                                .flex_shrink_0()
                                .text_color(muted)
                                .child("功能影响"),
                        )
                        .child(div().flex_1().min_w_0().child(impact)),
                )
            });
        dialog
            .confirm()
            .centered()
            .width(w.rem_size() * 35.)
            .title(title)
            .description(
                v_flex()
                    .w_full()
                    .gap_3()
                    .pt_2()
                    .child(
                        div()
                            .max_h(panels::list_height(w, 16., 23.))
                            .child(info)
                            .overflow_y_scrollbar()
                            .id("confirm-app"),
                    )
                    .child(notice(&self.notice, effect, cx)),
            )
            .cancel_text("取消")
            .ok_text(verb)
            .ok_variant(effect.variant())
    }
}

pub(super) fn unverified(w: &mut Window, cx: &mut App, apps: &[&Package]) {
    let rows: Vec<_> = apps.iter().map(|p| (p.name, p.id.clone())).collect();
    w.open_alert_dialog(cx, move |dialog, w, cx| {
        dialog
            .confirm()
            .centered()
            .title("无法核实应用版本")
            .description(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child("以下应用缺少有效的版本代码，未执行更改。请刷新设备后重试。")
                    .child(
                        div()
                            .max_h(panels::list_height(w, 14., 20.))
                            .children(
                                rows.iter().map(|(name, id)| {
                                    panels::row(cx).child(panels::app(name, id, cx))
                                }),
                            )
                            .overflow_y_scrollbar()
                            .id("unknown-versions"),
                    ),
            )
            .show_cancel(false)
            .ok_text("关闭")
    });
}

pub(super) struct Batch {
    pub device: String,
    pub effect: Effect,
    pub verb: &'static str,
    pub apps: Vec<Item>,
    pub skipped: usize,
    pub unverified: Vec<(String, String)>,
    pub notice: String,
}
impl Batch {
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.skipped > 0 {
            parts.push(format!(
                "已选 {} 项，跳过 {} 项",
                self.apps.len() + self.skipped,
                self.skipped
            ));
        }
        for risk in [
            Risk::High,
            Risk::Medium,
            Risk::Unknown,
            Risk::Optional,
            Risk::Low,
        ] {
            let count = self.apps.iter().filter(|a| a.risk == Some(risk)).count();
            if count > 0 {
                parts.push(format!(
                    "{} {count} 项",
                    if risk == Risk::Unknown {
                        "待核实"
                    } else {
                        risk.text()
                    }
                ));
            }
        }
        if parts.is_empty() {
            return match self.effect {
                Effect::Keep => "仅更新本机记录",
                Effect::Restore => "通过手机设置恢复",
                _ => "",
            }
            .into();
        }
        parts.join(" · ")
    }

    pub fn render(&self, dialog: AlertDialog, w: &Window, cx: &App) -> AlertDialog {
        let count = self.apps.len();
        let risk = self.apps.iter().any(|a| a.risk.is_some());
        let versions = self.apps.iter().any(|a| a.version.is_some());
        let heading = panels::heading(cx)
            .child(div().w_8().child("序号"))
            .child(div().flex_1().child("应用 / 包名"))
            .child(div().w_20().child("类型"))
            .when(versions, |v| v.child(div().w(rems(7.)).child("版本代码")))
            .when(risk, |v| {
                v.child(div().w_20().child(if self.effect == Effect::Disable {
                    "停用风险"
                } else {
                    "卸载风险"
                }))
            });
        let list = div()
            .max_h(panels::list_height(w, 21., 20.))
            .children(self.apps.iter().enumerate().map(|(i, app)| {
                let row = h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div()
                            .w_8()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child((i + 1).to_string()),
                    )
                    .child(panels::app(&app.name, &app.package, cx))
                    .child(div().w_20().flex_shrink_0().child(app.kind))
                    .when(versions, |v| {
                        v.child(
                            div()
                                .w(rems(7.))
                                .flex_shrink_0()
                                .text_xs()
                                .child(app.version().to_owned()),
                        )
                    })
                    .when(risk, |v| {
                        v.child(
                            div()
                                .w_20()
                                .flex_shrink_0()
                                .when_some(app.risk, |v, r| v.child(risk_text(r, cx))),
                        )
                    });
                panels::row(cx)
                    .flex_col()
                    .items_stretch()
                    .gap_1()
                    .child(row)
                    .when_some(app.impact, |v, impact| {
                        v.child(
                            div()
                                .pl(rems(2.75))
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(impact),
                        )
                    })
            }))
            .when(!self.unverified.is_empty(), |list| {
                list.child(panels::heading(cx).child("以下应用版本未核实，本次跳过"))
                    .children(
                        self.unverified
                            .iter()
                            .map(|(name, id)| panels::row(cx).child(panels::app(name, id, cx))),
                    )
            })
            .overflow_y_scrollbar()
            .id("confirm-batch");
        let body = v_flex()
            .w_full()
            .gap_3()
            .pt_2()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(device(&self.device, cx))
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if self.effect == Effect::Keep {
                                        "本机记录"
                                    } else {
                                        "预期变化"
                                    }),
                            )
                            .child(self.effect.transition(cx)),
                    )
                    .child(div().text_xs().child(self.summary())),
            )
            .when(!self.unverified.is_empty(), |v| {
                v.child(
                    div()
                        .text_sm()
                        .text_color(appearance::danger(cx))
                        .child(format!(
                            "{} 项版本未核实，已列在清单末尾。请刷新后重新核对。",
                            self.unverified.len()
                        )),
                )
            })
            .child(v_flex().child(heading).child(list))
            .child(notice(&self.notice, self.effect, cx))
            .when(self.effect != Effect::Keep, |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("按清单顺序逐项执行并核验。可中途停止，已完成的操作不会回滚。"),
                )
            });
        dialog
            .confirm()
            .centered()
            .width(w.rem_size() * 46.)
            .title(if self.effect == Effect::Keep {
                format!("保留 {count} 个应用的启用状态？")
            } else {
                format!("{} {} 个应用？", self.verb, count)
            })
            .description(body)
            .cancel_text("取消")
            .ok_text(format!("{} {count} 项", self.verb))
            .ok_variant(self.effect.variant())
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, Effect, Item, Risk};
    #[test]
    fn batch_counts_only_the_planned_apps_by_risk() {
        let apps = [Risk::High, Risk::High, Risk::Optional, Risk::Unknown]
            .into_iter()
            .enumerate()
            .map(|(ix, risk)| Item {
                name: String::new(),
                package: format!("com.test.app{ix}"),
                kind: "系统应用",
                version: None,
                risk: Some(risk),
                impact: None,
            })
            .collect();
        let preview = Batch {
            device: "Pad".into(),
            effect: Effect::Disable,
            verb: "批量停用",
            apps,
            skipped: 3,
            unverified: vec![],
            notice: String::new(),
        };
        assert_eq!(
            preview.summary(),
            "已选 7 项，跳过 3 项 · 高风险 2 项 · 待核实 1 项 · 按需 1 项"
        );
        assert_eq!(preview.apps.len(), 4);
    }
}
