//! Transport-agnostic sync protocol layer.
//!
//! Shared by WebDAV, S3, and future transports. Artifact set: `db.sql` + `skills.zip`.

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

use crate::error::AppError;
use crate::services::skill::{skill_state_read_guard, skill_state_write_guard};

// Re-export archive functions for use by transport layers.
pub use super::webdav_sync::archive::{backup_current_skills, restore_skills_zip, zip_skills_ssot};

// ─── Protocol constants ──────────────────────────────────────

/// Wire-format identifier stored in remote manifests.
/// Retains historic "webdav" naming for backward compatibility with existing remotes.
pub const PROTOCOL_FORMAT: &str = "cc-switch-webdav-sync";
pub const PROTOCOL_VERSION: u32 = 3;
/// Keep the discovery path stable so v2 snapshots can be read and upgraded in place.
/// Older clients reject the v3 manifest instead of importing stale fixed-name artifacts.
pub const STORAGE_VERSION: u32 = 2;
pub const DB_COMPAT_VERSION: u32 = 6;
pub const LEGACY_DB_COMPAT_VERSION: u32 = 5;
pub const REMOTE_DB_SQL: &str = "db.sql";
pub const REMOTE_SKILLS_ZIP: &str = "skills.zip";
pub const REMOTE_MANIFEST: &str = "manifest.json";
pub const MAX_DEVICE_NAME_LEN: usize = 64;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_SYNC_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

// ─── Transfer timeouts ──────────────────────────────────────

/// Floor of the overall timeout for large transfers (db.sql, skills.zip).
const TRANSFER_BASE_TIMEOUT_SECS: u64 = 300;
/// Slowest throughput the overall timeout still accommodates (16 KiB/s).
const TRANSFER_MIN_BYTES_PER_SEC: u64 = 16 * 1024;
/// A transfer that makes no progress for this long (waiting for response
/// headers, or between two body chunks) is treated as stalled.
pub const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Overall timeout for transferring up to `len` bytes.
///
/// reqwest's request timeout covers the whole body, so a fixed 300 s cut off
/// healthy-but-slow downloads of large skills.zip archives mid-stream (#8428).
/// The budget now grows with the payload size; stalls are caught separately by
/// [`TRANSFER_IDLE_TIMEOUT`] where the transport can observe progress.
pub fn transfer_timeout(len: u64) -> Duration {
    Duration::from_secs(TRANSFER_BASE_TIMEOUT_SECS.saturating_add(len / TRANSFER_MIN_BYTES_PER_SEC))
}

/// Describe a WebDAV/S3 transport failure as `(zh, en)`: a short category plus
/// the reqwest cause chain (URL stripped).
///
/// `is_request()` means the request was built but failed while being sent
/// (connection reset or closed mid-body, TLS / HTTP-2 errors…); only
/// `is_builder()` is a request build failure. Labelling the former "request
/// build failed" and dropping the cause left users with nothing to act on (#9559).
pub(crate) fn transport_failure_reason(err: reqwest::Error) -> (String, String) {
    let (zh, en) = if err.is_timeout() {
        ("请求超时", "request timed out")
    } else if err.is_connect() {
        ("连接失败", "connection failed")
    } else if err.is_builder() {
        ("请求构造失败", "request build failed")
    } else if err.is_request() {
        ("发送失败", "failed to send")
    } else {
        ("网络请求失败", "network request failed")
    };
    let detail = crate::proxy::error::describe_reqwest_error(err);
    (format!("{zh}: {detail}"), format!("{en}: {detail}"))
}

// ─── Sync operation lock ────────────────────────────────────

/// Serialize every snapshot upload/download across all transports.
///
/// WebDAV and S3 used to own separate mutexes, which allowed two transports to
/// restore the database and Skills SSOT concurrently. Keep the lock in this
/// transport-agnostic layer so future transports automatically share it too.
pub fn sync_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub async fn run_with_sync_lock<T, Fut>(operation: Fut) -> Result<T, AppError>
where
    Fut: Future<Output = Result<T, AppError>>,
{
    let _guard = sync_mutex().lock().await;
    operation.await
}

/// Tables whose changes make the remote configuration snapshot stale.
///
/// Keep this transport-agnostic so WebDAV and S3 cannot silently drift apart.
/// `model_pricing` is intentionally excluded while its local JSON sidecar is
/// the user-owned SSOT.
pub const AUTO_SYNC_TABLES: &[&str] = &[
    "providers",
    "provider_endpoints",
    "mcp_servers",
    "prompts",
    "skills",
    "skill_repos",
    "profiles",
    "settings",
    "proxy_config",
];

/// Tables whose changes make the remote configuration snapshot stale.
pub fn should_trigger_auto_sync_for_table(table: &str) -> bool {
    let table = table.trim();
    AUTO_SYNC_TABLES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(table))
}

// ─── Error helpers ───────────────────────────────────────────

pub fn localized(key: &'static str, zh: impl Into<String>, en: impl Into<String>) -> AppError {
    AppError::localized(key, zh, en)
}

pub fn io_context_localized(
    _key: &'static str,
    zh: impl Into<String>,
    en: impl Into<String>,
    source: std::io::Error,
) -> AppError {
    let zh_msg = zh.into();
    let en_msg = en.into();
    AppError::IoContext {
        context: format!("{zh_msg} ({en_msg})"),
        source,
    }
}

// ─── Types ───────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncManifest {
    pub format: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_compat_version: Option<u32>,
    pub device_name: String,
    pub created_at: String,
    pub artifacts: BTreeMap<String, ArtifactMeta>,
    pub snapshot_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactMeta {
    pub sha256: String,
    pub size: u64,
}

pub struct LocalSnapshot {
    pub db_sql: Vec<u8>,
    pub skills_zip: Vec<u8>,
    pub manifest_bytes: Vec<u8>,
    pub manifest_hash: String,
    pub artifact_dir: String,
}

/// Manifest publication is the only mutable part of a snapshot upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishCondition {
    Overwrite,
    Create,
    Match(String),
}

impl PublishCondition {
    pub fn from_remote(etag: Option<&str>, exists: bool) -> Result<Self, AppError> {
        if !exists {
            return Ok(Self::Create);
        }
        let etag = etag.unwrap_or("");
        // If-Match requires a single strong entity tag. Never silently overwrite
        // when a server omits it, sends a weak tag, or an invalid header value.
        if etag.len() < 2
            || !etag.starts_with('"')
            || !etag.ends_with('"')
            || !etag.as_bytes()[1..etag.len() - 1]
                .iter()
                .all(|b| *b == 0x21 || (0x23..=0x7e).contains(b) || *b >= 0x80)
        {
            return Err(AppError::Conflict(
                "远端未提供有效的强 ETag，无法安全自动上传；请确认远端数据后手动上传。 (Remote does not provide a strong ETag; confirm the remote data and upload manually.)".into(),
            ));
        }
        Ok(Self::Match(etag.to_string()))
    }

    pub fn apply(&self, headers: &mut reqwest::header::HeaderMap) -> Result<(), AppError> {
        let (name, value) = match self {
            Self::Overwrite => return Ok(()),
            Self::Create => (reqwest::header::IF_NONE_MATCH, "*"),
            Self::Match(etag) => (reqwest::header::IF_MATCH, etag.as_str()),
        };
        headers.insert(
            name,
            value
                .parse()
                .map_err(|_| AppError::InvalidInput("Invalid sync ETag".into()))?,
        );
        Ok(())
    }
}

pub fn publication_conflict() -> AppError {
    AppError::Conflict("远端同步数据在上传期间发生变化，未发布本地快照。请先下载或确认后手动上传。 (Remote changed during upload; the local snapshot was not published.)".into())
}

/// Only derive paths from validated identities, never from arbitrary remote path strings.
pub fn artifact_path(manifest: &SyncManifest, name: &str) -> Result<String, AppError> {
    if ![REMOTE_DB_SQL, REMOTE_SKILLS_ZIP].contains(&name) {
        return Err(AppError::InvalidInput("Unknown sync artifact".into()));
    }
    match manifest.version {
        2 => Ok(name.to_string()),
        PROTOCOL_VERSION
            if manifest.snapshot_id.len() == 64
                && manifest.snapshot_id.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(format!("snapshots/{}/{name}", manifest.snapshot_id))
        }
        _ => Err(AppError::InvalidInput(
            "Invalid snapshot version or identity".into(),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteLayout {
    Current,
    Legacy,
}

impl RemoteLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Legacy => "legacy",
        }
    }
}

// ─── Snapshot building ───────────────────────────────────────

pub fn build_local_snapshot(db: &crate::database::Database) -> Result<LocalSnapshot, AppError> {
    // Keep the DB's skill rows and the filesystem SSOT at one logical point in
    // time. Skill writers take the matching write guard around both mutations.
    let _skill_state_guard = skill_state_read_guard();

    // Export database to SQL string
    let sql_string = db.export_sql_string_for_sync()?;
    let db_sql = sql_string.into_bytes();
    validate_artifact_size_limit(REMOTE_DB_SQL, db_sql.len() as u64)?;

    // Pack skills into deterministic ZIP
    let tmp = tempdir().map_err(|e| {
        io_context_localized(
            "sync.snapshot_tmpdir_failed",
            "创建快照临时目录失败",
            "Failed to create temporary directory for snapshot",
            e,
        )
    })?;
    let skills_zip_path = tmp.path().join(REMOTE_SKILLS_ZIP);
    zip_skills_ssot(&skills_zip_path)?;
    let zip_size = fs::metadata(&skills_zip_path)
        .map_err(|error| AppError::io(&skills_zip_path, error))?
        .len();
    validate_artifact_size_limit(REMOTE_SKILLS_ZIP, zip_size)?;
    let skills_zip = fs::read(&skills_zip_path).map_err(|e| AppError::io(&skills_zip_path, e))?;

    // Build artifact map and compute hashes
    let mut artifacts = BTreeMap::new();
    artifacts.insert(
        REMOTE_DB_SQL.to_string(),
        ArtifactMeta {
            sha256: sha256_hex(&db_sql),
            size: db_sql.len() as u64,
        },
    );
    artifacts.insert(
        REMOTE_SKILLS_ZIP.to_string(),
        ArtifactMeta {
            sha256: sha256_hex(&skills_zip),
            size: skills_zip.len() as u64,
        },
    );

    let snapshot_id = compute_snapshot_id(&artifacts);
    let artifact_dir = format!("snapshots/{snapshot_id}");
    let manifest = SyncManifest {
        format: PROTOCOL_FORMAT.to_string(),
        version: PROTOCOL_VERSION,
        db_compat_version: Some(DB_COMPAT_VERSION),
        device_name: detect_system_device_name().unwrap_or_else(|| "Unknown Device".to_string()),
        created_at: Utc::now().to_rfc3339(),
        artifacts,
        snapshot_id,
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| AppError::JsonSerialize { source: e })?;
    let manifest_hash = sha256_hex(&manifest_bytes);

    Ok(LocalSnapshot {
        db_sql,
        skills_zip,
        manifest_bytes,
        manifest_hash,
        artifact_dir,
    })
}

// ─── Manifest handling ───────────────────────────────────────

/// Compute a deterministic snapshot identity from artifact hashes.
///
/// BTreeMap iteration order is sorted by key, ensuring stability.
pub fn compute_snapshot_id(artifacts: &BTreeMap<String, ArtifactMeta>) -> String {
    let parts: Vec<String> = artifacts
        .iter()
        .map(|(name, meta)| format!("{}:{}", name, meta.sha256))
        .collect();
    sha256_hex(parts.join("|").as_bytes())
}

pub fn effective_db_compat_version(manifest: &SyncManifest, layout: RemoteLayout) -> Option<u32> {
    manifest
        .db_compat_version
        .or_else(|| (layout == RemoteLayout::Legacy).then_some(LEGACY_DB_COMPAT_VERSION))
}

pub fn validate_manifest_compat(
    manifest: &SyncManifest,
    layout: RemoteLayout,
) -> Result<(), AppError> {
    if manifest.format != PROTOCOL_FORMAT {
        return Err(localized(
            "sync.manifest_format_incompatible",
            format!("远端 manifest 格式不兼容: {}", manifest.format),
            format!(
                "Remote manifest format is incompatible: {}",
                manifest.format
            ),
        ));
    }
    if ![2, PROTOCOL_VERSION].contains(&manifest.version) {
        return Err(localized(
            "sync.manifest_version_incompatible",
            format!(
                "远端 manifest 协议版本不兼容: v{} (本地 v{PROTOCOL_VERSION})",
                manifest.version
            ),
            format!(
                "Remote manifest protocol version is incompatible: v{} (local v{PROTOCOL_VERSION})",
                manifest.version
            ),
        ));
    }
    let Some(db_compat_version) = effective_db_compat_version(manifest, layout) else {
        return Err(localized(
            "sync.manifest_db_version_missing",
            "远端 manifest 缺少数据库兼容版本",
            "Remote manifest is missing the database compatibility version.",
        ));
    };
    match layout {
        RemoteLayout::Current if db_compat_version != DB_COMPAT_VERSION => {
            return Err(localized(
                "sync.manifest_db_version_incompatible",
                format!(
                    "远端数据库快照版本不兼容: db-v{db_compat_version} (本地 db-v{DB_COMPAT_VERSION})"
                ),
                format!(
                    "Remote database snapshot version is incompatible: db-v{db_compat_version} (local db-v{DB_COMPAT_VERSION})"
                ),
            ));
        }
        RemoteLayout::Legacy if db_compat_version > DB_COMPAT_VERSION => {
            return Err(localized(
                "sync.manifest_db_version_incompatible",
                format!(
                    "远端数据库快照版本不兼容: db-v{db_compat_version} (本地最高支持 db-v{DB_COMPAT_VERSION})"
                ),
                format!(
                    "Remote database snapshot version is incompatible: db-v{db_compat_version} (local supports up to db-v{DB_COMPAT_VERSION})"
                ),
            ));
        }
        _ => {}
    }
    for name in [REMOTE_DB_SQL, REMOTE_SKILLS_ZIP] {
        let meta = manifest
            .artifacts
            .get(name)
            .ok_or_else(|| AppError::InvalidInput(format!("Manifest missing artifact: {name}")))?;
        validate_artifact_size_limit(name, meta.size)?;
        if meta.sha256.len() != 64 || !meta.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AppError::InvalidInput(format!(
                "Invalid artifact SHA256: {name}"
            )));
        }
    }
    if manifest.snapshot_id != compute_snapshot_id(&manifest.artifacts) {
        return Err(AppError::InvalidInput(
            "Manifest snapshot identity does not match its artifacts".into(),
        ));
    }
    Ok(())
}

/// Bind a destructive restore to the artifact set the user actually previewed.
/// Older direct clients without a preview still get full manifest validation.
pub(super) fn validate_download_manifest(
    manifest: &SyncManifest,
    layout: RemoteLayout,
    expected_snapshot_id: Option<&str>,
) -> Result<(), AppError> {
    validate_manifest_compat(manifest, layout)?;
    if expected_snapshot_id.is_some_and(|id| id != manifest.snapshot_id) {
        return Err(AppError::Conflict(
            "远端快照在确认后已变化，请重新预览再下载。 (The remote snapshot changed. Preview it again before downloading.)".into(),
        ));
    }
    Ok(())
}

// ─── Artifact verification ───────────────────────────────────

pub fn validate_artifact_size_limit(artifact_name: &str, size: u64) -> Result<(), AppError> {
    // Do not publish a SQL artifact that a peer cannot import, or fetch one
    // only to reject it after replacing (and rolling back) the Skills tree.
    let limit = if artifact_name == REMOTE_DB_SQL {
        MAX_SYNC_ARTIFACT_BYTES.min(crate::database::backup::MAX_IMPORT_SQL_BYTES as u64)
    } else {
        MAX_SYNC_ARTIFACT_BYTES
    };
    if size > limit {
        let max_mb = limit / 1024 / 1024;
        return Err(localized(
            "sync.artifact_too_large",
            format!("artifact {artifact_name} 超过下载上限（{} MB）", max_mb),
            format!(
                "Artifact {artifact_name} exceeds download limit ({} MB)",
                max_mb
            ),
        ));
    }
    Ok(())
}

/// Verify that downloaded artifact bytes match the expected size and SHA-256 hash.
pub fn verify_artifact(
    bytes: &[u8],
    artifact_name: &str,
    meta: &ArtifactMeta,
) -> Result<(), AppError> {
    // Quick size check before expensive hash
    if bytes.len() as u64 != meta.size {
        return Err(localized(
            "sync.artifact_size_mismatch",
            format!(
                "artifact {artifact_name} 大小不匹配 (expected: {}, got: {})",
                meta.size,
                bytes.len(),
            ),
            format!(
                "Artifact {artifact_name} size mismatch (expected: {}, got: {})",
                meta.size,
                bytes.len(),
            ),
        ));
    }

    let actual_hash = sha256_hex(bytes);
    if actual_hash != meta.sha256 {
        return Err(localized(
            "sync.artifact_hash_mismatch",
            format!(
                "artifact {artifact_name} SHA256 校验失败 (expected: {}..., got: {}...)",
                meta.sha256.get(..8).unwrap_or(&meta.sha256),
                actual_hash.get(..8).unwrap_or(&actual_hash),
            ),
            format!(
                "Artifact {artifact_name} SHA256 verification failed (expected: {}..., got: {}...)",
                meta.sha256.get(..8).unwrap_or(&meta.sha256),
                actual_hash.get(..8).unwrap_or(&actual_hash),
            ),
        ));
    }
    Ok(())
}

// ─── Snapshot application ────────────────────────────────────

pub fn apply_snapshot(
    db: &crate::database::Database,
    db_sql: &[u8],
    skills_zip: &[u8],
) -> Result<(), AppError> {
    let _dataset = crate::dataset::restore()?;
    let sql_str = std::str::from_utf8(db_sql).map_err(|e| {
        localized(
            "sync.sql_not_utf8",
            format!("SQL 非 UTF-8: {e}"),
            format!("SQL is not valid UTF-8: {e}"),
        )
    })?;
    // Exclude installs, uninstalls, updates, and local projection while Skills
    // are backed up/replaced and the corresponding database snapshot is applied.
    let _skill_state_guard = skill_state_write_guard();
    let skills_backup = backup_current_skills()?;

    // Replace skills first, then import database; roll back skills on DB failure.
    restore_skills_zip(skills_zip)?;

    if let Err(db_err) = db.import_sql_string_for_sync(sql_str) {
        return Err(skills_backup.rollback_after_import_error(db_err));
    }

    Ok(())
}

// ─── Utilities ───────────────────────────────────────────────

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// Automatic uploads may only replace the remote revision this device last
/// observed. A manual upload remains the user's explicit overwrite operation.
pub fn validate_auto_upload_revision(
    expected_hash: Option<&str>,
    remote_manifest: Option<&[u8]>,
) -> Result<(), AppError> {
    let current_hash = remote_manifest.map(sha256_hex);
    if current_hash.as_deref() != expected_hash {
        return Err(AppError::Conflict(
            "远端同步数据已变化或尚未在本机确认，自动上传已停止。请先下载远端数据，或确认后手动上传。 (Remote sync data changed or has not been confirmed on this device. Download it first, or explicitly upload to overwrite.)".into(),
        ));
    }
    Ok(())
}

pub fn detect_system_device_name() -> Option<String> {
    let env_name = ["CC_SWITCH_DEVICE_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find_map(|value| normalize_device_name(&value));

    if env_name.is_some() {
        return env_name;
    }

    let output = Command::new("hostname").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let hostname = String::from_utf8(output.stdout).ok()?;
    normalize_device_name(&hostname)
}

pub fn normalize_device_name(raw: &str) -> Option<String> {
    let compact = raw
        .chars()
        .fold(String::with_capacity(raw.len()), |mut acc, ch| {
            if ch.is_whitespace() {
                acc.push(' ');
            } else if !ch.is_control() {
                acc.push(ch);
            }
            acc
        });
    let normalized = compact.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    let limited = trimmed
        .chars()
        .take(MAX_DEVICE_NAME_LEN)
        .collect::<String>();
    if limited.is_empty() {
        None
    } else {
        Some(limited)
    }
}

// ─── Sync status persistence ─────────────────────────────────

pub fn persist_sync_success_best_effort<S, F>(
    settings: &mut S,
    manifest_hash: String,
    etag: Option<String>,
    persist_fn: F,
) -> bool
where
    F: FnOnce(&mut S, String, Option<String>) -> Result<(), AppError>,
{
    match persist_fn(settings, manifest_hash, etag) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("[Sync] Persist sync status failed, keep operation success: {err}");
            false
        }
    }
}

// ─── Tests ───────────────────────────────────────────────────

#[cfg(test)]
#[path = "sync_protocol_publish_tests.rs"]
mod publish_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_upload_requires_the_last_observed_remote_revision() {
        let remote = b"remote snapshot";
        let hash = sha256_hex(remote);
        assert!(validate_auto_upload_revision(None, None).is_ok());
        assert!(validate_auto_upload_revision(Some(&hash), Some(remote)).is_ok());
        for (expected, actual) in [
            (None, Some(remote.as_slice())),
            (Some("old"), Some(remote.as_slice())),
            (Some(hash.as_str()), None),
        ] {
            assert!(matches!(
                validate_auto_upload_revision(expected, actual),
                Err(AppError::Conflict(_))
            ));
        }
    }

    #[tokio::test]
    async fn both_transports_reject_unknown_auto_uploads_and_changed_downloads_before_artifact_io()
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let bytes = serde_json::to_vec(&manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION,
            Some(DB_COMPAT_VERSION),
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).await.unwrap();
                    assert!(read > 0);
                    request.extend_from_slice(&buffer[..read]);
                }
                assert!(
                    request.starts_with(b"GET "),
                    "conflict must be checked before any PUT or MKCOL"
                );
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
            }
        });
        let db = crate::database::Database::memory().unwrap();
        let mut webdav = crate::settings::WebDavSyncSettings {
            base_url: endpoint.clone(),
            username: "alice".into(),
            ..Default::default()
        };
        assert!(matches!(
            super::super::webdav_sync::auto_upload(&db, &mut webdav).await,
            Err(AppError::Conflict(_))
        ));
        let mut s3 = crate::settings::S3SyncSettings {
            endpoint,
            bucket: "bucket".into(),
            region: "auto".into(),
            access_key_id: "AKID".into(),
            secret_access_key: "SECRET".into(),
            ..Default::default()
        };
        assert!(matches!(
            super::super::s3_sync::auto_upload(&db, &mut s3).await,
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            super::super::webdav_sync::download_confirmed(&db, &mut webdav, Some("old")).await,
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            super::super::s3_sync::download_confirmed(&db, &mut s3, Some("old")).await,
            Err(AppError::Conflict(_))
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn transport_failure_reason_reports_send_failure_with_cause() {
        // #9559: a server dropping the connection mid-PUT is a send failure, not a
        // request build failure, and the cause must survive into the message.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });

        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .put(format!(
                "http://127.0.0.1:{port}/dav/db.sql?token=secret-token"
            ))
            .body(vec![0u8; 64 * 1024])
            .send()
            .await
            .expect_err("connection is dropped before a response");
        assert!(err.is_request() && !err.is_connect() && !err.is_builder());

        let (zh, en) = transport_failure_reason(err);
        assert!(zh.starts_with("发送失败: error sending request"), "{zh}");
        assert!(
            en.starts_with("failed to send: error sending request: "),
            "{en}"
        );
        assert!(!en.contains("secret-token"), "{en}");
    }

    #[test]
    fn transfer_timeout_grows_with_payload_size() {
        assert_eq!(transfer_timeout(0), Duration::from_secs(300));
        // #8428: a ~90 MiB skills.zip took ~927 s at ~99 KiB/s; the budget must
        // cover it with room to spare instead of cutting off at 300 s.
        let skills_zip = transfer_timeout(94_218_061);
        assert!(skills_zip > Duration::from_secs(927 * 2), "{skills_zip:?}");
        assert!(transfer_timeout(MAX_SYNC_ARTIFACT_BYTES) > transfer_timeout(94_218_061));
    }

    fn artifact(sha256: &str, size: u64) -> ArtifactMeta {
        ArtifactMeta {
            sha256: sha256.to_string(),
            size,
        }
    }

    #[test]
    fn auto_sync_table_filter_covers_shared_configuration() {
        for table in [
            "providers",
            "provider_endpoints",
            "mcp_servers",
            "prompts",
            "skills",
            "skill_repos",
            "profiles",
            "settings",
            "proxy_config",
        ] {
            assert!(
                should_trigger_auto_sync_for_table(table),
                "{table} should trigger an automatic snapshot upload"
            );
        }

        assert!(should_trigger_auto_sync_for_table("  PROFILES  "));
        for table in [
            "proxy_request_logs",
            "provider_health",
            "session_log_sync",
            "model_pricing",
        ] {
            assert!(
                !should_trigger_auto_sync_for_table(table),
                "{table} should not trigger automatic snapshot upload"
            );
        }
    }

    #[test]
    fn snapshot_id_is_stable() {
        let mut artifacts = BTreeMap::new();
        artifacts.insert("db.sql".to_string(), artifact("abc123", 100));
        artifacts.insert("skills.zip".to_string(), artifact("def456", 200));

        let id1 = compute_snapshot_id(&artifacts);
        let id2 = compute_snapshot_id(&artifacts);
        assert_eq!(id1, id2);
    }

    #[test]
    fn snapshot_id_changes_with_artifacts() {
        let mut a1 = BTreeMap::new();
        a1.insert("db.sql".to_string(), artifact("hash-a", 1));

        let mut a2 = BTreeMap::new();
        a2.insert("db.sql".to_string(), artifact("hash-b", 1));

        assert_ne!(compute_snapshot_id(&a1), compute_snapshot_id(&a2));
    }

    #[test]
    fn sha256_hex_is_correct() {
        let hash = sha256_hex(b"hello");
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn persist_best_effort_returns_true_on_success() {
        let mut dummy = ();
        let ok = persist_sync_success_best_effort(
            &mut dummy,
            "hash".to_string(),
            Some("etag".to_string()),
            |_settings, _hash, _etag| Ok(()),
        );
        assert!(ok);
    }

    #[test]
    fn persist_best_effort_returns_false_on_error() {
        let mut dummy = ();
        let ok = persist_sync_success_best_effort(
            &mut dummy,
            "hash".to_string(),
            None,
            |_settings, _hash, _etag| Err(AppError::Config("boom".to_string())),
        );
        assert!(!ok);
    }

    fn manifest_with(format: &str, version: u32, db_compat_version: Option<u32>) -> SyncManifest {
        let mut artifacts = BTreeMap::new();
        artifacts.insert("db.sql".to_string(), artifact(&sha256_hex(b"a"), 1));
        artifacts.insert("skills.zip".to_string(), artifact(&sha256_hex(b"bc"), 2));
        let snapshot_id = compute_snapshot_id(&artifacts);
        SyncManifest {
            format: format.to_string(),
            version,
            db_compat_version,
            device_name: "My MacBook".to_string(),
            created_at: "2026-02-12T00:00:00Z".to_string(),
            artifacts,
            snapshot_id,
        }
    }

    #[test]
    fn validate_manifest_compat_accepts_supported_manifest() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Current).is_ok());
    }

    #[test]
    fn download_confirmation_checks_content_identity_and_preserves_legacy_compatibility() {
        let manifest = manifest_with(PROTOCOL_FORMAT, 2, None);
        for expected in [None, Some(manifest.snapshot_id.as_str())] {
            assert!(validate_download_manifest(&manifest, RemoteLayout::Legacy, expected).is_ok());
        }
        assert!(matches!(
            validate_download_manifest(&manifest, RemoteLayout::Legacy, Some("old")),
            Err(AppError::Conflict(_))
        ));
        assert!(validate_download_manifest(&manifest, RemoteLayout::Current, None).is_err());
    }

    #[test]
    fn manifest_preflight_rejects_incomplete_oversized_or_inconsistent_snapshots() {
        let valid = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        let mut invalid = valid.clone();
        invalid.artifacts.remove(REMOTE_SKILLS_ZIP);
        assert!(validate_manifest_compat(&invalid, RemoteLayout::Current).is_err());
        invalid = valid.clone();
        invalid.artifacts.get_mut(REMOTE_SKILLS_ZIP).unwrap().size = MAX_SYNC_ARTIFACT_BYTES + 1;
        assert!(validate_manifest_compat(&invalid, RemoteLayout::Current).is_err());
        invalid = valid.clone();
        invalid.artifacts.get_mut(REMOTE_DB_SQL).unwrap().sha256 = "invalid".into();
        assert!(validate_manifest_compat(&invalid, RemoteLayout::Current).is_err());
        invalid = valid;
        invalid.snapshot_id = "unrelated".into();
        assert!(validate_manifest_compat(&invalid, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_rejects_wrong_format() {
        let manifest = manifest_with("other-format", PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_rejects_wrong_version() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION + 1,
            Some(DB_COMPAT_VERSION),
        );
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_accepts_legacy_manifest_without_db_compat() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Legacy).is_ok());
    }

    #[test]
    fn validate_manifest_compat_rejects_current_manifest_with_wrong_db_compat() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION,
            Some(LEGACY_DB_COMPAT_VERSION),
        );
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_rejects_legacy_manifest_from_newer_db_generation() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION,
            Some(DB_COMPAT_VERSION + 1),
        );
        assert!(validate_manifest_compat(&manifest, RemoteLayout::Legacy).is_err());
    }

    #[test]
    fn effective_db_compat_version_defaults_legacy_layout_to_v5() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        assert_eq!(
            effective_db_compat_version(&manifest, RemoteLayout::Legacy),
            Some(LEGACY_DB_COMPAT_VERSION)
        );
        assert_eq!(
            effective_db_compat_version(&manifest, RemoteLayout::Current),
            None
        );
    }

    #[test]
    fn normalize_device_name_returns_none_for_blank_input() {
        assert_eq!(normalize_device_name("   \n\t  "), None);
    }

    #[test]
    fn normalize_device_name_collapses_whitespace_and_drops_control_chars() {
        assert_eq!(
            normalize_device_name("  Mac\tBook \n Pro\u{0007} "),
            Some("Mac Book Pro".to_string())
        );
    }

    #[test]
    fn normalize_device_name_truncates_to_max_len() {
        let long = "a".repeat(80);
        assert_eq!(normalize_device_name(&long).map(|s| s.len()), Some(64));
    }

    #[test]
    fn manifest_serialization_uses_device_name_only() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        let value = serde_json::to_value(&manifest).expect("serialize manifest");
        assert!(
            value.get("deviceName").is_some(),
            "manifest should contain deviceName"
        );
        assert_eq!(
            value.get("dbCompatVersion").and_then(|v| v.as_u64()),
            Some(DB_COMPAT_VERSION as u64)
        );
        assert!(
            value.get("deviceId").is_none(),
            "manifest should not contain deviceId"
        );
    }

    #[test]
    fn validate_artifact_size_limit_rejects_oversized_artifacts() {
        let err = validate_artifact_size_limit("skills.zip", MAX_SYNC_ARTIFACT_BYTES + 1)
            .expect_err("artifact larger than limit should be rejected");
        assert!(
            err.to_string().contains("too large") || err.to_string().contains("超过"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_artifact_size_limit_accepts_limit_boundary() {
        assert!(validate_artifact_size_limit("skills.zip", MAX_SYNC_ARTIFACT_BYTES).is_ok());
    }

    #[test]
    fn download_manifest_rejects_sql_above_import_limit_without_lowering_zip_limit() {
        let limit = crate::database::backup::MAX_IMPORT_SQL_BYTES as u64;
        let mut manifest =
            manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        manifest.artifacts.get_mut(REMOTE_DB_SQL).unwrap().size = limit;
        manifest.artifacts.get_mut(REMOTE_SKILLS_ZIP).unwrap().size = MAX_SYNC_ARTIFACT_BYTES;
        assert!(validate_download_manifest(&manifest, RemoteLayout::Current, None).is_ok());
        manifest.artifacts.get_mut(REMOTE_DB_SQL).unwrap().size += 1;
        assert!(validate_download_manifest(&manifest, RemoteLayout::Current, None).is_err());
    }

    #[test]
    fn verify_artifact_rejects_size_mismatch() {
        let meta = artifact("abc123", 100);
        let bytes = vec![0u8; 50];
        let err = verify_artifact(&bytes, "test.bin", &meta)
            .expect_err("size mismatch should be rejected");
        assert!(
            err.to_string().contains("mismatch") || err.to_string().contains("不匹配"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_artifact_rejects_hash_mismatch() {
        let meta = ArtifactMeta {
            sha256: "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            size: 5,
        };
        let bytes = b"hello";
        let err = verify_artifact(bytes, "test.bin", &meta)
            .expect_err("hash mismatch should be rejected");
        assert!(
            err.to_string().contains("verification failed") || err.to_string().contains("校验失败"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_artifact_accepts_matching_data() {
        let data = b"hello";
        let meta = ArtifactMeta {
            sha256: sha256_hex(data),
            size: data.len() as u64,
        };
        assert!(verify_artifact(data, "test.bin", &meta).is_ok());
    }
}
