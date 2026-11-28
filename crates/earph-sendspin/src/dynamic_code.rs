// ABOUTME: Authenticates a displayed Sendspin digits code on an existing ChaChaPoly Noise connection.
// ABOUTME: Keeps the confirmation and fresh pairing key private until the peer proves its code.
use syncspin_core::{
    noise::Suite,
    pairing::{code, pake, wrap},
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeError {
    InvalidContext,
    EntropyUnavailable,
    InvalidShare,
    ConfirmationFailed,
    WrapFailed,
}

fn secret() -> Result<Zeroizing<[u8; 32]>, CodeError> {
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *bytes).map_err(|_| CodeError::EntropyUnavailable)?;
    Ok(bytes)
}

pub struct CodeCommitment {
    handshake_hash: [u8; 32],
    pairing_index: u32,
    nonce_b: Zeroizing<[u8; 32]>,
}

impl CodeCommitment {
    pub fn new(handshake_hash: [u8; 32], pairing_index: u32) -> Result<Self, CodeError> {
        if pairing_index == 0 {
            return Err(CodeError::InvalidContext);
        }
        Ok(Self {
            handshake_hash,
            pairing_index,
            nonce_b: secret()?,
        })
    }

    pub fn commitment(&self) -> [u8; 32] {
        code::commitment(&self.nonce_b)
    }

    pub fn open(self, nonce_a: [u8; 32]) -> CodeAttempt {
        let digits = Zeroizing::new(
            code::DynamicCode::derive(&self.handshake_hash, &nonce_a, &self.nonce_b).digits(),
        );
        CodeAttempt {
            binding: self,
            digits,
        }
    }
}

pub struct CodeAttempt {
    binding: CodeCommitment,
    digits: Zeroizing<[u8; 6]>,
}

impl CodeAttempt {
    pub fn digits(&self) -> &[u8; 6] {
        &self.digits
    }

    /// The reducer admits the round; each response uses a new scalar.
    pub fn respond(
        &self,
        round: u32,
        server_share: [u8; 32],
    ) -> Result<CodeConfirmation, CodeError> {
        if round == 0 {
            return Err(CodeError::InvalidContext);
        }
        let sid = [
            b"sendspin-pair-pake-v1".as_slice(),
            &self.binding.handshake_hash,
            &self.binding.pairing_index.to_be_bytes(),
            &round.to_be_bytes(),
        ]
        .concat();
        let generator = Zeroizing::new(pake::generator(&self.digits[..], b"", &sid));
        let scalar = secret()?;
        let client_share =
            pake::public_share(&scalar, &generator).map_err(|_| CodeError::InvalidShare)?;
        let shared = Zeroizing::new(
            pake::scalar_mult_vfy(&scalar, &server_share).map_err(|_| CodeError::InvalidShare)?,
        );
        let transcript = pake::transcript_ir(&server_share, b"server", &client_share, b"client");
        let isk = Zeroizing::new(pake::intermediate_session_key(
            &sid,
            &shared[..],
            &transcript,
        ));
        let nonce_key = Zeroizing::new(wrap::k_wrap(wrap::NONCE_LABEL, &sid, &isk));
        let wrapped_nonce = wrap::wrap(Suite::ChaChaPoly, &nonce_key, &self.binding.nonce_b)
            .map_err(|_| CodeError::WrapFailed)?;
        Ok(CodeConfirmation {
            client_share,
            server_tag: Zeroizing::new(pake::key_confirmation_tag(
                &sid,
                &isk,
                &server_share,
                b"server",
            )),
            client_tag: Zeroizing::new(pake::key_confirmation_tag(
                &sid,
                &isk,
                &client_share,
                b"client",
            )),
            psk_key: Zeroizing::new(wrap::k_wrap(wrap::PSK_LABEL, &sid, &isk)),
            wrapped_nonce,
        })
    }
}

/// Consuming this state permits at most one confirmation for the server share.
pub struct CodeConfirmation {
    client_share: [u8; 32],
    server_tag: Zeroizing<[u8; 64]>,
    client_tag: Zeroizing<[u8; 64]>,
    psk_key: Zeroizing<[u8; 32]>,
    wrapped_nonce: [u8; 48],
}

impl CodeConfirmation {
    pub fn client_share(&self) -> [u8; 32] {
        self.client_share
    }

    pub fn verify(self, server_tag: [u8; 64]) -> Result<VerifiedCode, CodeError> {
        if !pake::verify_key_confirmation_tag(&self.server_tag, &server_tag) {
            return Err(CodeError::ConfirmationFailed);
        }
        let long_term_psk = secret()?;
        let wrapped_psk = wrap::wrap(Suite::ChaChaPoly, &self.psk_key, &long_term_psk)
            .map_err(|_| CodeError::WrapFailed)?;
        Ok(VerifiedCode {
            client_tag: *self.client_tag,
            wrapped_nonce: self.wrapped_nonce,
            wrapped_psk,
            long_term_psk,
        })
    }
}

/// The session may persist the new key only after the server finalizes the attempt.
pub struct VerifiedCode {
    pub client_tag: [u8; 64],
    pub wrapped_nonce: [u8; 48],
    pub wrapped_psk: [u8; 48],
    pub long_term_psk: Zeroizing<[u8; 32]>,
}
