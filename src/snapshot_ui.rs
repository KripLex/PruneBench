//! Summaries are display-only. Only a fresh device preview can create a restore plan.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Counts {
    added: usize,
    missing: usize,
    versions: usize,
    kinds: usize,
    states: usize,
}

impl Counts {
    pub fn android(d: &analysis::Delta) -> Self {
        Self {
            added: d.added.len(),
            missing: d.missing.len(),
            versions: d.versions.len(),
            kinds: d.types.len(),
            states: d.enable.len() + d.disable.len() + d.blocked.len() + d.unverified.len(),
        }
    }
    pub fn harmony(d: &hdc::store::Preview) -> Self {
        use hdc::store::FieldChange::*;
        let mut stats = Self {
            added: d.added.len(),
            missing: d.restore.len() + d.skipped.len(),
            ..Self::default()
        };
        for row in &d.changes {
            let changed = |test: fn(&hdc::store::FieldChange) -> bool| {
                usize::from(row.fields.iter().any(test))
            };
            stats.versions += changed(|f| matches!(f, Version(..)));
            stats.states += changed(|f| matches!(f, Enabled(..)));
            stats.kinds += changed(|f| matches!(f, System(..) | Kind(..) | Preinstalled(..)));
        }
        stats
    }
    fn text(&self) -> String {
        format!(
            "新增 {} · 缺失 {} · 版本 {} · 类型 {} · 启停 {}",
            self.added, self.missing, self.versions, self.kinds, self.states
        )
    }
    pub fn render(&self, cx: &App) -> Div {
        let t = cx.theme();
        let entries = [
            ("新增应用", self.added),
            ("缺失应用", self.missing),
            ("版本变化", self.versions),
            ("类型变化", self.kinds),
            ("启停变化", self.states),
        ];
        h_flex()
            .w_full()
            .py_3()
            .rounded(t.radius)
            .bg(t.muted)
            .children(entries.into_iter().enumerate().map(|(i, (title, n))| {
                v_flex()
                    .flex_1()
                    .px_4()
                    .gap_1()
                    .when(i != 0, |v| v.border_l_1().border_color(t.border))
                    .child(div().text_xs().text_color(t.muted_foreground).child(title))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if n > 0 {
                                workspace::accent(cx)
                            } else {
                                t.muted_foreground
                            })
                            .child(n.to_string()),
                    )
            }))
    }
}

pub(super) fn section(summary: Option<Counts>, note: String, recent: &str, cx: &App) -> Div {
    let t = cx.theme();
    v_flex()
        .gap_2()
        .pt_3()
        .border_t_1()
        .border_color(t.border)
        .child(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("当前清单与首次快照"),
                )
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(t.muted_foreground)
                        .child(note),
                ),
        )
        .when_some(summary, |v, stats| v.child(stats.render(cx)))
        .child(
            h_flex()
                .py_2()
                .gap_3()
                .items_start()
                .child(div().text_color(t.muted_foreground).child("最近预览"))
                .child(div().flex_1().min_w_0().child(if recent.is_empty() {
                    "暂无记录。预览后会在本机保存比对时间和数量。".into()
                } else {
                    recent.to_string()
                })),
        )
}
#[derive(Serialize, Deserialize)]
struct Saved {
    baseline: String,
    time: i64,
    counts: Counts,
    planned: usize,
}
impl Saved {
    fn label(&self) -> String {
        format!(
            "{}　{} · 当时可还原 {} 项",
            batch::archive::local_time(self.time),
            self.counts.text(),
            self.planned
        )
    }
    fn read(path: &Path, baseline: &str) -> Result<Option<Self>, String> {
        let raw = match crate::integrity::read(path, 1024 * 1024) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("摘要读取失败。{e}")),
        };
        let saved: Self = serde_json::from_slice(&raw).map_err(|_| "摘要格式异常，原件已保留。")?;
        if saved.baseline != baseline {
            return Err("摘要与首次快照不匹配，已忽略。".into());
        }
        Ok(Some(saved))
    }
}
pub(super) fn load(path: &Path, baseline: &str) -> String {
    match Saved::read(path, baseline) {
        Ok(Some(saved)) => saved.label(),
        Ok(None) => String::new(),
        Err(e) => e,
    }
}
pub(super) fn save(path: &Path, baseline: String, counts: Counts, planned: usize) -> String {
    if let Err(e) = Saved::read(path, &baseline) {
        return e;
    }
    let saved = Saved {
        baseline,
        counts,
        planned,
        time: jiff::Timestamp::now().as_second(),
    };
    let persist = || -> std::io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        serde_json::to_writer(&mut file, &saved)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    };
    match persist() {
        Ok(()) => saved.label(),
        Err(e) => format!("本次预览摘要未保存。{e}"),
    }
}
#[cfg(test)]
mod tests {
    use super::{Counts, load, save};
    #[test]
    fn recent_is_bound_to_the_baseline_and_corrupt_data_is_preserved() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("preview.json");
        assert!(load(&path, "a").is_empty());
        let s = save(&path, "a".into(), Counts::default(), 2);
        assert!(s.contains("当时可还原 2 项"));
        assert_eq!(load(&path, "a"), s);
        assert!(load(&path, "b").contains("不匹配"));
        assert!(save(&path, "a".into(), Counts::default(), 1).contains("当时可还原 1 项"));
        std::fs::write(&path, b"broken").unwrap();
        assert!(save(&path, "a".into(), Counts::default(), 3).contains("原件已保留"));
        assert_eq!(std::fs::read(path).unwrap(), b"broken");
    }
}
