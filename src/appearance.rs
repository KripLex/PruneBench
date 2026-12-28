//! User preferences are independent of the device archives. GPUI already converts
//! the display's physical pixels to logical pixels before laying out the window.
use super::*;
use gpui_kit::component::{ThemeMode, notification::Notification, scroll::ScrollableElement};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

const MIN_ZOOM: u8 = 90;
const MAX_ZOOM: u8 = 130;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    mode: Option<ThemeMode>,
    zoom: u8,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: None,
            zoom: 100,
        }
    }
}
impl Global for Preferences {}

impl Preferences {
    fn load(dir: &Path) -> Self {
        let mut prefs: Self = crate::integrity::read(&dir.join("appearance.json"), 64 * 1024)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        prefs.zoom = prefs.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        prefs
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, &self)?;
        file.persist(dir.join("appearance.json"))?;
        Ok(())
    }

    fn set(self, w: &mut Window, cx: &mut App) {
        if self == *cx.global::<Self>() {
            return;
        }
        cx.set_global(self);
        apply(w, cx);
        if app_paths::data_dir()
            .and_then(|dir| self.save(&dir))
            .is_err()
        {
            w.push_notification(
                Notification::error("无法保存外观设置，本次使用仍然有效。"),
                cx,
            );
        }
    }
}

pub(super) fn bounds(cx: &App) -> Bounds<Pixels> {
    let Some(screen) = cx.primary_display() else {
        return Bounds::centered(None, size(px(1110.), px(760.)), cx);
    };
    let work = screen.visible_bounds();
    let dimensions = initial_size(work.size);
    Bounds::new(
        work.center() - point(dimensions.width / 2., dimensions.height / 2.),
        dimensions,
    )
}

fn initial_size(work: Size<Pixels>) -> Size<Pixels> {
    size(
        (work.width - px(24.)).clamp(px(1.), px(1110.)),
        (work.height - px(56.)).clamp(px(1.), px(760.)),
    )
}

pub(super) fn minimum(initial: Size<Pixels>) -> Size<Pixels> {
    size(initial.width.min(px(820.)), initial.height.min(px(500.)))
}

// Leave room for the 53 rem history dialog and the application toolbar.
// Keep the requested zoom when a smaller monitor temporarily limits it.
fn fitted(zoom: u8, viewport: Size<Pixels>) -> u8 {
    let available = (viewport.width / px(912.)).min(viewport.height / px(560.));
    zoom.min((available * 100.).floor().max(65.) as u8)
}

fn font_size(w: &Window, cx: &App) -> Pixels {
    px(16. * fitted(cx.global::<Preferences>().zoom, w.viewport_size()) as f32 / 100.)
}

struct Palette {
    surface: u32,
    sidebar: u32,
    muted: u32,
    border: u32,
    text: u32,
    secondary: u32,
    accent: u32,
    success: u32,
    caution: u32,
    danger: u32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            surface: 0x171b21,
            sidebar: 0x1e242c,
            muted: 0x262e38,
            border: 0x394451,
            text: 0xecf0f5,
            secondary: 0xb0bfce,
            accent: 0x69d5da,
            success: 0x78dca7,
            caution: 0xffc878,
            danger: 0xff989d,
        }
    } else {
        Palette {
            surface: 0xffffff,
            sidebar: 0xf5f7f9,
            muted: 0xeff3f6,
            border: 0xdce3e8,
            text: 0x192836,
            secondary: 0x4e6173,
            accent: 0x00636d,
            success: 0x12633f,
            caution: 0x854900,
            danger: 0xac2638,
        }
    }
}

struct CompactNavigation(bool);
impl Global for CompactNavigation {}

pub(super) fn compact(cx: &App) -> bool {
    cx.global::<CompactNavigation>().0
}

fn adapt_navigation(w: &Window, font: Pixels, cx: &mut App) {
    let compact = w.viewport_size().height < font * 43.;
    if cx.try_global::<CompactNavigation>().map(|n| n.0) != Some(compact) {
        cx.set_global(CompactNavigation(compact));
        cx.refresh_windows();
    }
}

fn apply(w: &mut Window, cx: &mut App) {
    let mode = cx
        .global::<Preferences>()
        .mode
        .unwrap_or_else(|| w.appearance().into());
    if cx.theme().is_dark() != mode.is_dark() {
        Theme::change(mode, Some(w), cx);
    }
    let font = font_size(w, cx);
    adapt_navigation(w, font, cx);
    let p = palette(mode.is_dark());
    Theme::update(cx, |t| {
        t.font_family = "Microsoft YaHei UI".into();
        t.font_size = font;
        t.background = rgb(p.surface).into();
        t.sidebar = rgb(p.sidebar).into();
        t.muted = rgb(p.muted).into();
        t.border = rgb(p.border).into();
        t.foreground = rgb(p.text).into();
        t.muted_foreground = rgb(p.secondary).into();
        t.info = rgb(p.accent).into();
        t.info_foreground = t.background;
        t.info_hover = rgb(if mode.is_dark() { 0x8fe4e5 } else { 0x00545c }).into();
        t.info_active = rgb(if mode.is_dark() { 0x51b9c0 } else { 0x004750 }).into();
        t.ring = t.info;
        t.success = rgb(p.success).into();
        t.warning = rgb(p.caution).into();
    });
}

pub(super) fn danger(cx: &App) -> Hsla {
    // Text on a canvas has different contrast requirements from a filled button.
    rgb(palette(cx.theme().is_dark()).danger).into()
}

pub(super) fn install(w: &mut Window, cx: &mut Context<Desk>) {
    cx.set_global(
        app_paths::data_dir()
            .map(|d| Preferences::load(&d))
            .unwrap_or_default(),
    );
    apply(w, cx);
    w.observe_window_appearance(|w, cx| {
        if cx.global::<Preferences>().mode.is_none() {
            apply(w, cx);
        }
    })
    .detach();
    cx.observe_window_bounds(w, |_, w, cx| {
        let font = font_size(w, cx);
        adapt_navigation(w, font, cx);
        if cx.theme().font_size != font {
            Theme::update(cx, |t| t.font_size = font);
        }
    })
    .detach();
}

pub(super) fn zoom(delta: i8, w: &mut Window, cx: &mut App) {
    let mut prefs = *cx.global::<Preferences>();
    prefs.zoom = if delta == 0 {
        100
    } else {
        prefs
            .zoom
            .saturating_add_signed(delta)
            .clamp(MIN_ZOOM, MAX_ZOOM)
    };
    prefs.set(w, cx);
}

pub(super) fn open(w: &mut Window, cx: &mut App) {
    if w.has_active_dialog(cx) {
        return;
    }
    w.open_dialog(cx, |dialog, w, cx| {
        let prefs = *cx.global::<Preferences>();
        let t = cx.theme();
        let actual = fitted(prefs.zoom, w.viewport_size());
        let mut hint = format!(
            "系统缩放 {:.0}%  ·  界面缩放 {}%",
            w.scale_factor() * 100.,
            actual
        );
        if actual < prefs.zoom {
            hint.push_str("（已适配窗口，放大窗口可提高缩放）");
        }
        let modes = [
            (None, "跟随系统"),
            (Some(ThemeMode::Light), "浅色"),
            (Some(ThemeMode::Dark), "深色"),
        ];
        let row = |title| {
            h_flex().gap_2().child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
        };
        let body = v_flex()
            .text_sm()
            .gap_3()
            .child(
                row("主题").child(
                    h_flex()
                        .bg(t.muted)
                        .rounded(t.radius)
                        .p_1()
                        .gap_1()
                        .children(modes.into_iter().enumerate().map(|(i, (mode, label))| {
                            workspace::tab(("theme", i), label, prefs.mode == mode, cx)
                                .on_click(move |_, w, cx| Preferences { mode, ..prefs }.set(w, cx))
                        })),
                ),
            )
            .child(
                row("界面缩放")
                    .child(
                        Button::new("smaller")
                            .outline()
                            .small()
                            .icon(IconName::Minus)
                            .accessibility_label("缩小")
                            .disabled(prefs.zoom <= MIN_ZOOM)
                            .on_click(|_, w, cx| zoom(-10, w, cx)),
                    )
                    .child(
                        div()
                            .w(rems(3.5))
                            .text_center()
                            .child(format!("{}%", prefs.zoom)),
                    )
                    .child(
                        Button::new("larger")
                            .outline()
                            .small()
                            .icon(IconName::Plus)
                            .accessibility_label("放大")
                            .disabled(prefs.zoom >= MAX_ZOOM)
                            .on_click(|_, w, cx| zoom(10, w, cx)),
                    )
                    .child(
                        Button::new("reset-zoom")
                            .ghost()
                            .small()
                            .label("重置")
                            .disabled(prefs.zoom == 100)
                            .on_click(|_, w, cx| zoom(0, w, cx)),
                    ),
            )
            .child(
                div()
                    .text_color(t.muted_foreground)
                    .text_size(rems(0.8125))
                    .child(hint),
            )
            .child(
                row("调试工具信任管理")
                    .child(
                        Button::new("manage-adb")
                            .small()
                            .label("ADB…")
                            .on_click(|_, w, cx| tool::manage(tool::Kind::Adb, w, cx)),
                    )
                    .child(
                        Button::new("manage-hdc")
                            .small()
                            .label("HDC…")
                            .on_click(|_, w, cx| tool::manage(tool::Kind::Hdc, w, cx)),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(t.border)
                    .pt_3()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("主窗口快捷键"),
            )
            .child(
                v_flex().gap_2().children(
                    [
                        ("搜索当前列表", "Ctrl + F"),
                        ("刷新当前页面", "F5"),
                        ("全选可操作项（搜索框内选中文字）", "Ctrl + A"),
                        ("退出搜索框或清空勾选", "Esc"),
                        ("操作历史 / 批量结果", "Ctrl + H  /  Ctrl + B"),
                        ("放大 / 缩小 / 重置", "Ctrl + 加号 / 减号 / 0"),
                        ("外观、工具信任与快捷键", "Ctrl + ,"),
                    ]
                    .into_iter()
                    .map(|(label, key)| {
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(label)
                            .child(div().text_color(t.muted_foreground).child(key))
                    }),
                ),
            );
        dialog
            .centered()
            .title("外观、工具信任与快捷键")
            .width(w.rem_size() * 34.)
            .child(
                div()
                    .id("appearance-body")
                    .max_h(panels::list_height(w, 9., 30.))
                    .overflow_y_scrollbar()
                    .child(body),
            )
    });
}
#[cfg(test)]
mod tests {
    use super::{Preferences, ThemeMode, fitted, initial_size, minimum, palette, px, size};

    #[test]
    fn preferences_survive_replacement_and_fall_back_on_bad_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert_eq!(Preferences::load(dir), Preferences::default());
        for mode in [Some(ThemeMode::Dark), Some(ThemeMode::Light), None] {
            let prefs = Preferences { mode, zoom: 120 };
            prefs.save(dir).unwrap();
            assert_eq!(Preferences::load(dir), prefs);
        }
        for (raw, expected) in [(r#"{"zoom":1}"#, 90), (r#"{"zoom":200}"#, 130), ("{", 100)] {
            std::fs::write(dir.join("appearance.json"), raw).unwrap();
            assert_eq!(Preferences::load(dir).zoom, expected);
        }
    }

    #[test]
    fn common_monitor_work_areas_fit_toolbar_and_archive_at_each_zoom() {
        for (width, height, dpis) in [
            (1366., 768., &[1., 1.25, 1.5][..]),
            (1920., 1080., &[1., 1.25, 1.5, 1.75, 2.][..]),
            (2560., 1440., &[1.25, 1.5, 1.75, 2.][..]),
        ] {
            for &dpi in dpis {
                let work = size(px(width / dpi), px(height / dpi - 48.));
                let initial = initial_size(work);
                assert!(initial.height + px(30.) <= work.height && initial.width <= work.width);
                for view in [initial, minimum(initial), work] {
                    for preferred in (90..=130).step_by(10) {
                        let effective = fitted(preferred, view);
                        assert!(effective <= preferred);
                        let rem = px(16. * effective as f32 / 100.);
                        assert!(view.width >= rem * 57. && view.height >= rem * 35.);
                    }
                }
            }
        }
        assert_eq!(fitted(130, size(px(1600.), px(960.))), 130);
        assert_eq!(fitted(100, size(px(1110.), px(760.))), 100);
    }

    fn luminance(rgb: u32) -> f64 {
        let channel = |shift: u32| {
            let v = ((rgb >> shift) & 255) as f64 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    #[test]
    fn text_and_status_contrast_on_lists_and_navigation() {
        for p in [palette(false), palette(true)] {
            for surface in [p.surface, p.muted, p.sidebar] {
                for color in [
                    p.text,
                    p.secondary,
                    p.accent,
                    p.success,
                    p.caution,
                    p.danger,
                ] {
                    let a = luminance(surface) + 0.05;
                    let b = luminance(color) + 0.05;
                    assert!(a.max(b) / a.min(b) >= 4.5, "{color:06x} on {surface:06x}");
                }
            }
        }
    }
}
