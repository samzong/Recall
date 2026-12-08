use super::*;

const REMOTE_FULL_SCAN_KEY: &str = "remote_full_scan";
const REMOTE_FULL_SCAN_INTERVAL_MS: i64 = 86_400_000;

impl Store {
    pub(crate) fn rotate_remote_epoch(&self) -> Result<String> {
        let epoch = uuid::Uuid::new_v4().to_string();
        let tx = self.conn.unchecked_transaction()?;
        self.mark_sync_state("remote_epoch", &epoch)?;
        tx.execute(
            "DELETE FROM sync_state WHERE key IN ('remote_connection', ?1)",
            [REMOTE_FULL_SCAN_KEY],
        )?;
        tx.execute("UPDATE sync_revisions SET payload_state='FULL_UNCONFIRMED' WHERE payload_state='FULL_ACKED'",[])?;
        tx.execute("DELETE FROM remote_outbox", [])?;
        tx.commit()?;
        Ok(epoch)
    }

    pub(crate) fn bind_remote_epoch(&self, connection: &str) -> Result<String> {
        if !self.sync_state_current("remote_connection", connection)? {
            let epoch = self.rotate_remote_epoch()?;
            self.mark_sync_state("remote_connection", connection)?;
            return Ok(epoch);
        }
        Ok(self.conn.query_row(
            "SELECT value FROM sync_state WHERE key='remote_epoch'",
            [],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn reconcile_remote_presence(
        &self,
        epoch: &str,
        objects: &[(String, String, u64, Option<String>)],
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let generation: i64=tx.query_row("SELECT COALESCE(MAX(confirmed_generation),0)+1 FROM remote_presence WHERE remote_epoch=?1",[epoch],|r|r.get(0))?;
        for (canonical, physical, size, base) in objects {
            tx.execute("INSERT INTO remote_presence VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(remote_epoch,canonical_key) DO UPDATE SET physical_key=excluded.physical_key,size=excluded.size,base_digest=excluded.base_digest,confirmed_generation=excluded.confirmed_generation", params![epoch,canonical,physical,size,base,generation])?;
            if let Some(hash) =
                canonical.strip_prefix("v1/revisions/").and_then(|s| s.strip_suffix(".json"))
            {
                tx.execute(
                    "UPDATE sync_revisions SET payload_state='FULL_ACKED' WHERE digest=?1 AND payload_state!='FULL_ACKED'",
                    [hash],
                )?;
            }
            tx.execute(
                "DELETE FROM remote_outbox WHERE remote_epoch=?1 AND canonical_key=?2",
                params![epoch, canonical],
            )?;
        }
        tx.execute(
            "DELETE FROM remote_presence WHERE remote_epoch=?1 AND confirmed_generation!=?2",
            params![epoch, generation],
        )?;
        tx.execute("UPDATE sync_revisions SET payload_state='FULL_UNCONFIRMED'
            WHERE payload_state='FULL_ACKED' AND NOT EXISTS(SELECT 1 FROM remote_presence
                WHERE remote_epoch=?1 AND canonical_key='v1/revisions/'||sync_revisions.digest||'.json')",[epoch])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn queue_remote_uploads(&self, epoch: &str, keys: &[String]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let allowed: HashSet<_> = keys.iter().collect();
        for key in self.journal_retries(epoch)? {
            if !allowed.contains(&key) {
                tx.execute("DELETE FROM remote_journal_outbox WHERE remote_epoch=?1 AND canonical_key=?2 AND entry_json IS NULL",params![epoch,key])?;
            }
        }
        for key in keys {
            tx.execute("INSERT INTO remote_journal_outbox(remote_epoch,canonical_key) VALUES (?1,?2) ON CONFLICT DO NOTHING",params![epoch,key])?;
            tx.execute(
                "INSERT INTO remote_outbox VALUES (?1,?2) ON CONFLICT DO NOTHING",
                params![epoch, key],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn confirm_remote_upload(
        &self,
        canonical: &str,
        physical: &str,
        size: u64,
        base: Option<&str>,
    ) -> Result<()> {
        let epoch: Option<String> = self
            .conn
            .query_row("SELECT value FROM sync_state WHERE key='remote_epoch'", [], |r| r.get(0))
            .optional()?;
        let Some(epoch) = epoch else { return Ok(()) };
        let tx = self.conn.unchecked_transaction()?;
        let (table, hash) = object_parts(canonical)?;
        let raw_size: u64 =
            tx.query_row(&format!("SELECT size FROM {table} WHERE digest=?1"), [hash], |r| {
                r.get(0)
            })?;
        let (kind, hash) = if let Some(hash) = canonical.strip_prefix("v1/revisions/") {
            ("revision", hash)
        } else {
            ("metadata", canonical.strip_prefix("v1/metadata/").context("invalid uploaded key")?)
        };
        let entry = super::journal::JournalEntry {
            key: physical.to_string(),
            digest: hash.trim_end_matches(".json").to_string(),
            kind: kind.to_string(),
            raw_size,
            wire_size: size,
            base: base.map(str::to_string),
        };
        tx.execute("INSERT INTO remote_journal_outbox VALUES (?1,?2,?3) ON CONFLICT(remote_epoch,canonical_key) DO UPDATE SET entry_json=excluded.entry_json",params![epoch,canonical,serde_json::to_string(&entry)?])?;
        let generation: i64=tx.query_row("SELECT COALESCE(MAX(confirmed_generation),1) FROM remote_presence WHERE remote_epoch=?1",[&epoch],|r|r.get(0))?;
        tx.execute("INSERT INTO remote_presence VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(remote_epoch,canonical_key) DO UPDATE SET physical_key=excluded.physical_key,size=excluded.size,base_digest=excluded.base_digest,confirmed_generation=excluded.confirmed_generation",params![epoch,canonical,physical,size,base,generation])?;
        if let Some(hash) =
            canonical.strip_prefix("v1/revisions/").and_then(|s| s.strip_suffix(".json"))
        {
            tx.execute(
                "UPDATE sync_revisions SET payload_state='FULL_ACKED' WHERE digest=?1",
                [hash],
            )?;
        }
        tx.execute(
            "DELETE FROM remote_outbox WHERE remote_epoch=?1 AND canonical_key=?2",
            params![epoch, canonical],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn remote_full_scan_fresh(
        &self,
        epoch: &str,
        excluded_digest: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM sync_state WHERE key = ?1", [REMOTE_FULL_SCAN_KEY], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(raw) = raw else { return Ok(false) };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Ok(false);
        };
        let Some(saved_epoch) = value.get("epoch").and_then(serde_json::Value::as_str) else {
            return Ok(false);
        };
        let Some(saved_excluded) = value.get("excluded").and_then(serde_json::Value::as_str) else {
            return Ok(false);
        };
        let Some(at_ms) = value.get("at_ms").and_then(serde_json::Value::as_i64) else {
            return Ok(false);
        };
        Ok(saved_epoch == epoch
            && saved_excluded == excluded_digest
            && now_ms >= at_ms
            && now_ms - at_ms < REMOTE_FULL_SCAN_INTERVAL_MS)
    }

    pub(crate) fn mark_remote_full_scan(
        &self,
        epoch: &str,
        excluded_digest: &str,
        now_ms: i64,
    ) -> Result<()> {
        let payload = serde_json::json!({
            "epoch": epoch,
            "excluded": excluded_digest,
            "at_ms": now_ms,
        })
        .to_string();
        self.mark_sync_state(REMOTE_FULL_SCAN_KEY, &payload)
    }

    pub(crate) fn remote_presence_keys(&self, epoch: &str) -> Result<HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT canonical_key FROM remote_presence WHERE remote_epoch = ?1")?;
        let keys = stmt
            .query_map([epoch], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        Ok(keys)
    }

    #[cfg(test)]
    pub(crate) fn expire_remote_full_scan(&self) -> Result<()> {
        self.conn.execute("DELETE FROM sync_state WHERE key = ?1", [REMOTE_FULL_SCAN_KEY])?;
        Ok(())
    }
}
