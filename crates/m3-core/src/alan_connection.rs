//! Canonical Alan Connection Store management for Project M3 (ADR-0069).
//!
//! Reads, writes, and probes connection profiles directly in Alan's canonical
//! System Store (`services/connections/connections.toml`) and Host Store
//! (`credentials/secrets.toml` & `auth.json`) using lightweight `toml`/`serde`
//! + `reqwest`, with zero dependencies on heavy Alan runtime crates.
//!
//! Interactive OAuth/ADC browser logins delegate to the discovered `alan` CLI.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::alan_client::{bundled_alan_path_for_executable, discover_alan_binary};
use crate::store;

const CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// All Alan first-party connection providers directly configurable through M3 Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlanConnectionProvider {
    #[default]
    OpenRouter,
    OpenAiResponses,
    Chatgpt,
    #[serde(alias = "google_gemini_generate_content")]
    GoogleVertex,
    Magpie,
}

impl AlanConnectionProvider {
    /// Ordered list of all first-party Alan providers supported in M3 Settings.
    pub const ALL: [Self; 5] = [
        Self::OpenRouter,
        Self::OpenAiResponses,
        Self::Chatgpt,
        Self::GoogleVertex,
        Self::Magpie,
    ];

    /// Canonical provider identifier stored in Alan's `connections.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter",
            Self::OpenAiResponses => "openai_responses",
            Self::Chatgpt => "chatgpt",
            Self::GoogleVertex => "google_gemini_generate_content",
            Self::Magpie => "magpie",
        }
    }

    /// Human-readable provider label for UI controls.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::OpenRouter => "OpenRouter",
            Self::OpenAiResponses => "OpenAI",
            Self::Chatgpt => "ChatGPT",
            Self::GoogleVertex => "Vertex AI",
            Self::Magpie => "Magpie",
        }
    }

    /// Suggested default profile ID for this provider.
    pub const fn default_profile_id(self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter-main",
            Self::OpenAiResponses => "openai-main",
            Self::Chatgpt => "chatgpt-main",
            Self::GoogleVertex => "vertex-main",
            Self::Magpie => "magpie-main",
        }
    }

    /// Whether this provider supports interactive browser OAuth/ADC login in Settings.
    pub const fn supports_browser_login(self) -> bool {
        matches!(self, Self::Chatgpt | Self::OpenRouter | Self::GoogleVertex)
    }

    /// Whether a secret API key is strictly mandatory when creating a profile.
    pub const fn requires_api_key(self) -> bool {
        matches!(self, Self::OpenRouter | Self::OpenAiResponses)
    }

    /// Whether this provider accepts a `base_url` setting in Alan's Connection schema.
    pub const fn uses_base_url(self) -> bool {
        !matches!(self, Self::GoogleVertex)
    }

    /// Canonical default region/location (`"global"` for Vertex AI, empty otherwise).
    pub const fn default_location(self) -> &'static str {
        if matches!(self, Self::GoogleVertex) {
            "global"
        } else {
            ""
        }
    }

    /// Canonical default model slug.
    pub const fn default_model(self) -> &'static str {
        match self {
            Self::OpenRouter => "moonshotai/kimi-k2.6",
            Self::OpenAiResponses => "gpt-5.4",
            Self::Chatgpt => "gpt-5.3-codex",
            Self::GoogleVertex => "gemini-2.5-flash",
            Self::Magpie => "default",
        }
    }

    /// Canonical default API base URL (`""` when unused).
    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::OpenAiResponses => "https://api.openai.com/v1",
            Self::Chatgpt => "https://chatgpt.com/backend-api/codex",
            Self::Magpie => "http://127.0.0.1:3425/v1",
            Self::GoogleVertex => "",
        }
    }

    /// Parse a provider identifier string or alias.
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "openrouter" => Ok(Self::OpenRouter),
            "openai_responses" | "openai" => Ok(Self::OpenAiResponses),
            "chatgpt" | "codex" => Ok(Self::Chatgpt),
            "google_gemini_generate_content" | "vertex" | "vertex_gemini" | "gemini" => {
                Ok(Self::GoogleVertex)
            }
            "magpie" => Ok(Self::Magpie),
            other => bail!("Unsupported Alan connection provider `{other}`"),
        }
    }
}

/// Non-secret summary of a single Alan connection profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlanConnectionProfileSummary {
    pub id: String,
    pub provider: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    pub has_secret: bool,
    pub masked_hint: Option<String>,
    pub is_default: bool,
}

/// Non-secret summary of all configured Alan connection profiles.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AlanConnectionStatus {
    pub default_profile: Option<String>,
    pub profiles: Vec<AlanConnectionProfileSummary>,
}

impl AlanConnectionStatus {
    /// Returns the currently selected default profile summary, if present.
    pub fn active_profile(&self) -> Option<&AlanConnectionProfileSummary> {
        let default_id = self.default_profile.as_deref()?;
        self.profiles.iter().find(|p| p.id == default_id)
    }
}

/// Request payload to create or update an Alan connection profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveAlanConnectionRequest {
    pub provider: AlanConnectionProvider,
    pub profile_id: String,
    pub model: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    pub set_as_default: bool,
}

/// Request payload to launch a browser OAuth/ADC login flow from M3 Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserLoginAlanConnectionRequest {
    pub provider: AlanConnectionProvider,
    pub profile_id: String,
    pub model: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    pub set_as_default: bool,
}

/// Result of a completed browser OAuth/ADC sign-in and profile persistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlanConnectionBrowserLoginResult {
    pub profile: AlanConnectionProfileSummary,
    pub message: String,
}

/// Outcome of validating and probing an Alan connection profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlanConnectionTestResult {
    pub profile_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub status_code: u16,
    pub latency_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ConnectionsToml {
    #[serde(default = "default_connections_version")]
    version: u32,
    #[serde(default)]
    default_profile: Option<String>,
    #[serde(default)]
    profiles: BTreeMap<String, ProfileToml>,
}

fn default_connections_version() -> u32 {
    1
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProfileToml {
    provider: String,
    #[serde(default)]
    credential_id: Option<String>,
    #[serde(default)]
    settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SecretsToml {
    #[serde(default)]
    secrets: BTreeMap<String, String>,
}

fn detect_alan_store_roots() -> Result<(PathBuf, PathBuf)> {
    let base = if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .context("HOME environment variable is not set")?;
        home.join("Library/Application Support/Alan")
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        PathBuf::from(xdg).join("alan")
    } else {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .context("HOME environment variable is not set")?;
        home.join(".local/share/alan")
    };
    Ok((base.join("System Store"), base.join("Host Store")))
}

fn connections_toml_path(system_root: &Path) -> PathBuf {
    system_root.join("services/connections/connections.toml")
}

fn secrets_toml_path(host_root: &Path) -> PathBuf {
    host_root.join("credentials/secrets.toml")
}

fn managed_auth_json_path(host_root: &Path) -> PathBuf {
    host_root.join("auth.json")
}

#[derive(Debug, Default, Deserialize)]
struct ManagedAuthAccount {
    #[serde(default)]
    email: Option<String>,
}

/// Subset of Alan's Host Store `auth.json` (both v2 `*_accounts` maps and legacy v1 slots).
#[derive(Debug, Default, Deserialize)]
struct ManagedAuthFile {
    #[serde(default)]
    chatgpt: Option<ManagedAuthAccount>,
    #[serde(default)]
    google: Option<ManagedAuthAccount>,
    #[serde(default)]
    chatgpt_accounts: BTreeMap<String, ManagedAuthAccount>,
    #[serde(default)]
    google_accounts: BTreeMap<String, ManagedAuthAccount>,
}

impl ManagedAuthFile {
    fn chatgpt_account(&self, credential_id: Option<&str>) -> Option<&ManagedAuthAccount> {
        if let Some(cid) = credential_id
            && let Some(acct) = self.chatgpt_accounts.get(cid)
        {
            return Some(acct);
        }
        self.chatgpt_accounts
            .get("chatgpt")
            .or_else(|| {
                if credential_id.is_none() {
                    self.chatgpt_accounts.values().next()
                } else {
                    None
                }
            })
            .or(self.chatgpt.as_ref())
    }

    fn google_account(&self, credential_id: Option<&str>) -> Option<&ManagedAuthAccount> {
        if let Some(cid) = credential_id
            && let Some(acct) = self.google_accounts.get(cid)
        {
            return Some(acct);
        }
        self.google_accounts
            .get("google")
            .or_else(|| {
                if credential_id.is_none() {
                    self.google_accounts.values().next()
                } else {
                    None
                }
            })
            .or(self.google.as_ref())
    }
}

fn load_managed_auth(host_root: &Path) -> ManagedAuthFile {
    let path = managed_auth_json_path(host_root);
    let Ok(raw) = fs::read_to_string(&path) else {
        return ManagedAuthFile::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn resolve_adc_credentials_path() -> Option<PathBuf> {
    const GCLOUD_ADC_FILE: &str = "application_default_credentials.json";
    if let Some(explicit) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS") {
        let path = PathBuf::from(explicit);
        if !path.as_os_str().is_empty() && path.is_file() {
            return Some(path);
        }
    }
    if let Some(cloudsdk_dir) = std::env::var_os("CLOUDSDK_CONFIG") {
        let path = PathBuf::from(cloudsdk_dir).join(GCLOUD_ADC_FILE);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(xdg).join("gcloud").join(GCLOUD_ADC_FILE);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(home)
            .join(".config/gcloud")
            .join(GCLOUD_ADC_FILE);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn resolve_profile_readiness(
    provider_raw: &str,
    credential_id: Option<&str>,
    profile_id: &str,
    project_id: Option<&str>,
    secrets: &SecretsToml,
    managed_auth: &ManagedAuthFile,
) -> (bool, Option<String>) {
    let secret_key = credential_id.unwrap_or(profile_id);
    let secret_hint = secrets
        .secrets
        .get(secret_key)
        .and_then(|s| mask_secret_hint(s));

    match AlanConnectionProvider::parse(provider_raw).ok() {
        Some(AlanConnectionProvider::Chatgpt) => {
            if let Some(acct) = managed_auth.chatgpt_account(credential_id) {
                let hint = acct
                    .email
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("OAuth")
                    .to_owned();
                (true, Some(hint))
            } else {
                (false, None)
            }
        }
        Some(AlanConnectionProvider::GoogleVertex) => {
            if let Some(hint) = secret_hint {
                return (true, Some(hint));
            }
            let managed_google = managed_auth.google_account(credential_id);
            let adc_ready = managed_google.is_some() || resolve_adc_credentials_path().is_some();
            let email = managed_google
                .and_then(|g| g.email.as_deref())
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let hint = match (email, project_id) {
                (Some(e), Some(pid)) => Some(format!("{e} · {pid}")),
                (Some(e), None) => Some(e.to_owned()),
                (None, Some(pid)) => Some(format!("ADC · {pid}")),
                (None, None) => Some("ADC".to_owned()),
            };
            (adc_ready && project_id.is_some(), hint)
        }
        Some(AlanConnectionProvider::Magpie) => {
            (true, secret_hint.or_else(|| Some("Local".to_owned())))
        }
        _ => (secret_hint.is_some(), secret_hint),
    }
}

fn sanitize_profile_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "Profile ID must not be empty");
    let valid = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    ensure!(
        valid && !trimmed.contains(".."),
        "Invalid profile ID `{trimmed}`"
    );
    Ok(trimmed.to_owned())
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn write_toml_atomic<T: Serialize>(path: &Path, value: &T, private_mode: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(value).context("serialize TOML")?;
    let tmp = store::atomic_temp_path(path);
    if let Err(err) = fs::write(&tmp, body) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    #[cfg(unix)]
    if private_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn load_connections(system_root: &Path) -> Result<ConnectionsToml> {
    let path = connections_toml_path(system_root);
    if !path.is_file() {
        return Ok(ConnectionsToml::default());
    }
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

fn load_secrets(host_root: &Path) -> Result<SecretsToml> {
    let path = secrets_toml_path(host_root);
    if !path.is_file() {
        return Ok(SecretsToml::default());
    }
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

/// Mask a secret into a short non-reversible hint for UI display.
///
/// Never returns the full secret; short values (<= 8 chars) collapse to `"••••"`.
pub fn mask_secret_hint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return Some("••••".to_owned());
    }
    if chars.len() <= 12 {
        let suffix: String = chars[chars.len() - 4..].iter().collect();
        return Some(format!("••••{suffix}"));
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    Some(format!("{prefix}••••{suffix}"))
}

/// Read non-secret connection status from Alan's canonical System & Host Stores.
pub fn list_alan_connection_status() -> Result<AlanConnectionStatus> {
    let (system, host) = detect_alan_store_roots()?;
    list_alan_connection_status_in(&system, &host)
}

/// Read non-secret connection status from explicit System Store and Host Store roots (for tests).
pub fn list_alan_connection_status_in(
    system_root: &Path,
    host_root: &Path,
) -> Result<AlanConnectionStatus> {
    let conns = load_connections(system_root)?;
    let secrets = load_secrets(host_root).unwrap_or_default();
    let managed_auth = load_managed_auth(host_root);
    let default_profile = conns.default_profile.clone();

    let mut profiles = Vec::with_capacity(conns.profiles.len());
    for (id, prof) in &conns.profiles {
        let project_id = prof
            .settings
            .get("project_id")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let (has_secret, masked_hint) = resolve_profile_readiness(
            &prof.provider,
            prof.credential_id.as_deref(),
            id,
            project_id.as_deref(),
            &secrets,
            &managed_auth,
        );
        profiles.push(AlanConnectionProfileSummary {
            id: id.clone(),
            provider: prof.provider.clone(),
            model: prof.settings.get("model").cloned(),
            base_url: prof.settings.get("base_url").cloned(),
            project_id,
            location: prof.settings.get("location").cloned(),
            has_secret,
            masked_hint,
            is_default: default_profile.as_deref() == Some(id.as_str()),
        });
    }

    Ok(AlanConnectionStatus {
        default_profile,
        profiles,
    })
}

/// Save or update an Alan connection profile in Alan's canonical System & Host Stores.
pub fn save_alan_connection(
    req: &SaveAlanConnectionRequest,
) -> Result<AlanConnectionProfileSummary> {
    let (system, host) = detect_alan_store_roots()?;
    save_alan_connection_in(&system, &host, req)
}

/// Save or update an Alan connection profile inside explicit System Store and Host Store roots (for tests).
pub fn save_alan_connection_in(
    system_root: &Path,
    host_root: &Path,
    req: &SaveAlanConnectionRequest,
) -> Result<AlanConnectionProfileSummary> {
    let profile_id = sanitize_profile_id(&req.profile_id)?;
    let mut conns = load_connections(system_root)?;
    let mut secrets = load_secrets(host_root).unwrap_or_default();

    let existing_secret = secrets.secrets.get(&profile_id).cloned();
    let new_secret = non_empty_trimmed(req.api_key.as_deref());
    let effective_secret = new_secret.clone().or(existing_secret);

    if req.provider.requires_api_key() && effective_secret.is_none() {
        bail!(
            "{} requires an API key when creating profile `{profile_id}`",
            req.provider.display_name()
        );
    }

    let model = non_empty_trimmed(Some(&req.model))
        .unwrap_or_else(|| req.provider.default_model().to_owned());
    let mut settings = BTreeMap::new();
    settings.insert("model".to_owned(), model.clone());

    let mut effective_base_url = None;
    if req.provider.uses_base_url() {
        let base_url = non_empty_trimmed(req.base_url.as_deref())
            .unwrap_or_else(|| req.provider.default_base_url().to_owned());
        ensure!(
            base_url.starts_with("http://") || base_url.starts_with("https://"),
            "Invalid base URL `{base_url}`: must start with http:// or https://"
        );
        settings.insert("base_url".to_owned(), base_url.clone());
        effective_base_url = Some(base_url);
    }

    let mut effective_project_id = None;
    let mut effective_location = None;
    if matches!(req.provider, AlanConnectionProvider::GoogleVertex) {
        if let Some(pid) = non_empty_trimmed(req.project_id.as_deref()) {
            settings.insert("project_id".to_owned(), pid.clone());
            effective_project_id = Some(pid);
        }
        let loc = non_empty_trimmed(req.location.as_deref())
            .unwrap_or_else(|| req.provider.default_location().to_owned());
        if !loc.is_empty() {
            settings.insert("location".to_owned(), loc.clone());
            effective_location = Some(loc);
        }
    }

    if let Some(secret_val) = new_secret {
        secrets.secrets.insert(profile_id.clone(), secret_val);
        write_toml_atomic(&secrets_toml_path(host_root), &secrets, true)?;
    }

    conns.profiles.insert(
        profile_id.clone(),
        ProfileToml {
            provider: req.provider.as_str().to_owned(),
            credential_id: effective_secret.as_ref().map(|_| profile_id.clone()),
            settings,
        },
    );

    if req.set_as_default || conns.default_profile.is_none() {
        conns.default_profile = Some(profile_id.clone());
    }
    write_toml_atomic(&connections_toml_path(system_root), &conns, false)?;

    let managed_auth = load_managed_auth(host_root);
    let credential_id = effective_secret.as_ref().map(|_| profile_id.clone());
    let (has_secret, masked_hint) = resolve_profile_readiness(
        req.provider.as_str(),
        credential_id.as_deref(),
        &profile_id,
        effective_project_id.as_deref(),
        &secrets,
        &managed_auth,
    );
    Ok(AlanConnectionProfileSummary {
        id: profile_id.clone(),
        provider: req.provider.as_str().to_owned(),
        model: Some(model),
        base_url: effective_base_url,
        project_id: effective_project_id,
        location: effective_location,
        has_secret,
        masked_hint,
        is_default: conns.default_profile.as_deref() == Some(profile_id.as_str()),
    })
}

/// Run an interactive browser login flow (`Chatgpt`, `OpenRouter`, or `GoogleVertex`)
/// by delegating to the discovered `alan` CLI (`alan connection login`), preserving
/// shared global Connection Service & Host Store ownership (ADR-0069).
pub fn browser_login_alan_connection(
    req: &BrowserLoginAlanConnectionRequest,
) -> Result<AlanConnectionBrowserLoginResult> {
    ensure!(
        req.provider.supports_browser_login(),
        "{} does not support interactive browser login",
        req.provider.display_name()
    );
    let profile_id = sanitize_profile_id(&req.profile_id)?;
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| bundled_alan_path_for_executable(&exe));
    let binary = discover_alan_binary(None, bundled.as_deref())
        .context("locate `alan` binary for browser login")?;

    let status = Command::new(&binary.path)
        .args(["connection", "login", &profile_id])
        .status()
        .with_context(|| {
            format!(
                "failed to launch `{}` for browser login",
                binary.path.display()
            )
        })?;
    ensure!(
        status.success(),
        "`alan connection login {profile_id}` exited with status {status}"
    );

    let conn_status = list_alan_connection_status()?;
    let profile = conn_status
        .profiles
        .into_iter()
        .find(|p| p.id == profile_id)
        .or_else(|| {
            save_alan_connection(&SaveAlanConnectionRequest {
                provider: req.provider,
                profile_id: profile_id.clone(),
                model: req.model.clone(),
                base_url: req.base_url.clone(),
                api_key: None,
                project_id: req.project_id.clone(),
                location: req.location.clone(),
                set_as_default: req.set_as_default,
            })
            .ok()
        })
        .context("browser login completed but profile was not found in Connection Store")?;

    Ok(AlanConnectionBrowserLoginResult {
        profile,
        message: format!(
            "Signed in to {} via `alan` CLI.",
            req.provider.display_name()
        ),
    })
}

/// Validate and probe an Alan connection profile using Alan's canonical System & Host Stores.
pub fn test_alan_connection(profile_id: Option<&str>) -> Result<AlanConnectionTestResult> {
    let (system, host) = detect_alan_store_roots()?;
    test_alan_connection_in(&system, &host, profile_id)
}

/// Validate and probe an Alan connection profile inside explicit System Store and Host Store roots (for tests).
pub fn test_alan_connection_in(
    system_root: &Path,
    host_root: &Path,
    profile_id: Option<&str>,
) -> Result<AlanConnectionTestResult> {
    let system_owned = system_root.to_path_buf();
    let host_owned = host_root.to_path_buf();
    let profile_owned = profile_id.map(str::to_owned);

    if tokio::runtime::Handle::try_current().is_ok() {
        let handle = std::thread::Builder::new()
            .name("m3-alan-conn-test".to_owned())
            .spawn(move || {
                test_with_paths_blocking(&system_owned, &host_owned, profile_owned.as_deref())
            })
            .context("spawn connection test thread")?;
        return handle
            .join()
            .map_err(|_| anyhow::anyhow!("connection test thread panicked"))?;
    }

    test_with_paths_blocking(&system_owned, &host_owned, profile_owned.as_deref())
}

fn test_with_paths_blocking(
    system_root: &Path,
    host_root: &Path,
    profile_id: Option<&str>,
) -> Result<AlanConnectionTestResult> {
    let conns = load_connections(system_root)?;
    let secrets = load_secrets(host_root).unwrap_or_default();

    let target_id = profile_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| conns.default_profile.clone())
        .context("No Alan connection profile configured")?;

    let profile = conns
        .profiles
        .get(&target_id)
        .with_context(|| format!("Alan connection profile `{target_id}` not found"))?;
    let provider = AlanConnectionProvider::parse(&profile.provider)?;
    let cred_key = profile
        .credential_id
        .as_deref()
        .unwrap_or(target_id.as_str());
    let secret = secrets.secrets.get(cred_key).cloned();

    let base_url = profile
        .settings
        .get("base_url")
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let def = provider.default_base_url();
            (!def.is_empty()).then(|| def.to_owned())
        });
    let model = profile.settings.get("model").cloned();

    let probe_url = match provider {
        AlanConnectionProvider::GoogleVertex => {
            let loc = profile
                .settings
                .get("location")
                .map(String::as_str)
                .unwrap_or("global");
            if loc.eq_ignore_ascii_case("global") {
                "https://aiplatform.googleapis.com/v1/publishers/google/models".to_owned()
            } else {
                format!("https://{loc}-aiplatform.googleapis.com/v1/publishers/google/models")
            }
        }
        _ => {
            let base = base_url
                .as_deref()
                .context("Profile missing base_url")?
                .trim_end_matches('/');
            format!("{base}/models")
        }
    };

    let client = reqwest::blocking::Client::builder()
        .timeout(CONNECTION_TEST_TIMEOUT)
        .build()
        .context("build HTTP probe client")?;

    let started = Instant::now();
    let mut req = client.get(&probe_url);
    if let Some(tok) = secret.as_deref().filter(|s| !s.trim().is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp = req
        .send()
        .with_context(|| format!("probe request to {probe_url} failed"))?;
    let status = resp.status();
    let latency_ms = started.elapsed().as_millis() as u64;

    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        bail!(
            "Authentication rejected by {} (HTTP {})",
            provider.display_name(),
            status.as_u16()
        );
    }
    if !status.is_success() {
        bail!("Endpoint {} returned HTTP {}", probe_url, status.as_u16());
    }

    Ok(AlanConnectionTestResult {
        profile_id: target_id,
        provider: profile.provider.clone(),
        model,
        base_url,
        status_code: status.as_u16(),
        latency_ms,
        message: format!(
            "Connected to {} (HTTP {}, {} ms)",
            provider.display_name(),
            status.as_u16(),
            latency_ms
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn temp_store_roots(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "m3_alan_conn_{label}_{}_{}",
            std::process::id(),
            store::now_ms()
        ));
        let sys = root.join("System Store");
        let host = root.join("Host Store");
        fs::create_dir_all(&sys).unwrap();
        fs::create_dir_all(&host).unwrap();
        (root, sys, host)
    }

    #[test]
    fn mask_secret_hint_never_exposes_raw_secret() {
        assert_eq!(mask_secret_hint(""), None);
        assert_eq!(mask_secret_hint("short"), Some("••••".to_owned()));
        assert_eq!(mask_secret_hint("1234567890"), Some("••••7890".to_owned()));
        assert_eq!(
            mask_secret_hint("sk-or-v1-supersecret9999"),
            Some("sk-o••••9999".to_owned())
        );
    }

    #[test]
    fn empty_store_returns_unconfigured_status() {
        let (root, sys, host) = temp_store_roots("empty");
        let status = list_alan_connection_status_in(&sys, &host).unwrap();
        assert!(status.default_profile.is_none());
        assert!(status.profiles.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn save_openrouter_and_preserve_secret_on_update() {
        let (root, sys, host) = temp_store_roots("save_update");
        let saved = save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::OpenRouter,
                profile_id: "openrouter-main".to_owned(),
                model: "moonshotai/kimi-k2.6".to_owned(),
                base_url: None,
                api_key: Some("sk-or-v1-secret-token-1234".to_owned()),
                project_id: None,
                location: None,
                set_as_default: true,
            },
        )
        .unwrap();
        assert!(saved.has_secret);
        assert_eq!(saved.masked_hint.as_deref(), Some("sk-o••••1234"));
        assert!(saved.is_default);

        // Update model without re-passing API key -> secret preserved.
        let updated = save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::OpenRouter,
                profile_id: "openrouter-main".to_owned(),
                model: "anthropic/claude-sonnet-4".to_owned(),
                base_url: None,
                api_key: None,
                project_id: None,
                location: None,
                set_as_default: true,
            },
        )
        .unwrap();
        assert!(updated.has_secret);
        assert_eq!(updated.model.as_deref(), Some("anthropic/claude-sonnet-4"));
        assert_eq!(updated.masked_hint.as_deref(), Some("sk-o••••1234"));

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn test_alan_connection_runs_cleanly_inside_tokio_runtime() {
        let (root, sys, host) = temp_store_roots("tokio_probe");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"data\":[]}",
                );
            }
        });

        save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::OpenAiResponses,
                profile_id: "openai-local".to_owned(),
                model: "gpt-5.4".to_owned(),
                base_url: Some(format!("http://{addr}/v1")),
                api_key: Some("sk-test-token-12345678".to_owned()),
                project_id: None,
                location: None,
                set_as_default: true,
            },
        )
        .unwrap();

        let probe = test_alan_connection_in(&sys, &host, Some("openai-local")).unwrap();
        assert_eq!(probe.status_code, 200);
        let _ = server.join();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn provider_specific_readiness_handles_oauth_vertex_and_keyless_magpie() {
        let (root, sys, host) = temp_store_roots("provider_readiness");

        // 1. Keyless local Magpie is immediately ready with "Local" hint.
        let magpie = save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::Magpie,
                profile_id: "magpie-main".to_owned(),
                model: "default".to_owned(),
                base_url: None,
                api_key: None,
                project_id: None,
                location: None,
                set_as_default: false,
            },
        )
        .unwrap();
        assert!(magpie.has_secret);
        assert_eq!(magpie.masked_hint.as_deref(), Some("Local"));

        // 2. ChatGPT without auth.json is not ready; with auth.json v2 it is ready.
        let chatgpt_before = save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::Chatgpt,
                profile_id: "chatgpt-main".to_owned(),
                model: "gpt-5.3-codex".to_owned(),
                base_url: None,
                api_key: None,
                project_id: None,
                location: None,
                set_as_default: true,
            },
        )
        .unwrap();
        assert!(!chatgpt_before.has_secret);

        fs::create_dir_all(&host).unwrap();
        fs::write(
            host.join("auth.json"),
            r#"{
                "version": 2,
                "chatgpt_accounts": {
                    "chatgpt": { "email": "munger@example.com" }
                },
                "google_accounts": {
                    "google": { "email": "vertex@example.com" }
                }
            }"#,
        )
        .unwrap();

        // 3. Vertex AI with managed Google auth + project_id is ready; without project_id is not.
        save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::GoogleVertex,
                profile_id: "vertex-ready".to_owned(),
                model: "gemini-2.5-flash".to_owned(),
                base_url: None,
                api_key: None,
                project_id: Some("my-gcp-project".to_owned()),
                location: Some("global".to_owned()),
                set_as_default: false,
            },
        )
        .unwrap();
        save_alan_connection_in(
            &sys,
            &host,
            &SaveAlanConnectionRequest {
                provider: AlanConnectionProvider::GoogleVertex,
                profile_id: "vertex-no-project".to_owned(),
                model: "gemini-2.5-flash".to_owned(),
                base_url: None,
                api_key: None,
                project_id: None,
                location: Some("global".to_owned()),
                set_as_default: false,
            },
        )
        .unwrap();

        let status = list_alan_connection_status_in(&sys, &host).unwrap();
        let find = |id: &str| status.profiles.iter().find(|p| p.id == id).unwrap();

        assert!(find("magpie-main").has_secret);
        assert_eq!(find("magpie-main").masked_hint.as_deref(), Some("Local"));

        assert!(find("chatgpt-main").has_secret);
        assert_eq!(
            find("chatgpt-main").masked_hint.as_deref(),
            Some("munger@example.com")
        );

        assert!(find("vertex-ready").has_secret);
        assert_eq!(
            find("vertex-ready").masked_hint.as_deref(),
            Some("vertex@example.com · my-gcp-project")
        );

        assert!(!find("vertex-no-project").has_secret);
        assert_eq!(
            find("vertex-no-project").masked_hint.as_deref(),
            Some("vertex@example.com")
        );

        let _ = fs::remove_dir_all(root);
    }
}
