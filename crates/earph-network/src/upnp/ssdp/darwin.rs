// ABOUTME: Binds Darwin SSDP sockets to the operator's chosen IPv4 address and interface.
// ABOUTME: Accepts search datagrams only when the kernel confirms their arrival interface and group.
use super::{Advertisement, GROUP, SSDP_GROUP, SsdpEndpoint, SsdpScheduler};
use nix::sys::socket::{ControlMessageOwned, MsgFlags, SockaddrIn, recvmsg, setsockopt, sockopt};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io::{self, IoSliceMut},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    num::NonZeroU32,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

pub(super) struct Arrival {
    index: NonZeroU32,
    control: Vec<u8>,
}

impl Arrival {
    pub(super) fn receive(
        &mut self,
        socket: &UdpSocket,
        bytes: &mut [u8],
    ) -> io::Result<Option<(usize, SocketAddr)>> {
        let mut slices = [IoSliceMut::new(bytes)];
        let packet = recvmsg::<SockaddrIn>(
            socket.as_raw_fd(),
            &mut slices,
            Some(&mut self.control),
            MsgFlags::empty(),
        )?;
        if packet
            .flags
            .intersects(MsgFlags::MSG_CTRUNC | MsgFlags::MSG_TRUNC)
        {
            return Ok(None);
        }
        let Some(peer) = packet.address else {
            return Ok(None);
        };
        let selected = packet.cmsgs()?.any(|message| {
            matches!(message,
            ControlMessageOwned::Ipv4PacketInfo(info)
            if info.ipi_ifindex == self.index.get()
                && Ipv4Addr::from(info.ipi_addr.s_addr.to_ne_bytes()) == SSDP_GROUP)
        });
        Ok(selected.then(|| {
            (
                packet.bytes,
                SocketAddr::V4(SocketAddrV4::new(peer.ip(), peer.port())),
            )
        }))
    }
}

fn verify_address(socket: &Socket, address: Ipv4Addr, index: NonZeroU32) -> io::Result<()> {
    // SIOCGIFADDR queries just the named interface. Supply the requested address and check the kernel’s answer.
    // The Darwin ifreq contains plain C data, and the name buffer has IFNAMSIZ bytes.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    if unsafe { libc::if_indextoname(index.get(), request.ifr_name.as_mut_ptr()) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    let addr = socket2::SockAddr::from(SocketAddrV4::new(address, 0));
    // Darwin sockaddr_in and sockaddr each occupy 16 bytes. The ioctl copies this ifreq in and out.
    request.ifr_ifru.ifru_addr = unsafe { *addr.as_ptr().cast::<libc::sockaddr>() };
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFADDR, &mut request) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // Read the kernel's address with the alignment supported by the ifreq union.
    let found = unsafe {
        std::ptr::addr_of!(request.ifr_ifru.ifru_addr)
            .cast::<libc::sockaddr_in>()
            .read_unaligned()
    };
    if found.sin_family != libc::AF_INET as u8
        || Ipv4Addr::from(found.sin_addr.s_addr.to_ne_bytes()) != address
    {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "selected address does not belong to this interface",
        ));
    }
    Ok(())
}

impl SsdpEndpoint {
    /// Enables SSDP only for the selected Darwin address/index pair.
    pub fn bind_selected_multicast(
        advertisement: Advertisement,
        ttl: u32,
        index: NonZeroU32,
    ) -> io::Result<Self> {
        if !(1..=255).contains(&ttl) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "multicast TTL must be 1 through 255",
            ));
        }
        let address = *advertisement.address.ip();
        let send = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        verify_address(&send, address, index)?;
        send.bind_device_by_index_v4(Some(index))?;
        send.set_reuse_address(true)?;
        send.bind(&SocketAddrV4::new(address, GROUP.port()).into())?;
        send.set_multicast_if_v4(&address)?;
        send.set_multicast_ttl_v4(ttl)?;
        send.set_nonblocking(true)?;

        let receive = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        receive.bind_device_by_index_v4(Some(index))?;
        setsockopt(&receive, sockopt::Ipv4PacketInfo, &true)?;
        receive.set_reuse_address(true)?;
        receive.bind(&GROUP.into())?;
        receive.join_multicast_v4(&SSDP_GROUP, &address)?;
        receive.set_nonblocking(true)?;
        Ok(Self {
            receive: receive.into(),
            send: send.into(),
            selected: Some(Arrival {
                index,
                control: nix::cmsg_space!(libc::in_pktinfo),
            }),
            scheduler: SsdpScheduler::new(advertisement),
            started: Instant::now(),
            next_alive: Duration::ZERO,
            multicast: true,
        })
    }
}

#[cfg(test)]
mod tests;
