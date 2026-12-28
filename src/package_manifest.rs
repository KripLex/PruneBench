//! Read only the root manifest. Never extract package contents to disk.
use crate::command::Outcome;
use std::{fs::File, io::Read, path::Path};
use zip::{ZipArchive, ZipReadOptions, result::ZipError};

#[derive(Debug)]
pub(crate) struct Staged {
    // Drop the handle before removing the temporary directory.
    _pin: File,
    _dir: tempfile::TempDir,
    pub source: std::path::PathBuf,
    pub path: std::path::PathBuf,
    sha256: String,
}

impl Staged {
    pub fn prepare(source: &Path, ext: &str) -> Outcome<std::sync::Arc<Self>> {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        if !source
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
            || !source.is_file()
        {
            return Err(format!("请选择单个 .{ext} 文件。"));
        }
        let stage = || -> std::io::Result<Self> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join(format!("entry.{ext}"));
            let mut input = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(source)?;
            let mut output = File::create_new(&path)?;
            std::io::copy(&mut input, &mut output)?;
            drop(output);
            let mut pin = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)?;
            let sha256 = crate::tool::digest(&mut pin)?;
            Ok(Self {
                _pin: pin,
                _dir: dir,
                source: source.to_owned(),
                path,
                sha256,
            })
        };
        stage()
            .map(std::sync::Arc::new)
            .map_err(|e| format!("无法创建安装包副本。{e}"))
    }
    pub fn verify(&self) -> Outcome<()> {
        let mut f = File::open(&self.path).map_err(|e| e.to_string())?;
        if crate::tool::digest(&mut f).map_err(|e| e.to_string())? != self.sha256 {
            return Err("安装包内容变化，已停止安装。".into());
        }
        Ok(())
    }
}

const LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) fn read(path: &Path, kind: &str, name: &str) -> Outcome<Vec<u8>> {
    let file = File::open(path).map_err(|e| format!("无法读取 {kind}，{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|_| format!("无法打开 {kind} 压缩包。"))?;
    // Check the selected local header against the directory, including duplicate names.
    // Other entries may be aligned or signed and do not need to be decompressed.
    let options = ZipReadOptions::new().enforce_header_consistency(true);
    let entry = archive
        .by_name_with_options(name, options)
        .map_err(|err| match err {
            ZipError::FileNotFound => format!("{kind} 缺少 {name}。"),
            _ => format!("无法读取 {kind} 的 {name}，请检查安装包是否完整且未加密。"),
        })?;
    if !entry.is_file() || entry.encrypted() {
        return Err(format!("{kind} 的 {name} 必须是未加密的普通文件。"));
    }
    let declared = entry.size();
    if declared > LIMIT {
        return Err(format!("{kind} 清单超过 4 MiB。"));
    }
    // Do not trust the declared size for allocation or as the sole read limit.
    let mut bytes = Vec::new();
    entry
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("无法解压或校验 {kind} 清单。"))?;
    if bytes.len() as u64 != declared {
        return Err(format!("{kind} 清单长度与声明不符。"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    const NAME: &str = "module.json";

    fn stored(name: &str, contents: &[u8]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(name, options).unwrap();
        zip.write_all(contents).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn inspect(bytes: &[u8]) -> Outcome<Vec<u8>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry.hap");
        std::fs::write(&path, bytes).unwrap();
        read(&path, "HAP", NAME)
    }

    #[test]
    fn rejects_mismatched_local_name_and_bad_crc() {
        let mut archive = stored(NAME, b"sample");
        let offset = archive
            .windows(NAME.len())
            .position(|s| s == NAME.as_bytes())
            .unwrap();
        archive[offset] = b'M';
        assert!(inspect(&archive).is_err());

        let mut archive = stored(NAME, b"sample");
        let payload = archive.windows(6).position(|s| s == b"sample").unwrap();
        archive[payload] ^= 1;
        assert!(inspect(&archive).is_err());
    }

    #[test]
    fn requires_a_regular_root_manifest() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.add_symlink(NAME, "other.json", SimpleFileOptions::default())
            .unwrap();
        assert!(inspect(&zip.finish().unwrap().into_inner()).is_err());
        assert!(inspect(&stored("nested/module.json", b"{}")).is_err());
        assert!(inspect(b"truncated").is_err());
    }

    #[test]
    fn rejects_duplicate_manifest_names() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in [NAME, "Module.json"] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"{}").unwrap();
        }
        let mut bytes = zip.finish().unwrap().into_inner();
        // ZipWriter normally prevents duplicate names. Make the two test entries identical.
        for i in 0..=bytes.len() - NAME.len() {
            if bytes[i..].starts_with(b"Module.json") {
                bytes[i] = b'm';
            }
        }
        assert!(inspect(&bytes).is_err());
    }

    #[test]
    fn manifest_limit_is_inclusive_and_applies_to_decompressed_bytes() {
        for size in [LIMIT, LIMIT + 1] {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file(NAME, options).unwrap();
            zip.write_all(&vec![b' '; size as usize]).unwrap();
            let archive = zip.finish().unwrap().into_inner();
            let result = inspect(&archive);
            if size == LIMIT {
                assert_eq!(result.unwrap().len(), LIMIT as usize);
            } else {
                assert!(result.unwrap_err().contains("4 MiB"));
            }
        }
    }
}
