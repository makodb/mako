//! MongoDB SCRAM verifier creation. Only salts, iteration counts and derived
//! verifier keys belong in the durable user catalog.
use super::*;
use ::md5::{Digest, Md5};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ring::{
    digest, hmac, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::num::NonZeroU32;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mechanism {
    Sha1,
    Sha256,
}

impl Mechanism {
    pub const ALL: [Self; 2] = [Self::Sha1, Self::Sha256];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "SCRAM-SHA-1",
            Self::Sha256 => "SCRAM-SHA-256",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }

    pub fn digest(self) -> &'static digest::Algorithm {
        match self {
            Self::Sha1 => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            Self::Sha256 => &digest::SHA256,
        }
    }

    pub fn hmac(self) -> hmac::Algorithm {
        match self {
            Self::Sha1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            Self::Sha256 => hmac::HMAC_SHA256,
        }
    }

    fn prepare(
        self,
        user: &str,
        password: &str,
        digest_password: bool,
    ) -> Result<Zeroizing<String>> {
        match self {
            // This legacy password preprocessing is only used by SCRAM-SHA-1.
            Self::Sha1 if digest_password => {
                let mut hash = Md5::new();
                hash.update(user.as_bytes());
                hash.update(b":mongo:");
                hash.update(password.as_bytes());
                Ok(Zeroizing::new(format!("{:x}", hash.finalize())))
            }
            Self::Sha1 => Ok(Zeroizing::new(password.to_owned())),
            Self::Sha256 if !digest_password => Err(Error::bad_value(
                "Use of SCRAM-SHA-256 requires undigested passwords",
            )),
            Self::Sha256 if password.is_empty() => Err(Error::new(
                50687,
                "Location50687",
                "Error preflighting UTF-8 conversion: U_STRING_NOT_TERMINATED_WARNING",
            )),
            Self::Sha256 => stringprep::saslprep(password)
                .map(|v| Zeroizing::new(v.into_owned()))
                .map_err(|_| {
                    Error::new(
                        50692,
                        "Location50692",
                        "Error preflighting normalization: U_STRINGPREP_PROHIBITED_ERROR",
                    )
                }),
        }
    }

    fn verifier(self, prepared: &str, iterations: u32) -> Result<Document> {
        let algorithm = match self {
            Self::Sha1 => pbkdf2::PBKDF2_HMAC_SHA1,
            Self::Sha256 => pbkdf2::PBKDF2_HMAC_SHA256,
        };
        let width = self.digest().output_len();
        let mut salt = vec![0u8; width - 4];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| Error::new(1, "InternalError", "credential salt generation failed"))?;
        let mut salted = Zeroizing::new(vec![0u8; width]);
        pbkdf2::derive(
            algorithm,
            NonZeroU32::new(iterations).unwrap(),
            &salt,
            prepared.as_bytes(),
            &mut salted,
        );
        let key = hmac::Key::new(self.hmac(), &salted);
        let client = hmac::sign(&key, b"Client Key");
        let stored = digest::digest(self.digest(), client.as_ref());
        let server = hmac::sign(&key, b"Server Key");
        Ok(
            doc! {"iterationCount":iterations as i32,"salt":BASE64.encode(salt),
            "storedKey":BASE64.encode(stored.as_ref()),"serverKey":BASE64.encode(server.as_ref())},
        )
    }
}

pub(super) fn derive(
    name: &Name,
    password: Option<&str>,
    digest_password: bool,
    mechanisms: Option<&[&str]>,
    settings: &super::Settings,
) -> Result<Document> {
    if name.db == "$external" {
        if password.is_some() {
            return Err(Error::bad_value(
                "Cannot set the password for users defined on the '$external' database",
            ));
        }
        return Ok(doc! {"external":true});
    }
    let password=password.ok_or_else(||Error::bad_value("Must provide a 'pwd' field for all user documents, except those with '$external' as the user's source db"))?;
    if let Some(names) = mechanisms {
        for name in names {
            if Mechanism::parse(name).is_none() {
                return Err(Error::bad_value(format!("Unknown auth mechanism '{name}'")));
            }
            if !settings.supports(name) {
                return Err(Error::bad_value(format!(
                    "{name} not supported in authMechanisms"
                )));
            }
        }
    }
    let mut prepared = Vec::new();
    for m in Mechanism::ALL {
        if settings.supports(m.name()) && mechanisms.is_none_or(|values| values.contains(&m.name()))
        {
            prepared.push((m, m.prepare(&name.name, password, digest_password)?));
        }
    }
    let mut result = Document::new();
    for (m, secret) in prepared {
        crate::session_cache::check_interrupt()?;
        result.insert(m.name(), m.verifier(&secret, settings.iterations(m))?);
    }
    if result.is_empty() {
        return Err(Error::bad_value(
            "User document needs 'credentials' field to be a non-empty object",
        ));
    }
    Ok(result)
}
