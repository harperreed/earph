// ABOUTME: Drives a single operator-opened decimal code exchange against its Noise handshake.
// ABOUTME: Reveals a wrapped credential only after the server proves knowledge of the displayed code.
use super::*;
use crate::dynamic_code::{CodeAttempt, CodeCommitment, CodeConfirmation, CodeError, VerifiedCode};
use zeroize::Zeroizing;

#[derive(Clone, PartialEq, Eq)]
pub struct PairingDigits(Zeroizing<[u8; 6]>);
impl PairingDigits {
    pub fn as_bytes(&self) -> &[u8; 6] {
        &self.0
    }
}
impl fmt::Debug for PairingDigits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingDigits([REDACTED])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePart {
    Init,
    Auth,
    Confirm,
    Finalize,
}
#[derive(Clone, PartialEq, Eq)]
pub struct CodePayload(pub(crate) Value);
impl fmt::Debug for CodePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodePayload([REDACTED])")
    }
}

enum Step {
    Unused,
    InitQueued(CodeCommitment),
    AwaitNonce(CodeCommitment),
    AwaitShare(CodeAttempt),
    AuthQueued(CodeConfirmation),
    AwaitConfirm(CodeConfirmation),
    Spent,
}
pub(super) struct CodeSetup {
    hash: [u8; 32],
    pub(super) deadline: u64,
    step: Step,
    first_sent: Option<u64>,
}
impl CodeSetup {
    pub(super) fn new(hash: [u8; 32], deadline: u64) -> Self {
        Self {
            hash,
            deadline,
            step: Step::Unused,
            first_sent: None,
        }
    }
    pub(super) fn available(&self, now: u64) -> bool {
        matches!(self.step, Step::Unused) && now < self.deadline
    }
    pub(super) fn spent(&mut self) {
        self.step = Step::Spent;
    }
    pub(super) fn discard_attempt(&mut self) {
        if !matches!(self.step, Step::Unused) {
            self.spent();
        }
    }
    pub(super) fn showing(&self) -> bool {
        matches!(
            self.step,
            Step::AwaitShare(_) | Step::AuthQueued(_) | Step::AwaitConfirm(_)
        )
    }
    pub(super) fn begin(&mut self, id: AttemptId) -> Result<PairingEffect, CloseReason> {
        let commitment =
            CodeCommitment::new(self.hash, id.pairing_index).map_err(|_| CloseReason::Protocol)?;
        let payload = json!({"pairing_index":id.pairing_index,"commit_B":URL_SAFE_NO_PAD.encode(commitment.commitment())});
        self.step = Step::InitQueued(commitment);
        Ok(PairingEffect::CodeWrite(
            id,
            CodePart::Init,
            CodePayload(payload),
        ))
    }
    pub(super) fn can_send(&self, part: CodePart) -> bool {
        matches!(
            (&self.step, part),
            (Step::InitQueued(_), CodePart::Init)
                | (Step::AuthQueued(_), CodePart::Auth)
                | (Step::Spent, CodePart::Confirm)
        )
    }
    pub(super) fn sent(&mut self, part: CodePart, now: u64) -> bool {
        let previous = std::mem::replace(&mut self.step, Step::Spent);
        self.step = match (previous, part) {
            (Step::InitQueued(commitment), CodePart::Init) => {
                self.first_sent = Some(now);
                Step::AwaitNonce(commitment)
            }
            (Step::AuthQueued(proof), CodePart::Auth) => Step::AwaitConfirm(proof),
            (Step::Spent, CodePart::Confirm) => Step::Spent,
            (_, _) => return false,
        };
        true
    }
    pub(super) fn input(
        &mut self,
        id: AttemptId,
        kind: &str,
        payload: &Value,
    ) -> Result<Reply, CloseReason> {
        let previous = std::mem::replace(&mut self.step, Step::Spent);
        match (previous, kind) {
            (Step::AwaitNonce(commitment), "server/pair-init") => {
                let code = commitment.open(field(payload, "nonce_A")?);
                let digits = PairingDigits(Zeroizing::new(*code.digits()));
                self.step = Step::AwaitShare(code);
                Ok(Reply::Effect(PairingEffect::ShowCode(
                    id,
                    digits,
                    self.deadline,
                )))
            }
            (Step::AwaitShare(code), "server/pair-auth") => {
                let proof = code
                    .respond(1, field(payload, "pake_msg_1")?)
                    .map_err(|_| CloseReason::Protocol)?;
                let payload = json!({"pake_msg_2":URL_SAFE_NO_PAD.encode(proof.client_share())});
                self.step = Step::AuthQueued(proof);
                Ok(Reply::Effect(PairingEffect::CodeWrite(
                    id,
                    CodePart::Auth,
                    CodePayload(payload),
                )))
            }
            (Step::AwaitConfirm(proof), "server/pair-confirm") => {
                match proof.verify(field(payload, "server_kc")?) {
                    Ok(verified) => Ok(Reply::Verified(
                        verified,
                        self.first_sent.ok_or(CloseReason::Protocol)?,
                    )),
                    Err(CodeError::ConfirmationFailed) => Ok(Reply::Mismatch),
                    Err(_) => Err(CloseReason::Protocol),
                }
            }
            _ => Err(CloseReason::Protocol),
        }
    }
}
pub(super) enum Reply {
    Effect(PairingEffect),
    Verified(VerifiedCode, u64),
    Mismatch,
}
fn field<const N: usize>(payload: &Value, name: &str) -> Result<[u8; N], CloseReason> {
    let value = payload
        .get(name)
        .and_then(Value::as_str)
        .ok_or(CloseReason::Protocol)?;
    if value.len() != (N * 8).div_ceil(6) {
        return Err(CloseReason::Protocol);
    }
    let mut result = [0; N];
    let count = URL_SAFE_NO_PAD
        .decode_slice(value, &mut result)
        .map_err(|_| CloseReason::Protocol)?;
    if count != N {
        return Err(CloseReason::Protocol);
    }
    Ok(result)
}
