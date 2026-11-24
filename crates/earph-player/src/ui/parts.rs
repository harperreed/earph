// ABOUTME: Builds the pieces every window shares: frames, title bars, keys, switches, rows and glyphs.
// ABOUTME: Keeps the handoff's measurements in one place so windows cannot drift apart.
use gpui::{
    AnyElement, App, BorderStyle, Bounds, BoxShadow, ClickEvent, Context, Corners, Div, Edges,
    Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder, Pixels,
    Stateful, StatefulInteractiveElement, Styled, Svg, Window, canvas, div, point, prelude::*, px,
    quad, svg, transparent_black,
};

use super::PlayerView;
use super::theme::{Theme, Type, color, number, segment};
use crate::layout::Rect;
use crate::model::{Action, Stage};
use crate::tokens::radius;

/// A click handler that applies one action to the player.
pub fn on_click(
    cx: &mut Context<PlayerView>,
    action: Action,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |view, _: &ClickEvent, window, cx| {
        cx.stop_propagation();
        view.act(action, window, cx);
    })
}

pub fn observed_click(
    cx: &mut Context<PlayerView>,
    player: &crate::model::Player,
    action: Action,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let context = player.engine_context.clone();
    cx.listener(move |view, _, window, cx| {
        cx.stop_propagation();
        if view.check_context(&context, cx) {
            view.act(action, window, cx);
        }
    })
}

fn shadow(y: f32, blur: f32, alpha: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(0x000000, alpha),
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
    }]
}

fn placed(rect: Rect) -> Div {
    div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
}

/// A window: window material, 1px border, 12px corners and the window shadow.
pub fn frame(rect: Rect, theme: &Theme) -> Div {
    placed(rect)
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(theme.ink)
        .bg(theme.window_fill)
        .border_1()
        .border_color(theme.window_border)
        .rounded(px(radius::WINDOW))
        .shadow(shadow(16.0, 44.0, 0.24))
}

/// A popover: the more opaque material, 10px corners and the deeper shadow.
pub fn popover(theme: &Theme) -> Div {
    div()
        .absolute()
        .overflow_hidden()
        .text_color(theme.ink)
        .bg(theme.popover_fill)
        .border_1()
        .border_color(theme.window_border)
        .rounded(px(radius::POPOVER))
        .shadow(shadow(22.0, 60.0, 0.38))
}

fn title_box(id: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(11.0))
        .border_1()
        .border_color(theme.sub)
        .cursor_pointer()
        // The box sits inside a drag region; pressing it must not start a window move.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The round close box.
pub fn close_box(
    id: &'static str,
    theme: &Theme,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    title_box(id, theme).rounded_full().on_click(close)
}

/// The collapse / expand box: a rounded square with a bar through the middle.
pub fn shade_box(id: &'static str, theme: &Theme, cx: &mut Context<PlayerView>) -> Stateful<Div> {
    title_box(id, theme)
        .rounded(px(3.0))
        .flex()
        .items_center()
        .justify_center()
        .child(div().w(px(5.0)).h(px(1.0)).bg(theme.sub))
        .on_click(on_click(cx, Action::ToggleCollapsed))
}

fn pinstripes(theme: &Theme) -> Div {
    div()
        .flex_1()
        .h(px(5.0))
        .border_t_1()
        .border_b_1()
        .border_color(theme.row_line)
}

/// The 24px title bar. All of it drags the window.
pub fn title_bar(
    title: &'static str,
    theme: &Theme,
    close: Stateful<Div>,
    collapse: Option<Stateful<Div>>,
) -> Div {
    div()
        .flex_none()
        .h(px(24.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .border_b_1()
        .border_color(theme.row_line)
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            crate::host::start_drag(window)
        })
        .child(close)
        .child(pinstripes(theme))
        .child(div().inter(11.5, 14.0).semibold().child(title))
        .child(pinstripes(theme))
        .children(collapse)
}

/// A flat key: a border and a fill.
pub fn key(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius::KEY))
        .border_1()
        .border_color(theme.key_border)
        .bg(theme.key_fill)
        .text_color(theme.ink)
}

/// A key filled with the accent.
pub fn accent_key(theme: &Theme) -> Div {
    key(theme)
        .border_color(theme.accent)
        .bg(theme.accent)
        .text_color(theme.display_bg)
}

pub fn icon(path: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .size(px(size))
        .text_color(color)
}

/// A flat switch: a pill outline, filled when on.
pub fn switch(id: &'static str, on: bool, theme: &Theme) -> Stateful<Div> {
    let knob = div().size(px(10.0)).rounded_full();
    let pill = div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_none()
        .w(px(26.0))
        .h(px(14.0))
        .p(px(1.0))
        .border_1()
        .border_color(theme.ink)
        .rounded(px(7.0))
        .flex()
        .cursor_pointer();
    if on {
        pill.justify_end()
            .bg(theme.ink)
            .child(knob.bg(theme.on_ink))
    } else {
        pill.justify_start().child(knob.bg(theme.ink))
    }
}

/// A segmented control. `stretch` gives every segment the same width.
pub fn segmented(
    id: &'static str,
    labels: &[&'static str],
    selected: usize,
    stretch: bool,
    theme: &Theme,
    cx: &mut Context<PlayerView>,
    action: fn(usize) -> Action,
) -> Div {
    let last = labels.len().saturating_sub(1);
    let inner = px(radius::CONTROL - 1.0);
    let segments = labels.iter().enumerate().map(|(index, label)| {
        div()
            .id((id, index))
            .h(px(24.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(stretch, |cell| cell.flex_1())
            .when(index == 0, |cell| cell.rounded_l(inner))
            .when(index == last, |cell| cell.rounded_r(inner))
            .map(|cell| {
                if index == selected {
                    cell.bg(theme.ink).text_color(theme.on_ink)
                } else {
                    cell.text_color(theme.ink)
                }
            })
            .child(segment(*label))
            .on_click(on_click(cx, action(index)))
    });
    div()
        .flex()
        .overflow_hidden()
        .border_1()
        .border_color(theme.key_border)
        .rounded(px(radius::CONTROL))
        .children(segments)
}

/// A 30px palette row with its hairline.
pub fn row(theme: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(30.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(theme.row_line)
}

/// A 40px palette footer.
pub fn footer() -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(40.0))
        .px(px(12.0))
}

/// Content pushed to the right end of a flex row.
///
/// The design uses `margin-left: auto`; gpui 0.2.2 misplaces gapped siblings of an auto margin,
/// so a filler takes the leftover space and holds the content at its right edge instead.
pub fn pushed_right(content: impl IntoElement) -> Div {
    div().flex_1().flex().justify_end().child(content)
}

/// The right-hand note of a footer.
pub fn foot_note(text: String, theme: &Theme) -> Div {
    pushed_right(number(text).text_color(theme.sub))
}

/// A square that centres a glyph.
pub fn glyph_box(size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
}

fn painted(
    width: f32,
    height: f32,
    paint: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint(bounds, window),
    )
    .flex_none()
    .w(px(width))
    .h(px(height))
    .into_any_element()
}

/// One of the six signal-path glyphs, at `scale` times the display size.
pub fn glyph(stage: Stage, color: Hsla, scale: f32) -> AnyElement {
    let k = scale;
    match stage {
        Stage::Source => painted(10.0 * k, 10.0 * k, move |bounds, window| {
            window.paint_quad(quad(
                bounds,
                Corners::all(px(5.0 * k)),
                transparent_black(),
                Edges::all(px(2.0 * k)),
                color,
                BorderStyle::Solid,
            ));
        }),
        Stage::Gain => div()
            .flex_none()
            .w(px(12.0 * k))
            .h(px(4.0 * k))
            .bg(color)
            .into_any_element(),
        Stage::Eq => div()
            .flex_none()
            .size(px(9.0 * k))
            .bg(color)
            .into_any_element(),
        // An 8px square turned 45°: it overflows its layout box, as the design's does.
        Stage::Filter => painted(8.0 * k, 8.0 * k, move |bounds, window| {
            let centre = bounds.center();
            let reach = px(8.0 * k * std::f32::consts::SQRT_2 / 2.0);
            let mut path = PathBuilder::fill();
            path.move_to(point(centre.x, centre.y - reach));
            path.line_to(point(centre.x + reach, centre.y));
            path.line_to(point(centre.x, centre.y + reach));
            path.line_to(point(centre.x - reach, centre.y));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }),
        // 11 × 7 with fully rounded top corners: a half-disc on a short base.
        Stage::Modulator => painted(11.0 * k, 7.0 * k, move |bounds, window| {
            let radius = bounds.size.width / 2.0;
            let curve = radius * 0.5523;
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom) = (bounds.top(), bounds.bottom());
            let middle = left + radius;
            let mut path = PathBuilder::fill();
            path.move_to(point(left, bottom));
            path.line_to(point(left, top + radius));
            path.cubic_bezier_to(
                point(middle, top),
                point(left, top + radius - curve),
                point(middle - curve, top),
            );
            path.cubic_bezier_to(
                point(right, top + radius),
                point(middle + curve, top),
                point(right, top + radius - curve),
            );
            path.line_to(point(right, bottom));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }),
        Stage::Output => div()
            .flex_none()
            .size(px(11.0 * k))
            .rounded_full()
            .bg(color)
            .into_any_element(),
    }
}
