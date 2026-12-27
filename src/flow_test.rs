use super::adb::{Action, Bridge};
use std::{fs, io::Write, path::Path, process::Command};

fn test_archive(path: &Path) {
    let mut pool = vec![0u8; 40];
    pool[0] = 1;
    pool[2] = 28;
    pool[8] = 3;
    pool[17] = 1;
    pool[20] = 40;
    for (i, s) in ["manifest", "package", "com.example.demo"]
        .iter()
        .enumerate()
    {
        pool[28 + 4 * i] = (pool.len() - 40) as u8;
        pool.extend([s.len() as u8, s.len() as u8]);
        pool.extend(s.bytes());
        pool.push(0);
    }
    pool[4] = pool.len() as u8;
    let mut root = vec![0u8; 56];
    root[0..3].copy_from_slice(&[2, 1, 16]);
    root[4] = 56;
    root[24] = 20;
    root[26] = 20;
    root[28] = 1;
    root[36..40].fill(255);
    root[40] = 1;
    root[44] = 2;
    root[48] = 8;
    root[51] = 3;
    root[52] = 2;
    let mut xml = vec![3, 0, 8, 0, 0, 0, 0, 0];
    xml.extend(pool);
    xml.extend(root);
    xml[4] = xml.len() as u8;
    let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
    z.start_file(
        "AndroidManifest.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    z.write_all(&xml).unwrap();
    z.finish().unwrap();
}

#[test]
fn isolated_install_disable_enable_uninstall_flow() {
    let dir = tempfile::tempdir().unwrap();
    let mock = dir.path().join("fixture.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/support/adb_fixture.rs", "-o"])
            .arg(&mock)
            .status()
            .unwrap()
            .success()
    );
    // A unique mock binary is always passed explicitly. Never discover a real device.
    let bridge = Bridge(mock);
    let dev = bridge.devices().unwrap().remove(0);
    let apk = dir.path().join("demo app.apk");
    test_archive(&apk);
    let id = crate::apk::inspect(&apk).unwrap();
    let run = |action| bridge.execute(&dev, 10, "Test Pad", &action);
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
    assert!(run(Action::Install(apk, id.clone())).is_ok());
    let calendar = "com.huawei.calendar".to_owned();
    assert!(run(Action::Disable(calendar.clone())).is_ok());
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
