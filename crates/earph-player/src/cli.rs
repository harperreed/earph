// ABOUTME: Parses the player's command line into launch options.
// ABOUTME: Exposes each design-handoff screen state so it can be opened and captured directly.
use crate::demo::View;
use crate::model::Artwork;

pub const USAGE: &str = "\
Usage: earph-player [OPTIONS]

Opens the player and connects to its local Engine, starting it if needed.
The runtime defaults to ~/.earph. Set EARPH_RUNTIME to use a separate directory.

  --runtime DIRECTORY  Attach to the local Engine. Closing the player stops that Engine.

Design review options (these load the handoff's mock album, not real audio):
  --view VIEW          One of: cluster, core, empty, shade, eq, menu, cmd, about
  --art ART            album (default) or none
  --appearance MODE    system (default), light or dark
  --material MATERIAL  frosted or opaque; the default is frosted on macOS, opaque elsewhere
  --desk               Draw the handoff's 840x672 mock desktop behind the windows
  --frozen             Do not animate the signal-path pulses
  --help               Print this help";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceChoice {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    /// Translucent panel fills. The macOS host stays clear between panels.
    Frosted,
    /// The handoff's opaque fallback fills.
    Opaque,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub runtime: Option<String>,
    pub view: Option<View>,
    pub artwork: Artwork,
    pub appearance: AppearanceChoice,
    pub material: Material,
    pub desk: bool,
    pub frozen: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            runtime: None,
            view: None,
            artwork: Artwork::Album,
            appearance: AppearanceChoice::System,
            material: if cfg!(target_os = "macos") {
                Material::Frosted
            } else {
                Material::Opaque
            },
            desk: false,
            frozen: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Options),
    Help,
}

/// Parses arguments, without the program name.
pub fn parse<I: IntoIterator<Item = String>>(arguments: I) -> Result<Parsed, String> {
    let mut options = Options::default();
    let mut arguments = arguments.into_iter();
    while let Some(flag) = arguments.next() {
        let mut value = |allowed: &str| {
            arguments
                .next()
                .ok_or_else(|| format!("{flag} needs a value: {allowed}"))
        };
        match flag.as_str() {
            "--help" | "-h" => return Ok(Parsed::Help),
            "--runtime" => options.runtime = Some(value("a private Engine runtime directory")?),
            "--desk" => options.desk = true,
            "--frozen" => options.frozen = true,
            "--view" => {
                let allowed = "cluster, core, empty, shade, eq, menu, cmd, about";
                let name = value(allowed)?;
                let found = View::ALL.iter().find(|(known, _)| *known == name);
                let (_, view) =
                    found.ok_or(format!("Unknown view '{name}'. Use one of: {allowed}"))?;
                options.view = Some(*view);
            }
            "--art" => {
                options.artwork = match value("album, none")?.as_str() {
                    "album" => Artwork::Album,
                    "none" => Artwork::Missing,
                    other => return Err(format!("Unknown art '{other}'. Use album or none")),
                };
            }
            "--appearance" => {
                options.appearance = match value("system, light, dark")?.as_str() {
                    "system" => AppearanceChoice::System,
                    "light" => AppearanceChoice::Light,
                    "dark" => AppearanceChoice::Dark,
                    other => {
                        return Err(format!(
                            "Unknown appearance '{other}'. Use system, light or dark"
                        ));
                    }
                };
            }
            "--material" => {
                options.material = match value("frosted, opaque")?.as_str() {
                    "frosted" => Material::Frosted,
                    "opaque" => Material::Opaque,
                    other => {
                        return Err(format!("Unknown material '{other}'. Use frosted or opaque"));
                    }
                };
            }
            other => {
                return Err(format!(
                    "Unknown option '{other}'. Run with --help for usage"
                ));
            }
        }
    }
    if options.runtime.is_some() && options.view.is_some() {
        return Err("--runtime and --view cannot be combined".into());
    }
    Ok(Parsed::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Parsed, String> {
        parse(words.iter().map(|word| word.to_string()))
    }

    #[test]
    fn no_arguments_start_the_real_empty_player() {
        let Ok(Parsed::Run(options)) = parse_words(&[]) else {
            panic!("expected options")
        };
        assert_eq!(
            (options.view, options.desk, options.frozen),
            (None, false, false)
        );
        assert_eq!(options.appearance, AppearanceChoice::System);
    }

    #[test]
    fn design_review_flags_select_a_handoff_state() {
        let words = [
            "--view",
            "eq",
            "--art",
            "none",
            "--appearance",
            "dark",
            "--desk",
            "--frozen",
        ];
        let Ok(Parsed::Run(options)) = parse_words(&words) else {
            panic!("expected options")
        };
        assert_eq!(options.view, Some(View::Eq));
        assert_eq!(options.artwork, Artwork::Missing);
        assert_eq!(options.appearance, AppearanceChoice::Dark);
        assert!(options.desk && options.frozen);
        let material = parse_words(&["--material", "frosted"]);
        assert!(matches!(
            material,
            Ok(Parsed::Run(Options {
                material: Material::Frosted,
                ..
            }))
        ));
    }

    #[test]
    fn runtime_is_explicit_and_cannot_attach_a_design_preview() {
        assert!(matches!(
            parse_words(&["--runtime", "/tmp/owner"]),
            Ok(Parsed::Run(_))
        ));
        assert!(parse_words(&["--runtime", "/tmp/owner", "--view", "core"]).is_err());
    }

    #[test]
    fn mistakes_name_the_allowed_values() {
        assert_eq!(parse_words(&["--help"]), Ok(Parsed::Help));
        assert!(
            parse_words(&["--view", "library"])
                .unwrap_err()
                .contains("cluster, core")
        );
        assert!(
            parse_words(&["--view"])
                .unwrap_err()
                .contains("needs a value")
        );
        assert!(
            parse_words(&["--art", "jpeg"])
                .unwrap_err()
                .contains("album or none")
        );
        assert!(parse_words(&["--speed"]).unwrap_err().contains("--help"));
    }
}
