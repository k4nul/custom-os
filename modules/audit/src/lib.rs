#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandResult, InitPhase,
    ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, ShellCommand, system_metrics,
};
use spin::Mutex;

pub const MAX_EVENTS: usize = 128;
pub const MAX_ACTION_BYTES: usize = 128;
pub const MAX_ACTOR_BYTES: usize = 64;
pub const MAX_RESULT_BYTES: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditEvent {
    pub sequence: u64,
    pub action: String,
    pub actor: String,
    pub result: String,
    pub tick: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuditError {
    EmptyField,
    FieldTooLong,
    CapacityReached,
    SequenceExhausted,
    ReservationNotFound,
    AlreadyFinalized,
}

const PENDING_RESULT: &str = "pending";

/// Opaque proof that capacity and a sequence were reserved before an effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuditReservation {
    sequence: u64,
}

#[derive(Debug)]
pub struct AuditLog {
    events: VecDeque<AuditEvent>,
    pending: BTreeSet<u64>,
    last_sequence: u64,
}

impl Default for AuditLog {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditLog {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: VecDeque::new(),
            pending: BTreeSet::new(),
            last_sequence: 0,
        }
    }

    /// Reserves one validated event before a side effect is attempted.
    ///
    /// # Errors
    ///
    /// Returns [`AuditError`] when a field is invalid, the fixed log is full,
    /// or the checked sequence counter is exhausted.
    pub fn reserve(
        &mut self,
        action: &str,
        actor: &str,
        tick: u64,
    ) -> Result<AuditReservation, AuditError> {
        validate_field(action, MAX_ACTION_BYTES)?;
        validate_field(actor, MAX_ACTOR_BYTES)?;
        if self.events.len() >= MAX_EVENTS {
            return Err(AuditError::CapacityReached);
        }
        let sequence = self
            .last_sequence
            .checked_add(1)
            .ok_or(AuditError::SequenceExhausted)?;
        self.events.push_back(AuditEvent {
            sequence,
            action: action.to_string(),
            actor: actor.to_string(),
            result: PENDING_RESULT.to_string(),
            tick,
        });
        self.pending.insert(sequence);
        self.last_sequence = sequence;
        Ok(AuditReservation { sequence })
    }

    /// Finalizes a previously reserved event without consuming more capacity.
    ///
    /// # Errors
    ///
    /// Returns [`AuditError`] when the result is invalid or the reservation is
    /// unknown or was already finalized.
    pub fn finalize(
        &mut self,
        reservation: AuditReservation,
        result: &str,
    ) -> Result<u64, AuditError> {
        validate_field(result, MAX_RESULT_BYTES)?;
        if !self.pending.remove(&reservation.sequence) {
            return Err(
                if self
                    .events
                    .iter()
                    .any(|event| event.sequence == reservation.sequence)
                {
                    AuditError::AlreadyFinalized
                } else {
                    AuditError::ReservationNotFound
                },
            );
        }
        let event = self
            .events
            .iter_mut()
            .find(|event| event.sequence == reservation.sequence)
            .ok_or(AuditError::ReservationNotFound)?;
        event.result = result.to_string();
        Ok(event.sequence)
    }

    /// Appends one validated event and returns its monotonic sequence.
    ///
    /// # Errors
    ///
    /// Returns [`AuditError`] when a field is empty or over its bound, or when
    /// the checked sequence counter is exhausted.
    pub fn append(
        &mut self,
        action: &str,
        actor: &str,
        result: &str,
        tick: u64,
    ) -> Result<u64, AuditError> {
        validate_field(result, MAX_RESULT_BYTES)?;
        let reservation = self.reserve(action, actor, tick)?;
        self.finalize(reservation, result)
    }

    #[must_use]
    pub fn events(&self) -> Vec<AuditEvent> {
        self.events.iter().cloned().collect()
    }

    #[must_use]
    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }
}

fn validate_field(value: &str, maximum: usize) -> Result<(), AuditError> {
    if value.is_empty() {
        Err(AuditError::EmptyField)
    } else if value.len() > maximum {
        Err(AuditError::FieldTooLong)
    } else {
        Ok(())
    }
}

static AUDIT_LOG: Mutex<AuditLog> = Mutex::new(AuditLog::new());

/// Appends to the global audit log at an explicit timer tick.
///
/// # Errors
///
/// Returns [`AuditError`] when validation or checked sequencing fails.
pub fn append(action: &str, actor: &str, result: &str, tick: u64) -> Result<u64, AuditError> {
    AUDIT_LOG.lock().append(action, actor, result, tick)
}

/// Appends to the global log using the installed system metrics provider.
///
/// # Errors
///
/// Returns [`AuditError`] when validation or checked sequencing fails.
pub fn append_now(action: &str, actor: &str, result: &str) -> Result<u64, AuditError> {
    append(action, actor, result, system_metrics().uptime_ticks)
}

/// Reserves capacity in the global log before a side effect is attempted.
///
/// # Errors
///
/// Returns [`AuditError`] when validation, capacity, or sequencing fails.
pub fn reserve_now(action: &str, actor: &str) -> Result<AuditReservation, AuditError> {
    AUDIT_LOG
        .lock()
        .reserve(action, actor, system_metrics().uptime_ticks)
}

/// Finalizes a global reservation without allocating another event.
///
/// # Errors
///
/// Returns [`AuditError`] when the result or reservation is invalid.
pub fn finalize(reservation: AuditReservation, result: &str) -> Result<u64, AuditError> {
    AUDIT_LOG.lock().finalize(reservation, result)
}

#[must_use]
pub fn events() -> Vec<AuditEvent> {
    AUDIT_LOG.lock().events()
}

fn audit_command(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if !arguments.is_empty() {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: audit",
        ));
    }
    let events = events();
    if events.is_empty() {
        output.write_line("audit log is empty");
        return Ok(());
    }
    for event in events {
        output.write_line(&format!(
            "#{:04} tick={} actor={} action={} result={}",
            event.sequence, event.tick, event.actor, event.action, event.result
        ));
    }
    Ok(())
}

static COMMANDS: [ShellCommand; 1] = [ShellCommand {
    name: "audit",
    usage: "audit",
    description: "show the ordered security audit log",
    handler: audit_command,
}];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

#[allow(clippy::unnecessary_wraps)]
fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "audit",
        version: env!("CARGO_PKG_VERSION"),
        description: "bounded, monotonically ordered in-memory audit log",
        kind: ModuleKind::Security,
        dependencies: &["timer"],
        optional_dependencies: &[],
        provides: &[Capability::AuditAppend],
        requires: &[Capability::TimerTicks],
        phase: InitPhase::RuntimeReady,
        configuration_schema: "fixed 128-event append-only log; checked u64 sequence",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_sequences_are_ordered_and_capacity_is_fail_closed() {
        let mut log = AuditLog::new();
        for index in 0..MAX_EVENTS {
            log.append("write", "test", "ok", index as u64).unwrap();
        }
        let events = log.events();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(events.first().unwrap().sequence, 1);
        assert_eq!(events.last().unwrap().sequence, MAX_EVENTS as u64);
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence)
        );
        assert_eq!(
            log.append("write", "test", "must fail", MAX_EVENTS as u64),
            Err(AuditError::CapacityReached)
        );
        assert_eq!(log.events(), events);
    }

    #[test]
    fn reservation_consumes_capacity_before_finalization() {
        let mut log = AuditLog::new();
        let reservation = log.reserve("execute", "agent-runtime", 7).unwrap();
        assert_eq!(log.events()[0].result, PENDING_RESULT);
        assert_eq!(log.finalize(reservation, "ok: RAMFS write"), Ok(1));
        assert_eq!(log.events()[0].result, "ok: RAMFS write");
        assert_eq!(
            log.finalize(reservation, "ok: RAMFS write"),
            Err(AuditError::AlreadyFinalized)
        );
    }

    #[test]
    fn audit_rejects_unbounded_or_empty_input() {
        let mut log = AuditLog::new();
        assert_eq!(
            log.append("", "actor", "ok", 0),
            Err(AuditError::EmptyField)
        );
        let oversized = "x".repeat(MAX_ACTION_BYTES + 1);
        assert_eq!(
            log.append(&oversized, "actor", "ok", 0),
            Err(AuditError::FieldTooLong)
        );
    }
}
