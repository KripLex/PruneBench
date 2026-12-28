//! Per-device HDC baseline and append-only operation history. No package payloads.
use super::{Action, Bundle, Hdc, Outcome, StepError, Target, valid};
use serde::{Deserialize, Serialize};
mod batches;
mod review;
pub(crate) use batches::Position;
pub(crate) use review::Review;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

fn now() -> String {
    jiff::Zoned::now()
        .strftime("%Y-%m-%d %H:%M:%S %:z")
        .to_string()
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Saved {
    label: String,
    version: u64,
    enabled: bool,
    system: bool,
    preinstalled: bool,
    removable: bool,
    kind: u32,
    user_allowed: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Baseline {
    schema: u32,
    target: Target,
    created: String,
    software: Option<String>,
    apps: BTreeMap<String, Saved>,
}

#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
    first: Arc<Baseline>,
    position: Option<Position>,
}

#[derive(Serialize, Deserialize, Debug)]
pub(crate) struct Record {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<Position>,
    pub time: String,
    pub operation: String,
    pub package: String,
    pub label: String,
    pub version: Option<u64>,
    pub status: String,
    pub detail: String,
}

#[derive(Default)]
pub(crate) struct History {
    pub records: Vec<Record>,
    pub damaged: Vec<usize>,
}

pub(crate) struct Preview {
    pub restore: Vec<Bundle>,
    pub skipped: Vec<(String, String, &'static str)>,
    pub added: Vec<(String, String)>,
    pub changes: Vec<ChangedApp>,
}

pub(crate) struct ChangedApp {
    pub label: String,
    pub package: String,
    pub fields: Vec<FieldChange>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FieldChange {
    Version(u64, u64),
    Enabled(bool, bool),
    System(bool, bool),
    Preinstalled(bool, bool),
    Kind(u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Single,
    Batch,
    Rollback,
    Recheck,
}

pub(crate) struct Execution {
    pub result: Result<(String, Option<Bundle>), StepError>,
    pub log_error: Option<String>,
}

impl Baseline {
    fn capture(t: &Target, apps: &[Bundle], software: Option<String>) -> Outcome<Self> {
        let mut saved = BTreeMap::new();
        for app in apps {
            let f = app
                .flags
                .as_ref()
                .ok_or("缺少应用属性，无法建立首次快照。")?;
            if !valid(&app.id) || saved.contains_key(&app.id) {
                return Err("清单内存在异常包名。".into());
            }
            saved.insert(
                app.id.clone(),
                Saved {
                    label: app.label.clone(),
                    version: f.version,
                    enabled: f.enabled,
                    system: f.system,
                    preinstalled: f.preinstalled,
                    removable: f.removable,
                    kind: f.kind,
                    user_allowed: f.user_allowed,
                },
            );
        }
        if saved.is_empty() {
            return Err("应用清单为空，无法建立首次快照。".into());
        }
        Ok(Self {
            schema: 1,
            target: t.clone(),
            created: now(),
            software,
            apps: saved,
        })
    }
    fn diff(&self, apps: &[Bundle], available: &[Bundle]) -> Preview {
        let present: BTreeMap<_, _> = apps.iter().map(|a| (a.id.as_str(), a)).collect();
        let mut delta = Preview {
            restore: vec![],
            skipped: vec![],
            added: vec![],
            changes: vec![],
        };
        for (id, saved) in &self.apps {
            if let Some(app) = present.get(id.as_str()) {
                if let Some(f) = &app.flags {
                    let mut reasons = vec![];
                    if f.version != saved.version {
                        reasons.push(FieldChange::Version(saved.version, f.version))
                    }
                    if f.enabled != saved.enabled {
                        reasons.push(FieldChange::Enabled(saved.enabled, f.enabled))
                    }
                    if f.kind != saved.kind {
                        reasons.push(FieldChange::Kind(saved.kind, f.kind))
                    }
                    if f.preinstalled != saved.preinstalled {
                        reasons.push(FieldChange::Preinstalled(
                            saved.preinstalled,
                            f.preinstalled,
                        ))
                    }
                    if f.system != saved.system {
                        reasons.push(FieldChange::System(saved.system, f.system))
                    }
                    if !reasons.is_empty() {
                        delta.changes.push(ChangedApp {
                            label: app.label.clone(),
                            package: id.clone(),
                            fields: reasons,
                        })
                    }
                }
                continue;
            }
            let reason = if !saved.preinstalled {
                "非预装应用"
            } else if !saved.enabled {
                "快照时未启用"
            } else if saved.kind != 0 {
                "非普通应用"
            } else if let Some(app) = available.iter().find(|b| b.id == *id && b.flags.is_none()) {
                delta.restore.push(app.clone());
                continue;
            } else {
                "系统未提供恢复"
            };
            delta
                .skipped
                .push((saved.label.clone(), id.clone(), reason));
        }
        for app in apps {
            if !self.apps.contains_key(&app.id) {
                delta.added.push((app.label.clone(), app.id.clone()))
            }
        }
        delta
    }
}

impl Store {
    fn directory(root: &Path, t: &Target) -> PathBuf {
        let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
        root.join(format!(
            "{}-{}-{}",
            hex(&t.archive().serial),
            hex(&t.model),
            t.user
        ))
    }
    fn read(path: &Path, t: &Target, enroll: bool) -> Outcome<Baseline> {
        let bytes = crate::integrity::read(path, crate::integrity::SNAPSHOT)
            .map_err(|e| format!("首次快照读取失败。{e}"))?;
        let first: Baseline =
            serde_json::from_slice(&bytes).map_err(|e| format!("首次快照损坏，已保留原件。{e}"))?;
        if first.schema != 1
            || first.target != t.archive()
            || first.apps.is_empty()
            || first.created.is_empty()
            || first.apps.keys().any(|id| !valid(id))
        {
            return Err("首次快照格式异常或与当前设备、用户不符。".into());
        }
        crate::integrity::check(path, &bytes, enroll)?;
        Ok(first)
    }
    pub(super) fn load_at(
        root: &Path,
        t: &Target,
        apps: &[Bundle],
        complete: bool,
        software: Option<String>,
    ) -> Outcome<Self> {
        if t.serial.is_empty() || t.model.is_empty() || t.user == 0 {
            return Err("无法识别设备或用户。".into());
        }
        let dir = Self::directory(root, t);
        let path = dir.join("first.json");
        if !path.try_exists().map_err(|e| e.to_string())? {
            if !complete {
                return Err("首次连接需要完整扫描，未保存不完整的快照。请刷新后再操作。".into());
            }
            if dir.join("history.jsonl").is_file() || crate::integrity::evidence(&path)? {
                return Err("存在操作历史但首次快照缺失，请从本机备份恢复 first.json。".into());
            }
            let baseline = Baseline::capture(&t.archive(), apps, software)?;
            let write = || -> std::io::Result<()> {
                fs::create_dir_all(&dir)?;
                let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
                serde_json::to_writer_pretty(&mut temp, &baseline)?;
                temp.as_file().sync_all()?;
                match temp.persist_noclobber(&path) {
                    Ok(_) => Ok(()),
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(e) => Err(e.error),
                }
            };
            write().map_err(|e| format!("无法保存首次快照。{e}"))?;
        }
        Ok(Self {
            position: None,
            first: Arc::new(Self::read(&path, t, true)?),
            dir,
        })
    }
    pub fn open(h: &Hdc, t: &Target, apps: &[Bundle], complete: bool) -> Outcome<Self> {
        let root = crate::app_paths::data_dir()
            .map_err(|err| err.to_string())?
            .join("hdc");
        let software = if complete && !Self::directory(&root, t).join("first.json").is_file() {
            h.shell(&t.serial, "param get const.product.software.version")
                .ok()
                .filter(|s| !s.is_empty() && !s.contains("fail!"))
        } else {
            None
        };
        Self::load_at(&root, t, apps, complete, software)
    }
    pub fn created(&self) -> &str {
        &self.first.created
    }
    pub fn count(&self) -> usize {
        self.first.apps.len()
    }
    pub fn folder(&self) -> &Path {
        &self.dir
    }
    pub fn summary(&self) -> String {
        format!(
            "{} · {} 个包 · {} 个预装 · {}",
            self.created(),
            self.count(),
            self.first.apps.values().filter(|b| b.preinstalled).count(),
            self.first
                .software
                .as_deref()
                .unwrap_or(&self.first.target.model)
        )
    }
    pub fn matches(&self, t: &Target) -> bool {
        self.first.target == t.archive()
    }
    pub fn check(&self, t: &Target) -> Outcome<()> {
        if !self.matches(t) || Self::read(&self.dir.join("first.json"), t, false)? != *self.first {
            return Err("首次快照已变化或设备不符，请重新连接并核对。".into());
        }
        Ok(())
    }
    pub fn observed_changes(&self, apps: &[Bundle]) -> Option<Preview> {
        apps.iter()
            .all(|b| b.flags.is_some())
            .then(|| self.first.diff(apps, &[]))
    }
    pub fn preview(&self, h: &Hdc, t: &Target, apps: &[Bundle]) -> Result<Preview, StepError> {
        self.check(t)?;
        if apps.iter().any(|b| b.flags.is_none()) {
            return Err("需要完整扫描后才能比对快照。".into());
        }
        let ids: BTreeSet<_> = apps.iter().map(|b| b.id.clone()).collect();
        let candidates = self
            .first
            .apps
            .iter()
            .any(|(id, b)| !ids.contains(id) && b.preinstalled && b.enabled && b.kind == 0);
        let available = if candidates {
            h.recoverable(t)?
        } else {
            vec![]
        };
        if h.verify(t)? != ids {
            return Err("比对时设备清单已变化，请重新比对。".into());
        }
        Ok(self.first.diff(apps, &available))
    }
    pub fn history(&self) -> Outcome<History> {
        let file = match fs::File::open(self.dir.join("history.jsonl")) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(History::default()),
            Err(e) => return Err(format!("历史读取失败。{e}")),
        };
        Self::read_records(&file)
    }
    fn read_records(file: &fs::File) -> Outcome<History> {
        if file.metadata().map_err(|e| e.to_string())?.len() > crate::integrity::HISTORY {
            return Err("操作历史超过 64 MiB，请先备份归档。".into());
        }
        let mut history = History::default();
        // Split bytes first: a torn UTF-8 character must not hide later records.
        for (i, line) in BufReader::new(file.take(crate::integrity::HISTORY + 1))
            .split(b'\n')
            .enumerate()
        {
            let line = line.map_err(|e| format!("历史读取失败。{e}"))?;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Record>(&line) {
                Ok(r)
                    if valid(&r.package)
                        && !r.time.trim().is_empty()
                        && r.batch.as_ref().is_none_or(Position::valid)
                        && (matches!(r.status.as_str(), "已核实" | "未成功" | "未核实")
                            || (r.status == "未执行" && r.batch.is_some()))
                        && matches!(
                            r.operation.as_str(),
                            "卸载"
                                | "批量卸载"
                                | "重新卸载"
                                | "恢复"
                                | "批量恢复"
                                | "快照还原"
                                | "安装 HAP"
                                | "保留应用"
                        ) =>
                {
                    history.records.push(r)
                }
                _ => history.damaged.push(i + 1),
            }
        }
        Ok(history)
    }
    fn begin(&self, t: &Target, op: &Action, source: Source) -> Outcome<(fs::File, Record)> {
        self.check(t)?;
        let (kind, package, label, version) = match op {
            Action::Remove(b) => (
                "卸载",
                b.id.clone(),
                b.label.clone(),
                b.flags.as_ref().map(|f| f.version),
            ),
            Action::Restore(b) => ("恢复", b.id.clone(), b.label.clone(), None),
            Action::Install(h) => ("安装 HAP", h.id.clone(), h.id.clone(), Some(h.version)),
        };
        let operation = match source {
            Source::Single => kind.to_string(),
            Source::Batch => format!("批量{kind}"),
            Source::Recheck => {
                if !matches!(op, Action::Remove(app) if app.allowed()) {
                    return Err("仅可重新卸载允许移除的预装应用。".into());
                }
                "重新卸载".into()
            }
            Source::Rollback => {
                if !matches!(op, Action::Restore(_))
                    || !self
                        .first
                        .apps
                        .get(&package)
                        .is_some_and(|a| a.preinstalled && a.enabled && a.kind == 0)
                {
                    return Err("此包不在快照还原范围内。".into());
                }
                "快照还原".into()
            }
        };
        let log = self.lock_history()?;
        if source == Source::Recheck {
            Self::ensure_tracked(&log, &package)?;
        }
        Ok((
            log,
            Record {
                batch: self.position.clone(),
                time: now(),
                operation,
                package,
                label,
                version,
                status: String::new(),
                detail: String::new(),
            },
        ))
    }
    pub fn execute(&self, h: &Hdc, t: &Target, op: &Action, source: Source) -> Execution {
        let (mut log, mut record) = match self.begin(t, op, source) {
            Ok(v) => v,
            Err(reason) => {
                return Execution {
                    log_error: self
                        .position
                        .as_ref()
                        .map(|_| format!("未能写入批次记录。{reason}")),
                    result: Err(StepError::Halt(reason)),
                };
            }
        };
        let mut result = h.execute(t, op);
        let (status, detail) = match &mut result {
            Ok((message, installed)) => {
                if let Some(flags) = installed.as_ref().and_then(|a| a.flags.as_ref()) {
                    record.version = Some(flags.version);
                    if source == Source::Rollback {
                        let first = self.first.apps[&record.package].version;
                        if flags.version == first {
                            message.push_str("与首次快照版本一致。")
                        } else {
                            message.push_str(&format!("首次快照版本代码为 {first}，未回退版本。"))
                        }
                    }
                }
                ("已核实", message.clone())
            }
            // No restore was submitted. Release the file lock while waiting and
            // revalidate the baseline on resume, without logging a failed attempt.
            Err(StepError::Locked) => {
                return Execution {
                    result,
                    log_error: None,
                };
            }
            Err(StepError::Rejected(s)) => ("未成功", s.clone()),
            Err(StepError::Halt(s)) => ("未核实", s.clone()),
        };
        record.status = status.into();
        record.detail = detail;
        let log_error = Self::append(&mut log, &record)
            .err()
            .map(|e| format!("历史写入失败，请核实设备状态。{e}"));
        Execution { result, log_error }
    }
    fn lock_history(&self) -> Outcome<fs::File> {
        let log = fs::OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(self.dir.join("history.jsonl"))
            .map_err(|e| format!("无法写入操作历史，未执行。{e}"))?;
        log.try_lock()
            .map_err(|_| "历史文件正被占用，未执行操作。")?;
        Ok(log)
    }
    fn append(log: &mut fs::File, record: &Record) -> std::io::Result<()> {
        Self::append_all(log, std::slice::from_ref(record))
    }
    fn append_all(log: &mut fs::File, records: &[Record]) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        if log.metadata()?.len() > 0 {
            log.seek(SeekFrom::End(-1))?;
            let mut tail = [0];
            log.read_exact(&mut tail)?;
            if tail[0] != b'\n' {
                bytes.push(b'\n');
            }
        }
        for record in records {
            serde_json::to_writer(&mut bytes, record)?;
            bytes.push(b'\n');
        }
        log.write_all(&bytes)?;
        log.sync_data()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdc::Flags;

    pub(super) fn device() -> Target {
        Target {
            serial: "USB".into(),
            settings_install: None,
            model: "Phone".into(),
            user: 100,
        }
    }
    pub(super) fn app(id: &str) -> Bundle {
        Bundle {
            id: format!("com.example.{id}"),
            label: id.into(),
            flags: Some(Flags {
                preinstalled: true,
                system: true,
                removable: true,
                enabled: true,
                kind: 0,
                version: 7,
                user_allowed: Some(true),
                dependencies: BTreeSet::new(),
            }),
        }
    }
    fn missing(id: &str) -> Bundle {
        Bundle {
            flags: None,
            ..app(id)
        }
    }
    #[test]
    fn first_requires_complete_scan_and_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let t = device();
        let open = |apps: &[Bundle], complete| Store::load_at(dir.path(), &t, apps, complete, None);
        assert!(open(&[app("a")], false).is_err());
        assert!(open(&[missing("a")], true).is_err());
        assert!(open(&[], true).is_err());
        assert!(open(&[app("a"), app("a")], true).is_err());
        let s = open(&[app("a")], true).unwrap();
        assert_eq!(s.first, open(&[app("b")], true).unwrap().first);
        assert_eq!(s.first, open(&[], false).unwrap().first);
        assert!(s.history().unwrap().records.is_empty());
        for other in [
            Target {
                serial: "usb".into(),
                ..t.clone()
            },
            Target {
                model: "Other".into(),
                ..t.clone()
            },
            Target {
                user: 101,
                ..t.clone()
            },
        ] {
            let isolated = Store::load_at(dir.path(), &other, &[app("b")], true, None).unwrap();
            assert_ne!(isolated.folder(), s.folder());
            assert!(s.check(&other).is_err());
        }
        let file = s.folder().join("first.json");
        let mut valid = serde_json::from_slice::<Baseline>(&fs::read(&file).unwrap()).unwrap();
        valid.created = "changed".into();
        fs::write(&file, serde_json::to_vec(&valid).unwrap()).unwrap();
        assert!(open(&[app("b")], true).is_err());
        fs::write(&file, "invalid").unwrap();
        assert!(open(&[app("b")], true).is_err());
        assert!(s.check(&t).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "invalid");
        fs::write(s.folder().join("history.jsonl"), "{}\n").unwrap();
        fs::remove_file(file).unwrap();
        assert!(open(&[app("b")], true).is_err());
    }

    #[test]
    fn restore_only_missing_enabled_preinstalls_available_in_settings() {
        let dir = tempfile::tempdir().unwrap();
        let t = device();
        let mut apps = ["a", "b", "c", "d", "e", "f"].map(app);
        apps[1].flags.as_mut().unwrap().preinstalled = false;
        apps[2].flags.as_mut().unwrap().enabled = false;
        apps[3].flags.as_mut().unwrap().kind = 1;
        let store = Store::load_at(dir.path(), &t, &apps, true, None).unwrap();
        let mut changed = app("e");
        changed.flags.as_mut().unwrap().version = 10;
        changed.flags.as_mut().unwrap().enabled = false;
        changed.flags.as_mut().unwrap().kind = 1;
        changed.flags.as_mut().unwrap().preinstalled = false;
        let delta = store.first.diff(
            &[changed, app("g")],
            &["a", "b", "c", "d", "e", "g"].map(missing),
        );
        assert_eq!(delta.restore, [missing("a")]);
        assert_eq!(delta.skipped.len(), 4);
        assert_eq!(delta.changes.len(), 1);
        assert_eq!(
            delta.changes[0].fields,
            [
                FieldChange::Version(7, 10),
                FieldChange::Enabled(true, false),
                FieldChange::Kind(0, 1),
                FieldChange::Preinstalled(true, false),
            ]
        );
        assert_eq!(delta.added.len(), 1);
        for op in [
            Action::Remove(app("a")),
            Action::Restore(missing("b")),
            Action::Restore(missing("g")),
        ] {
            assert!(store.begin(&t, &op, Source::Rollback).is_err());
        }
        let op = Action::Restore(missing("a"));
        let held = store.begin(&t, &op, Source::Rollback).unwrap();
        assert!(store.begin(&t, &op, Source::Rollback).is_err());
        drop(held);
        assert!(store.begin(&t, &op, Source::Rollback).is_ok());
    }
}
