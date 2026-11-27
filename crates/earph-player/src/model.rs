// ABOUTME: Holds the player's presentation state and every piece of text and number the windows show.
// ABOUTME: Stays free of gpui types so behaviour can be tested without a window.

/// Logical tick length of the signal-path pulses in the design handoff.
pub const PULSE_TICK_MS: u64 = 90;
const PULSE_STEP_PERCENT: f32 = 1.6;
const PULSE_COUNT: u32 = 4;
const PULSE_ACCENT_AFTER_PERCENT: f32 = 80.0;
const NODE_HOT_WITHIN_PERCENT: f32 = 4.0;
pub const VOLUME_SEGMENTS: u8 = 8;
/// Provisional: the handoff leaves the step size open. Five lit segments read −12 dB in the mock.
const VOLUME_DB_PER_SEGMENT: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Source,
    Gain,
    Eq,
    Filter,
    Modulator,
    Output,
}

impl Stage {
    pub const ALL: [Stage; 6] = [
        Stage::Source,
        Stage::Gain,
        Stage::Eq,
        Stage::Filter,
        Stage::Modulator,
        Stage::Output,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Stage::Source => "Source",
            Stage::Gain => "Gain",
            Stage::Eq => "EQ",
            Stage::Filter => "Filter",
            Stage::Modulator => "Modulator",
            Stage::Output => "Output",
        }
    }

    /// Display label shown when nothing is loaded.
    pub fn idle_label(self) -> &'static str {
        match self {
            Stage::Source => "SRC",
            Stage::Gain => "GAIN",
            Stage::Eq => "EQ",
            Stage::Filter => "FILT",
            Stage::Modulator => "MOD",
            Stage::Output => "DAC",
        }
    }

    /// Centre of the stage's node on the display strip, in percent of its width.
    pub fn strip_percent(self) -> f32 {
        self as u8 as f32 * 20.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Artwork {
    /// The track carries artwork. Until real artwork is decoded this is the mock's blue album.
    Album,
    /// The track has no artwork; the slot shows the flat fallback composition.
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: u32,
    pub format: String,
}

/// A selectable processing choice, such as a filter or a modulator.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: &'static str,
    /// Short name for the display strip.
    pub short: &'static str,
    pub description: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub capability: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputSetup {
    pub devices: Vec<OutputDevice>,
    pub selected: Option<String>,
    pub approved: bool,
    pub can_edit: bool,
    pub notice: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDevice {
    pub endpoint: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandKind {
    Peak,
    LowShelf,
    HighShelf,
}

impl BandKind {
    pub fn name(self) -> &'static str {
        match self {
            BandKind::Peak => "Peak",
            BandKind::LowShelf => "Low shelf",
            BandKind::HighShelf => "High shelf",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    pub kind: BandKind,
    pub hertz: f32,
    pub gain_db: f32,
    pub q: f32,
    /// Handle position on the graph: x and y as fractions of its width and height.
    pub handle: (f32, f32),
}

impl Band {
    /// Chip label: `105`, `1k`, `3.2k`.
    pub fn chip(&self) -> String {
        if self.hertz < 1000.0 {
            format!("{}", self.hertz.round() as u32)
        } else {
            format!("{}k", trim_decimal(self.hertz / 1000.0))
        }
    }

    pub fn frequency_text(&self) -> String {
        if self.hertz < 1000.0 {
            format!("{} Hz", self.hertz.round() as u32)
        } else {
            format!("{} kHz", trim_decimal(self.hertz / 1000.0))
        }
    }

    pub fn gain_text(&self) -> String {
        decibels(self.gain_db)
    }

    pub fn q_text(&self) -> String {
        format!("{:.2}", self.q)
    }
}

fn trim_decimal(value: f32) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// Formats decibels with a typographic minus sign, as the design does.
pub fn decibels(value: f32) -> String {
    if value < 0.0 {
        format!("\u{2212}{:.1} dB", -value)
    } else {
        format!("{value:.1} dB")
    }
}

/// `02:14` for the display clock.
pub fn clock(seconds: u32) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// `9:22` for playlist rows and `1:27:49` for totals.
pub fn duration(seconds: u32) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// The in-place editor or menu that is open inside the Signal palette. Only one opens at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    Eq,
    FilterMenu,
    ModulatorMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    Playlist,
    Signal,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Eq,
    Filter,
    BitPerfect,
    Exclusive,
}

/// Everything a control or a command can do to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    AddFile,
    PlayPause,
    Previous,
    Next,
    SetVolume(u8),
    TogglePalette(Palette),
    SetPalette(Palette, bool),
    ToggleCollapsed,
    ToggleEditor(Editor),
    CloseEditor,
    ToggleSwitch(Switch),
    SetSwitch(Switch, bool),
    SetFilter(usize),
    SetModulator(usize),
    SetRate(usize),
    SetDsdTransport(usize),
    SetDevice(usize),
    RefreshOutputs,
    ApproveOutput,
    SelectBand(usize),
    PlayTrack(usize),
    OpenCommands,
    CloseCommands,
    OpenAbout,
    CloseAbout,
}

impl Action {
    pub fn live_presentation(self) -> bool {
        matches!(
            self,
            Self::OpenAbout
                | Self::CloseAbout
                | Self::OpenCommands
                | Self::CloseCommands
                | Self::ToggleCollapsed
                | Self::TogglePalette(Palette::Playlist | Palette::Output)
                | Self::SetPalette(Palette::Playlist | Palette::Output, _)
                | Self::CloseEditor
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// The stage whose glyph the row shows. Player-level commands have none.
    pub stage: Option<Stage>,
    pub setting: &'static str,
    pub value: String,
    /// Extra words the query may match.
    pub keywords: &'static str,
    pub current: bool,
    pub action: Action,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandPalette {
    pub query: String,
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub engine_context: Option<serde_json::Value>,
    pub position_known: bool,
    pub transport_available: bool,
    pub queue_edit_available: bool,
    pub engine_status: Option<String>,
    pub observed_output: Option<String>,
    pub output_setup: OutputSetup,
    pub queue: Vec<Track>,
    pub current: Option<usize>,
    pub position_seconds: u32,
    pub playing: bool,
    pub artwork: Artwork,
    pub volume: u8,
    pub tick: u32,

    pub playlist_open: bool,
    pub signal_open: bool,
    pub output_open: bool,
    pub collapsed: bool,
    pub editor: Option<Editor>,
    pub commands: Option<CommandPalette>,
    pub about_open: bool,

    pub eq_enabled: bool,
    pub filter_enabled: bool,
    pub bit_perfect: bool,
    pub exclusive: bool,
    pub filters: Vec<Choice>,
    pub filter: usize,
    pub modulators: Vec<Choice>,
    pub modulator: usize,
    pub rates: Vec<&'static str>,
    pub rate: usize,
    pub dsd_transports: Vec<&'static str>,
    pub dsd_transport: usize,
    pub devices: Vec<Device>,
    pub device: usize,
    pub buffer_ms: u32,
    pub cpu_percent: u32,
    pub dropouts: u32,

    pub bands: Vec<Band>,
    pub band: usize,
    pub pre_gain_db: f32,
    /// EQ response as (x, y) fractions of the graph; y 0.5 is 0 dB.
    pub response: Vec<(f32, f32)>,
}

impl Player {
    /// A player with the processing chain configured and nothing queued.
    pub fn empty() -> Self {
        Self {
            engine_status: None,
            observed_output: None,
            output_setup: OutputSetup::default(),
            engine_context: None,
            position_known: true,
            transport_available: true,
            queue_edit_available: true,
            queue: Vec::new(),
            current: None,
            position_seconds: 0,
            playing: false,
            artwork: Artwork::Missing,
            volume: 5,
            tick: 0,
            playlist_open: true,
            signal_open: false,
            output_open: false,
            collapsed: false,
            editor: None,
            commands: None,
            about_open: false,
            eq_enabled: true,
            filter_enabled: true,
            bit_perfect: false,
            exclusive: true,
            filters: vec![
                Choice {
                    name: "Sinc · linear\u{2011}phase",
                    short: "SINC",
                    description: "Symmetric impulse, pre\u{2011}ringing",
                },
                Choice {
                    name: "Sinc · min\u{2011}phase",
                    short: "SINC",
                    description: "No pre\u{2011}ringing, more post\u{2011}ringing",
                },
                Choice {
                    name: "Gaussian · short",
                    short: "GAUSS",
                    description: "Minimal ringing, gentle roll\u{2011}off",
                },
                Choice {
                    name: "Closed\u{2011}form",
                    short: "CLOSED",
                    description: "Long, very steep transition",
                },
            ],
            filter: 1,
            modulators: vec![
                Choice {
                    name: "ΣΔ 5th order",
                    short: "ΣΔ5",
                    description: "",
                },
                Choice {
                    name: "ΣΔ 7th order",
                    short: "ΣΔ7",
                    description: "",
                },
            ],
            modulator: 1,
            rates: vec!["PCM 384", "DSD128", "DSD256", "DSD512"],
            rate: 2,
            dsd_transports: vec!["Native", "DoP"],
            dsd_transport: 0,
            devices: vec![
                Device {
                    name: "USB DAC [YOUR DAC]".into(),
                    capability: "768k · DSD512".into(),
                },
                Device {
                    name: "Built\u{2011}in output".into(),
                    capability: "192k".into(),
                },
                Device {
                    name: "AirPlay / network".into(),
                    capability: "48k".into(),
                },
            ],
            device: 0,
            buffer_ms: 100,
            cpu_percent: 18,
            dropouts: 0,
            bands: crate::demo::bands(),
            band: 3,
            pre_gain_db: -3.0,
            response: crate::demo::response(),
        }
    }

    pub fn track(&self) -> Option<&Track> {
        self.current.and_then(|index| self.queue.get(index))
    }

    pub fn needs_output(&self) -> bool {
        self.engine_status.is_some()
            && self.is_loaded()
            && !self.playing
            && !self.output_setup.approved
    }

    pub fn is_loaded(&self) -> bool {
        self.track().is_some()
    }

    pub fn title(&self) -> String {
        self.track()
            .map_or("Nothing playing".into(), |track| track.title.clone())
    }

    pub fn subtitle(&self) -> String {
        self.track()
            .map_or("Drop a file on this window".into(), |track| {
                if self.engine_status.is_some() {
                    self.observed_output
                        .clone()
                        .unwrap_or_else(|| "No output selected".into())
                } else {
                    format!("{} · {}", track.artist, track.album)
                }
            })
    }

    /// `03/10 · FLAC 24/192`, or `IDLE`.
    pub fn tag(&self) -> String {
        match (self.current, self.track()) {
            (Some(index), Some(track)) => {
                format!(
                    "{:02}/{:02} · {}",
                    index + 1,
                    self.queue.len(),
                    track.format
                )
            }
            _ => "IDLE".into(),
        }
    }

    pub fn clock(&self) -> String {
        if self.is_loaded() && self.position_known {
            clock(self.position_seconds)
        } else {
            "--:--".into()
        }
    }

    pub fn remaining(&self) -> String {
        if !self.position_known
            || self.engine_status.is_some() && self.track().is_some_and(|t| t.seconds == 0)
        {
            return String::new();
        }
        self.track().map_or(String::new(), |track| {
            format!(
                "\u{2212}{}",
                clock(track.seconds.saturating_sub(self.position_seconds))
            )
        })
    }

    /// Play position as a fraction of the track.
    pub fn progress(&self) -> f32 {
        match self.track() {
            Some(track) if track.seconds > 0 => {
                (self.position_seconds as f32 / track.seconds as f32).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    pub fn gain_db(&self) -> f32 {
        // Subtracting this way keeps full volume at 0.0 rather than negative zero.
        (self.volume as f32 - VOLUME_SEGMENTS as f32) * VOLUME_DB_PER_SEGMENT
    }

    pub fn list_note(&self) -> String {
        if self.queue.is_empty() {
            return "0 tracks".into();
        }
        if self.engine_status.is_some() {
            return format!("{} tracks", self.queue.len());
        }
        let total = self.queue.iter().map(|track| track.seconds).sum();
        format!("{} tracks · {}", self.queue.len(), duration(total))
    }

    pub fn rate_label(&self) -> &'static str {
        self.rates[self.rate]
    }

    /// The label under each node of the display strip.
    pub fn stage_label(&self, stage: Stage) -> String {
        if !self.is_loaded() {
            return stage.idle_label().into();
        }
        match stage {
            Stage::Source => "SRC".into(),
            Stage::Gain => "GAIN".into(),
            Stage::Eq => "EQ".into(),
            Stage::Filter => self.filters[self.filter].short.into(),
            Stage::Modulator => self.modulators[self.modulator].short.into(),
            Stage::Output => self.rate_label().into(),
        }
    }

    /// The value column of the Signal palette.
    pub fn stage_value(&self, stage: Stage) -> String {
        match stage {
            Stage::Source => self
                .track()
                .map_or("\u{2014}".into(), |track| track.format.clone()),
            Stage::Gain => decibels(self.gain_db()),
            Stage::Eq => format!("{} bands", self.bands.len()),
            Stage::Filter => format!("{}  ▾", self.filters[self.filter].name.replace(" · ", " ")),
            Stage::Modulator => format!("{}  ▾", self.modulators[self.modulator].name),
            Stage::Output => self.rate_label().into(),
        }
    }

    pub fn output_status(&self) -> String {
        format!(
            "Open · {} {}",
            self.rate_label(),
            self.dsd_transports[self.dsd_transport].to_lowercase()
        )
    }

    /// Pulse positions along the display strip, in percent. Empty unless audio is flowing.
    pub fn pulses(&self) -> Vec<f32> {
        if !self.playing || !self.is_loaded() {
            return Vec::new();
        }
        (0..PULSE_COUNT)
            .map(|pulse| (self.tick as f32 * PULSE_STEP_PERCENT + pulse as f32 * 25.0) % 100.0)
            .collect()
    }

    pub fn pulse_is_accent(position: f32) -> bool {
        position > PULSE_ACCENT_AFTER_PERCENT
    }

    /// A node flashes while any pulse is close to it.
    pub fn stage_is_hot(&self, stage: Stage) -> bool {
        self.pulses()
            .iter()
            .any(|pulse| (pulse - stage.strip_percent()).abs() < NODE_HOT_WITHIN_PERCENT)
    }

    /// The Output palette is hidden while the EQ editor uses its space.
    pub fn output_visible(&self) -> bool {
        self.output_open && !(self.signal_open && self.editor == Some(Editor::Eq))
    }

    pub fn palette_open(&self, palette: Palette) -> bool {
        match palette {
            Palette::Playlist => self.playlist_open,
            Palette::Signal => self.signal_open,
            Palette::Output => self.output_visible(),
        }
    }

    pub fn switch(&self, switch: Switch) -> bool {
        match switch {
            Switch::Eq => self.eq_enabled,
            Switch::Filter => self.filter_enabled,
            Switch::BitPerfect => self.bit_perfect,
            Switch::Exclusive => self.exclusive,
        }
    }

    fn set_switch(&mut self, switch: Switch, on: bool) {
        match switch {
            Switch::Eq => self.eq_enabled = on,
            Switch::Filter => self.filter_enabled = on,
            Switch::BitPerfect => self.bit_perfect = on,
            Switch::Exclusive => self.exclusive = on,
        }
    }

    fn set_palette(&mut self, palette: Palette, open: bool) {
        match palette {
            Palette::Playlist => self.playlist_open = open,
            Palette::Signal => {
                self.signal_open = open;
                if !open {
                    self.editor = None;
                }
            }
            Palette::Output => {
                self.output_open = open;
                if open && self.editor == Some(Editor::Eq) {
                    self.editor = None;
                }
            }
        }
    }

    fn play_track(&mut self, index: usize) {
        if index < self.queue.len() {
            self.current = Some(index);
            self.position_seconds = 0;
            self.playing = true;
        }
    }

    pub fn apply(&mut self, action: Action) {
        match action {
            Action::AddFile => {}
            Action::PlayPause => self.playing = self.is_loaded() && !self.playing,
            Action::Previous => {
                if let Some(index) = self.current {
                    self.play_track(index.saturating_sub(1));
                }
            }
            Action::Next => {
                if let Some(index) = self.current {
                    self.play_track(index + 1);
                }
            }
            Action::SetVolume(volume) => self.volume = volume.min(VOLUME_SEGMENTS),
            Action::TogglePalette(palette) => {
                self.set_palette(palette, !self.palette_open(palette));
            }
            Action::SetPalette(palette, open) => self.set_palette(palette, open),
            Action::ToggleCollapsed => self.collapsed = !self.collapsed,
            Action::ToggleEditor(editor) => {
                self.editor = if self.editor == Some(editor) {
                    None
                } else {
                    Some(editor)
                };
            }
            Action::CloseEditor => self.editor = None,
            Action::ToggleSwitch(switch) => self.set_switch(switch, !self.switch(switch)),
            Action::SetSwitch(switch, on) => self.set_switch(switch, on),
            Action::SetFilter(index) if index < self.filters.len() => {
                self.filter = index;
                self.editor = None;
            }
            Action::SetModulator(index) if index < self.modulators.len() => {
                self.modulator = index;
                self.editor = None;
            }
            Action::SetRate(index) if index < self.rates.len() => self.rate = index,
            Action::SetDsdTransport(index) if index < self.dsd_transports.len() => {
                self.dsd_transport = index;
            }
            Action::SetDevice(index) if index < self.devices.len() => self.device = index,
            Action::SelectBand(index) if index < self.bands.len() => self.band = index,
            Action::PlayTrack(index) => self.play_track(index),
            Action::OpenCommands => self.commands = Some(CommandPalette::default()),
            Action::CloseCommands => self.commands = None,
            Action::OpenAbout => self.about_open = true,
            Action::CloseAbout => self.about_open = false,
            Action::RefreshOutputs
            | Action::ApproveOutput
            | Action::SetFilter(_)
            | Action::SetModulator(_)
            | Action::SetRate(_)
            | Action::SetDsdTransport(_)
            | Action::SetDevice(_)
            | Action::SelectBand(_) => {}
        }
    }

    /// Advances the pulse animation by one tick.
    pub fn advance_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    /// Every setting in the palettes, as commands.
    pub fn all_commands(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        let mut choice = |stage, setting, value: &str, keywords, current, action| {
            commands.push(Command {
                stage,
                setting,
                value: value.to_owned(),
                keywords,
                current,
                action,
            });
        };
        for (index, rate) in self.rates.iter().enumerate() {
            let action = Action::SetRate(index);
            choice(
                Some(Stage::Output),
                "Output rate",
                rate,
                "",
                index == self.rate,
                action,
            );
        }
        for (index, transport) in self.dsd_transports.iter().enumerate() {
            let current = index == self.dsd_transport;
            let action = Action::SetDsdTransport(index);
            choice(
                Some(Stage::Output),
                "DSD transport",
                transport,
                "",
                current,
                action,
            );
        }
        for (index, modulator) in self.modulators.iter().enumerate() {
            let current = index == self.modulator;
            let action = Action::SetModulator(index);
            choice(
                Some(Stage::Modulator),
                "Modulator",
                modulator.name,
                "dsd",
                current,
                action,
            );
        }
        for (index, filter) in self.filters.iter().enumerate() {
            let action = Action::SetFilter(index);
            choice(
                Some(Stage::Filter),
                "Filter",
                filter.name,
                "",
                index == self.filter,
                action,
            );
        }
        for (index, device) in self.devices.iter().enumerate() {
            let action = Action::SetDevice(index);
            choice(
                Some(Stage::Output),
                "Device",
                &device.name,
                "",
                index == self.device,
                action,
            );
        }
        let switches = [
            (Some(Stage::Eq), "EQ", Switch::Eq),
            (Some(Stage::Filter), "Filter stage", Switch::Filter),
            (
                Some(Stage::Output),
                "Bit\u{2011}perfect",
                Switch::BitPerfect,
            ),
            (Some(Stage::Output), "Exclusive access", Switch::Exclusive),
        ];
        for (stage, setting, switch) in switches {
            for (value, on) in [("On", true), ("Off", false)] {
                let current = self.switch(switch) == on;
                choice(
                    stage,
                    setting,
                    value,
                    "",
                    current,
                    Action::SetSwitch(switch, on),
                );
            }
        }
        let palettes = [
            ("Playlist palette", Palette::Playlist),
            ("Signal palette", Palette::Signal),
            ("Output palette", Palette::Output),
        ];
        for (setting, palette) in palettes {
            for (value, open) in [("Show", true), ("Hide", false)] {
                let current = self.palette_open(palette) == open;
                choice(
                    None,
                    setting,
                    value,
                    "window",
                    current,
                    Action::SetPalette(palette, open),
                );
            }
        }
        choice(
            Some(Stage::Eq),
            "EQ editor",
            "Open",
            "bands",
            false,
            Action::ToggleEditor(Editor::Eq),
        );
        choice(
            None,
            "Playback",
            "Play / pause",
            "",
            false,
            Action::PlayPause,
        );
        choice(
            None,
            "Playback",
            "Previous track",
            "",
            false,
            Action::Previous,
        );
        choice(None, "Playback", "Next track", "", false, Action::Next);
        choice(
            None,
            "Player",
            "Collapse / expand",
            "bar shade",
            false,
            Action::ToggleCollapsed,
        );
        choice(None, "Player", "About", "version", false, Action::OpenAbout);
        if self.engine_status.is_some() {
            commands.retain(|c| {
                c.action.live_presentation()
                    || matches!(
                        c.action,
                        Action::PlayPause | Action::Next | Action::Previous
                    )
            });
        }
        commands
    }

    /// Commands that match the open palette's query.
    ///
    /// A row matches when its value matches, or when its setting matches and choosing it would
    /// change something. The current value of a setting comes first.
    pub fn matching_commands(&self) -> Vec<Command> {
        let query = self
            .commands
            .as_ref()
            .map_or("", |palette| palette.query.as_str());
        let query = query.trim().to_lowercase();
        let mut matches: Vec<Command> = self
            .all_commands()
            .into_iter()
            .filter(|command| {
                let value = command.value.to_lowercase().contains(&query);
                let setting = command.setting.to_lowercase().contains(&query)
                    || command.keywords.contains(&query);
                value || (setting && !command.current)
            })
            .collect();
        // Stable: only lifts a setting's current value above its alternatives.
        matches.sort_by_key(|command| {
            let first = self
                .all_commands()
                .iter()
                .position(|other| other.setting == command.setting)
                .unwrap_or(usize::MAX);
            (first, !command.current)
        });
        matches
    }

    pub fn type_query(&mut self, text: &str) {
        if let Some(palette) = &mut self.commands {
            palette.query.push_str(text);
            palette.selected = 0;
        }
    }

    pub fn erase_query(&mut self) {
        if let Some(palette) = &mut self.commands {
            palette.query.pop();
            palette.selected = 0;
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        let count = self.matching_commands().len();
        if let Some(palette) = &mut self.commands
            && count > 0
        {
            palette.selected =
                (palette.selected as isize + delta).rem_euclid(count as isize) as usize;
        }
    }

    /// Runs the highlighted command and closes the palette.
    pub fn take_selected_command(&mut self) -> Option<Action> {
        let palette = self.commands.as_ref()?;
        let command = self.matching_commands().into_iter().nth(palette.selected);
        self.commands = None;
        command.map(|command| command.action)
    }

    pub fn run_selected_command(&mut self) {
        if let Some(action) = self.take_selected_command() {
            self.apply(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn live_player_opens_output_from_the_command_palette() {
        let mut player = Player::empty();
        player.engine_status = Some("Connecting to engine".into());
        assert!(
            player
                .all_commands()
                .iter()
                .any(|c| c.action == Action::SetPalette(Palette::Output, true))
        );
    }

    #[test]
    fn display_text_matches_the_handoff_for_the_demo_album() {
        let player = demo::player();
        assert_eq!(player.title(), "Blue in Green");
        assert_eq!(player.subtitle(), "Miles Davis · Kind of Blue");
        assert_eq!(player.tag(), "03/10 · FLAC 24/192");
        assert_eq!(player.clock(), "02:14");
        assert_eq!(player.remaining(), "\u{2212}03:23");
        assert_eq!(player.list_note(), "10 tracks · 1:27:49");
        assert_eq!(player.stage_value(Stage::Gain), "\u{2212}12.0 dB");
        assert_eq!(
            player.stage_value(Stage::Filter),
            "Sinc min\u{2011}phase  ▾"
        );
        assert_eq!(player.output_status(), "Open · DSD256 native");
        let labels: Vec<String> = Stage::ALL
            .iter()
            .map(|stage| player.stage_label(*stage))
            .collect();
        assert_eq!(labels, ["SRC", "GAIN", "EQ", "SINC", "ΣΔ7", "DSD256"]);
    }

    #[test]
    fn an_empty_player_shows_the_idle_text_and_no_pulses() {
        let player = Player::empty();
        assert_eq!(player.title(), "Nothing playing");
        assert_eq!(player.subtitle(), "Drop a file on this window");
        assert_eq!(player.tag(), "IDLE");
        assert_eq!(player.clock(), "--:--");
        assert_eq!(player.remaining(), "");
        assert_eq!(player.list_note(), "0 tracks");
        assert_eq!(player.stage_label(Stage::Filter), "FILT");
        assert_eq!(player.stage_label(Stage::Output), "DAC");
        assert!(player.pulses().is_empty());
        assert_eq!(player.progress(), 0.0);
    }

    #[test]
    fn pulses_advance_wrap_and_stop_when_paused() {
        let mut player = demo::player();
        assert_eq!(player.pulses(), [0.0, 25.0, 50.0, 75.0]);
        assert!(player.stage_is_hot(Stage::Source));
        assert!(!player.stage_is_hot(Stage::Gain));
        player.tick = 50;
        let pulses = player.pulses();
        assert!((pulses[0] - 80.0).abs() < 0.001 && (pulses[1] - 5.0).abs() < 0.001);
        assert!(!Player::pulse_is_accent(80.0) && Player::pulse_is_accent(80.1));
        // A pulse at 98 % is not near the first node: the design does not wrap the distance.
        player.tick = 0;
        player.apply(Action::PlayPause);
        assert!(player.pulses().is_empty());
    }

    #[test]
    fn play_does_nothing_without_a_track() {
        let mut player = Player::empty();
        player.apply(Action::PlayPause);
        assert!(!player.playing);
        player.apply(Action::Next);
        assert_eq!(player.current, None);
    }

    #[test]
    fn next_and_previous_stay_inside_the_queue() {
        let mut player = demo::player();
        player.apply(Action::PlayTrack(9));
        player.apply(Action::Next);
        assert_eq!(player.current, Some(9));
        player.apply(Action::PlayTrack(0));
        player.apply(Action::Previous);
        assert_eq!((player.current, player.position_seconds), (Some(0), 0));
    }

    #[test]
    fn the_eq_editor_hides_the_output_palette_and_one_editor_opens_at_a_time() {
        let mut player = demo::player();
        assert!(player.output_visible());
        player.apply(Action::ToggleEditor(Editor::Eq));
        assert!(!player.output_visible() && !player.palette_open(Palette::Output));
        player.apply(Action::ToggleEditor(Editor::FilterMenu));
        assert_eq!(player.editor, Some(Editor::FilterMenu));
        assert!(player.output_visible());
        player.apply(Action::SetFilter(2));
        assert_eq!((player.filter, player.editor), (2, None));
        assert_eq!(player.stage_label(Stage::Filter), "GAUSS");
        // Asking for the Output palette closes the EQ editor that covers its place.
        player.apply(Action::ToggleEditor(Editor::Eq));
        player.apply(Action::TogglePalette(Palette::Output));
        assert!(player.output_visible() && player.editor.is_none());
    }

    #[test]
    fn closing_the_signal_palette_closes_its_editor() {
        let mut player = demo::player();
        player.apply(Action::ToggleEditor(Editor::Eq));
        player.apply(Action::TogglePalette(Palette::Signal));
        assert!(!player.signal_open && player.editor.is_none() && player.output_visible());
    }

    #[test]
    fn volume_segments_map_to_gain_and_clamp() {
        let mut player = demo::player();
        player.apply(Action::SetVolume(8));
        assert_eq!(player.gain_db(), 0.0);
        assert_eq!(player.stage_value(Stage::Gain), "0.0 dB");
        player.apply(Action::SetVolume(200));
        assert_eq!(player.volume, 8);
    }

    #[test]
    fn out_of_range_choices_are_ignored() {
        let mut player = demo::player();
        let before = player.clone();
        for action in [
            Action::SetFilter(99),
            Action::SetModulator(99),
            Action::SetRate(99),
            Action::SetDsdTransport(99),
            Action::SetDevice(99),
            Action::SelectBand(99),
            Action::PlayTrack(99),
        ] {
            player.apply(action);
        }
        assert_eq!(player, before);
    }

    #[test]
    fn the_dsd_query_matches_the_handoff_command_palette() {
        let mut player = demo::player();
        player.apply(Action::OpenCommands);
        player.type_query("dsd");
        let rows: Vec<(&str, String, bool)> = player
            .matching_commands()
            .iter()
            .map(|command| (command.setting, command.value.clone(), command.current))
            .collect();
        assert_eq!(
            rows,
            [
                ("Output rate", "DSD256".to_owned(), true),
                ("Output rate", "DSD128".to_owned(), false),
                ("Output rate", "DSD512".to_owned(), false),
                ("DSD transport", "DoP".to_owned(), false),
                ("Modulator", "ΣΔ 5th order".to_owned(), false),
            ]
        );
    }

    #[test]
    fn running_a_command_applies_it_and_closes_the_palette() {
        let mut player = demo::player();
        player.apply(Action::OpenCommands);
        player.type_query("dsd");
        player.move_selection(-1);
        assert_eq!(player.commands.as_ref().unwrap().selected, 4);
        player.move_selection(3);
        assert_eq!(player.commands.as_ref().unwrap().selected, 2);
        player.run_selected_command();
        assert_eq!(
            (player.rate_label(), player.commands.is_none()),
            ("DSD512", true)
        );
    }

    #[test]
    fn a_query_without_matches_runs_nothing() {
        let mut player = demo::player();
        player.apply(Action::OpenCommands);
        player.type_query("zzzz");
        player.move_selection(1);
        let mut expected = player.clone();
        expected.commands = None;
        player.run_selected_command();
        assert_eq!(player, expected);
    }

    #[test]
    fn band_text_uses_the_handoff_formats() {
        let bands = demo::bands();
        let chips: Vec<String> = bands.iter().map(Band::chip).collect();
        assert_eq!(chips, ["105", "420", "1k", "3.2k", "10k"]);
        assert_eq!(bands[3].frequency_text(), "3.2 kHz");
        assert_eq!(bands[3].gain_text(), "\u{2212}2.0 dB");
        assert_eq!(bands[3].q_text(), "1.40");
        assert_eq!(bands[0].frequency_text(), "105 Hz");
    }

    #[test]
    fn durations_use_playlist_and_total_formats() {
        assert_eq!(duration(562), "9:22");
        assert_eq!(duration(5269), "1:27:49");
        assert_eq!(clock(5), "00:05");
    }
}
