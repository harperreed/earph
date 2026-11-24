// ABOUTME: Draws what floats over the cluster: the filter and modulator menus, the command palette and About.
// ABOUTME: These use the popover material and sit above a layer that dismisses them.
use gpui::{
    Context, Div, FontWeight, InteractiveElement, ParentElement, StatefulInteractiveElement,
    Styled, div, prelude::*, px,
};

use super::PlayerView;
use super::parts::{
    accent_key, close_box, frame, glyph, glyph_box, on_click, popover, pushed_right, title_bar,
};
use super::theme::{Theme, Type, command_query, number, small};
use crate::layout::{COMMANDS_WIDTH, MENU_WIDTH, Rect};
use crate::model::{Action, Choice, Player, Stage};
use crate::tokens::radius;

/// A menu of choices with a check column, as drawn for the filter.
pub fn choice_menu(
    choices: &[Choice],
    current: usize,
    position: (f32, f32),
    theme: &Theme,
    cx: &mut Context<PlayerView>,
    action: fn(usize) -> Action,
) -> Div {
    let items = choices.iter().enumerate().map(|(index, choice)| {
        let selected = index == current;
        div()
            .id(("choice", index))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(radius::CONTROL))
            .cursor_pointer()
            .when(selected, |item| item.bg(theme.selected_item_tint))
            .child(div().flex_none().w(px(12.0)).semibold().child(if selected {
                "✓"
            } else {
                ""
            }))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(div().font_weight(FontWeight::MEDIUM).child(choice.name))
                    .when(!choice.description.is_empty(), |text| {
                        text.child(
                            div()
                                .note()
                                .text_color(if selected { theme.ink } else { theme.sub })
                                .child(choice.description),
                        )
                    }),
            )
            .on_click(on_click(cx, action(index)))
    });
    popover(theme)
        .debug_selector(|| "menu".into())
        .left(px(position.0))
        .top(px(position.1))
        .w(px(MENU_WIDTH))
        .p(px(5.0))
        .flex()
        .flex_col()
        .gap(px(1.0))
        .body()
        .children(items)
}

/// The command palette: a query, matching settings and a footer.
pub fn commands(
    player: &Player,
    position: (f32, f32),
    theme: &Theme,
    cx: &mut Context<PlayerView>,
) -> Div {
    let palette = player.commands.clone().unwrap_or_default();
    let matches = player.matching_commands();
    let total = player.all_commands().len();
    let rows = matches.iter().enumerate().map(|(index, command)| {
        let selected = index == palette.selected;
        div()
            .id(("command", index))
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(32.0))
            .px(px(10.0))
            .mx(px(6.0))
            .rounded(px(radius::CONTROL))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.selected_item_tint).semibold())
            .child(
                glyph_box(14.0).children(
                    command
                        .stage
                        .map(|stage: Stage| glyph(stage, theme.ink, 1.0)),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(104.0))
                    .text_color(theme.sub)
                    .child(command.setting),
            )
            .child(div().flex_1().child(command.value.clone()))
            .child(
                small(if command.current { "current" } else { "" })
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.sub),
            )
            .on_click(on_click(cx, command.action))
            .on_click(on_click(cx, Action::CloseCommands))
    });
    popover(theme)
        .debug_selector(|| "commands".into())
        .left(px(position.0))
        .top(px(position.1))
        .w(px(COMMANDS_WIDTH))
        .flex()
        .flex_col()
        .body()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(47.0))
                .px(px(14.0))
                .mb(px(6.0))
                .border_b_1()
                .border_color(theme.row_line)
                .child(div().text_color(theme.sub).child("›"))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        // A browser text field insets its text by 2px.
                        .pl(px(2.0))
                        .flex()
                        .items_center()
                        .child(command_query(palette.query))
                        // The insertion point.
                        .child(div().w(px(1.0)).h(px(17.0)).bg(theme.ink)),
                )
                .child(small("esc").text_color(theme.sub)),
        )
        .children(rows)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .h(px(33.0))
                .px(px(14.0))
                .mt(px(6.0))
                .border_t_1()
                .border_color(theme.row_line)
                .text_color(theme.sub)
                .child(small("↑↓ move"))
                .child(small("↵ run"))
                .child(pushed_right(small(format!(
                    "{} of {} commands",
                    matches.len(),
                    total
                )))),
        )
}

/// The About box.
pub fn about(rect: Rect, theme: &Theme, cx: &mut Context<PlayerView>) -> Div {
    let logo = Stage::ALL.into_iter().map(|stage| {
        let color = if stage == Stage::Output {
            theme.accent
        } else {
            theme.ink
        };
        glyph_box(26.0).child(glyph(stage, color, 2.0))
    });
    let close = close_box("about-close", theme, on_click(cx, Action::CloseAbout));
    frame(rect, theme)
        .debug_selector(|| "about".into())
        .bg(theme.popover_fill)
        .body()
        .child(title_bar("About", theme, close, None))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .px(px(28.0))
                .text_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .mb(px(4.0))
                        .children(logo),
                )
                .child(div().inter(20.0, 24.0).semibold().child("Earph"))
                .child(number(concat!("Version ", env!("CARGO_PKG_VERSION"))).text_color(theme.sub))
                .child(
                    div().line_height(px(18.125)).child(
                        "A small music player for people who like to see where the bits go.",
                    ),
                )
                .child(div().text_color(theme.sub).child(
                    "This is shareware. If you're still using it in 30 days, tell a friend.",
                ))
                .child(
                    accent_key(theme)
                        .id("about-ok")
                        .h(px(28.0))
                        .min_w(px(84.0))
                        .px(px(12.0))
                        .mt(px(6.0))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child("OK")
                        .on_click(on_click(cx, Action::CloseAbout)),
                ),
        )
        .child(
            div()
                .flex_none()
                .h(px(35.0))
                .flex()
                .items_center()
                .justify_center()
                .border_t_1()
                .border_color(theme.row_line)
                .text_color(theme.sub)
                .child(small("© 2026 Harper Reed")),
        )
}
