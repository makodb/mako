//! SCRAM server exchanges (RFC 5802 and RFC 7677).
//!
//! Keep only public challenge data until the proof arrives. Look up the
//! verifier again in the same snapshot used to check the account UUID and
//! the restrictions. No client-provided iteration count drives server work.
use super::{
    credentials::Mechanism,
    identity::{Endpoints, Login},
    sasl::failure,
    *,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub(super) struct Challenge {
    pub login: Login,
    mechanism: Mechanism,
    client_first: String,
    nonce: String,
    channel: &'static str,
    pub server_first: String,
    pub skip_empty: bool,
}

fn user_name(escaped: &str) -> Result<String> {
    if escaped.is_empty() || escaped.contains(['\0', ',']) {
        return Err(failure());
    }
    let mut decoded = String::with_capacity(escaped.len());
    let mut pieces = escaped.split('=');
    decoded.push_str(pieces.next().unwrap_or_default());
    for piece in pieces {
        if let Some(rest) = piece.strip_prefix("2C") {
            decoded.push(',');
            decoded.push_str(rest);
        } else if let Some(rest) = piece.strip_prefix("3D") {
            decoded.push('=');
            decoded.push_str(rest);
        } else {
            return Err(failure());
        }
    }
    Ok(decoded)
}

fn verifier(user: &Document, mechanism: Mechanism) -> Result<&Document> {
    user.get_document("credentials")
        .and_then(|v| v.get_document(mechanism.name()))
        .map_err(|_| failure())
}

fn server_first(verifier: &Document, nonce: &str) -> Result<String> {
    let salt = verifier.get_str("salt").map_err(|_| failure())?;
    let iterations = verifier.get_i32("iterationCount").map_err(|_| failure())?;
    Ok(format!("r={nonce},s={salt},i={iterations}"))
}

impl Challenge {
    pub fn start(
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        mechanism: Mechanism,
        payload: &[u8],
        skip_empty: bool,
    ) -> Result<Self> {
        let request = std::str::from_utf8(payload).map_err(|_| failure())?;
        let (client_first, channel) = if let Some(first) = request.strip_prefix("n,,") {
            (first, "biws")
        } else if let Some(first) = request.strip_prefix("y,,") {
            (first, "eSws")
        } else {
            return Err(failure());
        };
        let (escaped, client_nonce) = client_first
            .strip_prefix("n=")
            .and_then(|rest| rest.split_once(",r="))
            .ok_or_else(failure)?;
        if client_nonce.len() < 4
            || !client_nonce
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b) && b != b',')
        {
            return Err(failure());
        }
        let name = Name::new(db, &user_name(escaped)?);
        let user = tx.user(&name)?.ok_or_else(failure)?;
        let login = Login::of(&user)?;
        if login.name != name {
            return Err(failure());
        }
        let credentials = verifier(&user, mechanism).map_err(|_| {
            let name = mechanism.name();
            Error::new(
                334, "MechanismUnavailable",
                format!("Unable to use {name} based authentication for user without any {name} credentials registered"),
            )
        })?;
        let mut random = [0; 24];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| failure())?;
        let nonce = format!("{}{}", client_nonce, BASE64.encode(random));
        let server_first = server_first(credentials, &nonce)?;
        Ok(Self {
            login,
            mechanism,
            client_first: client_first.into(),
            nonce,
            channel,
            server_first,
            skip_empty,
        })
    }

    pub fn verify(
        &self,
        tx: &mut DocumentTransaction<'_>,
        endpoints: &Endpoints,
        payload: &[u8],
    ) -> Result<String> {
        let request = std::str::from_utf8(payload).map_err(|_| failure())?;
        let (final_without_proof, encoded) = request.split_once(",p=").ok_or_else(failure)?;
        if final_without_proof != format!("c={},r={}", self.channel, self.nonce) {
            return Err(failure());
        }
        let width = self.mechanism.digest().output_len();
        let mut client_key = Zeroizing::new(BASE64.decode(encoded).map_err(|_| failure())?);
        if client_key.len() != width {
            return Err(failure());
        }
        let user = self.login.current(tx)?.ok_or_else(failure)?;
        let credentials = verifier(&user, self.mechanism)?;
        if server_first(credentials, &self.nonce)? != self.server_first {
            return Err(failure());
        }
        let read_key = |field: &str| -> Result<Zeroizing<Vec<u8>>> {
            let key = credentials.get_str(field).map_err(|_| failure())?;
            let bytes = Zeroizing::new(BASE64.decode(key).map_err(|_| failure())?);
            if bytes.len() != width {
                return Err(failure());
            }
            Ok(bytes)
        };
        let auth_message = format!(
            "{},{},{}",
            self.client_first, self.server_first, final_without_proof
        );
        let sign = |key: &[u8]| {
            hmac::sign(
                &hmac::Key::new(self.mechanism.hmac(), key),
                auth_message.as_bytes(),
            )
        };
        let stored = read_key("storedKey")?;
        let client_signature = sign(&stored);
        // Recover ClientKey per RFC 5802 section 3 and compare the digest
        // with StoredKey in constant time, always using the exact hash width.
        for (byte, mask) in client_key.iter_mut().zip(client_signature.as_ref()) {
            *byte ^= *mask;
        }
        let digest = digest::digest(self.mechanism.digest(), &client_key);
        if !bool::from(digest.as_ref().ct_eq(&stored)) {
            return Err(failure());
        }
        endpoints.authorize(tx, &user)?.ok_or_else(failure)?;
        let server_signature = sign(&read_key("serverKey")?);
        Ok(format!("v={}", BASE64.encode(server_signature.as_ref())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scram_names_decode_exactly_once() {
        assert_eq!(user_name("eve=3D2C=2C=3D").unwrap(), "eve=2C,=");
        assert_eq!(user_name("a.π").unwrap(), "a.π");
        for invalid in ["", "a,b", "a=", "a=2c", "a==3D", "a\0b"] {
            assert!(user_name(invalid).is_err());
        }
    }
}
