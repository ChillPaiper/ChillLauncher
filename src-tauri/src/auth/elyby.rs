/// Ely.by Authentication using Yggdrasil API.
///
/// Ely.by provides a Yggdrasil-compatible authentication API which is much
/// more reliable for custom launchers than OAuth2 device code flow.
///
/// API Endpoint: https://authserver.ely.by/auth/authenticate

use serde::{Deserialize, Serialize};
use crate::error::LauncherError;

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
        let client = reqwest::Client::new();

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

        if !resp.status().is_success() {
            if let Ok(err_body) = resp.json::<YggdrasilError>().await {
                let msg = err_body.error_message.unwrap_or(err_body.error);
                return Err(LauncherError::Auth(msg));
            }
            return Err(LauncherError::Auth("Неверный логин или пароль".to_string()));
        }

        let auth_data = resp.json::<YggdrasilAuthResponse>().await?;
        let profile = auth_data.selected_profile.ok_or_else(|| {
            LauncherError::Auth("На аккаунте нет профиля Minecraft (нужно создать)".to_string())
        })?;

        Ok(serde_json::json!({
            "type": "elyby",
            "uuid": profile.id,
            "username": profile.name,
            "access_token": auth_data.access_token,
            "refresh_token": null,
            "authlib_injector_host": ELYBY_AUTHLIB_HOST,
        }))
    }

    /// Validates an existing access token with Ely.by's Yggdrasil server.
    /// Returns false if the server explicitly rejects the token (e.g. 403 Forbidden).
    /// Returns true if valid (204 No Content) or if network is unreachable (offline grace).
    pub async fn validate_token(access_token: &str) -> bool {
        if access_token.is_empty() || access_token == "0" || access_token == "***" {
            return false;
        }

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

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
            Err(_) => true,
        }
    }
}

