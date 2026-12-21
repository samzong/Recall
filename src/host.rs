use anyhow::{Result, ensure};
use rmcp::schemars;
use serde::{Deserialize, Serialize};

pub(crate) struct HostObservationState {
    host: Option<Host>,
    natives: std::collections::HashMap<String, NativeObservation>,
}

struct NativeObservation {
    session_id: String,
    confirmed: bool,
    location: Option<ObservedLocation>,
}

struct ObservedLocation {
    directory: Option<String>,
    source_file_path: Option<String>,
    observed_at: i64,
}

impl HostObservationState {
    pub(crate) fn load(
        conn: &rusqlite::Connection,
        source: &str,
        host: &Host,
        target: Option<&str>,
    ) -> Result<Self> {
        use rusqlite::OptionalExtension;
        let stored_host = conn
            .query_row("SELECT id, name, revision FROM hosts WHERE id = ?1", [&host.id], |row| {
                Ok(Host { id: row.get(0)?, name: row.get(1)?, revision: row.get(2)? })
            })
            .optional()?;
        let filter = if target.is_some() { "n.source_id = ?3" } else { "?3 IS NULL" };
        let mut stmt = conn.prepare(&format!(
            "SELECT n.source_id, n.session_id, n.confirmed, l.directory,
                    l.source_file_path, l.observed_at
             FROM native_bindings n LEFT JOIN session_locations l
               ON l.session_id = n.session_id AND l.host_id = ?2
             WHERE n.source = ?1 AND {filter}",
        ))?;
        let natives = stmt
            .query_map(rusqlite::params![source, host.id, target], |row| {
                let observed_at: Option<i64> = row.get(5)?;
                Ok((
                    row.get(0)?,
                    NativeObservation {
                        session_id: row.get(1)?,
                        confirmed: row.get(2)?,
                        location: observed_at
                            .map(|observed_at| {
                                Ok::<_, rusqlite::Error>(ObservedLocation {
                                    directory: row.get(3)?,
                                    source_file_path: row.get(4)?,
                                    observed_at,
                                })
                            })
                            .transpose()?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self { host: stored_host, natives })
    }

    pub(crate) fn record(
        &mut self,
        source_id: &str,
        location: Option<&(String, Location)>,
        confirm: bool,
    ) {
        let Some(native) = self.natives.get_mut(source_id) else {
            return;
        };
        native.confirmed |= confirm;
        if let Some((_, location)) = location {
            if self.host.as_ref().is_none_or(|host| location.host.revision > host.revision) {
                self.host = Some(location.host.clone());
            }
            if native.location.as_ref().is_none_or(|old| location.observed_at >= old.observed_at) {
                native.location = Some(ObservedLocation {
                    directory: location.directory.clone(),
                    source_file_path: location.source_file_path.clone(),
                    observed_at: location.observed_at,
                });
            }
        }
    }

    pub(crate) fn changed_location(
        &self,
        host: &Host,
        source_id: &str,
        directory: Option<&str>,
        source_file_path: Option<&str>,
        confirm: bool,
    ) -> Result<Option<(String, Location)>> {
        let Some(native) = self.natives.get(source_id) else {
            return Ok(None);
        };
        if !native.confirmed && !confirm {
            return Ok(None);
        }
        host.validate()?;
        let same_location = native.location.as_ref().filter(|location| {
            location.directory.as_deref() == directory
                && location.source_file_path.as_deref() == source_file_path
        });
        let same_host = self
            .host
            .as_ref()
            .is_some_and(|stored| stored.name == host.name && stored.revision >= host.revision);
        if same_host && same_location.is_some() {
            return Ok(None);
        }
        Ok(Some((
            native.session_id.clone(),
            Location {
                host: host.clone(),
                directory: directory.map(str::to_owned),
                source_file_path: source_file_path.map(str::to_owned),
                observed_at: same_location.map_or_else(
                    || jiff::Timestamp::now().as_millisecond(),
                    |location| location.observed_at,
                ),
            },
        )))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub(crate) struct Host {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub(crate) struct Location {
    pub(crate) host: Host,
    pub(crate) directory: Option<String>,
    pub(crate) source_file_path: Option<String>,
    pub(crate) observed_at: i64,
}

impl Host {
    pub(crate) fn validate(&self) -> Result<()> {
        uuid::Uuid::parse_str(&self.id)?;
        ensure!(
            !self.name.trim().is_empty()
                && self.name.chars().count() <= 80
                && !self.name.chars().any(char::is_control),
            "invalid host name"
        );
        ensure!((1..=i64::MAX as u64).contains(&self.revision), "invalid host revision");
        Ok(())
    }

    pub(crate) fn observe(
        &self,
        conn: &rusqlite::Connection,
        source: &str,
        source_id: &str,
    ) -> Result<()> {
        use rusqlite::OptionalExtension;
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let native: Option<(String, Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT s.id, s.directory, s.source_file_path FROM sessions s
             JOIN native_bindings n ON n.session_id = s.id
             WHERE n.source = ?1 AND n.source_id = ?2 AND n.confirmed = 1",
                rusqlite::params![source, source_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((session_id, directory, source_file_path)) = native {
            let observed_at = locations(&tx, &session_id)?
                .into_iter()
                .find(|location| {
                    location.host.id == self.id
                        && location.directory == directory
                        && location.source_file_path == source_file_path
                })
                .map_or_else(
                    || jiff::Timestamp::now().as_millisecond(),
                    |location| location.observed_at,
                );
            merge_location(
                &tx,
                &session_id,
                &Location { host: self.clone(), directory, source_file_path, observed_at },
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn merge_location(
    conn: &rusqlite::Connection,
    session_id: &str,
    location: &Location,
) -> Result<()> {
    location.host.validate()?;
    conn.execute(
        "INSERT INTO hosts(id, name, revision) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, revision = excluded.revision
         WHERE excluded.revision > hosts.revision",
        rusqlite::params![location.host.id, location.host.name, location.host.revision],
    )?;
    conn.execute(
        "INSERT INTO session_locations(session_id, host_id, directory, source_file_path, observed_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(session_id, host_id) DO UPDATE SET directory = excluded.directory,
             source_file_path = excluded.source_file_path, observed_at = excluded.observed_at
         WHERE excluded.observed_at >= session_locations.observed_at",
        rusqlite::params![session_id, location.host.id, location.directory, location.source_file_path, location.observed_at],
    )?;
    Ok(())
}

pub(crate) fn label(locations: &[Location]) -> String {
    if locations.is_empty() {
        return "unknown".to_string();
    }
    locations
        .iter()
        .map(|location| {
            let same_name = locations.iter().any(|other| {
                other.host.id != location.host.id && other.host.name == location.host.name
            });
            if same_name {
                format!(
                    "{} ({})",
                    location.host.name,
                    location.host.id.chars().take(8).collect::<String>()
                )
            } else {
                location.host.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn locations(
    conn: &rusqlite::Connection,
    session_id: &str,
) -> rusqlite::Result<Vec<Location>> {
    let mut stmt = conn.prepare(
        "SELECT h.id, h.name, h.revision, l.directory, l.source_file_path, l.observed_at
         FROM session_locations l JOIN hosts h ON h.id = l.host_id
         WHERE l.session_id = ?1 ORDER BY h.name, h.id",
    )?;
    stmt.query_map([session_id], |row| {
        Ok(Location {
            host: Host { id: row.get(0)?, name: row.get(1)?, revision: row.get(2)? },
            directory: row.get(3)?,
            source_file_path: row.get(4)?,
            observed_at: row.get(5)?,
        })
    })?
    .collect()
}

pub(crate) fn locations_batch(
    conn: &rusqlite::Connection,
    session_ids: &[&str],
) -> rusqlite::Result<std::collections::HashMap<String, Vec<Location>>> {
    let ids: Vec<_> = session_ids
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut locations: std::collections::HashMap<String, Vec<Location>> =
        std::collections::HashMap::new();
    for ids in ids.chunks(900) {
        let placeholders = std::iter::repeat_n("?", ids.len()).collect::<Vec<_>>().join(",");
        let mut stmt = conn.prepare(&format!(
            "SELECT l.session_id, h.id, h.name, h.revision, l.directory, l.source_file_path, l.observed_at
             FROM session_locations l JOIN hosts h ON h.id = l.host_id
             WHERE l.session_id IN ({placeholders}) ORDER BY l.session_id, h.name, h.id"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(ids), |row| {
            Ok((
                row.get::<_, String>(0)?,
                Location {
                    host: Host { id: row.get(1)?, name: row.get(2)?, revision: row.get(3)? },
                    directory: row.get(4)?,
                    source_file_path: row.get(5)?,
                    observed_at: row.get(6)?,
                },
            ))
        })?;
        for row in rows {
            let (id, location) = row?;
            locations.entry(id).or_default().push(location);
        }
    }
    Ok(locations)
}
