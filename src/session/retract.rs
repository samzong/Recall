use super::*;

pub(super) fn cmd_session_retract(
    selector: &SessionSelector,
    format: SessionActionFormat,
) -> Result<()> {
    let store = Store::open()?;
    let sources = adapters::source_labels();
    let session = resolve_session_ref(&store, &sources, selector)?;
    store.mark_session_retracted(&session.id)?;
    let team_status = crate::team_federation::retract_session(&session.id);
    match format {
        SessionActionFormat::Text => {
            println!("Retracted session {} (local-only; excluded from team sync).", session.id);
            if team_status != "notified" && team_status != "not_installed" {
                eprintln!("Team service status: {team_status}");
            }
        }
        SessionActionFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "session": session_ref_json(&session),
                "local_only": true,
                "team_status": team_status,
            }))?
        ),
    }
    Ok(())
}
