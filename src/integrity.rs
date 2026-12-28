//! Local corruption detection. Existing archives are enrolled only after semantic validation.
use crate::command::Outcome;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

pub(crate) const SNAPSHOT: u64 = 32 * 1024 * 1024;
pub(crate) const HISTORY: u64 = 64 * 1024 * 1024;

pub(crate) fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("档案不是普通文件"));
    }
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::other("档案超过安全读取上限，请备份并检查文件。"));
    }
    Ok(data)
}
pub(crate) fn text(path: &Path) -> io::Result<String> {
    String::from_utf8(read(path, 4 * 1024 * 1024)?).map_err(io::Error::other)
}

pub(crate) fn create(path: &Path, bytes: &[u8]) -> Outcome<()> {
    let write = || -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(path) {
            Ok(_) => Ok(()),
            Err(e)
                if e.error.kind() == io::ErrorKind::AlreadyExists
                    && read(path, bytes.len() as u64)? == bytes =>
            {
                Ok(())
            }
            Err(e) => Err(e.error),
        }
    };
    write().map_err(|e| format!("无法保存本机校验记录。{e}"))
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(crate) fn evidence(path: &Path) -> Outcome<bool> {
    for ext in ["sha256", "sealed"] {
        if path
            .with_added_extension(ext)
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn check(path: &Path, bytes: &[u8], enroll: bool) -> Outcome<()> {
    let sum = path.with_added_extension("sha256");
    let marker = path.with_added_extension("sealed");
    let expected = digest(bytes);
    if enroll && !evidence(path)? {
        create(&sum, expected.as_bytes())?;
    }
    if read(&sum, 64).ok().as_deref() != Some(expected.as_bytes()) {
        return Err("首次快照或迁移记录校验失败，请从备份恢复原文件及配套校验记录。".into());
    }
    if enroll && !marker.try_exists().map_err(|e| e.to_string())? {
        create(&marker, b"1")?;
    }
    if read(&marker, 1).ok().as_deref() != Some(b"1") {
        return Err("首次快照校验标记缺失或损坏。".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_reseal_different_content_or_missing_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("first.json");
        check(&path, b"original", true).unwrap();
        assert!(check(&path, b"changed", true).is_err());
        check(&path, b"original", false).unwrap();
        fs::remove_file(path.with_added_extension("sha256")).unwrap();
        assert!(check(&path, b"changed", true).is_err());
        fs::write(&path, b"12345").unwrap();
        assert!(read(&path, 4).is_err());
    }
}
