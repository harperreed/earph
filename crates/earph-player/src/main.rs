// ABOUTME: Starts the gpui desktop player in one transparent borderless window.
// ABOUTME: Parses launch options, loads the bundled fonts and opens the root view.
use earph_player::assets::{self, Assets};
use earph_player::cli::{self, Material, Parsed};
use earph_player::demo;
use earph_player::model::Player;
use earph_player::ui::PlayerView;
use gpui::{
    App, AppContext, Application, Bounds, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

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
            let player = options
                .view
                .map_or_else(Player::empty, |view| demo::view(view, options.artwork));
            let (width, height) = PlayerView::desk(&player, &options);
            let window_background = match (options.desk, options.material) {
                (true, _) => WindowBackgroundAppearance::Opaque,
                (false, Material::Frosted) => WindowBackgroundAppearance::Blurred,
                (false, Material::Opaque) => WindowBackgroundAppearance::Transparent,
            };
            cx.open_window(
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
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
            // Scripts wait for this line before capturing the window.
            println!("Player ready: {width}x{height}");
        });
}
