//! Local configuration/secret helpers: API key resolution, secure storage, and redaction.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const ENV_API_KEY: &str = "OPENAI_API_KEY";
pub const ENV_BASE_URL: &str = "OPENAI_BASE_URL";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredSecrets {
    #[serde(default)]
    openai_api_key: Option<String>,
    #[serde(default)]
    mcp_authorizations: BTreeMap<String, String>,
}

impl StoredSecrets {
    fn is_empty(&self) -> bool {
        self.openai_api_key.is_none() && self.mcp_authorizations.is_empty()
    }
}

fn read_secrets(data_dir: &Path) -> StoredSecrets {
    fs::read_to_string(secrets_path(data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str::<StoredSecrets>(&raw).ok())
        .unwrap_or_default()
}

fn write_secrets(data_dir: &Path, secrets: &StoredSecrets) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let path = secrets_path(data_dir);
    if secrets.is_empty() {
        match fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        }
    }
    let json =
        serde_json::to_vec_pretty(secrets).map_err(|err| std::io::Error::other(err.to_string()))?;
    let tmp = data_dir.join(format!(".secrets.json.tmp-{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&json)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn env_api_key() -> Option<String> {
    std::env::var(ENV_API_KEY)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn env_base_url() -> Option<String> {
    std::env::var(ENV_BASE_URL)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
}

pub fn secrets_path(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets.json")
}

pub fn load_stored_key(data_dir: &Path) -> Option<String> {
    read_secrets(data_dir)
        .openai_api_key
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

/// Save (or clear) the locally stored API key with 0600 permissions.
pub fn save_stored_key(data_dir: &Path, key: Option<&str>) -> std::io::Result<()> {
    let key = match key {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "API key cannot be empty",
                ));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };
    let mut secrets = read_secrets(data_dir);
    secrets.openai_api_key = key;
    write_secrets(data_dir, &secrets)
}

/// Load locally stored MCP authorization headers keyed by server id.
pub fn load_mcp_authorizations(data_dir: &Path) -> BTreeMap<String, String> {
    read_secrets(data_dir).mcp_authorizations
}

/// Save or clear an MCP authorization header for one server id (stored with 0600).
pub fn save_mcp_authorization(
    data_dir: &Path,
    server_id: &str,
    authorization: Option<&str>,
) -> std::io::Result<()> {
    if server_id.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "MCP server id cannot be empty",
        ));
    }
    let mut secrets = read_secrets(data_dir);
    match authorization
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => {
            secrets
                .mcp_authorizations
                .insert(server_id.to_string(), value.to_string());
        }
        None => {
            secrets.mcp_authorizations.remove(server_id);
        }
    }
    write_secrets(data_dir, &secrets)
}

/// Resolve the API key: environment variable wins over the local secrets file.
pub fn resolve_api_key(data_dir: &Path) -> Option<String> {
    env_api_key().or_else(|| load_stored_key(data_dir))
}

pub fn api_key_source(data_dir: &Path) -> &'static str {
    if env_api_key().is_some() {
        "environment (OPENAI_API_KEY)"
    } else if load_stored_key(data_dir).is_some() {
        "saved locally"
    } else {
        "not configured"
    }
}

/// Normalize and validate a base URL; non-HTTPS is allowed only for loopback test servers.
pub fn normalize_base_url(input: &str) -> Result<String, String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Base URL cannot be empty".into());
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("Base URL cannot contain whitespace or control characters".into());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|err| format!("Base URL is not a valid URL: {err}"))?;
    let Some(host) = parsed.host_str() else {
        return Err("Base URL is missing a host".into());
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Base URL must not include credentials".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Base URL must not include a query or fragment".into());
    }
    match parsed.scheme() {
        "https" => {}
        "http" => {
            if host != "127.0.0.1" && host != "localhost" && host != "::1" && host != "[::1]" {
                return Err(
                    "Base URL must use HTTPS (HTTP is only allowed for localhost tests)".into(),
                );
            }
        }
        _ => {
            return Err(
                "Base URL must start with https:// (or http:// for localhost tests)".into(),
            );
        }
    }
    Ok(trimmed.to_string())
}

/// Redact the configured secret and generic `sk-...` / Bearer tokens from text.
pub fn redact_secrets(input: &str, secret: Option<&str>) -> String {
    let mut text = input.to_string();
    if let Some(secret) = secret
        && secret.len() >= 6
    {
        text = text.replace(secret, "[REDACTED]");
    }
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let rest = &text[index..];
        if rest.starts_with("sk-") {
            let len = rest
                .char_indices()
                .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            if len >= 12 {
                out.push_str("[REDACTED]");
                index += len;
                continue;
            }
        }
        if rest.len() >= 7 && rest.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
            let token_len = rest[7..]
                .char_indices()
                .take_while(|(_, c)| !c.is_whitespace() && *c != '"' && *c != '\'')
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            if token_len >= 12 {
                out.push_str("Bearer [REDACTED]");
                index += 7 + token_len;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or('\0');
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Redact several known secrets (API key, MCP tokens) plus generic `sk-…`/Bearer patterns.
pub fn redact_secrets_many(input: &str, secrets: &[String]) -> String {
    let mut text = input.to_string();
    for secret in secrets {
        if secret.len() >= 6 {
            text = text.replace(secret, "[REDACTED]");
        }
    }
    redact_secrets(&text, None)
}

/// Mask an API key for display.
pub fn mask_key(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len());
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••••••{}", tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_rules() {
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert!(normalize_base_url("http://127.0.0.1:8080/v1").is_ok());
        assert!(normalize_base_url("http://[::1]:8080/v1").is_ok());
        assert!(normalize_base_url("http://example.com/v1").is_err());
        assert!(normalize_base_url("http://localhost:80@evil.example/v1").is_err());
        assert!(normalize_base_url("http://127.0.0.1.evil.example/v1").is_err());
        assert!(normalize_base_url("https://user:pass@api.openai.com/v1").is_err());
        assert!(normalize_base_url("https://api.openai.com/v1?x=1").is_err());
        assert!(normalize_base_url("https://api.openai.com/v1#frag").is_err());
        assert!(normalize_base_url("https://api.openai.com/v1 bad").is_err());
        assert!(normalize_base_url("ftp://x").is_err());
        assert!(normalize_base_url("").is_err());
    }

    #[test]
    fn redaction_masks_key_and_tokens() {
        let secret = "my-secret-test-key-123456";
        let text = format!("Authorization: Bearer {secret} failed; other sk-abcdefghijklmnop");
        let redacted = redact_secrets(&text, Some(secret));
        assert!(!redacted.contains(secret));
        assert!(!redacted.contains("sk-abcdefghijklmnop"));
        assert!(redacted.contains("[REDACTED]"));
        assert_eq!(mask_key("sk-1234567890"), "••••••••7890");
        for sample in [
            "éééé",
            "Error: 日本語",
            "こんにちは",
            "Bearernonascii-日本語-é",
        ] {
            let output = redact_secrets(sample, Some("secret-value"));
            assert!(!output.is_empty());
        }
        let many = redact_secrets_many(
            "failed with Basic dXNlcjpwYXNz and sk-abcdefghijklmnop",
            &["Basic dXNlcjpwYXNz".to_string()],
        );
        assert!(!many.contains("dXNlcjpwYXNz"));
        assert!(!many.contains("sk-abcdefghijklmnop"));
        assert!(many.contains("[REDACTED]"));
    }

    #[test]
    fn stored_key_is_private_and_clearable() {
        let dir = tempfile::tempdir().unwrap();
        let path = secrets_path(dir.path());
        assert!(load_stored_key(dir.path()).is_none());
        save_stored_key(dir.path(), Some("sk-test-stored-key-123456")).unwrap();
        assert_eq!(
            load_stored_key(dir.path()).as_deref(),
            Some("sk-test-stored-key-123456")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        save_stored_key(dir.path(), None).unwrap();
        assert!(!path.exists());
        assert!(load_stored_key(dir.path()).is_none());
        // Clearing again is idempotent.
        save_stored_key(dir.path(), None).unwrap();
    }

    #[test]
    fn mcp_authorizations_are_kept_with_the_stored_key() {
        let dir = tempfile::tempdir().unwrap();
        save_stored_key(dir.path(), Some("sk-test-key-keep-123456")).unwrap();
        save_mcp_authorization(dir.path(), "server-1", Some("Bearer token-1")).unwrap();
        save_mcp_authorization(dir.path(), "server-2", Some("Bearer token-2")).unwrap();
        let map = load_mcp_authorizations(dir.path());
        assert_eq!(
            map.get("server-1").map(String::as_str),
            Some("Bearer token-1")
        );
        assert_eq!(
            map.get("server-2").map(String::as_str),
            Some("Bearer token-2")
        );
        assert_eq!(
            load_stored_key(dir.path()).as_deref(),
            Some("sk-test-key-keep-123456")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(secrets_path(dir.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Clearing the API key keeps MCP tokens in the protected file.
        save_stored_key(dir.path(), None).unwrap();
        assert!(load_stored_key(dir.path()).is_none());
        assert!(secrets_path(dir.path()).exists());
        assert_eq!(load_mcp_authorizations(dir.path()).len(), 2);
        // Clearing tokens removes entries and finally the file.
        save_mcp_authorization(dir.path(), "server-1", None).unwrap();
        assert_eq!(load_mcp_authorizations(dir.path()).len(), 1);
        save_mcp_authorization(dir.path(), "server-2", None).unwrap();
        assert!(!secrets_path(dir.path()).exists());
        assert!(save_mcp_authorization(dir.path(), "", Some("x")).is_err());
    }

    #[test]
    fn stored_key_rejects_empty_and_resolution_prefers_env() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save_stored_key(dir.path(), Some("   ")).is_err());
        save_stored_key(dir.path(), Some("sk-test-file-key-123456")).unwrap();
        if let Some(env_key) = env_api_key() {
            assert_eq!(
                resolve_api_key(dir.path()).as_deref(),
                Some(env_key.as_str())
            );
        } else {
            assert_eq!(
                resolve_api_key(dir.path()).as_deref(),
                Some("sk-test-file-key-123456")
            );
        }
    }
}
