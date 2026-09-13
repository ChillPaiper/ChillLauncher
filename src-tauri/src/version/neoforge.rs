/// NeoForge mod loader version fetching.
/// API: https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge

use crate::error::LauncherError;

const NEOFORGE_API: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";

pub const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";

/// Fetch NeoForge versions compatible with the given Minecraft version.
///
/// NeoForge versioning (old scheme): MC "1.21.1" → NeoForge prefix "21.1."
///                                   MC "1.20.4" → prefix "20.4."
/// NeoForge versioning (new scheme): MC "26.2"   → NeoForge prefix "26.2."
///                                   MC "26.1"   → prefix "26.1."
pub async fn fetch_neoforge_versions(mc_version: &str) -> Result<serde_json::Value, LauncherError> {
    // Determine NeoForge version prefix from MC version.
    //
    // Old naming (pre-1.21): MC "1.21.1" → strip "1." → prefix "21.1."
    // New naming (MC 1.22+):  MC "26.2"  → no "1." prefix → use as-is → prefix "26.2."
    let prefix = if let Some(stripped) = mc_version.strip_prefix("1.") {
        // Old scheme: "1.21.1" → "21.1."
        format!("{}.", stripped)
    } else {
        // New scheme: "26.2" → "26.2."
        format!("{}.", mc_version)
    };

    let client = reqwest::Client::new();
    let resp: serde_json::Value = client
        .get(NEOFORGE_API)
        .send()
        .await?
        .json()
        .await?;

    let mut versions: Vec<String> = resp["versions"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .filter(|s| s.starts_with(&prefix))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    // Reverse so the newest version is first
    versions.reverse();

    Ok(serde_json::json!(versions))
}

/// Returns the installer JAR URL for a given NeoForge version string.
pub fn installer_url(neoforge_version: &str) -> String {
    format!(
        "{}/net/neoforged/neoforge/{}/neoforge-{}-installer.jar",
        NEOFORGE_MAVEN, neoforge_version, neoforge_version
    )
}
