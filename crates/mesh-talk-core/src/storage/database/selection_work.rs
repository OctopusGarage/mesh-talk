//! Closed write boundaries for derived work and observation of profile appends.
//! The database mutex owns this guard through commit/rollback and restoration.
use super::{Connection, LogError, context};
use rusqlite::ffi;
use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_void};

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Selection,
    WrapperMapping,
    RetainedHint,
    MailboxCheckpoint,
    OfferScan,
    MediaLocator,
    SessionProgress,
    ChannelScheduling,
    ReactionQuery,
    ProfileScan,
    ProfilePublication,
}
impl Purpose {
    fn tables(self) -> &'static [&'static [u8]] {
        match self {
            Self::ProfilePublication => &[], // Observed only, never a derived writer.
            Self::Selection => &[
                b"participant_sync_views",
                b"participant_sync_cache_charge",
                b"participant_sync_range_ids",
                b"participant_sync_range_nodes",
                b"participant_sync_rows",
                b"participant_sync_have",
                b"participant_sync_ancestors",
                b"participant_sync_departures",
                b"participant_sync_authors",
                b"participant_sync_progress",
                b"participant_sync_receipts",
                b"participant_sync_export_work",
            ],
            Self::ProfileScan | Self::SessionProgress | Self::OfferScan | Self::MediaLocator => &[], // Exact actions are checked below.
            Self::ReactionQuery => &[
                b"reaction_query_state",
                b"reaction_query_targets",
                b"reaction_query_latest",
                b"reaction_query_summary",
                b"reaction_decode_scan",
                b"reaction_decoded",
            ],
            Self::ChannelScheduling => &[b"channel_runtime_work"],
            Self::WrapperMapping | Self::RetainedHint => &[], // Checked by operation and column.
            Self::MailboxCheckpoint => &[
                b"opaque_checkpoints",
                b"opaque_publication_reserve",
                b"opaque_publication_prefixes",
                b"opaque_checkpoint_usage",
            ],
        }
    }
}

unsafe extern "C" fn authorize(
    context: *mut c_void,
    action: c_int,
    table: *const c_char,
    column: *const c_char,
    database: *const c_char,
    origin: *const c_char,
) -> c_int {
    if context.is_null() {
        return ffi::SQLITE_DENY;
    }
    // SAFETY: install supplies one of the immutable program-lifetime statics;
    // SQLite retains no borrowed connection or transaction in this context.
    let purpose = unsafe { *(context.cast::<Purpose>()) };
    match action {
        ffi::SQLITE_READ
        | ffi::SQLITE_SELECT
        | ffi::SQLITE_FUNCTION
        | ffi::SQLITE_TRANSACTION
        | ffi::SQLITE_SAVEPOINT
        | ffi::SQLITE_RECURSIVE => ffi::SQLITE_OK,
        ffi::SQLITE_INSERT | ffi::SQLITE_UPDATE | ffi::SQLITE_DELETE => {
            if table.is_null() || database.is_null() {
                return ffi::SQLITE_DENY;
            }
            // SAFETY: SQLite supplies nullable NUL-terminated callback arguments.
            let (table, database) = unsafe {
                (
                    CStr::from_ptr(table).to_bytes(),
                    CStr::from_ptr(database).to_bytes(),
                )
            };
            if matches!(purpose, Purpose::MediaLocator) {
                // Never let a trigger, a namespace change, or a different
                // attached database inherit the locator's narrow exemption.
                if !origin.is_null() || database != b"main" {
                    return ffi::SQLITE_DENY;
                }
                let allowed = match action {
                    ffi::SQLITE_INSERT | ffi::SQLITE_DELETE => table == b"media_files",
                    ffi::SQLITE_UPDATE if !column.is_null() => {
                        // SAFETY: SQLite supplies a live column name for UPDATE.
                        let column = unsafe { CStr::from_ptr(column).to_bytes() };
                        match table {
                            b"media_files" => {
                                matches!(column, b"file" | b"legacy" | b"partial" | b"revision")
                            }
                            b"media_namespaces" => matches!(column, b"entries" | b"revision"),
                            _ => false,
                        }
                    }
                    _ => false,
                };
                return if allowed {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            if matches!(purpose, Purpose::OfferScan) {
                // Only the discovery owner creates the cursor and advances
                // its ordinal. Never permit a trigger to write on its behalf.
                let allowed = origin.is_null()
                    && database == b"main"
                    && table == b"file_consent_offer_scan"
                    && (action == ffi::SQLITE_INSERT
                        || (action == ffi::SQLITE_UPDATE
                            && !column.is_null()
                            // SAFETY: SQLite supplies a live column name for UPDATE.
                            && unsafe { CStr::from_ptr(column).to_bytes() } == b"after_ordinal"));
                return if allowed {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            // These TEMP rows have their own invalidation clock. No other
            // derived writer may change them, even indirectly via a trigger.
            let progress = database == b"temp"
                && (table.eq_ignore_ascii_case(b"opaque_runtime_session_hints")
                    || table.eq_ignore_ascii_case(b"opaque_runtime_session_usage"));
            if progress || matches!(purpose, Purpose::SessionProgress) {
                return if progress && matches!(purpose, Purpose::SessionProgress) {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            if matches!(purpose, Purpose::ProfileScan) {
                let allowed = database == b"main"
                    && match table {
                        b"event_profile_jobs" => {
                            action == ffi::SQLITE_UPDATE
                                && !column.is_null()
                                && matches!(
                                    // SAFETY: the callback supplies a live column name.
                                    unsafe { CStr::from_ptr(column).to_bytes() },
                                    b"source_revision"
                                        | b"conversation"
                                        | b"after_author"
                                        | b"after_clock"
                                        | b"after_id"
                                        | b"candidate_count"
                                        | b"candidate_bytes"
                                        | b"complete"
                                )
                        }
                        b"event_profile_candidates" | b"event_profile_leaves" => {
                            matches!(action, ffi::SQLITE_INSERT | ffi::SQLITE_DELETE)
                        }
                        _ => false,
                    };
                return if allowed {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            // Receipt-only commits can preserve cached wrapper lookups. Keep
            // the narrower scope closed even to triggers and TEMP shadows.
            if matches!(purpose, Purpose::MailboxCheckpoint) {
                return if database == b"main"
                    && origin.is_null()
                    && purpose.tables().contains(&table)
                {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            // Only the mapping owner can replace or evict wrapper keys. The
            // caller invalidates those exact keys before carrying a stamp.
            // Triggers and TEMP shadows cannot supply that evidence.
            if matches!(purpose, Purpose::WrapperMapping | Purpose::RetainedHint) {
                if !origin.is_null() || database != b"main" {
                    return ffi::SQLITE_DENY;
                }
                let allowed = match (purpose, table, action) {
                    (
                        Purpose::WrapperMapping,
                        b"opaque_wrapper_ids",
                        ffi::SQLITE_INSERT | ffi::SQLITE_DELETE,
                    )
                    | (Purpose::RetainedHint, b"opaque_retained_hints", ffi::SQLITE_INSERT) => true,
                    (_, _, ffi::SQLITE_UPDATE) if !column.is_null() => {
                        // SAFETY: SQLite supplies the updated column name for this callback.
                        let column = unsafe { CStr::from_ptr(column).to_bytes() };
                        match (purpose, table) {
                            (Purpose::WrapperMapping, b"opaque_wrapper_ids") => column == b"value",
                            (Purpose::WrapperMapping, b"opaque_checkpoint_usage")
                            | (Purpose::RetainedHint, b"opaque_hint_owner") => {
                                matches!(column, b"records" | b"bytes")
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                };
                return if allowed {
                    ffi::SQLITE_OK
                } else {
                    ffi::SQLITE_DENY
                };
            }
            // TEMP scratch is not part of MAIN work evidence. Trigger writes
            // back into MAIN are authorized independently and remain fenced.
            let selection_scratch = database == b"participant_work"
                && matches!(purpose, Purpose::Selection)
                && purpose.tables().contains(&table);
            if database == b"temp"
                || (database == b"main" && purpose.tables().contains(&table))
                || selection_scratch
            {
                ffi::SQLITE_OK
            } else {
                ffi::SQLITE_DENY
            }
        }
        _ => ffi::SQLITE_DENY,
    }
}

// A publication is a business write. Observe its SQL footprint without
// rejecting valid writes or rolling back a publication on an unfamiliar schema.
// The repository alone supplies the operation and checks the event kind.
fn profile_append_action(
    action: c_int,
    table: &[u8],
    column: &[u8],
    origin: Option<&[u8]>,
) -> bool {
    use ffi::{SQLITE_DELETE as DELETE, SQLITE_INSERT as INSERT, SQLITE_UPDATE as UPDATE};
    if let Some(origin) = origin {
        return origin == b"participant_kind_revision_insert"
            && matches!(
                (action, table, column),
                (
                    INSERT,
                    b"participant_kind_revisions" | b"participant_policy_revisions",
                    _
                ) | (
                    UPDATE,
                    b"participant_kind_revisions"
                        | b"participant_policy_revisions"
                        | b"participant_kind_scan",
                    b"ordinal"
                )
            );
    }
    match action {
        INSERT => matches!(
            table,
            b"event_conversations"
                | b"retained_events"
                | b"retained_event_parents"
                | b"event_author_max"
                | b"event_order_rows"
                | b"profile_publication_hints"
        ),
        DELETE => matches!(table, b"event_order_current" | b"profile_publication_hints"),
        UPDATE => match table {
            b"event_author_max" => column == b"max_seq",
            b"event_conversations" => matches!(
                column,
                b"revision"
                    | b"event_count"
                    | b"stored_bytes"
                    | b"max_lamport"
                    | b"v2_count"
                    | b"v3_count"
                    | b"v4_count"
                    | b"estimated_bytes"
            ),
            b"event_domains" => matches!(
                column,
                b"next_commit" | b"source_revision" | b"estimated_bytes" | b"event_count"
            ),
            b"event_order_jobs" => matches!(
                column,
                b"phase" | b"next_rank" | b"target_count" | b"source_revision"
            ),
            b"event_order_current" => column == b"source_revision",
            b"profile_publication_hints" => column == b"event_id",
            _ => false,
        },
        _ => false,
    }
}

unsafe extern "C" fn observe_publication(
    context: *mut c_void,
    action: c_int,
    table: *const c_char,
    column: *const c_char,
    database: *const c_char,
    origin: *const c_char,
) -> c_int {
    // SAFETY: Guard owns this stable allocation throughout the transaction.
    // The exclusive connection guard serializes every callback.
    let isolated = unsafe { &*context.cast::<Cell<bool>>() };
    if !isolated.get()
        || matches!(
            action,
            ffi::SQLITE_SELECT
                | ffi::SQLITE_READ
                | ffi::SQLITE_FUNCTION
                | ffi::SQLITE_TRANSACTION
                | ffi::SQLITE_RECURSIVE
        )
    {
        return ffi::SQLITE_OK;
    }
    let bytes = |p: *const c_char| {
        if p.is_null() {
            return &[][..];
        }
        // SAFETY: SQLite supplies NUL-terminated names valid for this callback.
        unsafe { CStr::from_ptr(p).to_bytes() }
    };
    isolated.set(
        bytes(database) == b"main"
            && profile_append_action(
                action,
                bytes(table),
                bytes(column),
                (!origin.is_null()).then(|| bytes(origin)),
            ),
    );
    ffi::SQLITE_OK
}

pub(super) struct Guard {
    database: *mut ffi::sqlite3,
    isolated_profile: Option<Box<Cell<bool>>>,
}
impl Guard {
    pub(super) fn isolated_profile_append(&self) -> bool {
        self.isolated_profile
            .as_ref()
            .is_some_and(|isolated| isolated.get())
    }

    /// Caller must retain the exclusive live connection until this guard drops.
    pub(super) fn install(connection: &Connection, purpose: Purpose) -> Result<Self, LogError> {
        if matches!(purpose, Purpose::ProfilePublication) {
            let isolated = Box::new(Cell::new(true));
            // SAFETY: the Box lives until the authorizer is removed on drop.
            let database = unsafe { connection.handle() };
            let result = unsafe {
                ffi::sqlite3_set_authorizer(
                    database,
                    Some(observe_publication),
                    std::ptr::from_ref(&*isolated).cast_mut().cast(),
                )
            };
            if result != ffi::SQLITE_OK {
                return Err(context(
                    "observe profile publication",
                    rusqlite::Error::SqliteFailure(ffi::Error::new(result), None),
                ));
            }
            return Ok(Self {
                database,
                isolated_profile: Some(isolated),
            });
        }
        static SELECTION: Purpose = Purpose::Selection;
        static WRAPPER_MAPPING: Purpose = Purpose::WrapperMapping;
        static RETAINED_HINT: Purpose = Purpose::RetainedHint;
        static MAILBOX_CHECKPOINT: Purpose = Purpose::MailboxCheckpoint;
        static MEDIA_LOCATOR: Purpose = Purpose::MediaLocator;
        static OFFER_SCAN: Purpose = Purpose::OfferScan;
        static SESSION_PROGRESS: Purpose = Purpose::SessionProgress;
        static REACTION_QUERY: Purpose = Purpose::ReactionQuery;
        static PROFILE_SCAN: Purpose = Purpose::ProfileScan;
        static CHANNEL_SCHEDULING: Purpose = Purpose::ChannelScheduling;
        let policy_context = match purpose {
            Purpose::Selection => &SELECTION,
            Purpose::WrapperMapping => &WRAPPER_MAPPING,
            Purpose::RetainedHint => &RETAINED_HINT,
            Purpose::MailboxCheckpoint => &MAILBOX_CHECKPOINT,
            Purpose::MediaLocator => &MEDIA_LOCATOR,
            Purpose::OfferScan => &OFFER_SCAN,
            Purpose::SessionProgress => &SESSION_PROGRESS,
            Purpose::ReactionQuery => &REACTION_QUERY,
            Purpose::ChannelScheduling => &CHANNEL_SCHEDULING,
            Purpose::ProfileScan => &PROFILE_SCAN,
            Purpose::ProfilePublication => unreachable!(),
        } as *const Purpose;
        // SAFETY: connection is live and exclusively locked by the owner. This
        // owner has no other authorizer. SQLite expires previously prepared
        // statements when changing the authorizer, so caches cannot bypass it.
        let database = unsafe { connection.handle() };
        let result = unsafe {
            ffi::sqlite3_set_authorizer(database, Some(authorize), policy_context.cast_mut().cast())
        };
        if result != ffi::SQLITE_OK {
            return Err(context(
                "guard derived work writes",
                rusqlite::Error::SqliteFailure(ffi::Error::new(result), None),
            ));
        }
        Ok(Self {
            database,
            isolated_profile: None,
        })
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: lexical transaction ownership drops this before releasing the
        // mutex, including rollback and unwinding. Restores ordinary authority.
        let removed =
            unsafe { ffi::sqlite3_set_authorizer(self.database, None, std::ptr::null_mut()) };
        if removed != ffi::SQLITE_OK
            && let Some(context) = self.isolated_profile.take()
        {
            // Never free a callback context still referenced by SQLite.
            Box::leak(context);
        }
    }
}
