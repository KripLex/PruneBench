use super::*;
use crate::hdc::store::{Preview, Review, Source, Store};
use crate::hdc::{Action, Bundle, Hap, Hdc, Target};
mod archive;
mod multi;
mod review;
mod smart;
mod unlock;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Smart,
    Preinstalled,
    Optional,
    Recoverable,
    System,
    All,
    Review,
}
impl Scope {
    fn matches(self, b: &Bundle) -> bool {
        match self {
            Self::All | Self::Review => true,
            Self::Preinstalled => b.flags.as_ref().is_some_and(|f| f.preinstalled),
            Self::Smart | Self::Optional => b.marked_removable(),
            Self::Recoverable => true,
            Self::System => b.flags.as_ref().is_some_and(|f| f.system),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Smart => "智能精简",
            Self::All => "全部应用",
            Self::Review => "重启后检查",
            Self::Preinstalled => "预装应用",
            Self::Optional => "可卸载预装",
            Self::Recoverable => "可恢复预装",
            Self::System => "系统应用",
        }
    }
}
pub(super) struct Harmony {
    owner: WeakEntity<Desk>,
    bridge: Option<Hdc>,
    devices: Vec<String>,
    target: Option<Target>,
    store: Option<Store>,
    review: Review,
    apps: Vec<Bundle>,
    recoverable: Option<Vec<Bundle>>,
    checked: BTreeSet<String>,
    batch: Option<multi::Batch>,
    removed_versions: std::collections::BTreeMap<(String, u32, String), u64>,
    scope: Scope,
    scene: usize,
    only_suggested: bool,
    facts: crate::hdc::smart::Facts,
    search: Entity<InputState>,
    _sub: Subscription,
    indices: Vec<usize>,
    scroll: UniformListScrollHandle,
    scanning: bool,
    stopping: bool,
    busy: bool,
    waiting_for_unlock: bool,
    status: String,
    error: bool,
}
impl Harmony {
    pub(super) fn new(
        owner: WeakEntity<Desk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用名称或包名"));
        let sub = cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(true, cx)
            }
        });
        let mut view = Self {
            owner,
            bridge: None,
            devices: vec![],
            target: None,
            store: None,
            review: Review::default(),
            apps: vec![],
            recoverable: None,
            checked: BTreeSet::new(),
            batch: None,
            removed_versions: Default::default(),
            scope: Scope::Smart,
            scene: 0,
            only_suggested: false,
            facts: Default::default(),
            search,
            _sub: sub,
            indices: vec![],
            scroll: UniformListScrollHandle::new(),
            scanning: false,
            stopping: false,
            busy: false,
            waiting_for_unlock: false,
            status: String::new(),
            error: false,
        };
        view.refresh(None, false, window, cx);
        view
    }
    fn displayed(&self) -> &[Bundle] {
        if self.scope == Scope::Recoverable {
            self.recoverable.as_deref().unwrap_or_default()
        } else {
            &self.apps
        }
    }
    fn filter(&mut self, reset: bool, cx: &mut Context<Self>) {
        let q = self.search.read(cx).value().trim().to_lowercase();
        self.indices = self
            .displayed()
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                self.scope.matches(b)
                    && (self.scope != Scope::Review || self.review.contains(b))
                    && (self.scope != Scope::Smart || !self.only_suggested || self.suggest(b))
                    && (q.is_empty()
                        || b.label.to_lowercase().contains(&q)
                        || b.id.to_lowercase().contains(&q)
                        || (self.scope == Scope::Smart && self.matches_advice(b, &q)))
            })
            .map(|(i, _)| i)
            .collect();
        if self.scope == Scope::Smart {
            self.indices.sort_by_key(|&ix| {
                let app = &self.apps[ix];
                let a = self.facts.assess(app, self.scene);
                (std::cmp::Reverse(a.priority), a.risk)
            });
        }
        if !self.checked.is_empty() {
            let eligible = self.eligible_ids();
            self.checked.retain(|id| eligible.contains(id));
        }
        if reset && !self.indices.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top)
        }
        cx.notify()
    }
    fn read_recovery(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.scanning {
            return;
        }
        let (Some(h), Some(t)) = (self.bridge.clone(), self.target.clone()) else {
            return;
        };
        self.scope = Scope::Recoverable;
        self.checked.clear();
        self.busy = true;
        self.error = false;
        self.recoverable = None;
        self.status = "正在读取手机「恢复应用」，请保持解锁，暂时不要操作手机…".into();
        self.filter(true, cx);
        cx.spawn(async move |weak, cx| {
            let result = Self::with_unlock(&weak, cx, &h, &t, Hdc::recoverable).await;
            weak.update(cx, |this, cx| {
                let message = result.map(|entries| {
                    let n = entries.len();
                    this.recoverable = Some(entries);
                    format!("系统提供 {n} 个可恢复应用。恢复期间请保持手机解锁。")
                });
                this.filter(true, cx);
                this.finish(message, cx)
            })
            .ok();
        })
        .detach();
    }
    fn finish(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.scanning = false;
        self.waiting_for_unlock = false;
        self.stopping = false;
        self.busy = false;
        self.error = result.is_err();
        self.status = result.unwrap_or_else(|e| e);
        cx.notify()
    }
    fn refresh(
        &mut self,
        wanted: Option<String>,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.scanning {
            return;
        }
        let checking = self.scope == Scope::Review && !preview;
        let expected = if preview {
            let Some(t) = self.target.clone() else { return };
            if self.store.is_none() {
                return;
            }
            Some(t)
        } else if checking {
            self.target
                .clone()
                .filter(|t| Some(&t.serial) == wanted.as_ref())
        } else {
            None
        };
        self.scanning = true;
        self.review = Review::default();
        let prior = self.store.take();
        self.batch = None;
        self.facts = Default::default();
        self.only_suggested = false;
        self.checked.clear();
        self.error = false;
        self.target = None;
        self.recoverable = None;
        if self.scope == Scope::Recoverable {
            self.scope = Scope::Optional
        }
        self.apps.clear();
        self.devices.clear();
        self.status = "正在查找已授权的 HDC 设备…".into();
        self.filter(true, cx);
        cx.spawn_in(window, async move |weak, cx| {
            let mut comparison = None;
            let result = async {
                let (bridge, devices) = cx
                    .background_spawn(async move {
                        let h = Hdc::find()?;
                        let devices = h.devices()?;
                        Ok::<_, String>((h, devices))
                    })
                    .await?;
                if let Some(t) = &expected
                    && !devices.contains(&t.serial)
                {
                    return Err("原设备已断开，已停止比对。".into());
                }
                let serial = wanted
                    .filter(|s| devices.contains(s))
                    .or_else(|| (devices.len() == 1).then(|| devices[0].clone()));
                weak.update(cx, |this, cx| {
                    this.bridge = Some(bridge.clone());
                    this.devices = devices;
                    this.status = "正在读取应用清单…".into();
                    cx.notify();
                })
                .map_err(|e| e.to_string())?;
                let Some(serial) = serial else {
                    return Ok("请在左侧选择鸿蒙设备。".into());
                };
                let h = bridge.clone();
                let (target, apps) = cx.background_spawn(async move { h.list(&serial) }).await?;
                if expected.as_ref().is_some_and(|t| t != &target) {
                    return Err("设备或用户已切换，已停止比对。".into());
                }
                let ids = apps.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
                weak.update(cx, |this, cx| {
                    this.target = Some(target.clone());
                    this.apps = apps;
                    this.status = format!("正在核对预装属性 · 0 / {}", ids.len());
                    this.filter(true, cx);
                })
                .map_err(|e| e.to_string())?;
                let mut offset = 0;
                let mut missing = 0;
                for chunk in ids.chunks(32) {
                    let (h, t, names) = (bridge.clone(), target.clone(), chunk.to_vec());
                    let flags = cx
                        .background_spawn(async move { h.flags(&t, &names) })
                        .await?;
                    let stopped = weak
                        .update(cx, |this, cx| {
                            for f in flags {
                                if f.is_none() {
                                    missing += 1
                                }
                                this.apps[offset].flags = f;
                                offset += 1;
                            }
                            this.status = format!("正在核对预装属性 · {offset} / {}", ids.len());
                            this.filter(false, cx);
                            this.stopping
                        })
                        .map_err(|e| e.to_string())?;
                    if stopped {
                        break;
                    }
                }
                let total = ids.len();
                let apps = weak
                    .update(cx, |this, cx| {
                        this.status = if offset == total {
                            "正在分析模块依赖和进程内存…"
                        } else {
                            "正在核对设备…"
                        }
                        .into();
                        cx.notify();
                        this.apps.clone()
                    })
                    .map_err(|e| e.to_string())?;
                let (facts, store, review, bridge, target, apps) = cx
                    .background_spawn(async move {
                        let facts = if offset == total {
                            bridge.sample(&target, &apps, missing == 0)
                        } else {
                            Default::default()
                        };
                        if bridge.verify(&target)? != ids.into_iter().collect() {
                            return Err("扫描期间应用清单有变化，请刷新。".to_string());
                        }
                        let store = if let Some(s) = prior.filter(|s| s.matches(&target)) {
                            s.check(&target)?;
                            s
                        } else {
                            Store::open(&bridge, &target, &apps, facts.complete)?
                        };
                        let review = store.review(&bridge, &target, checking, facts.complete);
                        Ok((facts, store, review, bridge, target, apps))
                    })
                    .await?;
                let compare = weak
                    .update(cx, |this, cx| {
                        let compare = preview && facts.complete && !this.stopping;
                        this.store = Some(store.clone());
                        this.review = review;
                        if this.stopping && checking {
                            this.review = Review {
                                issue: Some("检查已停止，请刷新后重试。".into()),
                                ..Default::default()
                            };
                        }
                        this.facts = facts;
                        if compare {
                            this.scanning = false;
                            this.busy = true;
                            this.status =
                                "正在比对首次快照，如有缺失预装会读取手机恢复清单。请保持解锁。"
                                    .into();
                        }
                        this.filter(true, cx);
                        compare
                    })
                    .map_err(|e| e.to_string())?;
                if compare {
                    let delta = Self::with_unlock(&weak, cx, &bridge, &target, move |h, t| {
                        store.preview(h, t, &apps)
                    })
                    .await?;
                    let n = delta.restore.len();
                    comparison = Some(delta);
                    return Ok(format!("快照比对完成，可还原 {n} 项。"));
                }
                if preview {
                    return Err("本次比对已停止或扫描不完整，未执行还原。".into());
                }
                Ok(if offset < total {
                    format!(
                        "已停止扫描，已核实 {} / {total} 个包。其余包仅可在「全部应用」中查看。",
                        offset - missing
                    )
                } else if missing > 0 {
                    format!("已读取 {offset} 个包，{missing} 个属性未知，仅可查看。")
                } else {
                    "仅按需选择。系统允许卸载也不保证能恢复应用或数据。".into()
                })
            }
            .await;
            weak.update_in(cx, |this, window, cx| {
                if result.is_err() && this.store.is_none() {
                    this.target = None;
                }
                this.finish(result, cx);
                if let Some(delta) = comparison {
                    this.confirm_snapshot(delta, window, cx)
                } else if checking && this.store.is_some() && this.scope == Scope::Review {
                    this.finish_review(cx)
                }
            })
            .ok();
        })
        .detach();
    }
    fn choose_hap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.scanning || self.target.is_none() {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择签名 HAP 文件".into()),
        });
        self.busy = true;
        self.error = false;
        self.status = "正在选择并读取 HAP…".into();
        cx.notify();
        cx.spawn_in(window, async move |weak, cx| {
            let result = match rx.await {
                Ok(Ok(Some(paths))) => {
                    cx.background_spawn(async move {
                        paths.into_iter().next().map(Hap::prepare).transpose()
                    })
                    .await
                }
                Ok(Ok(None)) => Ok(None),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            weak.update_in(cx, |this, w, cx| match result {
                Ok(Some(hap)) => {
                    if this.apps.iter().any(|b| b.id == hap.id) {
                        this.finish(Err("该包已安装，不支持覆盖安装。".into()), cx)
                    } else {
                        this.finish(Ok("已读取 HAP 清单，尚未安装。".into()), cx);
                        this.confirm(Action::Install(hap), w, cx);
                    }
                }
                Ok(None) => this.finish(Ok("已取消选择。".into()), cx),
                Err(e) => this.finish(Err(e), cx),
            })
            .ok();
        })
        .detach()
    }
    fn confirm(&self, op: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.target.clone() else { return };
        if self.busy || self.scanning {
            return;
        }
        let (title, description, verb) = match &op {
            Action::Restore(b) => (
                format!("恢复「{}」？", b.label),
                format!(
                    "{}\n将自动打开手机设置，点击此应用的恢复按钮并核实结果。请保持手机解锁，期间不要触碰屏幕。已删除的数据无法保证找回。",
                    b.id
                ),
                "恢复",
            ),
            Action::Install(h) => (
                "安装 HAP？".to_string(),
                format!(
                    "{}\n{} · 版本代码 {}\n仅安装来源可信的签名包。普通 HAP 无法获取系统应用身份。请留意手机提示。",
                    h.source.display(),
                    h.id,
                    h.version
                ),
                "安装",
            ),
            Action::Remove(b) => (
                format!("卸载「{}」？", b.label),
                format!(
                    "{}\n{}\n将为当前用户卸载并请求系统保留数据。不能保证数据保留或应用可恢复，请先备份。",
                    b.id,
                    b.removal_warning()
                ),
                "卸载",
            ),
        };
        let owner = cx.weak_entity();
        w.open_alert_dialog(cx, move |dialog, window, _| {
            let (target, op, owner) = (t.clone(), op.clone(), owner.clone());
            dialog
                .confirm()
                .centered()
                .width(window.rem_size() * 32.)
                .title(title.clone())
                .description(
                    v_flex()
                        .gap_3()
                        .child(format!("{} · {} · 用户 {}", t.model, t.serial, t.user))
                        .child(description.clone()),
                )
                .ok_text(verb)
                .cancel_text("取消")
                .ok_variant(if matches!(op, Action::Remove(_)) {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                })
                .on_ok(move |_, _, cx| {
                    owner
                        .update(cx, |this, cx| this.execute(target.clone(), op.clone(), cx))
                        .ok();
                    true
                })
        });
    }
    fn apply_verified(
        &mut self,
        t: &Target,
        op: &Action,
        (mut message, installed): (String, Option<Bundle>),
    ) -> String {
        let version_key = |id: &str| (t.serial.clone(), t.user, id.to_string());
        if let Action::Remove(b) = op {
            if let Some(flags) = &b.flags {
                self.review
                    .tracked
                    .insert(b.id.clone(), Some(flags.version));
                self.removed_versions
                    .insert(version_key(&b.id), flags.version);
            }
            self.apps.retain(|a| a.id != b.id);
            self.recoverable = None;
        }
        if let Some(bundle) = installed {
            self.review.tracked.remove(&bundle.id);
            // A newly installed module can change the reverse dependencies of any app.
            self.facts.complete = false;
            self.only_suggested = false;
            if let Some(previous) = self.removed_versions.remove(&version_key(&bundle.id))
                && matches!(op, Action::Restore(_))
                && let Some(flags) = &bundle.flags
            {
                if flags.version == previous {
                    message.push_str("与卸载前版本一致。");
                } else {
                    message.push_str(&format!("与卸载前版本代码 {previous} 不同。"));
                }
            }
            if let Some(items) = &mut self.recoverable {
                items.retain(|b| b.id != bundle.id);
            }
            self.apps.retain(|a| a.id != bundle.id);
            self.apps.push(bundle);
        }
        message
    }
    fn execute(&mut self, t: Target, op: Action, cx: &mut Context<Self>) {
        if self.busy || self.scanning || self.target.as_ref() != Some(&t) {
            return;
        }
        let (Some(h), Some(store)) = (self.bridge.clone(), self.store.clone()) else {
            return;
        };
        self.busy = true;
        self.error = false;
        self.status = if matches!(op, Action::Restore(_)) {
            "正在自动恢复并核实安装状态，请保持手机解锁，暂时不要触碰屏幕…"
        } else {
            "正在核对设备并执行操作，请留意手机提示…"
        }
        .into();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = Self::run_action(&weak, cx, &h, &t, store, &op, Source::Single).await;
            weak.update(cx, |this, cx| {
                let result = match result {
                    Ok(r) => r,
                    Err(e) => return this.finish(Err(e), cx),
                };
                let warning = result.log_error;
                let mut result = result
                    .result
                    .map(|value| this.apply_verified(&t, &op, value))
                    .map_err(crate::hdc::StepError::message);
                if let Some(warning) = warning {
                    let message = result.unwrap_or_else(|e| e);
                    result = Err(format!("{message} {warning}"));
                }
                if result.is_err() {
                    this.recoverable = None;
                }
                this.filter(false, cx);
                this.finish(result, cx)
            })
            .ok();
        })
        .detach()
    }
}

impl Harmony {
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let info = cx.theme().info;
        let mut side = v_flex()
            .w(rems(14.5))
            .flex_shrink_0()
            .h_full()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .px_3()
            .gap_1()
            .child(
                h_flex()
                    .h(rems(4.5))
                    .px_2()
                    .gap_3()
                    .child(Icon::new(IconName::SquareTerminal).large().text_color(info))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child("DroidDesk"),
                    ),
            )
            .child(
                Button::new("android")
                    .outline()
                    .label("返回 Android · ADB")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.owner
                            .update(cx, |desk, cx| {
                                desk.harmony = None;
                                desk.refresh(None, cx);
                                cx.notify()
                            })
                            .ok();
                    })),
            )
            .child(
                div()
                    .px_2()
                    .pt_3()
                    .text_xs()
                    .text_color(muted)
                    .child("HarmonyOS · HDC"),
            );
        let mut devices = div().id("hdc-devices").max_h(rems(9.)).overflow_y_scroll();
        for serial in &self.devices {
            let id = serial.clone();
            let chosen = self.target.as_ref().is_some_and(|t| t.serial == id);
            devices = devices.child(
                Button::new(SharedString::from(format!("usb-{id}")))
                    .ghost()
                    .w_full()
                    .label(id.clone())
                    .aria_selected(chosen)
                    .when(chosen, |b| b.icon(IconName::Check))
                    .disabled(self.busy || self.scanning)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.refresh(Some(id.clone()), false, w, cx)
                    })),
            );
        }
        side = side.child(devices);
        if let Some(t) = &self.target {
            side = side.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{} · 用户 {}", t.model, t.user)),
            );
        }
        side = side.child(
            div()
                .mt_3()
                .pt_3()
                .px_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(muted)
                .child("应用库"),
        );
        for scope in [
            Scope::Smart,
            Scope::Optional,
            Scope::Recoverable,
            Scope::Preinstalled,
            Scope::System,
            Scope::All,
            Scope::Review,
        ] {
            let chosen = self.scope == scope;
            let count = if scope == Scope::Review {
                if self.review.issue.is_some() || self.store.is_none() {
                    "—".into()
                } else {
                    self.returned().to_string()
                }
            } else if scope == Scope::Recoverable {
                self.recoverable
                    .as_ref()
                    .map(|v| v.len().to_string())
                    .unwrap_or_else(|| "读取".into())
            } else {
                self.apps
                    .iter()
                    .filter(|b| scope.matches(b))
                    .count()
                    .to_string()
            };
            side = side.child(
                Button::new(("hdc-scope", scope as usize))
                    .ghost()
                    .w_full()
                    .h_9()
                    .aria_selected(chosen)
                    .disabled(
                        self.busy
                            || (self.scanning && self.scope == Scope::Review)
                            || (matches!(scope, Scope::Recoverable | Scope::Review)
                                && (self.scanning || self.target.is_none())),
                    )
                    .when(scope == Scope::Recoverable, |b| {
                        b.tooltip("自动打开手机设置读取清单。请保持手机解锁。")
                    })
                    .accessibility_label(scope.label())
                    .when(chosen, |b| b.bg(info.opacity(0.11)))
                    .child(
                        h_flex()
                            .w_full()
                            .when(chosen, |v| v.text_color(info))
                            .child(div().flex_1().child(scope.label()))
                            .child(count),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if scope == Scope::Review {
                            this.scope = scope;
                            this.search.update(cx, |s, cx| s.set_value("", w, cx));
                            this.refresh(
                                this.target.as_ref().map(|t| t.serial.clone()),
                                false,
                                w,
                                cx,
                            );
                            return;
                        }
                        if scope == Scope::Recoverable && this.recoverable.is_none() {
                            this.read_recovery(cx);
                            return;
                        }
                        this.scope = scope;
                        this.only_suggested = false;
                        this.checked.clear();
                        this.filter(true, cx)
                    })),
            );
        }
        side.child(div().flex_1())
            .when_some(self.store.as_ref(), |s, store| {
                s.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("首次快照 · {} 项", store.count())),
                )
            })
            .child(
                div()
                    .p_2()
                    .pb_4()
                    .text_xs()
                    .text_color(muted)
                    .child("读取可恢复清单时会打开手机设置。请保持手机解锁，等待操作结束。"),
            )
    }
    fn row(&self, b: &Bundle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if self.scope == Scope::Smart {
            return self.smart_row(b, cx).into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let (kind, state) = match &b.flags {
            None if self.scope == Scope::Recoverable => ("预装", "可恢复"),
            None => (
                "未知",
                if self.scanning {
                    "核对中"
                } else {
                    "未核实"
                },
            ),
            Some(f) => (
                match (f.preinstalled, f.system) {
                    (true, true) => "预装 · 系统",
                    (true, false) => "预装",
                    (false, true) => "系统",
                    _ => "普通",
                },
                if f.removable && f.preinstalled && !b.allowed() {
                    if f.user_allowed.is_none() {
                        "权限未核实"
                    } else {
                        "用户受限"
                    }
                } else if f.removable {
                    "可卸载"
                } else {
                    "不可卸载"
                },
            ),
        };
        let row = h_flex()
            .w_full()
            .px_5()
            .gap_2()
            .h(rems(4.25))
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(|v| v.bg(cx.theme().muted))
            .when(self.scope.has_batch(), |row| {
                row.child(self.row_check(b, cx))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(b.label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(b.id.clone()),
                    ),
            )
            .child(div().w_24().child(kind))
            .child(div().w_24().child(if self.scope == Scope::Review {
                if b.allowed() {
                    "可重新卸载"
                } else {
                    "仅可保留"
                }
            } else {
                state
            }));
        let mut controls = h_flex().w_24().justify_end();
        if self.scope == Scope::Review {
            controls = controls.child(self.keep_button(b, cx));
        } else if self.scope == Scope::Recoverable {
            let app = b.clone();
            controls = controls.child(
                Button::new(SharedString::from(format!("restore-{}", b.id)))
                    .small()
                    .outline()
                    .label("恢复…")
                    .accessibility_label(format!("恢复{}", b.label))
                    .disabled(
                        self.busy
                            || self.scanning
                            || self.target.is_none()
                            || !self.checked.is_empty(),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.confirm(Action::Restore(app.clone()), w, cx)
                    })),
            );
        } else if b.allowed() {
            let app = b.clone();
            controls = controls.child(
                Button::new(SharedString::from(format!("uninstall-{}", b.id)))
                    .small()
                    .outline()
                    .label("卸载…")
                    .accessibility_label(format!("卸载{}", b.label))
                    .disabled(
                        self.scanning
                            || self.busy
                            || self.target.is_none()
                            || !self.checked.is_empty(),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.confirm(Action::Remove(app.clone()), w, cx)
                    })),
            );
        } else {
            controls = controls.child(div().text_xs().text_color(muted).child("只读"));
        }
        row.child(controls).into_any_element()
    }
}
impl Render for Harmony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let locked = self.busy || self.scanning || self.target.is_none();
        let title = h_flex()
            .px_5()
            .h(rems(4.5))
            .gap_2()
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.scope.label()),
            )
            .when(self.scanning && self.target.is_some(), |bar| {
                bar.child(
                    Button::new("stop-hdc")
                        .outline()
                        .label("停止扫描")
                        .disabled(self.stopping)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stopping = true;
                            this.status = "将在本批扫描完成后停止…".into();
                            cx.notify();
                        })),
                )
            })
            .when(!self.scanning, |bar| {
                bar.child(
                    Button::new("hdc-history")
                        .outline()
                        .label("操作历史…")
                        .disabled(locked || self.store.is_none())
                        .on_click(cx.listener(|this, _, w, cx| this.show_history(w, cx))),
                )
                .child(
                    Button::new("hdc-snapshot")
                        .outline()
                        .label("还原快照…")
                        .disabled(locked || self.store.is_none() || !self.checked.is_empty())
                        .tooltip("重新完整扫描，对比首次快照并预览可还原的预装应用")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.refresh(
                                this.target.as_ref().map(|t| t.serial.clone()),
                                true,
                                w,
                                cx,
                            )
                        })),
                )
            })
            .child(
                Button::new("hdc-refresh")
                    .outline()
                    .icon(IconName::RefreshCw)
                    .label(if self.scope == Scope::Recoverable {
                        "重读清单"
                    } else {
                        "刷新"
                    })
                    .loading(self.scanning)
                    .disabled(self.scanning || self.busy)
                    .on_click(cx.listener(|this, _, w, cx| {
                        if this.scope == Scope::Recoverable {
                            this.read_recovery(cx)
                        } else {
                            this.refresh(
                                this.target.as_ref().map(|t| t.serial.clone()),
                                false,
                                w,
                                cx,
                            )
                        }
                    })),
            )
            .child(
                Button::new("hap")
                    .outline()
                    .icon(IconName::Plus)
                    .label("安装 HAP…")
                    .disabled(locked || !self.checked.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.choose_hap(w, cx))),
            );
        let search = h_flex()
            .px_5()
            .pb_4()
            .gap_3()
            .child(
                div().flex_1().child(
                    Input::new(&self.search)
                        .disabled(self.busy)
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(format!("{} 项", self.indices.len())),
            );
        let columns = h_flex()
            .px_5()
            .gap_2()
            .h_9()
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .text_color(muted)
            .text_xs()
            .when(self.scope.has_batch(), |header| {
                header.child(self.check_all(cx))
            })
            .child(div().flex_1().child(if self.scope == Scope::Smart {
                "应用 / 用途 / 精简建议"
            } else {
                "应用 / 包名"
            }))
            .child(div().w_24().child(if self.scope == Scope::Smart {
                "卸载风险"
            } else {
                "类型"
            }))
            .child(div().w_24().child(if self.scope == Scope::Smart {
                "进程 / PSS"
            } else {
                "设备标记"
            }))
            .child(
                div()
                    .w_24()
                    .text_right()
                    .child(if self.scope == Scope::Smart {
                        "分析"
                    } else {
                        "操作"
                    }),
            );
        let body = if self.indices.is_empty() {
            let message = if self.waiting_for_unlock {
                "正在等待手机解锁…"
            } else if self.scanning || self.target.is_none() || self.busy || self.error {
                &self.status
            } else if self.scope == Scope::Recoverable && self.displayed().is_empty() {
                "当前没有可恢复的预装应用"
            } else if self.scope == Scope::Review && self.returned() == 0 {
                "未发现已跟踪的预装应用重新出现。"
            } else {
                "没有匹配的应用"
            };
            v_flex()
                .flex_1()
                .justify_center()
                .items_center()
                .px_5()
                .text_color(muted)
                .child(message.to_string())
                .into_any_element()
        } else {
            let list = uniform_list(
                if self.scope == Scope::Smart {
                    "harmony-smart"
                } else {
                    "harmony-apps"
                },
                self.indices.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|i| {
                            this.indices
                                .get(i)
                                .and_then(|ix| this.displayed().get(*ix))
                                .map(|b| this.row(b, cx))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list)
                .child(gpui_kit::component::scroll::Scrollbar::vertical(
                    &self.scroll,
                ))
                .into_any_element()
        };
        let footer = h_flex()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .gap_2()
            .flex_shrink_0()
            .text_color(if self.error { cx.theme().danger } else { muted })
            .child(
                Icon::new(if self.error {
                    IconName::CircleAlert
                } else {
                    IconName::Info
                })
                .small(),
            )
            .child(div().flex_1().min_w_0().child(self.status.clone()))
            .when(self.batch.is_some() && !self.running(), |footer| {
                footer.child(
                    Button::new("hdc-results")
                        .small()
                        .outline()
                        .label("批量结果…")
                        .on_click(cx.listener(|this, _, w, cx| this.show_results(w, cx))),
                )
            });
        h_flex()
            .items_stretch()
            .size_full()
            .text_sm()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(title)
                    .when(self.waiting_for_unlock, |v| v.child(self.unlock_notice(cx)))
                    .when(self.scope == Scope::Smart, |v| v.child(self.smart_bar(cx)))
                    .when(self.scope == Scope::Review && !self.scanning, |v| {
                        v.child(self.review_bar(cx))
                    })
                    .child(search)
                    .when(
                        !self.waiting_for_unlock && (self.scope.has_batch() || self.running()),
                        |v| v.child(self.batch_bar(cx)),
                    )
                    .child(columns)
                    .child(body)
                    .child(footer),
            )
    }
}
