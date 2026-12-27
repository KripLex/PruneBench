//! Desired state is scoped to a specific device, model and Android user.
//! A scan never issues a package mutation. Missing packages are never reinstalled.
use crate::adb::{Action, Device, Outcome, Package, Snapshot, valid_package};
use std::{
    collections::BTreeSet,
    env, fs,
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
    boot_id: String,
    pub(crate) boot: Boot,
    expected: BTreeSet<String>,
}
impl Profile {
    pub(crate) fn open(device: &Device, snap: &Snapshot, boot: &str, check: bool) -> Outcome<Self> {
        let root = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("未找到本机应用数据目录")?)
            .join("DroidDesk")
            .join("profiles");
        Self::load_at(&root, device, snap, boot, check)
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
        let first = match fs::read_to_string(&state.path) {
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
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
    pub(crate) fn record(&mut self, op: &Action) -> Outcome<()> {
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
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path.with_extension("jsonl"))
            .map_err(|e| format!("操作记录写入失败。{e}"))?;
        let entry = serde_json::json!({
            "unix_time":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
            "operation":op.label(),"package":op.id()
        });
        writeln!(log, "{entry}").map_err(|e| format!("操作记录写入失败。{e}"))
    }
    pub(crate) fn keep(&mut self, ids: &[String]) -> Outcome<()> {
        let mut next = self.clone();
        for id in ids {
            next.expected.remove(id);
        }
        next.save()?;
        *self = next;
        Ok(())
    }
}

pub(crate) fn plan(
    apps: &[Package],
    visible: &[usize],
    checked: &BTreeSet<String>,
    mode: Mode,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    visible
        .iter()
        .filter_map(|&i| apps.get(i))
        .filter(|p| checked.contains(&p.id) && mode.applicable(p) && seen.insert(p.id.as_str()))
        .map(|p| p.id.clone())
        .collect()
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
}
pub(crate) struct Step {
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) message: String,
    pub(crate) verified: bool,
    pub(crate) halt: bool,
}
impl Run {
    pub(crate) fn step(&mut self, id: &str) -> Step {
        let Some(action) = self.mode.operation(id.into()) else {
            return Step {
                snapshot: None,
                message: "无设备操作".into(),
                verified: false,
                halt: true,
            };
        };
        let result = self
            .bridge
            .execute(&self.device, self.user, &self.model, &action);
        match result {
            Ok(snapshot) => {
                let save = self.profile.record(&action);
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
                let snapshot = self
                    .bridge
                    .devices()
                    .ok()
                    .filter(|list| list.contains(&self.device))
                    .and_then(|_| self.bridge.scan(&self.device).ok())
                    .filter(|s| s.user == self.user && s.model == self.model);
                Step {
                    halt: snapshot.is_none(),
                    snapshot,
                    message: format!("{id} 未完成。{e}"),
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
            .record(&Action::Enable(s.apps[0].id.clone()))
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
    fn profiles_are_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, mut s) = demo();
        let mut p = Profile::load_at(dir.path(), &d, &s, "a", false).unwrap();
        p.record(&Action::Disable("com.example.app".into()))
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
            assert_eq!(plan(&s.apps, &scope, &checked, Mode::Restore).len(), count);
        }
        s.apps[1].off = false;
        assert_eq!(plan(&s.apps, &visible, &checked, Mode::Restore).len(), 24);
        assert_eq!(
            plan(&s.apps, &[1, 1, 99], &checked, Mode::Disable),
            vec![s.apps[1].id.clone()]
        );
        assert!(Mode::Keep.operation("a".into()).is_none());
    }

    #[test]
    fn live_runner_against_isolated_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mock = root.join("test-batch.exe");
        assert!(
            std::process::Command::new("rustc")
                .args(["--edition=2024", "tests/support/adb_fixture.rs", "-o"])
                .arg(&mock)
                .status()
                .unwrap()
                .success()
        );
        fs::write(root.join("batch-demo"), "").unwrap();
        let bridge = crate::adb::Bridge(mock);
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
        };
        let keyboard = "com.baidu.input_huawei";
        let suggestion = "com.huawei.ohos.suggestion";
        let calendar = "com.huawei.calendar";
        fs::write(root.join("baidu-default"), "").unwrap();
        let skipped = run.step(keyboard);
        assert!(!skipped.verified && !skipped.halt);
        assert!(!root.join("ime-off").exists());
        fs::remove_file(root.join("baidu-default")).unwrap();
        fs::write(root.join(format!("refuse-{suggestion}")), "").unwrap();
        let results = [keyboard, suggestion, calendar].map(|p| run.step(p));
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
        assert!(run.step(keyboard).verified);
        run.mode = Mode::Restore;
        assert!(run.step(keyboard).verified);
        assert!(!root.join("ime-off").exists());
        run.user += 1;
        assert!(run.step(calendar).halt);
        assert!(root.join(format!("off-{calendar}")).exists());
        run.user -= 1;
        assert!(run.step(calendar).verified);
        assert_eq!(run.profile.count(), 0);
        assert_eq!(
            fs::read_to_string(run.profile.path.with_extension("jsonl"))
                .unwrap()
                .lines()
                .count(),
            5
        );
    }
}
