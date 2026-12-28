use super::*;

#[derive(Default)]
pub(crate) struct Review {
    pub damaged: usize,
    pub tracked: BTreeMap<String, Option<u64>>,
    pub boot: &'static str,
    pub issue: Option<String>,
}
impl Review {
    // Replay the local intent in append order, even if the PC clock changed.
    fn replay(records: Vec<Record>) -> Self {
        let mut result = Self::default();
        for r in records {
            if r.status != "已核实" || !valid(&r.package) {
                continue;
            }
            match r.operation.as_str() {
                "卸载" | "批量卸载" | "重新卸载" => {
                    result.tracked.insert(r.package, r.version);
                }
                "恢复" | "批量恢复" | "快照还原" | "安装 HAP" | "保留应用" => {
                    result.tracked.remove(&r.package);
                }
                _ => {}
            }
        }
        result
    }
    pub fn contains(&self, b: &Bundle) -> bool {
        self.issue.is_none() && self.tracked.contains_key(&b.id)
    }
}
// Only store elapsed time and the PC observation time, never a device wall clock.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Uptime {
    seconds: i64,
    observed: i64,
}
impl Uptime {
    fn parse(reply: &str, observed: i64) -> Option<Self> {
        let (now, since) = reply.trim().split_once('\n')?;
        let now = now.trim().parse::<i64>().ok()?;
        let since = since.trim();
        if since.len() != 19 {
            return None;
        }
        let boot = jiff::Timestamp::strptime("%Y-%m-%d %H:%M:%S %z", format!("{since} +0000"))
            .ok()?
            .as_second();
        let seconds = now.checked_sub(boot)?;
        (seconds >= 0 && boot > 0).then_some(Self { seconds, observed })
    }
}

impl Store {
    pub fn review(&self, h: &Hdc, t: &Target, checking: bool, complete: bool) -> Review {
        if !complete {
            return Review {
                issue: Some("需完整扫描才能检查，请刷新。".into()),
                ..Default::default()
            };
        }
        let mut result = match self.history() {
            Ok(history) => {
                let mut review = Review::replay(history.records);
                review.damaged = history.damaged.len();
                review
            }
            Err(e) => {
                return Review {
                    issue: Some(e),
                    ..Default::default()
                };
            }
        };
        let boot = h
            .shell(&t.serial, "cat /proc/sys/kernel/random/boot_id")
            .unwrap_or_default();
        result.boot = self.boot_status(boot.trim(), checking);
        if result.boot == "启动标识不可用" {
            // A UTC boot time avoids DST and time zone changes. uptime -s rounds
            // to seconds. Read the device clock immediately afterwards.
            let sample = h
                .shell(
                    &t.serial,
                    "n=$(TZ=UTC0 uptime -s) && date +%s && echo \"$n\"",
                )
                .ok()
                .and_then(|s| Uptime::parse(&s, jiff::Timestamp::now().as_second()));
            if let Some(sample) = sample {
                result.boot = self.uptime_status(sample, checking);
            }
        }
        result
    }
    fn uptime_status(&self, current: Uptime, checking: bool) -> &'static str {
        let path = self.dir.join("uptime.json");
        let previous = match crate::integrity::read(&path, 64 * 1024) {
            Ok(bytes) => match serde_json::from_slice::<Uptime>(&bytes) {
                Ok(p) if p.seconds >= 0 && p.observed > 0 => Some(p),
                _ => return "运行时间记录异常",
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return "运行时间读取失败",
        };
        let status = if let Some(p) = previous {
            let elapsed = current.observed - p.observed;
            let growth = current.seconds - p.seconds;
            if growth < -3
                || (elapsed >= 0
                    && growth.saturating_add(8) < elapsed
                    && current.seconds <= elapsed.saturating_add(8))
            {
                "检测到重启（运行时间）"
            } else if elapsed < 0 || growth.abs_diff(elapsed) > 8 {
                "运行时间不一致，重启待确认"
            } else {
                "未检测到重启（运行时间）"
            }
        } else {
            "首次记录运行时间"
        };
        if checking || previous.is_none() {
            let save = || -> std::io::Result<()> {
                let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
                serde_json::to_writer(&mut tmp, &current)?;
                tmp.as_file().sync_all()?;
                tmp.persist(path)?;
                Ok(())
            };
            if save().is_err() {
                return "运行时间保存失败";
            }
        }
        status
    }
    fn boot_status(&self, id: &str, checking: bool) -> &'static str {
        if id.len() != 36
            || !id.bytes().enumerate().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
        {
            return "启动标识不可用";
        }
        let path = self.dir.join("boot.txt");
        let prior = crate::integrity::text(&path).unwrap_or_default();
        if prior.trim() == id {
            return "启动标识未变";
        }
        if checking || prior.is_empty() {
            let save = || -> std::io::Result<()> {
                let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
                tmp.write_all(id.as_bytes())?;
                tmp.persist(&path)?;
                Ok(())
            };
            if save().is_err() {
                return "启动标识保存失败";
            }
        }
        if prior.is_empty() {
            "首次记录启动标识"
        } else {
            "检测到重启"
        }
    }
    pub(super) fn ensure_tracked(log: &fs::File, id: &str) -> Outcome<()> {
        let review = Review::replay(Self::read_records(log)?.records);
        if !review.tracked.contains_key(id) {
            return Err("跟踪记录已变化，请重新检查。".into());
        }
        Ok(())
    }
    pub fn keep(&self, t: &Target, b: &Bundle) -> Outcome<()> {
        self.check(t)?;
        let mut log = self.lock_history()?;
        Self::ensure_tracked(&log, &b.id)?;
        let record = Record {
            batch: None,
            time: now(),
            operation: "保留应用".into(),
            package: b.id.clone(),
            label: b.label.clone(),
            version: b.flags.as_ref().map(|f| f.version),
            status: "已核实".into(),
            detail: "已从重启检查中移除，未更改设备。".into(),
        };
        Self::append(&mut log, &record).map_err(|e| format!("保留记录写入失败。{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app, device};
    use super::{Record, Review, Store};
    #[test]
    fn corrupt_lines_do_not_hide_valid_intent_or_swallow_next_append() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let t = device();
        let store = Store::load_at(dir.path(), &t, &[app("a")], true, None).unwrap();
        let path = store.dir.join("history.jsonl");
        let event = |id: &str, op: &str| Record {
            batch: None,
            operation: op.into(),
            package: app(id).id,
            version: Some(3),
            status: "已核实".into(),
            time: "2026".into(),
            label: id.into(),
            detail: String::new(),
        };
        let mut raw = serde_json::to_vec(&event("a", "卸载")).unwrap();
        raw.extend_from_slice(b"\r\n{broken}\n\xff\n");
        raw.extend(serde_json::to_vec(&event("b", "批量卸载")).unwrap());
        raw.extend_from_slice(b"\n{truncated");
        fs::write(&path, &raw).unwrap();
        let history = store.history().unwrap();
        assert_eq!(history.damaged, [2, 3, 5]);
        assert_eq!(Review::replay(history.records).tracked.len(), 2);
        assert_eq!(fs::read(&path).unwrap(), raw);
        store.keep(&t, &app("a")).unwrap();
        let history = store.history().unwrap();
        assert_eq!(history.damaged, [2, 3, 5]);
        assert_eq!(history.records.len(), 3);
        assert!(fs::read(path).unwrap().starts_with(&raw));
        let replay = Review::replay(history.records);
        assert!(!replay.contains(&app("a")) && replay.contains(&app("b")));
    }
    #[test]
    fn review_replays_only_verified_intent() {
        let event = |op: &str, status: &str| Record {
            batch: None,
            operation: op.into(),
            status: status.into(),
            package: "com.demo.test".into(),
            time: String::new(),
            label: String::new(),
            version: Some(1),
            detail: String::new(),
        };
        for op in ["卸载", "批量卸载", "重新卸载"] {
            let r = Review::replay(vec![event(op, "已核实"), event("恢复", "未核实")]);
            assert_eq!(r.tracked.len(), 1);
        }
        for op in ["恢复", "批量恢复", "快照还原", "安装 HAP", "保留应用"] {
            let r = Review::replay(vec![
                event("卸载", "已核实"),
                event(op, "已核实"),
                event("批量卸载", "未成功"),
            ]);
            assert!(r.tracked.is_empty());
        }
    }
    #[test]
    fn uptime_fallback_and_acknowledgement() {
        use super::Uptime;
        let a = Uptime::parse("1798375854\r\n2026-12-27 12:35:50", 1000).unwrap();
        assert_eq!(a.seconds, 904);
        assert!(Uptime::parse("100\npermission denied", 1000).is_none());
        assert!(Uptime::parse("100\n2026-12-27 12:35:50", 1000).is_none());
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load_at(dir.path(), &device(), &[app("a")], true, None).unwrap();
        assert_eq!(store.uptime_status(a, false), "首次记录运行时间");
        let check = |seconds, observed, explicit| {
            store.uptime_status(Uptime { seconds, observed }, explicit)
        };
        assert_eq!(check(964, 1061, false), "未检测到重启（运行时间）");
        assert_eq!(check(1000, 900, false), "运行时间不一致，重启待确认");
        assert_eq!(check(1100, 3000, false), "检测到重启（运行时间）");
        assert_eq!(check(30, 1100, false), "检测到重启（运行时间）");
        assert_eq!(check(32, 1102, true), "检测到重启（运行时间）");
        assert_eq!(check(36, 1106, true), "未检测到重启（运行时间）");
    }
    #[test]
    fn check_acknowledges_only_explicit_boot_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load_at(dir.path(), &device(), &[app("a")], true, None).unwrap();
        let a = "00000000-0000-0000-0000-000000000001";
        let b = "00000000-0000-0000-0000-000000000002";
        assert_eq!(store.boot_status(a, false), "首次记录启动标识");
        assert_eq!(store.boot_status(b, false), "检测到重启");
        assert_eq!(
            store.boot_status("permission denied", true),
            "启动标识不可用"
        );
        assert_eq!(store.boot_status(b, true), "检测到重启");
        assert_eq!(store.boot_status(b, true), "启动标识未变");
    }
}
