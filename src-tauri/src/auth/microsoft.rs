use crate::error::LauncherError;
/// Microsoft OAuth2 Device Code Flow for Minecraft authentication.
///
/// Flow:
/// 1. POST to /oauth2/v2.0/devicecode → get user_code + device_code
/// 2. Open browser (or show user_code to user)
/// 3. Poll /oauth2/v2.0/token until success or expiry
/// 4. Exchange MS token → Xbox Live → XSTS → Minecraft token
/// 5. Fetch Minecraft profile (uuid + name)
use serde::{de::DeserializeOwned, Deserialize, Serialize};

const CLIENT_ID: &str = "00000000402b5328"; // Standard Xbox Live client ID used by official launcher
const SCOPE: &str = "XboxLive.signin offline_access";
const MAX_AUTH_RESPONSE_SIZE: usize = 1024 * 1024;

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
    token: Option<String>,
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
    #[serde(default)]
    skins: Vec<McProfileSkin>,
}

#[derive(Debug, Deserialize, Serialize)]
struct McProfileSkin {
    url: String,
    #[serde(default)]
    variant: String,
}

pub struct MicrosoftAuth;

fn auth_client() -> Result<reqwest::Client, LauncherError> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(LauncherError::Network)
}

async fn read_auth_json<T: DeserializeOwned>(
    mut response: reqwest::Response,
    operation: &str,
    require_success: bool,
) -> Result<(reqwest::StatusCode, T), LauncherError> {
    let status = response.status();
    if let Some(length) = response.content_length() {
        if length > MAX_AUTH_RESPONSE_SIZE as u64 {
            return Err(LauncherError::Auth(format!(
                "{} response is too large",
                operation
            )));
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len().saturating_add(chunk.len()) > MAX_AUTH_RESPONSE_SIZE {
            return Err(LauncherError::Auth(format!(
                "{} response is too large",
                operation
            )));
        }
        body.extend_from_slice(&chunk);
    }
    if require_success && !status.is_success() {
        return Err(LauncherError::Auth(format!(
            "{} failed with HTTP {}",
            operation, status
        )));
    }
    let parsed = serde_json::from_slice(&body)?;
    Ok((status, parsed))
}

impl MicrosoftAuth {
    /// Start Device Code Flow — returns user_code and verification_uri for display
    pub async fn start_device_flow() -> Result<serde_json::Value, LauncherError> {
        let client = auth_client()?;
        let response = client
            .post("https://login.live.com/oauth20_connect.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("scope", SCOPE),
                ("response_type", "device_code"),
            ])
            .send()
            .await?;
        let (_, resp): (_, DeviceCodeResponse) =
            read_auth_json(response, "Microsoft device authorization", true).await?;
        let verification_uri = reqwest::Url::parse(&resp.verification_uri).map_err(|_| {
            LauncherError::Auth("Microsoft returned an invalid verification URL".to_string())
        })?;
        let safe_verification_uri = verification_uri.scheme() == "https"
            && verification_uri
                .host_str()
                .map(|host| host == "microsoft.com" || host.ends_with(".microsoft.com"))
                .unwrap_or(false);
        if !safe_verification_uri {
            return Err(LauncherError::Auth(
                "Microsoft returned an untrusted verification URL".to_string(),
            ));
        }
        if resp.device_code.len() > 4096 || resp.user_code.len() > 128 {
            return Err(LauncherError::Auth(
                "Microsoft authorization response is invalid".to_string(),
            ));
        }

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
        if device_code.is_empty() || device_code.len() > 4096 {
            return Err(LauncherError::Auth(
                "Invalid Microsoft device code".to_string(),
            ));
        }
        let client = auth_client()?;

        // Step 1: Poll for MS token
        let response = client
            .post("https://login.live.com/oauth20_token.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", device_code),
            ])
            .send()
            .await?;
        let (status, token_resp): (_, MsTokenResponse) =
            read_auth_json(response, "Microsoft token polling", false).await?;

        if let Some(err) = &token_resp.error {
            if err == "authorization_pending" {
                // Normal waiting state — not an error. JS will keep polling.
                return Ok(serde_json::json!(null));
            }
            if err == "slow_down" {
                return Ok(serde_json::json!({ "poll_status": "slow_down" }));
            }
            return Err(LauncherError::Auth(format!(
                "{}: {}",
                err,
                token_resp.error_description.unwrap_or_default()
            )));
        }

        if !status.is_success() {
            return Err(LauncherError::Auth(format!(
                "Microsoft token polling failed with HTTP {}",
                status
            )));
        }

        let ms_token = token_resp
            .access_token
            .ok_or_else(|| LauncherError::Auth("No access token".to_string()))?;

        Self::exchange_ms_token_for_minecraft_profile(&client, &ms_token, token_resp.refresh_token)
            .await
    }

    /// Exchange a Microsoft OAuth2 access_token for an active Minecraft session profile.
    async fn exchange_ms_token_for_minecraft_profile(
        client: &reqwest::Client,
        ms_token: &str,
        refresh_token: Option<String>,
    ) -> Result<serde_json::Value, LauncherError> {
        // Step 2: Authenticate with Xbox Live
        let response = client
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
            .await?;
        let (_, xbl): (_, XblResponse) =
            read_auth_json(response, "Xbox Live authentication", true).await?;

        let userhash = xbl
            .display_claims
            .get("xui")
            .and_then(|x| x.get(0))
            .and_then(|x| x.get("uhs"))
            .and_then(|x| x.as_str())
            .ok_or_else(|| LauncherError::Auth("No XBL userhash".to_string()))?
            .to_string();

        // Step 3: Get XSTS token
        let response = client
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
            .await?;
        let (xsts_status, xsts): (_, XstsResponse) =
            read_auth_json(response, "XSTS authorization", false).await?;

        if let Some(xerr) = xsts.xerr {
            let msg = match xerr {
                2148916233 => "Account has no Xbox profile. Create one at xbox.com.",
                2148916235 => "Xbox Live is not available in your region.",
                2148916238 => "Child account must be added to a Family.",
                _ => "XSTS authentication failed.",
            };
            return Err(LauncherError::Auth(msg.to_string()));
        }
        if !xsts_status.is_success() {
            return Err(LauncherError::Auth(format!(
                "XSTS authentication failed with HTTP {}",
                xsts_status
            )));
        }
        let xsts_token = xsts
            .token
            .ok_or_else(|| LauncherError::Auth("XSTS response has no token".to_string()))?;

        // Step 4: Get Minecraft token
        let response = client
            .post("https://api.minecraftservices.com/authentication/login_with_xbox")
            .json(&serde_json::json!({
                "identityToken": format!("XBL3.0 x={};{}", userhash, xsts_token)
            }))
            .send()
            .await?;
        let (_, mc_token_resp): (_, MinecraftTokenResponse) =
            read_auth_json(response, "Minecraft authentication", true).await?;

        // Step 5: Fetch Minecraft profile
        let profile_resp = client
            .get("https://api.minecraftservices.com/minecraft/profile")
            .bearer_auth(&mc_token_resp.access_token)
            .send()
            .await?;

        if profile_resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(LauncherError::Auth(
                "У этой учетной записи Microsoft нет купленной лицензии Minecraft Java Edition."
                    .to_string(),
            ));
        }
        if !profile_resp.status().is_success() {
            return Err(LauncherError::Auth(format!(
                "Не удалось получить профиль Minecraft (HTTP {}).",
                profile_resp.status()
            )));
        }

        let (_, profile): (_, McProfileResponse) =
            read_auth_json(profile_resp, "Minecraft profile", true).await?;

        let skin_url = profile.skins.first().map(|skin| {
            skin.url.replacen(
                "http://textures.minecraft.net/",
                "https://textures.minecraft.net/",
                1,
            )
        });
        let skin_model = profile.skins.first().map(|skin| {
            if skin.variant.eq_ignore_ascii_case("slim") {
                "slim"
            } else {
                "classic"
            }
        });

        let now = chrono::Utc::now().timestamp();
        let expires_at = now + mc_token_resp.expires_in.unwrap_or(86400);

        let mut account = serde_json::json!({
            "type": "microsoft",
            "uuid": profile.id,
            "username": profile.name,
            "skin_source": "microsoft",
            "access_token": mc_token_resp.access_token,
            "refresh_token": refresh_token,
            "expires_at": expires_at,
        });
        if let Some(url) = skin_url {
            account["skin_url"] = serde_json::json!(url);
        }
        if let Some(model) = skin_model {
            account["skin_model"] = serde_json::json!(model);
        }
        Ok(account)
    }

    /// Refresh Minecraft session using a Microsoft OAuth2 refresh_token.
    pub async fn refresh_session(refresh_token: &str) -> Result<serde_json::Value, LauncherError> {
        if refresh_token.is_empty() || refresh_token.len() > 8192 {
            return Err(LauncherError::Auth(
                "Invalid Microsoft refresh token".to_string(),
            ));
        }
        let client = auth_client()?;
        let response = client
            .post("https://login.live.com/oauth20_token.srf")
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("scope", SCOPE),
            ])
            .send()
            .await?;
        let (status, token_resp): (_, MsTokenResponse) =
            read_auth_json(response, "Microsoft token refresh", false).await?;

        if let Some(err) = &token_resp.error {
            return Err(LauncherError::Auth(format!(
                "Token refresh error: {}: {}",
                err,
                token_resp.error_description.unwrap_or_default()
            )));
        }
        if !status.is_success() {
            return Err(LauncherError::Auth(format!(
                "Microsoft token refresh failed with HTTP {}",
                status
            )));
        }

        let ms_token = token_resp
            .access_token
            .ok_or_else(|| LauncherError::Auth("No access token from refresh".to_string()))?;

        let new_refresh = token_resp
            .refresh_token
            .or_else(|| Some(refresh_token.to_string()));

        Self::exchange_ms_token_for_minecraft_profile(&client, &ms_token, new_refresh).await
    }
}
