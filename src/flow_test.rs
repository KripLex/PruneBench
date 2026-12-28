use super::adb::{Action, Bridge};
use std::{fs, io::Write, path::Path, process::Command};

fn android_manifest() -> Vec<u8> {
    let mut pool = vec![0u8; 48];
    pool[0] = 1;
    pool[2] = 28;
    pool[8] = 5;
    pool[17] = 1;
    pool[20] = 48;
    for (i, s) in [
        "manifest",
        "package",
        "com.example.demo",
        "versionCode",
        "http://schemas.android.com/apk/res/android",
    ]
    .iter()
    .enumerate()
    {
        pool[28 + 4 * i] = (pool.len() - 48) as u8;
        pool.extend([s.len() as u8, s.len() as u8]);
        pool.extend(s.bytes());
        pool.push(0);
    }
    pool[4] = pool.len() as u8;
    let mut root = vec![0u8; 76];
    root[0..3].copy_from_slice(&[2, 1, 16]);
    root[4] = 76;
    root[24] = 20;
    root[26] = 20;
    root[28] = 2;
    root[36..40].fill(255);
    root[40] = 1;
    root[44] = 2;
    root[48] = 8;
    root[51] = 3;
    root[52] = 2;
    root[56] = 4;
    root[60] = 3;
    root[68] = 8;
    root[71] = 0x10;
    root[72] = 42;
    let mut xml = vec![3, 0, 8, 0, 0, 0, 0, 0];
    xml.extend(pool);
    xml.extend(root);
    let len = xml.len() as u32;
    xml[4..8].copy_from_slice(&len.to_le_bytes());
    xml
}

fn test_archive(path: &Path) {
    let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
    z.start_file(
        "AndroidManifest.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    z.write_all(&android_manifest()).unwrap();
    z.finish().unwrap();
}

#[test]
fn apk_and_hap_manifests_support_aligned_and_streamed_archives() {
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let dir = tempfile::tempdir().unwrap();
    let apk = dir.path().join("测试 应用.APK");
    let hap = dir.path().join("测试 应用.HAP");
    let json = br#"{"app":{"bundleName":"com.example.demo","versionCode":42}}"#;
    let xml = android_manifest();
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        for stream in [false, true] {
            for (path, name, bytes) in [
                (&apk, "AndroidManifest.xml", xml.as_slice()),
                (&hap, "module.json", json.as_slice()),
            ] {
                let options = SimpleFileOptions::default().compression_method(method);
                let file = fs::File::create(path).unwrap();
                if stream {
                    // A streaming writer puts sizes and CRC after the data.
                    let mut writer = ZipWriter::new_stream(file);
                    writer.start_file(name, options).unwrap();
                    writer.write_all(bytes).unwrap();
                    writer.finish().unwrap();
                } else {
                    let mut writer = ZipWriter::new(file);
                    writer.start_file(name, options.with_alignment(4)).unwrap();
                    writer.write_all(bytes).unwrap();
                    writer.finish().unwrap();
                }
            }
            assert_eq!(crate::apk::inspect(&apk).unwrap().0, "com.example.demo");
            let package = crate::hdc::Hap::prepare(hap.clone()).unwrap();
            assert_eq!(package.id, "com.example.demo");
            assert_eq!(package.version, 42);
        }
    }
}

#[test]
fn isolated_install_disable_enable_uninstall_flow() {
    let dir = tempfile::tempdir().unwrap();
    let mock = dir.path().join("adb.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/support/adb_fixture.rs", "-o"])
            .arg(&mock)
            .status()
            .unwrap()
            .success()
    );
    // A unique mock binary is always passed explicitly. Never discover a real device.
    let bridge = Bridge::new(crate::tool::Tool::fixture(crate::tool::Kind::Adb, mock));
    let command = |arg: &str| {
        let mut cmd = bridge.0.command().unwrap();
        cmd.arg(arg);
        cmd
    };
    for (arg, expected) in [("large-out", "标准输出"), ("large-err", "错误输出")] {
        assert!(
            crate::command::run(command(arg), 8)
                .unwrap_err()
                .contains(expected)
        );
    }
    assert!(
        crate::command::run_with_deadline(command("sleep"), 1)
            .unwrap()
            .is_none()
    );
    let dev = bridge.devices().unwrap().remove(0);
    let apk = dir.path().join("demo app.apk");
    test_archive(&apk);
    let (apk, id) = crate::apk::prepare(&apk).unwrap();
    assert_eq!(apk.version, Some(42));
    assert!(
        fs::OpenOptions::new()
            .write(true)
            .open(&apk.file.path)
            .is_err()
    );
    fs::write(&apk.file.source, b"changed after confirmation").unwrap();
    // Block a real operation on the fixture until its lock state changes.
    let lock = dir.path().join("locked");
    let switched = dir.path().join("switched");
    let wait = |kind: &str| {
        fs::write(&lock, "").unwrap();
        let b = Bridge::new(bridge.0.clone());
        let progress = b.1.clone();
        let device = dev.clone();
        let action = Action::Install(apk.clone(), id.clone());
        let task = std::thread::spawn(move || b.execute(&device, 10, "Test Pad", &action));
        for _ in 0..200 {
            if progress.state().waiting || task.is_finished() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        assert!(progress.state().waiting);
        assert!(!dir.path().join("installed").exists());
        match kind {
            "cancel" => progress.stop(),
            "switch" => fs::write(&switched, "").unwrap(),
            _ => {}
        }
        fs::remove_file(&lock).unwrap();
        let result = task.join().unwrap();
        if switched.exists() {
            fs::remove_file(&switched).unwrap()
        }
        result
    };
    assert!(wait("cancel").is_err());
    assert!(wait("switch").is_err());
    assert!(!dir.path().join("installed").exists());
    let run = |action| bridge.execute(&dev, 10, "Test Pad", &action);
    let denied = bridge.execute_checked(
        &dev,
        10,
        "Test Pad",
        &Action::Install(apk.clone(), id.clone()),
        None,
        || Err("档案失效".into()),
    );
    assert_eq!(denied.unwrap_err(), "档案失效");
    assert!(!dir.path().join("installed").exists());
    assert!(run(Action::Uninstall("android".into())).is_err());
    assert!(run(Action::Disable("android".into())).is_err());
    assert!(
        bridge
            .execute(
                &dev,
                0,
                "Test Pad",
                &Action::Install(apk.clone(), id.clone())
            )
            .is_err()
    );
    assert!(run(Action::Install(apk.clone(), "com.other".into())).is_err());
    let mut different = apk.clone();
    different.version = Some(43);
    assert!(run(Action::Install(different, id.clone())).is_err());
    assert!(!dir.path().join("installed").exists());
    assert!(wait("resume").is_ok());
    let calendar = "com.huawei.calendar".to_owned();
    // A new install cannot silently turn into an overwrite between review and submit.
    assert!(
        run(Action::Install(apk.clone(), id.clone()))
            .unwrap_err()
            .contains("覆盖")
    );
    let snap = bridge.scan(&dev).unwrap();
    let confirmed = snap.apps.iter().find(|p| p.id == calendar).unwrap();
    let verify = |p: &crate::adb::Package| {
        bridge.execute_checked(
            &dev,
            10,
            "Test Pad",
            &Action::Disable(calendar.clone()),
            Some(p),
            || Ok(()),
        )
    };
    let mut stale = confirmed.clone();
    stale.version = "2".into();
    assert!(verify(&stale).unwrap_err().contains("与确认时不同"));
    stale = confirmed.clone();
    stale.off = !stale.off;
    assert!(verify(&stale).unwrap_err().contains("与确认时不同"));
    stale = confirmed.clone();
    stale.system = !stale.system;
    assert!(verify(&stale).unwrap_err().contains("与确认时不同"));
    stale.version.clear();
    assert!(verify(&stale).unwrap_err().contains("版本代码"));
    assert!(verify(confirmed).is_ok());
    assert!(run(Action::Enable(calendar.clone())).is_ok());
    assert!(run(Action::Uninstall(calendar)).is_err());
    let refuse = dir.path().join("refuse");
    fs::write(&refuse, "").unwrap();
    assert!(
        run(Action::Uninstall(id.clone())).is_err(),
        "A success string alone must not count"
    );
    fs::remove_file(refuse).unwrap();
    let after = run(Action::Uninstall(id.clone())).unwrap();
    assert!(after.apps.iter().all(|p| p.id != id));
}
