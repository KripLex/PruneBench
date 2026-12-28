//! Desired state is scoped to a specific device, model and Android user.
//! A scan never issues a package mutation. Missing packages are never reinstalled.
use crate::adb::{Action, Device, Outcome, Package, Snapshot, valid_package};
pub(crate) mod archive;
use archive::{Group, Record, Status};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Disable,
    Restore,
    Keep,
}
impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Disable => "停用",
            Self::Restore => "恢复",
            Self::Keep => "保留启用",
        }
    }
    pub(crate) fn applicable(self, p: &Package) -> bool {
        p.can_change() && valid_package(&p.id) && p.off == (self == Self::Restore)
    }
    pub(crate) fn operation(self, id: String) -> Option<Action> {
        match self {
            Self::Disable => Some(Action::Disable(id)),
            Self::Restore => Some(Action::Enable(id)),
            Self::Keep => None,
        }
    }
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Boot {
    #[default]
    Unknown,
    First,
    Same,
    Changed,
}
impl Boot {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Unknown => "启动标识不可用",
            Self::First => "已建立记录",
            Self::Same => "本次启动",
            Self::Changed => "检测到重启",
        }
    }
}
#[derive(Default, Debug, Clone)]
pub(crate) struct Profile {
    path: PathBuf,
    baseline: Option<(PathBuf, std::sync::Arc<[u8]>)>,
    boot_id: String,
    pub(crate) boot: Boot,
    expected: BTreeSet<String>,
}
impl Profile {
    pub(crate) fn open(device: &Device, snap: &Snapshot, boot: &str, check: bool) -> Outcome<Self> {
        let root = crate::app_paths::data_dir()
            .map_err(|err| err.to_string())?
            .join("profiles");
        let mut profile = Self::load_at(&root, device, snap, boot, check)?;
        let first = root
            .with_file_name("snapshots")
            .join(profile.path.file_name().unwrap())
            .with_extension("json");
        let bytes = crate::integrity::read(&first, crate::integrity::SNAPSHOT)
            .map_err(|e| format!("无法核实首次快照。{e}"))?;
        crate::integrity::check(&first, &bytes, false)?;
        profile.baseline = Some((first, bytes.into()));
        Ok(profile)
    }
    pub(crate) fn check(&self) -> Outcome<()> {
        let raw =
            crate::integrity::text(&self.path).map_err(|e| format!("无法核实设备档案。{e}"))?;
        let mut lines = raw.lines();
        if lines.next().and_then(|s| s.strip_prefix("DD1 ")) != Some(self.boot_id.as_str())
            || !lines.eq(self.expected.iter().map(String::as_str))
        {
            return Err("设备档案已变化，请刷新后重新确认。".into());
        }
        if let Some((path, original)) = &self.baseline {
            if crate::integrity::read(path, crate::integrity::SNAPSHOT)
                .as_deref()
                .ok()
                != Some(original.as_ref())
            {
                return Err("首次快照缺失或已变化，请核对后刷新。".into());
            }
            crate::integrity::check(path, original, false)?;
            let migration = path.with_added_extension("migration");
            if migration.try_exists().map_err(|e| e.to_string())?
                || crate::integrity::evidence(&migration)?
            {
                let bytes =
                    crate::integrity::read(&migration, 1024 * 1024).map_err(|e| e.to_string())?;
                crate::integrity::check(&migration, &bytes, false)?;
            }
        }
        Ok(())
    }
    pub(crate) fn reserve(&self) -> Outcome<fs::File> {
        self.check()?;
        let file = self.lock_log()?;
        self.check()?;
        Ok(file)
    }
    fn load_at(root: &Path, d: &Device, snap: &Snapshot, boot: &str, check: bool) -> Outcome<Self> {
        // Hex encoding keeps Wi-Fi endpoints and unusual device names out of file paths.
        let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
        let path = root.join(format!(
            "{}-{}-{}.txt",
            hex(&d.serial),
            hex(&snap.model),
            snap.user
        ));
        let mut state = Self {
            path,
            ..Default::default()
        };
        let first = match crate::integrity::text(&state.path) {
            Ok(raw) => {
                let mut lines = raw.lines();
                state.boot_id = lines
                    .next()
                    .and_then(|s| s.strip_prefix("DD1 "))
                    .ok_or("本地记录格式不正确")?
                    .into();
                for id in lines {
                    if !valid_package(id) {
                        return Err("本地记录包含无效包名".into());
                    }
                    state.expected.insert(id.into());
                }
                false
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if state
                    .history_path()
                    .try_exists()
                    .map_err(|e| e.to_string())?
                {
                    return Err("已有操作历史但设备档案缺失，请从备份恢复档案。".into());
                }
                true
            }
            Err(e) => return Err(format!("无法读取本地记录。{e}")),
        };
        state.boot = if boot.is_empty() {
            Boot::Unknown
        } else if first || state.boot_id.is_empty() {
            Boot::First
        } else if boot == state.boot_id {
            Boot::Same
        } else {
            Boot::Changed
        };
        let old = state.expected.len();
        // Do not adopt arbitrary disabled packages (including stock disabled system components).
        for app in &snap.apps {
            if app.batch > 0 && app.off {
                state.expected.insert(app.id.clone());
            }
        }
        let update_boot =
            !boot.is_empty() && (check || state.boot_id.is_empty()) && state.boot_id != boot;
        if update_boot {
            state.boot_id = boot.into();
        }
        if first || update_boot || old != state.expected.len() {
            state.save()?;
        }
        Ok(state)
    }
    fn save(&self) -> Outcome<()> {
        let parent = self.path.parent().ok_or("本地记录路径无效")?;
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(parent)?;
            let mut f = tempfile::NamedTempFile::new_in(parent)?;
            writeln!(f, "DD1 {}", self.boot_id)?;
            for id in &self.expected {
                writeln!(f, "{id}")?;
            }
            f.flush()?;
            f.persist(&self.path)?;
            Ok(())
        };
        write().map_err(|e| format!("无法保存本地记录。{e}"))
    }
    pub(crate) fn count(&self) -> usize {
        self.expected.len()
    }
    pub(crate) fn tracks(&self, id: &str) -> bool {
        self.expected.contains(id)
    }
    pub(crate) fn changed(&self, p: &Package) -> bool {
        self.tracks(&p.id) && !p.off
    }
    pub(crate) fn missing(&self, apps: &[Package]) -> usize {
        self.expected
            .iter()
            .filter(|id| !apps.iter().any(|p| p.id == **id))
            .count()
    }
    pub(crate) fn record(
        &mut self,
        log: &mut fs::File,
        op: &Action,
        group: Option<&Group>,
        app: Option<&Package>,
    ) -> Outcome<()> {
        let history =
            Self::append_locked(log, &[Record::new(op, group, Status::Verified, "", app)]);
        self.check()?;
        match op {
            Action::Disable(id) => {
                if self.expected.insert(id.clone()) {
                    self.save()?;
                }
            }
            Action::Enable(id) | Action::Uninstall(id) => {
                if self.expected.remove(id) {
                    self.save()?;
                }
            }
            Action::Install(..) => {}
        }
        history
    }
    pub(crate) fn keep(&mut self, ids: &[String]) -> Outcome<()> {
        let _guard = self.reserve()?;
        let mut next = self.clone();
        for id in ids {
            next.expected.remove(id);
        }
        next.save()?;
        *self = next;
        Ok(())
    }
}

/// 'scope' is ordered before applying the search term. A filtered-out selection
/// still belongs to the plan, but a package on another page never does.
pub(crate) fn preflight<'a>(
    apps: &'a [Package],
    scope: &[usize],
    checked: &BTreeSet<String>,
    mode: Mode,
) -> (Vec<String>, Vec<&'a Package>) {
    let mut seen = BTreeSet::new();
    let mut ready = Vec::new();
    let mut unknown = Vec::new();
    for p in scope.iter().filter_map(|&i| apps.get(i)) {
        if checked.contains(&p.id) && mode.applicable(p) && seen.insert(p.id.as_str()) {
            if mode == Mode::Keep || p.version_known() {
                ready.push(p.id.clone());
            } else {
                unknown.push(p);
            }
        }
    }
    (ready, unknown)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Approval {
    device: Device,
    user: u32,
    model: String,
    pub apps: Vec<Package>,
}
impl Approval {
    pub fn capture(device: &Device, snapshot: &Snapshot, ids: &[String]) -> Option<Self> {
        let apps = ids
            .iter()
            .map(|id| snapshot.apps.iter().find(|p| p.id == *id).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            device: device.clone(),
            user: snapshot.user,
            model: snapshot.model.clone(),
            apps,
        })
    }
}

/// Serial execution keeps one target pinned. A failed operation is not retried.
/// Losing the target stops all remaining writes, but a single vendor rejection does not.
pub(crate) struct Run {
    pub(crate) bridge: crate::adb::Bridge,
    pub(crate) device: Device,
    pub(crate) model: String,
    pub(crate) user: u32,
    pub(crate) profile: Profile,
    pub(crate) mode: Mode,
    pub(crate) group: Group,
}
pub(crate) struct Step {
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) message: String,
    pub(crate) verified: bool,
    pub(crate) halt: bool,
}
impl Run {
    pub(crate) fn step(&mut self, approved: &Package) -> Step {
        let id = approved.id.as_str();
        let mut log = match self.profile.reserve() {
            Ok(log) => log,
            Err(e) => {
                return Step {
                    snapshot: None,
                    message: format!("{id} 未执行。{e}"),
                    verified: false,
                    halt: true,
                };
            }
        };
        let Some(action) = self.mode.operation(id.into()) else {
            return Step {
                snapshot: None,
                message: "无设备操作".into(),
                verified: false,
                halt: true,
            };
        };
        let result = self.bridge.execute_checked(
            &self.device,
            self.user,
            &self.model,
            &action,
            Some(approved),
            || self.profile.check(),
        );
        match result {
            Ok(snapshot) => {
                let save = self.profile.record(
                    &mut log,
                    &action,
                    Some(&self.group),
                    snapshot.apps.iter().find(|p| p.id == id),
                );
                let message = match &save {
                    Ok(()) => format!("已{} {id}", self.mode.label()),
                    Err(e) => format!("已{} {id}，{e}", self.mode.label()),
                };
                Step {
                    snapshot: Some(snapshot),
                    message,
                    verified: true,
                    halt: save.is_err(),
                }
            }
            Err(e) => {
                if self.bridge.1.state().cancelled {
                    return Step {
                        snapshot: None,
                        message: "已取消等待".into(),
                        verified: false,
                        halt: true,
                    };
                }
                let snapshot = self
                    .bridge
                    .devices()
                    .ok()
                    .filter(|list| list.contains(&self.device))
                    .and_then(|_| self.bridge.scan(&self.device).ok())
                    .filter(|s| s.user == self.user && s.model == self.model);
                let app = snapshot
                    .as_ref()
                    .and_then(|s| s.apps.iter().find(|p| p.id == id));
                // Only a confirmed refusal on the unchanged package can advance the queue.
                let rejected = e.starts_with("Failure [")
                    || matches!(
                        e.as_str(),
                        "请先在设备上切换默认输入法或桌面。"
                            | "受保护的朗读、辅助功能或语音服务。"
                            | "无法核实备用输入法，已跳过百度输入法。"
                    );
                let status = if rejected && app == Some(approved) && self.mode.applicable(approved)
                {
                    Status::Failed
                } else {
                    Status::Unverified
                };
                let halt = status == Status::Unverified;
                let save = Profile::append_locked(
                    &mut log,
                    &[Record::new(&action, Some(&self.group), status, &e, app)],
                );
                Step {
                    halt: halt || save.is_err(),
                    snapshot,
                    message: format!("{id} 未完成。{e} {}", save.err().unwrap_or_default()),
                    verified: false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    fn demo() -> (Device, Snapshot) {
        let dev = Device {
            serial: "usb:01".into(),
            model: "Demo".into(),
            state: "device".into(),
        };
        let mut snap = Snapshot {
            model: "Test Pad".into(),
            ..Default::default()
        };
        for &(id, name, batch) in catalog::GROUPS {
            snap.apps.push(Package {
                id: id.into(),
                name,
                batch,
                system: true,
                off: true,
                version: "1".into(),
                allowed: true,
            })
        }
        snap.apps.push(Package {
            id: "android".into(),
            name: "",
            batch: 0,
            system: true,
            off: true,
            version: "".into(),
            allowed: false,
        });
        (dev, snap)
    }
    #[test]
    fn matches_only_expected_across_reboots() {
        let dir = tempfile::tempdir().unwrap();
        let (d, mut s) = demo();
        let mut profile = Profile::load_at(dir.path(), &d, &s, "boot1", false).unwrap();
        assert_eq!(profile.count(), 25);
        assert!(!profile.tracks("android"));
        s.apps[0].off = false;
        profile
            .record(
                &mut profile.reserve().unwrap(),
                &Action::Enable(s.apps[0].id.clone()),
                None,
                None,
            )
            .unwrap();
        s.apps[22].off = false;
        let profile = Profile::load_at(dir.path(), &d, &s, "boot2", false).unwrap();
        assert_eq!(profile.boot, Boot::Changed);
        let mut profile = Profile::load_at(dir.path(), &d, &s, "boot2", true).unwrap();
        assert_eq!(profile.boot, Boot::Changed);
        assert_eq!(s.apps.iter().filter(|p| profile.changed(p)).count(), 1);
        assert!(profile.changed(&s.apps[22]));
        profile.keep(&[s.apps[22].id.clone()]).unwrap();
        let profile = Profile::load_at(dir.path(), &d, &s, "boot2", true).unwrap();
        assert_eq!(profile.boot, Boot::Same);
        assert_eq!(profile.count(), 23);
        assert!(!profile.changed(&s.apps[22]));
        s.apps.remove(2);
        assert_eq!(profile.missing(&s.apps), 1);
    }
    #[test]
    fn profile_reservation_requires_intact_files_and_exclusive_history() {
        let dir = tempfile::tempdir().unwrap();
        let (d, s) = demo();
        let load = || Profile::load_at(dir.path(), &d, &s, "a", false);
        let mut p = load().unwrap();
        let baseline = dir.path().join("first.json");
        fs::write(&baseline, b"initial").unwrap();
        crate::integrity::check(&baseline, b"initial", true).unwrap();
        p.baseline = Some((baseline.clone(), std::sync::Arc::from(&b"initial"[..])));
        let locked = p.reserve().unwrap();
        assert!(p.reserve().is_err());
        drop(locked);
        fs::write(&baseline, b"changed").unwrap();
        assert!(p.reserve().is_err());
        fs::remove_file(&baseline).unwrap();
        assert!(p.reserve().is_err());
        fs::write(&baseline, b"initial").unwrap();
        fs::write(&p.path, b"broken").unwrap();
        assert!(load().is_err() && p.reserve().is_err());
        fs::remove_file(&p.path).unwrap();
        assert!(load().is_err() && p.reserve().is_err());
    }
    #[test]
    fn profiles_are_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, mut s) = demo();
        let mut p = Profile::load_at(dir.path(), &d, &s, "a", false).unwrap();
        p.record(
            &mut p.reserve().unwrap(),
            &Action::Disable("com.example.app".into()),
            None,
            None,
        )
        .unwrap();
        assert!(
            Profile::load_at(dir.path(), &d, &s, "a", true)
                .unwrap()
                .tracks("com.example.app")
        );
        s.user = 10;
        assert!(
            !Profile::load_at(dir.path(), &d, &s, "a", true)
                .unwrap()
                .tracks("com.example.app")
        );
        s.user = 0;
        d.serial = "usb:02".into();
        assert!(
            !Profile::load_at(dir.path(), &d, &s, "a", true)
                .unwrap()
                .tracks("com.example.app")
        );
    }
    #[test]
    fn plan_is_scoped_and_never_uninstalls() {
        let (_, mut s) = demo();
        let checked = s.apps.iter().map(|p| p.id.clone()).collect();
        let visible = (0..s.apps.len()).collect::<Vec<_>>();
        for (batch, count) in [(1, 6), (2, 10), (3, 6), (4, 3)] {
            let scope = visible
                .iter()
                .copied()
                .filter(|&i| s.apps[i].batch == batch)
                .collect::<Vec<_>>();
            assert_eq!(
                preflight(&s.apps, &scope, &checked, Mode::Restore).0.len(),
                count
            );
        }
        s.apps[1].off = false;
        assert_eq!(
            preflight(&s.apps, &visible, &checked, Mode::Restore)
                .0
                .len(),
            24
        );
        assert_eq!(
            preflight(&s.apps, &[1, 1, 99], &checked, Mode::Disable).0,
            vec![s.apps[1].id.clone()]
        );
        s.apps[0].version.clear();
        s.apps[1].version = "unknown".into();
        let (ready, unknown) = preflight(&s.apps, &visible, &checked, Mode::Restore);
        assert_eq!(ready.len(), 23);
        assert_eq!(unknown, [&s.apps[0]]);
        assert!(
            preflight(&s.apps, &[1], &checked, Mode::Disable)
                .0
                .is_empty()
        );
        assert_eq!(preflight(&s.apps, &[1], &checked, Mode::Keep).0.len(), 1);
        assert!(Mode::Keep.operation("a".into()).is_none());
    }

    #[test]
    fn live_runner_against_isolated_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mock = root.join("adb.exe");
        assert!(
            std::process::Command::new("rustc")
                .args(["--edition=2024", "tests/support/adb_fixture.rs", "-o"])
                .arg(&mock)
                .status()
                .unwrap()
                .success()
        );
        fs::write(root.join("batch-demo"), "").unwrap();
        let bridge =
            crate::adb::Bridge::new(crate::tool::Tool::fixture(crate::tool::Kind::Adb, mock));
        let device = bridge.devices().unwrap().remove(0);
        bridge.ensure_ready(&device).unwrap();
        let snap = bridge.scan(&device).unwrap();
        let profile =
            Profile::load_at(root, &device, &snap, &bridge.boot_id(&device), false).unwrap();
        assert_eq!(profile.count(), 0);
        let mut run = Run {
            bridge,
            device,
            user: snap.user,
            model: snap.model,
            profile,
            mode: Mode::Disable,
            group: Group::new("测试"),
        };
        let keyboard = "com.baidu.input_huawei";
        let suggestion = "com.huawei.ohos.suggestion";
        let calendar = "com.huawei.calendar";
        fs::write(root.join("baidu-default"), "").unwrap();
        let app = |id: &str, off: bool| {
            let mut p = snap.apps.iter().find(|p| p.id == id).unwrap().clone();
            p.off = off;
            p
        };
        let skipped = run.step(&app(keyboard, false));
        assert!(!skipped.verified && !skipped.halt);
        assert!(!root.join("ime-off").exists());
        fs::remove_file(root.join("baidu-default")).unwrap();
        fs::write(root.join(format!("refuse-{suggestion}")), "").unwrap();
        let results = [keyboard, suggestion, calendar].map(|p| run.step(&app(p, false)));
        assert_eq!(results.each_ref().map(|s| s.verified), [true, false, true]);
        assert!(results.iter().all(|s| !s.halt));
        assert_eq!(run.profile.count(), 2);
        assert!(root.join("ime-off").exists());
        fs::remove_file(root.join(format!("off-{keyboard}"))).unwrap();
        fs::write(root.join("rebooted"), "").unwrap();
        let snap = run.bridge.scan(&run.device).unwrap();
        run.profile = Profile::load_at(
            root,
            &run.device,
            &snap,
            &run.bridge.boot_id(&run.device),
            true,
        )
        .unwrap();
        assert_eq!(run.profile.boot, Boot::Changed);
        assert_eq!(
            snap.apps
                .iter()
                .filter(|p| run.profile.changed(p))
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            [keyboard]
        );
        assert!(run.step(&app(keyboard, false)).verified);
        run.mode = Mode::Restore;
        assert!(run.step(&app(keyboard, true)).verified);
        assert!(!root.join("ime-off").exists());
        run.user += 1;
        assert!(run.step(&app(calendar, true)).halt);
        assert!(root.join(format!("off-{calendar}")).exists());
        run.user -= 1;
        assert!(run.step(&app(calendar, true)).verified);
        assert_eq!(run.profile.count(), 0);
        let archive = run.profile.archive().unwrap();
        assert_eq!(archive.records.len(), 8);
        assert_eq!(archive.batches.len(), 1);
        assert_eq!(
            archive
                .records
                .iter()
                .filter(|r| r.status == Status::Verified)
                .count(),
            5
        );
        assert_eq!(
            archive
                .records
                .iter()
                .filter(|r| r.status == Status::Failed)
                .count(),
            2
        );
        assert_eq!(
            archive
                .records
                .iter()
                .filter(|r| r.status == Status::Unverified)
                .count(),
            1
        );
        run.mode = Mode::Disable;
        let approved = app(calendar, false);
        let lock = run.profile.reserve().unwrap();
        assert!(run.step(&approved).halt);
        drop(lock);
        let changed = root.join(format!("updated-{calendar}"));
        fs::write(&changed, "").unwrap();
        let step = run.step(&approved);
        assert!(step.halt && !step.verified && step.message.contains("版本"));
        fs::remove_file(changed).unwrap();
        let lost = root.join(format!("lost-{calendar}"));
        fs::write(&lost, "").unwrap();
        let step = run.step(&approved);
        assert!(step.halt && !step.verified);
        assert!(!root.join(format!("off-{calendar}")).exists());
        let report = run.profile.archive().unwrap();
        assert!(
            report
                .records
                .iter()
                .take(2)
                .all(|r| r.status == Status::Unverified)
        );
        assert_eq!(run.profile.count(), 0);
    }
}
