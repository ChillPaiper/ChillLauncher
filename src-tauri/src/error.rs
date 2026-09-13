use thiserror::Error;

#[derive(Debug, Error)]
pub enum LauncherError {
    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Auth error: {0}")]
    Auth(String),

    #[error("Version error: {0}")]
    #[allow(dead_code)]
    Version(String),

    #[error("Java not found: {0}")]
    JavaNotFound(String),

    #[error("Download error: {0}")]
    Download(String),

    #[error("Launch error: {0}")]
    Launch(String),

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("{0}")]
    Other(String),
}

impl From<anyhow::Error> for LauncherError {
    fn from(e: anyhow::Error) -> Self {
        LauncherError::Other(e.to_string())
    }
}
