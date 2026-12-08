use super::*;

impl Store {
    pub(crate) fn rotate_remote_epoch(&self) -> Result<String> {
        let epoch = uuid::Uuid::new_v4().to_string();
        let tx = self.conn.unchecked_transaction()?;
        self.mark_sync_state("remote_epoch", &epoch)?;
        tx.execute("DELETE FROM sync_state WHERE key='remote_connection'", [])?;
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
        for key in keys {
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
}
