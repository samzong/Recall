use std::fmt::Write as _;

use crate::project_scope::{GroupMember, ProjectScope};

pub(crate) fn apply_project_scope(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    scope: &ProjectScope,
) {
    match scope {
        ProjectScope::Global => {}
        ProjectScope::Directory(directory) => {
            push_directory_predicate(sql, params, param_idx, directory);
        }
        ProjectScope::Repository { filter, local_root } => {
            let (column, value) = filter.column_and_value();
            let Some(local_root) = local_root else {
                let _formatted = write!(sql, " AND s.{column} = ?{}", *param_idx);
                params.push(Box::new(value.to_string()));
                *param_idx += 1;
                return;
            };
            let _formatted = write!(
                sql,
                " AND (s.{column} = ?{} OR (s.id IN (SELECT session_id FROM native_bindings)
                   AND (s.directory = ?{} OR {})))",
                *param_idx,
                *param_idx + 1,
                directory_child_sql("s.directory", *param_idx + 2)
            );
            params.push(Box::new(value.to_string()));
            params.push(Box::new(directory_root(local_root).to_string()));
            params.push(Box::new(escaped_directory_root(local_root)));
            *param_idx += 3;
        }
        ProjectScope::Group { members, .. } => {
            if members.is_empty() {
                sql.push_str(" AND 1 = 0");
                return;
            }
            sql.push_str(" AND (");
            for (index, member) in members.iter().enumerate() {
                if index > 0 {
                    sql.push_str(" OR ");
                }
                push_group_member_predicate(sql, params, param_idx, member);
            }
            sql.push(')');
        }
    }
}

fn push_group_member_predicate(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    member: &GroupMember,
) {
    match member {
        GroupMember::Directory(directory) => {
            let _formatted = write!(
                sql,
                "(s.id IN (SELECT session_id FROM native_bindings) AND (s.directory = ?{} OR {}))",
                *param_idx,
                directory_child_sql("s.directory", *param_idx + 1)
            );
            params.push(Box::new(directory_root(directory).to_string()));
            params.push(Box::new(escaped_directory_root(directory)));
            *param_idx += 2;
        }
        GroupMember::Repository(filter) => {
            let (column, value) = filter.column_and_value();
            let _formatted = write!(sql, "s.{column} = ?{}", *param_idx);
            params.push(Box::new(value.to_string()));
            *param_idx += 1;
        }
        GroupMember::OrgPrefix { host: Some(host), org } => {
            let escaped = escaped_like_prefix(&format!("{host}/{org}"));
            let _formatted =
                write!(sql, "LOWER(s.repo_remote) LIKE ?{} || '/%' ESCAPE '\\'", *param_idx);
            params.push(Box::new(escaped));
            *param_idx += 1;
        }
        GroupMember::OrgPrefix { host: None, org } => {
            let escaped = escaped_like_prefix(org);
            let _formatted =
                write!(sql, "LOWER(s.repo_slug) LIKE ?{} || '/%' ESCAPE '\\'", *param_idx);
            params.push(Box::new(escaped));
            *param_idx += 1;
        }
    }
}

fn push_directory_predicate(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    directory: &str,
) {
    let _formatted = write!(
        sql,
        " AND s.id IN (SELECT session_id FROM native_bindings) AND (s.directory = ?{} OR {})",
        *param_idx,
        directory_child_sql("s.directory", *param_idx + 1)
    );
    params.push(Box::new(directory_root(directory).to_string()));
    params.push(Box::new(escaped_directory_root(directory)));
    *param_idx += 2;
}

pub(crate) fn directory_root(dir: &str) -> &str {
    dir.strip_suffix(['/', '\\']).unwrap_or(dir)
}

pub(super) fn directory_child_sql(column: &str, param_idx: usize) -> String {
    format!(
        "({column} LIKE ?{param_idx} || '/%' ESCAPE '\\' \
         OR {column} LIKE ?{param_idx} || '\\\\%' ESCAPE '\\')"
    )
}

pub(super) fn escaped_directory_root(dir: &str) -> String {
    directory_root(dir).replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn escaped_like_prefix(value: &str) -> String {
    value.to_ascii_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}
