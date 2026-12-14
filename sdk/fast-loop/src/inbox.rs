//! Bounded JSONL reads independent of the append-only inbox's total size.
use coglet_guest_rust::{Context, Host, HostError};
use serde_json::Value;

/// Validate an announced range before callers stage effects. Offsets refer to
/// immutable runtime-owned bytes. Each row is capped, not the lifetime history
/// or a batch of individually valid rows. Returns each row's ending offset.
pub fn read_rows<H: Host>(
    ctx: &mut Context<'_, H>,
    offset: u64,
    index: u64,
    upto: u64,
) -> Result<Vec<(Value, u64)>, HostError> {
    let mut rows = Vec::new();
    visit_rows(ctx, offset, index, upto, |row, end| rows.push((row, end)))?;
    Ok(rows)
}

/// Find a legacy cursor without retaining acknowledged message bodies.
pub fn checkpoint<H: Host>(ctx: &mut Context<'_, H>, next_index: u64) -> Result<u64, HostError> {
    if next_index == 0 {
        return Ok(0);
    }
    let mut end = 0;
    visit_rows(ctx, 0, 0, next_index - 1, |_, offset| end = offset)?;
    Ok(end)
}

fn visit_rows<H: Host>(
    ctx: &mut Context<'_, H>,
    mut offset: u64,
    mut index: u64,
    upto: u64,
    mut visit: impl FnMut(Value, u64),
) -> Result<(), HostError> {
    let mut pending = Vec::new();
    while index <= upto {
        let bytes = ctx
            .read_file_range("/data/inbox.jsonl", offset, 64 * 1024)?
            .ok_or(HostError::InvalidArgument)?;
        if bytes.is_empty() {
            return Err(HostError::InvalidArgument);
        }
        for segment in bytes.split_inclusive(|b| *b == b'\n') {
            offset = offset
                .checked_add(segment.len() as u64)
                .ok_or(HostError::ResourceExhausted)?;
            if pending.len() + segment.len() > crate::MAX_INBOX_BYTES {
                return Err(HostError::ResourceExhausted);
            }
            pending.extend_from_slice(segment);
            if segment.last() != Some(&b'\n') {
                continue;
            }
            let line = std::str::from_utf8(&pending[..pending.len() - 1])
                .map_err(|_| HostError::InvalidArgument)?;
            let row = serde_json::from_str(line).map_err(|_| HostError::InvalidArgument)?;
            crate::validate_row(&row, line, index)?;
            visit(row, offset);
            if index == upto {
                return Ok(());
            }
            index = index.checked_add(1).ok_or(HostError::ResourceExhausted)?;
            pending.clear();
        }
    }
    Ok(())
}

/// Exclusive, global inbox-index cursor (the ABI event `seq` is per source and
/// must NOT be used to skip events from another source). Persist only after the
/// returned events and their effects commit. No ring-buffer eviction or wall clock.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InterruptCursor {
    pub next_index: u64,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitStatus {
    Running,
    Completed,
    Waiting,
}
/// A cooperative wait result, not a blocking host call. Runtime inbox delivery
/// wakes the guest immediately; an interrupt wins even while the task is running.
/// All rows (not just interrupting rows) are returned so a wake cannot lose events.
pub struct TaskOrInterrupt {
    pub status: WaitStatus,
    pub events: Vec<Value>,
    pub interrupting: Vec<usize>,
    pub next: InterruptCursor,
}
impl InterruptCursor {
    /// `since_seq` is the last consumed GLOBAL inbox index, exclusive. None is
    /// before the first row. Resolve its immutable byte checkpoint once on reconnect.
    pub fn since_seq<H: Host>(
        ctx: &mut Context<'_, H>,
        since_seq: Option<u64>,
    ) -> Result<Self, HostError> {
        let next_index = match since_seq {
            Some(seq) => seq.checked_add(1).ok_or(HostError::ResourceExhausted)?,
            None => 0,
        };
        Ok(Self {
            next_index,
            offset: checkpoint(ctx, next_index)?,
        })
    }
    /// Caller supplies the authenticated announced high-water index and an
    /// authenticated interrupt classifier. Never derives urgency/authority from
    /// untrusted payload flags. Errors leave the original cursor unchanged.
    pub fn wait_for_task_or_interrupt<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        upto: Option<u64>,
        task_completed: bool,
        interrupt: impl Fn(&Value) -> bool,
    ) -> Result<TaskOrInterrupt, HostError> {
        let rows = match upto.filter(|upto| *upto >= self.next_index) {
            Some(upto) => read_rows(ctx, self.offset, self.next_index, upto)?,
            None => Vec::new(),
        };
        let mut next = self.clone();
        let mut events = Vec::with_capacity(rows.len());
        let mut interrupting = Vec::new();
        for (row, offset) in rows {
            if interrupt(&row["event"]) {
                interrupting.push(events.len());
            }
            events.push(row["event"].clone());
            next.next_index = next
                .next_index
                .checked_add(1)
                .ok_or(HostError::ResourceExhausted)?;
            next.offset = offset;
        }
        let status = if !interrupting.is_empty() {
            WaitStatus::Running
        } else if task_completed {
            WaitStatus::Completed
        } else {
            WaitStatus::Waiting
        };
        Ok(TaskOrInterrupt {
            status,
            events,
            interrupting,
            next,
        })
    }
}
