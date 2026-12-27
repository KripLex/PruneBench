use super::*;
use batch::archive::{Archive, Record, Status, local_time};

struct Viewer {
    data: Archive,
    batches: bool,
    index: usize,
    filter: usize,
}
const TABS: [&str; 6] = ["全部", "启用", "停用", "安装", "卸载", "异常"];
const PAGE: usize = 50;

impl Desk {
    pub(super) fn open_archive(&mut self, batches: bool, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(original)) = (self.profile.clone(), self.original.as_ref()) else {
            return;
        };
        if self.busy {
            return;
        }
        let device = original.identity();
        let summary = format!(
            "首次快照 · {} · {} 个应用{}",
            local_time(original.time as i64),
            original.apps.len(),
            if original.historical {
                " · 已关联精简前记录"
            } else {
                ""
            }
        );
        let path = p.history_path();
        let file = path.display().to_string();
        let directory = path.parent().unwrap_or(&path).display().to_string();
        self.busy = true;
        cx.notify();
        let job = cx.background_spawn(async move { p.archive() });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            weak.update_in(cx, |view, w, cx| {
                view.busy = false;
                cx.notify();
                let data = match result {
                    Ok(d) => d,
                    Err(e) => return view.finish(e, true, cx),
                };
                let viewer = cx.new(|_| Viewer {
                    data,
                    batches,
                    index: 0,
                    filter: 0,
                });
                w.open_dialog(cx, move |dialog, w, cx| {
                    dialog
                        .centered()
                        .width(w.rem_size() * 43.)
                        .title(if batches {
                            "批量结果"
                        } else {
                            "操作历史"
                        })
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().text_sm().child(device.clone()))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(summary.clone()),
                                ),
                        )
                        .child(viewer.clone())
                        .when(!batches, |d| {
                            let file = file.clone();
                            d.child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("本机目录 · {directory}")),
                                    )
                                    .child(
                                        Button::new("adb-copy-path")
                                            .ghost()
                                            .small()
                                            .label("复制文件路径")
                                            .tooltip(file.clone())
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    file.clone(),
                                                ))
                                            }),
                                    ),
                            )
                        })
                });
            })
            .ok();
        })
        .detach();
    }
}
fn matches_tab(r: &Record, tab: usize) -> bool {
    match tab {
        0 => true,
        5 => r.status != Status::Verified,
        _ => r.operation == TABS[tab],
    }
}
fn item(r: &Record, i: usize, batch: bool, cx: &App) -> impl IntoElement + use<> {
    let (label, _) = catalog::describe(&r.package);
    let name = if label.is_empty() { &r.package } else { label };
    let muted = cx.theme().muted_foreground;
    let color = match r.status {
        Status::Verified => cx.theme().success,
        Status::Skipped => muted,
        _ => cx.theme().danger,
    };
    let version = r
        .version
        .as_ref()
        .map(|s| format!(" · 版本代码 {s}"))
        .unwrap_or_default();
    let origin = if batch {
        format!("{}. ", i + 1)
    } else if let Some(g) = &r.group {
        format!("{} · ", g.name)
    } else {
        String::new()
    };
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
                        .flex_1()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{origin}{} · {name}", r.operation)),
                )
                .child(div().text_xs().text_color(muted).child(r.time()))
                .child(div().text_xs().text_color(color).child(r.status.label())),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("{}{version}", r.package)),
        )
        .when(!r.detail.is_empty(), |v| {
            v.child(div().text_xs().child(r.detail.clone()))
        })
}
impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut body = v_flex().w_full().gap_2().text_sm();
        if self.data.damaged > 0 {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(format!("有 {} 条记录无法解析，已跳过。", self.data.damaged)),
            );
        }
        let (rows, pages, caption, offset): (Vec<&Record>, usize, String, usize) = if self.batches {
            let Some(report) = self.data.batches.get(self.index) else {
                return body.child("当前设备暂无批量结果。");
            };
            let count = |s: Status| report.rows.iter().filter(|r| r.status == s).count();
            let n = report.rows.len();
            body = body.child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} · {n} 项", report.title)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(report.rows[0].time()),
                    ),
            );
            body = body.child(if report.inferred {
                format!("已核实 {n} 项 · 旧记录按时间和操作推断分组，仅包含成功记录")
            } else {
                format!(
                    "已核实 {}　未成功 {}　未核实 {}　未执行 {}",
                    count(Status::Verified),
                    count(Status::Failed),
                    count(Status::Unverified),
                    count(Status::Skipped)
                )
            });
            (
                report.rows.iter().collect(),
                self.data.batches.len(),
                "批次".into(),
                0,
            )
        } else {
            let all = &self.data.records;
            let mut tabs = h_flex().gap_1();
            for (tab, title) in TABS.iter().enumerate() {
                let n = all.iter().filter(|r| matches_tab(r, tab)).count();
                tabs = tabs.child(
                    Button::new(("adb-log-tab", tab))
                        .ghost()
                        .small()
                        .label(format!("{title} {n}"))
                        .aria_selected(tab == self.filter)
                        .when(tab == self.filter, |b| {
                            b.bg(cx.theme().info.opacity(0.12))
                                .text_color(cx.theme().info)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.filter = tab;
                            this.index = 0;
                            cx.notify();
                        })),
                );
            }
            body = body.child(tabs);
            let matches = all
                .iter()
                .filter(|r| matches_tab(r, self.filter))
                .collect::<Vec<_>>();
            let pages = matches.len().div_ceil(PAGE).max(1);
            let offset = self.index * PAGE;
            let caption = format!("共 {} 条 · 最新在前 · 页码", matches.len());
            (
                matches.into_iter().skip(offset).take(PAGE).collect(),
                pages,
                caption,
                offset,
            )
        };
        let newer = if self.batches {
            "较新批次"
        } else {
            "上一页"
        };
        let older = if self.batches {
            "较早批次"
        } else {
            "下一页"
        };
        body = body.child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{caption} {} / {pages}", self.index + 1)),
                )
                .child(
                    Button::new("adb-newer")
                        .small()
                        .outline()
                        .label(newer)
                        .disabled(self.index == 0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.index = this.index.saturating_sub(1);
                            cx.notify()
                        })),
                )
                .child(
                    Button::new("adb-older")
                        .small()
                        .outline()
                        .label(older)
                        .disabled(self.index + 1 >= pages)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.index = (this.index + 1).min(pages - 1);
                            cx.notify()
                        })),
                ),
        );
        body.child(
            div()
                .id(("adb-archive-list", self.index * TABS.len() + self.filter))
                .max_h(rems(17.))
                .overflow_y_scroll()
                .when(rows.is_empty(), |v| v.child("暂无匹配记录"))
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(i, r)| item(r, i + offset, self.batches, cx)),
                ),
        )
    }
}
