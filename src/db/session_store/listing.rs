use super::*;

impl Store {
    #[cfg(test)]
    pub(crate) fn list_recent_sessions(&self, limit: usize) -> Result<Vec<Session>> {
        self.list_recent_sessions_for_search_scope(
            None,
            TimeRange::All,
            &ProjectScope::Global,
            None,
            limit,
        )
    }

    pub(crate) fn list_recent_sessions_for_search_scope(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        scope: &ProjectScope,
        excluded_session_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Session>> {
        self.list_recent_sessions_with_filters(
            sources,
            time_range,
            crate::db::search::TimeBounds::default(),
            scope,
            None,
            excluded_session_id,
            limit,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Session discovery filters mirror MCP list_recent_sessions"
    )]
    pub(crate) fn list_recent_sessions_with_filters(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        time_bounds: crate::db::search::TimeBounds,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        excluded_session_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Session>> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut sql = format!(
            "SELECT {SESSION_COLUMNS}
             FROM sessions s
             WHERE 1=1"
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let mut param_idx = 1;
        apply_scope_filters(&mut sql, &mut params, &mut param_idx, sources, time_range, scope);
        crate::db::search::apply_session_time_bounds(
            &mut sql,
            &mut params,
            &mut param_idx,
            time_bounds,
        );
        if let Some(thread_role) = thread_role {
            sql.push_str(thread_role.sql_predicate());
        }
        if let Some(excluded_session_id) = excluded_session_id {
            write!(sql, " AND s.id != ?{param_idx}")?;
            params.push(Box::new(excluded_session_id.to_string()));
            param_idx += 1;
        }
        write!(
            sql,
            " ORDER BY COALESCE(s.updated_at, s.started_at) DESC, s.started_at DESC, s.source ASC, s.source_id ASC, s.id ASC LIMIT ?{param_idx} OFFSET ?{}",
            param_idx + 1
        )?;
        let mut stmt = self.conn.prepare(&sql)?;
        let page_size = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut offset = 0_i64;
        let mut sessions = Vec::with_capacity(limit);
        loop {
            let mut param_refs: Vec<&dyn rusqlite::types::ToSql> =
                params.iter().map(AsRef::as_ref).collect();
            param_refs.push(&page_size);
            param_refs.push(&offset);
            let rows = stmt.query_map(param_refs.as_slice(), session_base_from_row)?;
            let mut page = rows.collect::<std::result::Result<Vec<_>, _>>()?;
            hydrate_sessions(&self.conn, &mut page)?;
            let fetched = page.len();
            offset = offset.saturating_add(i64::try_from(fetched).unwrap_or(i64::MAX));
            let mut page = page.into_iter();
            while !page.as_slice().is_empty() {
                let needed = limit - sessions.len();
                sessions.extend(page.by_ref().take(needed));
                self.retain_visible_subagents(&mut sessions)?;
                if sessions.len() == limit {
                    return Ok(sessions);
                }
            }
            if fetched < limit {
                return Ok(sessions);
            }
        }
    }

    fn retain_visible_subagents(&self, sessions: &mut Vec<Session>) -> Result<()> {
        if sessions.is_empty() {
            return Ok(());
        }
        let placeholders = std::iter::repeat_n("?", sessions.len()).collect::<Vec<_>>().join(",");
        let hide_sql = format!(
            "WITH candidates AS MATERIALIZED (
                 SELECT id, source, source_id, thread_role FROM sessions WHERE id IN ({placeholders})
             )
             SELECT s.id
             FROM candidates s
             JOIN session_parent_links l ON l.session_id = s.id AND l.relation = 'spawn'
             JOIN candidates p ON p.source = l.parent_source AND p.source_id = l.parent_source_id
             WHERE s.thread_role = 'subagent'
               AND ((l.parent_sync_id IS NOT NULL AND EXISTS(
                   SELECT 1 FROM sync_aliases a WHERE a.sync_id = l.parent_sync_id AND a.session_id = p.id))
                 OR (l.parent_sync_id IS NULL
                   AND s.id IN (SELECT session_id FROM native_bindings)
                   AND p.id IN (SELECT session_id FROM native_bindings)))",
        );
        let params = rusqlite::params_from_iter(sessions.iter().map(|session| &session.id));
        let mut stmt = self.conn.prepare(&hide_sql)?;
        let hidden: HashSet<String> =
            stmt.query_map(params, |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
        sessions.retain(|session| !hidden.contains(&session.id));
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "Keep existing session callers compatible")]
    pub(crate) fn list_indexed_sessions(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        limit: Option<usize>,
        offset: usize,
        sort: SessionListSort,
    ) -> Result<Vec<Session>> {
        self.list_indexed_sessions_with_bounds(
            sources,
            time_range,
            crate::db::search::TimeBounds::default(),
            scope,
            thread_role,
            limit,
            offset,
            sort,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Session listing filters with optional time bounds"
    )]
    pub(crate) fn list_indexed_sessions_with_bounds(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        time_bounds: crate::db::search::TimeBounds,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        limit: Option<usize>,
        offset: usize,
        sort: SessionListSort,
    ) -> Result<Vec<Session>> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let mut sessions = Vec::new();
        self.visit_indexed_sessions_with_bounds(
            sources,
            time_range,
            time_bounds,
            scope,
            thread_role,
            limit,
            offset,
            sort,
            |session| {
                sessions.push(session);
                Ok(())
            },
        )?;
        hydrate_sessions(&self.conn, &mut sessions)?;
        Ok(sessions)
    }

    #[expect(clippy::too_many_arguments, reason = "Keep existing session callers compatible")]
    pub(crate) fn visit_indexed_sessions(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        limit: Option<usize>,
        offset: usize,
        sort: SessionListSort,
        visit: impl FnMut(Session) -> Result<()>,
    ) -> Result<()> {
        self.visit_indexed_sessions_with_bounds(
            sources,
            time_range,
            crate::db::search::TimeBounds::default(),
            scope,
            thread_role,
            limit,
            offset,
            sort,
            visit,
        )
    }

    #[expect(clippy::too_many_arguments, reason = "Session visitor with optional time bounds")]
    fn visit_indexed_sessions_with_bounds(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        time_bounds: crate::db::search::TimeBounds,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        limit: Option<usize>,
        offset: usize,
        sort: SessionListSort,
        mut visit: impl FnMut(Session) -> Result<()>,
    ) -> Result<()> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let mut sql = format!(
            "SELECT {SESSION_COLUMNS}
             FROM sessions s
             WHERE 1=1"
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let mut param_idx = 1;
        apply_scope_filters(&mut sql, &mut params, &mut param_idx, sources, time_range, scope);
        crate::db::search::apply_session_time_bounds(
            &mut sql,
            &mut params,
            &mut param_idx,
            time_bounds,
        );
        if let Some(thread_role) = thread_role {
            sql.push_str(thread_role.sql_predicate());
        }
        let order_by = match sort {
            SessionListSort::Newest => "s.started_at DESC, source ASC, source_id ASC, s.id ASC",
            SessionListSort::Oldest => "s.started_at ASC, source ASC, source_id ASC, s.id ASC",
            SessionListSort::Updated => {
                "COALESCE(s.updated_at, s.started_at) DESC, s.started_at DESC, s.source ASC, s.source_id ASC, s.id ASC"
            }
        };
        write!(sql, " ORDER BY {order_by}")?;
        if let Some(limit) = limit {
            write!(sql, " LIMIT ?{param_idx}")?;
            params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));
            param_idx += 1;
            if offset > 0 {
                write!(sql, " OFFSET ?{param_idx}")?;
                params.push(Box::new(i64::try_from(offset).unwrap_or(i64::MAX)));
            }
        } else if offset > 0 {
            write!(sql, " LIMIT -1 OFFSET ?{param_idx}")?;
            params.push(Box::new(i64::try_from(offset).unwrap_or(i64::MAX)));
        }
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), session_base_from_row)?;
        for row in rows {
            visit(row?)?;
        }
        Ok(())
    }

    pub(crate) fn list_export_sessions(
        &self,
        sources: Option<&[String]>,
        time_range: TimeRange,
        scope: &ProjectScope,
        thread_role: Option<ThreadRoleFilter>,
        limit: Option<usize>,
    ) -> Result<Vec<Session>> {
        self.list_indexed_sessions(
            sources,
            time_range,
            scope,
            thread_role,
            limit,
            0,
            SessionListSort::Newest,
        )
    }
}
