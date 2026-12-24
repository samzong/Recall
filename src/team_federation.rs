use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::host::{Host, Location};
use crate::types::{Message, Role, Session};

mod retraction;
pub(crate) use retraction::{RetractionOutcome, retract_session};

const QUERY_TIMEOUT: Duration = Duration::from_millis(800);
const QUERY_STDOUT_BYTES: usize = 2 * 1024 * 1024;
const GET_SESSION_TIMEOUT: Duration = Duration::from_secs(35);
const GET_SESSION_STDOUT_BYTES: usize = 136 * 1024 * 1024 + 1;
const TEAM_HOST_ID: &str = "team";

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub(crate) enum TeamQueryRequest {
    SearchSessions {
        query: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        repo_remote: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    SearchMessages {
        query: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    ListSessions {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo_remote: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    GetSession {
        session_id: String,
    },
    FileHistory {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        repo_remote: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    DeliverRetraction {
        index_id: String,
        #[serde(flatten)]
        record: crate::db::team_store::Retraction,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct TeamMessage {
    pub(crate) seq: u32,
    pub(crate) role: String,
    #[serde(default)]
    pub(crate) timestamp: Option<i64>,
    pub(crate) content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct TeamHit {
    pub(crate) session_id: String,
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) excerpt: Option<String>,
    #[serde(default)]
    pub(crate) author: Option<String>,
    #[serde(default)]
    pub(crate) outcome_badge: Option<String>,
    #[serde(default)]
    pub(crate) web_url: Option<String>,
    #[serde(default)]
    pub(crate) repo_remote: Option<String>,
    #[serde(default)]
    pub(crate) source_id: Option<String>,
    #[serde(default)]
    pub(crate) started_at: Option<i64>,
    #[serde(default)]
    pub(crate) updated_at: Option<i64>,
    #[serde(default)]
    pub(crate) message_seq: Option<u32>,
    #[serde(default)]
    pub(crate) role: Option<String>,
    #[serde(default)]
    pub(crate) event_kind: Option<String>,
    #[serde(default)]
    pub(crate) event_target: Option<String>,
    #[serde(default)]
    pub(crate) event_seq: Option<u32>,
    #[serde(default)]
    pub(crate) messages: Vec<TeamMessage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TeamErrorCode {
    NotConfigured,
    Offline,
    AccountRevoked,
    ProjectRevoked,
    InvalidRequest,
}

impl TeamErrorCode {
    fn label(self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Offline => "offline",
            Self::AccountRevoked => "account_revoked",
            Self::ProjectRevoked => "project_revoked",
            Self::InvalidRequest => "invalid_request",
        }
    }
}

#[derive(Debug, Deserialize)]
struct TeamQueryError {
    code: TeamErrorCode,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TeamQueryResponse {
    Hits { hits: Vec<TeamHit> },
    Error { error: TeamQueryError },
}

#[derive(Debug, Default)]
pub(crate) struct TeamAnswer {
    pub(crate) hits: Vec<TeamHit>,
    pub(crate) notice: Option<String>,
}

impl TeamAnswer {
    pub(crate) fn emit_notice(&self) {
        if let Some(notice) = &self.notice {
            eprintln!("{notice}");
        }
    }
}

pub(crate) fn is_installed() -> bool {
    crate::extension::installed_extension_binary("team").is_some()
}

pub(crate) fn query(request: &TeamQueryRequest) -> TeamAnswer {
    let Some(binary) = crate::extension::installed_extension_binary("team") else {
        return TeamAnswer::default();
    };
    query_with_binary(binary, request)
}

fn query_with_binary(binary: PathBuf, request: &TeamQueryRequest) -> TeamAnswer {
    let Some(output) = invoke(binary, request) else {
        return TeamAnswer::default();
    };
    interpret(&output)
}

fn interpret(output: &[u8]) -> TeamAnswer {
    match serde_json::from_slice::<TeamQueryResponse>(output) {
        Ok(TeamQueryResponse::Hits { hits }) => TeamAnswer { hits, notice: None },
        Ok(TeamQueryResponse::Error { error }) => {
            let notice = match error.code {
                TeamErrorCode::NotConfigured | TeamErrorCode::InvalidRequest => None,
                TeamErrorCode::Offline => {
                    Some("Recall Team is offline; showing local results only.".to_string())
                }
                TeamErrorCode::AccountRevoked | TeamErrorCode::ProjectRevoked => {
                    let detail = if error.message.is_empty() {
                        "Team access was revoked.".to_string()
                    } else {
                        error.message
                    };
                    Some(format!("Recall Team: {detail}"))
                }
            };
            TeamAnswer { hits: Vec::new(), notice }
        }
        Err(_) => TeamAnswer::default(),
    }
}

fn invoke(binary: PathBuf, request: &TeamQueryRequest) -> Option<Vec<u8>> {
    let payload = serde_json::to_vec(request).ok()?;
    let (max_bytes, timeout) = match request {
        TeamQueryRequest::GetSession { .. } => (GET_SESSION_STDOUT_BYTES, GET_SESSION_TIMEOUT),
        TeamQueryRequest::DeliverRetraction { .. } => (QUERY_STDOUT_BYTES, Duration::from_secs(10)),
        _ => (QUERY_STDOUT_BYTES, QUERY_TIMEOUT),
    };
    let delivery = matches!(request, TeamQueryRequest::DeliverRetraction { .. });
    std::thread::spawn(move || {
        let runtime =
            tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build().ok()?;
        runtime.block_on(run_child(binary, payload, max_bytes, timeout, delivery))
    })
    .join()
    .ok()
    .flatten()
}

async fn run_child(
    binary: PathBuf,
    payload: Vec<u8>,
    max_bytes: usize,
    timeout: Duration,
    delivery: bool,
) -> Option<Vec<u8>> {
    let mut command = tokio::process::Command::new(binary);
    if delivery {
        command.env("RECALL_BIN", std::env::current_exe().ok()?);
    }
    let mut child = command
        .arg("--recall-team-query")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let exchange = async {
        let write = async {
            drop(stdin.write_all(&payload).await);
            drop(stdin);
        };
        let read = async {
            let mut buffer = Vec::new();
            let mut reader = stdout.take(max_bytes as u64 + 1);
            reader.read_to_end(&mut buffer).await.ok()?;
            (buffer.len() <= max_bytes).then_some(buffer)
        };
        tokio::join!(write, read).1
    };
    let completed = async {
        let output = exchange.await?;
        let status = child.wait().await;
        (!delivery || status.ok()?.success()).then_some(output)
    };
    if let Ok(Some(output)) = tokio::time::timeout(timeout, completed).await {
        Some(output)
    } else {
        drop(child.kill().await);
        drop(child.wait().await);
        None
    }
}

pub(crate) fn search_sessions(
    query_text: &str,
    source: Option<&str>,
    repo_remote: Option<&str>,
    limit: u32,
) -> TeamAnswer {
    query(&TeamQueryRequest::SearchSessions {
        query: query_text.to_string(),
        source: source.map(str::to_string),
        repo_remote: repo_remote.map(str::to_string),
        limit: Some(limit),
    })
}

pub(crate) fn list_sessions(repo_remote: Option<&str>, limit: u32) -> TeamAnswer {
    query(&TeamQueryRequest::ListSessions {
        repo_remote: repo_remote.map(str::to_string),
        author: None,
        limit: Some(limit),
    })
}

pub(crate) fn search_messages(
    query_text: &str,
    session_id: Option<&str>,
    limit: u32,
) -> TeamAnswer {
    query(&TeamQueryRequest::SearchMessages {
        query: query_text.to_string(),
        session_id: session_id.map(str::to_string),
        limit: Some(limit),
    })
}

pub(crate) fn file_history(path: &str, repo_remote: Option<&str>, limit: u32) -> TeamAnswer {
    query(&TeamQueryRequest::FileHistory {
        path: path.to_string(),
        repo_remote: repo_remote.map(str::to_string),
        limit: Some(limit),
    })
}

pub(crate) fn get_session(session_id: &str) -> Option<(TeamHit, TeamAnswer)> {
    let mut answer = query(&TeamQueryRequest::GetSession { session_id: session_id.to_string() });
    let position = answer.hits.iter().position(|hit| hit.session_id == session_id)?;
    let hit = answer.hits.swap_remove(position);
    Some((hit, answer))
}

impl TeamHit {
    pub(crate) fn display_author(&self) -> String {
        match self.author.as_deref().filter(|author| !author.is_empty()) {
            Some(author) => format!("team:{author}"),
            None => "team".to_string(),
        }
    }

    pub(crate) fn to_session(&self) -> Session {
        Session {
            id: self.session_id.clone(),
            source: self.source.clone(),
            source_id: self.source_id.clone().unwrap_or_else(|| self.session_id.clone()),
            title: self.title.clone().unwrap_or_else(|| "(untitled team session)".to_string()),
            directory: None,
            repo_remote: self.repo_remote.clone(),
            repo_slug: None,
            repo_name: None,
            started_at: self.started_at.unwrap_or(0),
            updated_at: self.updated_at,
            message_count: if self.messages.is_empty() {
                u32::from(self.excerpt.is_some())
            } else {
                u32::try_from(self.messages.len()).unwrap_or(u32::MAX)
            },
            entrypoint: None,
            custom_title: None,
            summary: self.excerpt.clone(),
            duration_minutes: None,
            source_file_path: None,
            is_import: true,
            locations: vec![Location {
                host: Host {
                    id: TEAM_HOST_ID.to_string(),
                    name: self.display_author(),
                    revision: 0,
                },
                directory: None,
                source_file_path: None,
                observed_at: 0,
            }],
            alternative_versions: 0,
        }
    }

    pub(crate) fn to_messages(&self) -> Vec<Message> {
        if self.messages.is_empty() {
            return self
                .excerpt
                .iter()
                .map(|excerpt| Message {
                    session_id: self.session_id.clone(),
                    role: Role::Assistant,
                    content: excerpt.clone(),
                    timestamp: self.started_at,
                    seq: 0,
                    ..Default::default()
                })
                .collect();
        }
        self.messages
            .iter()
            .map(|message| Message {
                session_id: self.session_id.clone(),
                role: message.role.parse().unwrap_or(Role::User),
                content: message.content.clone(),
                timestamp: message.timestamp,
                seq: message.seq,
                ..Default::default()
            })
            .collect()
    }
}

pub(crate) fn scope_repo_remote(scope: &crate::project_scope::ProjectScope) -> Option<&str> {
    match scope {
        crate::project_scope::ProjectScope::Repository { .. } => scope.value(),
        _ => None,
    }
}

pub(crate) fn filter_hits_for_scope(
    scope: &crate::project_scope::ProjectScope,
    hits: Vec<TeamHit>,
) -> Vec<TeamHit> {
    if !matches!(scope, crate::project_scope::ProjectScope::Group { .. }) {
        return hits;
    }
    hits.into_iter()
        .filter(|hit| {
            let Some(remote) = hit.repo_remote.as_deref() else {
                return false;
            };
            let identity = crate::repo_identity::normalize_remote_url(remote).or_else(|| {
                remote.split_once('/').map(|(_, slug)| crate::repo_identity::RepoIdentity {
                    remote: remote.to_string(),
                    slug: slug.to_string(),
                    name: slug.rsplit('/').next().unwrap_or(slug).to_string(),
                })
            });
            scope.matches(crate::project_scope::SessionScopeFields::new(None, identity.as_ref()))
        })
        .collect()
}

pub(crate) fn interleave<T>(local: Vec<T>, team: Vec<T>) -> Vec<T> {
    let mut merged = Vec::with_capacity(local.len() + team.len());
    let mut team = team.into_iter();
    for (index, item) in local.into_iter().enumerate() {
        merged.push(item);
        if (index + 1) % 3 == 0
            && let Some(hit) = team.next()
        {
            merged.push(hit);
        }
    }
    merged.extend(team);
    merged
}

pub(crate) fn is_team_session(session: &Session) -> bool {
    session.locations.iter().any(|location| location.host.id == TEAM_HOST_ID)
}

pub(crate) fn preview_messages(session: &Session) -> Vec<Message> {
    if !is_team_session(session) {
        return Vec::new();
    }
    session
        .summary
        .iter()
        .map(|summary| Message {
            session_id: session.id.clone(),
            role: Role::Assistant,
            content: summary.clone(),
            timestamp: Some(session.started_at),
            seq: 0,
            ..Default::default()
        })
        .collect()
}

pub(crate) fn merge_unseen(local_ids: &[&str], hits: Vec<TeamHit>) -> Vec<TeamHit> {
    let mut seen: std::collections::HashSet<String> =
        local_ids.iter().map(std::string::ToString::to_string).collect();
    hits.into_iter().filter(|hit| seen.insert(hit.session_id.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn script(dir: &std::path::Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("recall-team");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    fn search() -> TeamQueryRequest {
        TeamQueryRequest::SearchSessions {
            query: "idempotency".into(),
            source: None,
            repo_remote: None,
            limit: Some(5),
        }
    }

    #[test]
    #[cfg(unix)]
    fn subprocess_hits_round_trip_and_receive_the_request_on_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("seen.json");
        let binary = script(
            dir.path(),
            &format!(
                "cat > {}\nprintf '%s' '{{\"hits\":[{{\"session_id\":\"t1\",\"source\":\"codex\"}}]}}'",
                seen.display()
            ),
        );
        let answer = query_with_binary(binary, &search());
        assert_eq!(answer.hits.len(), 1);
        let request = std::fs::read_to_string(seen).unwrap();
        assert!(request.contains("\"operation\":\"search_sessions\""), "{request}");
    }

    #[test]
    #[cfg(unix)]
    fn slow_subprocess_is_killed_within_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let binary = script(
            dir.path(),
            &format!("sleep 3\ntouch {}\nprintf '{{\"hits\":[]}}'", marker.display()),
        );
        let started = std::time::Instant::now();
        let answer = query_with_binary(binary, &search());
        assert!(started.elapsed() < Duration::from_millis(1_800), "{:?}", started.elapsed());
        assert!(answer.hits.is_empty());
        std::thread::sleep(Duration::from_millis(3_300));
        assert!(!marker.exists());
    }

    #[test]
    #[cfg(unix)]
    fn revoked_answer_drops_hits_and_reports_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(
            dir.path(),
            "cat >/dev/null\nprintf '%s' '{\"error\":{\"code\":\"account_revoked\",\"message\":\"Account disabled.\"}}'",
        );
        let answer = query_with_binary(binary, &search());
        assert!(answer.hits.is_empty());
        assert_eq!(answer.notice.as_deref(), Some("Recall Team: Account disabled."));
    }

    #[test]
    #[cfg(unix)]
    fn oversized_output_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let binary = script(dir.path(), "cat >/dev/null\nyes a | head -c 3000000");
        let started = std::time::Instant::now();
        assert!(query_with_binary(binary, &search()).hits.is_empty());
        assert!(started.elapsed() < Duration::from_millis(1_800), "{:?}", started.elapsed());
    }

    #[test]
    fn minimal_hit_and_full_hit_parse() {
        let minimal = br#"{"hits":[{"session_id":"s1","source":"codex"}]}"#;
        let answer = interpret(minimal);
        assert_eq!(answer.hits.len(), 1);
        assert_eq!(answer.hits[0].to_session().title, "(untitled team session)");
        let full = br#"{"hits":[{"session_id":"s2","source":"codex","author":"ana","title":"T","excerpt":"e","messages":[{"seq":1,"role":"assistant","content":"hi"}]}]}"#;
        let hit = &interpret(full).hits[0];
        assert_eq!(hit.to_session().locations[0].host.name, "team:ana");
        assert_eq!(hit.to_messages().len(), 1);
    }

    #[test]
    fn errors_map_to_notices_without_hits() {
        let revoked =
            br#"{"error":{"code":"project_revoked","message":"Removed from project acme/api."}}"#;
        let answer = interpret(revoked);
        assert!(answer.hits.is_empty());
        assert_eq!(answer.notice.as_deref(), Some("Recall Team: Removed from project acme/api."));
        let silent = br#"{"error":{"code":"not_configured","message":"x"}}"#;
        assert!(interpret(silent).notice.is_none());
        assert!(interpret(b"garbage").notice.is_none());
    }

    #[test]
    fn interleave_places_one_team_hit_after_three_local_hits() {
        let merged = interleave(vec!["L0", "L1", "L2", "L3", "L4"], vec!["T0", "T1"]);
        assert_eq!(merged, vec!["L0", "L1", "L2", "T0", "L3", "L4", "T1"]);
        assert_eq!(interleave(Vec::<&str>::new(), vec!["T0"]), vec!["T0"]);
    }

    #[test]
    fn local_ids_win_over_team_hits() {
        let hits = vec![
            TeamHit { session_id: "a".into(), source: "x".into(), ..Default::default() },
            TeamHit { session_id: "b".into(), source: "x".into(), ..Default::default() },
            TeamHit { session_id: "b".into(), source: "x".into(), ..Default::default() },
        ];
        let merged = merge_unseen(&["a"], hits);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].session_id, "b");
    }
}
