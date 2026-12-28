use super::*;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Status {
    #[default]
    #[serde(rename = "已核实")]
    Verified,
    #[serde(rename = "未成功")]
    Failed,
    #[serde(rename = "未核实")]
    Unverified,
    #[serde(rename = "未执行")]
    Skipped,
}
impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Verified => "已核实",
            Self::Failed => "未成功",
            Self::Unverified => "未核实",
            Self::Skipped => "未执行",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Group {
    pub id: String,
    pub name: String,
}
impl Group {
    pub fn new(name: &str) -> Self {
        Self {
            id: format!(
                "{}-{}",
                std::process::id(),
                jiff::Timestamp::now().as_nanosecond()
            ),
            name: name.into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Record {
    pub unix_time: i64,
    pub operation: String,
    pub package: String,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub group: Option<Group>,
    #[serde(default)]
    pub schema: u8,
}
impl Record {
    pub fn new(
        op: &Action,
        group: Option<&Group>,
        status: Status,
        detail: &str,
        app: Option<&Package>,
    ) -> Self {
        Self {
            unix_time: jiff::Timestamp::now().as_second(),
            operation: op.label().into(),
            package: op.id().into(),
            status,
            detail: detail.into(),
            group: group.cloned(),
            schema: 1,
            version: app.map(|p| p.version.clone()).filter(|v| !v.is_empty()),
        }
    }
    pub fn time(&self) -> String {
        local_time(self.unix_time)
    }
}
pub(crate) fn local_time(time: i64) -> String {
    jiff::Timestamp::from_second(time)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| "时间未知".into())
}
pub(crate) struct Report {
    pub title: String,
    pub rows: Vec<Record>,
    pub inferred: bool,
}
#[derive(Default)]
pub(crate) struct Archive {
    pub records: Vec<Record>,
    pub batches: Vec<Report>,
    pub damaged: usize,
}
impl Archive {
    fn read(file: impl BufRead) -> Outcome<Self> {
        let mut a = Self::default();
        let mut groups = std::collections::HashMap::new();
        let mut previous = None;
        // Recover subsequent rows even if a write stopped midway through a UTF-8 character.
        for line in file.split(b'\n') {
            let raw = line.map_err(|e| format!("读取历史失败。{e}"))?;
            if raw.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Some(row) = serde_json::from_slice::<Record>(&raw).ok().filter(|r| {
                valid_package(&r.package)
                    && r.schema <= 1
                    && (r.schema == 1
                        || matches!(r.operation.as_str(), "启用" | "停用" | "安装" | "卸载"))
            }) else {
                a.damaged += 1;
                previous = None;
                continue;
            };
            if let Some(g) = &row.group {
                let index = *groups.entry(g.id.clone()).or_insert_with(|| {
                    a.batches.push(Report {
                        title: g.name.clone(),
                        rows: vec![],
                        inferred: false,
                    });
                    a.batches.len() - 1
                });
                a.batches[index].rows.push(row.clone());
                previous = None;
            } else if row.schema == 0 && matches!(row.operation.as_str(), "启用" | "停用") {
                // Old logs only contain verified operations, without batch boundaries.
                let same = previous.is_some_and(|(time, ref op): (i64, String)| {
                    op == &row.operation && (0..=30).contains(&row.unix_time.saturating_sub(time))
                });
                if !same {
                    a.batches.push(Report {
                        title: format!("批量{}", row.operation),
                        rows: vec![],
                        inferred: true,
                    });
                }
                a.batches.last_mut().unwrap().rows.push(row.clone());
                previous = Some((row.unix_time, row.operation.clone()));
            } else {
                previous = None;
            }
            if row.status != Status::Skipped {
                a.records.push(row)
            }
        }
        a.batches.retain(|r| !r.inferred || r.rows.len() > 1);
        a.batches.reverse();
        a.records.reverse();
        Ok(a)
    }
}

impl Profile {
    pub fn history_path(&self) -> PathBuf {
        self.path.with_extension("jsonl")
    }
    pub fn archive(&self) -> Outcome<Archive> {
        match fs::File::open(self.history_path()) {
            Ok(f) => {
                if f.metadata().map_err(|e| e.to_string())?.len() > crate::integrity::HISTORY {
                    return Err("操作历史超过 64 MiB，请先备份归档。".into());
                }
                Archive::read(BufReader::new(std::io::Read::take(
                    f,
                    crate::integrity::HISTORY + 1,
                )))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Archive::default()),
            Err(e) => Err(format!("操作历史读取失败。{e}")),
        }
    }
    pub(crate) fn lock_log(&self) -> Outcome<fs::File> {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(self.history_path())
            .map_err(|e| format!("无法打开操作历史。{e}"))?;
        log.try_lock()
            .map_err(|e| format!("操作历史已被占用。{e}"))?;
        Ok(log)
    }
    pub fn append(&self, rows: &[Record]) -> Outcome<()> {
        if rows.is_empty() {
            return Ok(());
        }
        Self::append_locked(&mut self.lock_log()?, rows)
    }
    pub(crate) fn append_locked(log: &mut fs::File, rows: &[Record]) -> Outcome<()> {
        let mut write = || -> std::io::Result<()> {
            let mut bytes = Vec::new();
            if log.metadata()?.len() > 0 {
                log.seek(SeekFrom::End(-1))?;
                let mut last = [0];
                log.read_exact(&mut last)?;
                if last[0] != b'\n' {
                    bytes.push(b'\n');
                }
            }
            for row in rows {
                serde_json::to_writer(&mut bytes, row)?;
                bytes.push(b'\n');
            }
            log.write_all(&bytes)?;
            log.sync_data()
        };
        write().map_err(|e| format!("操作历史写入失败。{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_new_history_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let p = Profile {
            path: dir.path().join("test.txt"),
            ..Default::default()
        };
        assert!(p.archive().unwrap().records.is_empty());
        let mut raw = String::new();
        for (index, op) in ["启用", "停用"].iter().enumerate() {
            for (i, (id, _, _)) in crate::catalog::GROUPS.iter().enumerate() {
                raw.push_str(
                    &serde_json::json!({"operation":op,"package":id,"unix_time":index*99+i*2})
                        .to_string(),
                );
                raw.push('\n');
            }
        }
        fs::write(p.history_path(), &raw).unwrap();
        let a = p.archive().unwrap();
        assert_eq!(a.records.len(), 50);
        assert_eq!(a.batches.len(), 2);
        assert_eq!(a.batches[0].title, "批量停用");
        assert!(a.batches.iter().all(|b| b.inferred && b.rows.len() == 25));
        assert_eq!(fs::read_to_string(p.history_path()).unwrap(), raw);
        let group = Group::new("还原快照");
        let op = Action::Enable("com.test.a".into());
        p.append(&[
            Record::new(&op, None, Status::Verified, "", None),
            Record::new(&op, Some(&group), Status::Unverified, "断开", None),
            Record::new(
                &Action::Disable("com.test.b".into()),
                Some(&group),
                Status::Skipped,
                "停止",
                None,
            ),
        ])
        .unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(p.history_path())
            .unwrap()
            .write_all(b"invalid\xff\n")
            .unwrap();
        let a = p.archive().unwrap();
        assert_eq!(a.damaged, 1);
        assert_eq!(a.records.len(), 52);
        assert_eq!(a.batches.len(), 3);
        assert!(!a.batches[0].inferred);
        assert_eq!(a.batches[0].rows[1].status, Status::Skipped);
        assert_eq!(a.records[0].detail, "断开");
    }
    #[test]
    #[ignore = "read-only check of the supplied 50-row Android test history"]
    fn verify_device_archive() {
        let path = crate::app_paths::configured_path("CHECK_LOG").unwrap();
        let bytes = fs::read(&path).unwrap();
        let a = Archive::read(bytes.as_slice()).unwrap();
        assert_eq!(a.damaged, 0);
        assert_eq!(a.records.len(), 50);
        assert_eq!(a.batches.len(), 2);
        let expected = crate::catalog::GROUPS
            .iter()
            .map(|s| s.0)
            .collect::<BTreeSet<_>>();
        for (b, op) in a.batches.iter().zip(["停用", "启用"]) {
            assert!(b.inferred);
            assert_eq!(b.rows.len(), 25);
            assert!(
                b.rows.iter().all(|r| r.operation == op
                    && r.status == Status::Verified
                    && r.version.is_none())
            );
            assert_eq!(
                b.rows
                    .iter()
                    .map(|r| r.package.as_str())
                    .collect::<BTreeSet<_>>(),
                expected
            );
            println!(
                "{} {} {} - {}",
                b.title,
                b.rows.len(),
                b.rows[0].time(),
                b.rows[24].time()
            );
        }
        assert_eq!(bytes, fs::read(path).unwrap());
    }
}
