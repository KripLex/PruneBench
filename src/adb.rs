pub(crate) use crate::command::Outcome;
#[cfg(test)]
use crate::command::handle_output;
use crate::command::{run, run_with_deadline};
use crate::{apk, catalog};
use std::{collections::BTreeMap, env, path::PathBuf, process::Command};
const BAIDU: &str = "com.baidu.input_huawei";
const IME: &str = "com.baidu.input_huawei/.ImeService";
// An interactive vendor installer may present several separate confirmation screens.
const INSTALL_WAIT_SECONDS: u64 = 600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    pub(crate) serial: String,
    pub(crate) model: String,
    pub(crate) state: String,
}
impl Device {
    pub(crate) fn status(&self) -> &str {
        match self.state.as_str() {
            "device" => "已授权",
            "offline" => "离线",
            "unauthorized" => "等待授权",
            _ => "不可用",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Package {
    pub(crate) id: String,
    pub(crate) name: &'static str,
    pub(crate) batch: u8,
    pub(crate) system: bool,
    pub(crate) off: bool,
    pub(crate) version: String,
    pub(crate) allowed: bool,
}
impl Package {
    pub(crate) fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            self.name
        }
    }
    pub(crate) fn version_known(&self) -> bool {
        self.version.parse::<u64>().is_ok()
    }
    pub(crate) fn can_change(&self) -> bool {
        self.allowed
    }
}
#[derive(Default, Debug)]
pub(crate) struct Snapshot {
    pub(crate) apps: Vec<Package>,
    pub(crate) api: String,
    pub(crate) brand: String,
    pub(crate) model: String,
    pub(crate) memory: Option<(u64, u64)>,
    pub(crate) user: u32,
}
#[derive(Clone, Debug)]
pub(crate) enum Action {
    Install(PathBuf, String),
    Uninstall(String),
    Disable(String),
    Enable(String),
}
impl Action {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Install(..) => "安装",
            Self::Uninstall(_) => "卸载",
            Self::Disable(_) => "停用",
            Self::Enable(_) => "启用",
        }
    }
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Install(_, s) | Self::Uninstall(s) | Self::Disable(s) | Self::Enable(s) => s,
        }
    }
    fn verify(&self, app: Option<&Package>) -> bool {
        match self {
            Self::Install(..) => app.is_some(),
            Self::Uninstall(_) => app.is_none(),
            Self::Disable(_) => app.is_some_and(|p| p.off),
            Self::Enable(_) => app.is_some_and(|p| !p.off),
        }
    }
}

pub(crate) fn valid_package(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && id.split('.').all(|part| {
            part.starts_with(|ch: char| ch.is_ascii_alphabetic())
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

pub(crate) fn find_adb() -> Option<PathBuf> {
    let mut paths = Vec::new();
    if let Some(p) = env::var_os("DROIDDESK_ADB") {
        paths.push(p.into());
    }
    if let Ok(exe) = env::current_exe() {
        paths.push(exe.with_file_name("adb.exe"));
    }
    for var in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(p) = env::var_os(var) {
            paths.push(PathBuf::from(p).join("platform-tools/adb.exe"));
        }
    }
    if let Some(p) = env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(p).join("Android/Sdk/platform-tools/adb.exe"));
    }
    paths.push(PathBuf::from(r"C:\Android\Sdk\platform-tools\adb.exe"));
    if let Some(p) = env::var_os("PATH") {
        paths.extend(
            env::split_paths(&p)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("adb.exe")),
        );
    }
    paths.into_iter().find(|p| p.is_absolute() && p.is_file())
}

fn parse_devices(s: &str) -> Vec<Device> {
    s.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let serial = fields.next()?;
            let state = fields.next()?;
            if !matches!(
                state,
                "device" | "unauthorized" | "offline" | "recovery" | "sideload" | "bootloader"
            ) {
                return None;
            }
            let model = fields
                .find_map(|s| s.strip_prefix("model:"))
                .unwrap_or(serial)
                .replace('_', " ");
            Some(Device {
                serial: serial.to_owned(),
                model,
                state: state.to_owned(),
            })
        })
        .collect()
}

fn package_lines(s: &str) -> Outcome<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for line in s.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let mut fields = line
            .strip_prefix("package:")
            .ok_or_else(|| format!("设备未返回应用清单。{line}"))?
            .split_whitespace();
        let id = fields.next().ok_or("包名缺失")?;
        if id.is_empty() {
            return Err("包名为空".into());
        }
        let version = fields
            .find_map(|t| t.strip_prefix("versionCode:"))
            .unwrap_or("");
        result.insert(id.to_string(), version.to_string());
    }
    Ok(result)
}

fn memory(s: &str) -> Option<(u64, u64)> {
    let value = |name: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = value("MemTotal:")?;
    let free = value("MemAvailable:")?;
    (total > 0 && free <= total).then_some((free, total))
}
fn check_late_install(was_present: bool, current: Option<&Package>) -> Outcome<()> {
    match (was_present,current){
        (false,Some(_))=>Ok(()),
        (true,Some(_))=>Err("安装等待超时。原应用还在，无法确认覆盖安装是否完成。请先核对设备上的版本。".into()),
        (_,None)=>Err("安装等待超时，尚未检测到此包。设备可能仍在等待确认，请先处理设备提示并刷新，勿重复安装。".into()),
    }
}

pub(crate) mod progress;
#[derive(Clone)]
pub(crate) struct Bridge(pub(crate) PathBuf, pub(crate) progress::Progress);
impl Bridge {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(path, Default::default())
    }
    pub(crate) fn devices(&self) -> Outcome<Vec<Device>> {
        let mut c = Command::new(&self.0);
        c.args(["devices", "-l"]);
        run(c, 18).map(|s| parse_devices(&s))
    }
    fn command(&self, device: &Device) -> Command {
        let mut c = Command::new(&self.0);
        c.args(["-s", &device.serial]);
        c
    }
    pub(crate) fn shell(&self, d: &Device, args: &[&str]) -> Outcome<String> {
        self.1.check()?;
        let mut c = self.command(d);
        c.arg("shell").args(args);
        run(c, 25)
    }
    fn user(&self, d: &Device) -> Outcome<u32> {
        self.shell(d, &["am", "get-current-user"])?
            .parse()
            .map_err(|_| "无法识别当前 Android 用户，已停止。".into())
    }
    pub(crate) fn boot_id(&self, d: &Device) -> String {
        self.shell(d, &["cat", "/proc/sys/kernel/random/boot_id"])
            .ok()
            .filter(|v| v.len() == 36 && v.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            .unwrap_or_default()
    }
    pub(crate) fn ensure_ready(&self, d: &Device) -> Outcome<()> {
        if self.shell(d, &["getprop", "sys.boot_completed"])? != "1" {
            return Err("设备仍在启动，请解锁后再次检查。".into());
        }
        Ok(())
    }
    pub(crate) fn scan(&self, d: &Device) -> Outcome<Snapshot> {
        self.1.stage(2)?;
        let user = self.user(d)?;
        let u = user.to_string();
        let q = |args: &[&str]| self.shell(d, args);
        let model = q(&["getprop", "ro.product.model"])?;
        if self.1.state().stage != 0 {
            self.access(d, user, &model, false)?;
        }
        let mut brand = q(&["getprop", "ro.product.brand"])?.to_ascii_lowercase();
        if brand.is_empty() {
            brand = q(&["getprop", "ro.product.manufacturer"])?.to_ascii_lowercase();
        }
        let api = q(&["getprop", "ro.build.version.sdk"])?;
        let mem = q(&["cat", "/proc/meminfo"]).ok().and_then(|s| memory(&s));
        self.1.stage(3)?;
        let listed = q(&["pm", "list", "packages", "--show-versioncode", "--user", &u])
            .and_then(|s| package_lines(&s))
            .or_else(|_| package_lines(&q(&["pm", "list", "packages", "--user", &u])?))?;
        self.1.count(listed.len());
        self.1.stage(4)?;
        let third = package_lines(&q(&["pm", "list", "packages", "-3", "--user", &u])?)?;
        let off = package_lines(&q(&["pm", "list", "packages", "-d", "--user", &u])?)?;
        if listed.is_empty() {
            return Err("设备返回空清单，请解锁后刷新。".into());
        }
        let mut apps = Vec::with_capacity(listed.len());
        for (id, version) in listed {
            let (fallback, group) = catalog::describe(&id);
            let batch = if brand == "huawei" { group } else { 0 };
            let rule = crate::analysis::rule(&brand, &id);
            let fallback_name =
                rule.as_ref()
                    .map(|r| r.0)
                    .unwrap_or(if group == 0 { fallback } else { "" });
            let name = if third.contains_key(&id) {
                fallback_name
            } else {
                crate::matepad::lookup(&brand, &model, &id).map_or(fallback_name, |d| d.name)
            };
            let allowed =
                !crate::analysis::critical(&id) && (third.contains_key(&id) || rule.is_some());
            apps.push(Package {
                system: !third.contains_key(&id),
                off: off.contains_key(&id),
                name,
                allowed,
                batch,
                id,
                version,
            });
        }
        apps.sort_by_key(|p| (p.system, p.batch == 0, p.batch, p.name.is_empty()));
        Ok(Snapshot {
            apps,
            model,
            api,
            brand,
            memory: mem,
            user,
        })
    }

    #[cfg(test)]
    pub(crate) fn execute(
        &self,
        d: &Device,
        user: u32,
        model: &str,
        action: &Action,
    ) -> Outcome<Snapshot> {
        self.execute_checked(d, user, model, action, None, || Ok(()))
    }
    pub(crate) fn execute_checked(
        &self,
        d: &Device,
        user: u32,
        model: &str,
        action: &Action,
        approved: Option<&Package>,
        check_archive: impl FnOnce() -> Outcome<()>,
    ) -> Outcome<Snapshot> {
        if !self.devices()?.contains(d) || d.state != "device" {
            return Err("设备已改变或未授权，请刷新。".into());
        }
        let id = action.id();
        if !valid_package(id) {
            return Err("包名不符合要求，操作已取消。".into());
        }
        let u = user.to_string();
        let q = |args: &[&str]| self.shell(d, args);
        let was_installed = loop {
            let before = self.scan(d)?;
            if before.user != user || before.model != model {
                return Err("型号或当前用户已变化，请刷新。".into());
            }
            let app = before.apps.iter().find(|p| p.id == id);
            if let Some(expected) = approved {
                if !expected.version_known() {
                    return Err("无法核实确认时的版本代码，请刷新后重试。".into());
                }
                if app != Some(expected) {
                    return Err(format!(
                        "应用版本、类型或状态与确认时不同（原版本 {}），未执行，请刷新。",
                        expected.version
                    ));
                }
            } else if matches!(action, Action::Install(..)) && app.is_some() {
                return Err("应用已安装，原确认没有授权覆盖。请刷新并重新确认。".into());
            }
            if !matches!(action, Action::Install(..)) {
                let app = app.ok_or("应用已不存在，请刷新。")?;
                if !app.can_change() || (app.system && matches!(action, Action::Uninstall(_))) {
                    return Err("受保护的系统应用，已取消。".into());
                }
                if !matches!(action, Action::Enable(_)) {
                    let keyboard = q(&[
                        "settings",
                        "--user",
                        &u,
                        "get",
                        "secure",
                        "default_input_method",
                    ])?;
                    let home = q(&[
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
                    ])?;
                    let tts = q(&[
                        "settings",
                        "--user",
                        &u,
                        "get",
                        "secure",
                        "tts_default_synth",
                    ])?;
                    let access = q(&[
                        "settings",
                        "--user",
                        &u,
                        "get",
                        "secure",
                        "enabled_accessibility_services",
                    ])?;
                    let voice = q(&[
                        "settings",
                        "--user",
                        &u,
                        "get",
                        "secure",
                        "voice_interaction_service",
                    ])?;
                    if [tts, access, voice]
                        .iter()
                        .any(|v| v.split(':').any(|s| s.split('/').next() == Some(id)))
                    {
                        return Err("受保护的朗读、辅助功能或语音服务。".into());
                    }
                    if id == BAIDU && !keyboard.contains('/') {
                        return Err("无法核实备用输入法，已跳过百度输入法。".into());
                    }
                    if keyboard.split('/').next() == Some(id)
                        || home.lines().any(|s| s.split('/').next() == Some(id))
                    {
                        return Err("请先在设备上切换默认输入法或桌面。".into());
                    }
                }
            }
            if !self.access(d, user, model, true)? {
                break app.is_some();
            }
            // Re-scan defaults and protections if the user had to unlock.
        };
        check_archive()?;
        let result = match action {
            Action::Install(path, _) => {
                if apk::inspect(path)? != id {
                    return Err("文件包名发生变化，请重新选择。".into());
                }
                let mut c = self.command(d);
                c.args(["install", "-r", "--user", &u]).arg(path);
                match run_with_deadline(c, INSTALL_WAIT_SECONDS)? {
                    Some(message) => message,
                    None => {
                        // The Android installer can outlive adb.exe. Never retry the install here.
                        let current = self.scan(d).map_err(|e| {
                            format!("安装等待超时，无法复核。请检查设备后刷新。{e}")
                        })?;
                        if current.user != user || current.model != model {
                            return Err("安装等待超时，设备或当前用户已变化，请刷新核实。".into());
                        }
                        check_late_install(
                            was_installed,
                            current.apps.iter().find(|p| p.id == id),
                        )?;
                        return Ok(current);
                    }
                }
            }
            Action::Uninstall(_) => q(&["pm", "uninstall", "--user", &u, id])?,
            Action::Disable(_) => {
                if id == BAIDU
                    && q(&["ime", "list", "-s", "--user", &u])?
                        .lines()
                        .any(|s| s == IME)
                {
                    q(&["ime", "disable", "--user", &u, IME])?;
                }
                q(&["pm", "disable-user", "--user", &u, id])?
            }
            Action::Enable(_) => {
                let msg = q(&["pm", "enable", "--user", &u, id])?;
                if id == BAIDU {
                    q(&["ime", "enable", "--user", &u, IME])?;
                    if !q(&["ime", "list", "-s", "--user", &u])?
                        .lines()
                        .any(|s| s == IME)
                    {
                        return Err("请在平板设置中检查百度输入法，未确认已加入可用键盘。".into());
                    }
                }
                msg
            }
        };
        if matches!(action, Action::Install(..) | Action::Uninstall(_))
            && !result.lines().any(|s| s.trim() == "Success")
        {
            return Err(format!("ADB 未确认操作成功。{result}"));
        }
        let after = self
            .scan(d)
            .map_err(|e| format!("已发送命令，复核失败。{e}"))?;
        if let Some(expected) = approved
            && !after.apps.iter().any(|p| {
                p.id == expected.id && p.system == expected.system && p.version == expected.version
            })
        {
            return Err("提交后应用版本或类型变化，结果未核实。".into());
        }
        if after.user != user
            || after.model != model
            || !action.verify(after.apps.iter().find(|p| p.id == id))
        {
            return Err("状态与预期不同，请刷新核实。".into());
        }
        Ok(after)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_distinguishes_first_install_from_existing_copy() {
        let app = Package {
            id: "org.example".into(),
            name: "",
            batch: 0,
            system: false,
            off: false,
            version: "1".into(),
            allowed: true,
        };
        assert!(check_late_install(false, Some(&app)).is_ok());
        assert!(check_late_install(true, Some(&app)).is_err());
        assert!(check_late_install(false, None).is_err());
        assert!(check_late_install(true, None).is_err());
    }
    #[test]
    fn devices_with_state() {
        let d = parse_devices(
            "List of devices attached\r\nxyz device model:MRX_W09 transport_id:2\r\nabc unauthorized\nemulator-5554 offline",
        );
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].model, "MRX W09");
        assert_eq!(d[1].state, "unauthorized");
    }
    #[test]
    fn strict_ids() {
        for s in ["", "x;echo", "foo..bar", "-r", "abc\nfoo", "a b", "a.b&c"] {
            assert!(!valid_package(s));
        }
        for s in ["android", "com.foo_2.game", "com.android.SystemUI"] {
            assert!(valid_package(s));
        }
    }
    #[test]
    fn failure_overrides_exit_code() {
        assert!(handle_output(true, "Failure [DELETE_FAILED_INTERNAL_ERROR]", "").is_err());
        assert!(handle_output(false, "", "offline").is_err());
    }
    #[test]
    fn exact_list() {
        let p = package_lines("package:com.app.beta versionCode:42\r\npackage:com.hello").unwrap();
        assert_eq!(p["com.app.beta"], "42");
        assert!(!p.contains_key("com.app"));
        assert!(package_lines("Unknown option").is_err());
    }
    #[test]
    fn unique_targets() {
        let ids: std::collections::BTreeSet<_> = catalog::GROUPS.iter().map(|t| t.0).collect();
        assert_eq!(ids.len(), 25);
        assert!(ids.iter().all(|s| valid_package(s)));
    }
    #[test]
    fn parsed_memory() {
        assert_eq!(
            memory("MemTotal: 4096 kB\nMemAvailable: 1024 kB"),
            Some((1024, 4096))
        );
    }
}
