// ABOUTME: Stores one committed document in an explicitly selected macOS keychain.
// ABOUTME: Allows a user-requested permission prompt only while reading the existing pairing item.
use crate::{StoreError, decode, wire::Action};
use core_foundation::base::TCFType;
use security_framework::{
    base::Error,
    item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult},
    os::macos::{keychain::SecKeychain, keychain_item::SecKeychainItem},
};
use security_framework_sys::base::{
    SecKeychainAttributeList, SecKeychainItemRef, SecKeychainRef, errSecAuthFailed as AUTH_FAILED,
    errSecItemNotFound as ITEM_NOT_FOUND,
};
use security_framework_sys::keychain_item::SecKeychainItemFreeContent;
use std::{ffi::c_void, path::Path, ptr};
// Verified against Apple SecBase.h; absent from the sys crate.
const INTERACTION_NOT_ALLOWED: i32 = -25308;
const USER_CANCELED: i32 = -128;
const SERVICE: &str = "org.earph.credentials";
const ACCOUNT: &str = "sendspin-committed-v1";
// Apple's SecKeychainItem.h and SecKeychain.h declare these legacy calls.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeychainItemCopyContent(
        item: SecKeychainItemRef,
        class: *mut u32,
        attributes: *mut SecKeychainAttributeList,
        len: *mut u32,
        data: *mut *mut c_void,
    ) -> i32;
    fn SecKeychainGetStatus(keychain: SecKeychainRef, status: *mut u32) -> i32;
}
fn error(error: Error) -> StoreError {
    match error.code() {
        ITEM_NOT_FOUND => StoreError::Missing,
        _ => StoreError::Unavailable,
    }
}
fn unlocked(keychain: &SecKeychain) -> Result<(), StoreError> {
    let mut status = 0;
    // SAFETY: The retained keychain reference and writable status pointer remain live during this synchronous call.
    let code = unsafe { SecKeychainGetStatus(keychain.as_concrete_TypeRef(), &mut status) };
    if code != 0 {
        return Err(StoreError::Unavailable);
    }
    if status & 1 == 0 {
        return Err(StoreError::Locked);
    }
    Ok(())
}
fn locate(keychain: &SecKeychain) -> Result<SecKeychainItem, StoreError> {
    unlocked(keychain)?;
    let results = ItemSearchOptions::new()
        .keychains(std::slice::from_ref(keychain))
        .class(ItemClass::generic_password())
        .service(SERVICE)
        .account(ACCOUNT)
        .limit(Limit::Max(2))
        .load_refs(true)
        .search()
        .map_err(error)?;
    if results.len() > 1 {
        return Err(StoreError::Ambiguous);
    }
    match results.into_iter().next() {
        Some(SearchResult::Ref(Reference::KeychainItem(item))) => Ok(item),
        None => Err(StoreError::Missing),
        _ => Err(StoreError::Unavailable),
    }
}
fn read_item(keychain: &SecKeychain, item: &SecKeychainItem) -> Result<Vec<u8>, StoreError> {
    let mut len = 0;
    let mut data = ptr::null_mut();
    // SAFETY: The retained item and both outputs stay live until Security returns.
    let status = unsafe {
        SecKeychainItemCopyContent(
            item.as_concrete_TypeRef(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut len,
            &mut data,
        )
    };
    if status != 0 {
        unlocked(keychain)?;
        return Err(match status {
            INTERACTION_NOT_ALLOWED | AUTH_FAILED | USER_CANCELED => StoreError::PermissionRequired,
            // The item existed at lookup. A concurrent removal cannot authorize creation.
            _ => StoreError::Unavailable,
        });
    }
    let result = if data.is_null() || len == 0 || len as usize > crate::DOCUMENT_BYTES {
        Err(StoreError::InvalidDocument)
    } else {
        // SAFETY: Security returned a non-null buffer of len bytes on success.
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len as usize) };
        decode(bytes).map(|_| bytes.to_vec())
    };
    // SAFETY: This releases the Security-owned data from this exact successful copy.
    unsafe {
        SecKeychainItemFreeContent(ptr::null_mut(), data);
    }
    result
}
fn read(keychain: &SecKeychain) -> Result<Vec<u8>, StoreError> {
    read_item(keychain, &locate(keychain)?)
}
pub(crate) fn execute(path: &Path, action: &Action) -> Result<Vec<u8>, StoreError> {
    // Each helper serves one request. Find the exact item with interaction disabled.
    let no_interaction =
        SecKeychain::disable_user_interaction().map_err(|_| StoreError::Unavailable)?;
    let keychain = SecKeychain::open(path).map_err(|_| StoreError::Unavailable)?;
    match action {
        Action::Read => read(&keychain),
        Action::AuthorizePairedServers => {
            let item = locate(&keychain)?;
            drop(no_interaction);
            crate::public_server_bytes(&read_item(&keychain, &item)?)
        }
        Action::PairedServers => crate::public_server_bytes(&read(&keychain)?),
        Action::Commit(bytes) => {
            match locate(&keychain) {
                Ok(mut item) => {
                    read_item(&keychain, &item)?;
                    item.set_password(bytes)
                        .map_err(|_| StoreError::Uncertain)?;
                }
                Err(StoreError::Missing) => keychain
                    .add_generic_password(SERVICE, ACCOUNT, bytes)
                    .map_err(|_| StoreError::Uncertain)?,
                Err(e) => return Err(e),
            }
            let observed = read(&keychain).map_err(|_| StoreError::Uncertain)?;
            if observed != *bytes {
                return Err(StoreError::Uncertain);
            }
            Ok(observed)
        }
    }
}
