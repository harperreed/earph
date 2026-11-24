// ABOUTME: Keeps terminal local Stop receipts available while their owner closes.
// ABOUTME: Matches previously accepted envelopes and uses one bounded teardown deadline.
use crate::{ipc::Pending, transport::DEADLINE};
use earph_core::{
    EngineError, ErrorCode,
    control::{CommandEnvelope, Receipt, ReceiptStatus},
    session::Session,
};
use std::{collections::VecDeque, sync::mpsc::Receiver, time::Instant};

#[derive(Default)]
pub(super) struct StopHandoffs(VecDeque<Stop>);
struct Stop {
    command: CommandEnvelope,
    terminal: Option<(Receipt, Instant)>,
    written: Option<Receiver<()>>,
}

impl StopHandoffs {
    pub(super) fn observe_reply(
        &mut self,
        session: &Session,
        command: CommandEnvelope,
        receipt: &Receipt,
        written: Option<Receiver<()>>,
    ) {
        if let Some(stop) = self.0.iter_mut().find(|stop| stop.command == command) {
            if receipt.status != ReceiptStatus::Accepted
                && receipt.status != ReceiptStatus::Rejected
            {
                stop.written = written;
            }
        } else if receipt.status == ReceiptStatus::Accepted
            && session.pending_local_stop_request() == Some(&command.request_id)
        {
            if self.0.len() == session.receipt_capacity() {
                self.0.pop_front();
            }
            self.0.push_back(Stop {
                command,
                terminal: None,
                written: None,
            });
        }
    }

    pub(super) fn refresh(&mut self, session: &Session) {
        let now = Instant::now();
        self.0.retain_mut(|stop| {
            if stop
                .written
                .as_ref()
                .is_some_and(|signal| signal.try_recv().is_ok())
            {
                return false;
            }
            if let Some((_, deadline)) = &stop.terminal {
                return *deadline > now;
            }
            // Core owns the one pending native operation and its actual completion.
            let Some(receipt) = session.retained_stop_receipt(&stop.command) else {
                return false;
            };
            match receipt.status {
                ReceiptStatus::Accepted => (),
                ReceiptStatus::Rejected => return false,
                ReceiptStatus::Applied | ReceiptStatus::Failed | ReceiptStatus::Cancelled => {
                    stop.terminal = Some((receipt.clone(), now + DEADLINE));
                }
            }
            true
        });
    }

    pub(super) fn finish(mut self, requests: &Receiver<Pending>) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let now = Instant::now();
            self.0.retain(|stop| {
                stop.terminal
                    .as_ref()
                    .is_some_and(|(_, until)| *until > now)
            });
            let Some(until) = self
                .0
                .iter()
                .filter_map(|stop| stop.terminal.as_ref().map(|(_, end)| *end))
                .max()
            else {
                return;
            };
            let Some(remaining) = until.min(deadline).checked_duration_since(now) else {
                return;
            };
            // IPC writes one response at a time. A completed terminal write releases that Stop.
            if let Some((index, signal)) = self
                .0
                .iter_mut()
                .enumerate()
                .find_map(|(index, stop)| Some((index, stop.written.take()?)))
            {
                if signal.recv_timeout(remaining).is_ok() {
                    self.0.remove(index);
                }
                continue;
            }
            let Ok(pending) = requests.recv_timeout(remaining) else {
                return;
            };
            let result = self
                .0
                .iter_mut()
                .find(|stop| stop.command == pending.command)
                .and_then(|stop| {
                    let (receipt, until) = stop.terminal.as_ref()?;
                    if Instant::now() >= *until {
                        return None;
                    }
                    stop.written = pending.stop_written;
                    Some(receipt.clone())
                })
                .ok_or(EngineError::new(
                    ErrorCode::DeviceUnavailable,
                    "owner is shutting down",
                ));
            let _ = pending.reply.try_send(result);
        }
    }
}
