//! Provider catalog reads and explicit native-file reconciliation.
use super::*;

impl ProviderService {
    /// Read the persisted snapshot without touching native files or writing rows.
    pub fn list(
        state: &AppState,
        app_type: AppType,
    ) -> Result<IndexMap<String, Provider>, AppError> {
        Ok(state.db.get_provider_rows(&app_type)?.readable)
    }

    /// Reconcile native files and return the refreshed catalog. This is a write use case.
    pub fn refresh(
        state: &AppState,
        app_type: AppType,
    ) -> Result<IndexMap<String, Provider>, AppError> {
        let _dataset = crate::dataset::read()?;
        if !app_type.has_native_provider_catalog() {
            return Self::list(state, app_type);
        }
        let _native_guard = lock_native_provider_operations(state, &app_type)?;
        if app_type == AppType::Dsh {
            // A profile can appear while CC Switch is running. Keep the provider list usable
            // when a native lock or an invalid profile prevents the initial sync; retry later.
            if let Err(error) = initialize_dsh_profiles(state) {
                log::warn!("Initializing DeepSeek Harness profiles failed: {error}");
            }
        }

        if matches!(app_type, AppType::Dsh) {
            let aggregation = crate::dsh_config::aggregation_attached()?;
            let mut saved = match state.db.get_all_providers(&app_type) {
                Ok(saved) => saved,
                // 有读不出来的行时不合并：按「库里没有」补存原生条目会盖掉那一行。
                Err(error) => {
                    log::warn!("Not merging native {app_type:?} providers: {error}");
                    return Ok(state.db.get_provider_rows(&app_type)?.readable);
                }
            };
            if aggregation {
                // The router readback validates every native copy and its restorability
                // before changing any saved row. A rejected refresh must leave the only
                // restoration source intact while the direct nodes are hidden.
                crate::block_on(crate::mode::controller::resync_route_locked(
                    state, &app_type,
                ))
                .map_err(AppError::Message)?;
                return state.db.get_all_providers(&app_type);
            }
            let native = crate::dsh_config::get_providers()?;
            let new_ids: std::collections::HashSet<_> = native
                .keys()
                .filter(|id| !saved.contains_key(*id))
                .cloned()
                .collect();
            for (id, config) in &native {
                if !saved.contains_key(id) {
                    let name = config.get("name").and_then(Value::as_str).unwrap_or(id);
                    saved.insert(
                        id.clone(),
                        Provider::with_id(id.clone(), name.into(), config.clone(), None),
                    );
                }
            }
            let mut changed = Vec::new();
            for (id, provider) in &mut saved {
                let mut needs_save = new_ids.contains(id);
                if let Some(config) = native.get(id) {
                    if let Some(name) = config.get("name").and_then(Value::as_str) {
                        if provider.name != name {
                            provider.name = name.into();
                            needs_save = true;
                        }
                    }
                    if provider.settings_config != *config {
                        provider.settings_config = config.clone();
                        needs_save = true;
                    }
                }
                let managed = native.contains_key(id);
                if Self::provider_live_config_managed(provider) != Some(managed) {
                    Self::set_provider_live_config_managed(provider, managed);
                    needs_save = true;
                }
                if needs_save {
                    changed.push(provider.clone());
                }
            }
            state.db.save_providers(&app_type, &changed)?;
            if !changed.is_empty() && crate::mode::current::is_proxy(&app_type)? {
                crate::block_on(crate::mode::controller::resync_route_locked(
                    state, &app_type,
                ))
                .map_err(AppError::Message)?;
            }
            return Ok(saved);
        }
        Ok(state.db.get_provider_rows(&app_type)?.readable)
    }
}
