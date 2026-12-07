// ABOUTME: Opens the native window that hosts the player and its palettes.
// ABOUTME: Sizes the window to the selected layout and chooses its desktop background.
use crate::{
    cli::{Material, Options},
    demo,
    model::Player,
    ui::PlayerView,
};
use gpui::{
    App, AppContext, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowHandle, WindowOptions, px, size,
};

pub fn open(options: Options, cx: &mut App) -> WindowHandle<PlayerView> {
    let player = options
        .view
        .map_or_else(Player::empty, |view| demo::view(view, options.artwork));
    let (width, height) = PlayerView::desk(&player, &options);
    let window_background = match (options.desk, options.material) {
        (true, _) => WindowBackgroundAppearance::Opaque,
        (false, _) if cfg!(target_os = "macos") => WindowBackgroundAppearance::Transparent,
        (false, Material::Frosted) => WindowBackgroundAppearance::Blurred,
        (false, Material::Opaque) => WindowBackgroundAppearance::Transparent,
    };
    #[cfg(target_os = "linux")]
    let opening = (cx.compositor_name() == "X11").then(crate::x11_size::WindowOpening::watch);
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(width), px(height)),
                    cx,
                ))),
                titlebar: None,
                is_resizable: false,
                window_background,
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("earph-player".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| PlayerView::new(player, options, window, cx)),
        )
        .expect("the player window opens");
    #[cfg(target_os = "linux")]
    if let Some(opening) = opening {
        match opening.and_then(crate::x11_size::WindowOpening::finish) {
            Ok(native) => window
                .update(cx, |view, window, _| view.set_x11_size(native, window))
                .expect("new player window"),
            Err(error) => eprintln!("Cannot constrain the X11 player size: {error}"),
        }
    }
    #[cfg(target_os = "macos")]
    if window_background == WindowBackgroundAppearance::Transparent {
        clear_host_chrome(window, cx);
    }
    println!("Player ready: {width}x{height}");
    window
}

#[cfg(target_os = "macos")]
fn clear_host_chrome(handle: WindowHandle<PlayerView>, cx: &mut App) {
    use objc2_app_kit::{NSColor, NSWindowStyleMask};
    let native = handle
        .update(cx, |_, window, _| native_window(window))
        .expect("new player window")
        .expect("attached player view");

    // Changing the frame can synchronously notify GPUI. Release its window borrow first.
    cx.foreground_executor()
        .spawn(async move {
            let responder = native.firstResponder();
            native.setStyleMask(NSWindowStyleMask::Borderless);
            native.setHasShadow(false);
            native.setBackgroundColor(Some(&NSColor::clearColor()));
            native.makeFirstResponder(responder.as_deref());
        })
        .detach();
}

#[cfg(target_os = "macos")]
fn native_window(window: &gpui::Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    // GPUI owns this NSView on the main thread. window() retains its NSWindow.
    unsafe { raw.ns_view.cast::<objc2_app_kit::NSView>().as_ref() }.window()
}

/// Hands a title strip's left mouse press to the desktop window manager.
pub(crate) fn start_drag(window: &gpui::Window) {
    #[cfg(target_os = "macos")]
    if let Some(native) = native_window(window)
        && let Some(event) = native.currentEvent()
        && event.r#type() == objc2_app_kit::NSEventType::LeftMouseDown
    {
        native.performWindowDragWithEvent(&event);
    }
    #[cfg(not(target_os = "macos"))]
    window.start_window_move();
}
