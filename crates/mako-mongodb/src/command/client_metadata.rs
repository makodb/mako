//! Validate the driver greeting before authentication or connection metadata is updated.
use crate::ddl_request::wrong_type;
use crate::error::{Error, Result};
use bson::{Bson, Document};

fn required<'a>(object: &'a Document, field: &str, path: &str) -> Result<&'a Bson> {
    object.get(field).ok_or_else(|| {
        Error::new(
            183,
            "ClientMetadataMissingField",
            format!("Missing required client metadata field '{path}.{field}'"),
        )
    })
}

pub(super) fn validate(client: &Bson) -> Result<()> {
    let metadata = client
        .as_document()
        .ok_or_else(|| wrong_type("hello.client", client, "object"))?;
    // The BSON size includes every extension field but excludes the enclosing command.
    if crate::codec::value_size(client)? > 512 {
        return Err(Error::new(
            185,
            "ClientMetadataDocumentTooLarge",
            "Client metadata exceeds the 512 byte limit",
        ));
    }
    for (section, fields) in [("driver", &["name", "version"][..]), ("os", &["type"][..])] {
        let value = required(metadata, section, "client")?;
        let document = value
            .as_document()
            .ok_or_else(|| wrong_type(&format!("client.{section}"), value, "object"))?;
        for &field in fields {
            let value = required(document, field, section)?;
            if value.as_str().is_none() {
                return Err(wrong_type(
                    &format!("client.{section}.{field}"),
                    value,
                    "string",
                ));
            }
        }
    }
    if let Some(application) = metadata.get("application") {
        let application = application
            .as_document()
            .ok_or_else(|| wrong_type("client.application", application, "object"))?;
        if let Some(value) = application.get("name") {
            let name = value
                .as_str()
                .ok_or_else(|| wrong_type("client.application.name", value, "string"))?;
            if name.len() > 128 {
                return Err(Error::new(
                    184,
                    "ClientMetadataAppNameTooLarge",
                    "Application name exceeds the 128 byte limit",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    fn metadata() -> Document {
        doc! {"driver": {"name": "test", "version": "1"}, "os": {"type": "unknown"}}
    }

    #[test]
    fn malformed_metadata_is_a_command_error_for_every_greeting() {
        for name in ["hello", "isMaster", "ismaster"] {
            let request = doc! {name: 1, "client": "invalid", "$db": "admin"};
            let reply = crate::command::execute(&request, 1);
            assert_eq!(reply.get_f64("ok"), Ok(0.0));
            assert_eq!(reply.get_i32("code"), Ok(14));
            assert_eq!(reply.get_str("codeName"), Ok("TypeMismatch"));
        }
    }

    #[test]
    fn required_identity_fields_distinguish_absence_from_type_mismatch() {
        for (section, field) in [("driver", "name"), ("driver", "version"), ("os", "type")] {
            let mut client = metadata();
            client.get_document_mut(section).unwrap().remove(field);
            let error = validate(&Bson::Document(client.clone())).unwrap_err();
            assert_eq!(
                (error.code, error.name),
                (183, "ClientMetadataMissingField")
            );
            client.get_document_mut(section).unwrap().insert(field, 1);
            assert_eq!(validate(&Bson::Document(client)).unwrap_err().code, 14);
        }
        let mut client = metadata();
        client.insert("application", doc! {});
        validate(&Bson::Document(client.clone())).unwrap();
        client.insert("application", doc! {"name": true});
        assert_eq!(validate(&Bson::Document(client)).unwrap_err().code, 14);
    }

    #[test]
    fn limits_cover_application_bytes_and_the_entire_encoded_document() {
        let mut client = metadata();
        let name = "é".repeat(64);
        client.insert("application", doc! {"name": &name});
        validate(&Bson::Document(client.clone())).unwrap();
        client.insert("application", doc! {"name": name + "x"});
        assert_eq!(validate(&Bson::Document(client)).unwrap_err().code, 184);

        let mut client = metadata();
        client.insert("extension", "");
        let room = 512 - crate::codec::encode(&client).unwrap().len();
        client.insert("extension", "x".repeat(room));
        validate(&Bson::Document(client.clone())).unwrap();
        client.insert("extension", "x".repeat(room + 1));
        assert_eq!(validate(&Bson::Document(client)).unwrap_err().code, 185);
    }
}
