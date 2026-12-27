//! Keep all stores on one data root for the entire process, including upgrades.
use std::{
    env, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

fn choose_root(local: &Path) -> io::Result<PathBuf> {
    let current = local.join("PruneBench");
    let legacy = local.join("DroidDesk");
    if !current.try_exists()? && legacy.try_exists()? {
        Ok(legacy)
    } else {
        Ok(current)
    }
}

pub(crate) fn data_dir() -> io::Result<PathBuf> {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    if let Some(path) = ROOT.get() {
        return Ok(path.clone());
    }
    let local = env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("找不到本机应用目录"))?;
    let path = choose_root(Path::new(&local))?;
    Ok(ROOT.get_or_init(|| path).clone())
}

pub(crate) fn configured_path(key: &str) -> Option<PathBuf> {
    env::var_os(format!("PRUNEBENCH_{key}"))
        .or_else(|| env::var_os(format!("DROIDDESK_{key}")))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installations_use_a_single_root_without_copying_or_overwriting_archives() {
        let temp = tempfile::tempdir().unwrap();
        let local = temp.path();
        let old = local.join("DroidDesk");
        let new = local.join("PruneBench");
        assert_eq!(choose_root(local).unwrap(), new);
        std::fs::create_dir_all(old.join("hdc")).unwrap();
        std::fs::write(old.join("appearance.json"), b"{}").unwrap();
        assert_eq!(choose_root(local).unwrap(), old);
        assert!(!new.exists());
        std::fs::create_dir(&new).unwrap();
        assert_eq!(choose_root(local).unwrap(), new);
        assert_eq!(std::fs::read(old.join("appearance.json")).unwrap(), b"{}");
        assert!(!new.join("appearance.json").exists());
    }
}
