use crate::eventlog::LogError;
use rusqlite::{Connection, params};

const PAGE_ROWS: usize = 16;
const PAGE_BYTES: usize = 1024 * 1024;

/// Select a bounded page by metadata alone. The caller hydrates exactly these
/// keys on the same connection after this statement has been released.
pub(super) fn select_current_profile_page(
    connection: &Connection,
    query: &str,
    after: Option<&str>,
    account_error: &str,
    size_error: &str,
) -> Result<(Vec<String>, bool), LogError> {
    let mut statement = connection.prepare_cached(query)?;
    let mut rows = statement.query(params![after, PAGE_ROWS as i64 + 1])?;
    let mut keys = Vec::with_capacity(PAGE_ROWS);
    let mut charged = 0usize;
    while let Some(row) = rows.next()? {
        let account = row
            .get_ref(0)?
            .as_str()
            .map_err(|_| LogError::CorruptFile(account_error.into()))?;
        let size = usize::try_from(row.get::<_, i64>(1)?)
            .map_err(|_| LogError::CorruptFile(size_error.into()))?
            .checked_add(account.len())
            .ok_or(LogError::RepositoryCounterExhausted)?;
        if keys.len() == PAGE_ROWS || charged.saturating_add(size) > PAGE_BYTES {
            if keys.is_empty() {
                return Err(LogError::PageBudgetTooSmall { required: size });
            }
            return Ok((keys, false));
        }
        charged += size;
        keys.push(account.to_owned());
    }
    Ok((keys, true))
}
