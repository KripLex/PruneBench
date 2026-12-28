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
    Snapshot,
}
const LIBRARY: [Scope; 3] = [Scope::All, Scope::Preinstalled, Scope::System];
impl Scope {
    fn library(self) -> bool {
        LIBRARY.contains(&self)
    }
    fn browsable_during_scan(self, current: Self) -> bool {
        !matches!(current, Self::Review | Self::Snapshot)
            && !matches!(self, Self::Recoverable | Self::Review | Self::Snapshot)
    }
    fn matches(self, b: &Bundle) -> bool {
        match self {
            Self::All | Self::Review => true,
            Self::Preinstalled => b.flags.as_ref().is_some_and(|f| f.preinstalled),
            Self::Smart | Self::Optional => b.marked_removable(),
            Self::Recoverable => true,
            Self::Snapshot => false,
            Self::System => b.flags.as_ref().is_some_and(|f| f.system),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Smart => "智能精简",
            Self::All => "全部应用",
            Self::Review => "重启后检查",
            Self::Snapshot => "快照与还原",
            Self::Preinstalled => "预装应用",
            Self::Optional => "可卸载预装",
            Self::Recoverable => "可恢复预装",
            Self::System => "系统应用",
        }
    }
}
pub(super) struct Harmony {
    focus: FocusHandle,
    owner: WeakEntity<Desk>,
    bridge: Option<Hdc>,
    devices: Vec<String>,
    target: Option<Target>,
    store: Option<Store>,
    recent: String,
    review: Review,
    apps: Vec<Bundle>,
    recoverable: Option<Vec<Bundle>>,
    checked: BTreeSet<String>,
    batch: Option<multi::Batch>,
    removed_versions: std::collections::BTreeMap<(String, u32, String), u64>,
    scope: Scope,
    scene: usize,
    options: list_ui::Options,
    facts: crate::hdc::smart::Facts,
    search: Entity<InputState>,
    _sub: Subscription,
    scope_indices: Vec<usize>,
    only_selected: bool,
    indices: Vec<usize>,
    scroll: UniformListScrollHandle,
    scanning: bool,
    scanned: usize,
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
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、包名或建议   Ctrl+F"));
        let sub = cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(true, cx)
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            focus,
            owner,
            bridge: None,
            devices: vec![],
            target: None,
            store: None,
            recent: String::new(),
            review: Review::default(),
            apps: vec![],
            recoverable: None,
            checked: BTreeSet::new(),
            batch: None,
            removed_versions: Default::default(),
            scope: Scope::Smart,
            scene: 0,
            options: Default::default(),
            facts: Default::default(),
            search,
            _sub: sub,
            scope_indices: vec![],
            only_selected: false,
            indices: vec![],
            scroll: UniformListScrollHandle::new(),
            scanning: false,
            scanned: 0,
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
    fn set_options(&mut self, options: list_ui::Options, cx: &mut Context<Self>) {
        self.options = options;
        self.filter(true, cx);
    }
    fn filter(&mut self, reset: bool, cx: &mut Context<Self>) {
        let q = self.search.read(cx).value().trim().to_lowercase();
        self.scope_indices = self
            .displayed()
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                self.scope.matches(b) && (self.scope != Scope::Review || self.review.contains(b))
            })
            .map(|(i, _)| i)
            .collect();
        if self.scope == Scope::Smart {
            self.scope_indices.sort_by_key(|&ix| {
                let app = &self.apps[ix];
                let a = self.facts.assess(app, self.scene);
                (std::cmp::Reverse(a.priority), a.risk)
            });
        }
        if self.options.by_package {
            let source = if self.scope == Scope::Recoverable {
                self.recoverable.as_deref().unwrap_or_default()
            } else {
                &self.apps
            };
            self.scope_indices
                .sort_by(|&a, &b| source[a].id.cmp(&source[b].id));
        }
        self.only_selected &= !self.checked.is_empty();
        self.indices = self
            .scope_indices
            .iter()
            .copied()
            .filter(|&ix| {
                let b = &self.displayed()[ix];
                (!self.only_selected || self.checked.contains(&b.id))
                    && (self.options.choice == Choice::All
                        || self.options.choice.matches(self.category(b)))
                    && (q.is_empty()
                        || b.label.to_lowercase().contains(&q)
                        || b.id.to_lowercase().contains(&q)
                        || (b.marked_removable() && self.matches_advice(b, &q)))
            })
            .collect();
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
        self.scanned = 0;
        self.review = Review::default();
        let prior = self.store.take();
        self.batch = None;
        self.facts = Default::default();
        self.options.choice = Choice::All;
        self.checked.clear();
        self.error = false;
        self.target = None;
        self.recoverable = None;
        if self.scope == Scope::Recoverable {
            self.scope = Scope::Optional
        }
        self.apps.clear();
        self.devices.clear();
        self.bridge = None;
        self.status = "正在检查 HDC 工具与授权设备…".into();
        self.filter(true, cx);
        cx.spawn_in(window, async move |weak, cx| {
            let mut comparison = None;
            let result = async {
                let h = Hdc(crate::tool::connect(crate::tool::Kind::Hdc, None, cx).await?);
                let (bridge, devices) = cx
                    .background_spawn(async move {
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
                            this.scanned = offset;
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
                let (facts, store, review, bridge, target, apps, recent) = cx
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
                        let recent = snapshot_ui::load(
                            &store.folder().join("preview.json"),
                            store.created(),
                        );
                        Ok((facts, store, review, bridge, target, apps, recent))
                    })
                    .await?;
                let compare = weak
                    .update(cx, |this, cx| {
                        let compare = preview && facts.complete && !this.stopping;
                        this.store = Some(store.clone());
                        this.recent = recent;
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
                    let (delta, recent) =
                        Self::with_unlock(&weak, cx, &bridge, &target, move |h, t| {
                            let d = store.preview(h, t, &apps)?;
                            let recent = snapshot_ui::save(
                                &store.folder().join("preview.json"),
                                store.created().to_owned(),
                                snapshot_ui::Counts::harmony(&d),
                                d.restore.len(),
                            );
                            Ok((d, recent))
                        })
                        .await?;
                    let n = delta.restore.len();
                    comparison = Some((delta, recent));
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
                    // Discard the provisional rows together with their device identity.
                    this.target = None;
                    this.apps.clear();
                    this.facts = Default::default();
                    this.checked.clear();
                    this.filter(true, cx);
                }
                this.finish(result, cx);
                if let Some((delta, recent)) = comparison {
                    this.recent = recent;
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
    fn review_app(&self, b: &Bundle, effect: confirmation::Effect) -> confirmation::Item {
        let removing = effect == confirmation::Effect::Uninstall;
        confirmation::Item {
            name: b.label.clone(),
            package: b.id.clone(),
            kind: match &b.flags {
                Some(flags) if flags.preinstalled && flags.system => "系统预装",
                Some(flags) if !flags.preinstalled && flags.system => "系统应用",
                Some(flags) if !flags.preinstalled => "普通应用",
                None if effect == confirmation::Effect::Keep => "类型未知",
                _ => "预装应用",
            },
            version: b.flags.as_ref().map(|f| f.version.to_string()),
            risk: removing.then(|| {
                let risk = self.facts.assess(b, self.scene).risk;
                if !self.facts.complete && risk < Risk::Medium {
                    Risk::Unknown
                } else {
                    risk
                }
            }),
            impact: removing.then(|| b.removal_warning()),
        }
    }
    fn confirm(&self, op: Action, w: &mut Window, cx: &mut Context<Self>) {
        use confirmation::{Effect, Item, Single};
        let Some(t) = self.target.clone() else { return };
        if self.busy || self.scanning {
            return;
        }
        let (effect, app, notice) = match &op {
            Action::Restore(b) => (
                Effect::Restore,
                self.review_app(b, Effect::Restore),
                "将打开手机设置并自动点击恢复，随后核验结果。请保持手机解锁，勿触碰屏幕。恢复应用不保证找回已删除的数据。",
            ),
            Action::Install(h) => (
                Effect::InstallHap,
                Item {
                    name: String::new(),
                    package: h.id.clone(),
                    kind: "本地 HAP",
                    version: Some(h.version.to_string()),
                    risk: None,
                    impact: None,
                },
                "仅安装来源可信的签名包。普通 HAP 无法获取系统应用身份，请留意手机提示。",
            ),
            Action::Remove(b) => (
                Effect::Uninstall,
                self.review_app(b, Effect::Uninstall),
                "将为当前用户卸载应用，并请求系统保留数据。数据可能丢失，应用也可能无法恢复，请先备份。",
            ),
        };
        let preview = Single {
            app,
            effect,
            device: format!("HarmonyOS · {} · {} · 用户 {}", t.model, t.serial, t.user),
            source: if let Action::Install(h) = &op {
                Some(h.source.clone())
            } else {
                None
            },
            notice: notice.into(),
        };
        let owner = cx.weak_entity();
        w.open_alert_dialog(cx, move |dialog, w, cx| {
            let (target, op, owner) = (t.clone(), op.clone(), owner.clone());
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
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
            self.options.choice = Choice::All;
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
    fn navigation_disabled(&self, scope: Scope) -> bool {
        self.busy
            || (self.scanning && !scope.browsable_during_scan(self.scope))
            || (self.target.is_none() && matches!(scope, Scope::Recoverable | Scope::Review))
    }

    fn navigate(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if self.navigation_disabled(scope)
            || (self.scope == scope && !matches!(scope, Scope::Review | Scope::Recoverable))
        {
            return;
        }
        w.focus(&self.focus, cx);
        if !self.scope.library() || !scope.library() {
            self.search.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.checked.clear();
        self.options.choice = Choice::All;
        if scope == Scope::Recoverable && self.recoverable.is_none() {
            self.read_recovery(cx);
            return;
        }
        self.scope = scope;
        if scope == Scope::Review {
            self.refresh(self.target.as_ref().map(|t| t.serial.clone()), false, w, cx);
        } else {
            self.filter(true, cx);
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        use gpui_kit::assets::IconName as Glyph;
        use workspace::{destination, section};
        let switch = Button::new("android")
            .disabled(self.busy)
            .accessibility_label("切换到 Android · ADB")
            .on_click(cx.listener(|this, _, w, cx| {
                this.owner
                    .update(cx, |desk, cx| {
                        desk.harmony = None;
                        w.focus(&desk.focus, cx);
                        desk.connect_adb(None, w, cx);
                        cx.notify()
                    })
                    .ok();
            }));
        let mut devices = workspace::devices("HDC", self.devices.is_empty(), self.scanning, cx);
        for serial in &self.devices {
            let id = serial.clone();
            let target = self.target.as_ref().filter(|t| t.serial == id);
            let chosen = target.is_some();
            let detail = target.map_or_else(
                || "HDC · 已连接".to_string(),
                |t| format!("HDC · 用户 {}", t.user),
            );
            devices = devices.child(
                workspace::device(
                    serial,
                    target.map_or(serial, |t| &t.model),
                    detail,
                    target.is_some(),
                    true,
                    cx,
                )
                .disabled(self.busy || self.scanning)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if chosen && let Some(t) = &this.target {
                        let pre = this
                            .apps
                            .iter()
                            .filter(|a| Scope::Preinstalled.matches(a))
                            .count();
                        let marked = this.apps.iter().filter(|a| a.marked_removable()).count();
                        let allowed = this.apps.iter().filter(|a| a.allowed()).count();
                        let pending = this.apps.iter().filter(|a| a.flags.is_none()).count();
                        list_ui::device_info(
                            w,
                            cx,
                            t.model.clone(),
                            t.serial.clone(),
                            vec![
                                (
                                    "连接方式",
                                    format!("HDC · {} · 已连接", list_ui::link(&t.serial)),
                                ),
                                ("系统", format!("HarmonyOS · 用户 {}", t.user)),
                                (
                                    "应用清单",
                                    format!(
                                        "共 {} 项 · 预装 {pre} · 属性未知 {pending}",
                                        this.apps.len()
                                    ),
                                ),
                                (
                                    "卸载权限",
                                    format!(
                                        "系统标记 {marked} · 权限通过 {allowed} · 受限或未核实 {}",
                                        marked - allowed
                                    ),
                                ),
                                (
                                    "首次快照",
                                    this.store
                                        .as_ref()
                                        .map_or_else(|| "暂不可用".to_string(), |s| s.summary()),
                                ),
                            ],
                        );
                    } else {
                        this.refresh(Some(id.clone()), false, w, cx)
                    }
                })),
            );
        }
        let locked = self.busy || self.scanning || self.target.is_none();
        let reason = if self.scanning {
            "扫描完成后可用"
        } else if self.busy {
            "当前操作结束后可用"
        } else {
            "连接设备并完成扫描后可用"
        };
        let item = |id, icon, scope: Scope, count| {
            let library = scope == Scope::All;
            destination(
                id,
                icon,
                if library { "应用库" } else { scope.label() },
                count,
                self.scope == scope || (library && self.scope.library()),
                self.navigation_disabled(scope).then_some(reason),
                cx,
            )
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(scope, w, cx)))
        };
        let nav = workspace::navigation(cx)
            .child(section("应用管理", cx))
            .child(item("smart", Glyph::ChartPie, Scope::Smart, None))
            .child(item(
                "library",
                Glyph::LayoutGrid,
                Scope::All,
                self.target.as_ref().map(|_| self.apps.len().to_string()),
            ))
            .child(item(
                "optional",
                Glyph::Package,
                Scope::Optional,
                self.target.as_ref().map(|_| {
                    self.apps
                        .iter()
                        .filter(|b| b.marked_removable())
                        .count()
                        .to_string()
                }),
            ))
            .child(
                item(
                    "recoverable",
                    Glyph::Undo,
                    Scope::Recoverable,
                    Some(
                        self.recoverable
                            .as_ref()
                            .map_or_else(|| "读取".into(), |r| r.len().to_string()),
                    ),
                )
                .when(!self.navigation_disabled(Scope::Recoverable), |b| {
                    b.tooltip("自动打开手机设置读取清单，请保持手机解锁")
                }),
            )
            .child(section("检查与还原", cx))
            .child(
                item(
                    "review",
                    Glyph::ListRestart,
                    Scope::Review,
                    self.store
                        .as_ref()
                        .filter(|_| self.review.issue.is_none())
                        .map(|_| self.returned().to_string()),
                )
                .when(!self.navigation_disabled(Scope::Review), |b| {
                    b.tooltip("立即核对卸载状态，不会重启设备或自动卸载")
                }),
            )
            .child(item("snapshot", Glyph::Database, Scope::Snapshot, None))
            .child(workspace::archives(
                destination(
                    "hdc-history",
                    Glyph::FileClock,
                    "操作历史…",
                    None,
                    false,
                    (locked || self.store.is_none()).then_some(reason),
                    cx,
                )
                .on_click(cx.listener(|this, _, w, cx| this.show_archive(false, w, cx))),
                destination(
                    "hdc-results",
                    Glyph::ListChecks,
                    "批量结果…",
                    None,
                    false,
                    (locked || self.store.is_none()).then_some(reason),
                    cx,
                )
                .when(!locked, |b| b.tooltip("查看当前设备和用户已保存的批次"))
                .on_click(cx.listener(|this, _, w, cx| this.show_archive(true, w, cx))),
                cx,
            ));
        workspace::sidebar(true, switch, cx)
            .child(devices)
            .child(nav)
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(rems(0.8125))
                    .text_color(cx.theme().muted_foreground)
                    .child("读取恢复清单会打开手机设置，请保持手机解锁。"),
            )
    }
    fn library_tabs(&self, cx: &Context<Self>) -> Div {
        workspace::tabs().children(LIBRARY.into_iter().map(|scope| {
            let n = self.apps.iter().filter(|b| scope.matches(b)).count();
            workspace::tab(
                ("hdc-scope", scope as usize),
                format!("{}  {n}", scope.label()),
                self.scope == scope,
                cx,
            )
            .disabled(self.navigation_disabled(scope))
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(scope, w, cx)))
        }))
    }
    fn scan_progress(&self, cx: &Context<Self>) -> Div {
        let stop = Button::new("stop-hdc")
            .small()
            .outline()
            .label(if self.stopping {
                "正在停止…"
            } else {
                "停止扫描"
            })
            .disabled(self.stopping)
            .on_click(cx.listener(|this, _, _, cx| {
                this.stopping = true;
                this.status = "将在本批扫描完成后停止…".into();
                cx.notify();
            }));
        let progress = (self.scanned < self.apps.len()).then_some((self.scanned, self.apps.len()));
        workspace::scan_progress(self.status.clone(), progress, false, stop, cx)
    }
    fn snapshot_page(&self, cx: &Context<Self>) -> AnyElement {
        if self.scanning {
            return workspace::empty("正在更新应用清单", "本次扫描不会改写首次快照。", cx)
                .into_any_element();
        }
        let (Some(t), Some(store)) = (&self.target, &self.store) else {
            return workspace::empty(
                "首次快照暂不可用",
                "连接设备并完成扫描后，可在这里比对和还原预装应用。",
                cx,
            )
            .into_any_element();
        };
        let pre = self
            .apps
            .iter()
            .filter(|b| Scope::Preinstalled.matches(b))
            .count();
        let metrics = store
            .observed_changes(&self.apps)
            .as_ref()
            .map(snapshot_ui::Counts::harmony);
        let note = if metrics.is_some() {
            "缺失数量包含不可恢复的应用，预览时再核对恢复权限。"
        } else {
            "属性未核验完毕，请完整扫描后再查看差异。"
        };
        workspace::snapshot(format!("{} · {} · 用户 {}",t.model,t.serial,t.user),
            format!("{} 个应用 · 已识别 {pre} 个预装应用",self.apps.len()),store.summary(),
            snapshot_ui::section(metrics,note.into(),&self.recent,cx),
            "仅恢复首次快照中已启用、当前缺失且系统提供恢复按钮的普通预装应用。比对可能打开手机设置，请保持手机解锁。",
            Button::new("hdc-snapshot").primary().icon(IconName::Undo).label("预览快照差异…")
                .disabled(self.busy || self.scanning || !self.checked.is_empty())
                .on_click(cx.listener(|this, _, w, cx| {
                    this.refresh(this.target.as_ref().map(|t| t.serial.clone()), true, w, cx)
                })),cx).into_any_element()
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
        let row =
            list_ui::row(self.checked.contains(&b.id), self.options.height(false), cx)
                .gap_2()
                .when(self.scope.has_batch(), |row| {
                    row.child(self.row_check(b, cx))
                })
                .child(list_ui::identity(&b.label, &b.id, None, cx))
                .child(list_ui::package_copy(&b.id))
                .child(v_flex().w_24().flex_shrink_0().child(kind).when(
                    b.marked_removable(),
                    |el| {
                        let risk = self.facts.assess(b, self.scene).risk;
                        el.child(
                            div()
                                .text_size(rems(0.8125))
                                .text_color(workspace::risk_color(risk, cx))
                                .child(risk.text()),
                        )
                    },
                ))
                .child(
                    div()
                        .w_24()
                        .flex_shrink_0()
                        .when(b.marked_removable() && !b.allowed(), |el| {
                            el.text_color(muted)
                        })
                        .child(if self.scope == Scope::Review {
                            if b.allowed() {
                                "可重新卸载"
                            } else {
                                "仅可保留"
                            }
                        } else {
                            state
                        }),
                );
        let mut controls = h_flex()
            .w(rems(8.))
            .flex_shrink_0()
            .gap_2()
            .justify_end()
            .child(self.detail_button(b, cx));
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
            controls = controls.child(
                div()
                    .text_size(rems(0.8125))
                    .text_color(muted)
                    .child("只读"),
            );
        }
        row.child(controls).into_any_element()
    }
}
impl Harmony {
    fn refresh_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.scope == Scope::Recoverable {
            self.read_recovery(cx);
        } else {
            self.refresh(self.target.as_ref().map(|t| t.serial.clone()), false, w, cx);
        }
    }
    fn shortcut(&mut self, key: workspace::Shortcut, w: &mut Window, cx: &mut Context<Self>) {
        use workspace::Shortcut;
        if self.busy || self.scanning {
            return;
        }
        match key {
            Shortcut::Refresh => self.refresh_page(w, cx),
            Shortcut::Archive(batches) => self.show_archive(batches, w, cx),
            Shortcut::Select if self.scope.has_batch() && self.target.is_some() => {
                self.checked.extend(self.eligible_ids());
                self.filter(false, cx);
            }
            Shortcut::Clear if !self.checked.is_empty() => {
                self.checked.clear();
                self.filter(false, cx);
            }
            _ => {}
        }
    }
}
impl Render for Harmony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let locked = self.busy || self.scanning || self.target.is_none();
        let snapshot = self.scope == Scope::Snapshot;
        let title = workspace::header(
            if self.scope.library() {
                "应用库"
            } else {
                self.scope.label()
            },
            (!snapshot && self.target.is_some()).then_some((
                &self.search,
                self.indices.len(),
                self.busy,
            )),
            cx,
        )
        .child(
            Button::new("hdc-refresh")
                .outline()
                .icon(IconName::RefreshCw)
                .tooltip("刷新当前页面  F5")
                .label(if self.error && self.target.is_none() {
                    "重新扫描"
                } else if self.scope == Scope::Recoverable {
                    "重读清单"
                } else {
                    "刷新"
                })
                .loading(self.scanning)
                .disabled(self.scanning || self.busy)
                .on_click(cx.listener(|this, _, w, cx| this.refresh_page(w, cx))),
        )
        .when(!snapshot && self.target.is_some(), |v| {
            v.child(
                Button::new("hap")
                    .outline()
                    .icon(IconName::Plus)
                    .label("安装 HAP…")
                    .disabled(locked || !self.checked.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.choose_hap(w, cx))),
            )
        });
        let columns = h_flex()
            .px_5()
            .gap_2()
            .h_9()
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .text_color(muted)
            .text_size(rems(0.8125))
            .when(self.scope.has_batch(), |header| {
                header.child(self.check_all(cx))
            })
            .child(self.options.heading(self.busy, cx, Self::set_options))
            .child(div().w_24().child(if self.scope == Scope::Smart {
                "卸载风险"
            } else {
                "类型 / 风险"
            }))
            .child(div().w_24().child(if self.scope == Scope::Smart {
                "进程 / PSS"
            } else {
                "设备标记"
            }))
            .child(
                div()
                    .w(if self.scope == Scope::Smart {
                        rems(6.)
                    } else {
                        rems(8.)
                    })
                    .text_right()
                    .child(if self.scope == Scope::Smart {
                        "分析"
                    } else {
                        "操作"
                    }),
            );
        let failed_scan = self.error && self.target.is_none() && !self.scanning;
        let body = if failed_scan && self.bridge.is_none() {
            workspace::empty("HDC 尚未连接", &self.status, cx).into_any_element()
        } else if failed_scan {
            workspace::empty("扫描未完成，已清除未核验的清单", &self.status, cx).into_any_element()
        } else if snapshot {
            self.snapshot_page(cx)
        } else if self.indices.is_empty() {
            let message = if self.waiting_for_unlock {
                "正在等待手机解锁…"
            } else if self.scanning && self.target.is_some() {
                "扫描完成后将显示符合条件的应用。"
            } else if self.scanning || self.target.is_none() || self.busy || self.error {
                &self.status
            } else if self.scope == Scope::Recoverable && self.displayed().is_empty() {
                "当前没有可恢复的预装应用"
            } else if self.scope == Scope::Review && self.returned() == 0 {
                "未发现已跟踪的预装应用重新出现。"
            } else {
                "没有匹配的应用"
            };
            let label = if self.scanning || self.busy {
                "正在读取设备"
            } else if self.target.is_none() {
                "设备尚未就绪"
            } else if self.error {
                "读取未完成"
            } else if self.scope == Scope::Review && self.returned() == 0 {
                "检查完成"
            } else if self.scope == Scope::Recoverable && self.displayed().is_empty() {
                "清单为空"
            } else {
                "暂无匹配结果"
            };
            workspace::empty(label, message, cx).into_any_element()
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
        let footer = workspace::footer(&self.status, self.error, cx);
        workspace::shell(
            &self.focus,
            (!snapshot && self.target.is_some() && !self.busy).then_some(&self.search),
            cx,
            Self::shortcut,
        )
        .child(self.sidebar(cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(title)
                .when(self.scanning && self.target.is_some(), |v| {
                    v.child(self.scan_progress(cx))
                })
                .when(self.waiting_for_unlock, |v| v.child(self.unlock_notice(cx)))
                .when(
                    matches!(self.scope, Scope::Smart | Scope::Optional) && self.target.is_some(),
                    |v| v.child(self.smart_bar(cx)),
                )
                .when(
                    self.scope == Scope::Review && !self.scanning && self.target.is_some(),
                    |v| v.child(self.review_bar(cx)),
                )
                .when(self.scope.library() && self.target.is_some(), |v| {
                    v.child(self.library_tabs(cx))
                })
                .when(!snapshot && !self.indices.is_empty(), |v| v.child(columns))
                .child(body)
                .when(
                    !self.waiting_for_unlock && (!self.checked.is_empty() || self.running()),
                    |v| v.child(self.batch_bar(cx)),
                )
                .when(
                    !failed_scan && !self.scanning && (snapshot || self.target.is_some()),
                    |v| v.child(footer),
                ),
        )
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::{LIBRARY, Scope};

    #[test]
    fn browsing_does_not_interrupt_snapshot_or_review() {
        for tab in LIBRARY {
            assert!(tab.browsable_during_scan(Scope::Smart));
            assert!(!tab.browsable_during_scan(Scope::Review));
            assert!(!tab.browsable_during_scan(Scope::Snapshot));
            assert!(!Scope::Recoverable.browsable_during_scan(tab));
            assert!(!Scope::Review.browsable_during_scan(tab));
            assert!(!Scope::Snapshot.browsable_during_scan(tab));
        }
        assert!(!Scope::Snapshot.has_batch());
    }
}
