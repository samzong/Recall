use anyhow::Result;
use chrono::{Datelike, Local};

use super::{UsageReport, UsageReportAccumulator, local_datetime};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;

pub(super) fn report(
    store: &Store,
    sources: Option<&[String]>,
    project: Option<&str>,
    year: i32,
) -> Result<UsageReport> {
    let scope = project.map(|p| store.resolve_cli_project_selector(p)).transpose()?;
    let ids = match &scope {
        None | Some(ProjectScope::Global) => None,
        Some(scope) => Some(store.session_ids_in_scope(scope)?),
    };
    let mut acc = UsageReportAccumulator::new(Local::now().date_naive());
    store.fold_usage_slices_after(sources, None, (), |(), slice| {
        if local_datetime(slice.timestamp).year() == year
            && ids.as_ref().is_none_or(|ids| ids.contains(&slice.session_id))
        {
            acc.add_slice(&slice);
        }
    })?;
    let mut report = acc.finish();
    report.scope = scope.map(|s| s.envelope());
    Ok(report)
}
