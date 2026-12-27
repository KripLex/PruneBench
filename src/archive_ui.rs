use super::*;
use batch::archive::{Record, local_time};
use gpui_kit::component::scroll::ScrollableElement;

const PAGE: usize = 50;
const ADB: &[&str] = &["全部", "启用", "停用", "安装", "卸载", "异常"];
const HDC: &[&str] = &["全部", "卸载", "恢复", "安装", "保留", "异常"];
const RESULTS: &[&str] = &["全部", "已核实", "未成功", "未核实", "未执行"];

#[derive(Clone)]
pub(super) struct Item {
    pub position: Option<usize>,
    pub batch_id: Option<String>,
    pub name: String,
    pub package: String,
    pub operation: String,
    pub source: String,
    pub time: String,
    pub version: Option<String>,
    pub status: String,
    pub detail: String,
}
impl From<Record> for Item {
    fn from(r: Record) -> Self {
        Self {
            time: r.time(),
            position: None,
            batch_id: r.group.as_ref().map(|g| g.id.clone()),
            name: catalog::describe(&r.package).0.to_owned(),
            package: r.package,
            operation: r.operation,
            source: r.group.map_or_else(String::new, |g| g.name),
            version: r.version,
            status: r.status.label().to_owned(),
            detail: r.detail,
        }
    }
}
impl From<hdc::store::Record> for Item {
    fn from(r: hdc::store::Record) -> Self {
        Self {
            position: r.batch.as_ref().map(|p| p.index),
            batch_id: r.batch.map(|p| p.id),
            name: r.label,
            package: r.package,
            operation: r.operation,
            source: String::new(),
            time: r.time,
            version: r.version.map(|v| v.to_string()),
            status: r.status,
            detail: r.detail,
        }
    }
}
impl Item {
    fn matches(&self, tab: &str, batch: bool) -> bool {
        if tab == "全部" {
            return true;
        }
        if batch {
            return self.status == tab;
        }
        match tab {
            "异常" => self.status != "已核实",
            "卸载" => matches!(self.operation.as_str(), "卸载" | "批量卸载" | "重新卸载"),
            "恢复" => matches!(self.operation.as_str(), "恢复" | "批量恢复" | "快照还原"),
            "保留" => self.operation == "保留应用",
            "安装" => matches!(self.operation.as_str(), "安装" | "安装 HAP"),
            _ => self.operation == tab,
        }
    }
    fn contains(&self, q: &str) -> bool {
        q.is_empty()
            || [
                self.package.as_str(),
                &self.name,
                &self.detail,
                &self.source,
                &self.operation,
                &self.status,
                &self.time,
                self.version.as_deref().unwrap_or_default(),
                self.batch_id.as_deref().unwrap_or_default(),
            ]
            .iter()
            .any(|s| s.to_lowercase().contains(q))
    }
    fn summary(&self, order: Option<usize>) -> String {
        let mut lines = vec![
            self.name.clone(),
            self.package.clone(),
            format!("{} · {}", self.operation, self.status),
            self.time.clone(),
        ];
        if let Some(v) = &self.version {
            lines.push(format!("版本代码 {v}"))
        }
        if let Some(id) = &self.batch_id {
            lines.push(format!("批次 {id}"))
        }
        if let Some(i) = order.or(self.position) {
            lines.push(format!("执行序号 {i}"))
        }
        lines.extend([self.source.clone(), self.detail.clone()]);
        lines
            .into_iter()
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn open(&self, order: Option<usize>, w: &mut Window, cx: &mut App) {
        let record = self.clone();
        let summary = self.summary(order);
        w.open_dialog(cx, move |dialog, w, cx| {
            let muted = cx.theme().muted_foreground;
            let field = |key: &'static str, text: String| {
                h_flex()
                    .items_start()
                    .gap_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().w_20().flex_shrink_0().text_color(muted).child(key))
                    .child(div().flex_1().min_w_0().child(text))
            };
            let content = v_flex()
                .w_full()
                .text_sm()
                .child(
                    h_flex()
                        .gap_3()
                        .pb_3()
                        .child(panels::app(&record.name, &record.package, cx))
                        .child(panels::copy("copy-id", "复制包名", record.package.clone())),
                )
                .child(field(
                    "操作",
                    if record.source.is_empty() {
                        record.operation.clone()
                    } else {
                        format!("{} · {}", record.operation, record.source)
                    },
                ))
                .child(field("核验结果", record.status.clone()))
                .when(!record.time.is_empty(), |v| {
                    v.child(field("记录时间", record.time.clone()))
                })
                .child(field(
                    "版本代码",
                    record.version.clone().unwrap_or_else(|| "未记录".into()),
                ))
                .when_some(record.batch_id.as_ref(), |v, id| {
                    v.child(field("批次编号", id.clone()))
                })
                .when_some(order.or(record.position), |v, i| {
                    v.child(field("执行序号", format!("第 {i} 项")))
                })
                .child(field(
                    "结果说明",
                    if record.detail.is_empty() {
                        "没有补充说明".into()
                    } else {
                        record.detail.clone()
                    },
                ));
            dialog
                .centered()
                .width(w.rem_size() * 37.)
                .title("记录详情")
                .child(
                    div()
                        .max_h(panels::list_height(w, 13., 24.))
                        .pr_2()
                        .child(content)
                        .overflow_y_scrollbar()
                        .id("record-info"),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(panels::copy("copy-row", "复制记录", summary.clone()))
                        .child(
                            Button::new("back-journal")
                                .outline()
                                .label("返回列表")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        ),
                )
        });
    }
    fn render(
        &self,
        index: usize,
        order: Option<usize>,
        show_time: bool,
        show_version: bool,
        cx: &App,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let (icon, color) = match self.status.as_str() {
            "已核实" => (IconName::Check, workspace::risk_color(Risk::Low, cx)),
            "未执行" => (IconName::Pause, muted),
            "未核实" => (
                IconName::CircleAlert,
                workspace::risk_color(Risk::Medium, cx),
            ),
            _ => (IconName::CircleAlert, workspace::risk_color(Risk::High, cx)),
        };
        let operation = v_flex()
            .w_20()
            .flex_shrink_0()
            .gap_1()
            .child(self.operation.clone())
            .when(order.is_none() && !self.source.is_empty(), |v| {
                v.child(div().text_xs().text_color(muted).child(self.source.clone()))
            });
        let version = self.version.as_deref().unwrap_or("—");
        let item = self.clone();
        let line = h_flex()
            .w_full()
            .gap_3()
            .when_some(order, |v, i| {
                v.child(
                    div()
                        .w_8()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(muted)
                        .child(i.to_string()),
                )
            })
            .child(panels::app(&self.name, &self.package, cx))
            .child(operation)
            .when(show_version, |line| {
                line.child(
                    div()
                        .w_24()
                        .flex_shrink_0()
                        .text_xs()
                        .child(version.to_owned()),
                )
            })
            .when(show_time, |v| {
                let (date, time) = self.time.split_once(' ').unwrap_or((&self.time, ""));
                v.child(
                    v_flex()
                        .w(rems(7.))
                        .gap_1()
                        .flex_shrink_0()
                        .text_xs()
                        .child(date.to_owned())
                        .child(div().text_color(muted).child(time.to_owned())),
                )
            })
            .child(
                h_flex()
                    .w_20()
                    .flex_shrink_0()
                    .gap_1()
                    .text_color(color)
                    .child(Icon::new(icon).small())
                    .child(self.status.clone()),
            )
            .child(
                Button::new(("record-info", index))
                    .small()
                    .outline()
                    .label("详情…")
                    .accessibility_label(format!("查看 {} 的记录详情", self.package))
                    .on_click(move |_, w, cx| item.open(order, w, cx)),
            );
        panels::row(cx)
            .flex_col()
            .items_stretch()
            .gap_1()
            .child(line)
            .when(self.status != "已核实" && !self.detail.is_empty(), |v| {
                v.child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(muted)
                        .child(self.detail.clone()),
                )
            })
    }
}
pub(super) struct Report {
    pub title: String,
    pub note: String,
    pub rows: Vec<Item>,
}
pub(super) enum Content {
    History {
        rows: Vec<Item>,
        file: String,
        harmony: bool,
    },
    Batches(Vec<Report>),
}
pub(super) struct Journal {
    pub device: String,
    pub baseline: String,
    pub warning: String,
    pub content: Content,
}
struct Viewer {
    journal: Journal,
    batch: usize,
    page: usize,
    filter: usize,
    days: u8,
    search: Entity<InputState>,
    _sub: Subscription,
    scroll: ScrollHandle,
}
impl Journal {
    pub fn open(self, w: &mut Window, cx: &mut App) {
        let batches = matches!(self.content, Content::Batches(_));
        let viewer = cx.new(|cx: &mut Context<Viewer>| {
            let search = cx.new(|cx| {
                InputState::new(w, cx).placeholder(if batches {
                    "搜索所有批次、应用或包名"
                } else {
                    "搜索应用、日期、版本或结果"
                })
            });
            let sub = cx.subscribe_in(&search, w, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.batch = 0;
                    this.turn_page(0, cx);
                }
            });
            Viewer {
                journal: self,
                batch: 0,
                page: 0,
                filter: 0,
                days: 0,
                search,
                _sub: sub,
                scroll: ScrollHandle::new(),
            }
        });
        let focus = viewer.read(cx).search.clone();
        w.open_dialog(cx, move |dialog, w, _| {
            dialog
                .centered()
                .width(w.rem_size() * 53.)
                .title(if batches {
                    "批量结果"
                } else {
                    "操作历史"
                })
                .child(viewer.clone())
        });
        w.defer(cx, move |w, cx| focus.update(cx, |s, cx| s.focus(w, cx)));
    }
}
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
                let content = if batches {
                    Content::Batches(
                        data.batches
                            .into_iter()
                            .map(|b| Report {
                                title: b.title,
                                note: if b.inferred {
                                    "旧记录按时间和操作推断分组，仅包含成功记录。".into()
                                } else {
                                    String::new()
                                },
                                rows: b.rows.into_iter().map(Item::from).collect(),
                            })
                            .collect(),
                    )
                } else {
                    Content::History {
                        rows: data.records.into_iter().map(Item::from).collect(),
                        file,
                        harmony: false,
                    }
                };
                Journal {
                    device,
                    baseline: summary,
                    warning: if data.damaged > 0 {
                        format!("已跳过 {} 条无法解析的记录，原文件已保留。", data.damaged)
                    } else {
                        String::new()
                    },
                    content,
                }
                .open(w, cx);
            })
            .ok();
        })
        .detach();
    }
}

impl Viewer {
    fn turn_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }
    fn switch_batch(&mut self, batch: usize, cx: &mut Context<Self>) {
        self.batch = batch;
        self.filter = 0;
        self.turn_page(0, cx);
    }
}

#[derive(Default)]
struct Dates(Option<(String, String)>);
impl Dates {
    fn new(days: u8, today: jiff::civil::Date) -> Self {
        if days == 0 {
            return Self(None);
        }
        let from = today.saturating_sub(jiff::Span::new().days(i64::from(days) - 1));
        Self(Some((from.to_string(), today.to_string())))
    }
    fn includes(&self, time: &str) -> bool {
        self.0.as_ref().is_none_or(|(from, to)| {
            time.get(..10)
                .is_some_and(|day| day >= from.as_str() && day <= to.as_str())
        })
    }
}
impl Render for Viewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let journal = &self.journal;
        let search = self.search.clone();
        let mut body = v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .key_context("Workspace")
            .on_action(move |_: &workspace::FindApp, w, cx| {
                search.update(cx, |s, cx| s.focus(w, cx))
            })
            .child(panels::context(&journal.device, &journal.baseline, cx));
        let query = self.search.read(cx).value().trim().to_lowercase();
        let dates = Dates::new(self.days, jiff::Zoned::now().date());
        let mut notice = journal.warning.clone();
        let controls = h_flex()
            .gap_1()
            .flex_wrap()
            .children(
                [
                    (0u8, "全部时间"),
                    (1, "今天"),
                    (7, "近 7 天"),
                    (30, "近 30 天"),
                ]
                .into_iter()
                .map(|(days, label)| {
                    workspace::tab(("record-time", days as usize), label, self.days == days, cx)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.days = days;
                            view.batch = 0;
                            view.turn_page(0, cx)
                        }))
                }),
            )
            .child(div().flex_1())
            .child(
                div().w(rems(19.)).child(
                    Input::new(&self.search)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            );
        body = body.child(controls);
        let mut row_query = query.as_str();
        let mut height_limit = 24.;
        let (items, tabs, file) = match &journal.content {
            Content::History {
                rows,
                file,
                harmony,
            } => (rows, if *harmony { HDC } else { ADB }, Some(file)),
            Content::Batches(reports) => {
                // Size for the underlying reports, not each keystroke or status tab.
                let longest = reports.iter().map(|r| r.rows.len()).max().unwrap_or(0);
                height_limit = (longest as f32 * 4.5).clamp(8., 24.);
                let matching = reports
                    .iter()
                    .filter(|r| {
                        let title = r.title.to_lowercase().contains(&query);
                        r.rows
                            .iter()
                            .any(|i| dates.includes(&i.time) && (title || i.contains(&query)))
                    })
                    .collect::<Vec<_>>();
                let n = matching.len();
                let Some(report) = matching.get(self.batch) else {
                    return body
                        .when(!notice.is_empty(), |v| {
                            v.child(div().text_color(appearance::danger(cx)).child(notice))
                        })
                        .child(
                            v_flex()
                                .h(panels::list_height(
                                    w,
                                    14.,
                                    if reports.is_empty() {
                                        8.
                                    } else {
                                        height_limit + 10.
                                    },
                                ))
                                .justify_center()
                                .child(panels::empty(
                                    if reports.is_empty() {
                                        "当前设备暂无批量结果"
                                    } else {
                                        "没有匹配的批次，请调整日期或搜索词"
                                    },
                                    cx,
                                )),
                        );
                };
                if report.title.to_lowercase().contains(&query) {
                    row_query = ""
                }
                if !report.note.is_empty() {
                    if !notice.is_empty() {
                        notice.push(' ')
                    }
                    notice.push_str(&report.note);
                }
                let time = report.rows.first().map_or("", |r| r.time.as_str());
                let verified = report.rows.iter().filter(|r| r.status == "已核实").count();
                let summary = format!("整批已核实 {verified} / {} 项", report.rows.len());
                body = body.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(report.title.clone()),
                        )
                        .child(div().text_xs().text_color(muted).child(time.to_owned()))
                        .child(
                            div()
                                .text_sm()
                                .text_color(workspace::accent(cx))
                                .child(summary),
                        )
                        .child(div().flex_1())
                        .when(n > 1, |v| {
                            v.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("批次 {} / {n}", self.batch + 1)),
                            )
                            .child(
                                Button::new("newer")
                                    .small()
                                    .outline()
                                    .label("较新批次")
                                    .disabled(self.batch == 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.switch_batch(this.batch.saturating_sub(1), cx)
                                    })),
                            )
                            .child(
                                Button::new("older")
                                    .small()
                                    .outline()
                                    .label("较早批次")
                                    .disabled(self.batch + 1 >= n)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.switch_batch((this.batch + 1).min(n - 1), cx)
                                    })),
                            )
                        }),
                );
                (&report.rows, RESULTS, None)
            }
        };
        let batch = file.is_none();
        let (counts, rows) = filter_items(
            items,
            tabs,
            batch,
            self.filter,
            row_query,
            self.page,
            &dates,
        );
        let total = counts[self.filter];
        let pages = total.div_ceil(PAGE).max(1);
        let show_time = !batch || items.iter().any(|r| !r.time.is_empty());
        let show_version = items.iter().any(|r| r.version.is_some());
        let bar = h_flex()
            .gap_1()
            .flex_wrap()
            .children(tabs.iter().enumerate().map(|(tab, title)| {
                workspace::tab(
                    ("record-filter", tab),
                    format!("{title} {}", counts[tab]),
                    self.filter == tab,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = tab;
                    this.turn_page(0, cx)
                }))
            }));
        let header = panels::heading(cx)
            .when(batch, |v| v.child(div().w_8().child("序号")))
            .child(div().flex_1().child("应用 / 包名"))
            .child(div().w_20().child("操作"))
            .when(show_version, |v| v.child(div().w_24().child("版本代码")))
            .when(show_time, |v| v.child(div().w(rems(7.)).child("操作时间")))
            .child(div().w_20().child("核验结果"))
            .child(div().w(rems(3.5)).text_right().child("查看"));
        let reserved = if batch { 22. } else { 21. } + if notice.is_empty() { 0. } else { 2.5 };
        let list = div()
            .id("record-list")
            .h(if items.is_empty() {
                w.rem_size() * 7.
            } else {
                panels::list_height(w, reserved, height_limit)
            })
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when(total == 0, |v| {
                v.child(panels::empty(
                    if items.is_empty() {
                        "当前设备暂无操作记录"
                    } else {
                        "没有符合筛选条件的记录"
                    },
                    cx,
                ))
            })
            .children(rows.into_iter().map(|i| {
                items[i].render(
                    i,
                    batch.then_some(items[i].position.unwrap_or(i + 1)),
                    show_time,
                    show_version,
                    cx,
                )
            }))
            .vertical_scrollbar(&self.scroll);
        let pager = h_flex()
            .gap_2()
            .h_6()
            .text_xs()
            .text_color(muted)
            .child(format!(
                "匹配 {total} / {} 条 · {}",
                items.len(),
                if batch {
                    "按执行顺序"
                } else {
                    "最新在前"
                }
            ))
            .child(div().flex_1())
            .when(pages > 1, |v| {
                v.child(format!("第 {} / {pages} 页", self.page + 1))
                    .child(
                        Button::new("prev")
                            .small()
                            .outline()
                            .label("上一页")
                            .disabled(self.page == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.turn_page(this.page.saturating_sub(1), cx)
                            })),
                    )
                    .child(
                        Button::new("next")
                            .small()
                            .outline()
                            .label("下一页")
                            .disabled(self.page + 1 >= pages)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.turn_page((this.page + 1).min(pages - 1), cx)
                            })),
                    )
            });
        body.when(!notice.is_empty(), |v| {
            let color = if journal.warning.is_empty() {
                muted
            } else {
                appearance::danger(cx)
            };
            v.child(div().text_xs().text_color(color).child(notice))
        })
        .child(bar)
        .child(v_flex().child(header).child(list))
        .child(pager)
        .when_some(file, |v, path| {
            v.child(
                h_flex()
                    .gap_3()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(path.clone()),
                    )
                    .child(panels::copy("copy-history", "复制文件路径", path.clone())),
            )
        })
    }
}

// Preserve the original execution index even after filtering and paging.
fn filter_items(
    items: &[Item],
    tabs: &[&str],
    batch: bool,
    filter: usize,
    query: &str,
    page: usize,
    dates: &Dates,
) -> (Vec<usize>, Vec<usize>) {
    let mut counts = vec![0; tabs.len()];
    let mut rows = Vec::new();
    for (index, item) in items
        .iter()
        .enumerate()
        .filter(|(_, item)| dates.includes(&item.time) && item.contains(query))
    {
        for (tab, label) in tabs.iter().enumerate() {
            if item.matches(label, batch) {
                if tab == filter && counts[tab] / PAGE == page {
                    rows.push(index);
                }
                counts[tab] += 1;
            }
        }
    }
    (counts, rows)
}

#[cfg(test)]
mod tests {
    use super::{HDC, Item, RESULTS, filter_items};
    #[test]
    fn date_bounds_use_calendar_days() {
        let day = jiff::civil::date(2026, 1, 2);
        let range = super::Dates::new(7, day);
        assert!(range.includes("2025-12-27 00:00:00 +08:00"));
        assert!(!range.includes("2025-12-26 23:59:59"));
        assert!(!range.includes("2026-01-03 00:00:00"));
        assert!(!range.includes(""));
        assert!(super::Dates::new(1, day).includes("2026-01-02 23:59:59"));
    }
    #[test]
    fn history_search_paging_and_original_batch_positions() {
        let mut items = (0..103)
            .map(|i| Item {
                position: None,
                batch_id: None,
                name: "日历".into(),
                package: format!("com.Example.calendar{i}"),
                operation: "快照还原".into(),
                source: String::new(),
                time: String::new(),
                version: None,
                status: "已核实".into(),
                detail: String::new(),
            })
            .collect::<Vec<_>>();
        items[1].operation = "重新卸载".into();
        items[1].status = "未核实".into();
        items[102].status = "未成功".into();
        items[102].detail = "权限受限".into();
        let (counts, page) = filter_items(
            &items,
            HDC,
            false,
            2,
            "example",
            2,
            &super::Dates::default(),
        );
        assert_eq!(counts, [103, 1, 102, 0, 0, 2]);
        assert_eq!(page, [101, 102]);
        assert_eq!(
            filter_items(&items, HDC, false, 5, "权限", 0, &super::Dates::default()).1,
            [102]
        );
        items[99].status = "未执行".into();
        items[99].version = Some("12042".into());
        items[99].batch_id = Some("round6".into());
        items[99].time = "2026-01-01 08:02:00".into();
        assert!(items[99].summary(Some(100)).contains("执行序号 100"));
        for query in ["round6", "12042", "2026-01-01"] {
            assert_eq!(
                filter_items(&items, RESULTS, true, 0, query, 0, &super::Dates::default()).1,
                [99]
            );
        }
        assert_eq!(
            filter_items(&items, RESULTS, true, 4, "", 0, &super::Dates::default()).1,
            [99]
        );
        assert_eq!(
            filter_items(&items, RESULTS, true, 3, "", 0, &super::Dates::default()).1,
            [1]
        );
    }
}
