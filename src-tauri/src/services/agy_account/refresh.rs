//! Per-account refresh coordination. Network waits never hold the account store.
use super::*;
use std::future::Future;

impl AgyAccountManager {
    pub(super) async fn refresh_account(
        &self,
        account_id: &str,
        rejected_token: Option<&str>,
    ) -> Result<String, AccountQuotaError> {
        self.refresh_account_with(account_id, rejected_token, |token| async move {
            oauth::refresh(&token).await
        })
        .await
    }

    async fn refresh_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.refresh_locks.lock().await;
        // Do not remove a lock with holders/waiters, including across remove/re-add.
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(account_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(account_id.to_string(), Arc::downgrade(&lock));
        lock
    }

    pub(super) async fn refresh_account_with<F, Fut>(
        &self,
        account_id: &str,
        rejected_token: Option<&str>,
        refresh: F,
    ) -> Result<String, AccountQuotaError>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<TokenResponse, AgyOAuthError>>,
    {
        let lock = self.refresh_lock(account_id).await;
        let _refresh = lock.lock().await;
        let credential = {
            let store = self.store.lock().await;
            let account = store
                .accounts
                .get(account_id)
                .ok_or(AccountQuotaError::NotFound)?;
            if account.requires_reauth {
                return Err(AccountQuotaError::NeedsReauth);
            }
            // A preceding refresh may already have supplied a usable replacement.
            // A 401 must still refresh if the cached token is the one just rejected.
            if let Some(token) = oauth::usable_access_token(&account.credential, TOKEN_MARGIN) {
                if Some(token) != rejected_token {
                    return Ok(token.to_string());
                }
            }
            account.credential.clone()
        };
        let token = refresh_token_of(&credential).ok_or(AccountQuotaError::NeedsReauth)?;
        let outcome = refresh(token.to_string()).await;
        let mut current = self.store.lock().await;
        let account = current
            .accounts
            .get(account_id)
            .ok_or(AccountQuotaError::NotFound)?;
        // Refresh tokens need not rotate: compare the complete credential so a
        // late success or invalid_grant cannot replace a newer keychain/login copy.
        if account.credential != credential || account.requires_reauth {
            if account.requires_reauth {
                return Err(AccountQuotaError::NeedsReauth);
            }
            return oauth::usable_access_token(&account.credential, TOKEN_MARGIN)
                .filter(|token| Some(*token) != rejected_token)
                .map(str::to_string)
                .ok_or_else(|| AccountQuotaError::Failed("账号凭据已更新，请重新查询额度".into()));
        }
        let tokens = match outcome {
            Ok(tokens) => Some(tokens),
            Err(AgyOAuthError::InvalidGrant) => None,
            Err(error) => return Err(AccountQuotaError::Failed(error.to_string())),
        };
        let mut next = current.clone();
        let account = next.accounts.get_mut(account_id).expect("account checked");
        let result = match tokens {
            Some(tokens) => {
                oauth::apply_refresh(&mut account.credential, &tokens);
                Ok(tokens.access_token)
            }
            None => {
                account.requires_reauth = true;
                Err(AccountQuotaError::NeedsReauth)
            }
        };
        self.persist(&next)
            .map_err(|error| AccountQuotaError::Failed(error.to_string()))?;
        *current = next;
        result
    }
}
