use super::*;

const MIB: i64 = 1024 * 1024;

// Cover the header, indexes, intent receipt and journal slot. Keep one
// additional allowance for a signed deletion and its own journal entry.
pub(super) const METADATA: i64 = 1536;
pub(super) const PIN: i64 = 256;

impl ForumStore {
    // Only the original supplier is charged. A second source of a retained
    // object creates no row and a deletion spends the target's reservation.
    pub(super) fn charge_selective(
        &self,
        db: &Connection,
        grant: Id,
        actor: Id,
        sender: Option<Id>,
        bytes: i64,
        delta: i64,
    ) -> Result<()> {
        let control = delta < 0 || bytes < 0;
        let args = params![self.account, grant, actor, bytes, delta];
        let (used, reserved) = db.query_row(
            "INSERT INTO forum_actor(account,grant_id,actor,used,reserved)
            VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account,grant_id,actor) DO UPDATE SET
            used=used+?4,reserved=reserved+?5 RETURNING used,reserved",
            args,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        capacity::check(used, reserved, 4 * MIB, MIB / 2, control)?;
        if used == 0 && reserved == 0 {
            db.execute(
                "DELETE FROM forum_actor WHERE account=?1 AND grant_id=?2 AND actor=?3",
                params![self.account, grant, actor],
            )?;
        }
        let (used, reserved) = db.query_row(
            "UPDATE forum_selective_grant SET used=used+?3,reserved=reserved+?4
            WHERE account=?1 AND grant_id=?2 RETURNING used,reserved",
            params![self.account, grant, bytes, delta],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        capacity::check(used, reserved, 32 * MIB, 4 * MIB, control)?;
        self.charge_total(db, bytes, delta, control)?;
        if let Some(sender) = sender {
            let charged: i64 = db.query_row(
                "INSERT INTO forum_sender_usage VALUES(?1,?2,?3)
                ON CONFLICT(account,sender) DO UPDATE SET used=used+?3 RETURNING used",
                params![self.account, sender, bytes + delta],
                |r| r.get(0),
            )?;
            capacity::check(charged, 0, 8 * MIB, 0, control)?;
            if charged == 0 {
                db.execute(
                    "DELETE FROM forum_sender_usage WHERE account=?1 AND sender=?2",
                    params![self.account, sender],
                )?;
            }
            let total: i64 = db.query_row(
                "SELECT coalesce(sum(used+reserved),0) FROM forum_actor
                 WHERE account=?1 AND actor=?2",
                params![self.account, actor],
                |r| r.get(0),
            )?;
            capacity::check(total, 0, 8 * MIB, 0, control)?;
        }
        Ok(())
    }

    /// Explicit, bounded cache reclamation. Never remove a local journal
    /// target, terminal proof or a pin belonging to any device.
    pub(in crate::node) fn trim_selective(&self, allowed: impl Fn() -> bool) -> Result<usize> {
        self.write(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT grant_id,id,actor,sender,cost,reserve FROM forum_selective_item i
                WHERE account=?1 AND actor<>account AND deletion IS NULL AND held=0 AND NOT EXISTS(
                SELECT 1 FROM forum_selective_pin p WHERE p.account=i.account AND p.id=i.id)
                ORDER BY id LIMIT ?2",
            )?;
            let items = stmt
                .query_map(params![self.account, PAGE_SIZE as i64], |r| {
                    Ok((
                        r.get::<_, Id>(0)?,
                        r.get::<_, Id>(1)?,
                        r.get::<_, Id>(2)?,
                        r.get::<_, Id>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for &(grant, id, actor, sender, cost, reserve) in &items {
                db.execute(
                    "DELETE FROM forum_selective_item WHERE account=?1 AND id=?2",
                    params![self.account, id],
                )?;
                self.charge_selective(db, grant, actor, Some(sender), -cost, -reserve)?;
            }
            if !items.is_empty() {
                self.invalidate_discussion();
            }
            current(allowed())?;
            Ok(items.len())
        })
    }
}
