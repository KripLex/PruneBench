//! Batch boundaries are part of the append-only log. Reading a report never changes intent.
#[cfg(test)]
mod tests {
    use super::super::tests::{app, device};
    use super::*;

    #[test]
    #[ignore = "read-only audit of the eight-row wireless HDC regression archive"]
    fn saved_wireless_archive() {
        let dir = crate::app_paths::configured_path("HDC_ARCHIVE").unwrap();
        let temp = tempfile::tempdir().unwrap();
        for file in [
            "first.json",
            "history.jsonl",
            "preview.json",
            "first.json.sha256",
            "first.json.sealed",
        ] {
            if dir.join(file).exists() {
                fs::copy(dir.join(file), temp.path().join(file)).unwrap();
            }
        }
        let dir = temp.path().to_owned();
        let path = dir.join("first.json");
        let b: Baseline = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let store = Store {
            dir: dir.clone(),
            first: Arc::new(Store::read(&path, &b.target, true).unwrap()),
            position: None,
        };
        store.check(&b.target).unwrap();
        assert_eq!(store.count(), 352);
        let history = store.history().unwrap();
        assert!(history.damaged.is_empty());
        assert_eq!(history.records.len(), 8);
        let reports = history.batches();
        assert_eq!(reports.len(), 3);
        assert_eq!(
            reports
                .iter()
                .map(|b| b.operation.as_str())
                .collect::<Vec<_>>(),
            ["批量恢复", "重新卸载", "批量卸载"]
        );
        for report in reports {
            assert_eq!(report.rows.len(), 2);
            assert!(report.id.is_none());
            assert!(report.rows.iter().all(|r| r.status == "已核实"));
        }
        let recent = crate::snapshot_ui::load(&dir.join("preview.json"), store.created());
        assert!(recent.contains("版本 1") && recent.contains("当时可还原 0 项"));
    }

    #[test]
    fn reopen_partial_and_stopped_batches_without_replaying_skips() {
        let dir = tempfile::tempdir().unwrap();
        let t = device();
        let apps = [app("a"), app("b"), app("c")];
        let open = || Store::load_at(dir.path(), &t, &apps, true, None).unwrap();
        let store = open();
        let one = Position::new(3);
        let two = Position::new(1);
        let write = |p: Position, b: &Bundle, status: &str| {
            let (mut log, mut record) = store
                .for_step(p)
                .begin(&t, &Action::Remove(b.clone()), Source::Batch)
                .unwrap();
            record.status = status.into();
            Store::append(&mut log, &record).unwrap();
        };
        write(one.clone(), &apps[0], "已核实");
        assert!(open().history().unwrap().batches()[0].incomplete);
        write(two.clone(), &apps[2], "未成功");
        write(one.at(1), &apps[1], "未核实");
        store
            .log_remaining(&t, &one.at(2), &apps[2..], "批量卸载", "用户停止批次")
            .unwrap();
        let batches = open().history().unwrap().batches();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].id.as_ref(), Some(&two.id));
        assert!(batches.iter().all(|r| !r.incomplete));
        assert_eq!(
            batches[1]
                .rows
                .iter()
                .map(|r| r.status.as_str())
                .collect::<Vec<_>>(),
            ["已核实", "未核实", "未执行"]
        );
        let mut wrong = t.clone();
        wrong.user += 1;
        assert!(
            store
                .log_remaining(&wrong, &two, &apps[..1], "批量恢复", "停止")
                .is_err()
        );
        let mut log = store.lock_history().unwrap();
        assert!(Store::ensure_tracked(&log, &apps[0].id).is_ok());
        log.rewind().unwrap();
        assert!(Store::ensure_tracked(&log, &apps[2].id).is_err());
    }

    #[test]
    fn legacy_boundaries_respect_repeats_time_gaps_and_single_operations() {
        let row = |time: &str, op: &str, id: &str| Record {
            batch: None,
            time: format!("2026-12-27 {time} +08:00"),
            operation: op.into(),
            package: id.into(),
            label: String::new(),
            version: None,
            status: "已核实".into(),
            detail: String::new(),
        };
        let mut history = History::default();
        history.records.extend([
            row("10:00:00", "批量卸载", "a"),
            row("10:00:08", "批量卸载", "b"),
            row("10:00:09", "批量卸载", "b"),
            row("10:00:10", "恢复", "a"),
            row("10:00:11", "批量卸载", "a"),
            row("10:03:00", "批量卸载", "c"),
            row("10:03:01", "批量恢复", "b"),
        ]);
        let groups = history.batches();
        assert_eq!(groups.len(), 5);
        assert_eq!(groups.last().unwrap().rows.len(), 2);
        assert!(groups.iter().all(|r| r.id.is_none()));
    }
}

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Position {
    pub id: String,
    pub index: usize,
    pub total: usize,
}
impl Position {
    pub fn new(total: usize) -> Self {
        Self {
            id: format!(
                "{}-{}",
                std::process::id(),
                jiff::Timestamp::now().as_nanosecond()
            ),
            index: 1,
            total,
        }
    }
    pub fn at(&self, offset: usize) -> Self {
        Self {
            index: offset + 1,
            ..self.clone()
        }
    }
    pub(super) fn valid(&self) -> bool {
        !self.id.trim().is_empty() && self.index > 0 && self.index <= self.total
    }
}

pub(crate) struct Report {
    pub id: Option<String>,
    pub operation: String,
    pub rows: Vec<Record>,
    pub incomplete: bool,
}

fn batch_op(op: &str) -> bool {
    matches!(op, "批量卸载" | "批量恢复" | "重新卸载" | "快照还原")
}

fn stamp(time: &str) -> Option<i64> {
    jiff::Timestamp::strptime("%Y-%m-%d %H:%M:%S %:z", time)
        .ok()
        .map(|t| t.as_second())
}

impl History {
    pub fn batches(self) -> Vec<Report> {
        let mut reports: Vec<Report> = vec![];
        let mut groups = BTreeMap::new();
        let mut legacy = None;
        for r in self.records {
            if !batch_op(&r.operation) {
                legacy = None;
                continue;
            }
            let ix = if let Some(pos) = &r.batch {
                legacy = None;
                *groups.entry(pos.id.clone()).or_insert_with(|| {
                    reports.push(Report {
                        id: Some(pos.id.clone()),
                        operation: r.operation.clone(),
                        rows: vec![],
                        incomplete: false,
                    });
                    reports.len() - 1
                })
            } else {
                // Older HDC records explicitly identify batch operations, but not their boundaries.
                let current = stamp(&r.time);
                let same = legacy.zip(current).is_some_and(|(previous, time)| {
                    (0..=90).contains(&time.saturating_sub(previous))
                }) && reports.last().is_some_and(|b| {
                    b.operation == r.operation && !b.rows.iter().any(|p| p.package == r.package)
                });
                if !same {
                    reports.push(Report {
                        id: None,
                        operation: r.operation.clone(),
                        rows: vec![],
                        incomplete: false,
                    });
                }
                legacy = current;
                reports.len() - 1
            };
            reports[ix].rows.push(r);
        }
        for report in &mut reports {
            if report.id.is_none() {
                continue;
            }
            report
                .rows
                .sort_by_key(|r| r.batch.as_ref().map(|p| p.index));
            report.incomplete = report.rows.iter().enumerate().any(|(i, r)| {
                r.operation != report.operation
                    || !r
                        .batch
                        .as_ref()
                        .is_some_and(|p| p.total == report.rows.len() && p.index == i + 1)
            });
        }
        reports.reverse();
        reports
    }
}

impl Store {
    pub fn for_step(&self, position: Position) -> Self {
        Self {
            position: Some(position),
            ..self.clone()
        }
    }

    pub fn log_remaining(
        &self,
        target: &Target,
        position: &Position,
        apps: &[Bundle],
        operation: &str,
        reason: &str,
    ) -> Outcome<()> {
        if apps.is_empty() {
            return Ok(());
        }
        self.check(target)?;
        if !batch_op(operation)
            || !position.valid()
            || position.index - 1 + apps.len() != position.total
        {
            return Err("未执行清单与原批次不符。".into());
        }
        let mut log = self.lock_history()?;
        let mut rows = Vec::with_capacity(apps.len());
        let time = now();
        for (i, b) in apps.iter().enumerate() {
            rows.push(Record {
                batch: Some(position.at(position.index - 1 + i)),
                time: time.clone(),
                operation: operation.to_owned(),
                package: b.id.clone(),
                label: b.label.clone(),
                version: b.flags.as_ref().map(|f| f.version),
                status: "未执行".into(),
                detail: reason.to_owned(),
            });
        }
        Self::append_all(&mut log, &rows).map_err(|e| format!("未执行清单保存失败。{e}"))
    }
}
