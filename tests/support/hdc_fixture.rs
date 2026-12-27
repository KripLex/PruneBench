use std::{env, fs, io::Write};
fn node(kind: &str, attrs: &str, children: &str) -> String {
    format!(
        r#"{{"attributes":{{"type":"{kind}","visible":"true","enabled":"true"{attrs}}},"children":[{children}]}}"#
    )
}
fn print_page(content: &str) {
    let root = node(
        "root",
        r#","bundleName":"com.huawei.hmos.settings","focused":"true","displayId":"0","bounds":"[0,50][1080,2100]""#,
        content,
    );
    println!(
        "DumpLayout saved to:/data/local/tmp/test\n{}",
        node("", "", &root)
    );
}
fn layout(removed: bool, changed: bool, compass: bool) {
    let title = node("TitleBar", "", &node("Text", r#","text":"恢复应用""#, ""));
    let mut rows = String::new();
    if removed {
        let id = if changed {
            "com.example.changed"
        } else {
            "com.huawei.hmos.calculator"
        };
        let label = node("Text", r#","text":"Calculator""#, "");
        let button = node(
            "Button",
            &format!(r#","clickable":"true","id":"{id}","bounds":"[650,305][850,405]""#),
            &node("Text", r#","text":"恢复""#, ""),
        );
        rows = node(
            "ListItem",
            r#","bounds":"[50,250][900,450]""#,
            &format!("{label},{button}"),
        );
    }
    if compass {
        // The second button moves up after the first app is restored.
        let top = if removed { 505 } else { 305 };
        let bottom = top + 100;
        let label = node("Text", r#","text":"Compass""#, "");
        let button = node(
            "Button",
            &format!(
                r#","clickable":"true","id":"com.huawei.hmsapp.compass","bounds":"[650,{top}][850,{bottom}]""#
            ),
            &node("Text", r#","text":"恢复""#, ""),
        );
        let row = node(
            "ListItem",
            &format!(r#","bounds":"[50,{top}][900,{bottom}]""#),
            &format!("{label},{button}"),
        );
        if !rows.is_empty() {
            rows.push(',')
        }
        rows.push_str(&row);
    }
    let list = node("List", "", &rows);
    print_page(&format!("{title},{list}"));
}
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let root = env::current_exe().unwrap().parent().unwrap().to_owned();
    if args == ["devices", "-l"] {
        println!("List of devices attached");
        return;
    }
    if args == ["list", "targets", "-v"] {
        println!("TEST123 USB Connected localhost hdc");
        return;
    }
    assert_eq!(&args[..2], ["-t", "TEST123"]);
    let removed = root.join("removed");
    let multi = root.join("multi").exists();
    let compass = root.join("compass-removed");
    let record = |msg: &str| {
        if multi {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(root.join("actions.log"))
                .unwrap();
            writeln!(f, "{msg}").unwrap()
        }
    };
    let installed = root.join("installed");
    let menu = root.join("menu");
    let stale = root.join("stale");
    if args[2] == "install" {
        assert_eq!(args[3], "-u 100");
        assert_eq!(args.len(), 5);
        assert!(std::path::Path::new(&args[4]).is_file());
        fs::write(installed, "").unwrap();
        println!("AppMod finish, install bundle successfully.");
        return;
    }
    assert_eq!(args[2], "shell");
    match args[3].as_str() {
        "ps -A -o PID,NAME" => println!("PID NAME\n1 init\n111 com.huawei.hmos.calculator"),
        "hidumper --mem --prune" => {
            println!("111 2304(256 in SwapPss) kB 0 kB 400 com.huawei.hmos.calculator")
        }
        "param get const.product.software.version" => println!("HarmonyOS test"),
        "cat /proc/sys/kernel/random/boot_id"=>println!("00000000-0000-0000-0000-00000000000{}",if root.join("rebooted").exists(){2}else{1}),
        "param get const.product.model; bm dump -a" => {
            let user = if root.join("switched").exists() {
                101
            } else {
                100
            };
            println!("Test Phone\nID: {user}:\n\tcom.huawei.hmos.settings");
            if !removed.exists() {
                println!("\tcom.huawei.hmos.calculator")
            }
            if installed.exists() {
                println!("\tcom.example.demo")
            }
            if multi && !compass.exists() {
                println!("\tcom.huawei.hmsapp.compass")
            }
        }
        "bm dump -a -l -u 100" => {
            println!(
                r#"[{{"bundleName":"com.huawei.hmos.calculator","label":"Calculator"}},{{"bundleName":"com.huawei.hmsapp.compass","label":"Compass"}}]"#
            )
        }
        s if s.starts_with("for n in ") => {
            for id in s[9..].split(';').next().unwrap().split_whitespace() {
                let removable = matches!(
                    id,
                    "com.huawei.hmos.calculator" | "com.huawei.hmsapp.compass"
                );
                println!(
                    r#"@{id}
        "bundleName": "{id}",
        "bundleType": 0,
        "enabled": true,
        "isSystemApp": true,
        "removable": {removable},
    "isPreInstallApp": true,
    "name": "{id}",
                "userId": 100
            "canUninstall": true,
            "isRemovable": true,
    "versionCode": 42,"#
                );
            }
        }
        "bm uninstall -n com.huawei.hmos.calculator -u 100 -k" => {
            record("uninstall calculator");
            if root.join("slow").exists() {
                std::thread::sleep(std::time::Duration::from_millis(1700));
            }
            if root.join("deny").exists() {
                println!("error: permission denied");
                return;
            }
            if !root.join("refuse").exists() {
                fs::write(removed, "").unwrap();
            }
            println!("uninstall bundle successfully.");
        }
        "bm uninstall -n com.huawei.hmsapp.compass -u 100 -k" if multi => {
            record("uninstall compass");
            fs::write(compass, "").unwrap();
            println!("uninstall bundle successfully.");
        }
        "aa start -b com.huawei.hmos.settings -a com.huawei.hmos.settings.MainAbility" => {
            let script=root.join("lock-sequence");
            let sequence=fs::read_to_string(&script).unwrap_or_default();
            let state=sequence.chars().next().unwrap_or('O');
            if !sequence.is_empty(){
                fs::write(&script,sequence.chars().skip(1).collect::<String>()).unwrap();
            }
            if state=='S'{fs::write(root.join("switched"),"").unwrap();}
            if state=='E' {
                eprintln!("Error Code:10106102 Error Message:The device screen is locked during the application launch, unlock screen failed.");
                std::process::exit(1)
            }
            if root.join("locked").exists()||matches!(state,'L'|'S'){
                println!("error: failed to start ability.\nError Code:10106102");
                return;
            }
            if state=='F'{println!("error: permission denied");return}
            println!("start ability successfully.")
        }
        s if s.starts_with("f=$(mktemp ")
            && s.contains("uitest dumpLayout -b com.huawei.hmos.settings") =>
        {
            if root.join("relock").exists() {
                fs::remove_file(root.join("relock")).unwrap();
                fs::write(root.join("locked"),"").unwrap();
                println!("Settings not focused");
                return;
            }
            let changed = root.join("changed");
            let swapped = changed.exists() && fs::read_to_string(&changed).unwrap() == "seen";
            if changed.exists() {
                fs::write(changed, "seen").unwrap()
            }
            if menu.exists() {
                let title = node(
                    "TitleBar",
                    "",
                    &node("Text", r#","text":"应用和元服务""#, ""),
                );
                let options = node(
                    "Menu",
                    "",
                    &node(
                        "MenuItem",
                        r#","text":"恢复应用","clickable":"true","bounds":"[300,100][500,200]""#,
                        "",
                    ),
                );
                print_page(&format!("{title},{options}"));
            } else {
                layout(
                    removed.exists() && !stale.exists(),
                    swapped,
                    multi && compass.exists(),
                );
            }
        }
        s if s.ends_with("uitest uiInput keyEvent Back") && s.contains("ID: 100:") => {
            if !root.join("stuck").exists() {
                fs::write(menu, "").unwrap();
            }
            println!("No Error")
        }
        s if s.ends_with("uitest uiInput click 400 150") && s.contains("ID: 100:") => {
            fs::remove_file(menu).unwrap();
            if stale.exists() {
                fs::remove_file(stale).unwrap();
            }
            println!("No Error")
        }
        s if s.ends_with("uitest uiInput click 750 355") && s.contains("ID: 100:") => {
            if root.join("lost-ack").exists(){
                record("tap without ack");
                println!("Error Code:10106102");
                return;
            }
            if removed.exists() {
                record("restore calculator");
                fs::remove_file(removed).unwrap();
            } else if multi {
                record("restore compass");
                fs::remove_file(compass).unwrap();
            } else {
                panic!("absent button")
            }
            println!("No Error")
        }
        s if s.ends_with("uitest uiInput click 750 555")
            && s.contains("ID: 100:")
            && multi
            && removed.exists() =>
        {
            record("restore compass");
            fs::remove_file(compass).unwrap();
            println!("No Error")
        }
        s if s.starts_with("bm dump -n ") => {
            let id = s.split_whitespace().nth(3).unwrap();
            let flag = !root.join("protected").exists();
            let permitted = !root.join("user_protected").exists();
            println!(
                r#"{id}:
{{"name":"{id}","isPreInstallApp":true,"versionCode":42,
"userInfo":[{{"bundleName":"{id}","bundleUserInfo":{{"userId":100}},"canUninstall":{permitted},"isRemovable":true}}],
"applicationInfo":{{"bundleName":"{id}","removable":{flag},"bundleType":0,"enabled":true,"isSystemApp":true}}}}"#
            )
        }
        _ => panic!("unexpected command {args:?}"),
    }
}
