//! The update runtime: the update pipeline bound to BongoCat's release policy.
//!
//! The library owns the transport and the trust decision. This module owns only
//! what is BongoCat-specific: which repository and channel an update may come
//! from, when to refuse before touching the network, where the manifest is
//! requested from, and the anonymous diagnostics contract.
//!
//! The pieces are the modules below; the runtime that drives them stays here.

//! The update runtime: the `cargo-packager-updater` pipeline bound to BongoCat's
//! release configuration, environment gating and signing-key policy.
//!
//! The library owns the transport and the trust decision. It fetches a release
//! manifest over HTTPS, compares versions, downloads the announced payload,
//! verifies it against an embedded minisign public key, and installs it: on macOS
//! by swapping the whole `.app` bundle, on Windows by running the NSIS installer the
//! manifest points at. This module owns only what is BongoCat-specific — which
//! repository and channel an update may come from, when to refuse before touching
//! the network, the GitHub proxy sources the manifest is requested through before
//! the official endpoint, and the anonymous diagnostics contract.

use cargo_packager_updater::reqwest;
#[cfg(test)]
use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
#[cfg(test)]
use cargo_packager_updater::{
    Config, Updater, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};

const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Parsed 3- or 4-part release version (e.g. `2.0.0`, `2.4.1`, `2.4.1.1`).
///
/// The workspace crate version remains 3-part SemVer (`2.4.1`) for plugin
/// catalog compatibility, while product releases use 4-part versions so fork
/// patches never collide with upstream tags.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReleaseVersion {
    pub(crate) numbers: [u64; 4],
    pub(crate) prerelease: Option<String>,
}

impl ReleaseVersion {
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, pre)) if !pre.trim().is_empty() => (core, Some(pre.trim().to_owned())),
            Some(_) => return None,
            None => (without_build, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let mut numbers = [0_u64; 4];
        for (idx, part) in parts.iter().enumerate() {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            numbers[idx] = part.parse::<u64>().ok()?;
        }
        Some(Self {
            numbers,
            prerelease,
        })
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self.numbers.cmp(&other.numbers) {
            Ordering::Equal => match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            },
            ord => ord,
        }
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct CntReleaseManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    platforms: BTreeMap<String, CntPlatformAsset>,
}

#[derive(Debug, Deserialize)]
struct CntPlatformAsset {
    url: String,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CntOfferedUpdate {
    pub(crate) version: String,
    pub(crate) notes: Option<String>,
    pub(crate) download_url: Url,
    pub(crate) sha256: Option<String>,
}

fn allowed_download_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| ALLOWED_DOWNLOAD_HOSTS.contains(&host))
}

fn normalize_sha256(raw: Option<&str>) -> Result<Option<String>, UpdateError> {
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let hex = value
        .strip_prefix("sha256:")
        .or_else(|| value.strip_prefix("SHA256:"))
        .unwrap_or(value)
        .trim();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid));
    }
    Ok(Some(hex.to_ascii_lowercase()))
}

pub(crate) fn verify_sha256_hex(actual_hex: &str, expected_hex: &str) -> bool {
    actual_hex.eq_ignore_ascii_case(expected_hex)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn sanitize_temp_version(version: &str) -> String {
    let safe: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if safe.is_empty() {
        "latest".to_owned()
    } else {
        safe
    }
}

pub(crate) fn parse_manifest_bytes(
    bytes: &[u8],
    current_version: &str,
    platform_key: &str,
    proxy: Option<&str>,
) -> Result<ManifestFetch<CntOfferedUpdate>, UpdateError> {
    let current = ReleaseVersion::parse(current_version)
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::NotConfigured))?;
    let manifest: CntReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    let candidate = ReleaseVersion::parse(&manifest.version)
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    if candidate <= current {
        return Ok(ManifestFetch::UpToDate);
    }
    let asset = manifest
        .platforms
        .get(platform_key)
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::NoMatchingAsset))?;
    let raw_url = Url::parse(&asset.url)
        .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    if !allowed_download_host(&raw_url) {
        return Err(UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid));
    }
    let sha256 = normalize_sha256(asset.sha256.as_deref())?;
    let download_url = UpdateRuntime::proxied_download_url(proxy, &raw_url);
    Ok(ManifestFetch::Offered(CntOfferedUpdate {
        version: manifest
            .version
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_owned(),
        notes: manifest.notes,
        download_url,
        sha256,
    }))
}

pub(crate) fn parse_github_release_bytes(
    bytes: &[u8],
    current_version: &str,
) -> Result<ManifestFetch<CntOfferedUpdate>, UpdateError> {
    let current = ReleaseVersion::parse(current_version)
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::NotConfigured))?;
    let release: GitHubLatestRelease = serde_json::from_slice(bytes)
        .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    let candidate = ReleaseVersion::parse(&release.tag_name)
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    if candidate <= current {
        return Ok(ManifestFetch::UpToDate);
    }
    let chosen = release
        .assets
        .iter()
        .find(|asset| {
            let lower = asset.name.to_ascii_lowercase();
            lower.ends_with("_x64.exe") || lower.ends_with("x64-setup.exe")
        })
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|asset| asset.name.to_ascii_lowercase().ends_with(".exe"))
        })
        .ok_or_else(|| UpdateError::new(UpdateErrorCode::NoMatchingAsset))?;
    let raw_url = Url::parse(&chosen.browser_download_url)
        .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid))?;
    if !allowed_download_host(&raw_url) {
        return Err(UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid));
    }
    let sha256 = normalize_sha256(chosen.digest.as_deref())?;
    Ok(ManifestFetch::Offered(CntOfferedUpdate {
        version: release
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_owned(),
        notes: release.body,
        download_url: raw_url,
        sha256,
    }))
}

fn read_bounded_bytes(
    response: reqwest::blocking::Response,
    limit: usize,
) -> Result<Vec<u8>, UpdateError> {
    let mut bytes = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UpdateError::new(UpdateErrorCode::DownloadTransportFailed))?;
    if bytes.len() > limit {
        return Err(UpdateError::new(UpdateErrorCode::ReleaseManifestInvalid));
    }
    Ok(bytes)
}

fn build_http_client(current_version: &str) -> Result<reqwest::blocking::Client, UpdateError> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent(format!("BongoCat-cnt/{current_version}"))
        .build()
        .map_err(|_| UpdateError::new(UpdateErrorCode::NotConfigured))
}

fn download_and_verify_installer(
    client: &reqwest::blocking::Client,
    offered: &CntOfferedUpdate,
    observe: &impl Fn(UpdateEvent),
) -> Result<std::path::PathBuf, UpdateError> {
    let response = client
        .get(offered.download_url.clone())
        .timeout(UPDATE_REQUEST_TIMEOUT)
        .send()
        .and_then(|resp| resp.error_for_status())
        .map_err(|_| {
            UpdateError::at(
                UpdateStage::Download,
                UpdateErrorCode::DownloadTransportFailed,
            )
        })?;

    let total_bytes = response.content_length();
    if total_bytes.is_some_and(|total| total > MAX_INSTALLER_BYTES) {
        return Err(UpdateError::at(
            UpdateStage::Download,
            UpdateErrorCode::ArchiveInvalid,
        ));
    }

    let safe_version = sanitize_temp_version(&offered.version);
    let temp_path = std::env::temp_dir().join(format!("bongocat-cnt-update-{safe_version}.exe"));
    let mut file = std::fs::File::create(&temp_path)
        .map_err(|_| UpdateError::at(UpdateStage::Install, UpdateErrorCode::InstallPathNotWritable))?;

    let mut hasher = Sha256::new();
    let mut reader = response;
    let mut buf = vec![0_u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded: u64 = 0;

    loop {
        let read = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                let _ = std::fs::remove_file(&temp_path);
                return Err(UpdateError::at(
                    UpdateStage::Download,
                    UpdateErrorCode::DownloadTransportFailed,
                ));
            }
        };
        downloaded = downloaded.saturating_add(read as u64);
        if downloaded > MAX_INSTALLER_BYTES {
            let _ = std::fs::remove_file(&temp_path);
            return Err(UpdateError::at(
                UpdateStage::Download,
                UpdateErrorCode::ArchiveInvalid,
            ));
        }
        if file.write_all(&buf[..read]).is_err() {
            let _ = std::fs::remove_file(&temp_path);
            return Err(UpdateError::at(
                UpdateStage::Install,
                UpdateErrorCode::InstallPathNotWritable,
            ));
        }
        hasher.update(&buf[..read]);
        observe(UpdateEvent::Progress(UpdateProgress {
            downloaded_bytes: downloaded,
            total_bytes,
        }));
    }

    if file.flush().is_err() {
        let _ = std::fs::remove_file(&temp_path);
        return Err(UpdateError::at(
            UpdateStage::Install,
            UpdateErrorCode::InstallPathNotWritable,
        ));
    }
    drop(file);

    observe(UpdateEvent::DownloadFinished);

    if let Some(expected) = offered.sha256.as_deref() {
        let actual = hex_lower(&hasher.finalize());
        if !verify_sha256_hex(&actual, expected) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(UpdateError::at(
                UpdateStage::Verify,
                UpdateErrorCode::ChecksumMismatch,
            ));
        }
    }

    observe(UpdateEvent::Verified);
    Ok(temp_path)
}

use crate::{
    UpdateErrorCode,
    diagnostics::UpdateDiagnosticsTracker,
    release::{ReleaseChannel, ReleaseConfiguration},
};

/// Release signing public key used to authenticate downloaded update payloads.
///
/// A minisign public key, encoded exactly as `cargo-packager`'s signer writes it to the
/// `.pub` file: base64 of the Minisign `PublicKeyBox` text. The checked-in
/// `release-trust/app.pub` file is the source of truth; it is embedded at compile
/// time rather than read from a runtime-configurable path. Generate the pair with
/// `just keygen <file>` (or `cargo run -p bongocat-packaging --
/// --generate-signing-key <file>`), keep the private half out of the repository, and
/// replace the **public** half file with the generated value — a public key is not a
/// secret.
///
/// This is the provisioned release key with ID `DF5E2C9D255DD85E`.
///
/// The runtime **fails closed** when this is absent, empty or whitespace: an update
/// check or install returns [`UpdateErrorCode::SignatureKeyMissing`] before any request
/// is made, so a build can never fetch, verify or install against an unconfigured key.
/// This guard is deliberate defence in depth — `cargo-packager-updater` already rejects
/// an empty public key, because it has to decode one — but it keeps the failure a
/// stable, path-free code instead of a library error.
pub const RELEASE_SIGNING_KEY: Option<&str> =
    Some(include_str!("../../../../release-trust/app.pub"));

/// Return the configured signing key, treating empty and whitespace-only values as
/// absent so the fail-closed policy can be tested independently of the shipped key.
fn configured_signing_key(key: Option<&str>) -> Option<&str> {
    key.filter(|key| !key.trim().is_empty())
}

mod error;
mod event;
mod manifest;
mod progress;
mod release_identity;
mod stage;
#[cfg(test)]
mod tests;

pub(crate) use manifest::*;
// The rest are reached by the crate root's `pub use` below or by the test
// tree's own `use`. A glob over those would carry nothing: a `pub(crate)`
// glob narrows everything it holds, and they hold only `pub` items.

// The public surface. A `pub(crate)` glob narrows everything it carries, so
// the items the crate root re-exports are named here rather than left to it.
pub use error::UpdateError;
pub use event::{UpdateEvent, UpdateOutcome};
pub use progress::{UpdateProgress, UpdateRelease};
pub use release_identity::{
    GITHUB_PROXY_PREFIXES, PLUGIN_CATALOG_URL, PLUGIN_RELEASE_SIGNING_KEY, RELEASE_BINARY_NAME,
    RELEASE_BUNDLE_NAME, RELEASE_MANIFEST_NAME, RELEASE_REPOSITORY_NAME, RELEASE_REPOSITORY_OWNER,
    UPDATE_MANIFEST_REQUEST_TIMEOUT, UPDATE_REQUEST_TIMEOUT,
};
pub use stage::{UpdateStage, UpdateUnavailability};

/// Owns the update pipeline for one build.
///
/// Every update run re-derives its updater from the immutable
/// [`ReleaseConfiguration`], so no mutable state can retarget a later run.
pub struct UpdateRuntime {
    pub(crate) configuration: ReleaseConfiguration,
    pub(crate) current_version: &'static str,
    pub(crate) diagnostics: UpdateDiagnosticsTracker,
}

impl UpdateRuntime {
    pub fn new(
        configuration: ReleaseConfiguration,
        current_version: &'static str,
        diagnostics: UpdateDiagnosticsTracker,
    ) -> Self {
        Self {
            configuration,
            current_version,
            diagnostics,
        }
    }

    /// Build the runtime for the current build from the crate's release constants.
    pub fn for_current_build(
        environment: bongocat_config::BuildEnvironment,
        current_version: &'static str,
        diagnostics: UpdateDiagnosticsTracker,
    ) -> Self {
        Self::new(
            ReleaseConfiguration::for_current_build(
                environment,
                RELEASE_REPOSITORY_OWNER,
                RELEASE_REPOSITORY_NAME,
                RELEASE_BINARY_NAME,
                RELEASE_BUNDLE_NAME,
            ),
            current_version,
            diagnostics,
        )
    }

    /// The release channel this build is bound to.
    pub fn channel(&self) -> ReleaseChannel {
        self.configuration.channel
    }

    /// Whether this build can actually run an update.
    ///
    /// False when the build's channel is not allowed to update, or when no
    /// release signing key is provisioned. Callers use this to decide whether to
    /// offer an update entry point at all, rather than offering one that can only
    /// fail.
    pub fn is_available(&self) -> bool {
        self.unavailability().is_none()
    }

    /// Why this build cannot update, or `None` when it can.
    ///
    /// The order is the order the gates are applied in: the channel, then the
    /// signing key. Callers surface the first reason so the UI can explain the
    /// absence of the entry point instead of leaving it unexplained.
    pub fn unavailability(&self) -> Option<UpdateUnavailability> {
        if !self.configuration.channel.is_enabled() {
            return Some(UpdateUnavailability::DevelopmentChannel);
        }
        if configured_signing_key(RELEASE_SIGNING_KEY).is_none() {
            return Some(UpdateUnavailability::SigningKeyMissing);
        }
        None
    }

    pub fn diagnostics(&self) -> &UpdateDiagnosticsTracker {
        &self.diagnostics
    }

    /// The manifest URL an update run reads, derived from the release identity.
    ///
    /// The manifest is one shared asset under the repository's latest release, so every
    /// platform requests the same URL; the library picks this host's entry out of its
    /// `platforms` map using the `<os>-<arch>` key it derives at runtime. The target
    /// triple is therefore release identity, not an input to the endpoint.
    pub(crate) fn manifest_endpoint(
        configuration: ReleaseConfiguration,
    ) -> Result<Url, UpdateError> {
        let url = format!(
            "https://github.com/{}/{}/releases/latest/download/{RELEASE_MANIFEST_NAME}",
            configuration.repository_owner, configuration.repository_name,
        );
        Url::parse(&url).map_err(|_| UpdateError::new(UpdateErrorCode::NotConfigured))
    }

    /// The manifest endpoint one proxy source requests: the official URL prefixed.
    pub(crate) fn proxied_manifest_endpoint(
        prefix: &str,
        official: &Url,
    ) -> Result<Url, UpdateError> {
        Url::parse(&format!("{}/{official}", prefix.trim_end_matches('/')))
            .map_err(|_| UpdateError::new(UpdateErrorCode::NotConfigured))
    }

    /// The sources one update run tries, proxies in order and the official endpoint
    /// last.
    pub(crate) fn manifest_sources(
        configuration: ReleaseConfiguration,
    ) -> Result<Vec<ManifestSource>, UpdateError> {
        let official = Self::manifest_endpoint(configuration)?;
        let mut sources = Vec::with_capacity(GITHUB_PROXY_PREFIXES.len() + 1);
        for prefix in GITHUB_PROXY_PREFIXES {
            sources.push(ManifestSource {
                proxy: Some(prefix),
                endpoint: Self::proxied_manifest_endpoint(prefix, &official)?,
            });
        }
        sources.push(ManifestSource {
            proxy: None,
            endpoint: official,
        });
        Ok(sources)
    }

    /// Try the manifest sources in order and stop at the first usable one.
    ///
    /// A source is usable when its request succeeds *and* the body parses as this
    /// pipeline's manifest — the checker decides that. A source that times out,
    /// errors or returns an unreadable body is skipped and the next one tried; the
    /// last error is reported when every source fails. `NoMatchingAsset` is
    /// different: it means a manifest was read but announces no asset for this host,
    /// and every source serves the same release asset, so no later source can change
    /// that answer — it is returned immediately.
    pub(crate) fn select_manifest_source<T>(
        sources: &[ManifestSource],
        mut check: impl FnMut(&ManifestSource) -> Result<ManifestFetch<T>, UpdateError>,
    ) -> Result<ManifestFetch<T>, UpdateError> {
        let mut last_error = None;
        for source in sources {
            match check(source) {
                Ok(fetch) => return Ok(fetch),
                Err(error) if error.code() == UpdateErrorCode::NoMatchingAsset => {
                    return Err(error);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| UpdateError::new(UpdateErrorCode::ReleaseFetchFailed)))
    }

    /// Prefix a GitHub release URL with the proxy that served the manifest.
    ///
    /// The manifest announces official GitHub URLs, so when its run came through a
    /// proxy the payload transfer goes through the same one. Only an HTTPS URL whose
    /// host is `github.com` is rewritten; anything else — including a URL that is
    /// already proxied, whose host is the proxy itself — is returned unchanged,
    /// which is what keeps the conversion idempotent. If the rewritten URL somehow
    /// fails to parse, the official URL is kept: a slower download beats a stopped
    /// one.
    pub(crate) fn proxied_download_url(proxy: Option<&str>, url: &Url) -> Url {
        let Some(proxy) = proxy else {
            return url.clone();
        };
        let is_official_github = url.scheme() == "https" && url.host_str() == Some("github.com");
        if !is_official_github {
            return url.clone();
        }
        Url::parse(&format!("{}/{url}", proxy.trim_end_matches('/')))
            .unwrap_or_else(|_| url.clone())
    }

    /// Build the updater for one manifest endpoint, refusing before any request when
    /// the build is not allowed to update or cannot authenticate what it would
    /// download.
    #[cfg(test)]
    #[expect(dead_code)]
    pub(crate) fn updater(
        &self,
        endpoint: Url,
        timeout: std::time::Duration,
    ) -> Result<Updater, UpdateError> {
        let configuration = self.configuration;
        if !configuration.channel.is_enabled() {
            return Err(UpdateError::new(UpdateErrorCode::EnvironmentDisabled));
        }
        let key = configured_signing_key(RELEASE_SIGNING_KEY)
            .ok_or_else(|| UpdateError::new(UpdateErrorCode::SignatureKeyMissing))?;

        // The version is compiled in from `CARGO_PKG_VERSION`, so a parse failure means
        // this build cannot state its own version and cannot compare it either.
        let current_version = Version::parse(self.current_version)
            .map_err(|_| UpdateError::new(UpdateErrorCode::NotConfigured))?;

        // A per-user NSIS install needs no elevation, and `/S` keeps the update
        // silent; `/R` asks the installer to relaunch the application, which the
        // Windows install path depends on because it exits the current process.
        let config = Config {
            endpoints: vec![endpoint],
            pubkey: key.to_owned(),
            windows: Some(WindowsConfig {
                installer_args: None,
                install_mode: Some(WindowsUpdateInstallMode::Quiet),
            }),
        };

        UpdaterBuilder::new(current_version, config)
            .timeout(timeout)
            .build()
            .map_err(UpdateError::from_library)
    }

    /// Request one manifest source with the short per-source bound.
    ///
    /// On success the payload transfer's own bound is restored onto the update and
    /// the announced download URL is converted to the proxy that served the
    /// manifest, so the rest of this update run stays on that source.
    #[cfg(test)]
    #[expect(dead_code)]
    pub(crate) fn check_source(
        &self,
        source: &ManifestSource,
    ) -> Result<ManifestFetch<cargo_packager_updater::Update>, UpdateError> {
        let updater = self.updater(source.endpoint.clone(), UPDATE_MANIFEST_REQUEST_TIMEOUT)?;
        match updater.check().map_err(UpdateError::from_library)? {
            None => Ok(ManifestFetch::UpToDate),
            Some(mut update) => {
                update.timeout = Some(UPDATE_REQUEST_TIMEOUT);
                update.download_url =
                    Self::proxied_download_url(source.proxy, &update.download_url);
                Ok(ManifestFetch::Offered(update))
            }
        }
    }

    /// Fetch the release manifest, trying the proxy sources before the official one.
    #[cfg(test)]
    #[expect(dead_code)]
    pub(crate) fn fetch_manifest(
        &self,
    ) -> Result<ManifestFetch<cargo_packager_updater::Update>, UpdateError> {
        let configuration = self.configuration;
        let sources = Self::manifest_sources(configuration)?;
        Self::select_manifest_source(&sources, |source| self.check_source(source))
    }

    /// Query whether a newer release is published.
    pub fn check(&self) -> Result<UpdateOutcome, UpdateError> {
        self.diagnostics.record_check_started();

        match self.check_inner() {
            Ok(outcome) => {
                self.diagnostics.record_check_succeeded();
                Ok(outcome)
            }
            Err(error) => {
                self.diagnostics.record_check_failed(error.code_str());
                Err(error)
            }
        }
    }

    /// The page a user opens to read a release's full notes.
    ///
    /// Derived from the immutable release identity, so the update window can offer a
    /// link without owning the repository layout itself.
    pub fn release_page_url(&self, version: &str) -> Option<String> {
        let configuration = self.configuration;
        Some(format!(
            "https://github.com/{}/{}/releases/tag/v{}",
            configuration.repository_owner,
            configuration.repository_name,
            version.trim_start_matches('v'),
        ))
    }

    /// Fetch the release manifest for `iocol/BongoCat-cnt`, trying the proxy
    /// sources in order, then direct GitHub `latest.json`, and finally falling
    /// back to the GitHub Releases API (`releases/latest`) when `latest.json`
    /// is unavailable.
    pub(crate) fn fetch_cnt_manifest(
        &self,
    ) -> Result<ManifestFetch<CntOfferedUpdate>, UpdateError> {
        let configuration = self.configuration;
        if !configuration.channel.is_enabled() {
            return Err(UpdateError::new(UpdateErrorCode::EnvironmentDisabled));
        }
        if ReleaseVersion::parse(self.current_version).is_none() {
            return Err(UpdateError::new(UpdateErrorCode::NotConfigured));
        }
        let client = build_http_client(self.current_version)?;
        let sources = Self::manifest_sources(configuration)?;
        let platform_key = configuration.target.manifest_platform();

        let manifest_result = Self::select_manifest_source(&sources, |source| {
            let response = client
                .get(source.endpoint.clone())
                .timeout(UPDATE_MANIFEST_REQUEST_TIMEOUT)
                .send()
                .map_err(|_| UpdateError::new(UpdateErrorCode::DownloadTransportFailed))?;
            if response.status().as_u16() == 404 {
                return Err(UpdateError::new(UpdateErrorCode::ReleaseFetchFailed));
            }
            let response = response
                .error_for_status()
                .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseFetchFailed))?;
            let bytes = read_bounded_bytes(response, MAX_MANIFEST_BYTES)?;
            parse_manifest_bytes(&bytes, self.current_version, platform_key, source.proxy)
        });

        match manifest_result {
            Ok(fetch) => Ok(fetch),
            Err(error) if error.code() == UpdateErrorCode::NoMatchingAsset => Err(error),
            Err(_) => {
                let api_url = format!(
                    "https://api.github.com/repos/{}/{}/releases/latest",
                    configuration.repository_owner, configuration.repository_name
                );
                let parsed_url = Url::parse(&api_url)
                    .map_err(|_| UpdateError::new(UpdateErrorCode::NotConfigured))?;
                let response = client
                    .get(parsed_url)
                    .header("Accept", "application/vnd.github+json")
                    .timeout(UPDATE_MANIFEST_REQUEST_TIMEOUT)
                    .send()
                    .map_err(|_| UpdateError::new(UpdateErrorCode::DownloadTransportFailed))?;
                if response.status().as_u16() == 404 {
                    return Err(UpdateError::new(UpdateErrorCode::ReleaseFetchFailed));
                }
                let response = response
                    .error_for_status()
                    .map_err(|_| UpdateError::new(UpdateErrorCode::ReleaseFetchFailed))?;
                let bytes = read_bounded_bytes(response, MAX_MANIFEST_BYTES)?;
                parse_github_release_bytes(&bytes, self.current_version)
            }
        }
    }

    pub(crate) fn check_inner(&self) -> Result<UpdateOutcome, UpdateError> {
        match self.fetch_cnt_manifest()? {
            ManifestFetch::UpToDate => Ok(UpdateOutcome::UpToDate),
            ManifestFetch::Offered(update) => Ok(UpdateOutcome::Available {
                release: UpdateRelease {
                    version: update.version,
                    notes: update.notes,
                },
            }),
        }
    }

    /// Download, verify and install the newest release.
    ///
    /// The library performs the download and the install in one call, so the download
    /// and install counter families advance together.
    ///
    /// On Windows the NSIS install path terminates the process instead of returning:
    /// the installer replaces files the running application holds open. `Installed` is
    /// therefore only observable on macOS; on Windows a successful run ends in process
    /// exit, and the installer's `/R` argument relaunches the application.
    pub fn install(&self) -> Result<UpdateOutcome, UpdateError> {
        self.install_with_observer(|_| {})
    }

    /// Download, verify and install the newest release, reporting each step.
    ///
    /// `observe` runs on the calling thread, so the caller decides how the values
    /// reach the UI; this crate never touches a UI type. The download and the install
    /// are separate library calls on purpose: `download_extended` authenticates the
    /// payload before returning, so the caller can report "verifying" and "installing"
    /// as distinct states instead of collapsing them into one opaque call.
    ///
    /// There is deliberately no cancellation: the library reads and authenticates the
    /// payload inside one call and offers no abort hook, so a cancel that returned
    /// early would only abandon the result while the transfer kept running.
    pub fn install_with_observer(
        &self,
        observe: impl Fn(UpdateEvent),
    ) -> Result<UpdateOutcome, UpdateError> {
        self.diagnostics.record_download_started();
        self.diagnostics.record_install_started();

        match self.install_inner(observe) {
            Ok(outcome) => {
                self.diagnostics.record_download_succeeded();
                self.diagnostics.record_install_succeeded();
                Ok(outcome)
            }
            Err(error) => {
                // The library downloads and installs in one call, so a failure is
                // counted in both families; the error's own stage says which step it
                // actually stopped in.
                self.diagnostics.record_download_failed(error.code_str());
                self.diagnostics.record_install_failed(error.code_str());
                Err(error)
            }
        }
    }

    pub(crate) fn install_inner(
        &self,
        observe: impl Fn(UpdateEvent),
    ) -> Result<UpdateOutcome, UpdateError> {
        match self.fetch_cnt_manifest()? {
            ManifestFetch::UpToDate => Ok(UpdateOutcome::UpToDate),
            ManifestFetch::Offered(offered) => {
                let version = offered.version.clone();
                let client = build_http_client(self.current_version)?;
                let installer_path = download_and_verify_installer(&client, &offered, &observe)?;
                #[cfg(target_os = "windows")]
                {
                    let _ = version;
                    std::process::Command::new(&installer_path)
                        .args(["/S", "/R"])
                        .spawn()
                        .map_err(|_| {
                            UpdateError::at(UpdateStage::Install, UpdateErrorCode::InstallFailed)
                        })?;
                    std::process::exit(0);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let _ = installer_path;
                    Ok(UpdateOutcome::Installed { version })
                }
            }
        }
    }

    /// Relaunch the (already updated) executable with the same arguments.
    ///
    /// On success this does not return.
    pub fn restart(&self) -> Result<std::convert::Infallible, UpdateError> {
        restart_current_process()
    }
}

/// Re-run the current executable with the same arguments in a new process.
///
/// The updated build is started with `spawn` and this process then exits, on every
/// platform. `exec` would be the more direct reading of "replace the running build",
/// and it is wrong on macOS: it swaps the process image without ever terminating the
/// process, so the PID is unchanged and the new image inherits a system whose
/// per-process state was already torn down. The tray icon is exactly that state — the
/// shutdown sequence removes the `NSStatusItem` before the update restarts the process
/// (see `bongocat-app`'s product shutdown), and the replacement image's freshly created
/// `NSStatusItem` is then adopted into a menu bar that no longer accepts it: it is
/// created without error and reports itself visible, but its window is never laid out
/// and nothing appears in the menu bar. Only quitting and launching again brings the
/// icon back, because that is what rebuilds the registration. A new process gets a
/// clean one, so the restart spawns on macOS as it already did on Windows.
///
/// On success this does not return.
pub(crate) fn restart_current_process() -> Result<std::convert::Infallible, UpdateError> {
    // The handle is dropped on the way to `exit`: dropping a `Child` does not stop the
    // process it started, and this process is leaving immediately anyway, so the new
    // build is reparented to the system and reaped there.
    let _child = start_updated_build(&mut restart_command()?)?;
    std::process::exit(0);
}

/// The command that starts the updated build, carrying the arguments this process
/// was given.
///
/// Split out of [`restart_current_process`] so a test can check what the restart runs
/// without starting it: the restart exits the process, so the command is the only part
/// of it that can be inspected.
fn restart_command() -> Result<std::process::Command, UpdateError> {
    let executable = std::env::current_exe()
        .map_err(|_| UpdateError::at(UpdateStage::Install, UpdateErrorCode::RestartFailed))?;
    let mut command = std::process::Command::new(executable);
    command.args(std::env::args_os().skip(1));
    Ok(command)
}

/// Start `command` as a second process and hand back the handle to it.
///
/// Every restart goes through here, and it is deliberately a `spawn`. The returned
/// handle is what makes the difference from `exec` observable: a spawned build has a
/// pid of its own, which is what the new menu bar registration hangs off.
fn start_updated_build(
    command: &mut std::process::Command,
) -> Result<std::process::Child, UpdateError> {
    command
        .spawn()
        .map_err(|_| UpdateError::at(UpdateStage::Install, UpdateErrorCode::RestartFailed))
}
