//! Local, explainable rules. Presence in ps is a ranking signal, not evidence of power usage.
use crate::adb::{Bridge, Device, Outcome, Package, Snapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Optional,
    Medium,
    High,
    Unknown,
}
impl Risk {
    pub fn text(self) -> &'static str {
        match self {
            Self::Low => "低风险",
            Self::Optional => "按需",
            Self::Medium => "中风险",
            Self::High => "高风险",
            Self::Unknown => "未知",
        }
    }
}
pub const SCENES: [&str; 7] = [
    "日常",
    "阅读",
    "开发调试",
    "游戏",
    "影音",
    "办公",
    "极简待机",
];
const READ: u8 = 2;
const DEV: u8 = 4;
const GAME: u8 = 8;
const MEDIA: u8 = 16;
const OFFICE: u8 = 32;
pub struct Rule(pub &'static str, pub Risk, pub &'static str, pub u8);
pub fn family(brand: &str) -> &str {
    match brand {
        "huawei" => "huawei",
        "honor" => "honor",
        "xiaomi" | "redmi" | "poco" => "xiaomi",
        "oppo" | "realme" | "oneplus" => "oppo",
        "vivo" | "iqoo" => "vivo",
        s => s,
    }
}
pub fn rule(brand: &str, id: &str) -> Option<Rule> {
    use Risk::*;
    let fam = family(brand);
    if fam == "huawei" && crate::catalog::describe(id).1 > 0 {
        let name = crate::catalog::describe(id).0;
        let (risk, why, keep) = match id {
            "com.huawei.hifolder" | "com.huawei.tips" | "com.huawei.intelligent" => {
                (Low, "关闭推荐或功能提醒", 0)
            }
            "com.huawei.gameassistant" => (Optional, "游戏空间和游戏浮窗", GAME | DEV),
            "com.huawei.himovie" | "com.android.mediacenter" | "com.huawei.videoeditor" => {
                (Optional, "影响影音播放或剪辑", MEDIA)
            }
            "com.huawei.calendar" => (Optional, "影响日程和提醒", OFFICE),
            "com.huawei.hitouch" => (Optional, "影响识屏和翻译", READ | OFFICE),
            "com.huawei.hisuite" | "com.huawei.fastapp" => {
                (Medium, "影响电脑协同或链接调试", DEV | OFFICE)
            }
            "com.baidu.input_huawei" => (Medium, "备用输入法，需保留其他键盘", DEV | OFFICE),
            "com.huawei.stylus.floatmenu" | "com.huawei.distributedpasteboard" => {
                (Optional, "影响手写笔或跨设备协作", READ | OFFICE)
            }
            "com.huawei.magazine" => (Optional, "关闭杂志锁屏", 0),
            "com.huawei.android.totemweather" => (Optional, "影响天气卡片", 0),
            "com.huawei.wallet" | "com.hicloud.android.clone" => {
                (Medium, "可能影响卡片或数据迁移", OFFICE)
            }
            _ => (Optional, "仅在不用该功能时停用", 0),
        };
        return Some(Rule(name, risk, why, keep));
    }
    let (name, risk, why, keep) = match (fam, id) {
        ("honor", "com.hihonor.tips") => ("荣耀使用技巧", Low, "关闭功能提示", 0),
        ("honor", "com.hihonor.gameassistant") => {
            ("荣耀游戏助手", Optional, "影响游戏浮窗", GAME | DEV)
        }
        ("honor", "com.hihonor.video") => ("荣耀视频", Optional, "影响视频播放", MEDIA),
        ("xiaomi", "com.miui.msa.global" | "com.miui.systemAdSolution") => {
            ("小米广告服务", Medium, "系统推荐依赖，谨慎处理", 0)
        }
        ("xiaomi", "com.miui.bugreport") => ("服务与反馈", Optional, "影响问题反馈", DEV),
        ("xiaomi", "com.miui.player") => ("小米音乐", Optional, "影响音乐播放", MEDIA),
        ("xiaomi", "com.miui.videoplayer") => ("小米视频", Optional, "影响视频播放", MEDIA),
        ("xiaomi", "com.miui.weather2") => ("小米天气", Optional, "影响天气卡片", 0),
        ("oppo", "com.coloros.gamespace" | "com.oplus.games") => {
            ("游戏空间", Optional, "影响游戏工具", GAME | DEV)
        }
        ("oppo", "com.heytap.music" | "com.oppo.music") => {
            ("音乐", Optional, "影响本地播放", MEDIA)
        }
        ("oppo", "com.coloros.weather2") => ("天气", Optional, "影响天气卡片", 0),
        ("vivo", "com.vivo.game" | "com.vivo.gamecube") => {
            ("游戏中心", Optional, "影响游戏服务", GAME | DEV)
        }
        ("vivo", "com.android.bbkmusic") => ("i 音乐", Optional, "影响音乐播放", MEDIA),
        ("vivo", "com.vivo.Tips") => ("使用技巧", Low, "关闭功能提示", 0),
        ("samsung", "com.samsung.android.app.tips") => ("三星使用技巧", Low, "关闭功能提示", 0),
        ("samsung", "com.samsung.android.game.gamehome") => {
            ("游戏中心", Optional, "影响游戏启动器", GAME | DEV)
        }
        ("samsung", "com.samsung.android.tvplus") => {
            ("Samsung TV Plus", Optional, "影响视频服务", MEDIA)
        }
        ("samsung", "com.samsung.android.app.spage") => {
            ("Samsung Free", Optional, "影响负一屏内容", 0)
        }
        (_, "com.google.android.youtube") => ("YouTube", Optional, "影响视频链接打开", MEDIA | DEV),
        (_, "com.google.android.apps.youtube.music") => {
            ("YouTube Music", Optional, "影响音乐播放", MEDIA)
        }
        (_, "com.google.android.videos") => ("Google TV", Optional, "影响视频服务", MEDIA),
        (_, "com.google.android.apps.magazines") => ("Google 新闻", Optional, "影响新闻阅读", READ),
        (_, "com.google.android.apps.podcasts") => {
            ("Google 播客", Optional, "影响音频播放", MEDIA | READ)
        }
        _ => return None,
    };
    Some(Rule(name, risk, why, keep))
}

#[derive(Default, Clone, Serialize, Deserialize, Debug)]
pub struct Facts {
    #[serde(default)]
    pub model: String,
    pub brand: String,
    pub manufacturer: String,
    pub build: String,
    pub release: String,
    pub keyboard: String,
    pub home: String,
    pub tts: String,
    pub keyboards: String,
    pub processes: Option<BTreeSet<String>>,
    pub services: BTreeSet<String>,
    pub linked: BTreeSet<String>,
    pub protected: BTreeSet<String>,
    pub pss_kib: BTreeMap<String, u64>,
}
fn package(s: &str) -> &str {
    s.split([':', '/']).next().unwrap_or_default()
}
fn parse_pss(output: &str) -> BTreeMap<String, u64> {
    let mut result = BTreeMap::new();
    let mut reading = false;
    for l in output.lines() {
        if l.starts_with("Total PSS by") {
            reading = l.contains("process:");
            continue;
        }
        if !reading {
            continue;
        }
        if let Some((n, right)) = l.trim().split_once("K: ")
            && let Some((id, _)) = right.split_once(" (pid ")
            && let Ok(k) = n.replace(',', "").parse::<u64>()
        {
            *result.entry(package(id).to_owned()).or_default() += k;
        }
    }
    result
}
impl Bridge {
    pub fn facts(&self, d: &Device, s: &Snapshot) -> Facts {
        let _ = self.1.stage(5);
        let u = s.user.to_string();
        let q = |a: &[&str]| self.shell(d, a).unwrap_or_default();
        let setting = |key: &str| q(&["settings", "--user", &u, "get", "secure", key]);
        let mut f = Facts {
            model: s.model.clone(),
            brand: s.brand.clone(),
            manufacturer: q(&["getprop", "ro.product.manufacturer"]),
            build: q(&["getprop", "ro.build.display.id"]),
            release: q(&["getprop", "ro.build.version.release"]),
            keyboard: setting("default_input_method"),
            home: q(&[
                "cmd",
                "package",
                "resolve-activity",
                "--brief",
                "--user",
                &u,
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.HOME",
            ])
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned(),
            tts: setting("tts_default_synth"),
            keyboards: setting("enabled_input_methods"),
            ..Default::default()
        };
        let known: BTreeSet<_> = s.apps.iter().map(|p| p.id.as_str()).collect();
        for list in [
            &f.keyboard,
            &f.home,
            &f.tts,
            &setting("enabled_accessibility_services"),
            &setting("voice_interaction_service"),
        ] {
            for c in list.split(':') {
                if known.contains(package(c)) {
                    f.protected.insert(package(c).to_owned());
                }
            }
        }
        let _ = self.1.stage(6);
        f.pss_kib = parse_pss(&q(&["dumpsys", "meminfo"]));
        f.pss_kib.retain(|k, _| known.contains(k.as_str()));
        let ps = q(&["ps", "-A", "-o", "NAME"]);
        if ps.lines().count() > 1 {
            f.processes = Some(
                ps.lines()
                    .map(|v| package(v.trim()))
                    .filter(|v| known.contains(*v))
                    .map(str::to_owned)
                    .collect(),
            );
        }
        let mut active = None;
        let _ = self.1.stage(7);
        let services = q(&["dumpsys", "activity", "services"]);
        for l in services.lines() {
            if l.trim_start().starts_with("* ServiceRecord{") {
                active = l
                    .split_whitespace()
                    .find(|part| part.contains('/'))
                    .map(package)
                    .filter(|id| known.contains(*id));
                if let Some(id) = active {
                    f.services.insert(id.into());
                }
            } else if l.contains("Client AppBindRecord")
                && let Some(id) = active
                && !l.contains(&format!(":{id}/"))
            {
                f.linked.insert(id.into());
            }
        }
        f
    }
}

pub fn critical(id: &str) -> bool {
    matches!(
        id,
        "android"
            | "com.android.systemui"
            | "com.android.settings"
            | "com.android.shell"
            | "com.android.packageinstaller"
            | "com.android.permissioncontroller"
            | "com.google.android.gms"
            | "com.android.vending"
            | "com.android.phone"
            | "com.android.bluetooth"
            | "com.android.documentsui"
            | "com.huawei.appmarket"
            | "com.huawei.hiai"
            | "com.huawei.secime"
            | "com.huawei.ohos.inputmethod"
            | "com.huawei.easygo"
            | "com.huawei.ohos.hiwindow"
            | "com.huawei.hwdockbar"
            | "com.huawei.motionservice"
            | "com.huawei.powergenie"
            | "com.huawei.hwid"
            | "com.huawei.systemmanager"
    ) || id.starts_with("com.android.providers.")
        || id.contains("webview")
        || id.ends_with(".launcher")
}
pub struct Advice {
    pub risk: Risk,
    pub reason: &'static str,
    pub priority: u8,
    pub activity: String,
}
pub fn assess(p: &Package, f: &Facts, scene: usize) -> Advice {
    use Risk::*;
    let id = &p.id;
    let mut risk = Unknown;
    let mut reason = "无匹配规则，建议保留";
    let mut priority = 0;
    if critical(id) || f.protected.contains(id) {
        risk = High;
        reason = "系统关键组件或当前默认服务";
    } else if matches!(
        id.as_str(),
        "com.tencent.weread"
            | "com.huawei.hwread.al"
            | "com.huawei.hwpreview"
            | "com.huawei.filemanager"
    ) {
        risk = High;
        reason = "阅读或文件导入依赖";
    } else if let Some(Rule(_, r, why, keep)) = rule(&f.brand, id) {
        risk = r;
        reason = why;
        if keep & (1 << scene) != 0 {
            risk = High;
            reason = "当前场景需要，建议保留";
        } else if f.linked.contains(id) {
            risk = Medium;
            reason = "检测到其他进程绑定该服务";
        } else if f.processes.is_none() && r == Optional && scene != 6 {
            reason = "缺少进程采样，暂不推荐";
        } else if r == Low || (r == Optional && scene != 0) {
            priority = if r == Low { 20 } else { 10 };
            if scene == 6 {
                priority += 3;
            }
            if f.services.contains(id) {
                priority += 5;
            }
            if f.processes.as_ref().is_some_and(|v| v.contains(id)) {
                priority += 2;
            }
        }
    }
    if p.off {
        priority = 0;
    }
    if let Some(d) = f.detail(p) {
        if risk == Unknown || risk < d.risk {
            risk = d.risk;
            reason = d.tip;
        }
        if f.linked.contains(id) && risk < Medium {
            risk = Medium;
            reason = "检测到其他进程绑定该服务";
        }
        if risk >= Medium || !p.can_change() {
            priority = 0
        }
    }
    let mut activity = if f.services.contains(id) {
        "服务活动"
    } else if f.processes.as_ref().is_some_and(|v| v.contains(id)) {
        "有进程"
    } else if f.processes.is_none() {
        "进程未知"
    } else {
        "未见进程"
    }
    .to_string();
    if let Some(k) = f.pss_kib.get(id) {
        activity.push_str(&format!(" {:.0} MiB", *k as f64 / 1024.));
    }
    Advice {
        risk,
        reason,
        priority,
        activity,
    }
}

impl Facts {
    pub fn detail(&self, p: &Package) -> Option<&'static crate::matepad::Detail> {
        if !p.system {
            return None;
        }
        crate::matepad::lookup(&self.brand, &self.model, &p.id)
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Original {
    serial: String,
    model: String,
    user: u32,
    api: String,
    pub time: u64,
    pub facts: Facts,
    memory: Option<(u64, u64)>,
    pub apps: BTreeMap<String, (bool, bool, String)>,
    #[serde(default)]
    pub historical: bool,
    #[serde(skip)]
    pub(crate) pending: Option<Migration>,
}
#[derive(Clone, Debug)]
pub(crate) struct Migration {
    pub source: std::path::PathBuf,
    dest: std::path::PathBuf,
    pub changes: BTreeMap<String, bool>,
}
impl Migration {
    pub fn accept(self, original: &mut Original) -> Outcome<()> {
        let bytes = serde_json::to_vec(&self.changes).map_err(|e| e.to_string())?;
        crate::integrity::create(&self.dest, &bytes)?;
        crate::integrity::check(&self.dest, &bytes, true)?;
        original.apply_legacy(self.changes);
        Ok(())
    }
}
impl Original {
    fn apply_legacy(&mut self, changes: BTreeMap<String, bool>) {
        for (id, off) in changes {
            if crate::catalog::describe(&id).1 > 0
                && let Some(p) = self.apps.get_mut(&id)
            {
                p.0 = off;
                self.historical = true;
            }
        }
    }
    fn migration(&mut self, path: &Path, source: &Path) -> Outcome<()> {
        let dest = path.with_added_extension("migration");
        if dest.try_exists().map_err(|e| e.to_string())? || crate::integrity::evidence(&dest)? {
            let bytes = crate::integrity::read(&dest, 1024 * 1024).map_err(|e| e.to_string())?;
            crate::integrity::check(&dest, &bytes, false)?;
            self.apply_legacy(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?);
        } else if source.is_file() {
            let raw = crate::integrity::read(source, 1024 * 1024).map_err(|e| e.to_string())?;
            let mut changes: BTreeMap<String, bool> =
                serde_json::from_slice(&raw).map_err(|e| format!("旧版记录格式不正确。{e}"))?;
            changes.retain(|id, off| {
                crate::catalog::describe(id).1 > 0 && self.apps.get(id).is_some_and(|p| p.0 != *off)
            });
            if !changes.is_empty() {
                self.pending = Some(Migration {
                    source: source.to_owned(),
                    dest,
                    changes,
                });
            }
        }
        Ok(())
    }
    pub(crate) fn identity(&self) -> String {
        format!(
            "{} · {} · 用户 {} · API {}",
            self.model, self.serial, self.user, self.api
        )
    }
    pub fn load(dir: &Path, d: &Device, s: &Snapshot, f: &Facts) -> Outcome<Self> {
        let hex = |v: &str| v.bytes().map(|b| format!("{b:02x}")).collect::<String>();
        let key = format!("{}-{}-{}.json", hex(&d.serial), hex(&s.model), s.user);
        let path = dir.join(&key);
        let exists = |p: &Path| {
            p.try_exists()
                .map_err(|e| format!("无法核实快照或档案。{e}"))
        };
        if !exists(&path)? {
            // A known device must never silently adopt the current debloated state.
            let profile = dir.with_file_name("profiles").join(&key);
            if exists(&profile.with_extension("txt"))?
                || exists(&profile.with_extension("jsonl"))?
                || exists(&path.with_extension("created"))?
                || crate::integrity::evidence(&path)?
            {
                return Err(
                    "此设备已有档案但首次快照缺失。请从备份恢复原快照，未重建基准。".into(),
                );
            }
            if s.apps.is_empty() || s.model.is_empty() || f.brand.is_empty() {
                return Err("设备信息不完整，未建立快照。".into());
            }
            let first = Self {
                serial: d.serial.clone(),
                model: s.model.clone(),
                user: s.user,
                api: s.api.clone(),
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                facts: f.clone(),
                memory: s.memory,
                apps: s
                    .apps
                    .iter()
                    .map(|p| (p.id.clone(), (p.off, p.system, p.version.clone())))
                    .collect(),
                historical: false,
                pending: None,
            };
            let save = || -> std::io::Result<()> {
                fs::create_dir_all(dir)?;
                let mut t = tempfile::NamedTempFile::new_in(dir)?;
                t.write_all(&serde_json::to_vec_pretty(&first)?)?;
                t.as_file().sync_all()?;
                match t.persist_noclobber(&path) {
                    Ok(_) => Ok(()),
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(e) => Err(e.error),
                }
            };
            save().map_err(|e| format!("快照写入失败。{e}"))?;
        }
        let bytes =
            crate::integrity::read(&path, crate::integrity::SNAPSHOT).map_err(|e| e.to_string())?;
        let mut original: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("快照损坏，已停止写入。{e}"))?;
        if original.serial != d.serial
            || original.model != s.model
            || original.user != s.user
            || original.facts.brand != f.brand
            || original.apps.is_empty()
            || original
                .apps
                .keys()
                .any(|id| !crate::adb::valid_package(id))
            || original.historical
        {
            return Err("快照与设备不匹配。".into());
        }
        // Also detect loss before a profile has ever been written.
        let marker = path.with_extension("created");
        if !exists(&marker)? {
            match fs::File::create_new(&marker) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("无法记录首次快照状态。{e}")),
            }
        }
        crate::integrity::check(&path, &bytes, true)?;
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            original.migration(&path, &parent.join("legacy").join(key))?;
        }
        Ok(original)
    }
    pub fn diff(&self, s: &Snapshot) -> Delta {
        let mut delta = Delta::default();
        let current: BTreeMap<_, _> = s.apps.iter().map(|p| (p.id.as_str(), p)).collect();
        for id in current.keys() {
            if !self.apps.contains_key(*id) {
                delta.added.push((*id).to_string());
            }
        }
        for (id, (off, sys, version)) in &self.apps {
            let Some(p) = current.get(id.as_str()) else {
                delta.missing.push(id.clone());
                continue;
            };
            // Compare metadata independently of enabled state and rollback eligibility.
            if version.is_empty() || !p.version_known() {
                delta.unavailable.push(id.clone());
            } else if p.version != *version {
                delta.versions.push(id.clone());
            }
            if p.system != *sys {
                delta.types.push(id.clone());
            }
            if p.off == *off {
                continue;
            }
            if p.system != *sys || !p.can_change() || !crate::adb::valid_package(id) {
                delta.blocked.push(id.clone());
            } else if !p.version_known() {
                delta.unverified.push(id.clone());
            } else if *off {
                delta.disable.push(id.clone());
            } else {
                delta.enable.push(id.clone());
            }
        }
        delta
    }
}
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Delta {
    pub added: Vec<String>,
    pub versions: Vec<String>,
    pub types: Vec<String>,
    pub unavailable: Vec<String>,
    pub unverified: Vec<String>,
    pub enable: Vec<String>,
    pub disable: Vec<String>,
    pub blocked: Vec<String>,
    pub missing: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pkg(id: &str) -> Package {
        Package {
            id: id.into(),
            system: true,
            off: false,
            allowed: true,
            name: "",
            batch: 0,
            version: "1".into(),
        }
    }
    #[test]
    fn vendor_scope() {
        for (brand, id) in [
            ("huawei", "com.huawei.tips"),
            ("honor", "com.hihonor.tips"),
            ("redmi", "com.miui.weather2"),
            ("realme", "com.oplus.games"),
            ("iqoo", "com.vivo.game"),
            ("samsung", "com.samsung.android.app.tips"),
        ] {
            assert!(rule(brand, id).is_some());
            assert!(rule("other", id).is_none());
        }
        assert!(rule("google", "com.google.android.youtube").is_some());
    }
    #[test]
    fn services_and_scenarios() {
        let mut f = Facts {
            brand: "huawei".into(),
            processes: Some(BTreeSet::new()),
            ..Default::default()
        };
        let p = pkg("com.huawei.gameassistant");
        assert_eq!(assess(&p, &f, 3).risk, Risk::High);
        let a = assess(&p, &f, 1);
        assert!(a.priority > 0);
        f.services.insert(p.id.clone());
        assert!(assess(&p, &f, 1).priority > a.priority);
        f.linked.insert(p.id.clone());
        assert_eq!(assess(&p, &f, 1).priority, 0);
        f.protected.insert(p.id.clone());
        assert_eq!(assess(&p, &f, 1).risk, Risk::High);
        assert_eq!(assess(&pkg("com.unknown.thing"), &f, 6).risk, Risk::Unknown);
        assert_eq!(assess(&pkg("com.tencent.weread"), &f, 6).priority, 0);
    }
    #[test]
    fn count_pss_once() {
        let m = parse_pss(
            "Total RSS by process:\n  300K: com.demo (pid 1)\nTotal PSS by process:\n 1,000K: com.demo (pid 1)\n 20K: com.demo:worker (pid 2)\nTotal PSS by OOM adjustment:\n 1,000K: com.demo (pid 1)",
        );
        assert_eq!(m["com.demo"], 1020);
    }
    #[test]
    fn missing_baseline_is_not_recreated_from_a_later_scan() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("snapshots");
        let profiles = root.path().join("profiles");
        fs::create_dir_all(&profiles).unwrap();
        let dev = Device {
            serial: "A".into(),
            model: "M".into(),
            state: "device".into(),
        };
        let mut s = Snapshot {
            model: "M".into(),
            brand: "test".into(),
            apps: vec![pkg("com.example.app")],
            ..Default::default()
        };
        let f = Facts {
            brand: s.brand.clone(),
            ..Default::default()
        };
        let first = dir.join("41-4d-0.json");
        for ext in ["txt", "jsonl"] {
            let evidence = profiles.join(format!("41-4d-0.{ext}"));
            fs::write(&evidence, "old").unwrap();
            assert!(Original::load(&dir, &dev, &s, &f).is_err());
            assert!(!first.exists());
            fs::remove_file(evidence).unwrap();
        }
        Original::load(&dir, &dev, &s, &f).unwrap();
        let saved = fs::read(&first).unwrap();
        fs::remove_file(&first).unwrap();
        s.apps[0].off = true;
        assert!(Original::load(&dir, &dev, &s, &f).is_err());
        assert!(!first.exists());
        fs::write(&first, saved).unwrap();
        assert!(!Original::load(&dir, &dev, &s, &f).unwrap().apps["com.example.app"].0);
    }
    #[test]
    #[ignore = "verify saved MatePad snapshot and migration using only a scratch directory"]
    fn saved_snapshot_migration() {
        let source = crate::app_paths::configured_path("TEST_SNAPSHOT").unwrap();
        let legacy = crate::app_paths::configured_path("TEST_LEGACY").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(source.file_name().unwrap());
        fs::copy(&source, &path).unwrap();
        let bytes = fs::read(&path).unwrap();
        let saved: Original = serde_json::from_slice(&bytes).unwrap();
        let device = Device {
            serial: saved.serial.clone(),
            model: saved.model.clone(),
            state: "device".into(),
        };
        let snap = Snapshot {
            model: saved.model.clone(),
            user: saved.user,
            ..Default::default()
        };
        let load = || Original::load(temp.path(), &device, &snap, &saved.facts);
        let mut original = load().unwrap();
        assert_eq!(original.apps, saved.apps);
        original.migration(&path, &legacy).unwrap();
        let pending = original.pending.take().unwrap();
        assert_eq!(pending.changes.len(), 25);
        pending.accept(&mut original).unwrap();
        assert!(original.historical);
        assert_eq!(load().unwrap().apps, original.apps);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
    #[test]
    fn migration_requires_approval_and_is_not_replayed_from_external_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dev = Device {
            serial: "A".into(),
            model: "M".into(),
            state: "device".into(),
        };
        let id = "com.huawei.compass";
        let s = Snapshot {
            model: "M".into(),
            brand: "huawei".into(),
            apps: vec![pkg(id)],
            ..Default::default()
        };
        let f = Facts {
            brand: s.brand.clone(),
            ..Default::default()
        };
        let load = || Original::load(tmp.path(), &dev, &s, &f);
        let mut original = load().unwrap();
        let path = tmp.path().join("41-4d-0.json");
        let source = tmp.path().join("old.json");
        fs::write(
            &source,
            br#"{"com.huawei.compass":true,"unknown.app":true}"#,
        )
        .unwrap();
        original.migration(&path, &source).unwrap();
        assert!(!original.apps[id].0);
        let pending = original.pending.take().unwrap();
        assert_eq!(pending.changes.len(), 1);
        fs::write(&source, b"{}").unwrap();
        pending.accept(&mut original).unwrap();
        assert!(load().unwrap().apps[id].0);
        fs::write(path.with_added_extension("migration"), b"{}").unwrap();
        assert!(load().is_err());
    }
    #[test]
    fn immutable_snapshots_are_isolated_and_bidirectional() {
        let tmp = tempfile::tempdir().unwrap();
        let dev = Device {
            serial: "A".into(),
            model: "M".into(),
            state: "device".into(),
        };
        let mut s = Snapshot {
            model: "M".into(),
            brand: "samsung".into(),
            apps: vec![pkg("com.a"), pkg("com.b"), pkg("com.c"), pkg("com.d")],
            ..Default::default()
        };
        s.apps[1].off = true;
        let f = Facts {
            brand: s.brand.clone(),
            ..Default::default()
        };
        Original::load(tmp.path(), &dev, &s, &f).unwrap();
        s.apps[0].off = true;
        s.apps[1].off = false;
        s.apps[2].off = true;
        s.apps[2].allowed = false;
        s.apps.pop();
        s.apps.push(pkg("com.new"));
        let o = Original::load(tmp.path(), &dev, &s, &f).unwrap();
        let d = o.diff(&s);
        assert_eq!(d.enable, ["com.a"]);
        assert_eq!(d.disable, ["com.b"]);
        assert_eq!(d.blocked, ["com.c"]);
        assert_eq!(d.missing, ["com.d"]);
        assert_eq!(d.added, ["com.new"]);
        assert!(d.versions.is_empty() && d.types.is_empty());
        s.apps[0].system = false;
        s.apps[0].version = "2".into();
        s.apps[1].version.clear();
        s.apps[2].off = false;
        s.apps[2].version = "3".into();
        s.apps[2].system = false;
        let d = o.diff(&s);
        assert_eq!(d.versions, ["com.a", "com.c"]);
        assert_eq!(d.types, ["com.a", "com.c"]);
        assert_eq!(d.unavailable, ["com.b"]);
        assert!(d.enable.is_empty() && d.disable.is_empty());
        assert_eq!(d.unverified, ["com.b"]);
        assert_eq!(d.blocked, ["com.a"]);
        s.user = 10;
        assert!(
            Original::load(tmp.path(), &dev, &s, &f)
                .unwrap()
                .diff(&s)
                .enable
                .is_empty()
        );
    }
}
