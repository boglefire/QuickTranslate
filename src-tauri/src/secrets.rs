//! API keys live in Windows Credential Manager under the same targets as v1.

pub const OPENROUTER: &str = "openrouter_api_key";
pub const DEEPSEEK: &str = "deepseek_api_key";
pub const CLAUDE: &str = "anthropic_api_key";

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
        let value = decode(blob);
        CredFree(credential as *const _);
        value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }
}

/// Store a key (UTF-8, like v1). An empty value deletes it.
#[cfg(windows)]
pub fn write(name: &str, value: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::PWSTR;

    let value = value.trim();
    if value.is_empty() {
        return delete(name);
    }
    let mut target: Vec<u16> = format!("QuickTranslate/{name}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut user: Vec<u16> = "QuickTranslate".encode_utf16().chain([0]).collect();
    let mut blob = value.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    let result = unsafe { CredWriteW(&credential, 0) };
    blob.fill(0);
    result.map_err(|e| e.message())
}

#[cfg(windows)]
pub fn delete(name: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    use windows::core::HSTRING;

    let target = HSTRING::from(format!("QuickTranslate/{name}"));
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        // Nothing stored is the same as deleted.
        Err(e) if e.code().0 as u32 == 0x8007_0490 => Ok(()),
        Err(e) => Err(e.message()),
    }
}

#[cfg(not(windows))]
pub fn write(_name: &str, _value: &str) -> Result<(), String> {
    Err("not supported".into())
}

#[cfg(not(windows))]
pub fn delete(_name: &str) -> Result<(), String> {
    Err("not supported".into())
}

/// v1 stores keys as UTF-8; `cmdkey /pass` stores them as UTF-16LE.
fn decode(blob: &[u8]) -> Option<String> {
    let utf16 = blob.len() >= 2
        && blob.len().is_multiple_of(2)
        && blob.iter().skip(1).step_by(2).all(|b| *b == 0);
    if utf16 {
        let (pairs, _) = blob.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        return String::from_utf16(&units).ok();
    }
    String::from_utf8(blob.to_vec()).ok()
}

#[cfg(not(windows))]
pub fn read(_name: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn live_write_read_delete() {
        let name = "test_roundtrip_key";
        write(name, "  sk-test-123  ").unwrap();
        assert_eq!(read(name).as_deref(), Some("sk-test-123"));
        write(name, "").unwrap();
        assert_eq!(read(name), None);
        delete(name).unwrap();
    }

    #[test]
    fn decodes_utf8_and_utf16_blobs() {
        assert_eq!(decode(b"sk-abc").as_deref(), Some("sk-abc"));
        let utf16: Vec<u8> = "sk-abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&utf16).as_deref(), Some("sk-abc"));
    }
}
