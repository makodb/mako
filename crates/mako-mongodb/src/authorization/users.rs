//! User updates keep their stable UUID, replace only supplied fields, and
//! preserve the existing salt whenever a mechanism is retained without a pwd.
use super::*;
use crate::query::Query;

pub(super) const COMMANDS: &[&str] = &[
    "createUser",
    "dropAllUsersFromDatabase",
    "dropUser",
    "grantRolesToUser",
    "revokeRolesFromUser",
    "updateUser",
    "usersInfo",
];

fn corrupt() -> Error {
    Error::new(1, "InternalError", "invalid stored user record")
}

pub(super) fn identity(user: &Document) -> Result<Name> {
    Ok(Name::new(
        user.get_str("db").map_err(|_| corrupt())?,
        user.get_str("user").map_err(|_| corrupt())?,
    ))
}

pub(super) fn direct(user: &Document) -> Result<Vec<Name>> {
    let db = user.get_str("db").map_err(|_| corrupt())?;
    Name::roles(user.get_array("roles").map_err(|_| corrupt())?, db)
}

pub(super) fn remove_roles(
    tx: &mut DocumentTransaction<'_>,
    remove: impl Fn(&Name) -> bool,
) -> Result<()> {
    let mut changed = Vec::new();
    tx.visit_users(|mut user| {
        let mut roles = direct(&user)?;
        let before = roles.len();
        roles.retain(|role| !remove(role));
        if before != roles.len() {
            user.insert("roles", role_array(&roles));
            changed.push(user);
        }
        Ok(())
    })?;
    for user in changed {
        tx.save_user(&identity(&user)?, Some(&user))?;
    }
    Ok(())
}

#[derive(Default)]
struct Input<'a> {
    password: Option<&'a str>,
    digest: Option<bool>,
    mechanisms: Option<Vec<&'a str>>,
    custom: Option<&'a Document>,
    roles: Option<Vec<Name>>,
    restrictions: Option<Vec<Document>>,
}

#[derive(Default)]
struct UserInfo<'a> {
    privileges: bool,
    credentials: bool,
    restrictions: bool,
    hide_custom: bool,
    filter: Option<&'a Document>,
    any_db: bool,
    names: Option<Vec<Name>>,
}

pub(super) fn selection(value: &Bson, db: &str) -> Result<Name> {
    if let Some(d) = value.as_document() {
        for key in d.keys() {
            if !matches!(key.as_str(), Some("db" | "user")) {
                return Err(Error::bad_value(format!(
                    "UserName contains an unknown field named: '{key}"
                )));
            }
        }
    }
    Name::parse(value, db, "user", "UserName")
}

impl UserInfo<'_> {
    fn select(&mut self, value: &Bson, db: &str) -> Result<()> {
        if value
            .as_document()
            .and_then(|d| d.get("forAllDBs"))
            .map(crate::operation_command::truthy)
            .transpose()?
            .unwrap_or(false)
        {
            self.any_db = true;
        } else if crate::key::numeric_i64(value)? != Some(1) {
            let values = value
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(value));
            self.names = Some(
                values
                    .iter()
                    .map(|v| selection(v, db))
                    .collect::<Result<_>>()?,
            );
        }
        Ok(())
    }

    fn detailed(&self) -> bool {
        self.privileges || self.restrictions
    }

    fn describe(&self, db: &str, tx: &mut DocumentTransaction<'_>) -> Result<Document> {
        let mut result = Vec::new();
        if self.detailed() {
            let Some(names) = self.names.as_ref().filter(|_| self.filter.is_none()) else {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "Privilege or restriction details require exact-match usersInfo queries",
                ));
            };
            let graph = Graph::load(tx)?;
            for name in names {
                if let Some(user) = tx.user(name)? {
                    result.push(self.render(user, Some(&graph))?);
                }
            }
        } else {
            if self.names.as_ref().is_some_and(Vec::is_empty) {
                return Err(Error::bad_value("$or argument must be a non-empty array"));
            }
            let matcher = self
                .filter
                .map(|f| {
                    Query::parse_catalog(f, &crate::expression::Context::default().for_query())
                })
                .transpose()?;
            let selected = self
                .names
                .as_ref()
                .map(|v| v.iter().cloned().collect::<HashSet<_>>());
            let mut users = Vec::new();
            tx.visit_users(|doc| {
                let name = identity(&doc)?;
                if selected
                    .as_ref()
                    .map_or(self.any_db || name.db == db, |s| s.contains(&name))
                {
                    let row = self.render(doc, None)?;
                    if matcher
                        .as_ref()
                        .map(|q| q.matches(&row))
                        .transpose()?
                        .unwrap_or(true)
                    {
                        users.push((name, row));
                    }
                }
                Ok(())
            })?;
            users.sort_by(|a, b| (&a.0.name, &a.0.db).cmp(&(&b.0.name, &b.0.db)));
            result.extend(users.into_iter().map(|(_, d)| d));
        }
        Ok(doc! {"users":result,"ok":1.0})
    }

    fn render(&self, user: Document, graph: Option<&Graph>) -> Result<Document> {
        let mechanisms = user
            .get_document("credentials")
            .map_err(|_| corrupt())?
            .keys()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let Some(graph) = graph else {
            let mut row = Document::new();
            for (name, value) in user {
                match name.as_str() {
                    Some("credentials") if !self.credentials => continue,
                    Some("customData") if self.hide_custom => continue,
                    Some("authenticationRestrictions") => continue,
                    _ => {
                        row.insert(name, value);
                    }
                }
            }
            row.insert("mechanisms", mechanisms);
            return Ok(row);
        };
        let mut row = Document::new();
        for key in ["_id", "userId", "user", "db"] {
            row.insert(key, user.get(key).ok_or_else(corrupt)?.clone());
        }
        row.insert("mechanisms", mechanisms);
        if self.credentials {
            row.insert(
                "credentials",
                user.get_document("credentials")
                    .map_err(|_| corrupt())?
                    .clone(),
            );
        }
        if self.restrictions {
            if let Some(value) = user.get("authenticationRestrictions") {
                row.insert("authenticationRestrictions", value.clone());
            }
        }
        if !self.hide_custom {
            if let Some(data) = user.get("customData") {
                row.insert("customData", data.clone());
            }
        }
        let roles = direct(&user)?;
        let inherited = graph.resolve(&roles)?;
        row.insert("roles", role_array(&roles));
        if self.restrictions && !row.contains_key("authenticationRestrictions") {
            row.insert("authenticationRestrictions", Bson::Array(Vec::new()));
        }
        row.insert("inheritedRoles", role_array(&inherited.roles));
        row.insert("inheritedPrivileges", privilege::docs(&inherited.grants));
        row.insert(
            "inheritedAuthenticationRestrictions",
            inherited.restrictions,
        );
        Ok(row)
    }
}

pub(super) fn missing_user(name: &Name) -> Error {
    Error::new(
        11,
        "UserNotFound",
        format!(
            "Could not find user \"{}\" for db \"{}\"",
            name.name, name.db
        ),
    )
}

fn remove_all(tx: &mut DocumentTransaction<'_>, db: &str) -> Result<Document> {
    let mut names = Vec::new();
    tx.visit_users(|user| {
        let name = identity(&user)?;
        if name.db == db {
            names.push(name);
        }
        Ok(())
    })?;
    for name in &names {
        tx.save_user(name, None)?;
    }
    Ok(doc! {"n":names.len() as i32,"ok":1.0})
}

impl Input<'_> {
    fn validate(&self, name: &Name, action: &str, settings: &Settings) -> Result<Option<Document>> {
        if action == "updateUser"
            && self.password.is_none()
            && self.custom.is_none()
            && self.roles.is_none()
            && self.mechanisms.is_none()
            && self.restrictions.is_none()
        {
            return Err(Error::bad_value(
                "Must specify at least one field to update in updateUser",
            ));
        }
        if action == "createUser" && name.db == "local" {
            return Err(Error::bad_value(
                "Cannot create users in the local database",
            ));
        }
        if self.mechanisms.as_ref().is_some_and(Vec::is_empty)
            && (action != "createUser" || name.db == "$external" || self.password.is_some())
        {
            return Err(Error::bad_value("mechanisms field must not be empty"));
        }
        if matches!(action, "grantRolesToUser" | "revokeRolesFromUser")
            && self.roles.as_ref().is_some_and(Vec::is_empty)
        {
            return Err(Error::bad_value(format!(
                "{action} command requires a non-empty \"roles\" array"
            )));
        }
        // Derivation can be expensive. Run it before acquiring the store
        // write gate and recheck the account under the catalog transaction.
        if action == "createUser" || self.password.is_some() {
            return credentials::derive(
                name,
                self.password,
                self.digest.unwrap_or(true),
                self.mechanisms.as_deref(),
                settings,
            )
            .map(Some);
        }
        Ok(None)
    }

    fn apply(
        self,
        tx: &mut DocumentTransaction<'_>,
        name: Name,
        action: &str,
        verifiers: Option<Document>,
    ) -> Result<Document> {
        if action == "dropAllUsersFromDatabase" {
            return remove_all(tx, &name.db);
        }
        let current = tx.user(&name)?;
        if action == "dropUser" {
            if current.is_none() {
                return Err(Error::new(
                    11,
                    "UserNotFound",
                    format!("User '{name}' not found"),
                ));
            }
            tx.save_user(&name, None)?;
            return Ok(doc! {"ok":1.0});
        }
        let link = matches!(action, "grantRolesToUser" | "revokeRolesFromUser");
        if current.is_none()
            && (link || action == "updateUser" && self.mechanisms.is_some() && verifiers.is_none())
        {
            return Err(missing_user(&name));
        }
        if let Some(roles) = &self.roles {
            let graph = Graph::load(tx)?;
            for role in roles {
                if !graph.exists(role) {
                    return Err(role.missing());
                }
            }
        }
        let mut record = if action == "createUser" {
            if current.is_some() {
                return Err(Error::new(
                    51003,
                    "Location51003",
                    format!("User \"{name}\" already exists"),
                ));
            }
            if name.name.is_empty() {
                return Err(Error::bad_value(
                    "User document needs 'user' field to be non-empty",
                ));
            }
            doc! {"_id":format!("{}.{}",name.db,name.name),"userId":bson::Uuid::new(),"user":&name.name,"db":&name.db}
        } else {
            current
                .ok_or_else(|| Error::new(11, "UserNotFound", format!("User {name} not found")))?
        };

        if let Some(credentials) = verifiers {
            record.insert("credentials", credentials);
        } else if let Some(mechanisms) = &self.mechanisms {
            let credentials = record.get_document("credentials").map_err(|_| corrupt())?;
            if mechanisms.iter().any(|m| !credentials.contains_key(*m)) {
                return Err(Error::bad_value(
                    "mechanisms field must be a subset of previously set mechanisms",
                ));
            }
            let mut filtered = Document::new();
            for (key, value) in credentials {
                if key.as_str().is_some_and(|n| mechanisms.contains(&n)) {
                    filtered.insert(key, value.clone());
                }
            }
            record.insert("credentials", filtered);
        }
        if let Some(rules) = self.restrictions {
            if rules.is_empty() {
                record.remove("authenticationRestrictions");
            } else {
                record.insert("authenticationRestrictions", rules);
            }
        }
        if let Some(data) = self.custom {
            record.insert("customData", data.clone());
        }
        if let Some(mut roles) = self.roles {
            if link {
                let mut existing = direct(&record)?;
                if action == "grantRolesToUser" {
                    for id in roles {
                        if !existing.contains(&id) {
                            existing.push(id);
                        }
                    }
                } else {
                    existing.retain(|id| !roles.contains(id));
                }
                roles = existing;
            }
            record.insert("roles", role_array(&roles));
        }
        tx.save_user(&name, Some(&record))?;
        Ok(doc! {"ok":1.0})
    }
}

pub(super) fn execute(
    req: &Request<'_>,
    db: &str,
    action: &str,
    backend: Option<(&Store, &mut Worker, &Settings)>,
) -> Result<Document> {
    let mut input = Input::default();
    let mut info = UserInfo::default();
    let view = action == "usersInfo";
    let defining = matches!(action, "createUser" | "updateUser");
    let linking = matches!(action, "grantRolesToUser" | "revokeRolesFromUser");
    let mut seen = HashSet::new();
    for f in &req.fields.0[1..] {
        let val = f.value.as_ref();
        let path = || format!("{action}.{}", f.name);
        let array = || {
            val.as_array()
                .ok_or_else(|| wrong_type(&path(), val, "array"))
        };
        let object = || {
            val.as_document()
                .ok_or_else(|| wrong_type(&path(), val, "object"))
        };
        let key = f.name.as_str();
        let known = match key {
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            Some("roles") => defining || linking,
            Some(
                "pwd"
                | "digestPassword"
                | "customData"
                | "authenticationRestrictions"
                | "mechanisms",
            ) => defining,
            Some(
                "showPrivileges"
                | "showCredentials"
                | "showCustomData"
                | "showAuthenticationRestrictions"
                | "filter",
            ) => view,
            _ => false,
        };
        if !known {
            return Err(unknown(action, &f.name));
        }
        if f.is_null() {
            continue;
        }
        match key {
            Some("roles") => input.roles = Some(Name::roles(array()?, db)?),
            Some("pwd") => {
                input.password = Some(
                    val.as_str()
                        .ok_or_else(|| wrong_type(&path(), val, "string"))?,
                )
            }
            Some("digestPassword") => input.digest = Some(flag(val, &path())?),
            Some("mechanisms") => input.mechanisms = Some(name::string_list(val, &path())?),
            Some("customData") => input.custom = Some(object()?),
            Some("authenticationRestrictions") => {
                input.restrictions = Some(name::restrictions(array()?, &path())?)
            }
            Some("showPrivileges") => info.privileges = flag(val, &path())?,
            Some("showCredentials") => info.credentials = flag(val, &path())?,
            Some("showCustomData") => info.hide_custom = !flag(val, &path())?,
            Some("showAuthenticationRestrictions") => info.restrictions = flag(val, &path())?,
            Some("filter") => info.filter = Some(object()?),
            _ => unreachable!(),
        }
        f.check_duplicate(&mut seen, action)?;
    }
    if (linking || action == "createUser") && input.roles.is_none() {
        return Err(missing(&format!("{action}.roles")));
    }
    let target = match action {
        "usersInfo" => {
            info.select(&req.fields.0[0].value, db)?;
            String::new()
        }
        "dropAllUsersFromDatabase" => String::new(),
        _ => named_target(req, action)?,
    };
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: {action} no help defined"),"ok":1.0});
    }
    crate::operation::set_deadline(req.check_options(false, !view)?);
    let (store, worker, settings) =
        backend.ok_or_else(|| Error::unsupported("user commands require a document engine"))?;
    if view {
        return store.read_transaction(worker, |tx| info.describe(db, tx));
    }
    let name = Name::new(db, &target);
    let verifiers = input.validate(&name, action, settings)?;
    store.transaction(worker, |tx| input.apply(tx, name, action, verifiers))
}
