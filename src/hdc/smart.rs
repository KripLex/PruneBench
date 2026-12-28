//! HDC observations are independent of the Android package catalogue and pm commands.
use super::{Bundle, Hdc, Target, catalog::RULES};
use crate::{
    analysis::{Risk, SCENES},
    command::run,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Rule {
    pub id: &'static str,
    pub name: &'static str,
    pub risk: Risk,
    pub purpose: &'static str,
    pub impact: &'static str,
    pub tip: &'static str,
    pub keep: &'static [&'static str],
}
impl Rule {
    pub(super) const fn new(
        id: &'static str,
        name: &'static str,
        risk: Risk,
        purpose: &'static str,
        impact: &'static str,
        tip: &'static str,
        keep: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            name,
            risk,
            purpose,
            impact,
            tip,
            keep,
        }
    }
}
const UNKNOWN: Rule = Rule::new(
    "",
    "未识别应用",
    Risk::Unknown,
    "暂无用途说明",
    "未核实卸载影响，可能被其他服务依赖",
    "建议保留，先核对来源和用途",
    &[],
);
pub(crate) fn rule(id: &str) -> &'static Rule {
    RULES.iter().find(|r| r.id == id).unwrap_or(&UNKNOWN)
}

#[derive(Default)]
pub(crate) struct Facts {
    pub complete: bool,
    pub running: Option<BTreeSet<String>>,
    pub pss_kib: BTreeMap<String, u64>,
    // Only explicit cross-bundle module dependencies from hapModuleInfos.
    pub clients: BTreeMap<String, BTreeSet<String>>,
}
pub(crate) struct Advice {
    pub rule: &'static Rule,
    pub risk: Risk,
    pub priority: u8,
    pub reason: &'static str,
}
impl Facts {
    fn parse(ps: &str, mem: &str, apps: &[Bundle], complete: bool) -> Self {
        let mut facts = Self {
            complete,
            ..Default::default()
        };
        let known: BTreeSet<_> = apps
            .iter()
            .filter(|a| a.marked_removable())
            .map(|a| a.id.as_str())
            .collect();
        for a in apps {
            if let Some(f) = &a.flags {
                for id in &f.dependencies {
                    if known.contains(id.as_str()) {
                        facts
                            .clients
                            .entry(id.clone())
                            .or_default()
                            .insert(a.id.clone());
                    }
                }
            }
        }
        let mut processes = BTreeMap::new();
        let mut running = BTreeSet::new();
        let mut readable = false;
        for line in ps.lines() {
            let mut fields = line.split_whitespace();
            let Some(pid) = fields.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Some(name) = fields.next() else { continue };
            readable = true;
            let base = name.split(':').next().unwrap_or_default();
            if known.contains(base) {
                running.insert(base.to_string());
                processes.insert(pid, (base, name));
            }
        }
        facts.running = readable.then_some(running);
        // hidumper reports swap separately in parentheses, already included in Total Pss.
        // Match both PID and name to avoid counting a different process or a repeated section.
        for line in mem.lines() {
            let mut fields = line.split_whitespace();
            let Some(pid) = fields.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Some(&(base, name)) = processes.get(&pid) else {
                continue;
            };
            let Some(kib) = fields
                .next()
                .and_then(|s| s.split('(').next()?.parse::<u64>().ok())
            else {
                continue;
            };
            if fields.next_back() == Some(name) && line.contains("SwapPss) kB") {
                *facts.pss_kib.entry(base.to_string()).or_default() += kib;
                processes.remove(&pid);
            }
        }
        facts
    }
    pub fn active(&self, id: &str) -> bool {
        self.running.as_ref().is_some_and(|set| set.contains(id))
    }
    pub fn activity(&self, id: &str) -> &'static str {
        if self.running.is_none() {
            "进程未知"
        } else if self.active(id) {
            "有进程"
        } else {
            "未见进程"
        }
    }
    pub fn assess(&self, b: &Bundle, scene: usize) -> Advice {
        let rule = rule(&b.id);
        let mut risk = rule.risk;
        let mut priority = 0;
        let scene = SCENES.get(scene).copied().unwrap_or("日常");
        let reason = if !b.allowed() {
            "当前用户不可卸载或权限未核实"
        } else if risk == Risk::Unknown {
            "未匹配规则，建议保留"
        } else if self.clients.contains_key(&b.id) {
            if risk < Risk::Medium {
                risk = Risk::Medium
            }
            "其他应用声明依赖，建议保留"
        } else if rule.keep.contains(&scene) {
            "当前场景建议保留"
        } else if risk >= Risk::Medium {
            "建议保留"
        } else if !self.complete {
            "完整扫描后再判断"
        } else if risk == Risk::Optional && scene == "日常" {
            "日常场景默认保留"
        } else if risk == Risk::Optional && self.running.is_none() {
            "未获得进程采样，暂不建议"
        } else {
            priority = if risk == Risk::Low { 20 } else { 10 };
            if self.active(&b.id) {
                priority += 2;
            }
            if risk == Risk::Low {
                "可优先考虑"
            } else {
                "不用时可考虑"
            }
        };
        Advice {
            rule,
            risk,
            priority,
            reason,
        }
    }
}

impl Hdc {
    pub(crate) fn sample(&self, t: &Target, apps: &[Bundle], complete: bool) -> Facts {
        let query = |arg: &str, timeout| {
            let Ok(mut cmd) = self.command(&t.serial) else {
                return String::new();
            };
            cmd.args(["shell", arg]);
            run(cmd, timeout).unwrap_or_default()
        };
        let ps = query("ps -A -o PID,NAME", 8);
        let mem = if ps.is_empty() {
            String::new()
        } else {
            query("hidumper --mem --prune", 18)
        };
        Facts::parse(&ps, &mem, apps, complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdc::scan_record;

    fn app(id: &str) -> Bundle {
        let fields = format!(
            r#""bundleName": "{id}",
"bundleType": 0,
"enabled": true,
"isSystemApp": true,
"removable": true,
"isPreInstallApp": true,
"name": "{id}",
"userId": 100
"canUninstall": true,
"isRemovable": true,
"versionCode": 42,"#
        );
        Bundle {
            id: id.to_string(),
            label: rule(id).name.into(),
            flags: scan_record(id, 100, &fields),
        }
    }

    #[test]
    fn catalogue_and_scene_guards() {
        let items: Vec<_> = RULES.iter().map(|r| app(r.id)).collect();
        let facts = Facts::parse("1 init\n", "", &items, true);
        assert_eq!(items.len(), 41);
        assert_eq!(
            items.iter().map(|b| &b.id).collect::<BTreeSet<_>>().len(),
            41
        );
        for r in RULES {
            assert!(crate::hdc::valid(r.id));
            assert!(
                [r.name, r.purpose, r.impact, r.tip]
                    .iter()
                    .all(|s| !s.is_empty())
            );
            assert!(r.keep.iter().all(|s| SCENES.contains(s)));
            for (i, s) in SCENES.iter().enumerate() {
                let a = facts.assess(&app(r.id), i);
                if r.risk >= Risk::Medium || r.keep.contains(s) {
                    assert_eq!(a.priority, 0, "{} {s}", r.id)
                }
            }
        }
        let counts: Vec<_> = (0..SCENES.len())
            .map(|i| {
                items
                    .iter()
                    .filter(|b| facts.assess(b, i).priority > 0)
                    .count()
            })
            .collect();
        // Media retains creation, remote control, video and music. Office retains
        // creation, AR measurement and the calculator.
        assert_eq!(counts, [3, 15, 13, 14, 12, 13, 16]);
        assert_eq!(
            facts.assess(&app("com.huawei.hmos.unlisted"), 6).priority,
            0
        );
        assert_eq!(facts.assess(&app("com.huawei.hmsapp.books"), 1).priority, 0);
        assert_eq!(facts.assess(&app("com.huawei.hmsapp.music"), 4).priority, 0);
        assert_eq!(facts.assess(&app("com.huawei.hmos.clock"), 6).priority, 0);
    }

    #[test]
    fn exact_pid_matching_and_explicit_dependency() {
        let tips = app("com.huawei.hmos.tips");
        let mut client = app("com.example.client");
        client
            .flags
            .as_mut()
            .unwrap()
            .dependencies
            .insert(tips.id.clone());
        let ps = "PID NAME\n1 com.huawei.hmos.tips\n2 com.huawei.hmos.tips:ext\n3 com.huawei.hmos.walletservice\n";
        let mem = "1 3000(2000 in SwapPss) kB 0 kB 500 com.huawei.hmos.tips\n1 3000(2000 in SwapPss) kB 0 kB 500 com.huawei.hmos.tips\n2 500(100 in SwapPss) kB 0 kB 500 com.huawei.hmos.tips:ext\n";
        let facts = Facts::parse(
            ps,
            mem,
            &[tips.clone(), client, app("com.huawei.hmos.wallet")],
            true,
        );
        assert_eq!(facts.pss_kib[&tips.id], 3500);
        assert!(!facts.active("com.huawei.hmos.wallet"));
        assert_eq!(facts.assess(&tips, 0).priority, 0);
        assert_eq!(facts.assess(&tips, 0).risk, Risk::Medium);
        assert_eq!(Facts::default().assess(&tips, 0).priority, 0);
        let mut blocked = tips.clone();
        blocked.flags.as_mut().unwrap().user_allowed = Some(false);
        assert_eq!(
            Facts::parse("1 init", "", &[], true)
                .assess(&blocked, 6)
                .priority,
            0
        );
        assert_eq!(
            Facts::parse("", "", &[], true)
                .assess(&app("com.huawei.hmos.calculator"), 6)
                .priority,
            0
        );
    }

    #[test]
    fn permissions_are_bound_to_scanned_user() {
        let id = "com.example.demo";
        let record = r#""bundleName": "com.example.demo",
"bundleType": 0,
"enabled": true,
"isSystemApp": true,
!com.huawei.hmos.tips
"removable": true,
"isPreInstallApp": true,
"name": "com.example.demo",
"userId": 0
"canUninstall": true,
"isRemovable": true,
"userId": 100
"canUninstall": false,
"isRemovable": true,
"versionCode": 1,"#;
        let flags = scan_record(id, 100, record).unwrap();
        assert_eq!(flags.user_allowed, Some(false));
        assert!(flags.dependencies.contains("com.huawei.hmos.tips"));
        assert_eq!(scan_record(id, 101, record).unwrap().user_allowed, None);
    }
}
