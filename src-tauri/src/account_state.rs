//! Managed desktop authentication handles shared by commands and desktop services.
use crate::{
    proxy::providers::codex_oauth_auth::CodexOAuthManager, services::agy_account::AgyAccountManager,
};
use std::sync::Arc;

pub struct CodexOAuthState(pub Arc<CodexOAuthManager>);
pub struct AgyAccountState(pub Arc<AgyAccountManager>);
