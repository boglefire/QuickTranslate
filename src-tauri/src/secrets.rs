//! API keys live in Windows Credential Manager under the same targets as v1.

pub const OPENROUTER: &str = "openrouter_api_key";

#[cfg(windows)]
pub fn read(name: &str) -> Option<String> {
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    use windows::core::HSTRING;

    let target = HSTRING::from(format!("QuickTranslate/{name}"));
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(
            &target,
            CRED_TYPE_GENERIC,
            Some(CRED_FLAGS(0).0),
            &mut credential,
        )
        .ok()?;
        let blob = std::slice::from_raw_parts(
            (*credential).CredentialBlob,
            (*credential).CredentialBlobSize as usize,
        );
        let value = String::from_utf8(blob.to_vec()).ok();
        CredFree(credential as *const _);
        value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }
}

#[cfg(not(windows))]
pub fn read(_name: &str) -> Option<String> {
    None
}
