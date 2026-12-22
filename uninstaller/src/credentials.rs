//! Full removal also clears launcher tokens when accounts.json is corrupted.
use windows_sys::Win32::Security::Credentials::*;

fn valid_uuid_like(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}
fn is_chunk_suffix(s: &str) -> bool {
    let Some((id, idx)) = s.rsplit_once('_') else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        && idx.len() == 1
        && matches!(idx.as_bytes()[0], b'0'..=b'7')
}
fn launcher_token(target: &str) -> bool {
    let Some(user) = target.strip_suffix(".CraftLauncher") else {
        return false;
    };
    if let Some(uuid) = user
        .strip_suffix("_access_token")
        .or_else(|| user.strip_suffix("_refresh_token"))
    {
        return valid_uuid_like(uuid);
    }
    for marker in ["_access_token_", "_refresh_token_"] {
        if let Some((uuid, suffix)) = user.split_once(marker) {
            return valid_uuid_like(uuid) && is_chunk_suffix(suffix);
        }
    }
    false
}
pub fn remove_launcher_credentials() -> Result<(), String> {
    unsafe {
        let mut count = 0;
        let mut credentials = std::ptr::null_mut();
        if CredEnumerateW(std::ptr::null(), 0, &mut count, &mut credentials) == 0 {
            let code = windows_sys::Win32::Foundation::GetLastError();
            if code == windows_sys::Win32::Foundation::ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(format!(
                "Не удалось проверить сохранённые токены лаунчера (Windows {code})."
            ));
        }
        let mut errors = Vec::new();
        for credential in std::slice::from_raw_parts(credentials, count as usize) {
            let credential = &**credential;
            if credential.Type != CRED_TYPE_GENERIC || credential.TargetName.is_null() {
                continue;
            }
            let mut length = 0;
            while length < 32768 && *credential.TargetName.add(length) != 0 {
                length += 1;
            }
            if length == 32768 {
                continue;
            }
            // Inspect only target identifiers; passwords and token blobs are never read.
            let target =
                String::from_utf16_lossy(std::slice::from_raw_parts(credential.TargetName, length));
            if launcher_token(&target)
                && CredDeleteW(credential.TargetName, credential.Type, 0) == 0
            {
                let code = windows_sys::Win32::Foundation::GetLastError();
                if code != windows_sys::Win32::Foundation::ERROR_NOT_FOUND {
                    errors.push(code);
                }
            }
        }
        CredFree(credentials as _);
        if !errors.is_empty() {
            return Err(format!(
                "Не удалось удалить токены лаунчера (Windows {:?}).",
                errors
            ));
        }
    }
    Ok(())
}
#[cfg(test)]
mod credential_tests {
    use super::launcher_token;
    #[test]
    fn selects_only_launcher_account_tokens() {
        assert!(launcher_token("abc-123_access_token.CraftLauncher"));
        assert!(launcher_token("abc-123_refresh_token.CraftLauncher"));
        assert!(launcher_token("abc-123_access_token_11111111-2222-3333-4444-555555555555_0.CraftLauncher"));
        assert!(launcher_token("abc-123_refresh_token_11111111-2222-3333-4444-555555555555_7.CraftLauncher"));
        assert!(!launcher_token("abc-123_access_token_11111111-2222-3333-4444-555555555555_8.CraftLauncher"));
        assert!(!launcher_token("abc-123_access_token_notauuid_0.CraftLauncher"));
        assert!(!launcher_token("abc_access_token.AnotherLauncher"));
        assert!(!launcher_token("unrelated.CraftLauncher"));
        assert!(!launcher_token("_access_token.CraftLauncher"));
    }
}
