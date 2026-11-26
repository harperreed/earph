// ABOUTME: Browses Sendspin servers only on the explicitly selected Darwin interface.
// ABOUTME: Keeps current service, target and address observations bounded until the browse ends.
mod native;
use native::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString, c_char},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const SERVICE: &CStr = c"_sendspin-server._tcp";
const DOMAIN: &CStr = c"local.";
const ADD: u32 = 2;
const FORCE_MULTICAST: u32 = 0x400;
type Services = BTreeMap<CString, Option<Service>>;
const MAX_RECORDS: usize = 16;

fn txt_path(mut data: &[u8]) -> Option<&[u8]> {
    let mut path = None;
    while let Some((&size, rest)) = data.split_first() {
        let (item, remaining) = rest.split_at_checked(size as usize)?;
        let equal = item.iter().position(|v| *v == b'=');
        if item[..equal.unwrap_or(item.len())].eq_ignore_ascii_case(b"path") {
            if path.is_some() {
                return None;
            }
            path = Some(&item[equal? + 1..]);
        }
        data = remaining;
    }
    path.filter(|p| !p.is_empty())
}

unsafe extern "C" fn browsed(
    _: Handle,
    flags: u32,
    index: u32,
    status: i32,
    name: *const c_char,
    kind: *const c_char,
    domain: *const c_char,
    context: Handle,
) {
    let Some(names) = (unsafe { Replies::<Services>::receive(context, index, status) }) else {
        return;
    };
    // On a successful callback the DNS-SD ABI supplies these three terminated strings.
    let (name, kind, domain) = unsafe {
        (
            CStr::from_ptr(name),
            CStr::from_ptr(kind),
            CStr::from_ptr(domain),
        )
    };
    if !kind
        .to_bytes()
        .strip_suffix(b".")
        .unwrap_or(kind.to_bytes())
        .eq_ignore_ascii_case(SERVICE.to_bytes())
        || !domain.to_bytes().eq_ignore_ascii_case(DOMAIN.to_bytes())
        || name.to_bytes().len() > 63
    {
        return;
    }
    if flags & ADD == 0 {
        names.remove(name);
    } else if names.len() < MAX_RECORDS {
        names.entry(name.to_owned()).or_default();
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    host: CString,
    port: u16,
    path: Vec<u8>,
}

unsafe extern "C" fn resolved(
    _: Handle,
    _: u32,
    index: u32,
    status: i32,
    _: *const c_char,
    host: *const c_char,
    port: u16,
    size: u16,
    txt: *const u8,
    context: Handle,
) {
    let Some(target) = (unsafe { Replies::<Option<Target>>::receive(context, index, status) })
    else {
        return;
    };
    *target = None;
    let host = unsafe { CStr::from_ptr(host) };
    let name = host.to_bytes();
    // Only absolute .local hostnames may start an address lookup. Reject escaped DNS text.
    let Some(suffix_start) = name.len().checked_sub(b".local.".len()) else {
        return;
    };
    let (prefix, suffix) = name.split_at(suffix_start);
    if prefix.is_empty()
        || name.len() > 254
        || !suffix.eq_ignore_ascii_case(b".local.")
        || !prefix.split(|b| *b == b'.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        })
        || port == 0
        || size == 0
        || txt.is_null()
    {
        return;
    }
    let Some(path) = txt_path(unsafe { std::slice::from_raw_parts(txt, size.into()) }) else {
        return;
    };
    *target = Some(Target {
        host: host.to_owned(),
        port: u16::from_be(port),
        path: path.to_owned(),
    });
}

unsafe extern "C" fn addressed(
    _: Handle,
    flags: u32,
    index: u32,
    status: i32,
    _: *const c_char,
    address: *const libc::sockaddr,
    _: u32,
    context: Handle,
) {
    let Some(ips) = (unsafe { Replies::<BTreeSet<IpAddr>>::receive(context, index, status) })
    else {
        return;
    };
    let Some(sa) = (unsafe { address.as_ref() }) else {
        return;
    };
    let ip = match i32::from(sa.sa_family) {
        libc::AF_INET if usize::from(sa.sa_len) >= size_of::<libc::sockaddr_in>() => {
            let bytes =
                unsafe { (*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr }.to_ne_bytes();
            IpAddr::V4(Ipv4Addr::from(bytes))
        }
        libc::AF_INET6 if usize::from(sa.sa_len) >= size_of::<libc::sockaddr_in6>() => {
            IpAddr::V6(Ipv6Addr::from(unsafe {
                (*address.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr
            }))
        }
        _ => return,
    };
    if flags & ADD == 0 {
        ips.remove(&ip);
    } else if ips.len() < MAX_RECORDS {
        ips.insert(ip);
    }
}

struct Service {
    resolver: Operation<Option<Target>>,
    addresses: Option<(Target, Operation<BTreeSet<IpAddr>>)>,
}

impl Service {
    fn resolve(index: u32, name: &CStr) -> Result<Self, &'static str> {
        let resolver = Operation::start(index, |handle, ctx| unsafe {
            DNSServiceResolve(
                handle,
                FORCE_MULTICAST,
                index,
                name.as_ptr(),
                SERVICE.as_ptr(),
                DOMAIN.as_ptr(),
                resolved,
                ctx,
            )
        })?;
        Ok(Self {
            resolver,
            addresses: None,
        })
    }
    fn update(&mut self, index: u32) -> Result<(), &'static str> {
        self.resolver.poll(0)?;
        let target = self.resolver.data().as_ref();
        if self.addresses.as_ref().map(|(old, _)| old) != target {
            self.addresses = None;
            if let Some(target) = target {
                let lookup = Operation::start(index, |handle, ctx| unsafe {
                    // Request both IPv4 and IPv6 on the same interface as browse and resolve.
                    DNSServiceGetAddrInfo(
                        handle,
                        FORCE_MULTICAST,
                        index,
                        3,
                        target.host.as_ptr(),
                        addressed,
                        ctx,
                    )
                })?;
                self.addresses = Some((target.clone(), lookup));
            }
        }
        if let Some((_, query)) = &mut self.addresses {
            query.poll(0)?;
        }
        Ok(())
    }
}

/// Read Bonjour for a bounded interval without connecting to the discovered services.
pub fn browse(
    index: i32,
    interrupted: &AtomicBool,
    timeout: Duration,
    limit: usize,
    candidate: fn(IpAddr, u16, &[u8]) -> Option<String>,
) -> Result<BTreeSet<String>, &'static str> {
    let mut name = [0; libc::IF_NAMESIZE];
    if index <= 0 || unsafe { libc::if_indextoname(index as u32, name.as_mut_ptr()) }.is_null() {
        return Err("selected Bonjour interface does not exist");
    }
    if interrupted.load(Ordering::Acquire) || limit == 0 || timeout.is_zero() {
        return Ok(BTreeSet::new());
    }
    let index = index as u32;
    let deadline = Instant::now() + timeout.min(Duration::from_secs(5));
    let mut browser = Operation::<Services>::start(index, |handle, ctx| unsafe {
        DNSServiceBrowse(
            handle,
            0,
            index,
            SERVICE.as_ptr(),
            DOMAIN.as_ptr(),
            browsed,
            ctx,
        )
    })?;
    while !interrupted.load(Ordering::Acquire) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        browser.poll(remaining.as_millis().clamp(1, 25) as i32)?;
        for (name, slot) in browser.data_mut() {
            let service = match slot {
                Some(service) => service,
                None => slot.insert(Service::resolve(index, name)?),
            };
            service.update(index)?;
        }
    }
    let mut result = BTreeSet::new();
    for service in browser.data().values().flatten() {
        if let Some((target, addresses)) = &service.addresses {
            for &ip in addresses.data() {
                if let Some(url) = candidate(ip, target.port, &target.path) {
                    result.insert(url);
                    if result.len() >= limit.min(MAX_RECORDS) {
                        return Ok(result);
                    }
                }
            }
        }
    }
    Ok(result)
}
#[cfg(test)]
mod tests;
