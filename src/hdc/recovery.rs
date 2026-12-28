use super::{Bundle, Flags, Hdc, Outcome, StepError, Target, success, valid};
use serde::Deserialize;
use std::{collections::BTreeMap, thread, time::Duration};

const SETTINGS: &str = "com.huawei.hmos.settings";
const INPUT_FAILED: &str = "手机未接受操作，请核对当前用户、解锁状态和调试授权。";
// HarmonyOS reports a locked screen via aa start, sometimes on stderr
// (non-zero exit), sometimes as text with a successful process exit.
fn screen_locked(reply: &str) -> bool {
    let lower = reply.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_digit())
        .any(|s| s == "10106102")
        || lower.contains("device screen is locked")
        || lower.contains("screen is locked during the application launch")
        || lower.contains("设备已锁屏")
}
const UNSUPPORTED: &str =
    "无法识别手机设置。请解锁手机，打开「设置 → 应用和元服务 → 右上角更多 → 恢复应用」后重试。";
// Restrict the dump to Settings. Never reuse a stale file or log the device's layout.
const LAYOUT: &str = r#"f=$(mktemp /data/local/tmp/dd_settings_XXXXXX) || exit 1; trap 'rm -f "$f"' EXIT; uitest dumpLayout -b com.huawei.hmos.settings -p "$f" && cat "$f""#;

#[derive(Deserialize)]
struct Node {
    attributes: serde_json::Value,
    #[serde(default)]
    children: Vec<Node>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rect(i32, i32, i32, i32);
impl Rect {
    fn parse(s: &str) -> Option<Self> {
        let (a, b) = s.strip_prefix('[')?.strip_suffix(']')?.split_once("][")?;
        let (l, t) = a.split_once(',')?;
        let (r, b) = b.split_once(',')?;
        let rect = Self(
            l.parse().ok()?,
            t.parse().ok()?,
            r.parse().ok()?,
            b.parse().ok()?,
        );
        (rect.0 >= 0
            && rect.1 >= 0
            && rect.2 <= 32768
            && rect.3 <= 32768
            && rect.2 > rect.0
            && rect.3 > rect.1)
            .then_some(rect)
    }
    fn inside(self, outer: Self) -> bool {
        self.0 >= outer.0 && self.1 >= outer.1 && self.2 <= outer.2 && self.3 <= outer.3
    }
    fn center(self) -> (i32, i32) {
        ((self.0 + self.2) / 2, (self.1 + self.3) / 2)
    }
}
impl Node {
    fn get(&self, k: &str) -> &str {
        self.attributes[k].as_str().unwrap_or_default()
    }
    fn is(&self, kind: &str) -> bool {
        self.get("type") == kind
    }
    fn active(&self) -> bool {
        self.get("visible") == "true" && self.get("enabled") == "true"
    }
    fn clickable(&self) -> bool {
        self.active() && self.get("clickable") == "true"
    }
    fn bounds(&self) -> Outcome<Rect> {
        Rect::parse(self.get("bounds")).ok_or_else(|| UNSUPPORTED.into())
    }
    fn collect<'a>(&'a self, nodes: &mut Vec<&'a Node>) {
        nodes.push(self);
        for child in &self.children {
            child.collect(nodes)
        }
    }
    fn nodes(&self) -> Vec<&Self> {
        let mut all = vec![];
        self.collect(&mut all);
        all
    }
    fn title(&self, text: &str) -> bool {
        self.nodes().into_iter().any(|n| {
            n.is("TitleBar")
                && n.nodes()
                    .iter()
                    .any(|v| v.is("Text") && v.active() && v.get("text") == text)
        })
    }
    fn from_dump(out: &str) -> Outcome<Self> {
        let (header, json) = out.split_once('\n').ok_or(UNSUPPORTED)?;
        if !header.starts_with("DumpLayout saved to:") {
            return Err(UNSUPPORTED.into());
        }
        let tree: Node = serde_json::from_str(json).map_err(|_| UNSUPPORTED)?;
        let mut roots = tree.children.into_iter();
        let root = roots.next().ok_or(UNSUPPORTED)?;
        if roots.next().is_some()
            || !root.is("root")
            || root.get("bundleName") != SETTINGS
            || root.get("focused") != "true"
            || root.get("displayId") != "0"
            || !root.active()
            || root
                .nodes()
                .iter()
                .any(|n| matches!(n.get("type"), "Dialog" | "AlertDialog" | "SheetWrapper"))
        {
            return Err(UNSUPPORTED.into());
        }
        Ok(root)
    }
    fn scroll_area(&self) -> Outcome<Option<Rect>> {
        let mut candidates = Vec::new();
        for n in self.nodes() {
            if (n.is("List") || n.is("Scroll")) && n.active() && n.get("scrollable") == "true" {
                let bounds = n.bounds()?;
                if bounds.inside(self.bounds()?) && bounds.3 - bounds.1 > 200 {
                    candidates.push(bounds)
                }
            }
        }
        Ok(candidates.into_iter().max_by_key(|r| r.3 - r.1))
    }
    // Navigation actions are distinct from the install action. A list scan cannot
    // generate a tap on a restore button, even when it opens on the target page.
    fn navigation(&self) -> Outcome<Step> {
        let nodes = self.nodes();
        if self.title("恢复应用") {
            return Ok(Step::Ready);
        }
        if self.title("应用和元服务") {
            if nodes.iter().any(|n| n.is("Menu")) {
                let items: Vec<_> = nodes
                    .iter()
                    .filter(|n| n.is("MenuItem") && n.get("text") == "恢复应用" && n.clickable())
                    .collect();
                if let [item] = items.as_slice() {
                    return Ok(Step::Tap(item.bounds()?));
                }
                return Err(UNSUPPORTED.into());
            }
            let title = nodes
                .iter()
                .find(|n| n.is("Text") && n.get("text") == "应用和元服务")
                .ok_or(UNSUPPORTED)?
                .bounds()?;
            let bar = nodes.iter().find(|n| n.is("TitleBar")).ok_or(UNSUPPORTED)?;
            let mut buttons = vec![];
            for n in bar
                .nodes()
                .into_iter()
                .filter(|n| n.is("Button") && n.clickable())
            {
                let rect = n.bounds()?;
                if rect.0 >= title.2 && rect.1 <= title.center().1 && rect.3 >= title.center().1 {
                    buttons.push(rect);
                }
            }
            return buttons
                .into_iter()
                .max_by_key(|r| r.0)
                .map(Step::Tap)
                .ok_or_else(|| UNSUPPORTED.into());
        }
        if nodes
            .iter()
            .any(|n| n.is("Text") && n.get("text") == "设置")
            && nodes.iter().any(|n| {
                n.get("id").ends_with("_settings.title")
                    || n.get("id") == "__SearchField__homPageSearchInput"
            })
        {
            if let Some(entry) = nodes.iter().find(|n| {
                n.get("id") == "application_and_service_settings.title"
                    && n.get("text") == "应用和元服务"
                    && n.active()
            }) {
                let bounds = entry.bounds()?;
                if bounds.3 - bounds.1 >= 20 {
                    return Ok(Step::Tap(bounds));
                }
            }
            if let Some(area) = self.scroll_area()? {
                return Ok(Step::Scroll(area));
            }
            return Err(UNSUPPORTED.into());
        }
        // Only back out of an unambiguous Settings subpage. Never tap the
        // leading button itself, which may have a different action.
        if nodes.iter().any(|n| {
            matches!(n.get("type"), "Menu" | "MenuItem" | "Popup")
                || n.is("TextInput") && n.get("focused") == "true"
        }) {
            return Err(UNSUPPORTED.into());
        }
        let bars: Vec<_> = nodes
            .iter()
            .filter(|n| n.is("TitleBar") && n.active())
            .collect();
        if let [bar] = bars.as_slice() {
            let parts = bar.nodes();
            let area = bar.bounds()?;
            if area.inside(self.bounds()?)
                && let Some(label) = parts
                    .iter()
                    .find(|n| n.is("Text") && n.active() && !n.get("text").trim().is_empty())
            {
                let title = label.bounds()?;
                if label.get("text") != "设置"
                    && title.inside(area)
                    && parts.iter().any(|n| {
                        n.is("Button")
                            && n.clickable()
                            && n.bounds().is_ok_and(|r| {
                                r.inside(area)
                                    && r.2 <= title.0
                                    && r.1 <= title.center().1
                                    && r.3 >= title.center().1
                            })
                    })
                {
                    return Ok(Step::Back(label.get("text").to_owned()));
                }
            }
        }
        Err(UNSUPPORTED.into())
    }
    fn rows(&self) -> Outcome<Vec<(Bundle, Rect)>> {
        if !self.title("恢复应用") {
            return Err(UNSUPPORTED.into());
        }
        let nodes = self.nodes();
        if nodes.iter().any(|n| n.is("Menu")) {
            return Err(UNSUPPORTED.into());
        }
        let mut rows = vec![];
        for item in nodes.iter().filter(|n| n.is("ListItem")) {
            let parts = item.nodes();
            let buttons: Vec<_> = parts
                .iter()
                .filter(|n| {
                    n.is("Button")
                        && n.clickable()
                        && n.nodes()
                            .iter()
                            .any(|c| c.is("Text") && c.get("text") == "恢复" && c.active())
                })
                .collect();
            if buttons.is_empty() {
                continue;
            }
            let [button] = buttons.as_slice() else {
                return Err(UNSUPPORTED.into());
            };
            let id = button.get("id");
            if !valid(id)
                || !id.contains('.')
                || rows.iter().any(|(b, _): &(Bundle, Rect)| b.id == id)
            {
                return Err("恢复按钮包名缺失或重复，已停止。".into());
            }
            let rect = button.bounds()?;
            if !rect.inside(item.bounds()?) || !rect.inside(self.bounds()?) {
                continue;
            }
            let label = parts
                .iter()
                .find(|n| {
                    n.is("Text")
                        && n.active()
                        && !n.get("text").is_empty()
                        && n.get("text") != "恢复"
                })
                .map(|n| n.get("text"))
                .unwrap_or(id);
            rows.push((
                Bundle {
                    id: id.into(),
                    label: label.into(),
                    flags: None,
                },
                rect,
            ));
        }
        if rows.is_empty() && nodes.iter().any(|n| n.get("text") == "恢复" && n.active()) {
            return Err("未能匹配恢复按钮与应用包名，请检查手机界面。".into());
        }
        Ok(rows)
    }
}
#[derive(PartialEq)]
enum Step {
    Back(String),
    Ready,
    Tap(Rect),
    Scroll(Rect),
}

impl Hdc {
    fn page(&self, t: &Target) -> Outcome<Node> {
        Node::from_dump(&self.shell(&t.serial, LAYOUT)?)
    }
    fn input(&self, t: &Target, gesture: &str) -> Outcome<()> {
        // Recheck the current user at the point of input, including after scrolling.
        let cmd = format!(
            r#"[ "$(bm dump -a | head -n 1)" = "ID: {}:" ] && uitest uiInput {}"#,
            t.user, gesture
        );
        let reply = self.shell(&t.serial, &cmd)?;
        if reply.trim() != "No Error" {
            return Err(INPUT_FAILED.into());
        }
        thread::sleep(Duration::from_millis(450));
        Ok(())
    }
    fn tap(&self, t: &Target, r: Rect) -> Outcome<()> {
        let (x, y) = r.center();
        self.input(t, &format!("click {x} {y}"))
    }
    fn swipe(&self, t: &Target, area: Rect, forward: bool) -> Outcome<()> {
        let x = area.center().0;
        let inset = (area.3 - area.1) / 4;
        let (a, b) = (area.1 + inset, area.3 - inset);
        let (from, to) = if forward { (b, a) } else { (a, b) };
        self.input(t, &format!("swipe {x} {from} {x} {to} 1000"))
    }
    fn start_settings(&self, t: &Target) -> Result<(), StepError> {
        let mut cmd = self.command(&t.serial)?;
        cmd.args([
            "shell",
            "aa start -b com.huawei.hmos.settings -a com.huawei.hmos.settings.MainAbility",
        ]);
        let result = crate::command::run(cmd, 12);
        let out = match result {
            Ok(s) | Err(s) if screen_locked(&s) => return Err(StepError::Locked),
            other => other?,
        };
        success(&out, "start ability successfully")?;
        Ok(())
    }
    pub(crate) fn settings_ready(&self, t: &Target) -> Result<bool, StepError> {
        if !self.verify(t)?.contains(SETTINGS) {
            return Err(UNSUPPORTED.into());
        }
        match self.start_settings(t) {
            Err(StepError::Locked) => Ok(false),
            result => result.map(|_| true),
        }
    }
    // A relock while navigating may only surface as a missing Settings
    // layout. Require an explicit lock response before deciding to retry.
    fn navigate_settings<R>(
        &self,
        t: &Target,
        navigate: impl FnOnce() -> Outcome<R>,
    ) -> Result<R, StepError> {
        self.start_settings(t)?;
        match navigate() {
            Ok(value) => Ok(value),
            Err(e) if screen_locked(&e) => Err(StepError::Locked),
            Err(e) if e == UNSUPPORTED || e == INPUT_FAILED => {
                if self.settings_ready(t)? {
                    Err(e.into())
                } else {
                    Err(StepError::Locked)
                }
            }
            Err(e) => Err(e.into()),
        }
    }
    // A transition may expose the previous title or an empty layout. Only
    // repeat observations here, never a gesture or a restore submission.
    fn navigation_page(&self, t: &Target, last: Option<&Step>) -> Outcome<(Node, Step)> {
        for attempt in 0..3 {
            let observed = self.page(t).and_then(|page| {
                let action = page.navigation()?;
                if Some(&action) == last {
                    return Err(UNSUPPORTED.into());
                }
                Ok((page, action))
            });
            match observed {
                Err(e) if last.is_some() && e == UNSUPPORTED && attempt < 2 => {
                    if !self.settings_ready(t).map_err(|_| INPUT_FAILED)? {
                        return Err(UNSUPPORTED.into());
                    }
                    thread::sleep(Duration::from_millis(450))
                }
                other => return other,
            }
        }
        Err(UNSUPPORTED.into())
    }
    fn open_recovery(&self, t: &Target, refresh: bool) -> Outcome<Node> {
        thread::sleep(Duration::from_millis(500));
        let mut swipes = 0;
        let mut leaving_cached_page = false;
        let mut visited = std::collections::BTreeSet::new();
        let mut returning = true;
        let mut last_back = None;
        for step in 0..20 {
            let (page, action) = self.navigation_page(t, last_back.take().as_ref())?;
            if let Step::Back(ref title) = action {
                if !returning || visited.len() >= 8 || !visited.insert(title.clone()) {
                    return Err(UNSUPPORTED.into());
                }
                self.verify(t)?;
                if action != self.navigation_page(t, None)?.1 {
                    return Err(UNSUPPORTED.into());
                }
                self.input(t, "keyEvent Back")?;
                last_back = Some(action);
                continue;
            }
            returning = false;
            match action {
                // Settings can reuse a stale recovery page across bm uninstall.
                // Re-enter it once for list reads, never for the final button check.
                Step::Ready if refresh && step == visited.len() => {
                    self.input(t, "keyEvent Back")?;
                    leaving_cached_page = true;
                }
                Step::Ready if leaving_cached_page && step == visited.len() + 1 => {
                    return Err("手机未退出旧的恢复页面，请返回「应用和元服务」再重读清单。".into());
                }
                Step::Ready => return Ok(page),
                Step::Tap(rect) if rect.inside(page.bounds()?) => self.tap(t, rect)?,
                Step::Scroll(area) => {
                    self.swipe(t, area, swipes < 4)?;
                    swipes += 1;
                }
                _ => return Err(UNSUPPORTED.into()),
            }
        }
        Err(UNSUPPORTED.into())
    }
    // Rewind a previously scrolled list, then walk overlapping viewports until stable.
    // The caller gets names, never saved screen positions.
    fn walk(&self, t: &Target, wanted: Option<&str>) -> Outcome<Vec<Bundle>> {
        let mut page = self.open_recovery(t, wanted.is_none())?;
        let mut all = BTreeMap::new();
        let mut last = None;
        let mut forward = false;
        for _ in 0..48 {
            let rows = page.rows()?;
            if let Some(id) = wanted
                && rows.iter().any(|(b, _)| b.id == id)
            {
                return Ok(rows.into_iter().map(|(b, _)| b).collect());
            }
            let signature = rows
                .iter()
                .map(|(b, r)| (b.id.clone(), *r))
                .collect::<Vec<_>>();
            for (app, _) in rows {
                all.insert(app.id.clone(), app);
            }
            let Some(area) = page.scroll_area()? else {
                return Ok(all.into_values().collect());
            };
            if last.as_ref() == Some(&signature) {
                if forward {
                    return Ok(all.into_values().collect());
                }
                forward = true;
            }
            last = Some(signature);
            self.swipe(t, area, forward)?;
            page = self.page(t)?;
        }
        Err("恢复清单未能完整读取，请手动检查手机设置。".into())
    }
    pub(crate) fn recoverable(&self, t: &Target) -> Result<Vec<Bundle>, StepError> {
        if !self.verify(t)?.contains(SETTINGS) {
            return Err(UNSUPPORTED.into());
        }
        let mut entries = self.navigate_settings(t, || self.walk(t, None))?;
        let installed = self.verify(t)?;
        entries.retain(|b| !installed.contains(&b.id));
        Ok(entries)
    }
    fn locate_restore(&self, t: &Target, app: &Bundle) -> Outcome<Rect> {
        let missing = "当前恢复清单中没有匹配的应用，请重新读取。";
        if !self.walk(t, Some(&app.id))?.iter().any(|b| b.id == app.id) {
            return Err(missing.into());
        }
        if self.verify(t)?.contains(&app.id) {
            return Err("应用已安装，请刷新。".into());
        }
        // Never replay coordinates captured before the confirmation or user check.
        let page = self.page(t)?;
        let (_, rect) = page
            .rows()?
            .into_iter()
            .find(|(b, _)| b.id == app.id)
            .ok_or(missing)?;
        if rect.2 - rect.0 < 24 || rect.3 - rect.1 < 24 {
            return Err(UNSUPPORTED.into());
        }
        Ok(rect)
    }
    pub(super) fn restore(&self, t: &Target, app: &Bundle) -> Result<Flags, StepError> {
        let rect = self.navigate_settings(t, || self.locate_restore(t, app))?;
        // From here on even a lost acknowledgement must not replay the tap.
        self.tap(t, rect)?;
        for _ in 0..8 {
            if self.verify(t)?.contains(&app.id) {
                let flags = self.inspect(t, &app.id)?;
                if !flags.preinstalled || !flags.enabled || flags.version == 0 {
                    return Err("应用已出现，但未核实预装属性、启用状态或版本，请刷新。".into());
                }
                return Ok(flags);
            }
            thread::sleep(Duration::from_millis(750));
        }
        Err("已请求恢复，尚未检测到应用。请检查手机提示并刷新，勿重复提交。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_explicit_lock_reports_can_resume() {
        for message in [
            "Error Code:10106102 Error Message:The device screen is locked during the application launch",
            "the DEVICE SCREEN IS LOCKED",
            "设备已锁屏",
        ] {
            assert!(screen_locked(message))
        }
        for message in [
            "Error Code:101061020",
            "permission denied",
            "unlock screen failed",
            "USB disconnected",
            "start ability successfully.",
        ] {
            assert!(!screen_locked(message))
        }
    }

    fn sample() -> String {
        let row = json!({
            "attributes":{"type":"ListItem","bounds":"[10,220][780,380]"},
            "children":[
                {"attributes":{"type":"Text","text":"指南针","visible":"true","enabled":"true"}},
                {"attributes":{"type":"Button","id":"com.huawei.hmsapp.compass","visible":"true","enabled":"true",
                    "clickable":"true","bounds":"[600,250][760,350]"},
                    "children":[{"attributes":{"type":"Text","text":"恢复","visible":"true","enabled":"true"}}]}
            ]
        });
        let tree = json!({"attributes":{},"children":[{
            "attributes":{"type":"root","bundleName":SETTINGS,"displayId":"0","focused":"true",
                "bounds":"[0,0][800,1600]","visible":"true","enabled":"true"},
            "children":[
                {"attributes":{"type":"TitleBar"},"children":[
                   {"attributes":{"type":"Text","text":"恢复应用","visible":"true","enabled":"true"}}]},
                row
            ]
        }]});
        format!("DumpLayout saved to:/data/local/tmp/test\n{tree}")
    }
    #[test]
    fn back_requires_a_focused_settings_subpage_with_a_leading_button() {
        let mut page = Node::from_dump(&sample()).unwrap();
        let bar = &mut page.children[0];
        bar.attributes =
            json!({"type":"TitleBar","visible":"true","enabled":"true","bounds":"[0,20][800,150]"});
        bar.children[0].attributes = json!({"type":"Text","text":"无线调试","visible":"true","enabled":"true","bounds":"[160,40][400,110]"});
        assert!(page.navigation().is_err());
        page.children[0].children.push(serde_json::from_value(json!({"attributes":{
            "type":"Button","visible":"true","enabled":"true","clickable":"true","bounds":"[20,30][110,120]"}})).unwrap());
        assert!(matches!(page.navigation(),Ok(Step::Back(s)) if s=="无线调试"));
        page.children[0].children[0].attributes["text"] = json!("设置");
        assert!(page.navigation().is_err());
        page.children[0].children[0].attributes["text"] = json!("系统");
        page.children[1].attributes["type"] = json!("Menu");
        assert!(page.navigation().is_err());
        assert!(Node::from_dump(&sample().replace("ListItem", "Dialog")).is_err());
    }
    #[test]
    fn scoped_row_matches_name_and_current_button() {
        let page = Node::from_dump(&sample()).unwrap();
        assert!(matches!(page.navigation(), Ok(Step::Ready)));
        let entries = page.rows().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0.id, "com.huawei.hmsapp.compass");
        assert_eq!(entries[0].0.label, "指南针");
        assert_eq!(entries[0].1.center(), (680, 300));
    }

    #[test]
    fn stale_or_ambiguous_layout_cannot_restore() {
        for dump in [
            sample().replace(SETTINGS, "other.settings"),
            sample().replace(r#""focused":"true""#, r#""focused":"false""#),
            sample().replace("恢复应用", "应用管理"),
            sample().replace("com.huawei.hmsapp.compass", "bad;id"),
            sample().replace("600,250", "-1,0"),
            sample().replace("760,350", "1000,350"),
            sample().replace(r#""clickable":"true""#, r#""clickable":"false""#),
        ] {
            assert!(Node::from_dump(&dump).and_then(|node| node.rows()).is_err());
        }
        let mut page = Node::from_dump(&sample()).unwrap();
        page.children
            .push(Node::from_dump(&sample()).unwrap().children.pop().unwrap());
        assert!(page.rows().is_err());
    }
    #[test]
    #[ignore = "opens the Settings recovery list on one authorized USB phone, never taps a restore button"]
    fn usb_recovery_list() {
        let h = Hdc::find().unwrap();
        let devs = h.devices().unwrap();
        assert_eq!(devs.len(), 1);
        let (t, _) = h.read(&devs[0]).unwrap();
        let items = h.recoverable(&t).unwrap();
        println!("recoverable={}", items.len());
        for b in items {
            println!("{} {}", b.label, b.id)
        }
    }
}
