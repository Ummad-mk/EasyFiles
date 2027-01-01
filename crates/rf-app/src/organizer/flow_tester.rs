//! EasyFlow zero-write filename tester: lets the user test any made-up filename
//! against the current Organizer rules (adapted via `Flow::from_legacy`) without
//! touching the disk or requiring a non-empty folder.

use std::path::PathBuf;

use gpui::*;
use rf_core::organize::rule::ext_of;
use rf_core::organize::{FileFact, Flow, preview_flow};
use rf_ui::input::{InputEvent, InputState};
use rf_ui::{Icon, IconName as L, h_flex, scrollable, tokens::icon, v_flex};

use crate::t;
use crate::theme::{self, Palette};

pub struct FlowTesterView {
    input: Entity<InputState>,
    probe_gen: u64,
    probed_path: Option<PathBuf>,
    probed_prov: Option<rf_core::organize::Provenance>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl FlowTesterView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("FA24-BSE-094 OS A1.pdf"));
        let _sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.refresh_provenance(cx);
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        input.update(cx, |s, cx| s.focus(window, cx));
        Self { input, probe_gen: 0, probed_path: None, probed_prov: None, focus, _sub }
    }

    /// Probes `Zone.Identifier` off the UI thread only when the typed string
    /// names a real path on disk (FL-01). Made-up filenames stay `None`.
    fn refresh_provenance(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_string();
        self.probe_gen = self.probe_gen.wrapping_add(1);
        let gen_id = self.probe_gen;
        let candidate = PathBuf::from(&typed);
        if !candidate.is_absolute() {
            self.probed_path = None;
            self.probed_prov = None;
            return;
        }
        let task = cx.background_spawn(async move {
            let prov = rf_win::fileinfo::read_zone_info(&candidate);
            (candidate, prov)
        });
        cx.spawn(async move |this, cx| {
            let (path, prov) = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.probe_gen != gen_id {
                    return;
                }
                v.probed_path = Some(path);
                v.probed_prov = prov;
                cx.notify();
            });
        })
        .detach();
    }
}

pub fn open(cx: &mut App) {
    static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OPENING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let bounds = WindowBounds::centered(None, size(px(640.), px(460.)), cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(440.), px(300.))),
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..rf_ui::title_bar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        window.set_window_title(t!("Dosya adı test et"));
        cx.new(|cx| FlowTesterView::new(window, cx))
    });
    cx.spawn(async move |_| {
        let _ = opened.await;
        OPENING.store(false, std::sync::atomic::Ordering::Release);
    })
    .detach();
}

impl Render for FlowTesterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let typed = self.input.read(cx).value().trim().to_string();
        super::ensure(cx);
        let rules = cx.global::<super::Organizer>().file.rules.clone();
        let now_ms = super::now_ms();

        let body: AnyElement = if typed.is_empty() {
            let sample = |id: &'static str, name: &'static str| {
                div()
                    .id(id)
                    .px_2p5()
                    .py_1()
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.text.opacity(0.03))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.input.update(cx, |s, cx| s.set_value(name, window, cx));
                        v.refresh_provenance(cx);
                        cx.notify();
                    }))
                    .child(name)
            };
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_sm().text_color(p.text_secondary).child(t!("Önizlemek için bir dosya adı yazın.")))
                .child(div().text_xs().text_color(p.text_tertiary).child(t!("Örnek dosya adları (tıklayıp test edin):")))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(sample("fl-ex-1", "FA24-BSE-094 OS A1.pdf"))
                        .child(sample("fl-ex-2", "Invoice_2027-01.pdf"))
                        .child(sample("fl-ex-3", "vacation_photo.jpg")),
                )
                .into_any_element()
        } else if rules.is_empty() {
            v_flex()
                .p_4()
                .gap_2p5()
                .child(div().text_sm().text_color(p.text_secondary).child(t!("Henüz kural yok")))
                .child(div().text_xs().text_color(p.text_tertiary).child(t!("Örnek: İndirilenler klasöründeki resimler Resimler\\{year}\\{month} klasörüne gitsin.")))
                .child(
                    h_flex().child(
                        div()
                            .id("fl-open-rules")
                            .px_3()
                            .py_1p5()
                            .rounded(theme::RADIUS_SM)
                            .bg(p.accent)
                            .text_color(p.accent_text)
                            .text_xs()
                            .cursor_pointer()
                            .on_click(|_, _, cx| crate::settings_view::open_and_show_page(crate::settings_view::Page::Organizer, cx))
                            .child(t!("Kuralları aç")),
                    ),
                )
                .into_any_element()
        } else {
            let mut winner_seen = false;
            let rows: Vec<AnyElement> = rules
                .iter()
                .map(|r| {
                    let flow = Flow::from_legacy(r);
                    let typed_path = PathBuf::from(&typed);
                    let display_name = if typed_path.is_absolute() {
                        typed_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| typed.clone())
                    } else {
                        typed.clone()
                    };
                    let kind = super::classify(&ext_of(&display_name).to_lowercase());
                    let path = if typed_path.is_absolute() {
                        typed_path.clone()
                    } else if r.folder.as_os_str().is_empty() {
                        PathBuf::from(&typed)
                    } else {
                        r.folder.join(&typed)
                    };
                    let prov = if self.probed_path.as_ref() == Some(&typed_path) { self.probed_prov.as_ref() } else { None };
                    let fact = FileFact::new(path, 0, now_ms, now_ms, kind);
                    let preview = preview_flow(&flow, &fact, prov, now_ms);
                    let is_winner = r.enabled && preview.matched && !winner_seen;
                    if is_winner {
                        winner_seen = true;
                    }
                    let status_text = if !r.enabled {
                        t!("Kapalı")
                    } else if is_winner {
                        t!("Uyan ilk kural")
                    } else if preview.matched {
                        t!("Eşleşti (sonraki kural)")
                    } else {
                        t!("Eşleşmedi")
                    };
                    let dest_line = preview.simulated_dest.map(|d| d.display().to_string()).unwrap_or_else(|| preview.explanation);
                    v_flex()
                        .p_3()
                        .gap_1()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(if is_winner { p.accent } else { p.border })
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(r.name.clone()))
                                .child(div().flex_1())
                                .child(div().text_xs().text_color(if is_winner { p.accent } else { p.text_tertiary }).child(status_text)),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(dest_line))
                        .into_any_element()
                })
                .collect();
            let list = v_flex().gap_2().p_4().children(rows);
            scrollable::Vertical {
                id: "flow-test-scroll".into(),
                max_height: px(320.),
                content: list,
                mode: crate::folder_view::scrollbar_mode(),
            }
            .into_any_element()
        };

        v_flex()
            .id("flow-tester-root")
            .size_full()
            .bg(p.content_bg)
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            }))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(Icon::new(L::WandSparkles).size(icon::MD).text_color(p.text_secondary))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("Dosya adı test et")))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("fl-hdr-rules")
                            .px_2p5()
                            .py_1()
                            .rounded(theme::RADIUS_SM)
                            .border_1()
                            .border_color(p.border)
                            .text_xs()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .on_click(|_, _, cx| crate::settings_view::open_and_show_page(crate::settings_view::Page::Organizer, cx))
                            .child(t!("Kurallar")),
                    )
                    .child(theme::close_window_button("fl-close", &p)),
            )
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(p.divider)
                    .child(crate::prompt::text_box(&self.input, false, None, p.border, &p)),
            )
            .child(body)
    }
}
