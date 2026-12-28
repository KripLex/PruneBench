//! Only an approved, pinned tool can create commands for the device transports.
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

fn digest(f: &mut File) -> io::Result<String> {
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
        for &name in kind.companions() {
            let dll = path.with_file_name(name);
            if present(&dll)? {
                local_path(&dll, name)?;
                libraries.push((
                    name.into(),
                    pin(&dll, false).map_err(|e| format!("无法验证 {name}，{e}"))?,
                ));
            }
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
        fs::read(store)
            .ok()
            .and_then(|s| serde_json::from_slice::<Record>(&s).ok())
            .as_ref()
            == Some(&self.record)
    }

    fn approve(self, store: &Path, confirmed: bool) -> Outcome<Tool> {
        if !confirmed {
            return Err(format!("已取消使用 {}，刷新可重新检查。", self.kind.name()));
        }
        let tool = Tool(Arc::new(self));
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

fn present(path: &Path) -> Outcome<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

#[derive(Clone)]
pub(crate) struct Tool(Arc<Candidate>);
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
        for &name in candidate.kind.companions() {
            let path = self.path().with_file_name(name);
            let expected = candidate.record.libraries.iter().any(|(n, _)| n == name);
            if present(&path)? != expected {
                return Err(changed());
            }
            if expected {
                check(&path, name)?;
            }
        }
        Ok(())
    }

    pub(crate) fn command(&self) -> Outcome<Command> {
        self.verify()?;
        let mut cmd = Command::new(self.path());
        cmd.current_dir(self.path().parent().unwrap());
        Ok(cmd)
    }

    #[cfg(test)]
    pub(crate) fn fixture(kind: Kind, path: PathBuf) -> Self {
        Self(Arc::new(Candidate::open(kind, path, "test").unwrap()))
    }
    #[cfg(test)]
    pub(crate) fn saved(kind: Kind) -> Outcome<Self> {
        let candidate = kind.discover(None)?;
        let store = store_path(kind)?;
        if !candidate.trusted(&store) {
            return Err("请先在界面确认 SDK 工具。".into());
        }
        Ok(Self(Arc::new(candidate)))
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

pub(crate) async fn connect(
    kind: Kind,
    manual: Option<PathBuf>,
    cx: &mut AsyncWindowContext,
) -> Outcome<Tool> {
    let (candidate, store, trusted) = cx
        .background_spawn(async move {
            let candidate = kind.discover(manual)?;
            let store = store_path(kind)?;
            let trusted = candidate.trusted(&store);
            Ok::<_, String>((candidate, store, trusted))
        })
        .await?;
    if trusted {
        return Ok(Tool(Arc::new(candidate)));
    }
    let msg = format!("是否信任并运行 {}？", kind.exe());
    let (first, last) = candidate.record.sha256.split_at(32);
    let detail = format!(
        "首次使用或工具路径、文件已变化。请确认整个目录来自官方 SDK，来源不明请取消。\n\n来源 · {}\n{}\n\n程序 SHA-256\n{first}\n{last}\n\n确认后将记住此路径、程序和配套库的指纹。",
        candidate.source,
        prompt_path(&candidate.record.path)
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
