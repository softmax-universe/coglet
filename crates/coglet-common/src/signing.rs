//! Strict Ed25519 verification of caller-owned, already domain-separated bytes.
//! This module does not serialize statements, select domains, keys or authority.
use ed25519_dalek::{Signature, SignatureError, VerifyingKey};

pub fn verify_domain_separated(
    key: &VerifyingKey,
    preimage: &[u8],
    signature: &[u8; 64],
) -> Result<(), SignatureError> {
    key.verify_strict(preimage, &Signature::from_bytes(signature))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn exact_domain_payload_key_and_signature_are_required() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let message = b"existing-domain\0payload";
        let signature = key.sign(message).to_bytes();
        assert!(verify_domain_separated(&key.verifying_key(), message, &signature).is_ok());
        for changed in [
            b"other-domain\0payload".as_slice(),
            b"existing-domain\0changed",
        ] {
            assert!(verify_domain_separated(&key.verifying_key(), changed, &signature).is_err());
        }
        assert!(
            verify_domain_separated(
                &SigningKey::from_bytes(&[8; 32]).verifying_key(),
                message,
                &signature
            )
            .is_err()
        );
        assert!(verify_domain_separated(&key.verifying_key(), message, &[0; 64]).is_err());
    }

    #[test]
    fn strict_verification_rejects_small_order_keys() {
        let mut identity = [0; 32];
        identity[0] = 1;
        let key = VerifyingKey::from_bytes(&identity).unwrap();
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(&identity);
        assert!(verify_domain_separated(&key, b"existing-domain\0payload", &signature).is_err());
    }
}
