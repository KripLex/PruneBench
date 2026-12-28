use super::*;

// Minimal header for trust tests only. No test here starts the candidate.
fn fixture(dir: &Path, kind: Kind) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(kind.exe());
    let mut data = [0u8; 128];
    data[..2].copy_from_slice(b"MZ");
    data[60] = 64;
    data[64..66].copy_from_slice(b"PE");
    data[86] = 2;
    data[88..90].copy_from_slice(&[11, 2]);
    fs::write(&path, data).unwrap();
    path
}

#[test]
fn long_unicode_prompt_path_preserves_all_characters() {
    let path = r"C:\开发工具\DevEco Studio\sdk\default\openharmony\toolchains\hdc.exe";
    let wrapped = prompt_path(Path::new(path));
    assert!(wrapped.lines().count() >= 2);
    assert!(wrapped.ends_with("hdc.exe"));
    let adb = r"C:\Android\Sdk\platform-tools\adb.exe";
    assert_eq!(prompt_path(Path::new(adb)), adb);
    assert_eq!(wrapped.replace('\n', ""), path);
}

#[test]
fn rejects_ambiguous_or_nonlocal_tool_names() {
    for path in [
        "adb.exe",
        r"C:adb.exe",
        r"\adb.exe",
        r"\\server\share\adb.exe",
        r"\\?\C:\SDK\adb.exe",
        r"\\.\C:\SDK\adb.exe",
        r"C:\a.exe:adb.exe",
        r"C:\SDK\..\adb.exe",
        r"C:\SDK.\adb.exe",
        r"C:\SDK \adb.exe",
        "C:\\sdk\u{202e}\\adb.exe",
        r"C:\SDK\adb.exe.bat",
        r"C:\SDK\hdc.exe",
    ] {
        assert!(
            local_path(Path::new(path), "adb.exe")
                .unwrap_err()
                .contains("绝对路径"),
            "{path}"
        );
    }
}

#[test]
fn rejects_non_programs_and_dll_headers() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), Kind::Hdc);
    let mut data = fs::read(&path).unwrap();
    data[87] = 0x20;
    for invalid in [&data[..], b"MZ".as_slice(), b"text".as_slice()] {
        fs::write(&path, invalid).unwrap();
        assert!(Kind::Hdc.discover(Some(path.clone())).is_err());
    }
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(Kind::Hdc.discover(Some(path)).is_err());
}

#[test]
fn explicit_precedence_and_failed_override_never_fall_through() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [Kind::Adb, Kind::Hdc] {
        let sdk = fixture(&dir.path().join("官方 SDK"), kind);
        let other = fixture(&dir.path().join("other"), kind);
        let never = || panic!("should not search PATH");
        assert!(kind.select(None, Some("missing".into()), never).is_err());
        assert_eq!(
            kind.select(Some(sdk.clone()), Some(other.clone()), never)
                .unwrap()
                .record
                .path,
            sdk
        );
        assert_eq!(
            kind.select(None, Some(other.clone()), never)
                .unwrap()
                .record
                .path,
            other
        );
        let selected = kind
            .select(None, None, || vec![("SDK", sdk.clone()), ("PATH", other)])
            .unwrap();
        assert_eq!(selected.record.path, sdk);
        let candidates = kind.candidates();
        assert!(
            candidates
                .iter()
                .skip_while(|(s, _)| *s != "PATH")
                .all(|(s, _)| *s == "PATH")
        );
        assert_ne!(candidates[0].0, "PATH");
    }
}

#[test]
fn cancel_or_broken_record_never_grants_trust() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), Kind::Hdc);
    let store = dir.path().join("trust.json");
    let candidate = Kind::Hdc.discover(Some(path.clone())).unwrap();
    assert!(!candidate.trusted(&store));
    assert!(candidate.approve(&store, false).is_err());
    assert!(!store.exists());
    fs::write(&store, b"invalid JSON").unwrap();
    assert!(!Kind::Hdc.discover(Some(path)).unwrap().trusted(&store));
}

#[test]
fn approval_is_bound_to_path_exe_and_companion_hashes() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [Kind::Adb, Kind::Hdc] {
        let path = fixture(&dir.path().join(kind.name()), kind);
        let other = fixture(&dir.path().join("other"), kind);
        let dll = path.with_file_name(kind.companions()[0]);
        fs::write(&dll, b"a").unwrap();
        fs::write(other.with_file_name(kind.companions()[0]), b"a").unwrap();
        let store = dir.path().join("trust.json");
        let open = || kind.discover(Some(path.clone())).unwrap();
        drop(open().approve(&store, true).unwrap());
        assert!(open().trusted(&store));
        assert!(!kind.discover(Some(other)).unwrap().trusted(&store));
        fs::write(&dll, b"b").unwrap();
        assert!(!open().trusted(&store));
        fs::write(&dll, b"a").unwrap();
        assert!(open().trusted(&store));
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"change")
            .unwrap();
        assert!(!open().trusted(&store));
        drop(open().approve(&store, true).unwrap());
        assert!(open().trusted(&store));
        fs::remove_file(&dll).unwrap();
        assert!(!open().trusted(&store));
    }
}

#[test]
fn revocation_and_unlisted_dll_changes_stop_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fixture(tmp.path(), Kind::Adb);
    let store = tmp.path().join("approval.json");
    let tool = Kind::Adb
        .discover(Some(exe))
        .unwrap()
        .approve(&store, true)
        .unwrap();
    let cmd = tool.command().unwrap();
    let path = cmd
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .unwrap()
        .1
        .unwrap();
    assert_eq!(env::split_paths(path).count(), 3);
    let dll = tmp.path().join("extra.DLL");
    fs::write(&dll, b"sample").unwrap();
    assert!(tool.command().is_err());
    fs::remove_file(dll).unwrap();
    assert!(tool.command().is_ok());
    fs::remove_file(store).unwrap();
    assert!(tool.command().is_err());
}

#[test]
fn commands_pin_files_use_sdk_workdir_and_recheck_new_dlls() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), Kind::Adb);
    let dll = dir.path().join("AdbWinApi.dll");
    fs::write(&dll, b"library").unwrap();
    let tool = Tool::fixture(Kind::Adb, path.clone());
    let command = tool.command().unwrap();
    assert_eq!(command.get_program(), path);
    assert_eq!(command.get_current_dir(), Some(dir.path()));
    for file in [&path, &dll] {
        assert!(OpenOptions::new().write(true).open(file).is_err());
    }
    fs::write(dir.path().join("AdbWinUsbApi.dll"), b"new").unwrap();
    assert!(tool.command().is_err());
    drop(tool);
    assert!(OpenOptions::new().write(true).open(&path).is_ok());
}
