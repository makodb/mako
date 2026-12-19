//! User and role administration. Granting roles requires authority on
//! each role's own database. Replacing an arbitrary role list can revoke
//! roles from other databases and requires a global revocation grant.
use super::{access::Access, *};

impl Access {
    pub fn manage(&self, c: &Document, op: &str, db: &str) -> bool {
        let allow = |action| self.database(db, action);
        if c.contains_key("authenticationRestrictions") && !allow("setAuthenticationRestriction") {
            return false;
        }
        let roles = |action: &str| {
            c.get_array("roles").is_ok_and(|roles| {
                roles.iter().all(|value| {
                    Name::parse(value, db, "role", "RoleName")
                        .is_ok_and(|name| self.database(&name.db, action))
                })
            })
        };
        let can_grant = || !c.contains_key("roles") || roles("grantRole");
        let can_replace =
            || !c.contains_key("roles") || (self.database("", "revokeRole") && can_grant());
        match op {
            "createUser" => allow("createUser") && can_grant(),
            "createRole" => {
                allow("createRole")
                    && can_grant()
                    && (c.get_array("privileges").is_ok_and(Vec::is_empty) || allow("grantRole"))
            }
            "grantRolesToUser" | "grantRolesToRole" => roles("grantRole"),
            "revokeRolesFromUser" | "revokeRolesFromRole" => roles("revokeRole"),
            "grantPrivilegesToRole" => allow("grantRole"),
            "revokePrivilegesFromRole" => allow("revokeRole"),
            "dropRole" | "dropAllRolesFromDatabase" => allow("dropRole"),
            "dropUser" | "dropAllUsersFromDatabase" => allow("dropUser"),
            "updateRole" => {
                let privileges =
                    !c.contains_key("privileges") || (allow("grantRole") && allow("revokeRole"));
                privileges && can_replace()
            }
            "updateUser" => {
                let own = self
                    .user()
                    .is_some_and(|u| u.db == db && c.get_str(op) == Ok(u.name.as_str()));
                let password = !(c.contains_key("pwd") || c.contains_key("mechanisms"))
                    || allow("changePassword")
                    || (own && allow("changeOwnPassword"));
                let custom = !c.contains_key("customData")
                    || allow("changeCustomData")
                    || (own && allow("changeOwnCustomData"));
                password && custom && can_replace()
            }
            "rolesInfo" | "usersInfo" => {
                let roles = op == "rolesInfo";
                let action = if roles { "viewRole" } else { "viewUser" };
                let value = &c[op];
                if crate::key::numeric_i64(value).ok() == Some(Some(1)) {
                    return allow(action);
                }
                if value
                    .as_document()
                    .is_some_and(|d| d.contains_key("forAllDBs"))
                {
                    return self.database("", action);
                }
                let targets = value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(value));
                targets.iter().all(|value| {
                    let name = if roles {
                        Name::parse(value, db, "role", "RoleName")
                    } else {
                        users::selection(value, db)
                    };
                    name.is_ok_and(|name| {
                        self.database(&name.db, action)
                            || (if roles {
                                self.inherited.roles.contains(&name)
                            } else {
                                self.user() == Some(&name)
                            })
                    })
                })
            }
            _ => false,
        }
    }
}
