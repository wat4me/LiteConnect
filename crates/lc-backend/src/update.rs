//! Update check against the latest GitHub release. The app only notifies and opens
//! the release page; it does not download or replace its own executable.
use crate::{GpuiBackend, UiEvent};
use serde_json::Value;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/wat4me/LiteConnect/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/wat4me/LiteConnect/releases";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Version without the leading `v`, e.g. `1.2.0`.
    pub version: String,
    pub url: String,
}

/// Parses `v1.2.3` / `1.2.3`. Pre-release and build suffixes are ignored for ordering.
pub fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let core = raw.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

/// Reads the GitHub "latest release" payload; drafts and pre-releases are ignored.
pub fn update_from_release(release: &Value, current: &str) -> Option<UpdateInfo> {
    if release.get("draft").and_then(Value::as_bool) == Some(true)
        || release.get("prerelease").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let tag = release.get("tag_name").and_then(Value::as_str)?;
    if !is_newer(tag, current) {
        return None;
    }
    Some(UpdateInfo {
        version: tag.trim().trim_start_matches('v').to_owned(),
        url: release
            .get("html_url")
            .and_then(Value::as_str)
            .unwrap_or(RELEASES_PAGE)
            .to_owned(),
    })
}

impl GpuiBackend {
    /// Checks for a newer release and reports `UiEvent::UpdateChecked`.
    /// `manual` is passed through so the UI only reports "up to date" or errors when asked.
    pub fn check_for_update(&self, manual: bool) {
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = fetch_latest().await;
            let _ = tx.try_send(UiEvent::UpdateChecked { result, manual });
        });
    }
}

async fn fetch_latest() -> Result<Option<UpdateInfo>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(format!("LiteConnect/{CURRENT_VERSION}"))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub 返回 {}", resp.status()));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(update_from_release(&body, CURRENT_VERSION))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("1.1.0", "1.0.22"));
        assert!(!is_newer("v1.0.22", "1.1.0"));
        assert!(!is_newer("1.1.0", "1.1.0"));
        assert!(!is_newer("garbage", "1.0.0"));
        assert_eq!(parse_version("v2.3.4-beta.1"), Some((2, 3, 4)));
        assert_eq!(parse_version("2"), Some((2, 0, 0)));
    }

    #[test]
    fn reads_release_payload_and_skips_prereleases() {
        let release = json!({ "tag_name": "v9.0.0", "html_url": "https://x/r/v9", "draft": false, "prerelease": false });
        assert_eq!(
            update_from_release(&release, "1.1.0"),
            Some(UpdateInfo {
                version: "9.0.0".into(),
                url: "https://x/r/v9".into()
            })
        );
        let pre = json!({ "tag_name": "v9.0.0", "prerelease": true });
        assert_eq!(update_from_release(&pre, "1.1.0"), None);
        let old = json!({ "tag_name": "v1.0.22" });
        assert_eq!(update_from_release(&old, "1.1.0"), None);
    }
}
