//! Standalone TLS transport. Build and validate a complete replacement
//! before swapping it into service. Each handshake uses one immutable
//! rustls configuration and retains that configuration for its lifetime.
use crate::error::{Error, Result};
use bson::{doc, Bson, Document};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, CertificateRevocationListDer, PrivateKeyDer},
    server::WebPkiClientVerifier,
    RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, RwLock,
    },
    time::SystemTime,
};
use x509_cert::{der::Decode, Certificate};
use zeroize::Zeroizing;

const DISABLED: u8 = 0;
const ALLOW: u8 = 1;
const PREFER: u8 = 2;
const REQUIRE: u8 = 3;
const TLS: [&str; 4] = ["disabled", "allowTLS", "preferTLS", "requireTLS"];
const SSL: [&str; 4] = ["disabled", "allowSSL", "preferSSL", "requireSSL"];
const MAX_PEM_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Default)]
pub(crate) struct Options {
    mode: Option<String>,
    cert: Option<String>,
    ca: Option<String>,
    crl: Option<String>,
    disabled: Option<String>,
    optional: bool,
}

#[derive(Clone)]
struct Identity {
    config: Arc<ServerConfig>,
    subject: String,
    expires: bson::DateTime,
}

struct Configured {
    paths: Options,
    current: RwLock<Identity>,
}

#[derive(Default)]
pub(crate) struct Listener {
    mode: AtomicU8,
    configured: Option<Configured>,
}

fn invalid(message: &str) -> Error {
    Error::new(140, "InvalidSSLConfiguration", message)
}

fn pem(path: &str, problem: &str) -> Result<Zeroizing<Vec<u8>>> {
    let path = Path::new(path);
    let metadata = path.metadata().map_err(|_| invalid(problem))?;
    if !metadata.is_file() || metadata.len() > MAX_PEM_BYTES {
        return Err(invalid(problem));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_PEM_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| invalid(problem))?;
    if bytes.len() as u64 > MAX_PEM_BYTES {
        return Err(invalid(problem));
    }
    Ok(bytes)
}

impl Options {
    pub fn argument<'a>(
        &mut self,
        key: &str,
        rest: &mut impl Iterator<Item = &'a String>,
    ) -> std::result::Result<bool, String> {
        let field = match key {
            "--tlsMode" | "--sslMode" => &mut self.mode,
            "--tlsCAFile" | "--sslCAFile" => &mut self.ca,
            "--tlsCertificateKeyFile" | "--sslPEMKeyFile" => &mut self.cert,
            "--tlsCRLFile" | "--sslCRLFile" => &mut self.crl,
            "--tlsDisabledProtocols" | "--sslDisabledProtocols" => &mut self.disabled,
            "--tlsAllowConnectionsWithoutCertificates"
            | "--sslAllowConnectionsWithoutCertificates" => {
                self.optional = true;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        let value = rest
            .next()
            .ok_or_else(|| format!("{key} requires a value"))?;
        if field.is_some() {
            return Err(format!("duplicate TLS option {key}"));
        }
        *field = Some(if key == "--sslMode" {
            let index = SSL
                .iter()
                .position(|v| *v == value)
                .ok_or("invalid --sslMode")?;
            TLS[index].to_string()
        } else {
            value.clone()
        });
        Ok(true)
    }

    fn versions(&self) -> Result<Vec<&'static rustls::SupportedProtocolVersion>> {
        let mut versions = rustls::DEFAULT_VERSIONS.to_vec();
        if let Some(list) = &self.disabled {
            if !matches!(list.as_str(), "none" | "") {
                for name in list.split(',') {
                    let version = match name {
                        "TLS1_0" | "TLS1_1" => continue, // unsupported even by default
                        "TLS1_2" => rustls::ProtocolVersion::TLSv1_2,
                        "TLS1_3" => rustls::ProtocolVersion::TLSv1_3,
                        _ => return Err(invalid("Invalid TLS protocol name")),
                    };
                    versions.retain(|v| v.version != version);
                }
            }
        }
        if versions.is_empty() {
            return Err(invalid("All supported TLS protocols are disabled"));
        }
        Ok(versions)
    }

    pub fn configure(self, net: &mut Document) -> std::result::Result<Listener, String> {
        let specified = self.mode.as_deref().unwrap_or("disabled");
        let mode = TLS
            .iter()
            .position(|v| *v == specified)
            .ok_or("invalid --tlsMode")? as u8;
        let mut parsed = Document::new();
        if let Some(ca) = &self.ca {
            parsed.insert("CAFile", ca);
        }
        if let Some(crl) = &self.crl {
            parsed.insert("CRLFile", crl);
        }
        if self.optional {
            parsed.insert("allowConnectionsWithoutCertificates", true);
        }
        if let Some(cert) = &self.cert {
            parsed.insert("certificateKeyFile", cert);
        }
        if let Some(disabled) = &self.disabled {
            if disabled.is_empty() {
                parsed.insert("disabledProtocols", true);
            } else {
                parsed.insert("disabledProtocols", disabled);
            }
        }
        if mode == DISABLED && !parsed.is_empty() {
            return Err("TLS files require an enabled --tlsMode".into());
        }
        if let Some(mode) = &self.mode {
            parsed.insert("mode", mode);
        }
        if !parsed.is_empty() {
            net.insert("tls", parsed);
        }
        if mode == DISABLED {
            return Ok(Listener::default());
        }
        let current = self.load().map_err(|e| e.to_string())?;
        Ok(Listener {
            mode: AtomicU8::new(mode),
            configured: Some(Configured {
                paths: self,
                current: RwLock::new(current),
            }),
        })
    }

    fn load(&self) -> Result<Identity> {
        const BAD_KEY: &str = "Can not set up PEM key file.";
        const BAD_CA: &str = "Can not load certificate authority file.";
        const BAD_CRL: &str = "Can not load certificate revocation list.";
        let versions = self.versions()?;
        let path = self
            .cert
            .as_deref()
            .ok_or_else(|| invalid("TLS requires --tlsCertificateKeyFile"))?;
        let ca = self
            .ca
            .as_deref()
            .ok_or_else(|| invalid("TLS requires --tlsCAFile"))?;
        let bytes = pem(path, BAD_KEY)?;
        let chain = CertificateDer::pem_slice_iter(&bytes)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| invalid(BAD_KEY))?;
        let key = PrivateKeyDer::from_pem_slice(&bytes).map_err(|_| invalid(BAD_KEY))?;
        let leaf = chain.first().ok_or_else(|| invalid(BAD_KEY))?;
        let cert = Certificate::from_der(leaf.as_ref()).map_err(|_| invalid(BAD_KEY))?;
        let validity = cert.tbs_certificate.validity;
        let now = SystemTime::now();
        if now < validity.not_before.to_system_time() || now > validity.not_after.to_system_time() {
            return Err(invalid("Server certificate is outside its validity period"));
        }
        let subject = cert.tbs_certificate.subject.to_string();
        let expires = bson::DateTime::from_system_time(validity.not_after.to_system_time());
        let ca = pem(ca, BAD_CA)?;
        let mut roots = RootCertStore::empty();
        for item in CertificateDer::pem_slice_iter(&ca) {
            roots
                .add(item.map_err(|_| invalid(BAD_CA))?)
                .map_err(|_| invalid(BAD_CA))?;
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut verify =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone());
        if self.optional {
            verify = verify.allow_unauthenticated();
        }
        if let Some(path) = &self.crl {
            let bytes = pem(path, BAD_CRL)?;
            let crls = CertificateRevocationListDer::pem_slice_iter(&bytes)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|_| invalid(BAD_CRL))?;
            if crls.is_empty() {
                return Err(invalid(BAD_CRL));
            }
            verify = verify.with_crls(crls).enforce_revocation_expiration();
        }
        let verifier = verify
            .build()
            .map_err(|_| invalid(if self.crl.is_some() { BAD_CRL } else { BAD_CA }))?;
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&versions)
            .map_err(|_| invalid("Invalid TLS protocol configuration"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .map_err(|_| invalid(BAD_KEY))?;
        Ok(Identity {
            config: Arc::new(config),
            subject,
            expires,
        })
    }
}

impl Listener {
    pub fn for_router(&mut self) -> Self {
        // Both sockets start with the same immutable TLS identity. Mode
        // transitions and future certificate rotations are independent.
        Self {
            mode: AtomicU8::new(*self.mode.get_mut()),
            configured: self.configured.as_mut().map(|c| Configured {
                paths: c.paths.clone(),
                current: RwLock::new(
                    c.current
                        .get_mut()
                        .expect("unused startup listener")
                        .clone(),
                ),
            }),
        }
    }

    pub fn rotate(&self) -> Result<bool> {
        let Some(configured) = &self.configured else {
            return Ok(false);
        };
        let replacement = configured.paths.load()?;
        *configured
            .current
            .write()
            .map_err(|_| invalid("TLS configuration lock failed"))? = replacement;
        Ok(true)
    }

    pub fn status(&self) -> Result<Option<Document>> {
        let Some(configured) = &self.configured else {
            return Ok(None);
        };
        let live = configured
            .current
            .read()
            .map_err(|_| invalid("TLS configuration lock failed"))?;
        Ok(Some(
            doc! {"SSLServerSubjectName":&live.subject,"SSLServerCertificateExpirationDate":live.expires},
        ))
    }

    pub fn mode(&self, key: &str) -> &'static str {
        let modes = if key == "sslMode" { SSL } else { TLS };
        modes[self.mode.load(Ordering::Acquire) as usize]
    }

    pub fn set(&self, key: &str, v: &Bson) -> Result<Document> {
        let modes = if key == "sslMode" { SSL } else { TLS };
        let text = match v {
            Bson::String(s) => s.clone(),
            Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
                v.to_string()
            }
            _ => {
                let mut msg = format!(
                    "Unsupported type {} (value: '{key}: ",
                    crate::command::bson_type_name(v)
                )
                .into_bytes();
                crate::bson_diagnostic::value(&mut msg, v)?;
                msg.extend_from_slice(format!("') for setParameter: {key}").as_bytes());
                return Err(Error::from_bytes(2, "BadValue", msg));
            }
        };
        let next = modes.iter().position(|s| *s == text).ok_or_else(|| {
            Error::bad_value(format!(
                "Invalid {key} setting '{text}', expected one of: 'disabled', '{}', '{}', or '{}'",
                modes[1], modes[2], modes[3]
            ))
        })? as u8;
        let previous = self
            .mode
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                matches!((old, next), (ALLOW, PREFER) | (PREFER, REQUIRE)).then_some(next)
            })
            .map_err(|current| {
                Error::bad_value(format!(
                    "Illegal state transition for {key}, attempt to change from {} to {text}",
                    modes[current as usize]
                ))
            })?;
        Ok(doc! {"was":modes[previous as usize],"ok":1.0})
    }
}

pub(crate) trait Channel: Read + Write {}
impl<T: Read + Write> Channel for T {}

// Mixed-mode listeners inspect a prefix before handing off to the TLS or
// MongoDB parser. Replay every byte, including across fragmented TCP reads.
struct Prefixed {
    prefix: io::Cursor<[u8; 12]>,
    stream: TcpStream,
}

impl Read for Prefixed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.prefix.position() < 12 {
            self.prefix.read(buf)
        } else {
            self.stream.read(buf)
        }
    }
}

impl Write for Prefixed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(crate) struct Accepted {
    pub stream: Box<dyn Channel>,
    pub subject: Option<String>,
}

impl Accepted {
    fn plain(stream: impl Channel + 'static) -> Self {
        Self {
            stream: Box::new(stream),
            subject: None,
        }
    }
}

pub(crate) fn accept(mut stream: TcpStream, listener: Option<&Listener>) -> io::Result<Accepted> {
    let Some(listener) = listener else {
        return Ok(Accepted::plain(stream));
    };
    let Some(tls) = &listener.configured else {
        return Ok(Accepted::plain(stream));
    };
    let mut prefix = io::Cursor::new([0u8; 12]);
    if listener.mode.load(Ordering::Acquire) == REQUIRE {
        // Never fall back to the plaintext parser on a TLS-only listener.
        prefix.set_position(12);
    } else {
        let bytes = prefix.get_mut();
        stream.read_exact(bytes)?;
        // A request's responseTo is zero. Checking it avoids mistaking
        // a valid MongoDB frame length ending in 0x0316 for ClientHello.
        let hello = bytes.starts_with(&[22, 3]) && bytes[8..12] != [0; 4];
        if !hello {
            if listener.mode.load(Ordering::Acquire) == REQUIRE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "TLS is required",
                ));
            }
            return Ok(Accepted::plain(Prefixed { prefix, stream }));
        }
    }
    let config = tls
        .current
        .read()
        .map_err(|_| io::Error::other("TLS configuration lock failed"))?
        .config
        .clone();
    let mut connection = ServerConnection::new(config).map_err(io::Error::other)?;
    let mut socket = Prefixed { prefix, stream };
    while connection.is_handshaking() {
        connection.complete_io(&mut socket)?;
    }
    // WebPKI has checked the chain, time, clientAuth usage and possession
    // of the private key. Only a validated leaf can supply an identity.
    let subject = connection
        .peer_certificates()
        .and_then(|chain| chain.first())
        .and_then(|leaf| Certificate::from_der(leaf.as_ref()).ok())
        .map(|leaf| leaf.tbs_certificate.subject.to_string())
        .filter(|name| !name.is_empty());
    Ok(Accepted {
        stream: Box::new(StreamOwned::new(connection, socket)),
        subject,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_require_one_consistent_mode_and_usable_files() {
        for suffix in [
            "--tlsMode invalid",
            "--tlsMode requireTLS",
            "--tlsCAFile missing",
            "--tlsMode disabled --tlsCertificateKeyFile missing",
            "--tlsMode disabled --sslMode requireSSL",
            "--sslMode requireTLS",
            "--tlsAllowConnectionsWithoutCertificates",
            "--tlsMode preferTLS --tlsCertificateKeyFile missing --tlsCAFile missing",
            "--tlsCRLFile",
            "--tlsDisabledProtocols",
        ] {
            let args = ["mako-mongodb", "--dbpath", "data"]
                .into_iter()
                .chain(suffix.split_whitespace())
                .map(str::to_owned)
                .collect();
            assert!(crate::startup::Startup::parse(args).is_err(), "{suffix}");
        }
        let args = ["mako-mongodb", "--dbpath", "data", "--sslMode", "disabled"]
            .map(str::to_owned)
            .to_vec();
        let startup = crate::startup::Startup::parse(args).unwrap().unwrap();
        assert_eq!(startup.tls.mode("tlsMode"), "disabled");
        assert!(startup.tls.status().unwrap().is_none());
        assert!(!startup.tls.rotate().unwrap());
        assert_eq!(
            startup
                .tls
                .set("tlsMode", &"allowTLS".into())
                .unwrap_err()
                .code,
            2
        );
    }

    #[test]
    fn protocol_selection_never_falls_back_to_unsupported_versions() {
        let mut options = Options::default();
        for (disabled, count) in [
            ("none", 2),
            ("TLS1_0,TLS1_1", 2),
            ("TLS1_2", 1),
            ("TLS1_3", 1),
        ] {
            options.disabled = Some(disabled.into());
            assert_eq!(options.versions().unwrap().len(), count);
        }
        for disabled in ["TLS1_3,TLS1_2", "tls1.2", "TLS1_0, TLS1_1"] {
            options.disabled = Some(disabled.into());
            assert_eq!(options.versions().unwrap_err().code, 140);
        }
    }

    #[test]
    fn concurrent_promotions_update_both_aliases_once() {
        let listener = Listener {
            mode: AtomicU8::new(ALLOW),
            configured: None,
        };
        assert!(listener.set("sslMode", &"requireSSL".into()).is_err());
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| listener.set("tlsMode", &"preferTLS".into())))
                .collect();
            let previous: Vec<_> = handles
                .into_iter()
                .filter_map(|j| j.join().unwrap().ok())
                .collect();
            assert_eq!(previous, [doc! {"was":"allowTLS","ok":1.0}]);
        });
        assert_eq!(
            listener.set("sslMode", &"requireSSL".into()).unwrap(),
            doc! {"was":"preferSSL","ok":1.0}
        );
        assert_eq!(listener.mode("tlsMode"), "requireTLS");
        assert!(listener.set("tlsMode", &"allowTLS".into()).is_err());
    }
}
