//! Bounded, process-local affinity. No conversation text or session identifiers
//! are written to diagnostics. Account/configuration fingerprints stay private.
use crate::{
    provider::Provider,
    services::routing_policy::{RoutingPolicy, Strategy},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDecision {
    pub provider_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingDecision {
    pub schema_version: u32,
    pub strategy: String,
    pub pool: String,
    pub affinity: String,
    pub candidates: Vec<CandidateDecision>,
    pub order: Vec<String>,
    pub selected_provider: Option<String>,
    pub stop_reason: Option<String>,
}

pub struct Selection {
    pub providers: Vec<Provider>,
    pub decision: RoutingDecision,
    pub binding: Option<Binding>,
}

struct Entry {
    app: String,
    generation: String,
    provider: Option<String>,
    identity: Option<String>,
    epoch: u64,
    touched: Instant,
}

#[derive(Default)]
pub struct PoolScheduler {
    turns: HashMap<String, usize>,
    bindings: HashMap<String, Entry>,
    epoch: u64,
}

#[derive(Clone)]
pub struct Binding {
    state: Arc<Mutex<PoolScheduler>>,
    key: String,
    generation: String,
    epoch: u64,
    app: String,
    identities: Arc<HashMap<String, String>>,
}

impl Binding {
    pub fn reject_account(&self, provider: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state
            .bindings
            .get(&self.key)
            .is_some_and(|entry| entry.generation == self.generation && entry.epoch == self.epoch)
        {
            return;
        }
        state.bindings.retain(|key, entry| {
            if entry.app != self.app
                || entry.provider.as_deref() != Some(provider)
                || entry.identity.as_ref() != self.identities.get(provider)
            {
                return true;
            }
            // Keep this request's reservation so a successful fallback can
            // bind it to the new account. Other sessions must reselect.
            entry.provider = None;
            entry.identity = None;
            key == &self.key
        });
    }
    pub fn result(&self, provider: Option<&str>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.bindings.get_mut(&self.key) {
            // A late response must not revive a binding replaced by a newer
            // request, credential edit, restoration or eviction.
            if entry.generation == self.generation && entry.epoch == self.epoch {
                entry.provider = provider.map(str::to_string);
                entry.identity = provider.and_then(|id| self.identities.get(id).cloned());
                entry.touched = Instant::now();
            }
        }
    }
}

pub fn fingerprint(value: &impl Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).unwrap_or_default())
    )
}

pub(crate) fn account_fingerprint(provider: &Provider) -> String {
    let external_credential = provider.settings_config["apiKeyEnv"]
        .as_str()
        .and_then(|name| std::env::var(name).ok());
    fingerprint(&(
        provider,
        external_credential,
        crate::services::recovery::generation(),
    ))
}

impl PoolScheduler {
    pub fn select(
        state: &Arc<Mutex<Self>>,
        app: &str,
        model: &str,
        generation: String,
        policy: &RoutingPolicy,
        session: Option<&str>,
        mut ready: Vec<Provider>,
        candidates: Vec<CandidateDecision>,
    ) -> Selection {
        let mut scheduler = state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        scheduler
            .bindings
            .retain(|_, entry| now.duration_since(entry.touched) < Duration::from_secs(1800));
        let pool_key = format!("{app}:{model}");
        if policy.strategy == Strategy::Priority {
            ready.sort_by_key(|p| {
                policy
                    .priority
                    .iter()
                    .position(|id| id == &p.id)
                    .unwrap_or(usize::MAX)
            });
        } else if !ready.is_empty() {
            if scheduler.turns.len() >= 4096 && !scheduler.turns.contains_key(&pool_key) {
                scheduler.turns.clear();
            }
            let turn = scheduler.turns.entry(pool_key).or_default();
            let start = *turn % ready.len();
            *turn = turn.wrapping_add(1);
            ready.rotate_left(start);
        }
        let mut affinity = if policy.session_affinity {
            "no_stable_session"
        } else {
            "disabled"
        };
        let mut binding = None;
        if policy.session_affinity {
            if let Some(session) = session.filter(|s| !s.trim().is_empty() && s.len() <= 1024) {
                let key = fingerprint(&(app, model, session));
                affinity = "miss";
                if let Some(entry) = scheduler.bindings.get(&key) {
                    affinity = "invalidated";
                    if entry.generation == generation {
                        if let Some(index) = ready
                            .iter()
                            .position(|p| Some(&p.id) == entry.provider.as_ref())
                        {
                            let provider = ready.remove(index);
                            ready.insert(0, provider);
                            affinity = "hit";
                        }
                    }
                }
                if ready.is_empty() {
                    scheduler.bindings.remove(&key);
                } else {
                    if scheduler.bindings.len() >= 4096 && !scheduler.bindings.contains_key(&key) {
                        if let Some(oldest) = scheduler
                            .bindings
                            .iter()
                            .min_by_key(|(_, e)| e.touched)
                            .map(|(k, _)| k.clone())
                        {
                            scheduler.bindings.remove(&oldest);
                        }
                    }
                    scheduler.epoch = scheduler.epoch.wrapping_add(1);
                    let epoch = scheduler.epoch;
                    let identities: Arc<HashMap<_, _>> = Arc::new(
                        ready
                            .iter()
                            .map(|provider| (provider.id.clone(), account_fingerprint(provider)))
                            .collect(),
                    );
                    scheduler.bindings.insert(
                        key.clone(),
                        Entry {
                            app: app.into(),
                            generation: generation.clone(),
                            provider: Some(ready[0].id.clone()),
                            identity: identities.get(&ready[0].id).cloned(),
                            epoch,
                            touched: now,
                        },
                    );
                    binding = Some(Binding {
                        state: state.clone(),
                        key,
                        generation,
                        epoch,
                        app: app.into(),
                        identities,
                    });
                }
            }
        }
        Selection {
            decision: RoutingDecision {
                schema_version: 1,
                strategy: match policy.strategy {
                    Strategy::RoundRobin => "round_robin",
                    Strategy::Priority => "priority",
                }
                .into(),
                pool: model.into(),
                affinity: affinity.into(),
                candidates,
                order: ready.iter().map(|p| p.id.clone()).collect(),
                selected_provider: None,
                stop_reason: ready.is_empty().then(|| "no_eligible_provider".into()),
            },
            providers: ready,
            binding,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn providers() -> Vec<Provider> {
        ["a", "b"]
            .into_iter()
            .map(|id| Provider::with_id(id.into(), id.into(), serde_json::json!({}), None))
            .collect()
    }
    fn choose(
        state: &Arc<Mutex<PoolScheduler>>,
        policy: &RoutingPolicy,
        app: &str,
        model: &str,
        generation: &str,
        session: Option<&str>,
        ready: Vec<Provider>,
    ) -> Selection {
        PoolScheduler::select(
            state,
            app,
            model,
            generation.into(),
            policy,
            session,
            ready,
            vec![],
        )
    }
    #[test]
    fn round_robin_priority_and_missing_session_have_distinct_behavior() {
        let state = Arc::new(Mutex::new(PoolScheduler::default()));
        let mut policy = RoutingPolicy::default();
        for expected in ["a", "b", "a"] {
            assert_eq!(
                choose(&state, &policy, "codex", "group/m", "v1", None, providers()).providers[0]
                    .id,
                expected
            );
        }
        policy.strategy = Strategy::Priority;
        policy.priority = vec!["b".into()];
        policy.session_affinity = true;
        for _ in 0..3 {
            let result = choose(&state, &policy, "codex", "group/m", "v1", None, providers());
            assert_eq!(result.providers[0].id, "b");
            assert_eq!(result.decision.affinity, "no_stable_session");
        }
    }
    #[test]
    fn affinity_is_scoped_invalidates_and_rejects_late_results() {
        let state = Arc::new(Mutex::new(PoolScheduler::default()));
        let policy = RoutingPolicy {
            session_affinity: true,
            ..Default::default()
        };
        let first = choose(
            &state,
            &policy,
            "codex",
            "group/m",
            "v1",
            Some("s"),
            providers(),
        );
        let next = choose(
            &state,
            &policy,
            "codex",
            "group/m",
            "v1",
            Some("s"),
            providers(),
        );
        assert_eq!(next.decision.affinity, "hit");
        assert_eq!(next.providers[0].id, "a");
        // Older requests cannot move a newer reservation after their own retry.
        first.binding.unwrap().result(Some("b"));
        assert_eq!(
            choose(
                &state,
                &policy,
                "codex",
                "group/m",
                "v1",
                Some("s"),
                providers()
            )
            .providers[0]
                .id,
            "a"
        );
        let changed = choose(
            &state,
            &policy,
            "codex",
            "group/m",
            "v2",
            Some("s"),
            providers(),
        );
        assert_eq!(changed.decision.affinity, "invalidated");
        assert_eq!(
            choose(
                &state,
                &policy,
                "claude",
                "group/m",
                "v2",
                Some("s"),
                providers()
            )
            .decision
            .affinity,
            "miss"
        );
        assert_eq!(
            choose(
                &state,
                &policy,
                "codex",
                "group/other",
                "v2",
                Some("s"),
                providers()
            )
            .decision
            .affinity,
            "miss"
        );
        let unavailable = choose(&state, &policy, "codex", "group/m", "v2", Some("s"), vec![]);
        assert_eq!(
            unavailable.decision.stop_reason.as_deref(),
            Some("no_eligible_provider")
        );
        changed.binding.unwrap().result(Some("a"));
        assert_eq!(
            choose(
                &state,
                &policy,
                "codex",
                "group/m",
                "v2",
                Some("s"),
                providers()
            )
            .decision
            .affinity,
            "miss"
        );
    }
    #[test]
    fn failed_and_expired_bindings_do_not_pin_the_next_request() {
        let state = Arc::new(Mutex::new(PoolScheduler::default()));
        let policy = RoutingPolicy {
            session_affinity: true,
            ..Default::default()
        };
        let first = choose(
            &state,
            &policy,
            "codex",
            "m",
            "v",
            Some("private-session"),
            providers(),
        );
        first.binding.unwrap().result(None);
        let next = choose(
            &state,
            &policy,
            "codex",
            "m",
            "v",
            Some("private-session"),
            providers(),
        );
        assert_eq!(next.providers[0].id, "b");
        assert_eq!(next.decision.affinity, "invalidated");
        assert!(!serde_json::to_string(&next.decision)
            .unwrap()
            .contains("private-session"));
        state
            .lock()
            .unwrap()
            .bindings
            .values_mut()
            .for_each(|entry| entry.touched -= Duration::from_secs(1801));
        assert_eq!(
            choose(
                &state,
                &policy,
                "codex",
                "m",
                "v",
                Some("private-session"),
                providers()
            )
            .decision
            .affinity,
            "miss"
        );
    }

    #[test]
    fn late_auth_failure_cannot_clear_a_new_configuration_binding() {
        let state = Arc::new(Mutex::new(PoolScheduler::default()));
        let policy = RoutingPolicy {
            session_affinity: true,
            ..Default::default()
        };
        let old = choose(&state, &policy, "codex", "m", "old", Some("s"), providers());
        let new = choose(&state, &policy, "codex", "m", "new", Some("s"), providers());
        old.binding.unwrap().reject_account(&new.providers[0].id);
        assert_eq!(
            choose(&state, &policy, "codex", "m", "new", Some("s"), providers())
                .decision
                .affinity,
            "hit"
        );
    }

    #[test]
    fn auth_failure_does_not_clear_another_sessions_new_credentials() {
        let state = Arc::new(Mutex::new(PoolScheduler::default()));
        let policy = RoutingPolicy {
            strategy: Strategy::Priority,
            session_affinity: true,
            ..Default::default()
        };
        let old = choose(
            &state,
            &policy,
            "codex",
            "m",
            "old",
            Some("old-session"),
            providers(),
        );
        let mut updated = providers();
        updated[0].settings_config = serde_json::json!({"auth":{"OPENAI_API_KEY":"new"}});
        choose(
            &state,
            &policy,
            "codex",
            "m",
            "new",
            Some("new-session"),
            updated.clone(),
        );
        old.binding.unwrap().reject_account("a");
        assert_eq!(
            choose(
                &state,
                &policy,
                "codex",
                "m",
                "new",
                Some("new-session"),
                updated
            )
            .decision
            .affinity,
            "hit"
        );
    }
}
