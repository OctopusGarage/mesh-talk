use super::*;

// Logical costs include secondary indexes and the durable publication entry.
// Keep headroom for a reversal even when a discussion reaches its local cap.
const MIB: i64 = 1024 * 1024;
pub(super) const REVERSAL: i64 = 1536;
pub(super) fn check(used: i64, reserve: i64, cap: i64, floor: i64, control: bool) -> Result<()> {
    if used < 0 || reserve < 0 || used + reserve.max(if control { 0 } else { floor }) > cap {
        return Err(reject("Discussion storage limit reached"));
    }
    Ok(())
}

impl ForumStore {
    pub(super) fn charge_total(
        &self,
        db: &Connection,
        bytes: i64,
        delta: i64,
        control: bool,
    ) -> Result<()> {
        let (used, reserve) = db.query_row(
            "INSERT INTO forum_usage
             VALUES(?1,?2,?3)
             ON CONFLICT(account) DO UPDATE SET used=used+?2,reserved=reserved+?3
             RETURNING used,reserved",
            params![self.account, bytes, delta],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        check(used, reserve, 64 * MIB, 8 * MIB, control)
    }

    pub(super) fn charge_record(
        &self,
        db: &Connection,
        op: &Record,
        bytes: i64,
        delta: i64,
    ) -> Result<()> {
        let control = matches!(
            op.action,
            Action::Delete { .. } | Action::Vote { liked: false, .. }
        );
        let (used, reserve) = db.query_row(
            "UPDATE forum_actor SET used=used+?4,reserved=reserved+?5
                 WHERE account=?1 AND grant_id=?2 AND actor=?3
                 RETURNING used,reserved",
            params![
                self.account,
                op.grant,
                op.signer.account_ed25519_pub,
                bytes,
                delta
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        check(used, reserve, 4 * MIB, MIB / 2, control)?;
        let (used, reserve) = db.query_row(
            "UPDATE forum_discussion SET used=used+?3,reserved=reserved+?4
                 WHERE account=?1 AND grant_id=?2
                 RETURNING used,reserved",
            params![self.account, op.grant, bytes, delta],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        check(used, reserve, 32 * MIB, 4 * MIB, control)?;
        self.charge_total(db, bytes, delta, control)
    }
}
