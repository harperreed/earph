// ABOUTME: Draws the core player window and the collapsed bar that replaces it.
// ABOUTME: Holds the black display: track, live signal path and seek line, above the key row.
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderImage, StatefulInteractiveElement, Styled, div, img, prelude::*, px,
    relative,
};

use super::PlayerView;
use super::parts::{
    accent_key, close_box, frame, glyph, glyph_box, icon, key, on_click, shade_box, title_bar,
};
use super::theme::{PIXEL, Theme, Type, display_title, small};
use crate::layout::Rect;
use crate::model::{Action, Palette, Player, Stage, VOLUME_SEGMENTS};
use crate::tokens::radius;

/// The artwork slot: cover art, or a dashed empty box when nothing is loaded.
fn art_slot(art: Option<Arc<RenderImage>>, size: f32, corner: f32, theme: &Theme) -> AnyElement {
    match art {
        Some(image) => img(image)
            .flex_none()
            .size(px(size))
            .rounded(px(corner))
            .into_any_element(),
        None => div()
            .flex_none()
            .size(px(size))
            .rounded(px(corner))
            .border_1()
            .border_dashed()
            .border_color(theme.display_idle)
            .into_any_element(),
    }
}

fn track_row(player: &Player, theme: &Theme, art: Option<Arc<RenderImage>>) -> Div {
    let remaining = player.remaining();
    div()
        .flex()
        .gap(px(12.0))
        .items_center()
        .child(art_slot(art, 56.0, radius::ART, theme))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(display_title(player.title()).truncate())
                .child(
                    div()
                        .inter(11.5, 14.0)
                        .text_color(theme.display_dim)
                        .truncate()
                        .child(player.subtitle()),
                )
                .child(small(player.tag()).text_color(theme.display_dim)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .font_family(PIXEL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(44.0))
                        .line_height(px(39.6))
                        .when(!player.is_loaded(), |time| {
                            time.text_color(theme.display_idle)
                        })
                        .child(player.clock()),
                )
                .when(!remaining.is_empty(), |column| {
                    column.child(small(remaining).text_color(theme.display_dim))
                }),
        )
}

/// The live signal path: a rail, six nodes and the pulses that ride it.
fn signal_strip(player: &Player, theme: &Theme, cx: &mut Context<PlayerView>) -> impl IntoElement {
    let loaded = player.is_loaded();
    let pulses = player.pulses().into_iter().map(|position| {
        // The design positions pulses to a tenth of a percent.
        let shown = (position * 10.0).round() / 1000.0;
        div()
            .absolute()
            .top(px(8.0))
            .left(relative(shown))
            .ml(px(-2.0))
            .w(px(4.0))
            .h(px(3.0))
            .bg(if Player::pulse_is_accent(position) {
                theme.accent
            } else {
                theme.display_text
            })
    });
    let nodes = Stage::ALL.into_iter().map(|stage| {
        let output = stage == Stage::Output;
        let glyph_color = if !loaded {
            theme.display_idle
        } else if output || player.stage_is_hot(stage) {
            theme.accent
        } else {
            theme.display_text
        };
        let label_color = if output && loaded {
            theme.accent
        } else {
            theme.display_dim
        };
        // A 60px column centred on the node, so the label can be wider than the glyph.
        div()
            .absolute()
            .top(px(0.0))
            .left(relative(stage.strip_percent() / 100.0))
            .ml(px(-30.0))
            .w(px(60.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(
                glyph_box(18.0)
                    .bg(theme.display_bg)
                    .child(glyph(stage, glyph_color, 1.0)),
            )
            .child(small(player.stage_label(stage)).text_color(label_color))
    });
    div()
        .id("signal-strip")
        .relative()
        .h(px(44.0))
        .mx(px(22.0))
        .cursor_pointer()
        .on_click(on_click(cx, Action::TogglePalette(Palette::Signal)))
        .child(
            div()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .top(px(9.0))
                .h(px(1.0))
                .bg(theme.display_rail),
        )
        .children(pulses)
        .children(nodes)
}

fn seek_line(player: &Player, theme: &Theme) -> Div {
    let progress = relative(player.progress());
    div()
        .relative()
        .h(px(10.0))
        .flex()
        .items_center()
        .child(div().flex_1().h(px(2.0)).bg(theme.display_rail))
        .when(player.is_loaded(), |line| {
            line.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(4.0))
                    .h(px(2.0))
                    .w(progress)
                    .bg(theme.accent),
            )
            .child(
                div()
                    .absolute()
                    .left(progress)
                    .top(px(1.0))
                    .ml(px(-1.0))
                    .w(px(3.0))
                    .h(px(8.0))
                    .bg(theme.display_text),
            )
        })
}

fn display(
    player: &Player,
    theme: &Theme,
    art: Option<Arc<RenderImage>>,
    cx: &mut Context<PlayerView>,
) -> Div {
    div()
        .debug_selector(|| "display".into())
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .justify_between()
        .bg(theme.display_bg)
        .text_color(theme.display_text)
        .rounded(px(radius::DISPLAY))
        .pt(px(12.0))
        .px(px(12.0))
        .pb(px(8.0))
        .child(track_row(player, theme, art))
        .map(|view| match &player.engine_status {
            Some(status) => view.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(3.0))
                    .child(div().text_sm().child(status.clone()))
                    .when_some(player.uncertain_add.clone(), |row, id| {
                        row.child(
                            div()
                                .id("retry-original-add")
                                .debug_selector(|| "retry-original-add".into())
                                .border_1()
                                .border_color(theme.display_idle)
                                .rounded(px(3.0))
                                .px(px(6.0))
                                .cursor_pointer()
                                .child("Retry add")
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    cx.stop_propagation();
                                    view.input_error = None;
                                    if let Some(engine) = &view.engine
                                        && let Err(error) = engine.retry_add(&id)
                                    {
                                        view.show_error(error);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            ),
            None => view.child(signal_strip(player, theme, cx)),
        })
        .child(if player.engine_context.is_some() {
            let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
            let painted = bounds.clone();
            let context = player.engine_context.clone();
            seek_line(player, theme)
                .id("seek")
                .debug_selector(|| "seek".into())
                .cursor_pointer()
                .child(
                    gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                    if !view.check_context(&context, cx) {
                        return;
                    }
                    let area = bounds.get();
                    if area.size.width > px(0.)
                        && let Some(engine) = &view.engine
                    {
                        match engine.seek((event.position().x - area.origin.x) / area.size.width) {
                            Ok(()) => view.input_error = None,
                            Err(error) => view.show_error(error),
                        }
                        cx.notify();
                    }
                }))
                .into_any_element()
        } else {
            seek_line(player, theme).into_any_element()
        })
}

/// Previous, play / pause and next. `icon_size` and the key sizes differ between core and bar.
fn transport(
    player: &Player,
    theme: &Theme,
    sizes: (f32, f32, Option<f32>),
    icon_size: f32,
    gap: f32,
    cx: &mut Context<PlayerView>,
) -> Div {
    let (side, middle, height) = sizes;
    let sized = |key: Div, width: f32| {
        let key = key.flex_none().w(px(width)).cursor_pointer();
        match height {
            Some(height) => key.h(px(height)),
            None => key,
        }
    };
    let play_icon = if player.playing {
        "icons/pause.svg"
    } else {
        "icons/play.svg"
    };
    let play = if player.is_loaded() {
        accent_key(theme).child(icon(play_icon, icon_size, theme.display_bg))
    } else {
        key(theme).child(icon("icons/play.svg", icon_size, theme.ink))
    };
    div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .gap(px(gap))
        .child(
            sized(key(theme), side)
                .id("previous")
                .child(icon("icons/previous.svg", icon_size, theme.ink))
                .on_click(super::parts::observed_click(cx, player, Action::Previous)),
        )
        .child(
            sized(play, middle)
                .id("play-pause")
                .debug_selector(|| "play-pause".into())
                .when(
                    !player.transport_available && !player.needs_output(),
                    |key| key.opacity(0.48),
                )
                .on_click(super::parts::observed_click(cx, player, Action::PlayPause)),
        )
        .child(
            sized(key(theme), side)
                .id("next")
                .child(icon("icons/next.svg", icon_size, theme.ink))
                .on_click(super::parts::observed_click(cx, player, Action::Next)),
        )
}

fn key_row(player: &Player, theme: &Theme, cx: &mut Context<PlayerView>) -> Div {
    let volume = (0..VOLUME_SEGMENTS).map(|segment| {
        div()
            .id(("volume", segment as usize))
            .flex_1()
            .rounded(px(radius::VOLUME_SEGMENT))
            .cursor_pointer()
            .map(|bar| {
                if segment < player.volume {
                    bar.bg(theme.ink)
                } else {
                    bar.border_1().border_color(theme.key_border)
                }
            })
            .on_click(super::parts::observed_click(
                cx,
                player,
                Action::SetVolume(segment + 1),
            ))
    });
    let volume: Vec<_> = volume.collect();
    let palettes = [
        ("PL", "palette-playlist", Palette::Playlist),
        ("DSP", "palette-signal", Palette::Signal),
        ("OUT", "palette-output", Palette::Output),
    ]
    .map(|(label, id, palette)| {
        let pip = div().size(px(5.0)).rounded_full();
        key(theme)
            .id(id)
            .debug_selector(move || id.into())
            .w(px(36.0))
            .flex_col()
            .gap(px(5.0))
            .cursor_pointer()
            // Filled pip: palette open. Hollow: closed.
            .child(if player.palette_open(palette) {
                pip.bg(theme.ink)
            } else {
                pip.border_1().border_color(theme.sub)
            })
            .child(small(label))
            .on_click(on_click(cx, Action::TogglePalette(palette)))
    });
    div()
        .debug_selector(|| "key-row".into())
        .flex_none()
        .flex()
        .gap(px(10.0))
        .h(px(44.0))
        .child(transport(player, theme, (46.0, 54.0, None), 14.0, 4.0, cx))
        .child(
            div()
                .debug_selector(|| "volume".into())
                .flex_1()
                .flex()
                .gap(px(3.0))
                .children(volume),
        )
        .child(div().flex().gap(px(4.0)).children(palettes))
}

/// The 380 × 300 core player.
pub fn core_window(
    player: &Player,
    theme: &Theme,
    rect: Rect,
    art: Option<Arc<RenderImage>>,
    cx: &mut Context<PlayerView>,
) -> Div {
    let close = close_box("core-close", theme, |_, _, cx| cx.quit());
    let collapse = shade_box("core-collapse", theme, cx).debug_selector(|| "collapse".into());
    frame(rect, theme)
        .debug_selector(|| "core".into())
        .child(title_bar("Player", theme, close, Some(collapse)))
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .p(px(12.0))
                .child(display(player, theme, art, cx))
                .child(key_row(player, theme, cx)),
        )
}

/// The 380 × 46 bar the core collapses to. All of it drags the window.
pub fn collapsed_bar(
    player: &Player,
    theme: &Theme,
    rect: Rect,
    art: Option<Arc<RenderImage>>,
    cx: &mut Context<PlayerView>,
) -> Div {
    let detail = match player.track() {
        Some(track) => format!("{} · {}", track.artist, player.rate_label()),
        None => player.subtitle(),
    };
    frame(rect, theme)
        .debug_selector(|| "collapsed-bar".into())
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .body()
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            crate::host::start_drag(window)
        })
        .child(close_box("bar-close", theme, |_, _, cx| cx.quit()))
        .child(art_slot(art, 28.0, 4.0, theme))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().semibold().truncate().child(player.title()))
                .child(div().note().text_color(theme.sub).truncate().child(detail)),
        )
        .child(
            div()
                .font_family(PIXEL)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(22.0))
                .line_height(px(22.0))
                .child(player.clock()),
        )
        .child(transport(
            player,
            theme,
            (28.0, 28.0, Some(24.0)),
            11.0,
            3.0,
            cx,
        ))
        .child(shade_box("bar-expand", theme, cx).debug_selector(|| "expand".into()))
        .child(
            div()
                .absolute()
                .left(px(0.0))
                .bottom(px(0.0))
                .h(px(2.0))
                .w(relative(player.progress()))
                .bg(theme.accent),
        )
}
