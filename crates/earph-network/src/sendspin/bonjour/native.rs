// ABOUTME: Owns Darwin DNSServiceRef handles and their synchronous callback storage.
// ABOUTME: Polls only descriptors supplied by Bonjour and releases each request before its state.
use std::{
    ffi::{c_char, c_void},
    io, ptr,
};

pub(super) type Handle = *mut c_void;
pub(super) type BrowseReply = unsafe extern "C" fn(
    Handle,
    u32,
    u32,
    i32,
    *const c_char,
    *const c_char,
    *const c_char,
    Handle,
);
pub(super) type ResolveReply = unsafe extern "C" fn(
    Handle,
    u32,
    u32,
    i32,
    *const c_char,
    *const c_char,
    u16,
    u16,
    *const u8,
    Handle,
);
pub(super) type AddressReply =
    unsafe extern "C" fn(Handle, u32, u32, i32, *const c_char, *const libc::sockaddr, u32, Handle);

// Darwin's public dns_sd.h uses a 32-bit flag set and signed 32-bit errors.
#[link(name = "System")]
unsafe extern "C" {
    pub(super) fn DNSServiceBrowse(
        handle: *mut Handle,
        flags: u32,
        index: u32,
        kind: *const c_char,
        domain: *const c_char,
        reply: BrowseReply,
        context: Handle,
    ) -> i32;
    pub(super) fn DNSServiceResolve(
        handle: *mut Handle,
        flags: u32,
        index: u32,
        name: *const c_char,
        kind: *const c_char,
        domain: *const c_char,
        reply: ResolveReply,
        context: Handle,
    ) -> i32;
    pub(super) fn DNSServiceGetAddrInfo(
        handle: *mut Handle,
        flags: u32,
        index: u32,
        protocol: u32,
        host: *const c_char,
        reply: AddressReply,
        context: Handle,
    ) -> i32;
    fn DNSServiceRefSockFD(handle: Handle) -> i32;
    fn DNSServiceProcessResult(handle: Handle) -> i32;
    fn DNSServiceRefDeallocate(handle: Handle);
}

pub(super) const UNAVAILABLE: &str = "Bonjour discovery is unavailable on the selected interface";

pub(super) struct Replies<T> {
    index: u32,
    failed: bool,
    pub data: T,
}
impl<T> Replies<T> {
    // Each operation installs exactly one typed context before starting the native request.
    pub unsafe fn receive<'a>(context: Handle, index: u32, status: i32) -> Option<&'a mut T> {
        let state = unsafe { &mut *context.cast::<Self>() };
        if status != 0 {
            // NoSuchName and NoSuchRecord are ordinary negative DNS answers.
            if status != -65538 && status != -65554 {
                state.failed = true;
            }
            return None;
        }
        (state.index == index).then_some(&mut state.data)
    }
}

pub(super) struct Operation<T> {
    handle: Handle,
    replies: Box<Replies<T>>,
}

impl<T: Default> Operation<T> {
    pub fn start(
        index: u32,
        start: impl FnOnce(*mut Handle, Handle) -> i32,
    ) -> Result<Self, &'static str> {
        let mut replies = Box::new(Replies {
            index,
            failed: false,
            data: T::default(),
        });
        let mut handle = ptr::null_mut();
        let status = start(&mut handle, ptr::from_mut(replies.as_mut()).cast());
        if status != 0 || handle.is_null() {
            return Err(UNAVAILABLE);
        }
        Ok(Self { handle, replies })
    }
    pub fn data_mut(&mut self) -> &mut T {
        &mut self.replies.data
    }
    pub fn data(&self) -> &T {
        &self.replies.data
    }
    pub fn poll(&mut self, wait_ms: i32) -> Result<(), &'static str> {
        // No dispatch queue owns this handle. Callbacks run here, exclusively, while the box is live.
        let fd = unsafe { DNSServiceRefSockFD(self.handle) };
        if fd < 0 {
            return Err(UNAVAILABLE);
        }
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let count = unsafe { libc::poll(&mut poll, 1, wait_ms) };
        if count < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            return Ok(());
        }
        if count < 0 || poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(UNAVAILABLE);
        }
        if poll.revents & libc::POLLIN != 0 && unsafe { DNSServiceProcessResult(self.handle) } != 0
        {
            return Err(UNAVAILABLE);
        }
        if self.replies.failed {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}
impl<T> Drop for Operation<T> {
    fn drop(&mut self) {
        unsafe { DNSServiceRefDeallocate(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ADD, DOMAIN, SERVICE, Services, browsed};
    use super::*;
    #[test]
    fn browse_callbacks_keep_only_current_services_on_the_requested_interface() {
        let mut state = Replies {
            index: 7,
            failed: false,
            data: Services::new(),
        };
        let ctx = ptr::from_mut(&mut state).cast();
        let reply = |index, flags| unsafe {
            browsed(
                ptr::null_mut(),
                flags,
                index,
                0,
                c"owned".as_ptr(),
                SERVICE.as_ptr(),
                DOMAIN.as_ptr(),
                ctx,
            )
        };
        reply(6, ADD);
        assert!(state.data.is_empty());
        reply(7, ADD);
        reply(7, ADD);
        assert_eq!(state.data.len(), 1);
        reply(6, 0);
        assert_eq!(state.data.len(), 1);
        reply(7, 0);
        assert!(state.data.is_empty());
        // A native error leaves the remaining arguments undefined.
        unsafe {
            browsed(
                ptr::null_mut(),
                0,
                0,
                -65570,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ctx,
            )
        };
        assert!(state.failed);
    }
}
