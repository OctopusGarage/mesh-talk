//! Shared post-office threshold meaning; repository physical charge is authority.
use super::*;
use mesh_talk_protocol::mailbox::capacity::{Admission, CapacityLimits};

#[derive(Clone, Copy)]
pub(super) struct RelayLimits {
    admission: CapacityLimits,
    file_budget: u64,
    headroom: u64,
}

impl RelayLimits {
    fn new(count: u64, slack: u64, bytes: u64, byte_slack: u64) -> Result<Self, LogError> {
        CapacityLimits::new(count, slack, bytes, byte_slack)
            .map(|admission| Self {
                admission,
                file_budget: bytes,
                // A reserve must leave room for retained data.
                headroom: if byte_slack < bytes { byte_slack } else { 0 },
            })
            .map_err(|_| LogError::RepositoryCounterExhausted)
    }

    fn file_watermarks(self, reserved: u64) -> (u64, u64) {
        let available = self.file_budget.saturating_sub(reserved);
        let reserve = self.headroom.min(available.div_ceil(2));
        let turn = reserve.min(crate::file::CHUNK_SIZE as u64 + 2048);
        (available - turn, available - reserve)
    }

    // Capacity queries are read-only. A full file budget must make progress
    // even if senders correctly stop appending after a negative response.
    pub(super) fn needs_drain(self, charge: DomainChargeMetadata, reserved: u64) -> bool {
        self.admission
            .above_envelope(charge.event_count, charge.estimated_bytes)
            || (self.headroom > 0
                && reserved < self.file_budget
                && charge.estimated_bytes > self.file_watermarks(reserved).0)
    }

    pub(super) fn at_base(self, charge: DomainChargeMetadata, reserved: u64) -> bool {
        // Plain leases expire independently. Never spin on a plaintext-only
        // reservation or attempt to reclaim it by retiring encrypted mail.
        self.admission
            .at_base(charge.event_count, charge.estimated_bytes)
            && (self.headroom == 0
                || reserved >= self.file_budget
                || charge.estimated_bytes <= self.file_watermarks(reserved).1)
    }
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self::new(
            super::super::super::MAX_RELAY_EVENTS as u64,
            super::super::super::RETENTION_SLACK as u64,
            super::super::super::INDEXED_RELAY_BYTES as u64,
            super::super::super::RETENTION_BYTE_SLACK as u64,
        )
        .expect("fixed post-office limits fit u64")
    }
}
#[derive(Clone, Copy)]
pub(super) enum RelayBlock {
    Unavailable,
    Backpressure,
    Impossible,
}
impl RelayBlock {
    pub(super) fn error(self) -> LogError {
        match self {
            Self::Unavailable => LogError::RelayMailboxUnavailable,
            Self::Backpressure => LogError::RelayCapacityUnavailable,
            Self::Impossible => LogError::RelayEventTooLarge,
        }
    }
}
impl IndexedRelayState {
    pub(in crate::postoffice) fn file_capacity(
        &self,
        estimated_bytes: u64,
    ) -> Result<mesh_talk_protocol::mailbox::capacity::FileCapacity, LogError> {
        use mesh_talk_protocol::mailbox::capacity::FileCapacity;
        let database = self.profile.database();
        let available = database.read(|connection| {
            require_ready(connection)?;
            let charge = self.repository.domain_charge_on(connection)?;
            let plaintext =
                crate::postoffice::plain_custody::PlainCustody::reserved_on(connection)?;
            Ok(self
                .limits
                .file_budget
                .saturating_sub(charge.estimated_bytes.saturating_add(plaintext)))
        })?;
        let directory = database
            .storage_path()
            .parent()
            .ok_or_else(|| invalid("missing relay storage volume"))?;
        let remaining = available.min(crate::storage::space::available_bytes(directory)?);
        let smallest_turn = estimated_bytes.min(crate::file::CHUNK_SIZE as u64 + 2048);
        Ok(if remaining < smallest_turn {
            FileCapacity::Unavailable
        } else if remaining < estimated_bytes {
            FileCapacity::Partial
        } else {
            FileCapacity::Entire
        })
    }

    #[cfg(test)]
    pub(crate) fn set_limits_for_test(
        &mut self,
        count: u64,
        slack: u64,
        bytes: u64,
        byte_slack: u64,
    ) -> Result<(), LogError> {
        self.limits = RelayLimits::new(count, slack, bytes, byte_slack)?;
        Ok(())
    }
    pub(super) fn drain_on(&self, c: &Connection) -> Result<bool, LogError> {
        let value: i64 = c
            .prepare_cached("SELECT drain_requested FROM relay_runtime WHERE singleton=1")?
            .query_row([], |r| r.get(0))?;
        match value {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid("invalid relay drain authority")),
        }
    }
    pub(super) fn request_drain_on(&self, c: &Connection) -> Result<(), LogError> {
        c.execute(
            "UPDATE relay_runtime SET drain_requested=1 WHERE singleton=1 AND drain_requested=0",
            [],
        )?;
        Ok(())
    }
    // A refused deposit only needs enough room for that admission. Preserve
    // the established low watermark for independent file-reserve pressure.
    pub(super) fn drain_satisfied_on(
        &self,
        c: &Connection,
        reserved: u64,
    ) -> Result<bool, LogError> {
        let charge = self.repository.domain_charge_on(c)?;
        let target: Option<u64> = c
            .query_row(
                "SELECT cost FROM relay_pressure_target WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cost) = target {
            return Ok(!self.limits.needs_drain(charge, reserved)
                && self
                    .limits
                    .admission
                    .admit(charge.event_count, charge.estimated_bytes, cost)
                    .map_err(|_| LogError::RepositoryCounterExhausted)?
                    == Admission::Accept);
        }
        Ok(self.limits.at_base(charge, reserved))
    }
    pub(super) fn capacity_gate_on(
        &self,
        c: &Connection,
        cost: u64,
    ) -> Result<crate::eventlog::repository::AppendGate<RelayBlock>, LogError> {
        use crate::eventlog::repository::AppendGate;
        if !self.limits.admission.allows_event(cost) {
            return Ok(AppendGate::Block(RelayBlock::Impossible));
        }
        let charge = self.repository.domain_charge_on(c)?;
        let plaintext = crate::postoffice::plain_custody::PlainCustody::reserved_on(c)?;
        if plaintext != 0
            && matches!(
                self.limits
                    .admission
                    .admit(
                        charge.event_count,
                        charge.estimated_bytes.saturating_add(plaintext),
                        cost,
                    )
                    .map_err(|_| LogError::RepositoryCounterExhausted)?,
                Admission::Backpressure
            )
            && matches!(
                self.limits
                    .admission
                    .admit(charge.event_count, charge.estimated_bytes, cost)
                    .map_err(|_| LogError::RepositoryCounterExhausted)?,
                Admission::Accept
            )
        {
            // The plain-custody expiry owner can release this reservation.
            // Repeated ciphertext reclamation cannot free plaintext bytes.
            return Ok(AppendGate::Block(RelayBlock::Backpressure));
        }
        match self
            .limits
            .admission
            .admit(charge.event_count, charge.estimated_bytes, cost)
            .map_err(|_| LogError::RepositoryCounterExhausted)?
        {
            Admission::Accept => Ok(AppendGate::Accept),
            Admission::Backpressure => {
                self.request_drain_on(c)?;
                c.execute("INSERT INTO relay_pressure_target(singleton,cost) VALUES(1,?1)
                    ON CONFLICT(singleton) DO UPDATE SET cost=excluded.cost WHERE excluded.cost>cost",[cost])?;
                fault_cut(c, "drain")?;
                Ok(AppendGate::Block(RelayBlock::Backpressure))
            }
            Admission::Impossible => Ok(AppendGate::Block(RelayBlock::Impossible)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_capacity_preserves_count_and_byte_slack() {
        use crate::postoffice::*;
        let limits = RelayLimits::default();
        let expected = if option_env!("MESH_TALK_INDEXED_RELAY_MIB") == Some("1024") {
            1024
        } else {
            512
        } * 1024
            * 1024;
        assert_eq!(limits.file_budget, expected);
        assert_eq!(limits.headroom, 16 * 1024 * 1024);
        assert!(!limits.admission.above_envelope(105_000, expected));
        assert!(limits.admission.above_envelope(105_001, 0));
        assert!(
            limits
                .admission
                .above_envelope(1, expected + RETENTION_BYTE_SLACK as u64 + 1)
        );
        assert_eq!(MAX_RELAY_AGE.as_secs(), 30 * 24 * 60 * 60);
    }

    #[test]
    fn plain_reservations_reduce_space_without_creating_futile_retirements() {
        let limits = RelayLimits::default();
        let budget = limits.file_budget;
        let charge = |estimated_bytes| DomainChargeMetadata {
            event_count: 1,
            estimated_bytes,
        };
        assert!(!limits.needs_drain(charge(0), budget));
        assert!(limits.at_base(charge(0), budget));
        let reserved = budget / 4;
        let (high, low) = limits.file_watermarks(reserved);
        assert!(low < high);
        assert!(!limits.needs_drain(charge(high), reserved));
        assert!(limits.needs_drain(charge(high + 1), reserved));
        assert!(!limits.at_base(charge(high), reserved));
        assert!(limits.at_base(charge(low), reserved));
        assert!(!limits.needs_drain(charge(low), reserved));
    }
}
