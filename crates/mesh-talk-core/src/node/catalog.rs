//! Pagination over bounded results. Owners select scope and validate every
//! row (including lookahead) before exposing a page to a reader.
pub(super) fn take_page<T>(rows: &mut Vec<T>, limit: usize) -> bool {
    let more = rows.len() > limit;
    rows.truncate(limit);
    more
}

/// Descending cursors are exclusive. Validate a whole remote page before
/// admitting any record to the local index.
pub(super) fn descending_page<T>(
    rows: Vec<(i64, T)>,
    mut before: Option<i64>,
    limit: usize,
) -> Option<(Vec<T>, Option<i64>)> {
    if limit == 0 || rows.len() > limit {
        return None;
    }
    let mut items = Vec::with_capacity(rows.len());
    for (seq, item) in rows {
        if seq <= 0 || before.is_some_and(|last| seq >= last) {
            return None;
        }
        before = Some(seq);
        items.push(item);
    }
    let next = if items.len() == limit { before } else { None };
    Some((items, next))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookahead_is_not_returned_and_cursor_must_advance() {
        let mut rows = vec![3, 2, 1];
        assert!(take_page(&mut rows, 2));
        assert_eq!(rows, [3, 2]);
        assert!(!take_page(&mut rows, 2));
        let page =
            |ids: &[i64]| descending_page(ids.iter().map(|&id| (id, id)).collect(), Some(4), 2);
        assert_eq!(page(&[3, 2]), Some((vec![3, 2], Some(2))));
        assert_eq!(page(&[1]), Some((vec![1], None)));
        for bad in [&[4][..], &[3, 3], &[1, 2], &[0], &[3, 2, 1]] {
            assert!(page(bad).is_none());
        }
    }
}
