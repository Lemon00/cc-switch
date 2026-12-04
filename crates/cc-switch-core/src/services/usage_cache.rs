//! 托盘展示用的用量缓存（进程内、写穿式）。
//!
//! 各 usage 查询命令成功时写入；系统托盘构建菜单时读取。不持久化，
//! 进程重启即空，由下一次自动查询或托盘悬停触发的刷新重新填充。

use std::collections::HashMap;
use std::sync::RwLock;

use crate::app_config::AppType;
use crate::provider::UsageResult;
use crate::services::subscription::SubscriptionQuota;

#[derive(Default)]
pub struct UsageCache {
    agy_query: tokio::sync::Mutex<Option<NativeQuotaQuery>>,
    subscription: RwLock<Subscriptions>,
    codex_oauth: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 绑了账号的 Claude 官方卡，按授权中心的账号 id 存（和 Codex 托管账号一样不进应用级缓存）
    claude_account: RwLock<HashMap<String, SubscriptionQuota>>,
    script: RwLock<Scripts>,
}

pub struct NativeQuotaQuery {
    pub identity: String,
    pub at: std::time::Instant,
    pub result: Result<SubscriptionQuota, String>,
}

#[derive(Default)]
struct Scripts {
    next: u64,
    providers: HashMap<(AppType, String), ScriptSlot>,
}

#[derive(Default)]
struct ScriptSlot {
    invalid_through: u64,
    cached: Option<ScriptSnapshot>,
    writers: usize,
}

struct ScriptSnapshot {
    revision: u64,
    native_ticket: Option<u64>,
    result: UsageResult,
}

pub enum ScriptPublication {
    Published,
    Superseded(UsageResult),
    Invalidated,
}

pub struct ScriptIdentityChange<'a> {
    cache: &'a UsageCache,
    key: (AppType, String),
}

impl Drop for ScriptIdentityChange<'_> {
    fn drop(&mut self) {
        if let Ok(mut scripts) = self.cache.script.write() {
            if let Some(slot) = scripts.providers.get_mut(&self.key) {
                slot.writers -= 1;
                if slot.writers == 0 && slot.cached.is_none() {
                    scripts.providers.remove(&self.key);
                }
            }
        }
    }
}

#[derive(Default)]
struct Subscriptions {
    next: u64,
    apps: HashMap<AppType, SubscriptionSlot>,
}

impl Subscriptions {
    fn accepts(&self, app: &AppType, ticket: u64) -> bool {
        self.apps
            .get(app)
            .is_some_and(|slot| slot.writers == 0 && ticket > slot.invalid_through)
    }
}
#[derive(Default)]
struct SubscriptionSlot {
    // Requests started at or before this revision belong to a previous identity.
    invalid_through: u64,
    cached: Option<(u64, SubscriptionQuota)>,
    writers: usize,
    tray_hidden: bool,
}
pub enum SubscriptionPublication {
    Published,
    Superseded(SubscriptionQuota),
    Invalidated,
}

/// Native account writes may overlap. A request cannot publish across any writer.
pub struct SubscriptionIdentityChange<'a> {
    cache: &'a UsageCache,
    app: AppType,
}
impl Drop for SubscriptionIdentityChange<'_> {
    fn drop(&mut self) {
        if let Ok(mut w) = self.cache.subscription.write() {
            if let Some(slot) = w.apps.get_mut(&self.app) {
                slot.writers -= 1;
            }
        }
    }
}
impl UsageCache {
    pub fn subscription_generation(&self, app: &AppType) -> u64 {
        self.subscription
            .read()
            .ok()
            .and_then(|state| state.apps.get(app).map(|slot| slot.invalid_through))
            .unwrap_or_default()
    }

    pub fn accepts_subscription(&self, app: &AppType, ticket: u64) -> bool {
        self.subscription
            .read()
            .is_ok_and(|state| state.accepts(app, ticket))
    }
    pub fn agy_query_cache(&self) -> &tokio::sync::Mutex<Option<NativeQuotaQuery>> {
        &self.agy_query
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscription_identity_change(&self, app: &AppType) -> SubscriptionIdentityChange<'_> {
        if let Ok(mut w) = self.subscription.write() {
            let boundary = w.next;
            let slot = w.apps.entry(app.clone()).or_default();
            slot.invalid_through = boundary;
            slot.cached = None;
            slot.writers += 1;
        }
        SubscriptionIdentityChange {
            cache: self,
            app: app.clone(),
        }
    }
    pub fn begin_subscription(&self, app: &AppType) -> Option<u64> {
        let mut w = self.subscription.write().ok()?;
        if w.apps.get(app).is_some_and(|s| s.writers != 0) {
            return None;
        }
        let ticket = w.next.checked_add(1)?;
        w.next = ticket;
        w.apps.entry(app.clone()).or_default();
        Some(ticket)
    }
    pub fn finish_subscription(
        &self,
        app: &AppType,
        ticket: u64,
        quota: &SubscriptionQuota,
    ) -> SubscriptionPublication {
        let Ok(mut w) = self.subscription.write() else {
            return SubscriptionPublication::Invalidated;
        };
        let Some(slot) = w.apps.get_mut(app) else {
            return SubscriptionPublication::Invalidated;
        };
        if ticket <= slot.invalid_through || slot.writers != 0 {
            return SubscriptionPublication::Invalidated;
        }
        if let Some((revision, newer)) = &slot.cached {
            if *revision > ticket {
                return SubscriptionPublication::Superseded(newer.clone());
            }
        }
        slot.tray_hidden = false;
        slot.cached = Some((ticket, quota.clone()));
        SubscriptionPublication::Published
    }
    pub fn subscription_at(&self, app: &AppType, ticket: u64) -> Option<SubscriptionQuota> {
        let r = self.subscription.read().ok()?;
        let (stored, quota) = r.apps.get(app)?.cached.as_ref()?;
        (*stored == ticket).then(|| quota.clone())
    }
    pub fn put_subscription(&self, app: AppType, quota: SubscriptionQuota) {
        if let Some(ticket) = self.begin_subscription(&app) {
            self.finish_subscription(&app, ticket, &quota);
        }
    }

    pub fn put_codex_oauth(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.codex_oauth.write() {
            w.insert(account_id, quota);
        }
    }

    /// Managed accounts must never share the CLI's app-wide subscription snapshot.
    pub fn with_codex_oauth<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.codex_oauth
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn put_claude_account(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.claude_account.write() {
            w.insert(account_id, quota);
        }
    }

    pub fn with_claude_account<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.claude_account
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn script_identity_change(
        &self,
        app: &AppType,
        provider_id: &str,
    ) -> ScriptIdentityChange<'_> {
        let key = (app.clone(), provider_id.to_string());
        if let Ok(mut scripts) = self.script.write() {
            let boundary = scripts.next;
            let slot = scripts.providers.entry(key.clone()).or_default();
            slot.invalid_through = boundary;
            slot.cached = None;
            slot.writers += 1;
        }
        ScriptIdentityChange { cache: self, key }
    }

    pub fn begin_script(&self, app: &AppType, provider_id: &str) -> Option<u64> {
        let mut scripts = self.script.write().ok()?;
        let key = (app.clone(), provider_id.to_string());
        if scripts
            .providers
            .get(&key)
            .is_some_and(|slot| slot.writers != 0)
        {
            return None;
        }
        let ticket = scripts.next.checked_add(1)?;
        scripts.next = ticket;
        scripts.providers.entry(key).or_insert_with(|| ScriptSlot {
            invalid_through: ticket - 1,
            ..Default::default()
        });
        Some(ticket)
    }

    pub fn finish_script(
        &self,
        app: &AppType,
        provider_id: &str,
        ticket: u64,
        result: &UsageResult,
    ) -> ScriptPublication {
        self.finish_script_for_identity(app, provider_id, ticket, None, result)
    }

    pub fn finish_script_for_identity(
        &self,
        app: &AppType,
        provider_id: &str,
        ticket: u64,
        native_ticket: Option<u64>,
        result: &UsageResult,
    ) -> ScriptPublication {
        let Ok(subscriptions) = self.subscription.read() else {
            return ScriptPublication::Invalidated;
        };
        if native_ticket.is_some_and(|native| !subscriptions.accepts(app, native)) {
            return ScriptPublication::Invalidated;
        }
        let Ok(mut scripts) = self.script.write() else {
            return ScriptPublication::Invalidated;
        };
        let Some(slot) = scripts
            .providers
            .get_mut(&(app.clone(), provider_id.to_string()))
        else {
            return ScriptPublication::Invalidated;
        };
        if ticket <= slot.invalid_through || slot.writers != 0 {
            return ScriptPublication::Invalidated;
        }
        if let Some(newer) = &slot.cached {
            if newer.revision > ticket {
                return ScriptPublication::Superseded(newer.result.clone());
            }
        }
        slot.cached = Some(ScriptSnapshot {
            revision: ticket,
            native_ticket,
            result: result.clone(),
        });
        ScriptPublication::Published
    }

    pub fn script_at(&self, app: &AppType, provider_id: &str, ticket: u64) -> Option<UsageResult> {
        let subscriptions = self.subscription.read().ok()?;
        let scripts = self.script.read().ok()?;
        let snapshot = scripts
            .providers
            .get(&(app.clone(), provider_id.to_string()))?
            .cached
            .as_ref()?;
        (snapshot.revision == ticket
            && snapshot
                .native_ticket
                .is_none_or(|native| subscriptions.accepts(app, native)))
        .then(|| snapshot.result.clone())
    }

    pub fn put_script(&self, app_type: AppType, provider_id: String, result: UsageResult) {
        if let Some(ticket) = self.begin_script(&app_type, &provider_id) {
            self.finish_script(&app_type, &provider_id, ticket, &result);
        }
    }

    /// 以借用形式暴露订阅快照，避免托盘每次重建时深拷贝整个 `SubscriptionQuota`。
    pub fn with_subscription<R>(
        &self,
        app_type: &AppType,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.subscription.read().ok().and_then(|r| {
            r.apps
                .get(app_type)
                .filter(|slot| !slot.tray_hidden)?
                .cached
                .as_ref()
                .map(|(_, q)| f(q))
        })
    }

    /// 以借用形式暴露脚本型用量结果，同上。
    pub fn with_script<R>(
        &self,
        app_type: &AppType,
        provider_id: &str,
        f: impl FnOnce(&UsageResult) -> R,
    ) -> Option<R> {
        let subscriptions = self.subscription.read().ok()?;
        self.script.read().ok().and_then(|scripts| {
            let snapshot = scripts
                .providers
                .get(&(app_type.clone(), provider_id.to_string()))?
                .cached
                .as_ref()?;
            snapshot
                .native_ticket
                .is_none_or(|native| subscriptions.accepts(app_type, native))
                .then(|| f(&snapshot.result))
        })
    }

    pub fn invalidate_script(&self, app_type: &AppType, provider_id: &str) {
        // 热路径会对每个禁用脚本的 provider 在托盘重建时调用一次：先走读锁
        // `contains_key` 快速放行"本来就不在缓存里"的常见情况，避免无谓的写锁升级。
        let key = (app_type.clone(), provider_id.to_string());
        if !self
            .script
            .read()
            .is_ok_and(|scripts| scripts.providers.contains_key(&key))
        {
            return;
        }
        if let Ok(mut scripts) = self.script.write() {
            let boundary = scripts.next;
            if let Some(slot) = scripts.providers.get_mut(&key) {
                slot.invalid_through = boundary;
                slot.cached = None;
                if slot.writers == 0 {
                    scripts.providers.remove(&key);
                }
            }
        }
    }

    pub fn hide_subscription_from_tray(&self, app_type: &AppType) {
        // A tray repaint is not a credential mutation: do not invalidate in-flight reads.
        if !self.subscription.read().is_ok_and(|r| {
            r.apps
                .get(app_type)
                .is_some_and(|slot| !slot.tray_hidden && slot.cached.is_some())
        }) {
            return;
        }
        if let Ok(mut w) = self.subscription.write() {
            if let Some(slot) = w.apps.get_mut(app_type) {
                slot.tray_hidden = true;
            }
        }
    }

    /// Drop all process-local usage snapshots after a database/provider restore.
    pub fn invalidate_all(&self) {
        if let Ok(mut subscriptions) = self.subscription.write() {
            let boundary = subscriptions.next;
            for slot in subscriptions.apps.values_mut() {
                slot.cached = None;
                slot.invalid_through = boundary;
            }
        }
        if let Ok(mut scripts) = self.script.write() {
            let boundary = scripts.next;
            scripts.providers.retain(|_, slot| {
                slot.invalid_through = boundary;
                slot.cached = None;
                slot.writers != 0
            });
        }
        if let Ok(mut accounts) = self.codex_oauth.write() {
            accounts.clear();
        }
        if let Ok(mut accounts) = self.claude_account.write() {
            accounts.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::CredentialStatus;

    fn fake_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            tool: "claude".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers: vec![],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            error: None,
            queried_at: Some(0),
        }
    }

    fn fake_result() -> UsageResult {
        UsageResult {
            success: true,
            data: None,
            error: None,
        }
    }

    #[test]
    fn subscription_round_trip() {
        let cache = UsageCache::new();
        assert!(cache
            .with_subscription(&AppType::Claude, |q| q.success)
            .is_none());
        cache.put_subscription(AppType::Claude, fake_quota());
        let got = cache
            .with_subscription(&AppType::Claude, |q| q.success)
            .unwrap();
        assert!(got);
        assert!(cache
            .with_subscription(&AppType::Codex, |q| q.success)
            .is_none());
    }

    #[test]
    fn old_subscription_cannot_publish_after_switch_or_restore() {
        let cache = UsageCache::new();
        let app = AppType::Codex;
        let old = cache.begin_subscription(&app).unwrap();
        let a = cache.subscription_identity_change(&app);
        let b = cache.subscription_identity_change(&app);
        drop(a);
        assert!(cache.begin_subscription(&app).is_none());
        drop(b);
        let new = cache.begin_subscription(&app).unwrap();
        assert!(matches!(
            cache.finish_subscription(&app, new, &fake_quota()),
            SubscriptionPublication::Published
        ));
        assert!(matches!(
            cache.finish_subscription(&app, old, &fake_quota()),
            SubscriptionPublication::Invalidated
        ));
        assert!(cache.subscription_at(&app, old).is_none());
        cache.invalidate_all();
        assert!(cache.subscription_at(&app, new).is_none());
        assert!(matches!(
            cache.finish_subscription(&app, new, &fake_quota()),
            SubscriptionPublication::Invalidated
        ));
    }

    #[test]
    fn overlapping_reads_of_same_identity_return_the_newer_quota() {
        let cache = UsageCache::new();
        let app = AppType::Codex;
        let a = cache.begin_subscription(&app).unwrap();
        let b = cache.begin_subscription(&app).unwrap();
        cache.hide_subscription_from_tray(&app); // tray repaint while these are in flight
        let mut newer = fake_quota();
        newer.queried_at = Some(42);
        assert!(matches!(
            cache.finish_subscription(&app, b, &newer),
            SubscriptionPublication::Published
        ));
        assert!(
            matches!(cache.finish_subscription(&app, a, &fake_quota()), SubscriptionPublication::Superseded(q) if q.queried_at == Some(42))
        );
        assert!(cache.subscription_at(&app, a).is_none());
        cache.hide_subscription_from_tray(&app);
        assert!(cache.with_subscription(&app, |_| ()).is_none());
        assert!(cache.subscription_at(&app, b).is_some());
    }

    #[test]
    fn script_round_trip_and_invalidate() {
        let cache = UsageCache::new();
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r| r.success)
            .is_none());
        cache.put_script(AppType::Codex, "pid".to_string(), fake_result());
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r| r.success)
            .is_some());
        cache.invalidate_script(&AppType::Codex, "pid");
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r| r.success)
            .is_none());
    }

    #[test]
    fn script_publications_reject_old_requests_after_edit_delete_and_restore() {
        let cache = UsageCache::new();
        let app = AppType::Codex;
        let old = cache.begin_script(&app, "provider").unwrap();
        let first = cache.script_identity_change(&app, "provider");
        let second = cache.script_identity_change(&app, "provider");
        drop(first);
        assert!(cache.begin_script(&app, "provider").is_none());
        assert!(cache.begin_script(&app, "other").is_some());
        drop(second);
        let new = cache.begin_script(&app, "provider").unwrap();
        assert!(matches!(
            cache.finish_script(&app, "provider", new, &fake_result()),
            ScriptPublication::Published
        ));
        assert!(matches!(
            cache.finish_script(&app, "provider", old, &fake_result()),
            ScriptPublication::Invalidated
        ));
        assert!(cache.script_at(&app, "provider", new).is_some());
        assert!(cache.script_at(&app, "provider", old).is_none());
        cache.invalidate_all();
        assert!(cache.script_at(&app, "provider", new).is_none());
        assert!(matches!(
            cache.finish_script(&app, "provider", new, &fake_result()),
            ScriptPublication::Invalidated
        ));
        let deleted = cache.begin_script(&app, "provider").unwrap();
        cache.invalidate_script(&app, "provider");
        assert!(matches!(
            cache.finish_script(&app, "provider", deleted, &fake_result()),
            ScriptPublication::Invalidated
        ));
    }

    #[test]
    fn older_script_request_reuses_newer_result_and_native_switch_invalidates_it() {
        let cache = UsageCache::new();
        let app = AppType::Claude;
        let old = cache.begin_script(&app, "provider").unwrap();
        let new = cache.begin_script(&app, "provider").unwrap();
        let mut newer = fake_result();
        newer.error = Some("new snapshot".into());
        let native = cache.begin_subscription(&app).unwrap();
        cache.finish_script_for_identity(&app, "provider", new, Some(native), &newer);
        assert!(
            matches!(cache.finish_script(&app, "provider", old, &fake_result()), ScriptPublication::Superseded(result) if result.error == newer.error)
        );
        let identity = cache.subscription_identity_change(&app);
        assert!(cache.begin_subscription(&app).is_none());
        assert!(cache.script_at(&app, "provider", new).is_none());
        assert!(cache.with_script(&app, "provider", |_| ()).is_none());
        cache.put_script(app.clone(), "independent".into(), fake_result());
        assert!(cache.with_script(&app, "independent", |_| ()).is_some());
        drop(identity);
        assert!(cache.begin_script(&app, "provider").is_some());
        assert!(matches!(
            cache.finish_script_for_identity(&app, "provider", new, Some(native), &newer),
            ScriptPublication::Invalidated
        ));
    }

    #[test]
    fn script_keys_isolated_by_app_type() {
        let cache = UsageCache::new();
        cache.put_script(AppType::Claude, "same".to_string(), fake_result());
        assert!(cache
            .with_script(&AppType::Claude, "same", |r| r.success)
            .is_some());
        assert!(cache
            .with_script(&AppType::Codex, "same", |r| r.success)
            .is_none());
    }

    #[test]
    fn invalidate_all_clears_all_usage_snapshots() {
        let cache = UsageCache::new();
        cache.put_subscription(AppType::Claude, fake_quota());
        cache.put_codex_oauth("account-1".to_string(), fake_quota());
        cache.put_script(AppType::Codex, "provider".to_string(), fake_result());

        cache.invalidate_all();

        assert!(cache
            .with_subscription(&AppType::Claude, |quota| quota.success)
            .is_none());
        assert!(cache
            .with_script(&AppType::Codex, "provider", |usage| usage.success)
            .is_none());
        assert!(cache
            .with_codex_oauth("account-1", |quota| quota.success)
            .is_none());
    }
}
