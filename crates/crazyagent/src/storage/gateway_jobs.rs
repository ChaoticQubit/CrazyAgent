use super::*;

pub(super) fn gateway_observe(
    db: &mut Connection,
    config: &EffectiveConfig,
    host: &HostStamp,
    observation: &Observation,
) -> Result<(), EngineError> {
    settings::ensure_clear(db)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    check_owner_host(&tx, host)?;
    model_gateway::observe(&tx, config, observation)?;
    tx.commit().map_err(error)
}

pub(super) fn gateway_connection_state(
    db: &mut Connection,
    config: &EffectiveConfig,
    host: &HostStamp,
    id: &CredentialRef,
) -> Result<ConnectionState, EngineError> {
    let tx = db.transaction().map_err(error)?;
    check_owner_host(&tx, host)?;
    let connection = config
        .settings
        .model_access
        .as_ref()
        .and_then(|catalog| {
            catalog
                .connections
                .iter()
                .find(|connection| &connection.id == id)
        })
        .ok_or_else(|| error("gateway_connection_missing"))?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| error("gateway_time_bounds"))?
        .as_millis();
    let now_ms = u64::try_from(now_ms)
        .ok()
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or_else(|| error("gateway_time_bounds"))?;
    let state = model_gateway::connection_state(&tx, connection, now_ms)?;
    tx.commit().map_err(error)?;
    Ok(state)
}
