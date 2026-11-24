// ABOUTME: Starts the gpui desktop player in one transparent borderless window.
// ABOUTME: Parses launch options, loads the bundled fonts and opens the root view.
use earph_player::assets::{self, Assets};
use earph_player::cli::{self, Parsed};
use gpui::{App, Application};

fn main() {
    let options = match cli::parse(std::env::args().skip(1)) {
        Ok(Parsed::Run(options)) => options,
        Ok(Parsed::Help) => {
            println!("{}", cli::USAGE);
            return;
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    Application::new()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            assets::load_fonts(cx).expect("the bundled fonts load");
            earph_player::host::open(options, cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
