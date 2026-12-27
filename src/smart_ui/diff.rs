use super::*;
use std::collections::BTreeMap;

const TABS: [&str; 7] = [
    "全部",
    "新增",
    "缺失",
    "版本变化",
    "类型变化",
    "启停",
    "版本未知",
];
struct Row {
    title: String,
    package: String,
    changes: Vec<(usize, String)>,
}
pub(super) struct Viewer {
    rows: Vec<Row>,
    tab: usize,
}
fn kind(system: bool) -> &'static str {
    if system {
        "系统应用"
    } else {
        "第三方应用"
    }
}
fn version(v: &str) -> &str {
    if v.is_empty() { "未知" } else { v }
}
impl Viewer {
    pub(super) fn new(o: &Original, s: &Snapshot, d: &Delta) -> Self {
        let current: BTreeMap<_, _> = s.apps.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut rows = BTreeMap::<String, Row>::new();
        let mut push = |id: &String, tab, change: String| {
            rows.entry(id.clone())
                .or_insert_with(|| {
                    let name = current
                        .get(id.as_str())
                        .map(|p| p.name)
                        .or_else(|| matepad::lookup(&s.brand, &s.model, id).map(|v| v.name))
                        .unwrap_or_else(|| catalog::describe(id).0);
                    Row {
                        title: if name.is_empty() {
                            id.clone()
                        } else {
                            name.to_string()
                        },
                        package: id.clone(),
                        changes: vec![],
                    }
                })
                .changes
                .push((tab, change));
        };
        for id in &d.added {
            let p = current[id.as_str()];
            push(
                id,
                1,
                format!(
                    "新增 · {} · 版本代码 {} · 保留",
                    kind(p.system),
                    version(&p.version)
                ),
            );
        }
        for id in &d.missing {
            let (_, sys, v) = &o.apps[id];
            push(
                id,
                2,
                format!(
                    "缺失 · 原为{} · 版本代码 {} · 不重装",
                    kind(*sys),
                    version(v)
                ),
            );
        }
        for (tab, ids) in [(3, &d.versions), (6, &d.unavailable)] {
            for id in ids {
                push(
                    id,
                    tab,
                    format!(
                        "{} · 版本代码 {} → {}",
                        TABS[tab],
                        version(&o.apps[id].2),
                        version(&current[id.as_str()].version)
                    ),
                );
            }
        }
        for id in &d.types {
            push(
                id,
                4,
                format!(
                    "类型变化 · {} → {} · 不调整启停",
                    kind(o.apps[id].1),
                    kind(current[id.as_str()].system)
                ),
            );
        }
        for (label, ids) in [
            ("拟启用", &d.enable),
            ("拟停用", &d.disable),
            ("保护跳过", &d.blocked),
        ] {
            for id in ids {
                let (before, now) = if o.apps[id].0 {
                    ("停用", "启用")
                } else {
                    ("启用", "停用")
                };
                push(id, 5, format!("启停 · {before} → {now} · {label}"));
            }
        }
        let mut rows = rows.into_values().collect::<Vec<_>>();
        rows.sort_by_key(|r| r.changes[0].0);
        Self { rows, tab: 0 }
    }
}
impl Row {
    fn matches(&self, tab: usize) -> bool {
        tab == 0 || self.changes.iter().any(|(t, _)| *t == tab)
    }
}
impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = h_flex().w_full().gap_1().flex_wrap();
        let muted = cx.theme().muted_foreground;
        for (tab, label) in TABS.iter().enumerate() {
            let n = self.rows.iter().filter(|r| r.matches(tab)).count();
            if tab == 6 && n == 0 {
                continue;
            }
            tabs = tabs.child(
                Button::new(("adb-diff-tab", tab))
                    .small()
                    .ghost()
                    .label(format!("{label} {n}"))
                    .aria_selected(self.tab == tab)
                    .when(self.tab == tab, |b| {
                        b.bg(cx.theme().info.opacity(0.12))
                            .text_color(cx.theme().info)
                    })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.tab = tab;
                        cx.notify()
                    })),
            );
        }
        let empty = !self.rows.iter().any(|r| r.matches(self.tab));
        v_flex().w_full().gap_2().child(tabs).child(
            div()
                .id(("adb-snapshot-rows", self.tab))
                .h(rems(13.))
                .overflow_y_scroll()
                .when(empty, |v| {
                    v.child(div().py_4().text_color(muted).child(if self.tab == 0 {
                        "未发现应用差异。".into()
                    } else {
                        format!("没有「{}」项。", TABS[self.tab])
                    }))
                })
                .children(self.rows.iter().filter(|r| r.matches(self.tab)).map(|r| {
                    v_flex()
                        .gap_1()
                        .py_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(cx.theme().foreground)
                                        .child(r.title.clone()),
                                )
                                .when(r.title != r.package, |v| {
                                    v.child(
                                        div().text_xs().text_color(muted).child(r.package.clone()),
                                    )
                                }),
                        )
                        .children(
                            r.changes
                                .iter()
                                .map(|(_, line)| div().text_sm().child(line.clone())),
                        )
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Bridge, Original, Viewer, adb};
    use std::collections::{BTreeMap, BTreeSet};
    #[test]
    #[ignore = "read-only comparison with a specified MRX-W09 snapshot and an in-memory copy"]
    fn tablet_snapshot_preview() {
        let path = std::env::var_os("DROIDDESK_TEST_SNAPSHOT").unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let mut original: Original = serde_json::from_slice(&bytes).unwrap();
        let bridge = Bridge::new(adb::find_adb().unwrap());
        let devices = bridge.devices().unwrap();
        assert_eq!(devices.len(), 1);
        let snap = bridge.scan(&devices[0]).unwrap();
        assert_eq!(snap.model, "MRX-W09");
        assert_eq!(snap.user, 0);
        assert!(original.identity().contains(&devices[0].serial));
        let baseline = original.diff(&snap);
        println!(
            "snapshot={} device={} added={} missing={} versions={} types={} unavailable={}",
            original.apps.len(),
            snap.apps.len(),
            baseline.added.len(),
            baseline.missing.len(),
            baseline.versions.len(),
            baseline.types.len(),
            baseline.unavailable.len()
        );
        // Verify the live comparison independently. Real users can add or remove
        // apps between runs, including a replacement with the same total count.
        let live = Viewer::new(&original, &snap, &baseline);
        let current = snap
            .apps
            .iter()
            .map(|p| (p.id.clone(), (p.off, p.system, p.version.clone())))
            .collect::<BTreeMap<_, _>>();
        let mut expected = BTreeSet::new();
        for (id, (off, system, version)) in &original.apps {
            let Some((now, kind, v)) = current.get(id) else {
                expected.insert((id.clone(), 2));
                continue;
            };
            if v.is_empty() || version.is_empty() {
                expected.insert((id.clone(), 6));
            } else if v != version {
                expected.insert((id.clone(), 3));
            }
            if system != kind {
                expected.insert((id.clone(), 4));
            }
            if off != now {
                expected.insert((id.clone(), 5));
            }
        }
        for id in current.keys().filter(|id| !original.apps.contains_key(*id)) {
            expected.insert((id.clone(), 1));
        }
        let actual = live
            .rows
            .iter()
            .flat_map(|r| {
                r.changes
                    .iter()
                    .map(move |(tab, _)| (r.package.clone(), *tab))
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, expected);
        // Separately exercise synthetic changes against an in-memory control.
        original.apps = current;
        assert!(
            Viewer::new(&original, &snap, &original.diff(&snap))
                .rows
                .is_empty()
        );
        original.apps.remove("com.huawei.calculator").unwrap();
        original
            .apps
            .insert("com.example.missing".into(), (false, false, "44".into()));
        original.apps.get_mut("com.huawei.calendar").unwrap().2 = "1".into();
        original.apps.get_mut("com.huawei.compass").unwrap().1 = false;
        let d = original.diff(&snap);
        assert_eq!(d.added, ["com.huawei.calculator"]);
        assert_eq!(d.missing, ["com.example.missing"]);
        assert_eq!(d.versions, ["com.huawei.calendar"]);
        assert_eq!(d.types, ["com.huawei.compass"]);
        assert!(d.enable.is_empty() && d.disable.is_empty());
        let view = Viewer::new(&original, &snap, &d);
        for tab in 1..=4 {
            let rows = view
                .rows
                .iter()
                .filter(|row| row.matches(tab))
                .collect::<Vec<_>>();
            assert_eq!(rows.len(), 1);
            println!("{} {:?}", rows[0].package, rows[0].changes);
        }
        original.apps.get_mut("com.huawei.calendar").unwrap().1 = false;
        let combined = Viewer::new(&original, &snap, &original.diff(&snap));
        assert_eq!(combined.rows.len(), 4);
        assert!(combined.rows.iter().any(|r| r.matches(3) && r.matches(4)));
        assert_eq!(bytes, std::fs::read(path).unwrap());
    }
}
