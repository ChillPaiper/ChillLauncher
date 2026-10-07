//! Full removal also clears launcher tokens when accounts.json is corrupted.
use windows_sys::Win32::Security::Credentials::*;

fn launcher_token(target: &str) -> bool {
    let Some(user) = target.strip_suffix(".CraftLauncher") else {
        return false;
    };
    let Some(uuid) = user
        .strip_suffix("_access_token")
        .or_else(|| user.strip_suffix("_refresh_token"))
    else {
        return false;
    };
    !uuid.is_empty()
        && uuid.len() <= 64
        && uuid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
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
        assert!(!launcher_token("abc_access_token.AnotherLauncher"));
        assert!(!launcher_token("unrelated.CraftLauncher"));
        assert!(!launcher_token("_access_token.CraftLauncher"));
    }
}
