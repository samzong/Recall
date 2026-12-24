use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use ring::digest::{self, Context, SHA256};
use serde::{Deserialize, Serialize};

use super::{
    CodexUsageTotals, CodexUserDedup, ParentLink, PendingCompactionUsage, RawMessage, RolloutUsage,
    ThreadRole,
};
use crate::types::ExcludedCodexUsage;

const MIN_BYTES: u64 = 1024 * 1024;
const MAX_STATE: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct RolloutCache {
    pub(crate) previous: HashMap<String, CachedRollout>,
    pub(crate) pending: RefCell<Option<RolloutUpdate>>,
}

pub(crate) struct CachedRollout {
    pub(crate) blob: Vec<u8>,
    pub(crate) files_current: Box<dyn Fn() -> bool>,
}

#[derive(Default)]
pub(crate) struct RolloutUpdate {
    pub(crate) previous: Option<(usize, Vec<u8>)>,
    pub(crate) next: Option<Vec<u8>>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct State {
    pub(super) meta_id: Option<String>,
    pub(super) meta_cwd: Option<String>,
    pub(super) event_cwd: Option<String>,
    pub(super) meta_timestamp: Option<i64>,
    pub(super) seen_matching_meta: bool,
    pub(super) seen_primary_session_meta: bool,
    pub(super) topology: (Option<ThreadRole>, Vec<ParentLink>, Option<String>),
    pub(super) messages: Vec<RawMessage>,
    pub(super) usage: RolloutUsage,
    pub(super) excluded_codex_usage: Vec<ExcludedCodexUsage>,
    pub(super) provider: Option<String>,
    pub(super) last_visible_message_seq: Option<u32>,
    pub(super) user_dedup: CodexUserDedup,
    pub(super) previous_totals: Option<CodexUsageTotals>,
    pub(super) pending_compaction: Option<PendingCompactionUsage>,
    pub(super) compacted_since_record: bool,
    #[serde(default)]
    pub(super) current_turn_id: Option<String>,
    #[serde(default)]
    pub(super) parent_action_ids: Vec<Option<String>>,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    signature: String,
    path: PathBuf,
    bytes: u64,
    lines: usize,
    events: usize,
    digest: [u8; 32],
    state: State,
}

impl Checkpoint {
    fn decode(blob: &[u8], path: &Path, length: u64) -> Option<Self> {
        let (digest, body) = blob.split_at_checked(32)?;
        if digest::digest(&SHA256, body).as_ref() != digest {
            return None;
        }
        let raw = zstd::bulk::decompress(body, MAX_STATE).ok()?;
        let saved: Self = serde_json::from_slice(&raw).ok()?;
        (saved.signature == super::scan_parser_signature()
            && saved.path == path
            && saved.bytes < length
            && saved.events > 0)
            .then_some(saved)
    }

    fn encode(&self) -> Option<Vec<u8>> {
        let raw = serde_json::to_vec(self).ok()?;
        if raw.len() > MAX_STATE {
            return None;
        }
        let body = zstd::bulk::compress(&raw, 1).ok()?;
        let mut blob = digest::digest(&SHA256, &body).as_ref().to_vec();
        blob.extend(body);
        Some(blob)
    }
}

pub(super) struct Prefix {
    hash: Context,
    bytes: u64,
    complete: bool,
    pub(super) lines: usize,
    pub(super) events: usize,
    pub(super) enabled: bool,
}

impl Default for Prefix {
    fn default() -> Self {
        Self {
            hash: Context::new(&SHA256),
            bytes: 0,
            complete: false,
            lines: 0,
            events: 0,
            enabled: false,
        }
    }
}

impl Prefix {
    pub(super) fn open(
        &mut self,
        path: &Path,
        id: &str,
        cache: &RolloutCache,
    ) -> io::Result<(File, State)> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        self.enabled = length >= MIN_BYTES && !path.is_symlink();
        if self.enabled
            && let Some(input) = cache.previous.get(id)
            && let Some(saved) = Checkpoint::decode(&input.blob, path, length)
        {
            let mut buf = vec![0u8; 65536];
            while self.bytes < saved.bytes {
                let size =
                    usize::try_from(saved.bytes - self.bytes).unwrap_or(usize::MAX).min(buf.len());
                file.read_exact(&mut buf[..size])?;
                self.update(&buf[..size]);
            }
            if self.complete
                && self.hash.clone().finish().as_ref() == saved.digest
                && (input.files_current)()
            {
                self.events = saved.events;
                self.lines = saved.lines;
                cache.pending.borrow_mut().replace(RolloutUpdate {
                    previous: Some((saved.events, input.blob.clone())),
                    next: None,
                });
                let mut state = saved.state;
                for (link, action_id) in
                    state.topology.1.iter_mut().zip(state.parent_action_ids.drain(..))
                {
                    link.parent_action_id = action_id;
                }
                return Ok((file, state));
            }
            file.rewind()?;
            *self = Self { enabled: true, ..Self::default() };
        }
        Ok((file, State::default()))
    }

    fn update(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.hash.update(bytes);
            self.bytes += bytes.len() as u64;
            self.complete = bytes.last() == Some(&b'\n');
        }
    }

    pub(super) fn finish(
        self,
        path: &Path,
        cache: &RolloutCache,
        lines: usize,
        events: usize,
        mut state: State,
    ) -> State {
        if !self.enabled
            || !self.complete
            || events == 0
            || state.meta_timestamp.is_none()
            || state.messages.is_empty()
            || state
                .topology
                .2
                .as_deref()
                .is_some_and(|title| crate::ephemeral::strip_ephemeral_no_ingest(title) != title)
            || state
                .messages
                .iter()
                .any(|m| crate::ephemeral::strip_ephemeral_no_ingest(&m.content) != m.content)
        {
            return state;
        }
        let Ok(digest) = self.hash.finish().as_ref().try_into() else {
            return state;
        };
        state.parent_action_ids =
            state.topology.1.iter().map(|link| link.parent_action_id.clone()).collect();
        let saved = Checkpoint {
            signature: super::scan_parser_signature(),
            path: path.to_owned(),
            bytes: self.bytes,
            lines,
            events,
            digest,
            state,
        };
        cache.pending.borrow_mut().get_or_insert_with(Default::default).next = saved.encode();
        saved.state
    }
}

pub(super) struct Reader<'a>(pub(super) File, pub(super) &'a mut Prefix);
impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }
}
