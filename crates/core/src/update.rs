//! Newer versions of mDesk, which are on GitHub. The apps fetch what it says, and install what this finds.

use serde::{Deserialize, Serialize};

/// Nothing from anywhere else gets installed.
const OURS: &str = "https://github.com/aashishrajdev/mDesk/releases/";

#[derive(Serialize, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    /// The file for this device. For an iPhone or iPad, the page about it: Apple lets no app install itself.
    pub url: String,
    /// What the file has to add up to, in hex.
    pub sha256: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// Reads GitHub's answer about the latest release. None when `ours` is the newest version. `ending` is how the
/// name of the file for this device ends, and empty where there is none.
pub fn newer(answer: &str, ours: &str, ending: &str) -> Result<Option<Update>, String> {
    let Ok(release) = serde_json::from_str::<Release>(answer) else {
        // Before the first one.
        let none = answer.contains("\"Not Found\"");
        return if none { Ok(None) } else { Err("GitHub can't say right now. Try again later.".into()) };
    };
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if parts(&version).ok_or("GitHub names a version that mDesk can't read.")? <= parts(ours).unwrap_or_default() {
        return Ok(None);
    }
    let (url, sha256) = if ending.is_empty() {
        (release.html_url, String::new())
    } else {
        let file = release.assets.into_iter().find(|a| a.name.ends_with(ending));
        let file = file.ok_or(format!("mDesk {version} is out, but not for this device yet."))?;
        let digest = file.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_owned();
        (file.browser_download_url, digest)
    };
    if !url.starts_with(OURS) || (!ending.is_empty() && sha256.len() != 64) {
        return Err(format!("mDesk {version} is out, but its file can't be checked."));
    }
    Ok(Some(Update { version, url, sha256 }))
}

fn parts(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, url: &str, digest: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","html_url":"{OURS}tag/{tag}","draft":false,"assets":[
                {{"name":"mDesk_x64-setup.exe","browser_download_url":"{url}a","digest":null,"size":1}},
                {{"name":"mDesk.apk","browser_download_url":"{url}b","digest":"sha256:{digest}","size":1}}]}}"#
        )
    }

    #[test]
    fn finds_the_file_of_a_newer_version() {
        let sum = "ab".repeat(32);
        let found = newer(&answer("v0.10.0", OURS, &sum), "0.9.1", ".apk").unwrap().unwrap();
        assert_eq!(found, Update { version: "0.10.0".into(), url: format!("{OURS}b"), sha256: sum.clone() });
        assert_eq!(newer(&answer("v0.10.0", OURS, &sum), "0.9.1", "").unwrap().unwrap().url, format!("{OURS}tag/v0.10.0"));
        for ours in ["0.10.0", "0.11.0", "1.0.0"] {
            assert_eq!(newer(&answer("v0.10.0", OURS, &sum), ours, ".apk"), Ok(None));
        }
        assert_eq!(newer(r#"{"message":"Not Found","status":"404"}"#, "0.1.0", ".apk"), Ok(None), "no release yet");
    }

    #[test]
    fn refuses_what_it_cannot_check() {
        let sum = "ab".repeat(32);
        for (answer, ending) in [
            (answer("v9.0.0", "https://example.com/", &sum), ".apk"),
            (answer("v9.0.0", OURS, "ab"), ".apk"),
            (answer("v9.0.0", OURS, &sum), "setup.exe"), // has no sum
            (answer("v9.0.0", OURS, &sum), ".dmg"),
            (answer("nightly", OURS, &sum), ".apk"),
            (r#"{"message":"API rate limit exceeded"}"#.into(), ".apk"),
        ] {
            assert!(newer(&answer, "0.1.0", ending).is_err(), "{answer}");
        }
    }
}
