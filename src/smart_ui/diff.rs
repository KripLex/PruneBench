use super::*;
use crate::hdc::store::{FieldChange, Preview};
use gpui_kit::component::scroll::ScrollableElement;
use std::collections::BTreeMap;

const PLAN: usize = 7;
const ADB_TABS: &[(usize, &str)] = &[
    (PLAN, "待还原"),
    (0, "全部差异"),
    (1, "新增"),
    (2, "缺失"),
    (3, "版本变化"),
    (4, "类型变化"),
    (5, "启停"),
    (6, "版本未知"),
];
const HDC_TABS: &[(usize, &str)] = &[
    (PLAN, "待还原"),
    (0, "全部差异"),
    (2, "缺失跳过"),
    (3, "新增"),
    (4, "版本变化"),
    (5, "类型变化"),
    (6, "启停"),
];
#[derive(Debug)]
struct Change {
    property: &'static str,
    before: String,
    after: String,
    action: &'static str,
}
impl Change {
    fn new(
        property: &'static str,
        before: impl ToString,
        after: impl ToString,
        action: &'static str,
    ) -> Self {
        Self {
            property,
            before: before.to_string(),
            after: after.to_string(),
            action,
        }
    }
    fn line(&self, cx: &App) -> Div {
        let color = match self.action {
            "拟停用" => workspace::risk_color(Risk::Medium, cx),
            "拟启用" | "拟恢复" => workspace::accent(cx),
            _ => cx.theme().muted_foreground,
        };
        h_flex()
            .items_start()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .w_16()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.property),
            )
            .child(div().w(rems(7.)).child(self.before.clone()))
            .child(div().w(rems(7.)).child(self.after.clone()))
            .child(div().w_24().text_color(color).child(self.action))
    }
}
struct Row {
    title: String,
    package: String,
    changes: Vec<(usize, Change)>,
}
impl Row {
    fn matches(&self, tab: usize) -> bool {
        tab == 0 || self.changes.iter().any(|(t, _)| *t == tab)
    }
}
pub(crate) struct Viewer {
    rows: Vec<Row>,
    tabs: &'static [(usize, &'static str)],
    planned: Vec<usize>,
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
fn state(enabled: bool) -> &'static str {
    if enabled { "已启用" } else { "已停用" }
}
impl Viewer {
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn planned_count(&self) -> usize {
        self.planned.len()
    }

    fn visible_rows(&self) -> Vec<&Row> {
        if self.tab == PLAN {
            self.planned.iter().map(|&ix| &self.rows[ix]).collect()
        } else {
            self.rows.iter().filter(|r| r.matches(self.tab)).collect()
        }
    }

    pub(super) fn new(o: &Original, s: &Snapshot, d: &Delta) -> Self {
        let current: BTreeMap<_, _> = s.apps.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut rows = BTreeMap::<String, Row>::new();
        let mut push = |id: &String, tab, change| {
            rows.entry(id.clone())
                .or_insert_with(|| {
                    let name = current
                        .get(id.as_str())
                        .map(|p| p.name)
                        .filter(|n| !n.is_empty())
                        .or_else(|| matepad::lookup(&s.brand, &s.model, id).map(|v| v.name))
                        .unwrap_or_else(|| catalog::describe(id).0);
                    Row {
                        title: name.to_owned(),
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
                Change::new(
                    "新增",
                    "未安装",
                    format!("{}\n版本 {}", kind(p.system), version(&p.version)),
                    "保留",
                ),
            );
        }
        for id in &d.missing {
            let (_, sys, v) = &o.apps[id];
            push(
                id,
                2,
                Change::new(
                    "缺失",
                    format!("{}\n版本 {}", kind(*sys), version(v)),
                    "未安装",
                    "不重装",
                ),
            );
        }
        for (tab, ids) in [(3, &d.versions), (6, &d.unavailable)] {
            for id in ids {
                push(
                    id,
                    tab,
                    Change::new(
                        "版本代码",
                        version(&o.apps[id].2),
                        version(&current[id.as_str()].version),
                        "不回退",
                    ),
                );
            }
        }
        for id in &d.types {
            push(
                id,
                4,
                Change::new(
                    "类型",
                    kind(o.apps[id].1),
                    kind(current[id.as_str()].system),
                    "不调整启停",
                ),
            );
        }
        for (label, ids) in [
            ("拟启用", &d.enable),
            ("拟停用", &d.disable),
            ("保护跳过", &d.blocked),
            ("版本未知跳过", &d.unverified),
        ] {
            for id in ids {
                push(
                    id,
                    5,
                    Change::new(
                        "启停",
                        state(!o.apps[id].0),
                        state(!current[id.as_str()].off),
                        label,
                    ),
                );
            }
        }
        let mut rows = rows.into_values().collect::<Vec<_>>();
        rows.sort_by_key(|r| r.changes[0].0);
        // Use the execution order, not the classification order of the full diff.
        let positions: BTreeMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(ix, r)| (&r.package, ix))
            .collect();
        let planned = d
            .enable
            .iter()
            .chain(&d.disable)
            .map(|id| positions[id])
            .collect();
        Self {
            rows,
            planned,
            tabs: ADB_TABS,
            tab: if d.enable.is_empty() && d.disable.is_empty() {
                0
            } else {
                PLAN
            },
        }
    }

    pub(crate) fn harmony(d: &Preview) -> Self {
        let mut rows = Vec::new();
        let mut push = |title: &str, package: &str, changes| {
            rows.push(Row {
                title: title.into(),
                package: package.into(),
                changes,
            })
        };
        for b in &d.restore {
            push(
                &b.label,
                &b.id,
                vec![(1, Change::new("缺失", "启用的预装", "未安装", "拟恢复"))],
            );
        }
        for (name, id, reason) in &d.skipped {
            push(
                name,
                id,
                vec![(2, Change::new("缺失", "已安装", "未安装", reason))],
            );
        }
        for (name, id) in &d.added {
            push(
                name,
                id,
                vec![(3, Change::new("新增", "未安装", "已安装", "保留"))],
            );
        }
        let yes_no = |v| if v { "是" } else { "否" };
        for app in &d.changes {
            let changes = app
                .fields
                .iter()
                .map(|field| match *field {
                    FieldChange::Version(old, new) => {
                        (4, Change::new("版本代码", old, new, "不回退"))
                    }
                    FieldChange::Enabled(old, new) => {
                        (6, Change::new("启停", state(old), state(new), "不调整"))
                    }
                    FieldChange::Kind(old, new) => (5, Change::new("类型代码", old, new, "不调整")),
                    FieldChange::System(old, new) => (
                        5,
                        Change::new("系统应用", yes_no(old), yes_no(new), "不调整"),
                    ),
                    FieldChange::Preinstalled(old, new) => (
                        5,
                        Change::new("预装应用", yes_no(old), yes_no(new), "不调整"),
                    ),
                })
                .collect();
            push(&app.label, &app.package, changes);
        }
        Self {
            rows,
            planned: (0..d.restore.len()).collect(),
            tabs: HDC_TABS,
            tab: if d.restore.is_empty() { 0 } else { PLAN },
        }
    }
}
impl Render for Viewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_empty() {
            return panels::empty("未发现应用差异，无需还原。", cx);
        }
        let mut tabs = h_flex().w_full().gap_1().flex_wrap();
        let mut active_label = "全部";
        for &(tab, label) in self.tabs {
            if self.tab == tab {
                active_label = label;
            }
            let n = if tab == PLAN {
                self.planned_count()
            } else {
                self.rows.iter().filter(|r| r.matches(tab)).count()
            };
            if (tab == PLAN || label == "版本未知") && n == 0 {
                continue;
            }
            if tab == 0 && self.planned_count() > 0 {
                tabs = tabs.child(div().mx_1().h_5().w_px().bg(cx.theme().border));
            }
            tabs = tabs.child(
                workspace::tab(
                    ("diff-tab", tab),
                    format!("{label} {n}"),
                    self.tab == tab,
                    cx,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.tab = tab;
                    cx.notify()
                })),
            );
        }
        let visible = self.visible_rows();
        let planned = self.tab == PLAN;
        let header = panels::heading(cx)
            .when(planned, |v| v.child(div().w_8().child("顺序")))
            .child(div().flex_1().child("应用 / 包名"))
            .child(div().w_16().child("变化"))
            .child(div().w(rems(7.)).child("首次快照"))
            .child(div().w(rems(7.)).child("当前设备"))
            .child(div().w_24().child("还原时处理"));
        // Reserve the same overall height on both tabs so the action never moves.
        let browsing = !planned && !self.planned.is_empty();
        let lines = self.rows.iter().map(|row| row.changes.len()).sum::<usize>();
        let height = panels::list_height(w, 23., (lines as f32 * 4.5).clamp(8., 20.));
        let list = div()
            .h(if browsing {
                height - w.rem_size() * 2.
            } else {
                height
            })
            .when(visible.is_empty(), |v| {
                v.child(panels::empty(format!("没有「{active_label}」项"), cx))
            })
            .children(visible.into_iter().enumerate().map(|(ix, r)| {
                panels::row(cx)
                    .when(planned, |v| {
                        v.child(
                            div()
                                .w_8()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child((ix + 1).to_string()),
                        )
                    })
                    .child(panels::app(&r.title, &r.package, cx))
                    .child(
                        v_flex()
                            .gap_2()
                            .flex_shrink_0()
                            .children(r.changes.iter().map(|(_, change)| change.line(cx))),
                    )
            }))
            .overflow_y_scrollbar()
            .id(("snapshot-rows", self.tab));
        v_flex()
            .w_full()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(tabs)
            .when(browsing, |v| {
                v.child(
                    h_flex()
                        .h_6()
                        .gap_2()
                        .justify_between()
                        .text_sm()
                        .child(format!(
                            "当前仅浏览差异。还原将执行清单中的全部 {} 项。",
                            self.planned_count()
                        ))
                        .child(
                            Button::new("back-to-plan")
                                .small()
                                .outline()
                                .label("返回待还原清单")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.tab = PLAN;
                                    cx.notify()
                                })),
                        ),
                )
            })
            .child(v_flex().child(header).child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::{Bridge, Original, Viewer, adb};
    use std::collections::{BTreeMap, BTreeSet};
    #[test]
    fn pending_tab_uses_execution_order_and_excludes_protected_apps() {
        let dir = tempfile::tempdir().unwrap();
        let device = adb::Device {
            serial: "fixture".into(),
            model: "Pad".into(),
            state: "device".into(),
        };
        let facts = crate::analysis::Facts {
            brand: "test".into(),
            ..Default::default()
        };
        let app = |id: &str, off| adb::Package {
            id: format!("com.example.{id}"),
            off,
            version: "10".into(),
            system: true,
            allowed: true,
            batch: 0,
            name: "",
        };
        let mut snap = adb::Snapshot {
            model: device.model.clone(),
            apps: vec![
                app("first", true),
                app("last", false),
                app("protected", false),
            ],
            ..Default::default()
        };
        let original =
            Original::load(&dir.path().join("snapshots"), &device, &snap, &facts).unwrap();
        for p in &mut snap.apps {
            p.off = !p.off;
        }
        snap.apps[1].version = "11".into();
        snap.apps[2].allowed = false;
        let mut view = Viewer::new(&original, &snap, &original.diff(&snap));
        assert_eq!(view.tab, super::PLAN);
        view.tab = 0;
        assert_eq!(view.visible_rows().len(), 3);
        view.tab = super::PLAN;
        let ids = view
            .visible_rows()
            .into_iter()
            .map(|row| row.package.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["com.example.last", "com.example.first"]);
        view.tab = 3;
        assert_eq!(view.visible_rows().len(), 1);
        assert_eq!(view.planned_count(), 2);
    }

    #[test]
    fn harmony_pending_only_includes_restorable_bundles() {
        let bundle = crate::hdc::Bundle {
            id: "com.example.compass".into(),
            label: "指南针".into(),
            flags: None,
        };
        let preview = super::Preview {
            restore: vec![bundle],
            skipped: vec![("天气".into(), "com.example.weather".into(), "无恢复入口")],
            added: vec![],
            changes: vec![],
        };
        let mut view = Viewer::harmony(&preview);
        assert_eq!(view.tab, super::PLAN);
        view.tab = 0;
        assert_eq!(view.visible_rows().len(), 2);
        view.tab = super::PLAN;
        assert_eq!(view.visible_rows().len(), 1);
        assert_eq!(view.visible_rows()[0].package, preview.restore[0].id);
    }
    #[test]
    fn harmony_groups_fields_without_losing_original_and_current_values() {
        use crate::hdc::store::{ChangedApp, FieldChange, Preview};
        let data = Preview {
            restore: vec![],
            skipped: vec![(
                "日历".into(),
                "com.example.calendar".into(),
                "系统未提供恢复",
            )],
            added: vec![],
            changes: vec![ChangedApp {
                package: "com.example.clock".into(),
                label: "时钟 · 测试".into(),
                fields: vec![
                    FieldChange::Version(7, 9),
                    FieldChange::Enabled(true, false),
                    FieldChange::System(false, true),
                    FieldChange::Kind(0, 1),
                ],
            }],
        };
        let viewer = Viewer::harmony(&data);
        assert_eq!(viewer.rows.len(), 2);
        assert_eq!(viewer.rows[0].changes[0].1.action, "系统未提供恢复");
        let changed = &viewer.rows[1];
        assert_eq!(changed.title, "时钟 · 测试");
        assert!(changed.matches(4) && changed.matches(5) && changed.matches(6));
        assert!(!changed.matches(1));
        assert_eq!(changed.changes[0].1.before, "7");
        assert_eq!(changed.changes[0].1.after, "9");
        assert_eq!(changed.changes[1].1.after, "已停用");
    }
    #[test]
    #[ignore = "read-only comparison with a specified MRX-W09 snapshot and an in-memory copy"]
    fn tablet_snapshot_preview() {
        let path = crate::app_paths::configured_path("TEST_SNAPSHOT").unwrap();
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
