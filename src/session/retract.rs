use super::*;

pub(super) fn cmd_session_retract(
    selector: &SessionSelector,
    format: SessionActionFormat,
) -> Result<()> {
    let store = Store::open()?;
    let sources = adapters::source_labels();
    let session = resolve_session_ref(&store, &sources, selector)?;
    let (index_id, record) = store
        .mark_session_retracted(&session.id)?
        .ok_or_else(|| anyhow::anyhow!("session not found: {}", session.id))?;
    let (team_status, outcome) = crate::team_federation::retract_session(index_id, record.clone());
    match format {
        SessionActionFormat::Text => {
            println!("Session {}. Excluded from Team uploads. {}", session.id, outcome.message());
        }
        SessionActionFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "session": session_ref_json(&session),
                "local_only": true,
                "team_status": team_status,
                "operation_id": record.operation_id,
                "team_outcome": outcome,
            }))?
        ),
    }
    Ok(())
}
