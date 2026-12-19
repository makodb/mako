//! Connection-local authentication. A failed or out-of-order exchange
//! consumes the outstanding challenge without authenticating the peer.
use super::{
    credentials::Mechanism,
    exchange::{Exchange, MAX_PAYLOAD},
    identity::{Endpoints, Login},
    scram::Challenge,
    *,
};
use std::net::SocketAddr;

pub(super) fn failure() -> Error {
    Error::new(18, "AuthenticationFailed", "Authentication failed.")
}

fn protocol(text: &str) -> Error {
    Error::new(17, "ProtocolError", text)
}

enum Pending {
    Negotiation,
    Proof(Challenge),
    Acknowledge(Login),
}

#[derive(Default)]
pub(crate) struct Connection {
    connection_id: Option<i64>,
    endpoints: Endpoints,
    pending: Option<Pending>,
    login: Option<Login>,
}

type Backend<'a> = Option<(&'a Store, &'a mut Worker)>;

impl Connection {
    pub(crate) fn owner(&self) -> Option<access::Owner> {
        self.login.as_ref().map(access::Owner::new)
    }

    pub(crate) fn socket(&mut self, peer: SocketAddr, local: SocketAddr) {
        self.endpoints = Endpoints::from_socket(peer, local);
    }

    pub(crate) fn begin(&mut self, id: i64) {
        // Embedded callers can switch connection ids on a Context. Never
        // carry over another connection's authentication or SASL challenge.
        if self.connection_id.replace(id).is_some_and(|old| old != id) {
            *self = Self {
                connection_id: Some(id),
                ..Self::default()
            };
        }
    }

    pub(crate) fn authorize(
        &mut self,
        config: Config,
        command: &Document,
        raw: Option<&[u8]>,
        store: &Store,
        worker: &mut Worker,
    ) -> Result<Option<access::Scope>> {
        if !config.enabled {
            return Ok(None);
        }
        let name = crate::command::command_name(command)?;
        let mut permissions = access::Access::default();
        if let Some(login) = &self.login {
            let grants = store.read_transaction(worker, |tx| {
                let Some(user) = login.current(tx)? else {
                    return Ok(None);
                };
                self.endpoints.authorize(tx, &user)
            })?;
            if let Some(grants) = grants {
                permissions.owner = Some(access::Owner::new(login));
                permissions.inherited = grants;
            } else {
                self.login = None;
            }
        }
        if self.login.is_none()
            && config.localhost
            && self.endpoints.client.is_some_and(|ip| ip.is_loopback())
        {
            permissions.localhost =
                !store.read_transaction(worker, |tx| tx.has_authorization_records())?;
        }
        permissions.enter(command, name, raw).map(Some)
    }

    pub(crate) fn execute(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        name: &str,
        backend: Backend<'_>,
    ) -> Result<Document> {
        let req = if name == "logout" {
            Request::parse(command, raw, name, false)?
        } else {
            Request::stable(command, raw, name)?
        };
        let db = command.get_str("$db").map_err(|_| missing("request.$db"))?;
        let exchange = Exchange::parse(&req, name)?;
        if req.help_requested()? {
            return Ok(doc! {"help":format!("help for: {name} {}",exchange::help(name)),"ok":1.0});
        }
        crate::operation::set_deadline(req.options(false)?);
        let mut result = match name {
            "logout" => {
                self.pending = None;
                if self.login.as_ref().is_some_and(|login| login.name.db == db) {
                    self.login = None;
                }
                Document::new()
            }
            "saslStart" => self.start(db, &exchange, backend)?,
            "saslContinue" => self.step(db, &exchange, backend)?,
            // X.509 requires verified client certificate information.
            _ => {
                self.pending = None;
                return Err(failure());
            }
        };
        result.insert("ok", 1.0);
        Ok(result)
    }

    fn start(
        &mut self,
        db: &str,
        exchange: &Exchange<'_>,
        backend: Backend<'_>,
    ) -> Result<Document> {
        self.pending = None;
        let name = exchange.mechanism.ok_or_else(failure)?;
        let disabled = |message| Error::new(334, "MechanismUnavailable", message);
        if name == "MONGODB-X509" || (db == "$external" && Mechanism::parse(name).is_some()) {
            return Err(disabled(format!(
                "Unsupported mechanism '{name}' on authentication database '{db}'"
            )));
        }
        let mechanism = Mechanism::parse(name).ok_or_else(|| {
            disabled(format!(
                "Received authentication for mechanism {name} which is not enabled"
            ))
        })?;
        let skip_empty = match exchange.options.and_then(|d| d.get("skipEmptyExchange")) {
            None => false,
            Some(Bson::Boolean(skip)) => *skip,
            _ => return Err(failure()),
        };
        if exchange.payload.len() > MAX_PAYLOAD {
            return Err(failure());
        }
        let (store, worker) = backend.ok_or_else(failure)?;
        let state = store
            .read_transaction(worker, |tx| {
                Challenge::start(tx, db, mechanism, &exchange.payload, skip_empty)
            })
            .map_err(|e| if e.code == 334 { e } else { failure() })?;
        let response = exchange.reply(false, &state.server_first);
        self.pending = Some(Pending::Proof(state));
        Ok(response)
    }

    fn step(
        &mut self,
        db: &str,
        exchange: &Exchange<'_>,
        backend: Backend<'_>,
    ) -> Result<Document> {
        let pending = self
            .pending
            .take()
            .ok_or_else(|| protocol("No SASL session state found"))?;
        if matches!(pending, Pending::Negotiation) {
            return Err(protocol("saslContinue must follow saslStart"));
        }
        if exchange.id != Some(1) {
            return Err(protocol("sasl: Mismatched conversation id"));
        }
        if exchange.payload.len() > MAX_PAYLOAD {
            return Err(failure());
        }
        let (store, worker) = backend.ok_or_else(failure)?;
        let (login, signature) = match pending {
            Pending::Proof(challenge) if challenge.login.name.db == db => {
                let signature = store
                    .read_transaction(worker, |tx| {
                        challenge.verify(tx, &self.endpoints, &exchange.payload)
                    })
                    .map_err(|_| failure())?;
                if !challenge.skip_empty {
                    self.pending = Some(Pending::Acknowledge(challenge.login));
                    return Ok(exchange.reply(false, &signature));
                }
                (challenge.login, signature)
            }
            Pending::Acknowledge(login) if login.name.db == db && exchange.payload.is_empty() => {
                store
                    .read_transaction(worker, |tx| {
                        let user = login.current(tx)?.ok_or_else(failure)?;
                        self.endpoints.authorize(tx, &user)?.ok_or_else(failure)?;
                        Ok(())
                    })
                    .map_err(|_| failure())?;
                (login, String::new())
            }
            _ => return Err(failure()),
        };
        if self
            .login
            .as_ref()
            .is_some_and(|existing| existing.name != login.name || existing.id != login.id)
        {
            return Err(failure());
        }
        self.login = Some(login);
        Ok(exchange.reply(true, &signature))
    }

    pub(crate) fn status(
        &mut self,
        mut reply: Document,
        store: &Store,
        worker: &mut Worker,
    ) -> Result<Document> {
        let Some(login) = self.login.as_ref() else {
            return Ok(reply);
        };
        let Ok(info) = reply.get_document_mut("authInfo") else {
            return Ok(reply);
        };
        let current = store.read_transaction(worker, |tx| {
            let Some(user) = login.current(tx)? else {
                return Ok(None);
            };
            self.endpoints.authorize(tx, &user)
        })?;
        if let Some(grants) = current {
            info.insert(
                "authenticatedUsers",
                vec![doc! {"user":&login.name.name,"db":&login.name.db}],
            );
            info.insert("authenticatedUserRoles", role_array(&grants.roles));
            if info.contains_key("authenticatedUserPrivileges") {
                info.insert(
                    "authenticatedUserPrivileges",
                    privilege::docs(&grants.grants),
                );
            }
        } else {
            self.login = None;
        }
        Ok(reply)
    }

    pub(crate) fn hello(
        &mut self,
        command: &Document,
        reply: &mut Document,
        store: &Store,
        worker: &mut Worker,
    ) -> Result<()> {
        if let Some(value) = command.get("saslSupportedMechs") {
            let name = qualified_name(value)?;
            self.pending = Some(Pending::Negotiation);
            let account = store.read_transaction(worker, |tx| tx.user(&name))?;
            if let Some(credentials) = account
                .as_ref()
                .and_then(|d| d.get_document("credentials").ok())
            {
                let methods: Vec<_> = Mechanism::ALL
                    .into_iter()
                    .rev()
                    .map(Mechanism::name)
                    .filter(|n| credentials.contains_key(*n))
                    .collect();
                if !methods.is_empty() {
                    reply.insert("saslSupportedMechs", methods);
                }
            }
        }
        if let Some(value) = command.get("speculativeAuthenticate").filter(|v| !null(v)) {
            let spec = value
                .as_document()
                .ok_or_else(|| wrong_type("hello.speculativeAuthenticate", value, "object"))?;
            let first = spec.keys().next().ok_or_else(|| {
                Error::bad_value("hello.speculativeAuthenticate must be a non-empty Object")
            })?;
            match first.as_str() {
                Some("authenticate") => self.pending = None,
                Some("saslStart") => {
                    // The nested request uses "db". Failure is advisory and
                    // drivers can retry with an explicit saslStart request.
                    self.pending = None;
                    if let Ok(result) = self.speculate(spec, store, worker) {
                        reply.insert("speculativeAuthenticate", result);
                    }
                }
                _ => {
                    return Err(Error::new(
                        51769,
                        "Location51769",
                        format!("hello.speculativeAuthenticate unknown command: {first}"),
                    ))
                }
            }
        }
        Ok(())
    }

    fn speculate(
        &mut self,
        spec: &Document,
        store: &Store,
        worker: &mut Worker,
    ) -> Result<Document> {
        let mut body = spec.clone();
        let db = body
            .remove("db")
            .unwrap_or_else(|| Bson::String("admin".into()));
        if db.as_str().is_none() || body.contains_key("$db") {
            return Err(failure());
        }
        body.insert("$db", db);
        let req = Request::stable(&body, None, "saslStart")?;
        let exchange = Exchange::parse(&req, "saslStart")?;
        self.start(
            body.get_str("$db").map_err(|_| failure())?,
            &exchange,
            Some((store, worker)),
        )
    }
}

fn qualified_name(value: &Bson) -> Result<Name> {
    if let Some(pair) = value.as_str() {
        let (db, user) = pair.split_once('.').ok_or_else(|| {
            Error::bad_value("UserName must contain a '.' separated database.user pair")
        })?;
        return Ok(Name::new(db, user));
    }
    let Some(fields) = value.as_document() else {
        return Err(Error::new(
            14,
            "TypeMismatch",
            format!(
                "BSON field 'hello.saslSupportedMechs' is the wrong type '{}', expected types '[']",
                crate::command::bson_type_name(value)
            ),
        ));
    };
    for (key, item) in fields {
        if matches!(key.as_str(), Some("db" | "user")) && item.as_str().is_none() {
            return Err(Error::bad_value(format!(
                "UserName must contain a string field named: {key}. But, has type {}",
                crate::command::bson_type_name(item)
            )));
        }
    }
    users::selection(value, "")
}
