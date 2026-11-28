use super::*;
use crate::utils::f32_slice_to_bytes;

impl SearchEngine<'_> {
    pub(super) fn vec_search(
        &self,
        embedding: &[f32],
        filters: &SearchFilters,
        requested_k: usize,
    ) -> anyhow::Result<Vec<Hit>> {
        if requested_k == 0 {
            return Ok(Vec::new());
        }
        if !matches!(filters.scope, ProjectScope::Global)
            || filters.sources.is_some()
            || filters.time_range != TimeRange::All
            || filters.thread_role.is_some()
        {
            return self.vec_filtered_search(embedding, filters, requested_k);
        }
        let excluded_vectors = match filters.excluded_session_id.as_deref() {
            Some(session_id) => self.conn.query_row(
                "SELECT COUNT(*) FROM message_vec mv
                 JOIN messages m ON m.id = mv.message_id WHERE m.session_id = ?1",
                [session_id],
                |row| row.get::<_, usize>(0),
            )?,
            None => 0,
        };
        let fetch_k = requested_k.saturating_add(excluded_vectors).clamp(1, SQLITE_VEC_MAX_K);
        let mut hits = self.vec_knn_search(embedding, filters, fetch_k)?;
        let minimum_sessions = requested_k / 5;
        if hits.len() < minimum_sessions {
            if fetch_k < SQLITE_VEC_MAX_K {
                hits = self.vec_knn_search(embedding, filters, SQLITE_VEC_MAX_K)?;
            }
            if hits.len() < minimum_sessions {
                return self.vec_filtered_search(embedding, filters, requested_k);
            }
        }
        Ok(hits)
    }

    fn vec_filtered_search(
        &self,
        embedding: &[f32],
        filters: &SearchFilters,
        requested_k: usize,
    ) -> anyhow::Result<Vec<Hit>> {
        let mut sql = String::from(
            "SELECT m.session_id, MIN(vec_distance_L2(mv.embedding, ?1)) AS best_distance
             FROM sessions s
             JOIN messages m ON m.session_id = s.id
             JOIN message_vec mv ON mv.message_id = m.id
             WHERE 1=1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(f32_slice_to_bytes(embedding))];
        let mut param_idx = 2;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        sql.push_str(&format!(
            " GROUP BY m.session_id ORDER BY best_distance, m.session_id LIMIT ?{param_idx}"
        ));
        params.push(Box::new(i64::try_from(requested_k).unwrap_or(i64::MAX)));
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(refs.as_slice(), |row| Ok(Hit { session_id: row.get(0)?, snippet: None }))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn vec_knn_search(
        &self,
        embedding: &[f32],
        filters: &SearchFilters,
        fetch_k: usize,
    ) -> anyhow::Result<Vec<Hit>> {
        let blob = f32_slice_to_bytes(embedding);
        let mut sql = String::from(
            "SELECT m.session_id, MIN(mv.distance) AS best_distance
             FROM message_vec mv
             JOIN messages m ON m.id = mv.message_id
             JOIN sessions s ON s.id = m.session_id
             WHERE mv.embedding MATCH ?1
               AND k = ?2",
        );

        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(blob), Box::new(fetch_k as i64)];
        let mut param_idx = 3;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);

        sql.push_str(" GROUP BY m.session_id ORDER BY best_distance, m.session_id");

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|param| param.as_ref()).collect();

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok(Hit { session_id: row.get(0)?, snippet: None })
        })?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row?);
        }
        Ok(hits)
    }
}
