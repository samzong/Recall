use super::*;

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RetractionOutcome {
    Deleted,
    Anonymized,
    Pending,
    ActionRequired,
    Unconfirmed,
}

impl RetractionOutcome {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Deleted => "Team confirmed deletion.",
            Self::Anonymized => "Team anonymized the session. Maintainer action is pending.",
            Self::Pending => "Team delivery is pending.",
            Self::ActionRequired => "Run recall team status for next steps.",
            Self::Unconfirmed => "Team removal is unconfirmed.",
        }
    }
}

#[derive(Deserialize)]
struct RetractionReceipt {
    operation_id: String,
    outcome: RetractionOutcome,
}

pub(crate) fn retract_session(
    index_id: String,
    record: crate::db::team_store::Retraction,
) -> (&'static str, RetractionOutcome) {
    use RetractionOutcome::Unconfirmed;
    let Some(binary) = crate::extension::installed_extension_binary("team") else {
        return ("not_installed", Unconfirmed);
    };
    let operation_id = record.operation_id.clone();
    let request = TeamQueryRequest::DeliverRetraction { index_id, record };
    let Some(output) = invoke(binary, &request) else {
        return ("unreachable", Unconfirmed);
    };
    if let Ok(receipt) = serde_json::from_slice::<RetractionReceipt>(&output)
        && receipt.operation_id == operation_id
    {
        return ("notified", receipt.outcome);
    }
    match serde_json::from_slice::<TeamQueryResponse>(&output) {
        Ok(TeamQueryResponse::Hits { .. }) => ("notified", Unconfirmed),
        Ok(TeamQueryResponse::Error { error }) => (error.code.label(), Unconfirmed),
        Err(_) => ("unreachable", Unconfirmed),
    }
}
