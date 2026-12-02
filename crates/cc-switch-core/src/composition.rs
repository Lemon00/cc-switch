//! Assemble host capabilities around a weak reference to the application state.
use crate::{
    auth_state::OAuthStateProvider, events::EventSink, runtime_hooks::FrontendHooks,
    store::AppState,
};
use std::sync::Arc;

impl FrontendHooks {
    pub fn with_state(
        sink: Arc<dyn EventSink>,
        oauth: Arc<dyn OAuthStateProvider>,
        state: &AppState,
    ) -> Self {
        Self::with_state_and_tray(sink, oauth, None, state)
    }
    pub fn with_state_and_tray(
        sink: Arc<dyn EventSink>,
        oauth: Arc<dyn OAuthStateProvider>,
        tray_refresh: Option<Arc<dyn Fn() + Send + Sync>>,
        state: &AppState,
    ) -> Self {
        let failover = Arc::new(crate::services::failover::StateFailoverExecutor::new(
            state,
            sink.clone(),
            tray_refresh.clone(),
        ));
        Self {
            sink,
            oauth,
            tray_refresh,
            failover,
        }
    }
}
