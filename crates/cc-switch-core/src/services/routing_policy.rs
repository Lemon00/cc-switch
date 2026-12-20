//! Versioned aggregation policy shared by desktop, CLI and the request router.
use crate::{database::Database, AppType};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    #[default]
    RoundRobin,
    Priority,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutingPolicy {
    pub schema_version: u32,
    #[serde(default)]
    pub strategy: Strategy,
    #[serde(default)]
    pub session_affinity: bool,
    /// Explicit account order; unlisted members keep their catalog order.
    #[serde(default)]
    pub priority: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicyView {
    #[serde(flatten)]
    pub policy: RoutingPolicy,
    pub revision: String,
}

fn revision(db: &Database, app: &AppType, raw: &Option<String>) -> String {
    crate::proxy::routing_decision::fingerprint(&(
        app,
        raw,
        db.route_revision(app),
        super::recovery::generation(),
    ))
}

pub fn view(db: &Database, app: &AppType) -> Result<PolicyView, String> {
    let raw = db.get_setting(&key(app)?).map_err(|e| e.to_string())?;
    let policy = raw
        .as_ref()
        .map(|s| serde_json::from_str::<RoutingPolicy>(s).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or_default();
    validate(&policy)?;
    Ok(PolicyView {
        policy,
        revision: revision(db, app, &raw),
    })
}

pub fn save_checked(
    db: &Database,
    app: &AppType,
    policy: &RoutingPolicy,
    expected_revision: &str,
) -> Result<(), String> {
    let _dataset = crate::dataset::read().map_err(|e| e.to_string())?;
    let key = key(app)?;
    let raw = db.get_setting(&key).map_err(|e| e.to_string())?;
    if revision(db, app, &raw) != expected_revision {
        return Err("Policy or restored configuration changed; refresh before saving".into());
    }
    validate_providers(db, app, policy)?;
    db.set_setting_if_unchanged(
        &key,
        &serde_json::to_string(policy).map_err(|e| e.to_string())?,
        raw.as_deref(),
    )
    .map_err(|e| e.to_string())
}

impl Default for RoutingPolicy {
    fn default() -> Self {
        Self {
            schema_version: 1,
            strategy: Strategy::RoundRobin,
            session_affinity: false,
            priority: vec![],
        }
    }
}

fn key(app: &AppType) -> Result<String, String> {
    if !app.supports_stack() {
        return Err("This client does not support aggregation".into());
    }
    Ok(format!("aggregation_policy_{}", app.as_str()))
}

pub fn get(db: &Database, app: &AppType) -> Result<RoutingPolicy, String> {
    let policy = db
        .get_setting(&key(app)?)
        .map_err(|e| e.to_string())?
        .map(|raw| {
            serde_json::from_str::<RoutingPolicy>(&raw).map_err(|_| {
                "Unrecognized aggregation policy; update or reset it explicitly".to_string()
            })
        })
        .transpose()?
        .unwrap_or_default();
    validate(&policy)?;
    Ok(policy)
}

fn validate(policy: &RoutingPolicy) -> Result<(), String> {
    if policy.schema_version != 1 {
        return Err("Unsupported aggregation policy version".into());
    }
    let mut seen = std::collections::HashSet::new();
    if policy.priority.len() > 1024
        || policy
            .priority
            .iter()
            .any(|id| id.is_empty() || !seen.insert(id))
    {
        return Err("Priority must contain unique provider IDs (at most 1024)".into());
    }
    Ok(())
}

pub fn save(db: &Database, app: &AppType, policy: &RoutingPolicy) -> Result<(), String> {
    let key = key(app)?;
    validate_providers(db, app, policy)?;
    db.set_setting(
        &key,
        &serde_json::to_string(policy).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

fn validate_providers(db: &Database, app: &AppType, policy: &RoutingPolicy) -> Result<(), String> {
    validate(policy)?;
    for id in &policy.priority {
        let provider = db
            .get_provider_by_id(id, app)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Unknown provider: {id}"))?;
        if !crate::proxy::provider_router::provider_supports_failover(app, &provider) {
            return Err("Official accounts cannot join an API-key retry chain".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_defaults_and_unknown_policy_are_explicit() {
        let db = Database::memory().unwrap();
        assert_eq!(get(&db, &AppType::Codex).unwrap(), RoutingPolicy::default());
        db.set_setting(
            &key(&AppType::Codex).unwrap(),
            r#"{"schemaVersion":2,"strategy":"priority"}"#,
        )
        .unwrap();
        assert!(get(&db, &AppType::Codex).is_err());
        assert_eq!(
            get(&db, &AppType::OpenCode).unwrap(),
            RoutingPolicy::default()
        );
        assert!(validate(&RoutingPolicy {
            priority: vec!["a".into(), "a".into()],
            ..Default::default()
        })
        .is_err());
    }
    #[test]
    fn policy_editor_rejects_late_saves_after_writes_or_restore() {
        let db = Database::memory().unwrap();
        let first = view(&db, &AppType::Codex).unwrap();
        let next = RoutingPolicy {
            session_affinity: true,
            ..Default::default()
        };
        save_checked(&db, &AppType::Codex, &next, &first.revision).unwrap();
        assert!(save_checked(&db, &AppType::Codex, &first.policy, &first.revision).is_err());
        let before_restore = view(&db, &AppType::Codex).unwrap();
        db.invalidate_state_after_replacement();
        assert!(save_checked(&db, &AppType::Codex, &next, &before_restore.revision).is_err());
        assert_eq!(get(&db, &AppType::Codex).unwrap(), next);
    }
}
