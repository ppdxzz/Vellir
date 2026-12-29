//! 后台检查稳定版本；用户确认后才下载经过发布密钥认证的更新包。
//!
//! - 沿用系统 HTTPS 客户端，签名和摘要在本地验证。
//! - Supports dual update sources with automatic fallback: the official website's plain-text
//!   `/version.txt` and GitHub's `/releases/latest` redirect header (no REST API rate limits).
//! - Runs on a single one-shot `std::thread` and wakes the UI via `cpui::Waker`, leaving zero
//!   background threads or idle CPU overhead once complete.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cpui::Waker;

mod install;
mod release;
mod transport;

pub use install::{PreparedUpdate, Restart, confirm_startup};
pub use release::{DownloadEvent, DownloadJob, Package, Release};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WEBSITE_DOWNLOAD_URL: &str = "https://vellir.cloud.run/";
pub const GITHUB_DOWNLOAD_URL: &str = "https://github.com/ppdxzz/Vellir/releases/latest";

const RELEASES_TAG_SEGMENT: &str = "/ppdxzz/Vellir/releases/tag/";
#[cfg(not(windows))]
const WEBSITE_VERSION_URL: &str = "https://vellir.cloud.run/version.txt";
#[cfg(not(windows))]
const RELEASES_LATEST_URL: &str = "https://github.com/ppdxzz/Vellir/releases/latest";
#[cfg(windows)]
const WEBSITE_HOST: &str = "vellir.cloud.run";
#[cfg(windows)]
const WEBSITE_VERSION_PATH: &str = "/version.txt";
#[cfg(windows)]
const GITHUB_HOST: &str = "github.com";
#[cfg(windows)]
const RELEASES_LATEST_PATH: &str = "/ppdxzz/Vellir/releases/latest";

const SECS_PER_DAY: u64 = 86_400;
const SECS_PER_WEEK: u64 = 7 * SECS_PER_DAY;
const MAX_VERSION_BODY_BYTES: usize = 64;

/// User-configurable cadence for low-frequency silent startup update checks.
///
/// Defaults to [`Self::Off`] so Vellir never initiates background network traffic unless
/// explicitly opted in by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateCheckInterval {
    #[default]
    Off,
    Daily,
    Weekly,
}

impl UpdateCheckInterval {
    pub fn interval_secs(self) -> Option<u64> {
        match self {
            Self::Off => None,
            Self::Daily => Some(SECS_PER_DAY),
            Self::Weekly => Some(SECS_PER_WEEK),
        }
    }

    pub fn is_due(self, last_check_secs: u64, now_secs: u64) -> bool {
        let Some(interval) = self.interval_secs() else {
            return false;
        };
        if last_check_secs == 0 {
            return true;
        }
        now_secs.saturating_sub(last_check_secs) >= interval
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "daily" | "24h" | "1d" => Self::Daily,
            "weekly" | "7d" => Self::Weekly,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate,
    UpdateAvailable { latest: String, release: Option<Box<Release>> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckError {
    Network,
    InvalidResponse,
}

pub struct UpdateCheckResult {
    pub manual: bool,
    pub outcome: Result<UpdateCheckOutcome, UpdateCheckError>,
}

/// Non-blocking one-shot background update check job.
pub struct UpdateCheckJob {
    rx: Receiver<Result<UpdateCheckOutcome, UpdateCheckError>>,
    manual: bool,
}

impl UpdateCheckJob {
    /// Starts a one-shot background check. `prefer_website_first` selects whether to query
    /// `vellir.cloud.run/version.txt` before GitHub (falling back to the other source on error).
    pub fn start(waker: Waker, manual: bool, prefer_website_first: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let wake_on_fail = waker.clone();
        let spawn = thread::Builder::new()
            .name("vellir-update-check".to_owned())
            .spawn(move || {
                let res = check_latest_release(prefer_website_first);
                let _ = tx.send(res);
                waker.wake();
            });
        if spawn.is_err() {
            wake_on_fail.wake();
        }
        Self { rx, manual }
    }

    /// Promotes an in-flight silent check to manual so clicking "Check for Updates" while
    /// a background check is already running shows feedback without spawning a second request.
    pub fn promote_to_manual(&mut self) {
        self.manual = true;
    }

    pub fn poll(&mut self) -> Option<UpdateCheckResult> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(UpdateCheckResult {
                manual: self.manual,
                outcome,
            }),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(UpdateCheckResult {
                manual: self.manual,
                outcome: Err(UpdateCheckError::Network),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: bool,
}

fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = without_v.split('+').next().unwrap_or(without_v);
    let (core, prerelease) = match without_build.split_once('-') {
        Some((c, pre)) if !pre.is_empty() => (c, true),
        Some(_) => return None,
        None => (without_build, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Normalizes a valid version string (e.g. `"v0.15.0"`) to `"0.15.0"` for safe UI display and
/// config storage. Rejects prerelease or malformed values.
pub fn normalize_release_version(raw: &str) -> Option<String> {
    let v = parse_semver(raw)?;
    if v.prerelease {
        return None;
    }
    Some(format!("{}.{}.{}", v.major, v.minor, v.patch))
}

/// Returns `true` when `latest` is strictly newer than `current` under SemVer rules.
/// Prerelease candidates are never promoted over a stable release.
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let (Some(l), Some(c)) = (parse_semver(latest), parse_semver(current)) else {
        return false;
    };
    if l.prerelease {
        return false;
    }
    match (l.major, l.minor, l.patch).cmp(&(c.major, c.minor, c.patch)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => c.prerelease,
        std::cmp::Ordering::Less => false,
    }
}

/// Parses a plain-text `version.txt` payload (e.g. `"0.15.0\n"`).
/// Strictly rejects HTML fallback pages or multi-line responses.
fn parse_website_version(body: &str) -> Option<String> {
    if body.len() > MAX_VERSION_BODY_BYTES {
        return None;
    }
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r', '<', '>']) {
        return None;
    }
    normalize_release_version(trimmed)
}

/// Extracts and validates the release version from a GitHub `/releases/latest` redirect `Location`.
fn extract_version_from_location(location: &str) -> Option<String> {
    let loc = location.trim();
    let tag_part = if let Some(rest) = loc.strip_prefix("https://github.com") {
        rest.strip_prefix(RELEASES_TAG_SEGMENT)?
    } else {
        loc.strip_prefix(RELEASES_TAG_SEGMENT)?
    };
    let tag = tag_part
        .split(['?', '#', '/'])
        .next()
        .unwrap_or("")
        .trim();
    normalize_release_version(tag)
}

#[cfg(not(windows))]
fn extract_location_from_headers(headers: &str) -> Option<&str> {
    headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim())
            .filter(|v| !v.is_empty())
    })
}

fn check_latest_release(prefer_website_first: bool) -> Result<UpdateCheckOutcome, UpdateCheckError> {
    let latest = if prefer_website_first {
        fetch_latest_from_website().or_else(|_| fetch_latest_from_github())?
    } else {
        fetch_latest_from_github().or_else(|_| fetch_latest_from_website())?
    };
    if is_newer_version(&latest, CURRENT_VERSION) {
        let release = release::fetch_signed_release(&latest, prefer_website_first).map(Box::new);
        Ok(UpdateCheckOutcome::UpdateAvailable { latest, release })
    } else {
        Ok(UpdateCheckOutcome::UpToDate)
    }
}

fn fetch_latest_from_website() -> Result<String, UpdateCheckError> {
    let body = fetch_website_version_body()?;
    parse_website_version(&body).ok_or(UpdateCheckError::InvalidResponse)
}

fn fetch_latest_from_github() -> Result<String, UpdateCheckError> {
    let location = fetch_github_latest_location()?;
    extract_version_from_location(&location).ok_or(UpdateCheckError::InvalidResponse)
}

#[cfg(not(windows))]
fn fetch_website_version_body() -> Result<String, UpdateCheckError> {
    let output = std::process::Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--max-redirs",
            "2",
            "--connect-timeout",
            "4",
            "--max-time",
            "6",
            "-A",
            concat!("Vellir/", env!("CARGO_PKG_VERSION")),
            WEBSITE_VERSION_URL,
        ])
        .output()
        .map_err(|_| UpdateCheckError::Network)?;

    if !output.status.success() {
        return Err(UpdateCheckError::Network);
    }
    if output.stdout.len() > MAX_VERSION_BODY_BYTES {
        return Err(UpdateCheckError::InvalidResponse);
    }
    String::from_utf8(output.stdout).map_err(|_| UpdateCheckError::InvalidResponse)
}

#[cfg(not(windows))]
fn fetch_github_latest_location() -> Result<String, UpdateCheckError> {
    let output = std::process::Command::new("/usr/bin/curl")
        .args([
            "-sS",
            "-I",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "6",
            "-A",
            concat!("Vellir/", env!("CARGO_PKG_VERSION")),
            RELEASES_LATEST_URL,
        ])
        .output()
        .map_err(|_| UpdateCheckError::Network)?;

    if !output.status.success() {
        return Err(UpdateCheckError::Network);
    }

    let headers = String::from_utf8_lossy(&output.stdout);
    extract_location_from_headers(&headers)
        .map(str::to_owned)
        .ok_or(UpdateCheckError::InvalidResponse)
}

#[cfg(windows)]
mod winhttp {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::{
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };

    use super::{
        GITHUB_HOST, MAX_VERSION_BODY_BYTES, RELEASES_LATEST_PATH, UpdateCheckError, WEBSITE_HOST,
        WEBSITE_VERSION_PATH,
    };

    pub(super) struct Handle(pub(super) *mut c_void);

    impl Handle {
        pub(super) fn new(raw: *mut c_void) -> Option<Self> {
            (!raw.is_null()).then_some(Self(raw))
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }

    pub(super) fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 版本查询和包下载共享系统代理策略，按场景配置连接与收包超时。
    pub(super) fn open_session(connect_ms: i32, receive_ms: i32) -> Result<Handle, UpdateCheckError> {
        let agent = to_wide(concat!("Vellir/", env!("CARGO_PKG_VERSION")));
        // 代理配置由系统提供，用户代理字符串在整个调用期间有效。
        unsafe {
            let session = [WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY].into_iter()
                .find_map(|proxy| Handle::new(WinHttpOpen(agent.as_ptr(), proxy, null(), null(), 0)))
                .ok_or(UpdateCheckError::Network)?;
            if WinHttpSetTimeouts(session.0, connect_ms, connect_ms, 4_000, receive_ms) == 0 {
                return Err(UpdateCheckError::Network);
            }
            Ok(session)
        }
    }

    pub(super) fn fetch_website_version_body() -> Result<String, UpdateCheckError> {
        let host = to_wide(WEBSITE_HOST);
        let verb = to_wide("GET");
        let path = to_wide(WEBSITE_VERSION_PATH);

        unsafe {
            let session = open_session(4_000, 6_000)?;
            let connect = Handle::new(WinHttpConnect(
                session.0,
                host.as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ))
            .ok_or(UpdateCheckError::Network)?;

            let request = Handle::new(WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))
            .ok_or(UpdateCheckError::Network)?;

            if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 {
                return Err(UpdateCheckError::Network);
            }
            if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
                return Err(UpdateCheckError::Network);
            }

            let mut status: u32 = 0;
            let mut status_len: u32 = size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut status_len,
                null_mut(),
            ) == 0
                || status != 200
            {
                return Err(UpdateCheckError::InvalidResponse);
            }

            let mut body = Vec::with_capacity(MAX_VERSION_BODY_BYTES + 1);
            let mut chunk = [0u8; MAX_VERSION_BODY_BYTES + 1];
            loop {
                let mut read: u32 = 0;
                if WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                ) == 0
                {
                    return Err(UpdateCheckError::Network);
                }
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > MAX_VERSION_BODY_BYTES {
                    return Err(UpdateCheckError::InvalidResponse);
                }
            }
            String::from_utf8(body).map_err(|_| UpdateCheckError::InvalidResponse)
        }
    }

    pub(super) fn fetch_github_latest_location() -> Result<String, UpdateCheckError> {
        let host = to_wide(GITHUB_HOST);
        let verb = to_wide("HEAD");
        let path = to_wide(RELEASES_LATEST_PATH);

        unsafe {
            let session = open_session(4_000, 6_000)?;
            let connect = Handle::new(WinHttpConnect(
                session.0,
                host.as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ))
            .ok_or(UpdateCheckError::Network)?;

            let request = Handle::new(WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))
            .ok_or(UpdateCheckError::Network)?;

            let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const policy).cast(),
                size_of::<u32>() as u32,
            );

            if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 {
                return Err(UpdateCheckError::Network);
            }
            if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
                return Err(UpdateCheckError::Network);
            }

            let mut byte_len: u32 = 0;
            let _ = WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                null_mut(),
                &mut byte_len,
                null_mut(),
            );
            if byte_len == 0 || byte_len > 16 * 1024 {
                return Err(UpdateCheckError::InvalidResponse);
            }

            let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
            let mut actual_bytes = (buf.len() * 2) as u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                buf.as_mut_ptr().cast(),
                &mut actual_bytes,
                null_mut(),
            ) == 0
            {
                return Err(UpdateCheckError::InvalidResponse);
            }

            let code_units = (actual_bytes as usize) / 2;
            let slice = &buf[..code_units.min(buf.len())];
            let trimmed = slice
                .iter()
                .position(|&c| c == 0)
                .map_or(slice, |end| &slice[..end]);
            Ok(String::from_utf16_lossy(trimmed))
        }
    }
}

#[cfg(windows)]
fn fetch_website_version_body() -> Result<String, UpdateCheckError> {
    winhttp::fetch_website_version_body()
}

#[cfg(windows)]
fn fetch_github_latest_location() -> Result<String, UpdateCheckError> {
    winhttp::fetch_github_latest_location()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prereleases() {
        assert!(is_newer_version("0.15.0", "0.14.0"));
        assert!(is_newer_version("v0.14.1", "0.14.0"));
        assert!(is_newer_version("v1.0.0", "0.99.9"));
        assert!(!is_newer_version("0.14.0", "0.14.0"));
        assert!(!is_newer_version("v0.13.9", "0.14.0"));
        assert!(!is_newer_version("v0.15.0-beta.1", "0.14.0"));
        assert!(is_newer_version("0.15.0", "0.15.0-beta.1"));
        assert!(!is_newer_version("invalid", "0.14.0"));
    }

    #[test]
    fn website_version_parser_accepts_plain_semver_and_rejects_html_fallback() {
        assert_eq!(parse_website_version("0.15.0\n"), Some("0.15.0".to_owned()));
        assert_eq!(parse_website_version("v0.15.1\r\n"), Some("0.15.1".to_owned()));
        assert_eq!(parse_website_version("<!DOCTYPE html><html>"), None);
        assert_eq!(parse_website_version("0.15.0\n0.16.0"), None);
        assert_eq!(parse_website_version(""), None);
    }

    #[test]
    fn location_parser_accepts_absolute_and_relative_release_tags() {
        assert_eq!(
            extract_version_from_location("https://github.com/ppdxzz/Vellir/releases/tag/v0.15.0"),
            Some("0.15.0".to_owned())
        );
        assert_eq!(
            extract_version_from_location("/ppdxzz/Vellir/releases/tag/v1.2.3?utm=test"),
            Some("1.2.3".to_owned())
        );
        assert_eq!(
            extract_version_from_location("https://github.com/ppdxzz/Vellir/releases"),
            None
        );
        assert_eq!(
            extract_version_from_location("https://evil.example/ppdxzz/Vellir/releases/tag/v9.9.9"),
            None
        );
    }

    #[test]
    fn interval_due_and_config_roundtrip() {
        assert_eq!(UpdateCheckInterval::default(), UpdateCheckInterval::Off);
        assert!(!UpdateCheckInterval::Off.is_due(0, 1_000_000));
        assert!(UpdateCheckInterval::Daily.is_due(0, 100));
        assert!(!UpdateCheckInterval::Daily.is_due(1_000, 1_000 + SECS_PER_DAY - 1));
        assert!(UpdateCheckInterval::Daily.is_due(1_000, 1_000 + SECS_PER_DAY));
        assert!(!UpdateCheckInterval::Weekly.is_due(1_000, 1_000 + SECS_PER_DAY * 6));
        assert!(UpdateCheckInterval::Weekly.is_due(1_000, 1_000 + SECS_PER_WEEK));

        for interval in [
            UpdateCheckInterval::Off,
            UpdateCheckInterval::Daily,
            UpdateCheckInterval::Weekly,
        ] {
            assert_eq!(
                UpdateCheckInterval::from_config_str(interval.to_config_str()),
                interval
            );
        }
        assert_eq!(UpdateCheckInterval::from_config_str("24h"), UpdateCheckInterval::Daily);
        assert_eq!(UpdateCheckInterval::from_config_str("7d"), UpdateCheckInterval::Weekly);
        assert_eq!(UpdateCheckInterval::from_config_str("unknown"), UpdateCheckInterval::Off);
    }

    #[cfg(not(windows))]
    #[test]
    fn header_location_extraction_is_case_insensitive() {
        let headers = "HTTP/2 302 \r\ncontent-type: text/html\r\nlocation: https://github.com/ppdxzz/Vellir/releases/tag/v0.15.2\r\n\r\n";
        assert_eq!(
            extract_location_from_headers(headers),
            Some("https://github.com/ppdxzz/Vellir/releases/tag/v0.15.2")
        );
    }
}
