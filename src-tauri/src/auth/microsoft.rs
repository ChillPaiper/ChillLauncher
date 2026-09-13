/// Microsoft OAuth2 Device Code Flow for Minecraft authentication.
///
/// Flow:
/// 1. POST to /oauth2/v2.0/devicecode → get user_code + device_code
/// 2. Open browser (or show user_code to user)
/// 3. Poll /oauth2/v2.0/token until success or expiry
/// 4. Exchange MS token → Xbox Live → XSTS → Minecraft token
/// 5. Fetch Minecraft profile (uuid + name)

use serde::{Deserialize, Serialize};
use crate::error::LauncherError;

const CLIENT_ID: &str = "00000000402b5328"; // Standard Xbox Live client ID used by official launcher
const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Deserialize)]
struct MsTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct XblResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    display_claims: serde_json::Value,
}

#[derive(Debug, Deserialize, Serialize)]
struct XstsResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    display_claims: serde_json::Value,
    #[serde(rename = "XErr")]
    xerr: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
struct MinecraftTokenResponse {
    access_token: String,
    username: String, // This is a UUID for the game session, NOT the Minecraft UUID
    expires_in: Option<i64>,
}

#[derive(Debug, Deserialize, Serialize)]
struct McProfileResponse {
    id: String,
    name: String,
}

pub struct MicrosoftAuth;

impl MicrosoftAuth {
    /// Start Device Code Flow — returns user_code and verification_uri for display
    pub async fn start_device_flow() -> Result<serde_json::Value, LauncherError> {
        let client = reqwest::Client::new();
        let resp = client
            .post("https://login.live.com/oauth20_connect.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("scope", SCOPE),
                ("response_type", "device_code"),
            ])
            .send()
            .await?
            .json::<DeviceCodeResponse>()
            .await?;

        Ok(serde_json::json!({
            "device_code": resp.device_code,
            "user_code": resp.user_code,
            "verification_uri": resp.verification_uri,
            "expires_in": resp.expires_in,
            "interval": resp.interval,
        }))
    }

    /// Poll for token — call repeatedly every `interval` seconds.
    /// Returns Ok(account_json) when authenticated, Err("authorization_pending") while waiting.
    pub async fn poll_device_flow(device_code: &str) -> Result<serde_json::Value, LauncherError> {
        let client = reqwest::Client::new();

        // Step 1: Poll for MS token
        let token_resp = client
            .post("https://login.live.com/oauth20_token.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", device_code),
            ])
            .send()
            .await?
            .json::<MsTokenResponse>()
            .await?;

        if let Some(err) = &token_resp.error {
            if err == "authorization_pending" || err == "slow_down" {
                // Normal waiting state — not an error. JS will keep polling.
                return Ok(serde_json::json!(null));
            }
            return Err(LauncherError::Auth(format!(
                "{}: {}",
                err,
                token_resp.error_description.unwrap_or_default()
            )));
        }

        let ms_token = token_resp
            .access_token
            .ok_or_else(|| LauncherError::Auth("No access token".to_string()))?;

        Self::exchange_ms_token_for_minecraft_profile(&client, &ms_token, token_resp.refresh_token).await
    }

    /// Exchange a Microsoft OAuth2 access_token for an active Minecraft session profile.
    async fn exchange_ms_token_for_minecraft_profile(
        client: &reqwest::Client,
        ms_token: &str,
        refresh_token: Option<String>,
    ) -> Result<serde_json::Value, LauncherError> {
        // Step 2: Authenticate with Xbox Live
        let xbl = client
            .post("https://user.auth.xboxlive.com/user/authenticate")
            .json(&serde_json::json!({
                "Properties": {
                    "AuthMethod": "RPS",
                    "SiteName": "user.auth.xboxlive.com",
                    "RpsTicket": format!("d={}", ms_token)
                },
                "RelyingParty": "http://auth.xboxlive.com",
                "TokenType": "JWT"
            }))
            .send()
            .await?
            .json::<XblResponse>()
            .await?;

        let userhash = xbl
            .display_claims
            .get("xui")
            .and_then(|x| x.get(0))
            .and_then(|x| x.get("uhs"))
            .and_then(|x| x.as_str())
            .ok_or_else(|| LauncherError::Auth("No XBL userhash".to_string()))?
            .to_string();

        // Step 3: Get XSTS token
        let xsts = client
            .post("https://xsts.auth.xboxlive.com/xsts/authorize")
            .json(&serde_json::json!({
                "Properties": {
                    "SandboxId": "RETAIL",
                    "UserTokens": [xbl.token]
                },
                "RelyingParty": "rp://api.minecraftservices.com/",
                "TokenType": "JWT"
            }))
            .send()
            .await?
            .json::<XstsResponse>()
            .await?;

        if let Some(xerr) = xsts.xerr {
            let msg = match xerr {
                2148916233 => "Account has no Xbox profile. Create one at xbox.com.",
                2148916235 => "Xbox Live is not available in your region.",
                2148916238 => "Child account must be added to a Family.",
                _ => "XSTS authentication failed.",
            };
            return Err(LauncherError::Auth(msg.to_string()));
        }

        // Step 4: Get Minecraft token
        let mc_token_resp = client
            .post("https://api.minecraftservices.com/authentication/login_with_xbox")
            .json(&serde_json::json!({
                "identityToken": format!("XBL3.0 x={};{}", userhash, xsts.token)
            }))
            .send()
            .await?
            .json::<MinecraftTokenResponse>()
            .await?;

        // Step 5: Fetch Minecraft profile
        let profile_resp = client
            .get("https://api.minecraftservices.com/minecraft/profile")
            .bearer_auth(&mc_token_resp.access_token)
            .send()
            .await?;

        if profile_resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(LauncherError::Auth(
                "У этой учетной записи Microsoft нет купленной лицензии Minecraft Java Edition.".to_string(),
            ));
        }
        if !profile_resp.status().is_success() {
            return Err(LauncherError::Auth(format!(
                "Не удалось получить профиль Minecraft (HTTP {}).",
                profile_resp.status()
            )));
        }

        let profile = profile_resp
            .json::<McProfileResponse>()
            .await?;

        let now = chrono::Utc::now().timestamp();
        let expires_at = now + mc_token_resp.expires_in.unwrap_or(86400);

        Ok(serde_json::json!({
            "type": "microsoft",
            "uuid": profile.id,
            "username": profile.name,
            "access_token": mc_token_resp.access_token,
            "refresh_token": refresh_token,
            "expires_at": expires_at,
        }))
    }

    /// Refresh Minecraft session using a Microsoft OAuth2 refresh_token.
    pub async fn refresh_session(refresh_token: &str) -> Result<serde_json::Value, LauncherError> {
        let client = reqwest::Client::new();
        let token_resp = client
            .post("https://login.live.com/oauth20_token.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("scope", SCOPE),
            ])
            .send()
            .await?
            .json::<MsTokenResponse>()
            .await?;

        if let Some(err) = &token_resp.error {
            return Err(LauncherError::Auth(format!(
                "Token refresh error: {}: {}",
                err,
                token_resp.error_description.unwrap_or_default()
            )));
        }

        let ms_token = token_resp
            .access_token
            .ok_or_else(|| LauncherError::Auth("No access token from refresh".to_string()))?;

        let new_refresh = token_resp.refresh_token.or_else(|| Some(refresh_token.to_string()));

        Self::exchange_ms_token_for_minecraft_profile(&client, &ms_token, new_refresh).await
    }
}
