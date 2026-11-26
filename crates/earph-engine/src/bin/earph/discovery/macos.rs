// ABOUTME: Adapts an explicit Darwin discovery request to the system Bonjour browser.
// ABOUTME: Applies the same numeric candidate policy used by other CLI backends.
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

pub(super) fn browse(
    interface: i32,
    interrupted: &AtomicBool,
) -> Result<BTreeSet<String>, &'static str> {
    earph_network::sendspin::bonjour::browse(
        interface,
        interrupted,
        super::BROWSE_TIMEOUT,
        super::MAX_CANDIDATES,
        super::candidate,
    )
}
