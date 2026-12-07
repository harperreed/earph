// ABOUTME: Pins the native X11 player's minimum and maximum size to its current panel layout.
// ABOUTME: Preserves other ICCCM hints and leaves interactive resizing to the window manager.
use x11rb::{
    connection::Connection,
    properties::{WmClass, WmSizeHints},
    protocol::{
        Event,
        xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, Window},
    },
    rust_connection::RustConnection,
};

pub(crate) struct FixedSize {
    connection: RustConnection,
    window: Window,
    size: Option<(i32, i32)>,
}

// GPUI 0.2.2 does not expose its X11 window handle. Observe creation across the host's open call.
pub(crate) struct WindowOpening {
    connection: RustConnection,
    root: Window,
}

impl WindowOpening {
    pub(crate) fn watch() -> Result<Self, Box<dyn std::error::Error>> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = connection.setup().roots[screen].root;
        connection
            .change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
            )?
            .check()?;
        Ok(Self { connection, root })
    }

    pub(crate) fn finish(self) -> Result<FixedSize, Box<dyn std::error::Error>> {
        let connection = self.connection;
        connection
            .change_window_attributes(
                self.root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
            )?
            .check()?;
        let pid = connection.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
        while let Some(event) = connection.poll_for_event()? {
            let Event::CreateNotify(created) = event else {
                continue;
            };
            let window = created.window;
            let Ok(owner) = connection
                .get_property(false, window, pid, AtomEnum::CARDINAL, 0, 1)?
                .reply()
            else {
                continue;
            };
            if owner.value32().and_then(|mut ids| ids.next()) != Some(std::process::id()) {
                continue;
            }
            if WmClass::get(&connection, window)?
                .reply()?
                .is_some_and(|class| class.instance() == b"earph-player")
            {
                return Ok(FixedSize {
                    connection,
                    window,
                    size: None,
                });
            }
        }
        Err("could not identify the newly created Earph X11 window".into())
    }
}

impl FixedSize {
    pub(crate) fn set(
        &mut self,
        logical: (f32, f32),
        scale: f32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let size = (
            (logical.0 * scale).round() as i32,
            (logical.1 * scale).round() as i32,
        );
        if self.size == Some(size) {
            return Ok(());
        }
        let mut hints = WmSizeHints::get_normal_hints(&self.connection, self.window)?
            .reply()?
            .unwrap_or_default();
        hints.min_size = Some(size);
        hints.max_size = Some(size);
        hints
            .set_normal_hints(&self.connection, self.window)?
            .check()?;
        self.size = Some(size);
        Ok(())
    }
}
