#![windows_subsystem = "windows"]
mod adb;
mod adb_status;
mod analysis;
mod app_detail;
mod app_paths;
mod appearance;
mod command;
mod confirmation;
mod harmony_ui;
mod hdc;
mod list_ui;
mod matepad;
mod package_manifest;
use list_ui::Choice;
mod integrity;
mod panels;
mod smart_ui;
mod snapshot_ui;
mod tool;
mod workspace;
use analysis::{Facts, Original, Risk, assess};
mod apk;
mod archive_ui;
mod batch;
mod batch_ui;
mod catalog;
use batch::{Mode, Profile};
use std::collections::BTreeSet;
#[cfg(test)]
mod flow_test;
use adb::{Action as Operation, Bridge, Device, Package, Snapshot};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, Theme, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Smart,
    All,
    User,
    System,
    Off,
    Groups,
    Review,
    Snapshot,
}
const LIBRARY: [Filter; 4] = [Filter::All, Filter::User, Filter::System, Filter::Off];
impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::Smart => "智能精简",
            Self::All => "全部应用",
            Self::User => "第三方应用",
            Self::System => "系统应用",
            Self::Off => "已停用",
            Self::Groups => "精简清单",
            Self::Review => "重启后检查",
            Self::Snapshot => "快照与还原",
        }
    }
    fn action_width(self) -> Rems {
        // Third-party rows may show a third button for uninstall.
        rems(if matches!(self, Self::Smart | Self::System) {
            8.
        } else {
            11.5
        })
    }
    fn library(self) -> bool {
        LIBRARY.contains(&self)
    }
    fn matches(self, p: &Package) -> bool {
        match self {
            Self::Smart | Self::All => true,
            Self::User => !p.system,
            Self::System => p.system,
            Self::Off => p.off,
            Self::Groups => p.batch > 0,
            Self::Review => true,
            Self::Snapshot => false,
        }
    }
}
struct Desk {
    focus: FocusHandle,
    harmony: Option<Entity<harmony_ui::Harmony>>,
    bridge: Option<Bridge>,
    devices: Vec<Device>,
    selected: Option<Device>,
    data: Option<Snapshot>,
    filter: Filter,
    scene: usize,
    facts: Facts,
    original: Option<Original>,
    recent: String,
    options: list_ui::Options,
    group: u8,
    profile: Option<Profile>,
    checked: BTreeSet<String>,
    batch_running: bool,
    progress: Option<adb::progress::Progress>,
    stopping: bool,
    search: Entity<InputState>,
    _sub: Subscription,
    scope_indices: Vec<usize>,
    only_selected: bool,
    indices: Vec<usize>,
    scroll: UniformListScrollHandle,
    busy: bool,
    error: bool,
    status: String,
    history: Vec<String>,
}
impl Desk {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        appearance::install(window, cx);
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、包名或建议   Ctrl+F"));
        let sub = cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(true, cx);
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            focus,
            harmony: None,
            bridge: None,
            devices: vec![],
            selected: None,
            data: None,
            filter: Filter::Smart,
            scene: 1,
            facts: Facts::default(),
            original: None,
            recent: String::new(),
            options: Default::default(),
            group: 0,
            profile: None,
            checked: BTreeSet::new(),
            batch_running: false,
            progress: None,
            stopping: false,
            search,
            _sub: sub,
            scope_indices: vec![],
            only_selected: false,
            indices: vec![],
            scroll: UniformListScrollHandle::new(),
            busy: false,
            error: false,
            status: String::new(),
            history: vec![],
        };
        view.connect_adb(None, window, cx);
        view
    }
    fn apps(&self) -> &[Package] {
        self.data.as_ref().map_or(&[], |s| s.apps.as_slice())
    }
    fn set_options(&mut self, options: list_ui::Options, cx: &mut Context<Self>) {
        self.options = options;
        self.refilter(true, cx);
    }
    fn refilter(&mut self, reset: bool, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_lowercase();
        self.scope_indices = self
            .apps()
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                self.filter.matches(p)
                    && (self.filter != Filter::Groups || self.group == 0 || self.group == p.batch)
                    && (self.filter != Filter::Review
                        || self
                            .profile
                            .as_ref()
                            .is_some_and(|profile| profile.changed(p)))
            })
            .map(|(i, _)| i)
            .collect();
        if self.filter == Filter::Smart
            && let Some(s) = &self.data
        {
            self.scope_indices.sort_by_key(|&i| {
                let p = &s.apps[i];
                let hint = assess(p, &self.facts, self.scene);
                (
                    p.off,
                    std::cmp::Reverse(hint.priority),
                    hint.risk,
                    std::cmp::Reverse(self.facts.pss_kib.get(&p.id).copied().unwrap_or(0)),
                )
            });
        }
        if matches!(self.filter, Filter::Groups | Filter::Review)
            && let Some(snap) = &self.data
        {
            // Put packages re-enabled by the OS first, then follow the batch order.
            self.scope_indices.sort_by_key(|&ix| {
                let p = &snap.apps[ix];
                (
                    p.off,
                    p.batch,
                    catalog::GROUPS.iter().position(|x| x.0 == p.id),
                )
            });
        }
        if self.options.by_package
            && let Some(s) = &self.data
        {
            self.scope_indices
                .sort_by(|&a, &b| s.apps[a].id.cmp(&s.apps[b].id));
        }
        self.only_selected &= !self.checked.is_empty();
        self.indices = self
            .scope_indices
            .iter()
            .copied()
            .filter(|&ix| {
                let p = &self.apps()[ix];
                (!self.only_selected || self.checked.contains(&p.id))
                    && (self.options.choice == Choice::All
                        || self.options.choice.matches(self.category(p)))
                    && (text.is_empty()
                        || p.id.to_lowercase().contains(&text)
                        || p.name.to_lowercase().contains(&text)
                        || self.matches_detail(p, &text)
                        || (p.batch > 0 && format!("第{}批", p.batch).contains(&text)))
            })
            .collect();
        if reset && !self.indices.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }
    fn start(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.busy = true;
        self.status = msg.into();
        self.error = false;
        cx.notify();
    }
    fn finish(&mut self, msg: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.progress = None;
        self.busy = false;
        self.status = msg.into();
        self.error = error;
        self.history.insert(0, self.status.clone());
        self.history.truncate(40);
        cx.notify();
    }
    fn connect_adb(
        &mut self,
        manual: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        if manual.is_none() && self.bridge.as_ref().is_some_and(|b| b.0.approved()) {
            self.refresh(None, window, cx);
            return;
        }
        self.start("正在检查 ADB 工具…", cx);
        cx.spawn_in(window, async move |weak, cx| {
            let result = tool::connect(tool::Kind::Adb, manual, cx).await;
            weak.update_in(cx, |this, window, cx| match result {
                Ok(tool) => {
                    this.bridge = Some(Bridge::new(tool));
                    this.selected = None;
                    this.busy = false;
                    this.refresh(None, window, cx);
                }
                Err(e) => this.finish(e, true, cx),
            })
            .ok();
        })
        .detach();
    }
    fn refresh(&mut self, wanted: Option<Device>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(bridge) = self.bridge.clone() else {
            self.finish(
                "找不到 adb.exe，请选择本机 Android SDK 的 platform-tools 目录中的 adb.exe。",
                true,
                cx,
            );
            return;
        };
        let preferred = wanted.or_else(|| self.selected.clone());
        let bridge = self.watch_adb(bridge, true, cx);
        self.checked.clear();
        let checking = self.filter == Filter::Review;
        self.start(
            if checking {
                "正在逐项核对停用状态…"
            } else {
                "正在读取设备与应用…"
            },
            cx,
        );
        let job = cx.background_spawn(async move {
            let list = bridge.devices()?;
            let current = match preferred {
                Some(ref p) => list
                    .iter()
                    .find(|d| d.serial == p.serial && d.state == "device")
                    .cloned(),
                None => {
                    let online: Vec<_> = list.iter().filter(|d| d.state == "device").collect();
                    (online.len() == 1).then(|| online[0].clone())
                }
            };
            let result = current
                .as_ref()
                .map(|dev| {
                    bridge.ensure_ready(dev)?;
                    let snap = bridge.scan(dev)?;
                    let facts = bridge.facts(dev, &snap);
                    bridge.1.stage(8)?;
                    if bridge.shell(dev, &["am", "get-current-user"])? != snap.user.to_string() {
                        return Err("当前用户已切换，请刷新。".to_string());
                    }
                    let dir = app_paths::data_dir()
                        .map_err(|err| err.to_string())?
                        .join("snapshots");
                    let boot = bridge.boot_id(dev);
                    bridge.1.stage(9)?;
                    let original = Original::load(&dir, dev, &snap, &facts)?;
                    let profile = Profile::open(dev, &snap, &boot, checking);
                    let recent = profile
                        .as_ref()
                        .map(|p| {
                            snapshot_ui::load(
                                &p.history_path().with_extension("preview.json"),
                                &original.time.to_string(),
                            )
                        })
                        .unwrap_or_default();
                    Ok::<_, String>((snap, profile, facts, original, recent))
                })
                .transpose();
            Ok::<_, String>((list, current, result))
        });
        cx.spawn_in(window, async move |weak, cx| {
            let mut outcome = job.await;
            if let Ok((_, _, Ok(Some((_, profile, _, original, _))))) = &mut outcome
                && let Some(migration) = original.pending.take()
                && profile.is_ok()
                && weak
                    .update(cx, |this, _| !this.cancelled())
                    .unwrap_or(false)
            {
                let detail = format!(
                    "{}\n来源 · {}\n将调整还原基准中的 {} 项应用状态。仅导入可信备份，不修改设备。",
                    original.identity(),
                    migration.source.display(),
                    migration.changes.len()
                );
                if let Ok(answer) = cx.update(|w, cx| {
                    w.prompt(
                        PromptLevel::Warning,
                        "导入旧版精简记录？",
                        Some(&detail),
                        &[
                            PromptButton::Cancel("暂不导入".into()),
                            PromptButton::new("确认导入"),
                        ],
                        cx,
                    )
                }) && matches!(answer.await, Ok(1))
                    && let Err(e) = migration.accept(original)
                {
                    *profile = Err(e);
                }
            }
            weak.update(cx, move |this, cx| {
                if this.cancelled() {
                    this.finish(
                        if this.data.is_some() {
                            "扫描已停止，保留上次完整结果。"
                        } else {
                            "扫描已停止，请刷新后再操作。"
                        },
                        false,
                        cx,
                    );
                    return;
                }
                let locked = this.progress.as_ref().is_some_and(|p| p.state().locked);
                this.data = None;
                this.profile = None;
                this.original = None;
                this.facts = Facts::default();
                this.selected = None;
                this.devices.clear();
                match outcome {
                    Err(msg) => this.finish(msg, true, cx),
                    Ok((list, current, result)) => {
                        this.devices = list;
                        this.selected = current;
                        match result {
                            Err(msg) => this.finish(msg, true, cx),
                            Ok(Some((data, profile, facts, original, recent))) => {
                                this.recent = recent;
                                this.original = Some(original);
                                this.facts = facts;
                                let n = data.apps.len();
                                this.data = Some(data);
                                match profile {
                                    Ok(p) => {
                                        this.profile = Some(p);
                                        if checking {
                                            let n = this.changed_count();
                                            this.finish(
                                                format!("检查完成，发现 {n} 项重新启用。"),
                                                false,
                                                cx,
                                            );
                                        } else {
                                            let note = if locked {
                                                " · 扫描时设备已锁屏，操作前将再次检测"
                                            } else {
                                                ""
                                            };
                                            this.finish(
                                                format!("已同步 {n} 个应用{note}"),
                                                false,
                                                cx,
                                            );
                                        }
                                    }
                                    Err(e) => this.finish(
                                        format!("设备档案不可用，已切换为只读。{e}"),
                                        true,
                                        cx,
                                    ),
                                }
                            }
                            Ok(None) => {
                                let msg = if this.devices.is_empty() {
                                    "未检测到设备。连接 USB，开启调试后刷新。"
                                } else if this.devices.iter().any(|d| d.state == "device") {
                                    "请在左侧选择要管理的设备。"
                                } else {
                                    "请解锁设备并允许 USB 调试，然后刷新。"
                                };
                                this.finish(msg, false, cx);
                            }
                        }
                    }
                }
                this.refilter(true, cx);
                if checking {
                    this.checked = this.selectable();
                }
            })
            .ok();
        })
        .detach();
    }
    fn drop_apk(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.is_some() && self.profile.is_none() {
            return self.finish("设备档案不可用，无法安装，请刷新。", true, cx);
        }
        if self.busy || window.has_active_dialog(cx) {
            return;
        }
        if !self.checked.is_empty() {
            return self.finish("请先清空批量选择，再拖入 APK。", true, cx);
        }
        if self.data.is_none() {
            self.finish("请先连接并选择设备。", true, cx);
            return;
        }
        let [path] = paths.paths() else {
            self.finish("一次只能拖入一个 APK。", true, cx);
            return;
        };
        let path = path.clone();
        self.start("正在读取 APK 清单…", cx);
        cx.spawn_in(window, async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    apk::prepare(&path).map(|(apk, id)| Operation::Install(apk, id))
                })
                .await;
            weak.update_in(cx, move |this, w, cx| match result {
                Ok(op) => {
                    this.finish("已读取 APK 清单", false, cx);
                    this.confirm(op, w, cx);
                }
                Err(e) => this.finish(e, true, cx),
            })
            .ok();
        })
        .detach();
    }
    fn choose_file(&mut self, install: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || (install && (self.profile.is_none() || !self.checked.is_empty())) {
            return;
        }
        let prompt = if install {
            "选择 APK 文件"
        } else {
            "选择 Android SDK 的 adb.exe"
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        self.start(prompt, cx);
        cx.spawn_in(window, async move |weak, cx| {
            let res = match rx.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let result = match res {
                Ok(Some(path)) if install => {
                    cx.background_spawn(async move {
                        apk::prepare(&path).map(|package| Some((path, Some(package))))
                    })
                    .await
                }
                Ok(Some(path)) => Ok(Some((path, None))),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            weak.update_in(cx, move |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(None) => this.finish("已取消选择", false, cx),
                    Err(e) => this.finish(e, true, cx),
                    Ok(Some((_, Some((apk, package))))) => {
                        this.status = "已读取 APK 清单".into();
                        cx.notify();
                        this.confirm(Operation::Install(apk, package), window, cx);
                    }
                    Ok(Some((path, None))) => this.connect_adb(Some(path), window, cx),
                }
            })
            .ok();
        })
        .detach();
    }
    fn review_app(&self, p: &Package, effect: confirmation::Effect) -> confirmation::Item {
        let disabling = effect == confirmation::Effect::Disable;
        let detail = self.facts.detail(p);
        confirmation::Item {
            name: p.name.to_owned(),
            package: p.id.clone(),
            version: Some(p.version.clone()),
            kind: if p.system {
                "系统应用"
            } else {
                "第三方应用"
            },
            risk: disabling.then(|| assess(p, &self.facts, self.scene).risk),
            impact: if disabling {
                detail
                    .map(|d| d.impact)
                    .or_else(|| analysis::rule(&self.facts.brand, &p.id).map(|r| r.2))
            } else {
                None
            },
        }
    }
    fn confirm(&self, op: Operation, window: &mut Window, cx: &mut Context<Self>) {
        use confirmation::{Effect, Item, Single};
        if self.busy || self.profile.is_none() || !self.checked.is_empty() {
            return;
        }
        let (Some(dev), Some(data)) = (self.selected.clone(), self.data.as_ref()) else {
            return;
        };
        let model = data.model.clone();
        let user = data.user;
        let id = op.id();
        let installed = data.apps.iter().find(|p| p.id == id);
        if let Some(p) = installed
            && !p.version_known()
        {
            confirmation::unverified(window, cx, &[p]);
            return;
        }
        let expected = installed.cloned();
        let keyboard = id == "com.baidu.input_huawei";
        let (effect, notice) = match &op {
            Operation::Install(..) if installed.is_some() => (
                Effect::ReplaceApk,
                "将覆盖已安装的应用。请核对文件来源，并在设备上确认安装。最多等待 10 分钟，请勿重复提交。",
            ),
            Operation::Install(..) => (
                Effect::InstallApk,
                "仅安装可信来源的文件。设备可能需要多次确认，最多等待 10 分钟，请勿重复提交。",
            ),
            Operation::Uninstall(_) => (
                Effect::Uninstall,
                "将卸载当前用户的应用并删除其本地数据。此操作无法撤销，请先备份。",
            ),
            Operation::Enable(_) if keyboard => (
                Effect::Enable,
                "将百度输入法重新加入可选键盘，保留当前默认输入法。",
            ),
            Operation::Enable(_) => (
                Effect::Enable,
                "允许应用及其服务重新运行，并停止跟踪此应用的停用状态。",
            ),
            Operation::Disable(_) if keyboard => (
                Effect::Disable,
                "将停用百度输入法并移出可选键盘。重启后系统可能重新启用应用包。",
            ),
            Operation::Disable(_) => (
                Effect::Disable,
                "保留应用和数据，暂停相关服务。可在「应用库」的「已停用」中重新启用。",
            ),
        };
        let app = match installed {
            Some(p) => self.review_app(p, effect),
            None if effect == Effect::InstallApk => Item {
                name: catalog::describe(id).0.into(),
                package: id.into(),
                kind: "本地 APK",
                version: None,
                risk: None,
                impact: None,
            },
            None => return,
        };
        let preview = Single {
            app,
            effect,
            device: format!("Android · {model} · {} · 用户 {user}", dev.serial),
            source: if let Operation::Install(path, _) = &op {
                Some(path.file.source.clone())
            } else {
                None
            },
            notice: match &op {
                Operation::Install(apk, _) => match apk.version {
                    Some(v) => format!("目标版本代码 {v}。{notice}"),
                    None => format!("清单未提供可核实的版本代码。{notice}"),
                },
                _ => notice.into(),
            },
        };
        let action = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, w, cx| {
            let expected = expected.clone();
            let (op, dev, model, action) = (op.clone(), dev.clone(), model.clone(), action.clone());
            preview.render(dialog, w, cx).on_ok(move |_, _, cx| {
                action
                    .update(cx, |view, cx| {
                        view.execute(
                            dev.clone(),
                            user,
                            model.clone(),
                            op.clone(),
                            expected.clone(),
                            cx,
                        )
                    })
                    .ok();
                true
            })
        });
    }
    fn execute(
        &mut self,
        d: Device,
        user: u32,
        model: String,
        op: Operation,
        expected: Option<Package>,
        cx: &mut Context<Self>,
    ) {
        if self.busy || !self.checked.is_empty() || self.selected.as_ref() != Some(&d) {
            return;
        }
        let Some(mut profile) = self.profile.clone() else {
            return self.finish("设备档案不可用，未执行操作。", true, cx);
        };
        let Some(bridge) = self.bridge.clone() else {
            return;
        };
        let line = format!("{} {}  ·  {}", op.label(), op.id(), d.serial);
        if matches!(op, Operation::Install(..)) {
            self.start(
                format!("请在设备上核对安装提示，最多等待 10 分钟。正在{line}"),
                cx,
            );
        } else {
            self.start(format!("正在{line}，请留意设备提示…"), cx);
        }
        let bridge = self.watch_adb(bridge, false, cx);
        let previous = expected;
        let job = cx.background_spawn(async move {
            let mut log = match profile.reserve() {
                Ok(log) => log,
                Err(e) => return Some(((None, format!("未执行操作，请刷新。{e}"), true), None)),
            };
            let result = bridge
                .execute_checked(&d, user, &model, &op, previous.as_ref(), || profile.check());
            if bridge.1.state().cancelled {
                return None;
            }
            let outcome = match result {
                Ok(snapshot) => {
                    let app = snapshot
                        .apps
                        .iter()
                        .find(|p| p.id == op.id())
                        .or(previous.as_ref());
                    let saved = profile.record(&mut log, &op, None, app);
                    match saved {
                        Ok(_) => (Some(snapshot), format!("已{line}"), false),
                        Err(e) => (Some(snapshot), format!("已{line}。{e}"), true),
                    }
                }
                Err(e) => {
                    let snapshot = bridge
                        .scan(&d)
                        .ok()
                        .filter(|s| s.model == model && s.user == user);
                    use batch::archive::{Record, Status};
                    let app = snapshot
                        .as_ref()
                        .and_then(|s| s.apps.iter().find(|p| p.id == op.id()));
                    let status = if matches!((&op,app),(Operation::Disable(_),Some(p)) if !p.off)
                        || matches!((&op,app),(Operation::Enable(_),Some(p)) if p.off)
                        || matches!((&op, app), (Operation::Uninstall(_), Some(_)))
                    {
                        Status::Failed
                    } else {
                        Status::Unverified
                    };
                    let warning = Profile::append_locked(
                        &mut log,
                        &[Record::new(&op, None, status, &e, app)],
                    )
                    .err()
                    .unwrap_or_default();
                    (snapshot, format!("{e}  ·  {line} {warning}"), true)
                }
            };
            Some((outcome, Some(profile)))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            weak.update(cx, move |view, cx| {
                let Some(((snapshot, msg, err), profile)) = result else {
                    return view.finish("已取消等待，未提交设备操作。", false, cx);
                };
                view.profile = profile;
                view.checked.clear();
                view.data = snapshot;
                view.finish(msg, err, cx);
                view.refilter(false, cx);
            })
            .ok();
        })
        .detach();
    }
    fn log(&self, window: &mut Window, cx: &mut Context<Self>) {
        let log = self.history.clone();
        let path = self
            .bridge
            .as_ref()
            .map(|b| b.0.path().display().to_string())
            .unwrap_or_default();
        window.open_dialog(cx, move |dialog, w, cx| {
            dialog
                .centered()
                .width(w.rem_size() * 36.)
                .title("本次会话记录")
                .child(
                    div()
                        .text_size(rems(0.8125))
                        .text_color(cx.theme().muted_foreground)
                        .child(path.clone()),
                )
                .child(
                    div()
                        .id("log-list")
                        .max_h(panels::list_height(w, 12., 20.))
                        .overflow_y_scroll()
                        .children(log.iter().map(|msg| {
                            div()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .text_sm()
                                .child(msg.clone())
                        })),
                )
        });
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        use gpui_kit::assets::IconName as Glyph;
        use workspace::{destination, section};
        let switch = Button::new("harmony")
            .disabled(self.busy)
            .accessibility_label("切换到 HarmonyOS · HDC")
            .on_click(cx.listener(|this, _, w, cx| {
                let owner = cx.weak_entity();
                this.harmony = Some(cx.new(|cx| harmony_ui::Harmony::new(owner, w, cx)));
                cx.notify();
            }));
        let mut devices = workspace::devices("ADB", self.devices.is_empty(), self.busy, cx);
        for d in &self.devices {
            let chosen = Some(d) == self.selected.as_ref();
            let snap = self.data.as_ref().filter(|_| chosen);
            let detail = snap.map_or_else(
                || format!("ADB · {}", d.status()),
                |s| format!("ADB · API {} · 用户 {}", s.api, s.user),
            );
            let device = d.clone();
            devices = devices.child(
                workspace::device(
                    &d.serial,
                    snap.map_or(&d.model, |s| &s.model),
                    detail,
                    chosen,
                    d.state == "device",
                    cx,
                )
                .disabled(self.busy || d.state != "device")
                .on_click(cx.listener(move |this, _, w, cx| {
                    if chosen && let Some(s) = &this.data {
                        let system = s.apps.iter().filter(|p| p.system).count();
                        let disabled = s.apps.iter().filter(|p| p.off).count();
                        list_ui::device_info(
                            w,
                            cx,
                            s.model.clone(),
                            device.serial.clone(),
                            vec![
                                (
                                    "连接方式",
                                    format!(
                                        "ADB · {} · {}",
                                        list_ui::link(&device.serial),
                                        device.status()
                                    ),
                                ),
                                (
                                    "系统",
                                    format!(
                                        "{} · Android API {} · 用户 {}",
                                        s.brand.to_uppercase(),
                                        s.api,
                                        s.user
                                    ),
                                ),
                                (
                                    "应用清单",
                                    format!(
                                        "共 {} 项 · 系统 {system} · 第三方 {} · 已停用 {disabled}",
                                        s.apps.len(),
                                        s.apps.len() - system
                                    ),
                                ),
                                (
                                    "首次快照",
                                    this.original.as_ref().map_or_else(
                                        || "暂不可用".to_string(),
                                        |o| {
                                            format!(
                                                "{} · {} 项",
                                                batch::archive::local_time(o.time as i64),
                                                o.apps.len()
                                            )
                                        },
                                    ),
                                ),
                                (
                                    "设备档案",
                                    if this.profile.is_some() {
                                        "已载入"
                                    } else {
                                        "不可用，仅可查看"
                                    }
                                    .to_string(),
                                ),
                            ],
                        );
                    } else {
                        this.refresh(Some(device.clone()), w, cx)
                    }
                })),
            );
        }
        let waiting = self.busy.then_some(
            if self.progress.as_ref().is_some_and(|p| p.state().stage != 0) {
                "扫描完成后可用"
            } else {
                "当前操作结束后可用"
            },
        );
        let item = |id, icon, filter: Filter, count: Option<usize>| {
            let library = filter == Filter::All;
            destination(
                id,
                icon,
                if library { "应用库" } else { filter.label() },
                count.map(|n| n.to_string()),
                self.filter == filter || (library && self.filter.library()),
                waiting,
                cx,
            )
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(filter, w, cx)))
        };
        let archive = |id, icon, label, batches| {
            destination(
                id,
                icon,
                label,
                None,
                false,
                waiting.or_else(|| self.profile.is_none().then_some("连接设备并完成扫描后可用")),
                cx,
            )
            .on_click(cx.listener(move |this, _, w, cx| this.open_archive(batches, w, cx)))
        };
        let nav = workspace::navigation(cx)
            .child(section("应用管理", cx))
            .child(item("smart", Glyph::ChartPie, Filter::Smart, None))
            .child(item(
                "library",
                Glyph::LayoutGrid,
                Filter::All,
                self.data.as_ref().map(|s| s.apps.len()),
            ))
            .child(item(
                "groups",
                Glyph::ListOrdered,
                Filter::Groups,
                self.data
                    .as_ref()
                    .map(|_| self.apps().iter().filter(|p| p.batch > 0).count()),
            ))
            .child(section("检查与还原", cx))
            .child(
                item(
                    "review",
                    Glyph::ListRestart,
                    Filter::Review,
                    self.profile.as_ref().map(|_| self.changed_count()),
                )
                .when(!self.busy, |b| {
                    b.tooltip("立即核对停用状态，不会重启设备或自动停用")
                }),
            )
            .child(item("snapshot", Glyph::Database, Filter::Snapshot, None))
            .child(workspace::archives(
                archive("adb-history", Glyph::FileClock, "操作历史…", false),
                archive("adb-results", Glyph::ListChecks, "批量结果…", true),
                cx,
            ));
        let mut side = workspace::sidebar(false, switch, cx)
            .child(devices)
            .child(nav);
        if let Some((free, total)) = self
            .data
            .as_ref()
            .and_then(|s| s.memory)
            .filter(|(_, total)| *total > 0)
        {
            let memory = if total < 1024 * 1024 {
                format!(
                    "{:.1} / {:.1} MiB",
                    free as f64 / 1024.,
                    total as f64 / 1024.
                )
            } else {
                format!(
                    "{:.2} / {:.2} GiB",
                    free as f64 / 1048576.,
                    total as f64 / 1048576.
                )
            };
            side = side.child(
                v_flex()
                    .mx_5()
                    .my_3()
                    .when(appearance::compact(cx), |v| v.my_1())
                    .gap_2()
                    .text_size(rems(0.8125))
                    .text_color(cx.theme().muted_foreground)
                    .child(h_flex().justify_between().child("可用内存").child(memory))
                    .child(
                        div().h_1().rounded_full().bg(cx.theme().border).child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(workspace::accent(cx))
                                .w(relative(free as f32 / total as f32)),
                        ),
                    ),
            );
        }
        side.child(
            h_flex()
                .border_t_1()
                .border_color(cx.theme().border)
                .p_2()
                .flex_shrink_0()
                .justify_between()
                .child(
                    Button::new("adb-path")
                        .small()
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .label("选择 ADB…")
                        .disabled(self.busy)
                        .tooltip(
                            self.bridge
                                .as_ref()
                                .map(|b| b.0.path().display().to_string())
                                .unwrap_or_else(|| "选择 adb.exe".into()),
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.choose_file(false, w, cx))),
                )
                .child(
                    Button::new("log")
                        .ghost()
                        .small()
                        .icon(IconName::FileText)
                        .label("会话日志…")
                        .on_click(cx.listener(|this, _, w, cx| this.log(w, cx))),
                ),
        )
    }

    fn library_tabs(&self, cx: &Context<Self>) -> Div {
        workspace::tabs().children(LIBRARY.into_iter().map(|f| {
            let n = self.apps().iter().filter(|p| f.matches(p)).count();
            workspace::tab(
                ("filter", f as usize),
                format!("{}  {n}", f.label()),
                self.filter == f,
                cx,
            )
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(f, w, cx)))
        }))
    }

    fn snapshot_page(&self, cx: &Context<Self>) -> AnyElement {
        let (Some(s), Some(o)) = (&self.data, &self.original) else {
            return workspace::empty(
                "首次快照暂不可用",
                "连接设备并完成扫描后，可在这里比对和还原应用状态。",
                cx,
            )
            .into_any_element();
        };
        let off = s.apps.iter().filter(|p| p.off).count();
        let diff = o.diff(s);
        let note = if diff.unavailable.is_empty() {
            "各类按应用计数，同一应用可能有多项变化。".into()
        } else {
            format!("有 {} 个版本未知，未计入版本变化。", diff.unavailable.len())
        };
        workspace::snapshot(o.identity(),
            format!("{} 个应用 · 已停用 {off} 个 · {}",s.apps.len(),s.brand.to_uppercase()),
            format!("{} · {} 个应用{}",batch::archive::local_time(o.time as i64),o.apps.len(), if o.historical {" · 已关联精简前记录"} else {""}),
            snapshot_ui::section(Some(snapshot_ui::Counts::android(&diff)),note,&self.recent,cx),
            "仅还原符合条件的启用和停用状态。新增、缺失、类型变化及受保护的应用会跳过，版本不会回退。",
            Button::new("baseline").primary().icon(IconName::Undo).label("预览快照差异…")
                .disabled(self.busy || self.profile.is_none())
                .on_click(cx.listener(|this, _, w, cx| this.preview_original(w,cx))), cx).into_any_element()
    }

    fn row(&self, p: &Package, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let smart = self.filter == Filter::Smart;
        let hint = assess(p, &self.facts, self.scene);
        let risk_color = workspace::risk_color(hint.risk, cx);
        let kind = if p.system { "系统" } else { "第三方" };
        let id = p.id.clone();
        let compact = self.options.compact;
        let off = p.off;
        let mut buttons = h_flex()
            .w(self.filter.action_width())
            .flex_shrink_0()
            .justify_end()
            .gap_2();
        let app = p.clone();
        buttons = buttons.child(
            Button::new(SharedString::from(format!("adb-detail-{id}")))
                .small()
                .outline()
                .label("详情…")
                .accessibility_label(format!("{}应用详情", p.title()))
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, w, cx| this.app_detail(&app, w, cx))),
        );
        if self.profile.is_some()
            && p.can_change()
            && (p.off || !self.facts.protected.contains(&id))
            && (!smart || p.off || self.suggest(p))
        {
            let act = if off {
                Operation::Enable(id.clone())
            } else {
                Operation::Disable(id.clone())
            };
            buttons = buttons.child(
                Button::new(SharedString::from(format!("change-{id}")))
                    .small()
                    .outline()
                    .label(act.label())
                    .accessibility_label(format!("{}{}", act.label(), p.title()))
                    .disabled(self.busy || !self.checked.is_empty())
                    .when(!self.checked.is_empty(), |b| {
                        b.tooltip("清空批量选择后可单独操作")
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.confirm(act.clone(), w, cx))),
            );
            if !p.system && !smart {
                let act = Operation::Uninstall(id.clone());
                buttons = buttons.child(
                    Button::new(SharedString::from(format!("remove-{id}")))
                        .small()
                        .ghost()
                        .text_color(appearance::danger(cx))
                        .label("卸载")
                        .accessibility_label(format!("卸载{}", p.title()))
                        .disabled(self.busy || !self.checked.is_empty())
                        .when(!self.checked.is_empty(), |b| {
                            b.tooltip("清空批量选择后可单独操作")
                        })
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.confirm(act.clone(), w, cx)),
                        ),
                );
            }
        } else if !smart {
            let why = if self.profile.is_none() {
                "仅查看"
            } else if self.facts.protected.contains(&id) || analysis::critical(&id) {
                "受保护"
            } else {
                "仅查看"
            };
            buttons = buttons.child(div().text_size(rems(0.8125)).text_color(muted).child(why));
        }
        let meta = if p.name.is_empty() {
            if p.version.is_empty() {
                kind.into()
            } else {
                format!("版本代码  {}", p.version)
            }
        } else {
            id.clone()
        };
        list_ui::row(self.checked.contains(&id), self.options.height(smart), cx)
            .id(SharedString::from(format!("row-{id}")))
            .child(self.row_check(p, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .pr_3()
                    .child(list_ui::identity(
                        p.title(),
                        &meta,
                        (smart && !compact).then(|| {
                            format!(
                                "{}  ·  {}",
                                self.facts.detail(p).map_or(hint.reason, |d| d.purpose),
                                hint.activity
                            )
                        }),
                        cx,
                    ))
                    .child(list_ui::package_copy(&id)),
            )
            .child(
                v_flex()
                    .w(rems(5.5))
                    .flex_shrink_0()
                    .text_sm()
                    .child(
                        div()
                            .text_color(if smart {
                                risk_color
                            } else {
                                cx.theme().foreground
                            })
                            .child(if smart { hint.risk.text() } else { kind }),
                    )
                    .when(smart, |e| {
                        e.child(
                            div()
                                .text_size(rems(0.8125))
                                .text_color(if self.suggest(p) {
                                    workspace::accent(cx)
                                } else {
                                    muted
                                })
                                .child(if off {
                                    "无需停用"
                                } else if self.suggest(p) {
                                    "可考虑"
                                } else if self.facts.protected.contains(&id)
                                    || analysis::critical(&id)
                                {
                                    "受保护"
                                } else if !p.can_change() {
                                    "仅查看"
                                } else {
                                    "建议保留"
                                }),
                        )
                    })
                    .when(!smart && p.batch > 0, |e| {
                        e.child(
                            div()
                                .text_size(rems(0.8125))
                                .text_color(muted)
                                .child(format!("第 {} 批", p.batch)),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w(rems(5.5))
                    .flex_shrink_0()
                    .gap_2()
                    .text_sm()
                    .text_color(if off { muted } else { cx.theme().foreground })
                    .child(div().size_2().rounded_full().bg(if off {
                        muted
                    } else {
                        cx.theme().success
                    }))
                    .child(if off { "已停用" } else { "已启用" }),
            )
            .child(buttons)
    }
}
impl Desk {
    fn shortcut(&mut self, key: workspace::Shortcut, w: &mut Window, cx: &mut Context<Self>) {
        use workspace::Shortcut;
        if self.busy {
            return;
        }
        match key {
            Shortcut::Refresh => self.connect_adb(None, w, cx),
            Shortcut::Archive(batches) => self.open_archive(batches, w, cx),
            Shortcut::Select if self.filter != Filter::Snapshot && self.data.is_some() => {
                self.checked.extend(self.selectable());
                self.refilter(false, cx);
            }
            Shortcut::Clear if !self.checked.is_empty() => {
                self.checked.clear();
                self.refilter(false, cx);
            }
            _ => {}
        }
    }
}
impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(harmony) = &self.harmony {
            return harmony.clone().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let snapshot = self.filter == Filter::Snapshot;
        let progress = self
            .progress
            .as_ref()
            .map(|p| p.state())
            .filter(|s| s.stage != 0 || s.waiting);
        let title = workspace::header(
            if self.filter.library() {
                "应用库"
            } else {
                self.filter.label()
            },
            (!snapshot && self.data.is_some()).then_some((
                &self.search,
                self.indices.len(),
                self.batch_running,
            )),
            cx,
        )
        .child(
            Button::new("refresh")
                .outline()
                .icon(IconName::RefreshCw)
                .tooltip("刷新当前页面  F5")
                .label("刷新")
                .loading(self.busy)
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, w, cx| this.connect_adb(None, w, cx))),
        )
        .when(!snapshot && self.data.is_some(), |v| {
            v.child(
                Button::new("install")
                    .outline()
                    .icon(IconName::Plus)
                    .label("安装 APK…")
                    .tooltip(if self.checked.is_empty() {
                        "选择文件，或将单个 APK 拖入窗口"
                    } else {
                        "清空批量选择后可安装 APK"
                    })
                    .disabled(
                        self.busy
                            || self.data.is_none()
                            || self.profile.is_none()
                            || !self.checked.is_empty(),
                    )
                    .on_click(cx.listener(|this, _, w, cx| this.choose_file(true, w, cx))),
            )
        });
        let columns = h_flex()
            .px_5()
            .h_9()
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .text_color(muted)
            .text_size(rems(0.8125))
            .child(self.check_header(cx))
            .child(self.options.heading(self.busy, cx, Self::set_options))
            .child(div().w(rems(5.5)).child(if self.filter == Filter::Smart {
                "风险 / 建议"
            } else {
                "类型"
            }))
            .child(div().w(rems(5.5)).child("状态"))
            .child(
                div()
                    .w(self.filter.action_width())
                    .text_right()
                    .child("操作"),
            );
        let body = if snapshot {
            self.snapshot_page(cx)
        } else if self.indices.is_empty() {
            let (label, msg) = if self.busy {
                ("正在读取设备", self.status.as_str())
            } else if self.data.is_none()
                || (self.filter == Filter::Review && self.profile.is_none())
            {
                ("设备尚未就绪", self.status.as_str())
            } else if self.filter == Filter::Review && self.changed_count() == 0 {
                ("未发现重新启用的应用", "当前没有需要重新停用的应用。")
            } else if self.options.choice == Choice::Suggested
                && self.search.read(cx).value().is_empty()
            {
                ("当前场景暂无建议", "选择「全部」查看所有应用的风险和用途。")
            } else {
                ("没有匹配的应用", "请更换关键词或筛选条件。")
            };
            workspace::empty(label, msg, cx).into_any_element()
        } else {
            let list = uniform_list(
                "packages",
                self.indices.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|i| {
                            this.indices
                                .get(i)
                                .and_then(|i| this.apps().get(*i))
                                .map(|p| this.row(p, cx))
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
            (!snapshot && self.data.is_some() && !self.batch_running).then_some(&self.search),
            cx,
            Self::shortcut,
        )
        .on_drop(cx.listener(Self::drop_apk))
        .child(self.sidebar(cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(title)
                .when_some(progress, |v, s| v.child(self.progress_bar(s, cx)))
                .when(self.filter == Filter::Smart && self.data.is_some(), |v| {
                    v.child(self.smart_bar(cx))
                })
                .when(self.filter == Filter::Groups && self.data.is_some(), |v| {
                    v.child(self.group_tabs(cx))
                })
                .when(self.filter == Filter::Review && self.data.is_some(), |v| {
                    v.child(self.review_summary(cx))
                })
                .when(self.filter.library() && self.data.is_some(), |v| {
                    v.child(self.library_tabs(cx))
                })
                .when(!snapshot && !self.indices.is_empty(), |v| v.child(columns))
                .child(body)
                .when(
                    (!self.checked.is_empty() || self.batch_running)
                        && !progress.is_some_and(|s| s.waiting),
                    |v| v.child(self.batch_bar(cx)),
                )
                .when(snapshot || self.data.is_some(), |v| v.child(footer)),
        )
        .into_any_element()
    }
}
fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            cx.set_app_identity("PruneBench.Desktop", "剪枝台 PruneBench");
            gpui_kit::init(cx);
            cx.bind_keys([KeyBinding::new(
                "ctrl-f",
                workspace::FindApp,
                Some("Workspace"),
            )]);
            gpui_kit::component::set_locale("zh-CN");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = appearance::bounds(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(appearance::minimum(bounds.size)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("剪枝台 PruneBench · Android 与 HarmonyOS 应用管理".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| Desk::new(window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
