use crate::error::LauncherError;
/// Ely.by Authentication using Yggdrasil API.
///
/// Ely.by provides a Yggdrasil-compatible authentication API which is much
/// more reliable for custom launchers than OAuth2 device code flow.
///
/// API Endpoint: https://authserver.ely.by/auth/authenticate
use serde::{Deserialize, Serialize};

pub const ELYBY_AUTHLIB_HOST: &str = "https://account.ely.by/api/authlib-injector/";

#[derive(Debug, Serialize)]
struct YggdrasilAgent {
    name: String,
    version: u32,
}

#[derive(Debug, Serialize)]
struct YggdrasilAuthRequest<'a> {
    agent: YggdrasilAgent,
    username: &'a str,
    password: &'a str,
}

#[derive(Debug, Deserialize)]
struct YggdrasilProfile {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct YggdrasilAuthResponse {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "selectedProfile")]
    selected_profile: Option<YggdrasilProfile>,
}

#[derive(Debug, Deserialize)]
struct YggdrasilError {
    error: String,
    #[serde(rename = "errorMessage")]
    error_message: Option<String>,
}

pub struct ElybyAuth;

impl ElybyAuth {
    pub async fn login(username: &str, password: &str) -> Result<serde_json::Value, LauncherError> {
        if username.is_empty()
            || username.len() > 254
            || username.chars().any(char::is_control)
            || password.is_empty()
            || password.len() > 1024
        {
            return Err(LauncherError::Auth(
                "Invalid Ely.by credentials".to_string(),
            ));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;

        let req_body = YggdrasilAuthRequest {
            agent: YggdrasilAgent {
                name: "Minecraft".to_string(),
                version: 1,
            },
            username,
            password,
        };

        let resp = client
            .post("https://authserver.ely.by/auth/authenticate")
            .json(&req_body)
            .send()
            .await?;
        let status = resp.status();
        if resp
            .content_length()
            .is_some_and(|length| length > 1024 * 1024)
        {
            return Err(LauncherError::Auth(
                "Ely.by response is too large".to_string(),
            ));
        }
        let mut resp = resp;
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            if chunk.len() > 1024 * 1024 - body.len() {
                return Err(LauncherError::Auth("Ely.by response is too large".into()));
            }
            body.extend_from_slice(&chunk);
        }

        if !status.is_success() {
            if let Ok(err_body) = serde_json::from_slice::<YggdrasilError>(&body) {
                let msg = err_body.error_message.unwrap_or(err_body.error);
                return Err(LauncherError::Auth(msg));
            }
            return Err(LauncherError::Auth("Неверный логин или пароль".to_string()));
        }

        let auth_data = serde_json::from_slice::<YggdrasilAuthResponse>(&body)?;
        if auth_data.access_token.is_empty() || auth_data.access_token.len() > 8192 {
            return Err(LauncherError::Auth(
                "Ely.by returned an invalid access token".to_string(),
            ));
        }
        let profile = auth_data.selected_profile.ok_or_else(|| {
            LauncherError::Auth("На аккаунте нет профиля Minecraft (нужно создать)".to_string())
        })?;
        let skin_url = format!("https://skinsystem.ely.by/skins/{}.png", profile.name);

        Ok(serde_json::json!({
            "type": "elyby",
            "uuid": profile.id,
            "username": profile.name,
            "skin_url": skin_url,
            "skin_source": "elyby",
            "access_token": auth_data.access_token,
            "refresh_token": null,
            "authlib_injector_host": ELYBY_AUTHLIB_HOST,
        }))
    }

    /// Validates an existing access token with Ely.by's Yggdrasil server.
    /// Returns false if the server explicitly rejects the token (e.g. 403 Forbidden).
    /// Returns true only when the authentication service confirms the token.
    pub async fn validate_token(access_token: &str) -> bool {
        if access_token.is_empty()
            || access_token.len() > 8192
            || access_token == "0"
            || access_token == "***"
        {
            return false;
        }

        let Ok(client) = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        else {
            return false;
        };

        let req_body = serde_json::json!({
            "accessToken": access_token
        });

        match client
            .post("https://authserver.ely.by/auth/validate")
            .json(&req_body)
            .send()
            .await
        {
            Ok(resp) => {
                resp.status().is_success() || resp.status() == reqwest::StatusCode::NO_CONTENT
            }
            Err(_) => false,
        }
    }
}
