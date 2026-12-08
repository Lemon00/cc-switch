//! Restore notifications are checked by the process that owns the HTTP pools.
//! A failed reload must not forward new requests through the previous proxy.
use std::sync::{Arc, Mutex};

use crate::{database::Database, services::recovery};
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};

#[derive(Clone)]
pub(super) struct RestoreRuntime {
    db: Arc<Database>,
    generation: Arc<Mutex<String>>,
}

impl RestoreRuntime {
    pub fn new(db: Arc<Database>) -> Self {
        Self {
            db,
            generation: Arc::new(Mutex::new(recovery::generation())),
        }
    }

    fn refresh(&self) -> Result<(), String> {
        let mut applied = self.generation.lock().map_err(|error| error.to_string())?;
        let next = recovery::generation();
        if *applied != next {
            recovery::refresh_runtime(&self.db)?;
            *applied = next;
        }
        Ok(())
    }
}

pub(super) async fn refresh_before_request(
    State(runtime): State<RestoreRuntime>,
    request: Request,
    next: Next,
) -> Response {
    match tokio::task::spawn_blocking(move || runtime.refresh()).await {
        Ok(Ok(())) => next.run(request).await,
        _ => (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({"error": {
            "type": "restored_configuration_unavailable",
            "message": "Restored runtime configuration could not be loaded; fix the configuration and retry."
        }}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn failed_reload_is_retried_without_acknowledging_the_generation() {
        let _home = crate::test_support::TestHome::new();
        struct RuntimeGuard(Option<String>, log::LevelFilter);
        impl Drop for RuntimeGuard {
            fn drop(&mut self) {
                crate::proxy::http_client::apply_proxy(self.0.as_deref()).unwrap();
                log::set_max_level(self.1);
            }
        }
        let _runtime = RuntimeGuard(
            crate::proxy::http_client::get_current_proxy_url(),
            log::max_level(),
        );
        let db = Arc::new(Database::memory().unwrap());
        let runtime = RestoreRuntime::new(db.clone());
        let path = crate::config::get_app_config_dir().join("restore-generation");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let generation = uuid::Uuid::new_v4().to_string();
        std::fs::write(path, &generation).unwrap();
        db.set_global_proxy_url(Some("invalid://proxy")).unwrap();
        assert!(runtime.refresh().is_err());
        assert_ne!(*runtime.generation.lock().unwrap(), generation);
        db.set_global_proxy_url(None).unwrap();
        runtime.refresh().unwrap();
        assert_eq!(*runtime.generation.lock().unwrap(), generation);
    }
}
