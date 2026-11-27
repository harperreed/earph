// ABOUTME: Draws the three palettes that snap to the core: Playlist, Signal and Output.
// ABOUTME: Includes the EQ editor that opens in place inside the Signal palette.
use gpui::{
    BorderStyle, Bounds, Context, Corners, Div, Edges, FontWeight, InteractiveElement, IntoElement,
    ParentElement, PathBuilder, StatefulInteractiveElement, Styled, canvas, div, fill, point,
    prelude::*, px, quad, size,
};

use super::PlayerView;
use super::parts::{
    close_box, foot_note, footer, frame, glyph, glyph_box, key, on_click, pushed_right, row,
    segmented, switch, title_bar,
};
use super::theme::{Theme, Type, number, segment, small};
use crate::layout::Rect;
use crate::model::{Action, Editor, Palette, Player, Stage, Switch, duration};
use crate::tokens::radius;

fn palette_frame(
    title: &'static str,
    selector: &'static str,
    palette: Palette,
    rect: Rect,
    theme: &Theme,
    cx: &mut Context<PlayerView>,
) -> Div {
    let close = close_box(
        selector,
        theme,
        on_click(cx, Action::SetPalette(palette, false)),
    );
    frame(rect, theme)
        .debug_selector(move || selector.into())
        .body()
        .child(title_bar(title, theme, close, None))
}

fn mini_key(label: &'static str, theme: &Theme) -> Div {
    key(theme)
        .w(px(28.0))
        .h(px(24.0))
        .inter(12.5, 12.5)
        .child(label)
}

fn playlist_rows(player: &Player, theme: &Theme, cx: &mut Context<PlayerView>) -> impl IntoElement {
    let rows = player.queue.iter().enumerate().map(|(index, track)| {
        let current = player.current == Some(index);
        let played = player.current.is_some_and(|playing| index < playing);
        let label = if current {
            "▶".to_owned()
        } else {
            format!("{:02}", index + 1)
        };
        row(theme)
            .id(("track", index))
            .debug_selector(move || format!("track-{index}"))
            .cursor_pointer()
            .text_color(if played { theme.sub } else { theme.ink })
            .when(current, |row| row.semibold().bg(theme.current_row_tint))
            .child(number(label).w(px(18.0)).text_color(theme.sub))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(track.title.clone()),
            )
            .child(
                div()
                    .whitespace_nowrap()
                    .text_color(theme.sub)
                    .child(track.artist.clone()),
            )
            .child(
                number(if player.engine_context.is_some() && track.seconds == 0 {
                    "—".into()
                } else {
                    duration(track.seconds)
                })
                .w(px(38.0))
                .text_right(),
            )
            .on_click(super::parts::observed_click(
                cx,
                player,
                Action::PlayTrack(index),
            ))
    });
    div()
        .id("playlist-rows")
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .children(rows)
}

/// The drop zone shown while nothing is queued.
fn drop_zone(available: bool, theme: &Theme, cx: &mut Context<PlayerView>) -> Div {
    let open_hint = if cfg!(target_os = "macos") {
        "⌘O"
    } else {
        "Ctrl+O"
    };
    let logo = Stage::ALL.into_iter().map(|stage| {
        let color = if stage == Stage::Output {
            theme.accent
        } else {
            theme.sub
        };
        glyph_box(14.0).child(glyph(stage, color, 1.0))
    });
    div()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(7.0))
        .mt(px(10.0))
        .mx(px(10.0))
        .border_1()
        .border_dashed()
        .border_color(theme.key_border)
        .rounded(px(radius::KEY))
        .child(div().flex().items_center().gap(px(7.0)).children(logo))
        .child(div().semibold().child("Nothing queued"))
        .child(
            div()
                .text_color(theme.sub)
                .child("Drop files or a folder anywhere on the player."),
        )
        .child(
            key(theme)
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(8.0))
                .font_weight(FontWeight::MEDIUM)
                .id("add-files")
                .when(available, |key| {
                    key.cursor_pointer().on_click(on_click(cx, Action::AddFile))
                })
                .when(!available, |key| key.opacity(0.48))
                .child("Add files…")
                .child(
                    small(open_hint)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.sub),
                ),
        )
}

/// The 380 × 244 playlist.
pub fn playlist(player: &Player, theme: &Theme, rect: Rect, cx: &mut Context<PlayerView>) -> Div {
    let body = if player.queue.is_empty() {
        drop_zone(player.queue_edit_available, theme, cx).into_any_element()
    } else {
        playlist_rows(player, theme, cx).into_any_element()
    };
    palette_frame("Playlist", "playlist", Palette::Playlist, rect, theme, cx)
        .child(body)
        .child(
            footer()
                .child(
                    mini_key("+", theme)
                        .id("playlist-add")
                        .when(player.queue_edit_available, |key| {
                            key.cursor_pointer().on_click(on_click(cx, Action::AddFile))
                        })
                        .when(!player.queue_edit_available, |key| key.opacity(0.48)),
                )
                .child(mini_key("−", theme))
                .when(player.engine_status.is_some(), |footer| {
                    footer.child(
                        key(theme)
                            .id("playlist-add-folder")
                            .debug_selector(|| "playlist-add-folder".into())
                            .px(px(8.0))
                            .h(px(24.0))
                            .when(player.queue_edit_available, |key| {
                                key.cursor_pointer().on_click(
                                    cx.listener(|view, _, _, cx| view.pick_path(true, cx)),
                                )
                            })
                            .when(!player.queue_edit_available, |key| key.opacity(0.48))
                            .child("Open folder…"),
                    )
                })
                .when(player.engine_status.is_none(), |footer| {
                    footer.child(mini_key("···", theme))
                })
                .child(foot_note(player.list_note(), theme)),
        )
}

fn stage_row(
    player: &Player,
    theme: &Theme,
    stage: Stage,
    cx: &mut Context<PlayerView>,
) -> impl IntoElement {
    let (editor, toggle) = match stage {
        Stage::Eq => (Some(Editor::Eq), Some(("switch-eq", Switch::Eq))),
        Stage::Filter => (
            Some(Editor::FilterMenu),
            Some(("switch-filter", Switch::Filter)),
        ),
        Stage::Modulator => (Some(Editor::ModulatorMenu), None),
        Stage::Source | Stage::Gain | Stage::Output => (None, None),
    };
    let open = editor.is_some() && player.editor == editor;
    let value = number(player.stage_value(stage));
    let value = if stage == Stage::Output {
        // The accent chip.
        div()
            .flex_none()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(theme.accent)
            .text_color(theme.display_bg)
            .child(value)
    } else {
        value.text_color(theme.sub)
    };
    let selector = match stage {
        Stage::Eq => "stage-eq",
        Stage::Filter => "stage-filter",
        _ => "stage",
    };
    row(theme)
        .id(("stage", stage as usize))
        .debug_selector(move || selector.into())
        .when(open, |row| row.bg(theme.key_fill).semibold())
        .child(glyph_box(14.0).child(glyph(stage, theme.ink, 1.0)))
        .child(div().flex_1().child(stage.name()))
        .child(value)
        .children(toggle.map(|(id, which)| {
            switch(id, player.switch(which), theme)
                .on_click(on_click(cx, Action::ToggleSwitch(which)))
        }))
        .when_some(editor, |row, editor| {
            row.cursor_pointer()
                .on_click(on_click(cx, Action::ToggleEditor(editor)))
        })
}

/// The response graph: 0 dB line, curve, tinted area and one handle per band.
fn eq_graph(player: &Player, theme: &Theme) -> Div {
    let response = player.response.clone();
    let handles: Vec<((f32, f32), bool)> = player
        .bands
        .iter()
        .enumerate()
        .map(|(index, band)| (band.handle, index == player.band))
        .collect();
    let (ink, accent, window) = (theme.ink, theme.accent, theme.window_solid);
    let plot = canvas(
        |_, _, _| (),
        move |bounds: Bounds<gpui::Pixels>, _, window_context, _| {
            let at = |(x, y): (f32, f32)| {
                point(
                    bounds.left() + bounds.size.width * x,
                    bounds.top() + bounds.size.height * y,
                )
            };
            let zero = at((0.0, 0.5));
            window_context.paint_quad(fill(
                Bounds::new(
                    point(zero.x, zero.y - px(0.5)),
                    size(bounds.size.width, px(1.0)),
                ),
                ink.opacity(0.25),
            ));
            let Some((first, rest)) = response.split_first() else {
                return;
            };
            let mut area = PathBuilder::fill();
            let mut curve = PathBuilder::stroke(px(1.5));
            area.move_to(at(*first));
            curve.move_to(at(*first));
            for sample in rest {
                area.line_to(at(*sample));
                curve.line_to(at(*sample));
            }
            area.line_to(at((1.0, 0.5)));
            area.line_to(zero);
            area.close();
            if let Ok(area) = area.build() {
                window_context.paint_path(area, accent.opacity(0.3));
            }
            if let Ok(curve) = curve.build() {
                window_context.paint_path(curve, ink);
            }
            for (position, selected) in &handles {
                // Selected: 12px, accent fill, 2px outline. Others: 10px, window fill, 1.5px.
                let (reach, outline, inside) = if *selected {
                    (6.0, 2.0, accent)
                } else {
                    (5.0, 1.5, window)
                };
                let centre = at(*position);
                window_context.paint_quad(quad(
                    Bounds::new(
                        point(centre.x - px(reach), centre.y - px(reach)),
                        size(px(reach * 2.0), px(reach * 2.0)),
                    ),
                    Corners::all(px(reach)),
                    inside,
                    Edges::all(px(outline)),
                    ink,
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .left(px(0.0))
    .top(px(0.0))
    .size_full();
    let axis = || div().absolute().bottom(px(4.0)).text_color(theme.sub);
    div()
        .debug_selector(|| "eq-graph".into())
        .flex_1()
        .min_h(px(100.0))
        .relative()
        .overflow_hidden()
        .border_1()
        .border_color(theme.key_border)
        .rounded(px(radius::CONTROL))
        .child(plot)
        .child(axis().left(px(6.0)).child(small("20")))
        .child(
            axis()
                .left(px(0.0))
                .right(px(0.0))
                .flex()
                .justify_center()
                .child(small("1k")),
        )
        .child(axis().right(px(6.0)).child(small("20k")))
}

/// The EQ editor: graph, band chips, the selected band's fields and a status line.
fn eq_editor(player: &Player, theme: &Theme, cx: &mut Context<PlayerView>) -> Div {
    let chips = player.bands.iter().enumerate().map(|(index, band)| {
        div()
            .id(("band", index))
            .flex_1()
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(radius::CONTROL))
            .cursor_pointer()
            .map(|chip| {
                if index == player.band {
                    chip.bg(theme.ink).text_color(theme.on_ink)
                } else {
                    chip.border_1().border_color(theme.key_border)
                }
            })
            .child(segment(band.chip()))
            .on_click(on_click(cx, Action::SelectBand(index)))
    });
    let fields = player.bands.get(player.band).map(|band| {
        [
            ("Type", format!("{} ▾", band.kind.name())),
            ("Freq", band.frequency_text()),
            ("Gain", band.gain_text()),
            ("Q", band.q_text()),
        ]
    });
    let fields = fields.into_iter().flatten().map(|(label, value)| {
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .px(px(7.0))
            .py(px(5.0))
            .border_1()
            .border_color(theme.key_border)
            .rounded(px(radius::CONTROL))
            .child(div().label().text_color(theme.sub).child(label))
            .child(number(value))
    });
    div()
        .debug_selector(|| "eq-editor".into())
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .border_b_1()
        .border_color(theme.row_line)
        .bg(theme.key_fill)
        .child(eq_graph(player, theme))
        .child(
            div().flex().gap(px(4.0)).children(chips).child(
                key(theme)
                    .w(px(28.0))
                    .h(px(26.0))
                    .inter(12.5, 12.5)
                    .child("+"),
            ),
        )
        .child(div().flex().gap(px(4.0)).children(fields))
        .child(
            div()
                .flex()
                .note()
                .text_color(theme.sub)
                .child(format!(
                    "Pre\u{2011}gain {}",
                    crate::model::decibels(player.pre_gain_db)
                ))
                .child(pushed_right("No clipping")),
        )
}

/// The 320 × 300 signal palette; 320 × 552 with the EQ editor open.
pub fn signal(player: &Player, theme: &Theme, rect: Rect, cx: &mut Context<PlayerView>) -> Div {
    let (top, bottom) = Stage::ALL.split_at(3);
    let mut palette = palette_frame("Signal", "signal", Palette::Signal, rect, theme, cx);
    for stage in top {
        palette = palette.child(stage_row(player, theme, *stage, cx));
    }
    if player.editor == Some(Editor::Eq) {
        palette = palette.child(eq_editor(player, theme, cx));
    }
    for stage in bottom {
        palette = palette.child(stage_row(player, theme, *stage, cx));
    }
    palette
        .child(
            div()
                .flex_none()
                .h(px(56.0))
                .pt(px(6.0))
                .px(px(12.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .border_b_1()
                .border_color(theme.row_line)
                .child(div().label().text_color(theme.sub).child("Output rate"))
                .child(segmented(
                    "rate",
                    &player.rates,
                    player.rate,
                    true,
                    theme,
                    cx,
                    Action::SetRate,
                )),
        )
        .child(
            footer()
                .child(
                    switch("switch-bit-perfect", player.bit_perfect, theme)
                        .on_click(on_click(cx, Action::ToggleSwitch(Switch::BitPerfect))),
                )
                .child("Bit\u{2011}perfect")
                .child(foot_note(format!("CPU {}%", player.cpu_percent), theme)),
        )
}

fn live_output(player: &Player, theme: &Theme, rect: Rect, cx: &mut Context<PlayerView>) -> Div {
    let setup = &player.output_setup;
    let devices = setup
        .devices
        .iter()
        .enumerate()
        .map(|(index, device)| {
            let selected = setup.selected.as_deref() == Some(&device.endpoint);
            let endpoint = device.endpoint.clone();
            let context = player.engine_context.clone();
            row(theme)
                .id(("output-device", index))
                .debug_selector(move || format!("output-device-{index}"))
                .child(
                    div()
                        .size(px(12.0))
                        .flex_none()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.ink)
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |radio| {
                            radio.child(div().size(px(6.0)).rounded_full().bg(theme.ink))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .child(device.name.clone()),
                )
                .when(device.name != device.endpoint, |row| {
                    row.child(
                        number(device.endpoint.clone())
                            .max_w(px(96.0))
                            .truncate()
                            .text_color(theme.sub),
                    )
                })
                .when(!selected && setup.can_edit, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            if !view.check_context(&context, cx) {
                                return;
                            }
                            view.input_error = None;
                            if let Some(engine) = &view.engine
                                && let Err(error) = engine.select_output(&view.player, &endpoint)
                            {
                                view.show_error(error);
                            }
                            cx.notify();
                        }))
                })
        })
        .collect::<Vec<_>>();
    let selected_name = setup.selected.as_ref().map(|endpoint| {
        setup
            .devices
            .iter()
            .find(|device| &device.endpoint == endpoint)
            .map_or(endpoint.as_str(), |device| device.name.as_str())
    });
    let footer_label = match (selected_name, setup.approved) {
        (Some(name), true) => format!("Approved · {name}"),
        (Some(name), false) => name.into(),
        (None, _) => "Choose an output to play music".into(),
    };
    palette_frame("Output", "output", Palette::Output, rect, theme, cx)
        .child(
            row(theme)
                .child(div().flex_1().child("Speakers & headphones"))
                .child(
                    key(theme)
                        .id("refresh-outputs")
                        .debug_selector(|| "refresh-outputs".into())
                        .px(px(8.0))
                        .h(px(22.0))
                        .child("Refresh")
                        .when(setup.can_edit, |key| {
                            key.cursor_pointer()
                                .on_click(on_click(cx, Action::RefreshOutputs))
                        })
                        .when(!setup.can_edit, |key| key.opacity(0.48)),
                ),
        )
        .child(
            div()
                .id("output-list")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .children(devices)
                .when(!setup.notice.is_empty(), |list| {
                    list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_color(theme.sub)
                            .child(setup.notice.clone()),
                    )
                }),
        )
        .child(
            footer()
                .child(div().flex_1().min_w(px(0.0)).truncate().child(footer_label))
                .when(selected_name.is_some() && !setup.approved, |footer| {
                    footer.child(
                        key(theme)
                            .id("approve-output")
                            .debug_selector(|| "approve-output".into())
                            .px(px(8.0))
                            .h(px(24.0))
                            .child("Approve output")
                            .when(setup.can_edit, |key| {
                                key.cursor_pointer().on_click(super::parts::observed_click(
                                    cx,
                                    player,
                                    Action::ApproveOutput,
                                ))
                            })
                            .when(!setup.can_edit, |key| key.opacity(0.48)),
                    )
                }),
        )
}

/// The 320 × 244 output palette.
pub fn output(player: &Player, theme: &Theme, rect: Rect, cx: &mut Context<PlayerView>) -> Div {
    if player.engine_status.is_some() {
        return live_output(player, theme, rect, cx);
    }
    let devices = player.devices.iter().enumerate().map(|(index, device)| {
        let selected = index == player.device;
        row(theme)
            .id(("device", index))
            .cursor_pointer()
            .child(
                div()
                    .flex_none()
                    .size(px(12.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.ink)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(selected, |radio| {
                        radio.child(div().size(px(6.0)).rounded_full().bg(theme.ink))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(device.name.clone()),
            )
            .child(number(device.capability.clone()).text_color(theme.sub))
            .on_click(on_click(cx, Action::SetDevice(index)))
    });
    let devices: Vec<_> = devices.collect();
    let transports = segmented(
        "dsd-transport",
        &player.dsd_transports,
        player.dsd_transport,
        false,
        theme,
        cx,
        Action::SetDsdTransport,
    );
    palette_frame("Output", "output", Palette::Output, rect, theme, cx)
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .children(devices)
                .child(
                    row(theme)
                        .child(div().flex_1().child("Exclusive access"))
                        .child(
                            switch("switch-exclusive", player.exclusive, theme)
                                .on_click(on_click(cx, Action::ToggleSwitch(Switch::Exclusive))),
                        ),
                )
                .child(
                    row(theme)
                        .child(div().flex_1().child("DSD transport"))
                        .child(transports),
                )
                .child(
                    row(theme)
                        .child(div().flex_1().child("Buffer"))
                        .child(number(format!("{} ms", player.buffer_ms))),
                ),
        )
        .child(
            footer()
                .child(div().size(px(7.0)).rounded_full().bg(theme.accent))
                .child(player.output_status())
                .child(foot_note(format!("{} dropouts", player.dropouts), theme)),
        )
}
