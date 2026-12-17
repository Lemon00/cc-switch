//! Native Antigravity quota queries shared by account cards, subscription IPC and tray.
use super::{
    agy_account::AgyAccountManager, subscription::SubscriptionQuota, usage_cache::NativeQuotaQuery,
};
use crate::{app_config::AppType, store::AppState};
use std::time::{Duration, Instant};

pub(crate) async fn snapshot(
    manager: &AgyAccountManager,
    requested: Option<&str>,
    reason: Option<String>,
) -> Option<SubscriptionQuota> {
    let current;
    let id = match requested {
        Some(id) => Some(id),
        None if native_login_uses_keychain() => {
            current = manager.current_account_id().await;
            current.as_deref()
        }
        None => None,
    };
    let saved = match id {
        Some(id) => manager.last_quota(id).await,
        None => None,
    };
    let Some(reason) = reason else {
        return saved;
    };
    let mut result = saved.unwrap_or_else(|| SubscriptionQuota::not_found("agy"));
    result.credential_message = Some(reason);
    Some(result)
}

pub(crate) async fn query(
    state: &AppState,
    manager: &AgyAccountManager,
    requested: Option<&str>,
    force: bool,
) -> Result<SubscriptionQuota, String> {
    let _gateway = state.operations.lock_for_app(AppType::Agy.as_str()).await;
    let _operation = manager.quota_operation().await.map_err(|e| e.to_string())?;
    let ticket = state
        .usage_cache
        .begin_subscription(&AppType::Agy)
        .ok_or_else(|| "Antigravity identity is changing; retry the query".to_string())?;
    if let Err(error) = crate::agy_config::validate_gateway_launch(true) {
        let result = snapshot(manager, requested, Some(error.to_string())).await;
        if !state
            .usage_cache
            .accepts_subscription(&AppType::Agy, ticket)
        {
            return Err("Antigravity identity changed; retry the query".into());
        }
        return Ok(result.unwrap_or_else(|| SubscriptionQuota::not_found("agy")));
    }
    if !native_login_uses_keychain() {
        // ADC/file login may belong to a different account than the keychain.
        // Never attribute that result to a managed account or reuse its cache.
        if let Some(id) = requested {
            return Ok(manager
                .last_quota(id)
                .await
                .unwrap_or_else(|| SubscriptionQuota::not_found("agy")));
        }
        let mut cache = state.usage_cache.agy_query_cache().lock().await;
        *cache = None;
        if !state
            .usage_cache
            .accepts_subscription(&AppType::Agy, ticket)
        {
            return Err("Antigravity identity changed; retry the query".into());
        }
        let result = super::subscription_agy::get_agy_subscription_quota().await?;
        if !state
            .usage_cache
            .accepts_subscription(&AppType::Agy, ticket)
        {
            return Err("Antigravity identity changed; retry the query".into());
        }
        return Ok(result);
    }
    let current = manager.current_account_id().await;
    if requested.is_some_and(|id| current.as_deref() != Some(id)) {
        return Ok(manager
            .last_quota(requested.unwrap())
            .await
            .unwrap_or_else(|| SubscriptionQuota::not_found("agy")));
    }
    let identity = manager.quota_identity().await.map_err(|e| e.to_string())?;
    let cache_identity = format!(
        "{}:{identity}",
        state.usage_cache.subscription_generation(&AppType::Agy)
    );
    let result = query_with_cache(
        state.usage_cache.agy_query_cache(),
        &cache_identity,
        force,
        || async {
            if tokio::task::spawn_blocking(crate::agy_config::real_agy_bin)
                .await
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return Ok(SubscriptionQuota::not_found("agy"));
            }
            if let Some(failure) = credential_failure(manager.quota_credential().await) {
                return Ok(failure);
            }
            super::subscription_agy::get_agy_subscription_quota().await
        },
        || async {
            state
                .usage_cache
                .accepts_subscription(&AppType::Agy, ticket)
                && manager.current_account_id().await == current
                && manager.quota_identity().await.ok().as_deref() == Some(identity.as_str())
        },
    )
    .await?;
    if !state
        .usage_cache
        .accepts_subscription(&AppType::Agy, ticket)
    {
        return Err("Antigravity identity changed; retry the query".into());
    }
    if result.success {
        if let Some(id) = current {
            manager
                .record_quota_if_current(&id, &identity, &result)
                .await;
        }
    }
    if !state
        .usage_cache
        .accepts_subscription(&AppType::Agy, ticket)
    {
        return Err("Antigravity identity changed; retry the query".into());
    }
    Ok(result)
}

pub(crate) fn native_login_uses_keychain() -> bool {
    uses_keychain(super::agy_account::keychain::supported(), |name| {
        std::env::var(name).ok()
    })
}

fn uses_keychain(supported: bool, get: impl Fn(&str) -> Option<String>) -> bool {
    supported
        && !get("AGY_ADC_AUTH").is_some_and(|value| value.eq_ignore_ascii_case("true"))
        && ![
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        ]
        .iter()
        .any(|name| get(name).is_some())
}

fn credential_failure(
    read: Result<Option<String>, crate::error::AppError>,
) -> Option<SubscriptionQuota> {
    use super::{agy_account::keychain, subscription::CredentialStatus};
    let raw = match read {
        Ok(raw) => raw,
        Err(_) => {
            return Some(SubscriptionQuota::error(
                "agy",
                CredentialStatus::Valid,
                "Could not read the Antigravity sign-in. Check keychain access and try again."
                    .into(),
            ))
        }
    };
    if let Some(credential) = raw.as_deref().and_then(|raw| keychain::decode(raw).ok()) {
        let refresh = credential
            .pointer("/token/refresh_token")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|token| !token.is_empty());
        let access = credential
            .pointer("/token/access_token")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|token| !token.is_empty());
        let current = match credential.pointer("/token/expiry") {
            None | Some(serde_json::Value::Null) => true,
            Some(expiry) => expiry
                .as_str()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .is_some_and(|expiry| expiry.timestamp() > chrono::Utc::now().timestamp()),
        };
        if refresh || (access && current) {
            return None;
        }
    }
    Some(SubscriptionQuota::error(
        "agy",
        CredentialStatus::Expired,
        "Sign in with Antigravity before checking quota.".into(),
    ))
}

async fn query_with_cache<F, Fut, C, CFut>(
    cache: &tokio::sync::Mutex<Option<NativeQuotaQuery>>,
    identity: &str,
    force: bool,
    fetch: F,
    is_current: C,
) -> Result<SubscriptionQuota, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<SubscriptionQuota, String>>,
    C: Fn() -> CFut,
    CFut: std::future::Future<Output = bool>,
{
    let mut last = cache.lock().await;
    if !is_current().await {
        return Err("Antigravity identity changed; retry the query".into());
    }
    if !force {
        if let Some(saved) = last.as_ref() {
            if saved.identity == identity && saved.at.elapsed() < Duration::from_secs(20) {
                return saved.result.clone();
            }
        }
    }
    let result = fetch().await;
    if !is_current().await {
        return Err("Antigravity identity changed; retry the query".into());
    }
    *last = Some(NativeQuotaQuery {
        identity: identity.into(),
        at: Instant::now(),
        result: result.clone(),
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Mutex;

    #[test]
    fn adc_and_file_storage_do_not_read_or_attribute_keychain_accounts() {
        assert!(uses_keychain(true, |_| None));
        assert!(!uses_keychain(false, |_| None));
        for name in [
            "AGY_ADC_AUTH",
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        ] {
            assert!(!uses_keychain(true, |key| (key == name).then(|| "true".into())));
        }
        assert!(uses_keychain(true, |key| (key == "AGY_ADC_AUTH").then(|| "false".into())));
    }

    #[test]
    fn unavailable_credentials_do_not_start_background_login() {
        use super::super::{agy_account::keychain, subscription::CredentialStatus};
        assert!(matches!(
            credential_failure(Ok(None)).unwrap().credential_status,
            CredentialStatus::Expired
        ));
        assert!(matches!(
            credential_failure(Ok(Some("invalid".into())))
                .unwrap()
                .credential_status,
            CredentialStatus::Expired
        ));
        for credential in [
            serde_json::json!({"token":{"refresh_token":"refresh"}}),
            serde_json::json!({"token":{"access_token":"access","expiry":"2099-01-01T00:00:00Z"}}),
        ] {
            assert!(credential_failure(Ok(Some(keychain::encode(&credential).unwrap()))).is_none());
        }
        let expired = keychain::encode(
            &serde_json::json!({"token":{"access_token":"access","expiry":"2000-01-01T00:00:00Z"}}),
        )
        .unwrap();
        assert!(credential_failure(Ok(Some(expired))).is_some());
        let failure = credential_failure(Err(crate::error::AppError::Message(
            "secret must not appear".into(),
        )))
        .unwrap();
        assert!(matches!(failure.credential_status, CredentialStatus::Valid));
        assert!(!failure.error.unwrap().contains("secret"));
    }

    #[tokio::test]
    async fn overlapping_queries_share_one_process_and_manual_retry_bypasses_failure() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let fetch = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Err("temporary I/O failure".to_string())
        };
        let (a, b) = tokio::join!(
            query_with_cache(&cache, "alice", false, fetch, || async { true }),
            query_with_cache(&cache, "alice", false, fetch, || async { true }),
        );
        assert!(a.is_err() && b.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let _ = query_with_cache(&cache, "alice", true, fetch, || async { true }).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let _ = query_with_cache(&cache, "bob", false, fetch, || async { true }).await;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn identity_changes_during_execution_cannot_publish_or_cache() {
        let cache = Mutex::new(None);
        let current = AtomicBool::new(true);
        let result = query_with_cache(
            &cache,
            "alice",
            false,
            || async {
                current.store(false, Ordering::SeqCst);
                Ok(SubscriptionQuota::not_found("agy"))
            },
            || async { current.load(Ordering::SeqCst) },
        )
        .await;
        assert!(result.is_err());
        assert!(cache.lock().await.is_none());
    }

    #[tokio::test]
    async fn a_queued_query_rechecks_identity_before_reusing_cache() {
        let cache = Mutex::new(Some(NativeQuotaQuery {
            identity: "alice".into(),
            at: Instant::now(),
            result: Ok(SubscriptionQuota::not_found("agy")),
        }));
        let result = query_with_cache(
            &cache,
            "alice",
            false,
            || async { panic!("must not start an obsolete query") },
            || async { false },
        )
        .await;
        assert!(result.is_err());
    }
}
