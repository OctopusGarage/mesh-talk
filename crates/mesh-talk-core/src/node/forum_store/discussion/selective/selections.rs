use super::*;

impl ForumStore {
    pub(in crate::node) fn selective_exports(
        &self,
        grant: &SelectiveGrant,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<Vec<Id>> {
        Ok(self
            .relay_page(grant, None, None, PAGE_SIZE, allowed)?
            .page
            .ids)
    }

    pub(in crate::node) fn stop_selective(
        &self,
        grant: Id,
        id: Id,
        remove_save: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            self.stop_selective_on(db, grant, id, remove_save)?;
            current(allowed())
        })
    }

    pub(super) fn stop_selective_on(
        &self,
        db: &Connection,
        grant: Id,
        id: Id,
        remove_save: bool,
    ) -> Result<()> {
        let key = params![self.account, self.device, grant, id];
        let was_relay = self.retention_on(db, grant, id)? == Retention::Relay;
        // A terminal row already survives without a private reference.
        let remove_save = remove_save
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forum_selective_item
                 WHERE account=?1 AND grant_id=?2 AND id=?3 AND deletion IS NOT NULL)",
                params![self.account, grant, id],
                |r| r.get::<_, bool>(0),
            )?;
        let changed = if remove_save {
            db.execute(
                "DELETE FROM forum_selective_pin
                     WHERE account=?1 AND device=?2 AND grant_id=?3 AND id=?4",
                key,
            )?
        } else {
            db.execute(
                "UPDATE forum_selective_pin SET relay=0
                     WHERE account=?1 AND device=?2 AND grant_id=?3 AND id=?4 AND relay=1",
                key,
            )?
        };
        if changed != 0 {
            if remove_save {
                self.charge_total(db, -usage::PIN, 0, true)?;
            }
            if was_relay {
                self.selective_changed();
            } else {
                self.invalidate_selective();
            }
        }
        Ok(())
    }
}
