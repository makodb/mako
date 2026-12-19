//! Successful updates publish complete role definitions. The transaction
//! also removes inherited references when a role or database's roles go away.
use super::*;
use std::collections::{BTreeSet, VecDeque};

#[derive(Default)]
pub(super) struct Graph {
    entries: BTreeMap<Name, Role>,
}

#[derive(Clone)]
struct Role {
    name: Name,
    builtin: bool,
    roles: Vec<Name>,
    grants: Vec<Grant>,
    restrictions: Vec<Document>,
}

#[derive(Default)]
pub(super) struct Inherited {
    pub roles: Vec<Name>,
    pub grants: Vec<Grant>,
    pub restrictions: Vec<Vec<Document>>,
}

fn corrupt() -> Error {
    Error::new(1, "InternalError", "invalid stored role definition")
}

impl Role {
    fn decode(d: Document) -> Result<Self> {
        let db = d.get_str("db").map_err(|_| corrupt())?;
        let name = Name::new(db, d.get_str("role").map_err(|_| corrupt())?);
        let roles = Name::roles(d.get_array("roles").map_err(|_| corrupt())?, db)?;
        let grants = Grant::parse(
            d.get_array("privileges").map_err(|_| corrupt())?,
            "role.privileges",
        )?;
        let restrictions = name::restrictions(
            d.get_array("authenticationRestrictions")
                .map_err(|_| corrupt())?,
            "role.authenticationRestrictions",
        )?;
        Ok(Self {
            name,
            builtin: false,
            roles,
            grants,
            restrictions,
        })
    }

    fn encode(&self) -> Document {
        doc! {"role":&self.name.name,"db":&self.name.db,"roles":role_array(&self.roles),
        "privileges":privilege::docs(&self.grants),"authenticationRestrictions":self.restrictions.clone()}
    }

    fn information(&self, info: &Info, graph: &Graph) -> Result<Document> {
        let name = &self.name;
        let all = info.names.is_none();
        let mut result = if self.builtin {
            if all {
                doc! {"role":&name.name,"db":&name.db,"isBuiltin":true}
            } else {
                doc! {"db":&name.db,"role":&name.name}
            }
        } else {
            doc! {"_id":format!("{}.{}",name.db,name.name),"role":&name.name,"db":&name.db}
        };
        if !self.builtin && info.privileges {
            result.insert("privileges", privilege::docs(&self.grants));
        }
        result.insert("roles", role_array(&self.roles));
        let mut inherited = graph.resolve(&self.roles)?;
        if all && self.builtin {
            result.insert("inheritedRoles", role_array(&inherited.roles));
        }
        if self.builtin && info.privileges {
            result.insert("privileges", privilege::docs(&self.grants));
            if all {
                result.insert("inheritedPrivileges", privilege::docs(&self.grants));
            }
        }
        let mut restrictions = Vec::new();
        if !self.restrictions.is_empty() {
            restrictions.push(self.restrictions.clone());
        }
        if info.restrictions {
            result.insert("authenticationRestrictions", restrictions.clone());
        }
        if all && !self.builtin {
            result.insert("isBuiltin", false);
        }
        if !all || !self.builtin {
            result.insert("inheritedRoles", role_array(&inherited.roles));
            if info.privileges {
                let mut grants = self.grants.clone();
                // Direct privileges remain distinct from inherited ones on
                // the same resource in a rolesInfo result.
                grants.append(&mut inherited.grants);
                result.insert("inheritedPrivileges", privilege::docs(&grants));
            }
        }
        if info.restrictions {
            restrictions.append(&mut inherited.restrictions);
            result.insert("inheritedAuthenticationRestrictions", restrictions);
        }
        if !all {
            result.insert("isBuiltin", self.builtin);
        }
        Ok(result)
    }
}

fn modification(message: impl Into<String>) -> Error {
    Error::new(49, "InvalidRoleModification", message)
}

impl Graph {
    pub(super) fn load(tx: &mut DocumentTransaction<'_>) -> Result<Self> {
        let mut graph = Self::default();
        tx.visit_roles(|d| {
            let role = Role::decode(d)?;
            graph.entries.insert(role.name.clone(), role);
            Ok(())
        })?;
        Ok(graph)
    }

    fn get(&self, name: &Name) -> Option<Role> {
        if let Some(grants) = privilege::builtin(name) {
            return Some(Role {
                name: name.clone(),
                builtin: true,
                roles: Vec::new(),
                grants,
                restrictions: Vec::new(),
            });
        }
        self.entries.get(name).cloned()
    }

    pub(super) fn exists(&self, name: &Name) -> bool {
        self.entries.contains_key(name) || privilege::builtin(name).is_some()
    }

    // Use an iterative traversal so a long inheritance chain cannot overflow
    // the connection thread. A diamond contributes each role only once.
    pub(super) fn resolve(&self, names: &[Name]) -> Result<Inherited> {
        let mut out = Inherited::default();
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from(names.to_vec());
        while let Some(id) = queue.pop_front() {
            crate::session_cache::check_interrupt()?;
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(role) = self.get(&id) {
                queue.extend(role.roles);
                privilege::combine(&mut out.grants, &role.grants, false);
                if !role.restrictions.is_empty() {
                    out.restrictions.push(role.restrictions);
                }
            }
        }
        out.roles = seen.into_iter().collect();
        Ok(out)
    }

    fn check_grant(&self, role: &Name, names: &[Name]) -> Result<()> {
        for name in names {
            if name == role {
                return Err(modification(format!("Cannot grant role {role} to itself.")));
            }
            if role.db != "admin" && role.db != name.db {
                return Err(modification(format!(
                    "Roles on the '{}' database cannot be granted roles from other databases",
                    role.db
                )));
            }
            if !self.exists(name) {
                return Err(Error::new(
                    31,
                    "RoleNotFound",
                    format!("Cannot grant roles to '{role}': Could not find role: {name}"),
                ));
            }
        }
        if self.resolve(names)?.roles.contains(role) {
            return Err(modification(format!(
                "Granting roles to {role} would introduce a cycle in the role graph"
            )));
        }
        Ok(())
    }

    pub(super) fn describe(&self, db: &str, info: &Info) -> Result<Document> {
        if info.fragment {
            let names = info.names.as_ref().ok_or_else(|| {
                Error::new(
                    20,
                    "IllegalOperation",
                    "Cannot get user fragment for all roles in a database",
                )
            })?;
            let resolved = self.resolve(names)?;
            let mut fragment = doc! {"roles":role_array(names),"inheritedRoles":role_array(&resolved.roles),"inheritedPrivileges":privilege::docs(&resolved.grants)};
            if info.restrictions {
                fragment.insert("inheritedAuthenticationRestrictions", resolved.restrictions);
            }
            return Ok(doc! {"userFragment":fragment,"ok":1.0});
        }
        let mut rows = Vec::new();
        match &info.names {
            Some(names) => {
                for name in names {
                    if let Some(role) = self.get(name) {
                        rows.push(role.information(info, self)?);
                    }
                }
            }
            None => {
                for role in self.entries.values().filter(|v| v.name.db == db) {
                    rows.push(role.information(info, self)?);
                }
                if info.builtins {
                    for name in privilege::builtin_names(db) {
                        if let Some(role) = self.get(&name) {
                            rows.push(role.information(info, self)?);
                        }
                    }
                }
            }
        }
        Ok(doc! {"roles":rows,"ok":1.0})
    }

    fn remove(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        single: Option<&Name>,
    ) -> Result<Document> {
        if let Some(name) = single {
            if !self.entries.contains_key(name) {
                return Err(name.missing());
            }
        }
        let removed = |name: &Name| single.map_or(name.db == db, |id| name == id);
        users::remove_roles(tx, removed)?;
        let mut count = 0;
        for role in self.entries.values() {
            crate::session_cache::check_interrupt()?;
            if removed(&role.name) {
                tx.save_role(&role.name, None)?;
                count += 1;
            } else if role.roles.iter().any(&removed) {
                let mut updated = role.clone();
                updated.roles.retain(|id| !removed(id));
                tx.save_role(&role.name, Some(&updated.encode()))?;
            }
        }
        Ok(if single.is_none() {
            doc! {"n":count,"ok":1.0}
        } else {
            doc! {"ok":1.0}
        })
    }

    pub(super) fn apply(
        &self,
        tx: &mut DocumentTransaction<'_>,
        operation: &str,
        request: Change,
    ) -> Result<Document> {
        let Change {
            name,
            roles,
            grants,
            restrictions,
        } = request;
        let db = name.db.as_str();
        if operation == "dropAllRolesFromDatabase" {
            return self.remove(tx, db, None);
        }
        let builtin = privilege::builtin(&name).is_some();
        let missing = || Error::new(31, "RoleNotFound", format!("Role {name} not found"));
        let create = operation == "createRole";
        let update = operation == "updateRole";
        let revoke = operation.starts_with("revoke");
        if create {
            if name.name.is_empty() {
                return Err(Error::bad_value("Role name must be non-empty"));
            }
            if matches!(db, "local" | "$external") {
                return Err(Error::bad_value(format!(
                    "Cannot create roles in the {db} database"
                )));
            }
            if builtin {
                return Err(Error::bad_value(
                    "Cannot create roles with the same name as a built-in role",
                ));
            }
        } else if update {
            if roles.is_none() && grants.is_none() && restrictions.is_none() {
                return Err(Error::bad_value(
                    "Must specify at least one field to update in updateRole",
                ));
            }
            if !builtin && !self.entries.contains_key(&name) {
                return Err(name.missing());
            }
        } else {
            if builtin {
                return Err(Error::bad_value(format!(
                    "{name} is a built-in role and cannot be modified"
                )));
            }
            if operation == "dropRole" {
                return self.remove(tx, db, Some(&name));
            }
        }
        if !revoke {
            if let Some(roles) = &roles {
                self.check_grant(&name, roles)?;
            }
            if db != "admin"
                && grants
                    .as_ref()
                    .is_some_and(|grants| grants.iter().any(|g| !g.resource.in_database(db)))
            {
                return Err(modification(format!("Roles on the '{db}' database cannot be granted privileges that target other databases or the cluster")));
            }
        }

        let mut entry = if create {
            if self.entries.contains_key(&name) {
                return Err(Error::new(
                    51002,
                    "Location51002",
                    format!("Role \"{name}\" already exists"),
                ));
            }
            Role {
                name: name.clone(),
                builtin: false,
                roles: Vec::new(),
                grants: Vec::new(),
                restrictions: Vec::new(),
            }
        } else {
            self.entries.get(&name).cloned().ok_or_else(|| {
                if update && !builtin {
                    name.missing()
                } else {
                    missing()
                }
            })?
        };
        if let Some(roles) = roles {
            if create || update {
                entry.roles = roles;
            } else if revoke {
                entry.roles.retain(|id| !roles.contains(id));
            } else {
                for id in roles {
                    if !entry.roles.contains(&id) {
                        entry.roles.push(id);
                    }
                }
            }
        }
        if let Some(grants) = grants {
            if create || update {
                entry.grants = grants;
            } else {
                privilege::combine(&mut entry.grants, &grants, revoke);
            }
        }
        if let Some(restrictions) = restrictions {
            entry.restrictions = restrictions;
        }
        tx.save_role(&name, Some(&entry.encode()))?;
        Ok(doc! {"ok":1.0})
    }
}
