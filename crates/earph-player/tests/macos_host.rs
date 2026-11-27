// ABOUTME: Opens the real player on macOS and checks its native window chrome.
// ABOUTME: AppKit requires the test executable's main thread.
#[cfg(target_os = "macos")]
fn main() {
    use earph_player::{
        assets::{self, Assets},
        cli::Options,
        demo::View,
        host,
    };
    use gpui::Application;
    use objc2_app_kit::{NSView, NSWindowStyleMask};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    Application::new().with_assets(Assets).run(|cx| {
        assets::load_fonts(cx).unwrap();
        let host = host::open(
            Options {
                view: Some(View::Empty),
                ..Default::default()
            },
            cx,
        );
        cx.foreground_executor()
            .spawn({
                let mut app = cx.to_async();
                async move {
                    host.update(&mut app, |_, window, cx| {
                        let RawWindowHandle::AppKit(handle) =
                            HasWindowHandle::window_handle(window).unwrap().as_raw()
                        else {
                            panic!("expected AppKit");
                        };
                        // GPUI owns this live NSView on the AppKit main thread.
                        let native = unsafe { handle.ns_view.cast::<NSView>().as_ref() }
                            .window()
                            .unwrap();
                        assert!(
                            !native.styleMask().contains(NSWindowStyleMask::Titled),
                            "host has a native frame"
                        );
                        assert!(!native.hasShadow(), "host casts a rectangular shadow");
                        assert_eq!(native.backgroundColor().alphaComponent(), 0.);
                        assert!(native.canBecomeKeyWindow());
                        let responder = native.firstResponder().expect("player keyboard target");
                        assert_eq!(
                            std::ptr::from_ref(&*responder).cast(),
                            handle.ns_view.as_ptr().cast_const()
                        );
                        cx.quit();
                    })
                    .unwrap();
                }
            })
            .detach();
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {}
