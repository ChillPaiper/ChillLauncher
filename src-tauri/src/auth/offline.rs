use crate::error::LauncherError;
/// Offline (pirate) account generation.
/// UUID is generated using the standard Mojang offline UUID formula:
/// MD5 hash of "OfflinePlayer:<nickname>", then formatted as UUID v3 (RFC 4122).
/// Matches Java: UUID.nameUUIDFromBytes(("OfflinePlayer:" + nickname).getBytes(StandardCharsets.UTF_8))
use md5::{Digest, Md5};
use uuid::Uuid;

pub struct OfflineAuth;

impl OfflineAuth {
    pub fn create_profile(nickname: &str) -> Result<serde_json::Value, LauncherError> {
        let trimmed = nickname.trim();
        if trimmed.is_empty() {
            return Err(LauncherError::Auth("Nickname cannot be empty".to_string()));
        }
        if trimmed.len() < 2 || trimmed.len() > 16 {
            return Err(LauncherError::Auth(
                "Nickname must be between 2 and 16 characters".to_string(),
            ));
        }
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(LauncherError::Auth(
                "Nickname can only contain letters, numbers, and underscores".to_string(),
            ));
        }

        // Standard Mojang offline UUID: MD5 of "OfflinePlayer:<nickname>"
        // exactly matching Java's UUID.nameUUIDFromBytes(bytes)
        let mut hasher = Md5::new();
        hasher.update(format!("OfflinePlayer:{}", trimmed).as_bytes());
        let mut hash: [u8; 16] = hasher.finalize().into();

        // RFC 4122 / Java nameUUIDFromBytes bit manipulation:
        // Set version 3 (MD5 based)
        hash[6] = (hash[6] & 0x0f) | 0x30;
        // Set IETF variant (variant 2)
        hash[8] = (hash[8] & 0x3f) | 0x80;

        let uuid = Uuid::from_bytes(hash);
        let uuid_str = uuid.simple().to_string();

        Ok(serde_json::json!({
            "type": "offline",
            "uuid": uuid_str,
            "username": trimmed,
            "skin_model": "classic",
            "access_token": "0",
            "refresh_token": null,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_offline_uuid_matches_mojang_standard() {
        // Known standard Mojang offline UUIDs calculated with nameUUIDFromBytes("OfflinePlayer:<nick>"):
        // "Player" -> a01e3843-e521-3998-958a-f459800e4d11
        let profile = OfflineAuth::create_profile("Player").unwrap();
        assert_eq!(profile["uuid"], "a01e3843e5213998958af459800e4d11");

        // "Steve" -> 5627dd98-e6be-3c21-b8a8-e92344183641
        let profile_steve = OfflineAuth::create_profile("Steve").unwrap();
        assert_eq!(profile_steve["uuid"], "5627dd98e6be3c21b8a8e92344183641");
    }

    #[test]
    fn test_offline_uuid_deterministic() {
        let a = OfflineAuth::create_profile("Player1").unwrap();
        let b = OfflineAuth::create_profile("Player1").unwrap();
        assert_eq!(a["uuid"], b["uuid"]);
    }

    #[test]
    fn test_nickname_too_long() {
        let result = OfflineAuth::create_profile("ThisNicknameIsWayTooLong");
        assert!(result.is_err());
    }

    #[test]
    fn test_nickname_invalid_chars() {
        assert!(OfflineAuth::create_profile("user'--").is_err());
        assert!(OfflineAuth::create_profile("<script>").is_err());
        assert!(OfflineAuth::create_profile("user name").is_err());
        assert!(OfflineAuth::create_profile("Valid_User123").is_ok());
    }
}
