use crate::command::{Outcome, run};
mod catalog;
mod recovery;
pub(crate) mod smart;
pub(crate) mod store;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

#[derive(Clone)]
pub(super) struct Hdc(PathBuf);

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct Target {
    pub serial: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_install: Option<u64>,
    pub model: String,
    pub user: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct Flags {
    #[serde(rename = "isPreInstallApp")]
    pub preinstalled: bool,
    #[serde(rename = "isSystemApp")]
    pub system: bool,
    pub removable: bool,
    enabled: bool,
    #[serde(rename = "bundleType")]
    kind: u32,
    #[serde(rename = "versionCode")]
    pub version: u64,
    #[serde(skip)]
    pub user_allowed: Option<bool>,
    #[serde(skip)]
    dependencies: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Bundle {
    pub id: String,
    pub label: String,
    pub flags: Option<Flags>,
}

// Put common apps first, without hiding other entries marked removable by the device.
fn optional(id: &str) -> bool {
    matches!(
        id,
        "com.huawei.hmos.calculator"
            | "com.huawei.hmsapp.compass"
            | "com.huawei.hmsapp.totemweather"
            | "com.huawei.hmsapp.music"
            | "com.huawei.hmsapp.himovie"
            | "com.huawei.hmsapp.books"
            | "com.huawei.hmos.armeasure"
            | "com.huawei.hmos.remotecontroller"
            | "com.huawei.hmos.vmall"
            | "com.huawei.hmos.tips"
            | "com.huawei.hmsapp.gamecenter"
            | "com.huawei.hmsapp.litegames"
    )
}
impl Bundle {
    pub fn removal_warning(&self) -> &'static str {
        smart::rule(&self.id).impact
    }
    pub fn marked_removable(&self) -> bool {
        self.flags
            .as_ref()
            .is_some_and(|f| f.preinstalled && f.removable)
    }
    pub fn allowed(&self) -> bool {
        self.marked_removable()
            && self
                .flags
                .as_ref()
                .is_some_and(|f| f.kind == 0 && f.user_allowed == Some(true))
            && !matches!(
                self.id.as_str(),
                "com.huawei.hmos.settings"
                    | "com.huawei.hmos.launcher"
                    | "com.ohos.settingsdata"
                    | "ohos.global.systemres"
            )
    }
}

#[derive(Clone)]
pub(super) struct Hap {
    staging: Arc<tempfile::TempDir>,
    pub id: String,
    pub source: PathBuf,
    pub version: u64,
}
impl Hap {
    pub fn prepare(source: PathBuf) -> Outcome<Self> {
        if !source.is_file()
            || !source
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("hap"))
        {
            return Err("请选择单个签名 HAP 文件。".into());
        }
        // Inspect and install the same private copy, even if the original is replaced.
        let staging = Arc::new(tempfile::tempdir().map_err(|e| e.to_string())?);
        let path = staging.path().join("entry.hap");
        fs::copy(&source, &path).map_err(|e| e.to_string())?;
        let (id, version) = manifest(&path)?;
        Ok(Self {
            staging,
            source,
            id,
            version,
        })
    }
}
fn manifest(path: &Path) -> Outcome<(String, u64)> {
    #[derive(Deserialize)]
    struct Manifest {
        app: App,
    }
    #[derive(Deserialize)]
    struct App {
        #[serde(rename = "bundleName")]
        id: String,
        #[serde(rename = "versionCode")]
        version: u64,
    }
    let mut zip = zip::ZipArchive::new(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|_| "无法打开 HAP 压缩包。")?;
    let file = zip
        .by_name("module.json")
        .map_err(|_| "该 HAP 缺少 module.json。")?;
    if file.size() > 4 * 1024 * 1024 {
        return Err("HAP 清单过大。".into());
    }
    let app = serde_json::from_reader::<_, Manifest>(file.take(4 * 1024 * 1024 + 1))
        .map_err(|_| "无法解析 HAP 的包名或版本。")?
        .app;
    if !valid(&app.id) {
        return Err("HAP 包名无效。".into());
    }
    Ok((app.id, app.version))
}
#[derive(Clone)]
pub(super) enum Action {
    Remove(Bundle),
    Install(Hap),
    Restore(Bundle),
}

// Continue a queue only for a definite, package-local refusal. All transport,
// identity, navigation and postcondition failures stop the queue by default.
#[derive(Debug)]
pub(super) enum StepError {
    // Only returned before a restore button has been pressed.
    Locked,
    Rejected(String),
    Halt(String),
}
impl StepError {
    pub fn message(self) -> String {
        match self {
            Self::Locked => "手机已锁屏，请在手机上解锁。".into(),
            Self::Rejected(s) | Self::Halt(s) => s,
        }
    }
}
impl From<String> for StepError {
    fn from(s: String) -> Self {
        Self::Halt(s)
    }
}
impl From<&str> for StepError {
    fn from(s: &str) -> Self {
        Self::Halt(s.into())
    }
}

fn valid(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))
}
fn inventory(text: &str) -> Outcome<(u32, BTreeSet<String>)> {
    let mut lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    let user = lines
        .next()
        .and_then(|s| s.strip_prefix("ID: "))
        .and_then(|s| s.strip_suffix(':'))
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|u| *u > 0)
        .ok_or("无法确定鸿蒙当前用户。")?;
    let mut ids = BTreeSet::new();
    for id in lines {
        if !valid(id) || !ids.insert(id.to_string()) {
            return Err("鸿蒙清单无效或包含多个用户，已停止。".into());
        }
    }
    if ids.is_empty() {
        return Err("鸿蒙应用清单为空。".into());
    }
    Ok((user, ids))
}

impl Target {
    // Ports can change after reboot. Never reuse an archive by IP alone.
    fn archive(&self) -> Self {
        let mut key = self.clone();
        if let (Some(time), Ok(addr)) = (
            self.settings_install,
            self.serial.parse::<std::net::SocketAddrV4>(),
        ) {
            key.serial = format!("tcp:{}:{time}", addr.ip());
        }
        key
    }
}

fn targets(out: &str) -> Outcome<Vec<String>> {
    let mut devices = Vec::new();
    for line in out.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if let [serial, "USB", "Connected", ..] = fields.as_slice()
            && serial.len() <= 128
            && serial.starts_with(|c: char| c.is_ascii_alphanumeric())
            && serial
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            devices.push(serial.to_string());
        } else if let [addr, "TCP", "Connected", ..] = fields.as_slice()
            && let Ok(socket) = addr.parse::<std::net::SocketAddrV4>()
            && socket.port() != 0
            && !socket.ip().is_unspecified()
            && !socket.ip().is_multicast()
        {
            devices.push(addr.to_string());
        }
    }
    if devices.is_empty() {
        return Err("未找到在线的鸿蒙设备。请授权 USB 调试，或先用 HDC 连接无线调试地址。".into());
    }
    Ok(devices)
}

impl Hdc {
    pub fn find() -> Outcome<Self> {
        let mut paths = vec![];
        if let Some(path) = env::var_os("DROIDDESK_HDC") {
            paths.push(PathBuf::from(path))
        }
        if let Some(path) = env::var_os("PATH") {
            paths.extend(
                env::split_paths(&path)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join("hdc.exe")),
            )
        }
        for root in [
            r"C:\HarmonyOS\DevEco Studio",
            r"C:\Program Files\Huawei\DevEco Studio",
        ] {
            paths.push(Path::new(root).join("sdk/default/openharmony/toolchains/hdc.exe"));
        }
        paths
            .into_iter()
            .find(|p| p.is_absolute() && p.is_file())
            .map(Self)
            .ok_or(
                "找不到 hdc.exe，请将 DevEco Studio 的 toolchains 加入 PATH 或设置 DROIDDESK_HDC。"
                    .into(),
            )
    }
    pub fn devices(&self) -> Outcome<Vec<String>> {
        let mut cmd = Command::new(&self.0);
        cmd.args(["list", "targets", "-v"]);
        targets(&run(cmd, 18)?)
    }
    fn command(&self, serial: &str) -> Command {
        let mut cmd = Command::new(&self.0);
        cmd.args(["-t", serial]);
        cmd
    }
    fn shell(&self, serial: &str, s: &str) -> Outcome<String> {
        let mut cmd = self.command(serial);
        cmd.args(["shell", s]);
        run(cmd, 60)
    }
    fn read(&self, serial: &str) -> Outcome<(Target, BTreeSet<String>)> {
        let out = self.shell(serial, "param get const.product.model; bm dump -a")?;
        let (model, list) = out.split_once('\n').ok_or("无法读取型号及应用清单。")?;
        let model = model.trim();
        if model.is_empty() || model.contains("fail!") {
            return Err("无法读取鸿蒙型号。".into());
        }
        let (user, ids) = inventory(list)?;
        let settings_install = if serial.contains(':') {
            let info = self.shell(serial, &format!("bm dump -n com.huawei.hmos.settings -u {user} | grep '\"installTime\"' | head -n 1"))?;
            Some(
                info.trim()
                    .strip_prefix("\"installTime\":")
                    .and_then(|v| v.trim().trim_end_matches(',').parse::<u64>().ok())
                    .filter(|v| *v > 0)
                    .ok_or("无法核对无线设备上的系统设置安装时间，已停止。")?,
            )
        } else {
            None
        };
        Ok((
            Target {
                serial: serial.to_owned(),
                settings_install,
                model: model.to_owned(),
                user,
            },
            ids,
        ))
    }
    pub fn list(&self, serial: &str) -> Outcome<(Target, Vec<Bundle>)> {
        #[derive(Deserialize)]
        struct Label {
            #[serde(rename = "bundleName")]
            id: String,
            label: String,
        }
        let (target, ids) = self.read(serial)?;
        let labels = self.shell(serial, &format!("bm dump -a -l -u {}", target.user))?;
        let mut labels: BTreeMap<_, _> = serde_json::from_str::<Vec<Label>>(&labels)
            .unwrap_or_default()
            .into_iter()
            .map(|l| (l.id, l.label))
            .collect();
        let mut bundles: Vec<_> = ids
            .into_iter()
            .map(|id| Bundle {
                label: labels
                    .remove(&id)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        let rule = smart::rule(&id);
                        if rule.id.is_empty() {
                            id.clone()
                        } else {
                            rule.name.to_string()
                        }
                    }),
                id,
                flags: None,
            })
            .collect();
        bundles.sort_by_key(|b| !optional(&b.id));
        Ok((target, bundles))
    }

    // Only pass validated bundle identifiers and numeric users into the remote loop.
    // Retain top-level fields and applicationInfo flags, not the bulky ability dumps.
    pub fn flags(&self, target: &Target, ids: &[String]) -> Outcome<Vec<Option<Flags>>> {
        if ids.is_empty() || !ids.iter().all(|s| valid(s)) {
            return Err("鸿蒙包名无效。".into());
        }
        let select = r#"sed -nE '/^    "(name|isPreInstallApp|versionCode)"|^        "(bundleName|isSystemApp|removable|bundleType|enabled)"/p; /^    "userInfo": \[$/,/^    \]/ { /^            "(isRemovable|canUninstall)"|^                "userId"/p; }; /^            "dependencies": \[$/,/^            \]/ { s/^                    "bundleName": "([^"]+)".*/!\1/p; }'"#;
        let script = format!(
            r#"for n in {}; do echo @$n; bm dump -n "$n" -u {} | {select}; done"#,
            ids.join(" "),
            target.user
        );
        let out = self.shell(&target.serial, &script)?;
        let mut records = out.split('@').skip(1);
        let result = ids
            .iter()
            .map(|id| {
                let record = records.next().ok_or("读取应用属性中断，请刷新。")?;
                let (name, fields) = record.split_once('\n').unwrap_or((record, ""));
                if name.trim() != id {
                    return Err("应用属性顺序异常，请刷新。".to_string());
                }
                Ok(scan_record(id, target.user, fields))
            })
            .collect::<Outcome<Vec<_>>>()?;
        Ok(result)
    }
    fn inspect(&self, t: &Target, id: &str) -> Outcome<Flags> {
        self.details(t, id).map(|(flags, _)| flags)
    }
    fn details(&self, t: &Target, id: &str) -> Outcome<(Flags, bool)> {
        if !valid(id) {
            return Err("包名无效。".into());
        }
        let out = self.shell(&t.serial, &format!("bm dump -n {id} -u {}", t.user))?;
        let json = out
            .strip_prefix(&format!("{id}:"))
            .ok_or("无法核对应用。")?;
        let data: serde_json::Value = serde_json::from_str(json).map_err(|_| "应用属性不完整。")?;
        let mut info = data["applicationInfo"].clone();
        if data["name"] != id || info["bundleName"] != id || !info.is_object() {
            return Err("包名不一致。".into());
        }
        info["isPreInstallApp"] = data["isPreInstallApp"].clone();
        info["versionCode"] = data["versionCode"].clone();
        let mut flags: Flags = serde_json::from_value(info).map_err(|_| "无法核实应用类型。")?;
        flags.user_allowed = data["userInfo"].as_array().and_then(|users| {
            let mut entries = users.iter().filter(|entry| {
                entry["bundleName"] == id && entry["bundleUserInfo"]["userId"] == t.user
            });
            let entry = entries.next()?;
            if entries.next().is_some() {
                return None;
            }
            Some(entry["canUninstall"].as_bool()? && entry["isRemovable"].as_bool()?)
        });
        flags.dependencies = data["hapModuleInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["dependencies"].as_array())
            .flatten()
            .filter_map(|d| d["bundleName"].as_str())
            .filter(|d| valid(d) && *d != id)
            .map(str::to_owned)
            .collect();
        let allowed = flags.user_allowed == Some(true);
        Ok((flags, allowed))
    }
    pub fn verify(&self, t: &Target) -> Outcome<BTreeSet<String>> {
        if !self.devices()?.contains(&t.serial) {
            return Err("原 HDC 设备已断开，请刷新。".into());
        }
        let (current, ids) = self.read(&t.serial)?;
        if current != *t {
            return Err("设备或用户已切换，请刷新。".into());
        }
        Ok(ids)
    }
    pub fn execute(&self, t: &Target, op: &Action) -> Result<(String, Option<Bundle>), StepError> {
        let ids = self.verify(t)?;
        match op {
            Action::Restore(app) => {
                if !valid(&app.id) || !ids.contains("com.huawei.hmos.settings") {
                    return Err("包名或系统设置异常，请刷新。".into());
                }
                if ids.contains(&app.id) {
                    return Err(StepError::Rejected(
                        "应用已安装，未执行恢复。请刷新。".into(),
                    ));
                }
                let flags = self.restore(t, app)?;
                let message = format!(
                    "已核实「{}」恢复为预装应用并启用，版本代码 {}。",
                    app.label, flags.version
                );
                Ok((
                    message,
                    Some(Bundle {
                        flags: Some(flags),
                        ..app.clone()
                    }),
                ))
            }
            Action::Remove(app) => {
                if !app.allowed() || !ids.contains(&app.id) {
                    return Err(StepError::Rejected(
                        "应用已变化或受保护，未执行卸载。请刷新。".into(),
                    ));
                }
                let (flags, permitted) = self.details(t, &app.id)?;
                if !permitted || app.flags.as_ref() != Some(&flags) {
                    return Err(StepError::Rejected(
                        "应用已变化或受保护，未执行卸载。请刷新。".into(),
                    ));
                }
                let out = self.shell(
                    &t.serial,
                    &format!("bm uninstall -n {} -u {} -k", app.id, t.user),
                )?;
                let still_present = self.verify(t)?.contains(&app.id);
                if still_present && out.trim_start().to_ascii_lowercase().starts_with("error:") {
                    return Err(StepError::Rejected(format!(
                        "设备拒绝卸载，已核实应用仍在。{}",
                        out.chars().take(200).collect::<String>()
                    )));
                }
                success(&out, "uninstall bundle successfully")?;
                if still_present {
                    return Err("设备仍列出该应用，无法确认卸载。".into());
                }
                Ok((
                    format!(
                        "已卸载「{}」。点「可恢复预装」查看系统是否提供恢复。",
                        app.label
                    ),
                    None,
                ))
            }
            Action::Install(hap) => {
                let path = hap.staging.path().join("entry.hap");
                if ids.contains(&hap.id) || manifest(&path)? != (hap.id.clone(), hap.version) {
                    return Err("目标应用已存在或 HAP 已更改，未执行安装。".into());
                }
                let mut cmd = self.command(&t.serial);
                cmd.arg("install").arg(format!("-u {}", t.user)).arg(path);
                success(&run(cmd, 600)?, "install bundle successfully")?;
                if !self.verify(t)?.contains(&hap.id) {
                    return Err("未核实安装的包名和版本，请刷新。".into());
                }
                let flags = self.inspect(t, &hap.id)?;
                if flags.version != hap.version {
                    return Err("安装的版本不符，请刷新。".into());
                }
                Ok((
                    format!("已核实安装 {}。", hap.id),
                    Some(Bundle {
                        id: hap.id.clone(),
                        label: hap.id.clone(),
                        flags: Some(flags),
                    }),
                ))
            }
        }
    }
}
fn scan_record(id: &str, user: u32, fields: &str) -> Option<Flags> {
    let mut main = Vec::new();
    let mut deps = BTreeSet::new();
    let mut current = None;
    let mut permit = None;
    let mut removable = None;
    let mut duplicate = false;
    for line in fields.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(dep) = line.strip_prefix('!') {
            if valid(dep) && dep != id {
                deps.insert(dep.into());
            }
            continue;
        }
        let part = line.trim_end_matches(',');
        let (key, value) = part.split_once(':')?;
        match key {
            "\"userId\"" => current = value.trim().parse::<u32>().ok(),
            "\"canUninstall\"" | "\"isRemovable\"" => {
                if current == Some(user) {
                    let dst = if key == "\"canUninstall\"" {
                        &mut permit
                    } else {
                        &mut removable
                    };
                    duplicate |= dst.replace(value.trim().parse::<bool>().ok()?).is_some();
                }
            }
            _ => main.push(part),
        }
    }
    let mut f = parse_flags(id, &format!("{{{}}}", main.join(",")))?;
    f.dependencies = deps;
    if !duplicate {
        f.user_allowed = permit.zip(removable).map(|(a, b)| a && b)
    }
    Some(f)
}
fn parse_flags(id: &str, json: &str) -> Option<Flags> {
    let data: serde_json::Value = serde_json::from_str(json).ok()?;
    if data["name"] != id || data["bundleName"] != id {
        return None;
    }
    serde_json::from_str(json).ok()
}
fn success(out: &str, expected: &str) -> Outcome<()> {
    let lower = out.to_ascii_lowercase();
    if !lower.contains("fail")
        && !lower.contains("error")
        && lower.lines().any(|l| {
            l.trim().trim_end_matches('.') == expected
                || l.trim().trim_end_matches('.') == format!("appmod finish, {expected}")
        })
    {
        return Ok(());
    }
    Err(format!(
        "设备未确认操作，请核对后刷新。{}",
        out.chars().take(240).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_transports_and_packages() {
        assert_eq!(targets("TEST USB Connected localhost hdc\nOTHER USB Offline localhost hdc\n10.0.0.1:5555 TCP Connected localhost hdc").unwrap(),["TEST","10.0.0.1:5555"]);
        for bad in ["a:1", "10.0.0.1:0", "10.0.0.1:65536", "10.0.0.1:1;cmd"] {
            assert!(targets(&format!("{bad} TCP Connected localhost hdc")).is_err());
        }
        assert!(targets("10.0.0.1:5555 TCP Offline localhost hdc").is_err());
        assert!(targets("[Empty]").is_err());
        assert!(inventory("ID: 100:\ncom.example\nID: 101:\ncom.other").is_err());
        assert!(inventory("ID: 0:\ncom.other").is_err());
        assert!(inventory("ID: 100:\ncom.example;echo").is_err());
        assert!(
            parse_flags(
                "com.test",
                r#"{"name":"com.test","bundleName":"com.test","removable":true}"#
            )
            .is_none()
        );
        assert!(
            success(
                "uninstall bundle successfully",
                "install bundle successfully"
            )
            .is_err()
        );
        assert!(
            success(
                "Error: refused\nuninstall bundle successfully",
                "uninstall bundle successfully"
            )
            .is_err()
        );
    }
    #[test]
    fn simulated_device() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let mock = dir.path().join("hdc_fixture.exe");
        assert!(
            Command::new("rustc")
                .args(["--edition=2024", "tests/support/hdc_fixture.rs", "-o"])
                .arg(&mock)
                .status()
                .unwrap()
                .success()
        );
        let h = Hdc(mock);
        let (t, apps) = h.list("TEST123").unwrap();
        let mut b = apps[0].clone();
        assert_eq!(b.label, "Calculator");
        assert!(!b.allowed());
        let ids = apps.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
        let flags = h.flags(&t, &ids).unwrap();
        assert!(!flags[1].as_ref().unwrap().removable);
        b.flags = flags[0].clone();
        assert_eq!(b.flags, Some(h.inspect(&t, &b.id).unwrap()));
        assert!(b.allowed());
        let mut protected = b.clone();
        protected.id = "com.huawei.hmos.settings".into();
        assert!(!protected.allowed());
        assert!(h.execute(&t, &Action::Remove(protected)).is_err());
        let op = Action::Remove(b);
        let mut other = t.clone();
        other.user = 101;
        assert!(h.execute(&other, &op).is_err());
        other = t.clone();
        other.serial = "OTHER".into();
        assert!(h.execute(&other, &op).is_err());
        for marker in ["protected", "user_protected", "deny", "refuse"] {
            let path = dir.path().join(marker);
            fs::write(&path, "").unwrap();
            let error = h.execute(&t, &op).unwrap_err();
            if marker == "refuse" {
                assert!(matches!(error, StepError::Halt(_)));
            } else {
                assert!(matches!(error, StepError::Rejected(_)));
            }
            assert!(!dir.path().join("removed").exists());
            fs::remove_file(path).unwrap();
        }
        h.execute(&t, &op).unwrap();
        assert!(h.execute(&t, &op).is_err());
        // A previously open Settings page only shows newly removed apps after re-entry.
        let stale = dir.path().join("stale");
        let stuck = dir.path().join("stuck");
        fs::write(&stale, "").unwrap();
        fs::write(&stuck, "").unwrap();
        assert!(h.recoverable(&t).is_err());
        fs::remove_file(stuck).unwrap();
        let apps = h.recoverable(&t).unwrap();
        assert!(!stale.exists());
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "com.huawei.hmos.calculator");
        assert_eq!(apps[0].label, "Calculator");
        let restore = Action::Restore(apps[0].clone());
        let lock = dir.path().join("locked");
        let sequence = dir.path().join("lock-sequence");
        fs::write(&sequence, "LEF").unwrap();
        assert!(matches!(h.recoverable(&t), Err(StepError::Locked)));
        assert!(!h.settings_ready(&t).unwrap());
        assert!(matches!(h.settings_ready(&t), Err(StepError::Halt(_))));
        assert!(h.settings_ready(&t).unwrap());
        fs::write(dir.path().join("relock"), "").unwrap();
        assert!(matches!(h.execute(&t, &restore), Err(StepError::Locked)));
        assert!(dir.path().join("removed").exists());
        fs::remove_file(&lock).unwrap();
        // A lost response after submitting a tap is never safe to retry.
        let lost = dir.path().join("lost-ack");
        fs::write(&lost, "").unwrap();
        assert!(matches!(h.execute(&t, &restore), Err(StepError::Halt(_))));
        fs::remove_file(&lost).unwrap();
        let changed = dir.path().join("changed");
        fs::write(&changed, "").unwrap();
        assert!(h.execute(&t, &restore).is_err());
        assert!(dir.path().join("removed").exists());
        fs::remove_file(changed).unwrap();
        let restored = h.execute(&t, &restore).unwrap().1.unwrap();
        assert_eq!(restored.id, apps[0].id);
        assert!(restored.allowed());
        assert!(!dir.path().join("removed").exists());
        assert!(h.execute(&t, &restore).is_err());
        assert!(h.recoverable(&t).unwrap().is_empty());
        // Both buttons move when a previous app leaves the list. Reusing a position
        // from the preview instead of locating the bundle again fails this scenario.
        fs::write(dir.path().join("multi"), "").unwrap();
        use store::{Source, Store};
        let (_, mut pair) = h.list("TEST123").unwrap();
        for app in &mut pair {
            app.flags = Some(h.inspect(&t, &app.id).unwrap());
        }
        let archive = Store::load_at(dir.path(), &t, &pair, true, None).unwrap();
        assert_eq!(archive.count(), 3);
        pair.retain(|app| app.id != "com.huawei.hmos.settings");
        assert_eq!(pair.len(), 2);
        let first_batch = store::Position::new(2);
        let retry = store::Position::new(1);
        let remove = |b: &Bundle, position: store::Position| {
            archive
                .for_step(position)
                .execute(&h, &t, &Action::Remove(b.clone()), Source::Batch)
                .result
        };
        remove(&pair[0], first_batch.clone()).unwrap();
        let switched = dir.path().join("switched");
        fs::write(&switched, "").unwrap();
        assert!(matches!(
            remove(&pair[1], first_batch.at(1)),
            Err(StepError::Halt(_))
        ));
        assert!(!dir.path().join("compass-removed").exists());
        fs::remove_file(switched).unwrap();
        remove(&pair[1], retry.clone()).unwrap();
        let (_, mut current) = h.list("TEST123").unwrap();
        for app in &mut current {
            app.flags = Some(h.inspect(&t, &app.id).unwrap());
        }
        assert_eq!(current.len(), 1);
        let reopened = Store::load_at(dir.path(), &t, &current, true, None).unwrap();
        assert_eq!(reopened.count(), 3);
        let reports = reopened.history().unwrap().batches();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].id.as_ref(), Some(&retry.id));
        assert_eq!(reports[1].id.as_ref(), Some(&first_batch.id));
        assert_eq!(reports[1].rows[1].status, "未核实");
        assert!(reports.iter().all(|r| !r.incomplete));
        let records = reopened.history().unwrap().records;
        assert_eq!(records.len(), 3);
        assert_eq!(records[1].status, "未核实");
        fs::write(&lock, "").unwrap();
        assert!(matches!(
            reopened.preview(&h, &t, &current),
            Err(StepError::Locked)
        ));
        fs::remove_file(&lock).unwrap();
        let recovery = reopened.preview(&h, &t, &current).unwrap().restore;
        assert_eq!(recovery.len(), 2);
        for (app, original) in recovery.into_iter().zip(&pair) {
            let before = reopened.history().unwrap().records.len();
            fs::write(&sequence, "SEL").unwrap();
            let op = Action::Restore(app.clone());
            let paused = reopened.execute(&h, &t, &op, Source::Rollback);
            assert!(matches!(paused.result, Err(StepError::Locked)));
            assert_eq!(reopened.history().unwrap().records.len(), before);
            assert!(matches!(h.settings_ready(&t), Err(StepError::Halt(_))));
            fs::remove_file(dir.path().join("switched")).unwrap();
            assert!(!h.settings_ready(&t).unwrap());
            assert!(!h.settings_ready(&t).unwrap());
            assert!(h.settings_ready(&t).unwrap());
            let restored = reopened
                .execute(&h, &t, &Action::Restore(app), Source::Rollback)
                .result
                .unwrap()
                .1
                .unwrap();
            assert_eq!(&restored, original);
            current.push(restored);
        }
        assert!(
            reopened
                .preview(&h, &t, &current)
                .unwrap()
                .restore
                .is_empty()
        );
        let records = archive.history().unwrap().records;
        assert_eq!(records.len(), 5);
        assert!(
            records[3..].iter().all(|r| r.operation == "快照还原"
                && r.status == "已核实"
                && r.version == Some(42))
        );
        let log = fs::read_to_string(dir.path().join("actions.log")).unwrap();
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                "uninstall calculator",
                "uninstall compass",
                "restore calculator",
                "restore compass"
            ]
        );
        let path = dir.path().join("test app.hap");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file("module.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"app":{"bundleName":"com.example.demo","versionCode":42}}"#)
            .unwrap();
        zip.finish().unwrap();
        let hap = Hap::prepare(path.clone()).unwrap();
        fs::write(&path, "bad").unwrap();
        assert!(Hap::prepare(path).is_err());
        let op = Action::Install(hap);
        archive.execute(&h, &t, &op, Source::Single).result.unwrap();
        assert!(archive.execute(&h, &t, &op, Source::Single).result.is_err());
        let records = archive.history().unwrap().records;
        assert_eq!(records[5].operation, "安装 HAP");
        assert_ne!(records[6].status, "已核实");
        // An intentional rollback must not be mistaken for an external restore.
        assert!(archive.review(&h, &t, true, true).tracked.is_empty());
        let repeat =
            |b: &Bundle| archive.execute(&h, &t, &Action::Remove(b.clone()), Source::Recheck);
        assert!(repeat(&pair[0]).result.is_err());
        let later = store::Position::new(2);
        remove(&pair[0], later.clone()).unwrap();
        remove(&pair[1], later.at(1)).unwrap();
        fs::remove_file(dir.path().join("removed")).unwrap();
        fs::remove_file(dir.path().join("compass-removed")).unwrap();
        fs::write(dir.path().join("rebooted"), "").unwrap();
        let review = reopened.review(&h, &t, true, true);
        assert_eq!(review.boot, "检测到重启");
        assert_eq!(review.tracked.len(), 2);
        assert!(pair.iter().all(|app| review.contains(app)));
        assert!(reopened.review(&h, &t, true, false).issue.is_some());
        reopened.keep(&t, &pair[0]).unwrap();
        assert!(repeat(&pair[0]).result.is_err());
        assert!(!dir.path().join("removed").exists());
        let result = repeat(&pair[1]);
        result.result.unwrap();
        assert!(result.log_error.is_none());
        assert!(dir.path().join("compass-removed").exists());
        let review = archive.review(&h, &t, true, true);
        assert_eq!(review.tracked.len(), 1);
        assert!(!review.contains(&pair[0]));
        assert!(review.contains(&pair[1]));
        assert_eq!(
            archive.history().unwrap().records.last().unwrap().operation,
            "重新卸载"
        );
        let path = archive.folder().join("history.jsonl");
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{broken")
            .unwrap();
        let review = archive.review(&h, &t, true, true);
        assert!(review.issue.is_none());
        assert_eq!(review.damaged, 1);
        assert!(review.contains(&pair[1]));
        archive.keep(&t, &pair[1]).unwrap();
        let review = archive.review(&h, &t, true, true);
        assert_eq!(review.damaged, 1);
        assert!(review.tracked.is_empty());
    }
    #[test]
    #[ignore = "requires one authorized HDC USB device and performs read-only queries"]
    fn usb_scan() {
        let h = Hdc::find().unwrap();
        let devs = h.devices().unwrap();
        assert_eq!(devs.len(), 1);
        let (t, mut list) = h.list(&devs[0]).unwrap();
        for chunk in list.chunks_mut(32) {
            let ids = chunk.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
            let flags = h.flags(&t, &ids).unwrap();
            for (b, f) in chunk.iter_mut().zip(flags) {
                b.flags = f;
            }
        }
        let facts = h.sample(&t, &list, true);
        for app in list.iter().filter(|b| b.marked_removable()) {
            let a = facts.assess(app, 0);
            println!(
                "ROW|{}|{}|{}|{}|{}|{}|{}|{}",
                app.id,
                app.label,
                app.allowed(),
                a.risk.text(),
                a.reason,
                facts.activity(&app.id),
                facts.pss_kib.get(&app.id).copied().unwrap_or(0),
                facts.clients.get(&app.id).map_or(0, |c| c.len())
            );
        }
        let known = list
            .iter()
            .filter_map(|b| b.flags.as_ref())
            .collect::<Vec<_>>();
        let pre = known.iter().filter(|f| f.preinstalled).count();
        let sys = known.iter().filter(|f| f.system).count();
        let removable = known
            .iter()
            .filter(|f| f.preinstalled && f.removable)
            .count();
        let allowed = list.iter().filter(|b| b.allowed()).count();
        println!(
            "total={} known={} preinstalled={pre} system={sys} removable={removable} allowed={allowed}",
            list.len(),
            known.len()
        );
        assert!(!known.is_empty());
        if let Some(app) = list.iter().find(|b| b.allowed()) {
            assert_eq!(app.flags, Some(h.inspect(&t, &app.id).unwrap()));
            println!("example={}", app.label);
        }
        assert_eq!(h.verify(&t).unwrap().len(), list.len());
    }
}
