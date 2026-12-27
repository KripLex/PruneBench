#![windows_subsystem = "windows"]
mod adb;
mod adb_status;
mod analysis;
mod app_detail;
mod command;
mod harmony_ui;
mod hdc;
mod matepad;
mod smart_ui;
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
}
const FILTERS: [Filter; 7] = [
    Filter::Smart,
    Filter::All,
    Filter::User,
    Filter::System,
    Filter::Off,
    Filter::Groups,
    Filter::Review,
];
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
        }
    }
    fn icon(self) -> IconName {
        match self {
            Self::Smart => IconName::ChartPie,
            Self::All => IconName::LayoutDashboard,
            Self::User => IconName::User,
            Self::System => IconName::Cpu,
            Self::Off => IconName::Pause,
            Self::Groups => IconName::Star,
            Self::Review => IconName::RotateCw,
        }
    }
    fn matches(self, p: &Package) -> bool {
        match self {
            Self::Smart | Self::All => true,
            Self::User => !p.system,
            Self::System => p.system,
            Self::Off => p.off,
            Self::Groups => p.batch > 0,
            Self::Review => true,
        }
    }
}
struct Desk {
    harmony: Option<Entity<harmony_ui::Harmony>>,
    bridge: Option<Bridge>,
    devices: Vec<Device>,
    selected: Option<Device>,
    data: Option<Snapshot>,
    filter: Filter,
    scene: usize,
    facts: Facts,
    original: Option<Original>,
    only_suggested: bool,
    group: u8,
    profile: Option<Profile>,
    checked: BTreeSet<String>,
    batch_running: bool,
    progress: Option<adb::progress::Progress>,
    stopping: bool,
    search: Entity<InputState>,
    _sub: Subscription,
    indices: Vec<usize>,
    scroll: UniformListScrollHandle,
    busy: bool,
    error: bool,
    status: String,
    history: Vec<String>,
}
impl Desk {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder("搜索名称、包名、用途、风险或建议"));
        let sub = cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(true, cx);
            }
        });
        let mut view = Self {
            harmony: None,
            bridge: adb::find_adb().map(Bridge::new),
            devices: vec![],
            selected: None,
            data: None,
            filter: Filter::Smart,
            scene: 1,
            facts: Facts::default(),
            original: None,
            only_suggested: false,
            group: 0,
            profile: None,
            checked: BTreeSet::new(),
            batch_running: false,
            progress: None,
            stopping: false,
            search,
            _sub: sub,
            indices: vec![],
            scroll: UniformListScrollHandle::new(),
            busy: false,
            error: false,
            status: String::new(),
            history: vec![],
        };
        view.refresh(None, cx);
        view
    }
    fn apps(&self) -> &[Package] {
        self.data.as_ref().map_or(&[], |s| s.apps.as_slice())
    }
    fn refilter(&mut self, reset: bool, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_lowercase();
        self.indices = self
            .apps()
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                self.filter.matches(p)
                    && (self.filter != Filter::Smart || !self.only_suggested || self.suggest(p))
                    && (self.filter != Filter::Groups || self.group == 0 || self.group == p.batch)
                    && (self.filter != Filter::Review
                        || self
                            .profile
                            .as_ref()
                            .is_some_and(|profile| profile.changed(p)))
                    && (text.is_empty()
                        || p.id.to_lowercase().contains(&text)
                        || p.name.to_lowercase().contains(&text)
                        || self.matches_detail(p, &text)
                        || (p.batch > 0 && format!("第{}批", p.batch).contains(&text)))
            })
            .map(|(i, _)| i)
            .collect();
        if self.filter == Filter::Smart
            && let Some(s) = &self.data
        {
            self.indices.sort_by_key(|&i| {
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
            self.indices.sort_by_key(|&ix| {
                let p = &snap.apps[ix];
                (
                    p.off,
                    p.batch,
                    catalog::GROUPS.iter().position(|x| x.0 == p.id),
                )
            });
        }
        if let Some(snap) = &self.data {
            let indices = &self.indices;
            self.checked
                .retain(|id| indices.iter().any(|&ix| snap.apps[ix].id == *id));
        } else {
            self.checked.clear();
        }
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
    fn refresh(&mut self, wanted: Option<Device>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.bridge.is_none() {
            self.bridge = adb::find_adb().map(Bridge::new);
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
                    let dir = std::path::PathBuf::from(
                        std::env::var_os("LOCALAPPDATA").ok_or("本机应用目录不可用")?,
                    )
                    .join("DroidDesk")
                    .join("snapshots");
                    let boot = bridge.boot_id(dev);
                    bridge.1.stage(9)?;
                    let original = Original::load(&dir, dev, &snap, &facts)?;
                    let profile = Profile::open(dev, &snap, &boot, checking);
                    Ok::<_, String>((snap, profile, facts, original))
                })
                .transpose();
            Ok::<_, String>((list, current, result))
        });
        cx.spawn(async move |weak, cx| {
            let outcome = job.await;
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
                            Ok(Some((data, profile, facts, original))) => {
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
                    this.select_visible(true, cx);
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
                    apk::inspect(&path).map(|id| Operation::Install(path, id))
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
        if self.busy || (install && self.profile.is_none()) {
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
                        apk::inspect(&path).map(|package| Some((path, Some(package))))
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
                    Ok(Some((path, Some(package)))) => {
                        this.status = "已读取 APK 清单".into();
                        cx.notify();
                        this.confirm(Operation::Install(path, package), window, cx);
                    }
                    Ok(Some((path, None))) => {
                        if path
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case("adb.exe"))
                            && path.is_file()
                        {
                            this.bridge = Some(Bridge::new(path));
                            this.selected = None;
                            this.refresh(None, cx);
                        } else {
                            this.finish("请选择名为 adb.exe 的程序。", true, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }
    fn confirm(&self, op: Operation, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.profile.is_none() {
            return;
        }
        let (Some(dev), Some(data)) = (self.selected.clone(), self.data.as_ref()) else {
            return;
        };
        let model = data.model.clone();
        let user = data.user;
        let id = op.id().to_owned();
        let name = catalog::describe(&id).0;
        let target = format!("{}   ·   {}   ·   用户 {}", model, dev.serial, user);
        let verb = op.label();
        let danger = matches!(op, Operation::Uninstall(_));
        let warning = match &op {
            Operation::Install(path, _) => {
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                let info = if data.apps.iter().any(|p| p.id == id) {
                    "将覆盖安装已有应用，设备可能要求确认。"
                } else {
                    "请确认文件来源可信，并留意设备上的安装提示。"
                };
                format!("{file}\n{info}\n设备可能分多步确认。等待上限为 10 分钟，请勿重复提交。")
            }
            Operation::Uninstall(_) => {
                "将卸载当前用户的应用并删除其本地数据。此操作无法撤销。".to_string()
            }
            Operation::Enable(_) if id == "com.baidu.input_huawei" => {
                "同时将百度输入法加入可用键盘，保留当前默认输入法。".into()
            }
            Operation::Enable(_) => "允许此应用及其服务重新运行。".into(),
            Operation::Disable(_) if id == "com.baidu.input_huawei" => {
                "移出可选键盘并停用应用。重启后系统可能重新启用应用包。".into()
            }
            Operation::Disable(_) => {
                "保留应用和数据，相关功能将暂停。可在「已停用」中恢复。".into()
            }
        };
        let action = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (op, dev, model, action) = (op.clone(), dev.clone(), model.clone(), action.clone());
            let title = if name.is_empty() {
                format!("确认{verb}此应用？")
            } else {
                format!("{verb}「{name}」？")
            };
            dialog
                .confirm()
                .centered()
                .width(px(480.))
                .title(title)
                .description(
                    v_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(id.clone()),
                        )
                        .child(target.clone())
                        .child(warning.clone()),
                )
                .ok_text(verb)
                .cancel_text("取消")
                .ok_variant(if danger {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                })
                .on_ok(move |_, _, cx| {
                    action
                        .update(cx, |view, cx| {
                            view.execute(dev.clone(), user, model.clone(), op.clone(), cx)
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
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.selected.as_ref() != Some(&d) {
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
        let previous = self.apps().iter().find(|p| p.id == op.id()).cloned();
        let job = cx.background_spawn(async move {
            let mut log = match profile.reserve() {
                Ok(log) => log,
                Err(e) => return Some(((None, format!("未执行操作，请刷新。{e}"), true), None)),
            };
            let result = bridge.execute_checked(&d, user, &model, &op, None, || profile.check());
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
            .map(|b| b.0.display().to_string())
            .unwrap_or_default();
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .centered()
                .width(px(570.))
                .title("本次会话记录")
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(path.clone()),
                )
                .child(
                    div()
                        .id("log-list")
                        .max_h(rems(20.))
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
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let info = cx.theme().info;
        let border = cx.theme().border;
        let mut side = v_flex()
            .w(rems(14.5))
            .flex_shrink_0()
            .h_full()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(border)
            .child(
                h_flex()
                    .px_5()
                    .h(rems(4.5))
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_9()
                            .rounded_lg()
                            .bg(info)
                            .text_color(cx.theme().info_foreground)
                            .child(Icon::new(IconName::SquareTerminal).large()),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child("DroidDesk"),
                    ),
            )
            .child(
                div().px_3().child(
                    Button::new("harmony")
                        .outline()
                        .w_full()
                        .label("HarmonyOS · HDC")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let owner = cx.weak_entity();
                            this.harmony =
                                Some(cx.new(|cx| harmony_ui::Harmony::new(owner, window, cx)));
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .px_5()
                    .py_2()
                    .text_xs()
                    .text_color(muted)
                    .child("Android · ADB"),
            );
        let mut devs = div()
            .id("devices")
            .max_h(rems(8.5))
            .overflow_y_scroll()
            .mx_3();
        if self.devices.is_empty() {
            devs = devs.child(div().px_2().py_2().text_sm().child(if self.busy {
                "检测中…"
            } else {
                "未连接设备"
            }));
        }
        for d in &self.devices {
            let selected = Some(d) == self.selected.as_ref();
            let name = if selected {
                self.data.as_ref().map_or(&d.model, |s| &s.model)
            } else {
                &d.model
            };
            let device = d.clone();
            devs = devs.child(
                Button::new(SharedString::from(format!("device-{}", d.serial)))
                    .ghost()
                    .w_full()
                    .h(rems(3.7))
                    .disabled(self.busy || d.state != "device")
                    .tooltip(d.serial.clone())
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().size_2().rounded_full().bg(
                                        if d.state == "device" {
                                            cx.theme().success
                                        } else {
                                            cx.theme().warning
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .when(selected, |el| {
                                        el.child(
                                            Icon::new(IconName::Check).small().text_color(info),
                                        )
                                    }),
                            )
                            .child(div().text_xs().truncate().text_color(muted).child(
                                if d.state == "device" {
                                    d.serial.clone()
                                } else {
                                    d.status().into()
                                },
                            )),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.refresh(Some(device.clone()), cx)),
                    ),
            );
        }
        side = side.child(devs);
        if let Some(s) = &self.data {
            side = side.child(
                div()
                    .px_5()
                    .pt_1()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(format!(
                        "{}   API {}   用户 {}",
                        s.brand.to_uppercase(),
                        s.api,
                        s.user
                    )),
            );
        }
        let mut filters = v_flex()
            .gap_1()
            .px_3()
            .mt_3()
            .pt_2()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(muted)
                    .child("应用库"),
            );
        for f in FILTERS {
            let count = if f == Filter::Review {
                self.changed_count()
            } else {
                self.apps().iter().filter(|p| f.matches(p)).count()
            };
            let chosen = self.filter == f;
            let fg = if chosen { info } else { cx.theme().foreground };
            filters = filters.child(
                Button::new(("filter", f as usize))
                    .when(f == Filter::Review, |b| {
                        b.tooltip("立即比对当前状态，不会重启设备或自动停用")
                    })
                    .disabled(self.busy)
                    .ghost()
                    .w_full()
                    .h_9()
                    .accessibility_label(f.label())
                    .aria_selected(chosen)
                    .when(chosen, |b| b.bg(info.opacity(0.11)))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .text_color(fg)
                            .child(Icon::new(f.icon()).small())
                            .child(div().flex_1().child(f.label()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if chosen { fg } else { muted })
                                    .child(count.to_string()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.navigate(f, w, cx))),
            );
        }
        side = side.child(filters).child(div().flex_1());
        if let Some((free, total)) = self.data.as_ref().and_then(|s| s.memory) {
            side = side.child(
                v_flex()
                    .mx_5()
                    .mb_4()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(IconName::MemoryStick).small())
                            .child("可用内存"),
                    )
                    .child(
                        div()
                            .h_1()
                            .w_full()
                            .rounded_full()
                            .bg(border)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(info)
                                    .w(relative(free as f32 / total as f32)),
                            ),
                    )
                    .child(format!(
                        "{:.2} / {:.2} GiB",
                        free as f64 / 1048576.,
                        total as f64 / 1048576.
                    )),
            );
        }
        side.child(
            h_flex()
                .border_t_1()
                .border_color(border)
                .p_2()
                .gap_1()
                .child(
                    Button::new("adb-path")
                        .small()
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .label("选择 ADB")
                        .disabled(self.busy)
                        .tooltip(
                            self.bridge
                                .as_ref()
                                .map(|b| b.0.display().to_string())
                                .unwrap_or_else(|| "选择 adb.exe".into()),
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.choose_file(false, w, cx))),
                )
                .child(
                    Button::new("log")
                        .ghost()
                        .small()
                        .icon(IconName::FileText)
                        .label("记录")
                        .on_click(cx.listener(|this, _, w, cx| this.log(w, cx))),
                ),
        )
    }
    fn row(&self, p: &Package, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let smart = self.filter == Filter::Smart;
        let hint = assess(p, &self.facts, self.scene);
        let risk_color = match hint.risk {
            Risk::Low => cx.theme().success,
            Risk::Optional => cx.theme().info,
            Risk::Medium => cx.theme().warning,
            Risk::High => cx.theme().danger,
            Risk::Unknown => muted,
        };
        let color = if p.off {
            muted
        } else if p.batch > 0 {
            cx.theme().warning
        } else if p.system {
            cx.theme().info
        } else {
            cx.theme().success
        };
        let background = cx.theme().muted;
        let kind = if p.system { "系统" } else { "第三方" };
        let id = p.id.clone();
        let id_copy = id.clone();
        let off = p.off;
        let mut buttons = h_flex().w(rems(11.5)).flex_shrink_0().justify_end().gap_1();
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
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, w, cx| this.confirm(act.clone(), w, cx))),
            );
            if !p.system && !smart {
                let act = Operation::Uninstall(id.clone());
                buttons = buttons.child(
                    Button::new(SharedString::from(format!("remove-{id}")))
                        .small()
                        .ghost()
                        .text_color(cx.theme().danger)
                        .label("卸载")
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.confirm(act.clone(), w, cx)),
                        ),
                );
            }
        } else {
            buttons = buttons.child(div().text_xs().text_color(muted).child(if smart {
                if hint.risk == Risk::Medium {
                    "谨慎保留"
                } else {
                    "建议保留"
                }
            } else {
                "系统保护"
            }));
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
        let symbol = if off {
            IconName::Pause
        } else if p.id.contains("read") {
            IconName::BookOpen
        } else if p.batch != 0 {
            IconName::Star
        } else if p.system {
            IconName::Cpu
        } else {
            IconName::User
        };
        h_flex()
            .id(SharedString::from(format!("row-{id}")))
            .w_full()
            .h(rems(if smart { 5.5 } else { 4.25 }))
            .px_5()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(move |s| s.bg(background))
            .when(self.checked.contains(&id), |r| {
                r.bg(cx.theme().info.opacity(0.075))
            })
            .child(self.row_check(p, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .pr_3()
                    .child(
                        h_flex()
                            .justify_center()
                            .size_9()
                            .flex_shrink_0()
                            .rounded_lg()
                            .bg(color.opacity(0.11))
                            .child(Icon::new(symbol).text_color(color)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(p.title().to_owned()),
                            )
                            .child(div().text_xs().text_color(muted).truncate().child(meta))
                            .when(smart, |el| {
                                el.child(div().text_xs().truncate().text_color(muted).child(
                                    format!(
                                        "{}  ·  {}",
                                        hint.activity,
                                        self.facts.detail(p).map_or(hint.reason, |d| d.purpose)
                                    ),
                                ))
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("copy-{id}")))
                            .disabled(self.busy)
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .tooltip(format!("复制包名  {id}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(id_copy.clone()));
                                this.status = format!("已复制 {id_copy}");
                                this.error = false;
                                cx.notify();
                            })),
                    ),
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
                    .when(p.batch > 0, |e| {
                        e.child(
                            div()
                                .text_xs()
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
impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(harmony) = &self.harmony {
            return harmony.clone().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let info = cx.theme().info;
        let progress = self
            .progress
            .as_ref()
            .map(|p| p.state())
            .filter(|s| s.stage != 0 || s.waiting);
        let title = h_flex()
            .px_5()
            .h(rems(4.5))
            .flex_shrink_0()
            .gap_2()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.filter.label()),
            )
            .child(div().flex_1())
            .child(
                Button::new("adb-history")
                    .outline()
                    .label("操作历史…")
                    .disabled(self.busy || self.profile.is_none())
                    .on_click(cx.listener(|this, _, w, cx| this.open_archive(false, w, cx))),
            )
            .child(
                Button::new("baseline")
                    .outline()
                    .icon(IconName::Undo)
                    .label("还原快照")
                    .disabled(
                        self.busy
                            || self.original.is_none()
                            || self.data.is_none()
                            || self.profile.is_none(),
                    )
                    .on_click(cx.listener(|this, _, w, cx| this.preview_original(w, cx))),
            )
            .child(
                Button::new("refresh")
                    .outline()
                    .icon(IconName::RefreshCw)
                    .label("刷新")
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(None, cx))),
            )
            .child(
                Button::new("install")
                    .with_variant(ButtonVariant::Info)
                    .icon(IconName::Plus)
                    .label("安装 APK")
                    .tooltip("选择文件，或将单个 APK 拖入窗口")
                    .disabled(self.busy || self.data.is_none() || self.profile.is_none())
                    .on_click(cx.listener(|this, _, w, cx| this.choose_file(true, w, cx))),
            );
        let search = h_flex()
            .px_5()
            .pb_4()
            .gap_3()
            .flex_shrink_0()
            .child(
                div().flex_1().child(
                    Input::new(&self.search)
                        .disabled(self.batch_running)
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("{} 项", self.indices.len())),
            );
        let columns = h_flex()
            .px_5()
            .h_9()
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .text_color(muted)
            .text_xs()
            .child(self.check_header(cx))
            .child(div().flex_1().child("应用 / 包名"))
            .child(div().w(rems(5.5)).child(if self.filter == Filter::Smart {
                "风险"
            } else {
                "类型"
            }))
            .child(div().w(rems(5.5)).child("状态"))
            .child(div().w(rems(11.5)).text_right().child("操作"));
        let body = if self.indices.is_empty() {
            let msg = if self.busy {
                "正在读取…"
            } else if self.filter == Filter::Review && self.profile.is_none() {
                &self.status
            } else if self.filter == Filter::Review && self.changed_count() == 0 {
                "没有发现需要重新停用的应用"
            } else if self.data.is_some() {
                "没有匹配的应用"
            } else {
                &self.status
            };
            v_flex()
                .flex_1()
                .px_6()
                .justify_center()
                .items_center()
                .gap_3()
                .text_color(muted)
                .child(Icon::new(IconName::Inbox).with_size(px(40.)))
                .child(msg.to_string())
                .into_any_element()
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
        let footer = h_flex()
            .flex_shrink_0()
            .h_10()
            .px_5()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .text_xs()
            .text_color(if self.error { cx.theme().danger } else { muted })
            .child(
                Icon::new(if self.error {
                    IconName::CircleAlert
                } else {
                    IconName::Info
                })
                .small(),
            )
            .child(div().flex_1().truncate().child(self.status.clone()))
            .child(
                Button::new("adb-results")
                    .outline()
                    .small()
                    .label("批量结果…")
                    .disabled(self.busy || self.profile.is_none())
                    .on_click(cx.listener(|this, _, w, cx| this.open_archive(true, w, cx))),
            )
            .when(self.data.is_some(), |s| {
                s.child(div().text_color(info).child("ADB 已连接"))
            });
        h_flex()
            .items_stretch()
            .on_drop(cx.listener(Self::drop_apk))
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
                    .when_some(progress, |v, s| v.child(self.progress_bar(s, cx)))
                    .when(self.filter == Filter::Smart, |v| {
                        v.child(self.smart_bar(cx))
                    })
                    .when(self.filter == Filter::Groups, |v| {
                        v.child(self.group_tabs(cx))
                    })
                    .when(self.filter == Filter::Review, |v| {
                        v.child(self.review_summary(cx))
                    })
                    .child(search)
                    .when(!progress.is_some_and(|s| s.waiting), |v| {
                        v.child(self.batch_bar(cx))
                    })
                    .child(columns)
                    .child(body)
                    .child(footer),
            )
            .into_any_element()
    }
}
fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_locale("zh-CN");
            Theme::update(cx, |t| t.font_family = "Microsoft YaHei UI".into());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1110.), px(760.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(950.), px(655.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("DroidDesk · Android 与 HarmonyOS 应用管理".into()),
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
