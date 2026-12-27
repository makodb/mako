//! Per-socket identity and origin restrictions. Only an authenticated user's
//! immutable UUID and name survive between commands. Reload grants at use.
use super::*;
use bson::Binary;
use std::net::{IpAddr, SocketAddr};

#[derive(Clone, Default)]
pub(super) struct Endpoints {
    pub client: Option<IpAddr>,
    pub server: Option<IpAddr>,
}

fn contains(network: &str, address: IpAddr) -> bool {
    let (prefix, bits) = match network.split_once('/') {
        Some((prefix, bits)) => {
            let Ok(bits) = bits.parse::<u32>() else {
                return false;
            };
            (prefix, Some(bits))
        }
        None => (network, None),
    };
    let Ok(prefix) = prefix.parse::<IpAddr>() else {
        return false;
    };
    match (prefix, address) {
        (IpAddr::V4(base), IpAddr::V4(addr)) => {
            let n = bits.unwrap_or(32);
            n <= 32 && (u32::from(base) ^ u32::from(addr)).leading_zeros() >= n
        }
        (IpAddr::V6(base), IpAddr::V6(addr)) => {
            let n = bits.unwrap_or(128);
            n <= 128 && (u128::from(base) ^ u128::from(addr)).leading_zeros() >= n
        }
        _ => false,
    }
}

impl Endpoints {
    pub fn from_socket(peer: SocketAddr, local: SocketAddr) -> Self {
        Self {
            client: Some(peer.ip().to_canonical()),
            server: Some(local.ip().to_canonical()),
        }
    }

    fn satisfies(&self, rule: &Document) -> bool {
        let mut seen = false;
        for (key, addr) in [
            ("clientSource", self.client),
            ("serverAddress", self.server),
        ] {
            if let Some(value) = rule.get(key) {
                let (Some(addr), Some(list)) = (addr, value.as_array()) else {
                    return false;
                };
                seen = true;
                if !list
                    .iter()
                    .any(|item| item.as_str().is_some_and(|net| contains(net, addr)))
                {
                    return false;
                }
            }
        }
        seen
    }

    pub fn authorize(
        &self,
        tx: &mut DocumentTransaction<'_>,
        user: &Document,
    ) -> Result<Option<graph::Inherited>> {
        let direct = users::direct(user)?;
        if let Some(value) = user.get("authenticationRestrictions") {
            let Some(list) = value.as_array() else {
                return Ok(None);
            };
            if !list.is_empty()
                && !list
                    .iter()
                    .any(|v| v.as_document().is_some_and(|rule| self.satisfies(rule)))
            {
                return Ok(None);
            }
        }
        // Built-in roles have no references to stored roles. Avoid a
        // catalog scan on every authenticated operation in the common case.
        let graph = if direct.iter().all(privilege::is_builtin) {
            Graph::default()
        } else {
            Graph::load(tx)?
        };
        let resolved = graph.resolve(&direct)?;
        // Alternatives from one definition are ORed. Every role in the
        // inheritance chain can further restrict the allowed endpoints.
        if resolved
            .restrictions
            .iter()
            .all(|rules| rules.iter().any(|rule| self.satisfies(rule)))
        {
            Ok(Some(resolved))
        } else {
            Ok(None)
        }
    }
}

pub(super) struct Login {
    pub name: Name,
    pub id: Binary,
}

impl Login {
    pub fn of(user: &Document) -> Result<Self> {
        let Some(Bson::Binary(id)) = user.get("userId") else {
            return Err(super::sasl::failure());
        };
        if id.subtype != bson::spec::BinarySubtype::Uuid || id.bytes.len() != 16 {
            return Err(super::sasl::failure());
        }
        Ok(Self {
            name: users::identity(user)?,
            id: id.clone(),
        })
    }

    pub fn current(&self, tx: &mut DocumentTransaction<'_>) -> Result<Option<Document>> {
        let Some(user) = tx.user(&self.name)? else {
            return Ok(None);
        };
        if matches!(user.get("userId"),Some(Bson::Binary(id)) if *id==self.id)
            && users::identity(&user)? == self.name
        {
            Ok(Some(user))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_constraints_match_address_families_and_cidr_edges() {
        let v4 = "127.0.0.1".parse().unwrap();
        let v6 = "2001:db8:8000::1".parse().unwrap();
        for net in ["127.0.0.1", "127.0.0.1/32", "127.0.0.0/31", "192.0.2.1/0"] {
            assert!(contains(net, v4), "{net}");
            assert!(!contains(net, v6), "{net}");
        }
        for net in [
            "127.0.0.0/32",
            "127.0.0.2/31",
            "127.0.0.1/33",
            "127.0.0.1/",
            "invalid",
        ] {
            assert!(!contains(net, v4), "{net}");
        }
        for net in ["2001:db8:8000::1", "2001:db8:8000::/33", "::/0"] {
            assert!(contains(net, v6), "{net}");
            assert!(!contains(net, v4), "{net}");
        }
        for net in ["2001:db8::/33", "::/129", "::ffff:127.0.0.1"] {
            assert!(!contains(net, v6), "{net}");
        }
        let endpoints = Endpoints {
            client: Some(v4),
            server: Some(v6),
        };
        let mut rule =
            doc! {"clientSource":["127.0.0.0/8"],"serverAddress":["::1","2001:db8::/32"]};
        assert!(endpoints.satisfies(&rule));
        assert!(!Endpoints::default().satisfies(&rule));
        rule.insert("serverAddress", vec!["::1"]);
        assert!(!endpoints.satisfies(&rule));
        assert!(!endpoints.satisfies(&doc! {}));
    }
}
