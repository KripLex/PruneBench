use super::{Bridge, Device, Outcome};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub(crate) const STAGES: [&str; 9] = [
    "查找已授权设备",
    "核对型号与用户",
    "读取安装包和版本",
    "识别应用类型与启停状态",
    "读取默认服务和保护项",
    "采样进程内存",
    "分析活动服务及绑定",
    "复核当前用户",
    "整理快照和记录",
];
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) struct State {
    pub stage: usize,
    pub packages: usize,
    pub locked: bool,
    pub waiting: bool,
    pub cancelled: bool,
    pub stop_after: bool,
}
#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<Mutex<State>>);
impl Progress {
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn state(&self) -> State {
        *self.0.lock().unwrap()
    }
    pub fn scanning(&self) {
        self.0.lock().unwrap().stage = 1
    }
    pub fn stop(&self) {
        let mut s = self.0.lock().unwrap();
        s.stop_after = true;
        if s.waiting || (1..STAGES.len()).contains(&s.stage) {
            s.cancelled = true;
        }
    }
    pub fn check(&self) -> Outcome<()> {
        if self.state().cancelled {
            Err("任务已取消。".into())
        } else {
            Ok(())
        }
    }
    pub fn stage(&self, n: usize) -> Outcome<()> {
        let mut s = self.0.lock().unwrap();
        if s.cancelled {
            return Err("已停止扫描。".into());
        }
        if s.stage != 0 {
            s.stage = n;
        }
        Ok(())
    }
    pub fn count(&self, n: usize) {
        self.0.lock().unwrap().packages = n
    }
    fn observe(&self, locked: bool, wait: bool) -> Outcome<()> {
        let mut s = self.0.lock().unwrap();
        if s.stop_after && wait {
            s.cancelled = true
        }
        if s.cancelled {
            return Err("已取消等待。".into());
        }
        s.locked = locked;
        s.waiting = wait;
        Ok(())
    }
}
fn flag(value: &str) -> Option<bool> {
    match value.trim() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}
fn trust(raw: &str, user: u32) -> Option<bool> {
    let marker = format!("id={user},");
    raw.lines()
        .filter(|s| s.contains(&marker) && s.contains("(current)"))
        .find_map(|s| flag(s.split_once("deviceLocked=")?.1.split([',', ' ']).next()?))
}
fn policy(raw: &str) -> Option<bool> {
    let get = |key: &str| raw.lines().find_map(|s| flag(s.trim().strip_prefix(key)?));
    get("mIsShowing=")
        .or_else(|| get("showing="))
        .or_else(|| get("mKeyguardShowing="))
}
impl Bridge {
    fn locked(&self, d: &Device, user: u32) -> Option<bool> {
        self.shell(d, &["dumpsys", "trust"])
            .ok()
            .and_then(|s| trust(&s, user))
            .or_else(|| {
                self.shell(d, &["dumpsys", "window", "policy"])
                    .ok()
                    .and_then(|s| policy(&s))
            })
    }
    fn pinned(&self, d: &Device, user: u32, model: &str) -> Outcome<()> {
        if !self.devices()?.contains(d)
            || self.user(d)? != user
            || self.shell(d, &["getprop", "ro.product.model"])? != model
        {
            return Err("设备断开、型号或用户发生变化，已停止。".into());
        }
        Ok(())
    }
    // A normal keyguard does not prevent package queries. After a reboot,
    // wait for credential storage before capturing a first snapshot.
    pub(crate) fn access(
        &self,
        d: &Device,
        user: u32,
        model: &str,
        needs_unlock: bool,
    ) -> Outcome<bool> {
        let mut paused = false;
        loop {
            self.1.check()?;
            if paused {
                self.pinned(d, user, model)?;
            }
            let state = self
                .shell(d, &["am", "get-started-user-state", &user.to_string()])
                .unwrap_or_default();
            let first = matches!(state.trim(), "RUNNING_LOCKED" | "RUNNING_UNLOCKING");
            let locked = self.locked(d, user);
            if !first
                && (((paused || needs_unlock) && locked.is_none())
                    || (paused && !needs_unlock && state.trim() != "RUNNING_UNLOCKED"))
            {
                return Err("无法确认设备已解锁，请检查设备后重试。".into());
            }
            let wait = first || ((needs_unlock || paused) && locked == Some(true));
            self.1.observe(first || locked == Some(true), wait)?;
            if !wait {
                if paused || needs_unlock {
                    self.pinned(d, user, model)?;
                }
                return Ok(paused);
            }
            paused = true;
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(100));
                self.1.check()?;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_user_and_actual_keyguard() {
        let s = "User (id=10, flags=0) (current): trusted=0, deviceLocked=1, strongAuthRequired=0";
        assert_eq!(trust(s, 0), None);
        assert_eq!(trust(s, 10), Some(true));
        assert_eq!(trust(&s.replace("Locked=1", "Locked=0"), 10), Some(false));
        assert_eq!(
            policy("showing=false\nshowingAndNotOccluded=true\nmIsShowing=false"),
            Some(false)
        );
        assert_eq!(policy("deviceHasKeyguard=true"), None);
    }
    #[test]
    fn stop_before_commit_and_during_wait() {
        let p = Progress::default();
        p.scanning();
        p.stop();
        assert!(p.stage(9).is_err());
        let p = Progress::default();
        p.scanning();
        p.stage(9).unwrap();
        p.stop();
        assert!(!p.state().cancelled);
        let p = Progress::default();
        p.observe(true, true).unwrap();
        p.stop();
        assert!(p.observe(false, false).is_err());
    }
}
