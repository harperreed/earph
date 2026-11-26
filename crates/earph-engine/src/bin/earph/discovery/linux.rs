// ABOUTME: Browses the existing Avahi service for Sendspin on one Linux interface.
// ABOUTME: Pins the daemon owner and drops the private bus connection when browsing ends.
use super::{BROWSE_TIMEOUT, MAX_CANDIDATES, candidate};
use async_io::Timer;
use futures_lite::{StreamExt, future};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zbus::{Address, Proxy, address::Transport, connection::Builder, zvariant::OwnedObjectPath};

const SERVICE: &str = "_sendspin-server._tcp";
const DOMAIN: &str = "local";
const MULTICAST: u32 = 2; // AVAHI_LOOKUP_USE_MULTICAST, including for SRV/TXT and address resolution.
const UNAVAILABLE: &str =
    "Sendspin discovery requires a running Avahi service on the local system bus";

pub(super) fn browse(
    interface: i32,
    interrupted: &AtomicBool,
) -> Result<BTreeSet<String>, &'static str> {
    let mut entries = BTreeMap::new();
    let ready = Cell::new(false);
    let deadline = Instant::now() + BROWSE_TIMEOUT;
    let stop = async {
        loop {
            if interrupted.load(Ordering::Relaxed) || Instant::now() >= deadline {
                return if ready.get() {
                    Ok(())
                } else {
                    Err(UNAVAILABLE)
                };
            }
            Timer::at(deadline.min(Instant::now() + Duration::from_millis(50))).await;
        }
    };
    future::block_on(future::or(stop, lookup(interface, &ready, &mut entries)))?;
    Ok(entries.into_values().collect())
}

async fn lookup(
    interface: i32,
    ready: &Cell<bool>,
    entries: &mut BTreeMap<(i32, String), String>,
) -> Result<(), &'static str> {
    let address = Address::system().map_err(|_| UNAVAILABLE)?;
    if !matches!(address.transport(), Transport::Unix(_)) {
        return Err(UNAVAILABLE);
    }
    let connection = Builder::address(address)
        .map_err(|_| UNAVAILABLE)?
        .max_queued(32)
        .method_timeout(Duration::from_secs(1))
        .build()
        .await
        .map_err(|_| UNAVAILABLE)?;
    let bus = zbus::fdo::DBusProxy::new(&connection)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let owner = bus
        .get_name_owner(
            zbus::names::BusName::from_static_str("org.freedesktop.Avahi")
                .map_err(|_| UNAVAILABLE)?,
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
    let server = Proxy::new(
        &connection,
        owner.as_str(),
        "/",
        "org.freedesktop.Avahi.Server2",
    )
    .await
    .map_err(|_| UNAVAILABLE)?;
    let _: String = server
        .call("GetNetworkInterfaceNameByIndex", &(interface,))
        .await
        .map_err(|_| "Avahi could not find the selected interface")?;
    let object: OwnedObjectPath = server
        .call(
            "ServiceBrowserPrepare",
            &(interface, -1i32, SERVICE, DOMAIN, MULTICAST),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
    let browser = Proxy::new(
        &connection,
        owner.as_str(),
        object.as_str(),
        "org.freedesktop.Avahi.ServiceBrowser",
    )
    .await
    .map_err(|_| UNAVAILABLE)?;
    let mut signals = browser
        .receive_all_signals()
        .await
        .map_err(|_| UNAVAILABLE)?;
    browser
        .call::<_, _, ()>("Start", &())
        .await
        .map_err(|_| UNAVAILABLE)?;
    ready.set(true);
    for _ in 0..128 {
        let message = signals.next().await.ok_or(UNAVAILABLE)?;
        let header = message.header();
        let member = header.member().map(|s| s.as_str());
        match member {
            Some("AllForNow") => break,
            Some("Failure") => return Err("Avahi could not browse the selected interface"),
            Some("ItemNew" | "ItemRemove") => {}
            _ => continue,
        }
        let body = message.body();
        if body.len() > 1024 {
            continue;
        }
        let (scope, proto, name, typ, domain, _): (i32, i32, &str, &str, &str, u32) =
            body.deserialize().map_err(|_| UNAVAILABLE)?;
        if scope != interface
            || !matches!(proto, 0 | 1)
            || typ != SERVICE
            || domain != DOMAIN
            || name.len() > 63
        {
            continue;
        }
        let key = (proto, name.to_owned());
        if member == Some("ItemRemove") {
            entries.remove(&key);
        } else if entries.len() < MAX_CANDIDATES
            && let Some(url) = resolve(&server, scope, proto, name).await
        {
            entries.insert(key, url);
        }
    }
    // Avahi frees its per-client browsers and pending resolvers on D-Bus disconnect.
    Ok(())
}

async fn resolve(server: &Proxy<'_>, scope: i32, proto: i32, name: &str) -> Option<String> {
    let message = server
        .call_method(
            "ResolveService",
            &(scope, proto, name, SERVICE, DOMAIN, proto, MULTICAST),
        )
        .await
        .ok()?;
    let body = message.body();
    if body.len() > 8192 {
        return None;
    }
    type Resolved<'a> = (
        i32,
        i32,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        i32,
        &'a str,
        u16,
        Vec<&'a [u8]>,
        u32,
    );
    let (iface, family, instance, typ, domain, _, af, address, port, txt, _) =
        body.deserialize::<Resolved>().ok()?;
    if iface != scope
        || family != proto
        || af != proto
        || instance != name
        || typ != SERVICE
        || domain != DOMAIN
    {
        return None;
    }
    let path = earph_network::sendspin::discovery_path(txt.into_iter().map(Some))?;
    candidate(address.parse().ok()?, port, path)
}
