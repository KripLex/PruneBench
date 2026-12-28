//! Isolated ADB stand-in. Runs only in the temporary directory created by the test.
use std::{env, fs};
#[allow(dead_code)]
#[path = "../../src/catalog.rs"]
mod catalog;
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let mut a = args.iter().map(|s| s.as_str()).collect::<Vec<_>>();
    match a.as_slice() {
        ["large-out"] => return print!("{}", "a".repeat(2 * 1024 * 1024 + 1)),
        ["large-err"] => return eprint!("{}", "b".repeat(1024 * 1024 + 1)),
        ["sleep"] => return std::thread::sleep(std::time::Duration::from_secs(3)),
        _ => {}
    }
    if a == ["devices", "-l"] {
        println!("List of devices attached\nTEST_01 device model:Test_Pad transport_id:1");
        return;
    }
    assert!(a.starts_with(&["-s", "TEST_01"]));
    a.drain(0..2);
    let root = env::current_exe().unwrap().parent().unwrap().to_owned();
    let installed = root.join("installed");
    let off = root.join("disabled");
    let batch = root.join("batch-demo").exists();
    let marker = |pkg: &str| root.join(format!("off-{pkg}"));
    match a.as_slice() {
        ["install", "-r", "--user", "10", path] => {
            assert!(path.ends_with("entry.apk"));
            assert!(fs::read(path).unwrap().starts_with(b"PK"));
            fs::write(&installed, "ok").unwrap();
            println!("Success");
        }
        ["shell", "dumpsys", "trust"] => {
            let locked = root.join("locked").exists();
            println!(
                "User (id=10, flags=0) (current): deviceLocked={},",
                u8::from(locked)
            );
            if locked {
                fs::write(root.join("observed-lock"), "").unwrap();
            }
        }
        ["shell", "am", "get-started-user-state", "10"] => println!(
            "{}",
            if root.join("first-lock").exists() {
                "RUNNING_LOCKED"
            } else {
                "RUNNING_UNLOCKED"
            }
        ),
        ["shell", "am", "get-current-user"] => println!(
            "{}",
            if root.join("switched").exists() {
                11
            } else {
                10
            }
        ),
        ["shell", "getprop", "ro.product.brand"] => println!("HUAWEI"),
        ["shell", "getprop", "ro.product.manufacturer"] => println!("HUAWEI"),
        ["shell", "getprop", "ro.build.display.id"] => println!("DEMO_OS"),
        ["shell", "getprop", "ro.build.version.release"] => println!("12"),
        ["shell", "settings", "--user", "10", "get", "secure", key]
            if *key != "default_input_method" =>
        {
            println!("null")
        }
        ["shell", "ps", "-A", "-o", "NAME"] => {
            println!("NAME\ncom.huawei.tips:sync\ncom.huawei.gameassistant")
        }
        ["shell", "dumpsys", "meminfo"] => {
            println!("Total PSS by process:\n  28,772K: com.huawei.tips:sync (pid 45)")
        }
        ["shell", "dumpsys", "activity", "services"] => {
            println!("* ServiceRecord{{abcd u10 com.huawei.gameassistant/.Service}}")
        }
        ["shell", "getprop", "ro.product.model"] => println!("Test Pad"),
        ["shell", "getprop", "sys.boot_completed"] => println!("1"),
        ["shell", "cat", "/proc/sys/kernel/random/boot_id"] => {
            let id = if root.join("rebooted").exists() { 2 } else { 1 };
            println!("00000000-0000-0000-0000-{id:012}");
        }
        ["shell", "ime", "list", "-s", "--user", "10"] => {
            if !root.join("ime-off").exists() {
                println!("com.baidu.input_huawei/.ImeService");
            }
        }
        [
            "shell",
            "ime",
            "disable",
            "--user",
            "10",
            "com.baidu.input_huawei/.ImeService",
        ] => fs::write(root.join("ime-off"), "1").unwrap(),
        [
            "shell",
            "ime",
            "enable",
            "--user",
            "10",
            "com.baidu.input_huawei/.ImeService",
        ] => {
            if root.join("ime-off").exists() {
                fs::remove_file(root.join("ime-off")).unwrap();
            }
        }
        ["shell", "getprop", "ro.build.version.sdk"] => println!("31"),
        ["shell", "cat", "/proc/meminfo"] => println!("MemTotal: 4000 kB\nMemAvailable: 2000 kB"),
        ["shell", "pm", "list", "packages", flag, "--user", "10"] => {
            if batch {
                if *flag == "--show-versioncode" {
                    println!("package:android versionCode:31");
                }
                for &(pkg, _, _) in catalog::GROUPS {
                    if *flag == "--show-versioncode"
                        || (*flag == "-d" && marker(pkg).exists())
                        || (*flag == "-3" && pkg == "com.huawei.hisuite")
                    {
                        if *flag == "--show-versioncode" {
                            let version = if root.join(format!("updated-{pkg}")).exists() {
                                2
                            } else {
                                1
                            };
                            println!("package:{pkg} versionCode:{version}");
                        } else {
                            println!("package:{pkg}");
                        }
                    }
                }
                return;
            }
            if *flag == "--show-versioncode" {
                println!(
                    "package:android versionCode:31\npackage:com.huawei.calendar versionCode:1"
                );
            }
            if *flag == "-d" && off.exists() {
                println!("package:com.huawei.calendar");
            }
            if *flag != "-d" && installed.exists() {
                println!("package:com.example.demo versionCode:42");
            }
        }
        [
            "shell",
            "settings",
            "--user",
            "10",
            "get",
            "secure",
            "default_input_method",
        ] => {
            if root.join("baidu-default").exists() {
                println!("com.baidu.input_huawei/.ImeService")
            } else {
                println!("com.example.ime/.Keyboard")
            }
        }
        ["shell", "cmd", "package", "resolve-activity", ..] => {
            println!("com.android.launcher/.Launcher")
        }
        ["shell", "pm", op, "--user", "10", pkg]
            if batch && catalog::GROUPS.iter().any(|v| v.0 == *pkg) =>
        {
            if root.join(format!("refuse-{pkg}")).exists() {
                println!("Failure [policy]");
                return;
            }
            if root.join(format!("lost-{pkg}")).exists() {
                println!("Error: transport interrupted");
                return;
            }
            match *op {
                "disable-user" => fs::write(marker(pkg), "off").unwrap(),
                "enable" => {
                    if marker(pkg).exists() {
                        fs::remove_file(marker(pkg)).unwrap();
                    }
                }
                _ => panic!("Unexpected mutation {op}"),
            }
        }
        [
            "shell",
            "pm",
            "disable-user",
            "--user",
            "10",
            "com.huawei.calendar",
        ] => fs::write(off, "yes").unwrap(),
        [
            "shell",
            "pm",
            "enable",
            "--user",
            "10",
            "com.huawei.calendar",
        ] => fs::remove_file(off).unwrap(),
        [
            "shell",
            "pm",
            "uninstall",
            "--user",
            "10",
            "com.example.demo",
        ] => {
            if !root.join("refuse").exists() {
                fs::remove_file(installed).unwrap();
            }
            println!("Success");
        }
        _ => panic!("Unexpected ADB invocation: {a:?}"),
    }
}
