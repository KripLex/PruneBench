//! Descriptions are display metadata. Never use catalog membership as permission to change a package.
use crate::analysis::Risk;
use std::{collections::BTreeMap, sync::LazyLock};
const DATA: &str = include_str!("../MatePad-MRX-W09-系统应用分析.md");
pub struct Detail {
    pub name: &'static str,
    pub risk: Risk,
    pub purpose: &'static str,
    pub impact: &'static str,
    pub tip: &'static str,
}
static CATALOG: LazyLock<BTreeMap<&'static str, Detail>> = LazyLock::new(|| {
    DATA.lines()
        .filter_map(|line| {
            let mut row = line.strip_prefix("| ")?.split('|').map(str::trim);
            let id = row.next()?;
            let name = row.next()?;
            let risk = match row.next()? {
                "高风险" => Risk::High,
                "中风险" => Risk::Medium,
                "低风险" => Risk::Low,
                "按需" => Risk::Optional,
                "待核实" => Risk::Unknown,
                _ => return None,
            };
            Some((
                id,
                Detail {
                    name,
                    risk,
                    purpose: row.next()?,
                    impact: row.next()?,
                    tip: row.next()?,
                },
            ))
        })
        .collect()
});
pub fn lookup(brand: &str, model: &str, id: &str) -> Option<&'static Detail> {
    if brand != "huawei" || model != "MRX-W09" {
        return None;
    }
    CATALOG.get(id)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adb::Package,
        analysis::{Facts, SCENES, assess, rule},
    };
    #[test]
    fn complete_and_scoped() {
        assert_eq!(CATALOG.len(), 256);
        assert_eq!(DATA.lines().filter(|s| s.starts_with("| ")).count(), 257);
        assert!(lookup("huawei", "other", "android").is_none());
        assert!(lookup("other", "MRX-W09", "android").is_none());
        let f = Facts {
            brand: "huawei".into(),
            model: "MRX-W09".into(),
            processes: Some(Default::default()),
            ..Default::default()
        };
        let mut allowed = 0;
        for (&id, d) in CATALOG.iter() {
            assert!(crate::adb::valid_package(id));
            assert!(
                [d.name, d.purpose, d.impact, d.tip]
                    .iter()
                    .all(|s| !s.is_empty())
            );
            let p = Package {
                id: id.into(),
                system: true,
                name: d.name,
                version: String::new(),
                batch: 0,
                off: false,
                allowed: rule("huawei", id).is_some(),
            };
            allowed += usize::from(p.allowed);
            for scene in 0..SCENES.len() {
                let a = assess(&p, &f, scene);
                assert!(a.priority == 0 || (p.allowed && a.risk <= Risk::Optional));
                assert!(a.risk >= d.risk, "{id}");
            }
        }
        assert_eq!(allowed, 24);
    }
    #[test]
    #[ignore = "read only comparison with the connected MRX-W09"]
    fn real_device_catalog() {
        let bridge = crate::adb::Bridge::new(crate::adb::find_adb().unwrap());
        let devices = bridge.devices().unwrap();
        assert_eq!(devices.len(), 1);
        let snap = bridge.scan(&devices[0]).unwrap();
        assert_eq!(snap.model, "MRX-W09");
        let mut total = 0;
        for p in snap.apps.iter().filter(|p| p.system) {
            let d = lookup(&snap.brand, &snap.model, &p.id).unwrap();
            assert_eq!(p.title(), d.name);
            total += 1;
        }
        assert_eq!(total, CATALOG.len());
    }
}
