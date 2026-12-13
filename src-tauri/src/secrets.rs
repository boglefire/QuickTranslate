//! API keys live in Windows Credential Manager under the same targets as v1.

pub const OPENROUTER: &str = "openrouter_api_key";
pub const DEEPSEEK: &str = "deepseek_api_key";
pub const CLAUDE: &str = "claude_api_key";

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
    fn decodes_utf8_and_utf16_blobs() {
        assert_eq!(decode(b"sk-abc").as_deref(), Some("sk-abc"));
        let utf16: Vec<u8> = "sk-abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&utf16).as_deref(), Some("sk-abc"));
    }
}
