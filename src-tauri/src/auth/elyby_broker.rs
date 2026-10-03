use crate::error::LauncherError;
use futures::StreamExt;
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const DEFAULT_SERVICE: &str = "https://auth.chillpaiper.ru";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
struct StartedSession {
    authorization_url: String,
    session_id: String,
    poll_token: String,
    expires_in: u64,
}

fn service_url() -> Result<Url, LauncherError> {
    let configured = option_env!("CHILL_AUTH_SERVICE_URL").unwrap_or(DEFAULT_SERVICE);
    let url = Url::parse(configured).map_err(|_| {
        LauncherError::Auth("Неверный адрес сервиса авторизации ChillLauncher".to_string())
    })?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(LauncherError::Auth(
            "Сервис авторизации должен иметь HTTPS-адрес без пути и параметров".to_string(),
        ));
    }
    Ok(url)
}

fn client() -> Result<Client, LauncherError> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

async fn response_json(response: reqwest::Response) -> Result<Value, LauncherError> {
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err(LauncherError::Auth(
            "Ответ сервиса авторизации слишком большой".to_string(),
        ));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(LauncherError::Auth(
                "Ответ сервиса авторизации слишком большой".to_string(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

fn service_error(value: &Value) -> String {
    value["error"]
        .as_str()
        .filter(|message| message.len() <= 256)
        .unwrap_or("Сервис авторизации временно недоступен")
        .to_string()
}

fn validate_start(start: &StartedSession) -> Result<Url, LauncherError> {
    let browser_url = Url::parse(&start.authorization_url)
        .map_err(|_| LauncherError::Auth("Сервис вернул неверную ссылку Ely.by".to_string()))?;
    if browser_url.scheme() != "https"
        || browser_url.host_str() != Some("account.ely.by")
        || browser_url.port().is_some()
        || browser_url.path() != "/oauth2/v1"
        || browser_url.username() != ""
        || browser_url.password().is_some()
        || browser_url.fragment().is_some()
        || !browser_url.query_pairs().any(|(key, _)| key == "state")
        || !(20..=100).contains(&start.session_id.len())
        || !(20..=100).contains(&start.poll_token.len())
        || !start
            .session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !start
            .poll_token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !(1..=600).contains(&start.expires_in)
    {
        return Err(LauncherError::Auth(
            "Сервис вернул некорректную сессию Ely.by".to_string(),
        ));
    }
    Ok(browser_url)
}

pub async fn login_in_browser() -> Result<Value, LauncherError> {
    let base = service_url()?;
    let client = client()?;
    let start_url = base.join("/v1/elyby/start").expect("fixed service path");
    let response = client.post(start_url).send().await?;
    let status = response.status();
    let body = response_json(response).await?;
    if !status.is_success() {
        return Err(LauncherError::Auth(service_error(&body)));
    }
    let start: StartedSession = serde_json::from_value(body)?;
    let browser_url = validate_start(&start)?;
    open::that(browser_url.as_str())
        .map_err(|error| LauncherError::Auth(format!("Не удалось открыть браузер: {error}")))?;

    let deadline = Instant::now() + Duration::from_secs(start.expires_in.min(300));
    let status_url = base
        .join(&format!("/v1/elyby/status/{}", start.session_id))
        .expect("validated session id");
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let response = client
            .get(status_url.clone())
            .bearer_auth(&start.poll_token)
            .send()
            .await?;
        let status = response.status();
        let body = response_json(response).await?;
        if status == reqwest::StatusCode::ACCEPTED {
            continue;
        }
        if !status.is_success() {
            return Err(LauncherError::Auth(service_error(&body)));
        }
        if body["status"] == "complete" {
            let account = body.get("account").cloned().ok_or_else(|| {
                LauncherError::Auth("Сервис не вернул аккаунт Ely.by".to_string())
            })?;
            if account["type"] != "elyby" {
                return Err(LauncherError::Auth(
                    "Сервис вернул неверный тип аккаунта".to_string(),
                ));
            }
            return Ok(account);
        }
        return Err(LauncherError::Auth(
            "Неизвестный ответ сервиса авторизации".to_string(),
        ));
    }
    Err(LauncherError::Auth(
        "Время ожидания входа Ely.by истекло".to_string(),
    ))
}

pub async fn refresh_session(refresh_token: &str) -> Result<Value, LauncherError> {
    if refresh_token.is_empty() || refresh_token.len() > 16 * 1024 {
        return Err(LauncherError::Auth(
            "Некорректный токен обновления Ely.by".to_string(),
        ));
    }
    let response = client()?
        .post(
            service_url()?
                .join("/v1/elyby/refresh")
                .expect("fixed service path"),
        )
        .json(&json!({ "refresh_token": refresh_token }))
        .send()
        .await?;
    let status = response.status();
    let body = response_json(response).await?;
    if !status.is_success() {
        return Err(LauncherError::Auth(service_error(&body)));
    }
    body.get("account")
        .filter(|account| account["type"] == "elyby")
        .cloned()
        .ok_or_else(|| LauncherError::Auth("Сервис не вернул аккаунт Ely.by".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_official_elyby_authorization_link() {
        let session = StartedSession {
            authorization_url: "https://account.ely.by/oauth2/v1?state=123".to_string(),
            session_id: "a".repeat(40),
            poll_token: "b".repeat(40),
            expires_in: 300,
        };
        assert!(validate_start(&session).is_ok());
        let forged = StartedSession {
            authorization_url: "https://account.ely.by.evil.example/oauth2/v1?state=123"
                .to_string(),
            ..session
        };
        assert!(validate_start(&forged).is_err());
    }
}
