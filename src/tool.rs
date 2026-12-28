//! Only an approved, pinned tool can create commands for the device transports.
mod details;
#[cfg(test)]
mod tests;

use crate::{app_paths, command::Outcome};
use gpui_kit::{AppContext, AsyncWindowContext, PromptButton, PromptLevel};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    sync::Arc,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, GetDriveTypeW,
    GetFileInformationByHandle,
};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Adb,
    Hdc,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Adb => "ADB",
            Self::Hdc => "HDC",
        }
    }
    fn exe(self) -> &'static str {
        match self {
            Self::Adb => "adb.exe",
            Self::Hdc => "hdc.exe",
        }
    }
    #[cfg(test)]
    fn companions(self) -> &'static [&'static str] {
        match self {
            Self::Adb => &["AdbWinApi.dll", "AdbWinUsbApi.dll", "libwinpthread-1.dll"],
            Self::Hdc => &["libusb_shared.dll", "libwinpthread-1.dll"],
        }
    }

    fn candidates(self) -> Vec<(&'static str, PathBuf)> {
        let mut paths = Vec::new();
        match self {
            Self::Adb => {
                for key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
                    if let Some(root) = env::var_os(key) {
                        paths.push((key, PathBuf::from(root).join("platform-tools/adb.exe")));
                    }
                }
                if let Some(local) = env::var_os("LOCALAPPDATA") {
                    paths.push((
                        "Android SDK",
                        PathBuf::from(local).join("Android/Sdk/platform-tools/adb.exe"),
                    ));
                }
                paths.push((
                    "Android SDK",
                    PathBuf::from(r"C:\Android\Sdk\platform-tools\adb.exe"),
                ));
            }
            Self::Hdc => {
                for root in [
                    r"C:\HarmonyOS\DevEco Studio",
                    r"C:\Program Files\Huawei\DevEco Studio",
                ] {
                    paths.push((
                        "DevEco Studio",
                        Path::new(root).join("sdk/default/openharmony/toolchains/hdc.exe"),
                    ));
                }
            }
        }
        if let Some(value) = env::var_os("PATH") {
            let cwd = env::current_dir().ok();
            let app = env::current_exe().ok();
            for dir in env::split_paths(&value) {
                if [cwd.as_deref(), app.as_deref().and_then(Path::parent)]
                    .into_iter()
                    .flatten()
                    .any(|p| {
                        p.components()
                            .map(|c| c.as_os_str().to_ascii_lowercase())
                            .eq(dir.components().map(|c| c.as_os_str().to_ascii_lowercase()))
                    })
                {
                    continue;
                }
                paths.push(("PATH", dir.join(self.exe())));
            }
        }
        paths
    }

    fn discover(self, manual: Option<PathBuf>) -> Outcome<Candidate> {
        self.select(manual, app_paths::configured_path(self.name()), || {
            self.candidates()
        })
    }

    fn select(
        self,
        manual: Option<PathBuf>,
        configured: Option<PathBuf>,
        fallback: impl FnOnce() -> Vec<(&'static str, PathBuf)>,
    ) -> Outcome<Candidate> {
        if let Some(path) = manual {
            return Candidate::open(self, path, "手动选择");
        }
        if let Some(path) = configured {
            return Candidate::open(self, path, "环境变量")
                .map_err(|e| format!("{} 路径配置无效，{e}", self.name()));
        }
        for (source, path) in fallback() {
            if local_path(&path, self.exe()).is_ok() && path.is_file() {
                return Candidate::open(self, path, source);
            }
        }
        Err(format!(
            "找不到安全的 {}，请设置 PRUNEBENCH_{} 指向本机 SDK 的完整路径。",
            self.exe(),
            self.name()
        ))
    }
}

// Validate lexical components and each existing ancestor before accessing its children.
fn local_path(path: &Path, name: &str) -> Outcome<()> {
    let invalid = || format!("请选择本机磁盘上无链接的绝对路径，文件名须为 {name}。");
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(invalid());
    };
    let raw = path.to_str().ok_or_else(invalid)?;
    if !path.is_absolute() || !path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
        || raw[2..].contains(':') || raw.ends_with(['\\','/'])
        || raw.split(['\\','/']).any(|part| part.ends_with(['.', ' ']))
        || raw.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return Err(invalid());
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated UTF-16 drive root. Removable, fixed and RAM disks only.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
        return Err(invalid());
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let meta = fs::symlink_metadata(&current).map_err(|e| format!("无法检查 {name}，{e}"))?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid());
        }
    }
    Ok(())
}

fn check_exe(f: &mut File) -> io::Result<()> {
    let invalid = || io::Error::other("文件不是 Windows 可执行程序");
    let mut dos = [0; 64];
    f.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    f.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 26];
    f.read_exact(&mut pe)?;
    if &pe[..4] != b"PE\0\0"
        || pe[22] & 2 == 0
        || pe[23] & 0x20 != 0
        || !matches!(&pe[24..], [0x0b, 1] | [0x0b, 2])
    {
        return Err(invalid());
    }
    f.rewind()
}

pub(crate) fn digest(f: &mut File) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = [0; 32768];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file remains open and info is a writable Win32 structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    path: PathBuf,
    sha256: String,
    libraries: Vec<(String, String)>,
}

struct Candidate {
    kind: Kind,
    source: &'static str,
    record: Record,
    // Deny writes and deletes throughout approval and all commands, including device scans.
    files: Vec<File>,
}
impl Candidate {
    fn open(kind: Kind, path: PathBuf, source: &'static str) -> Outcome<Self> {
        local_path(&path, kind.exe())?;
        let path = PathBuf::from(path.to_str().unwrap().replace('/', "\\"));
        let mut files = vec![];
        let mut pin = |p: &Path, exe: bool| -> io::Result<String> {
            let mut f = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(p)?;
            if !f.metadata()?.is_file() {
                return Err(io::Error::other("不是普通文件"));
            }
            if exe {
                check_exe(&mut f)?;
            }
            let hash = digest(&mut f)?;
            files.push(f);
            Ok(hash)
        };
        let sha256 = pin(&path, true).map_err(|e| format!("无法验证 {}，{e}", kind.exe()))?;
        let mut libraries = vec![];
        for name in library_names(&path)? {
            let dll = path.with_file_name(&name);
            local_path(&dll, &name)?;
            let hash = pin(&dll, false).map_err(|e| format!("无法验证 {name}，{e}"))?;
            libraries.push((name, hash));
        }
        Ok(Self {
            kind,
            source,
            record: Record {
                path,
                sha256,
                libraries,
            },
            files,
        })
    }

    fn trusted(&self, store: &Path) -> bool {
        crate::integrity::read(store, 1024 * 1024)
            .ok()
            .and_then(|s| serde_json::from_slice::<Record>(&s).ok())
            .as_ref()
            == Some(&self.record)
    }

    fn approve(self, store: &Path, confirmed: bool) -> Outcome<Tool> {
        if !confirmed {
            return Err(format!("已取消使用 {}，刷新可重新检查。", self.kind.name()));
        }
        let tool = Tool(Arc::new(self), Some(store.to_owned()));
        tool.verify()?;
        let save = || -> io::Result<()> {
            let dir = store.parent().unwrap();
            fs::create_dir_all(dir)?;
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut temp, &tool.0.record)?;
            temp.flush()?;
            temp.persist(store)?;
            Ok(())
        };
        save().map_err(|e| format!("无法保存工具确认记录，已停止。{e}"))?;
        Ok(tool)
    }
}

fn library_names(exe: &Path) -> Outcome<Vec<String>> {
    let mut names = Vec::new();
    let dir = exe.parent().ok_or("工具目录不可用")?;
    let invalid = || "请将调试工具放在独立的 SDK 目录中。".to_string();
    if dir.parent().is_none()
        || !matches!(fs::symlink_metadata(exe.with_extension("exe.local")),Err(e) if e.kind()==io::ErrorKind::NotFound)
    {
        return Err(invalid());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            if names.len() >= 256 {
                return Err(invalid());
            }
            names.push(
                path.file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(invalid)?
                    .to_owned(),
            );
        }
    }
    names.sort();
    Ok(names)
}

fn system_directory() -> Outcome<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = [0u16; 512];
    // SAFETY: buf is writable up to the supplied UTF-16 capacity.
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    if n == 0 || n >= buf.len() {
        return Err("无法定位 Windows 系统目录。".into());
    }
    Ok(std::ffi::OsString::from_wide(&buf[..n]).into())
}

#[derive(Clone)]
pub(crate) struct Tool(Arc<Candidate>, Option<PathBuf>);
impl Tool {
    pub(crate) fn path(&self) -> &Path {
        &self.0.record.path
    }

    fn verify(&self) -> Outcome<()> {
        let candidate = &self.0;
        let changed = || {
            format!(
                "{} 或配套文件已变化，请重新打开剪枝台并核对 SDK。",
                candidate.kind.name()
            )
        };
        let mut files = candidate.files.iter();
        let mut check = |path: &Path, name: &str| -> Outcome<()> {
            local_path(path, name)?;
            let pinned = files.next().ok_or_else(changed)?;
            let current = File::open(path).map_err(|_| changed())?;
            if identity(pinned).map_err(|_| changed())?
                != identity(&current).map_err(|_| changed())?
            {
                return Err(changed());
            }
            Ok(())
        };
        check(self.path(), candidate.kind.exe())?;
        let names = library_names(self.path())?;
        if !names
            .iter()
            .eq(candidate.record.libraries.iter().map(|(n, _)| n))
        {
            return Err(changed());
        }
        for name in names {
            check(&self.path().with_file_name(&name), &name)?;
        }
        Ok(())
    }

    pub(crate) fn approved(&self) -> bool {
        self.1.as_ref().is_none_or(|p| self.0.trusted(p))
    }
    pub(crate) fn command(&self) -> Outcome<Command> {
        if !self.approved() {
            return Err("工具信任已撤销或记录已改变，请刷新重新确认。".into());
        }
        self.verify()?;
        let mut cmd = Command::new(self.path());
        let dir = self.path().parent().unwrap();
        let sys = system_directory()?;
        let win = sys.parent().ok_or("无法定位 Windows 目录。")?;
        cmd.current_dir(dir).env_clear();
        for name in [
            "USERPROFILE",
            "USERNAME",
            "HOMEDRIVE",
            "HOMEPATH",
            "LOCALAPPDATA",
            "APPDATA",
            "PROGRAMDATA",
            "TEMP",
            "TMP",
            "PATHEXT",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "ADB_VENDOR_KEYS",
            "ANDROID_USER_HOME",
            "ANDROID_SDK_HOME",
            "ANDROID_HOME",
            "ANDROID_SDK_ROOT",
            "HDC_SERVER_PORT",
            "ANDROID_ADB_SERVER_PORT",
            "LANG",
        ] {
            if let Some(value) = env::var_os(name) {
                cmd.env(name, value);
            }
        }
        cmd.env("SystemRoot", win)
            .env("windir", win)
            .env("ComSpec", sys.join("cmd.exe"))
            .env(
                "PATH",
                env::join_paths([dir, sys.as_path(), win]).map_err(|e| e.to_string())?,
            );
        Ok(cmd)
    }

    #[cfg(test)]
    pub(crate) fn fixture(kind: Kind, path: PathBuf) -> Self {
        Self(Arc::new(Candidate::open(kind, path, "test").unwrap()), None)
    }
    #[cfg(test)]
    pub(crate) fn saved(kind: Kind) -> Outcome<Self> {
        let candidate = kind.discover(None)?;
        let store = store_path(kind)?;
        if !candidate.trusted(&store) {
            return Err("请先在界面确认 SDK 工具。".into());
        }
        Ok(Self(Arc::new(candidate), Some(store)))
    }
}

fn store_path(kind: Kind) -> Outcome<PathBuf> {
    Ok(app_paths::data_dir()
        .map_err(|e| e.to_string())?
        .join(format!("trusted-{}.json", kind.name())))
}

// Windows task dialogs truncate unbroken strings. Keep every character visible.
fn prompt_path(path: &Path) -> String {
    let mut text = String::new();
    let mut width = 0;
    const MAX_WIDTH: usize = 40;
    let cells = |c: char| if c.is_ascii() { 1 } else { 2 };
    for component in path.to_string_lossy().split_inclusive('\\') {
        if width > 0 && width + component.chars().map(cells).sum::<usize>() > MAX_WIDTH {
            text.push('\n');
            width = 0;
        }
        for c in component.chars() {
            if width + cells(c) > MAX_WIDTH {
                text.push('\n');
                width = 0;
            }
            text.push(c);
            width += cells(c);
        }
    }
    text
}

pub(crate) fn manage(kind: Kind, w: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let saved = store_path(kind).ok().and_then(|path| {
        let bytes = crate::integrity::read(&path, 1024 * 1024).ok()?;
        let record: Record = serde_json::from_slice(&bytes).ok()?;
        Some((path, bytes, record))
    });
    let Some((path, bytes, record)) = saved else {
        let answer = w.prompt(
            PromptLevel::Info,
            &format!("{} 尚未保存有效的信任记录", kind.name()),
            Some("连接对应设备时可重新确认。"),
            &["关闭"],
            cx,
        );
        w.spawn(cx, async move |_| {
            let _ = answer.await;
        })
        .detach();
        return;
    };
    let hash = record.sha256;
    let detail = format!(
        "{}\n\n程序 SHA-256\n{}\n\n已记录 {} 个 DLL。撤销后会阻止后续命令，请刷新重新确认。",
        prompt_path(&record.path),
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            format!("{}\n{}", &hash[..32], &hash[32..])
        } else {
            "记录异常".into()
        },
        record.libraries.len()
    );
    let answer = w.prompt(
        PromptLevel::Warning,
        &format!("{} 工具信任管理", kind.name()),
        Some(&detail),
        &[
            PromptButton::Cancel("保留".into()),
            PromptButton::new("撤销信任"),
        ],
        cx,
    );
    w.spawn(cx, async move |cx| {
        if matches!(answer.await, Ok(1)) {
            let msg = if crate::integrity::read(&path, 1024 * 1024).ok() == Some(bytes)
                && fs::remove_file(&path).is_ok()
            {
                "已撤销，请刷新重新确认。"
            } else {
                "记录已变化或无法删除，请检查本机数据目录。"
            };
            if let Ok(rx) = cx.update(|w, cx| w.prompt(PromptLevel::Info, msg, None, &["关闭"], cx))
            {
                let _ = rx.await;
            }
        }
    })
    .detach();
}

pub(crate) async fn connect(
    kind: Kind,
    manual: Option<PathBuf>,
    cx: &mut AsyncWindowContext,
) -> Outcome<Tool> {
    let (candidate, store, trusted, info) = cx
        .background_spawn(async move {
            let candidate = kind.discover(manual)?;
            let store = store_path(kind)?;
            let trusted = candidate.trusted(&store);
            let info = if trusted {
                String::new()
            } else {
                details::describe(&candidate.record.path)
            };
            Ok::<_, String>((candidate, store, trusted, info))
        })
        .await?;
    if trusted {
        return Ok(Tool(Arc::new(candidate), Some(store)));
    }
    let msg = format!("是否信任并运行 {}？", kind.exe());
    let (first, last) = candidate.record.sha256.split_at(32);
    let detail = format!(
        "首次使用或工具路径、文件已变化。请确认整个目录来自官方 SDK，来源不明请取消。\n\n来源 · {}\n{}\n{info}\n\n程序 SHA-256\n{first}\n{last}\n\n确认后记住此路径、程序及同目录 {} 个 DLL 的指纹。",
        candidate.source,
        prompt_path(&candidate.record.path),
        candidate.record.libraries.len()
    );
    let answer = cx
        .update(|window, cx| {
            window.prompt(
                PromptLevel::Warning,
                &msg,
                Some(&detail),
                &[
                    PromptButton::Cancel("取消".into()),
                    PromptButton::new("信任并使用"),
                ],
                cx,
            )
        })
        .map_err(|e| e.to_string())?;
    let confirmed = matches!(answer.await, Ok(1));
    cx.background_spawn(async move { candidate.approve(&store, confirmed) })
        .await
}
