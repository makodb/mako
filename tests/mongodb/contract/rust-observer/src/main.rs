//! Public driver calls for the isolated MongoDB contract runner.
//! Receives a single BSON request on stdin and writes one observation on stdout.

use mongodb::{
    bson::{Bson, Document, doc},
    error::{Error, ErrorKind},
    event::{EventHandler, command::CommandEvent},
    options::ClientOptions,
    sync::Client,
};
use std::{
    io::{self, Read},
    sync::{Arc, Mutex},
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn error_details(error: &Error) -> Document {
    let mut labels: Vec<_> = error.labels().iter().cloned().collect();
    labels.sort();
    match error.kind.as_ref() {
        ErrorKind::Command(command) => doc! {
            "domain": "server", "code": command.code, "labels": labels,
        },
        _ => doc! { "domain": "other", "labels": labels },
    }
}

fn observation(event: CommandEvent) -> Document {
    match event {
        CommandEvent::Started(e) => doc! {
            "phase": "started", "commandName": e.command_name, "requestId": e.request_id,
        },
        CommandEvent::Succeeded(e) => doc! {
            "phase": "succeeded", "commandName": e.command_name, "requestId": e.request_id,
        },
        CommandEvent::Failed(e) => doc! {
            "phase": "failed", "commandName": e.command_name, "requestId": e.request_id,
            "error": error_details(&e.failure),
        },
        _ => doc! { "phase": "unknown" },
    }
}

fn settings(request: &Document) -> Result<ClientOptions> {
    let port = u16::try_from(request.get_i32("port")?)?;
    if port == 0 {
        return Err("empty loopback port".into());
    }
    let uri = format!("mongodb://127.0.0.1:{port}/?directConnection=true");
    let mut options = ClientOptions::parse(uri).run()?;
    options.heartbeat_freq = Some(Duration::from_millis(500));
    options.server_selection_timeout = Some(Duration::from_secs(10));
    for (key, value) in request.get_document("options")? {
        match (key.as_str(), value) {
            ("retryReads", Bson::Boolean(v)) => options.retry_reads = Some(*v),
            ("retryWrites", Bson::Boolean(v)) => options.retry_writes = Some(*v),
            _ => return Err("unsupported helper option".into()),
        }
    }
    Ok(options)
}

fn observe(request: Document) -> Result<Document> {
    let mut options = settings(&request)?;
    let events = Arc::new(Mutex::new(Vec::new()));
    let listener = Arc::clone(&events);
    options.command_event_handler = Some(EventHandler::callback(move |event| {
        listener.lock().unwrap().push(observation(event));
    }));
    let client = Client::with_options(options)?;
    let db = client.database(request.get_str("database")?);
    let collection = db.collection::<Document>(request.get_str("collection")?);
    let result = match request.get_str("operation")? {
        "findOne" => {
            let query = request.get_document("arguments")?.get_document("filter")?;
            collection.find_one(query.clone()).run().map(Bson::from)
        }
        "listIndexNames" => collection.list_index_names().run().map(Bson::from),
        "dropIndexes" => collection.drop_indexes().run().map(|()| Bson::Null),
        _ => return Err("unsupported public helper".into()),
    };
    let mut output = match result {
        Ok(value) => doc! { "success": true, "value": value },
        Err(error) => doc! { "success": false, "error": error_details(&error) },
    };
    // Restrict observation to the helper call, excluding teardown commands.
    output.insert("events", events.lock().unwrap().clone());
    drop((collection, db));
    client.shutdown().run();
    Ok(output)
}

fn main() -> Result<()> {
    let mut input = io::stdin().lock().take(65536);
    let request = Document::from_reader(&mut input)?;
    if input.bytes().next().is_some() {
        return Err("unexpected trailing input".into());
    }
    observe(request)?.to_writer(io::stdout().lock())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_driver_defaults_and_only_the_published_override() {
        let mut request = doc! {"port": 27017, "options": {}};
        let defaults = settings(&request).unwrap();
        assert_eq!(defaults.direct_connection, Some(true));
        assert_eq!(defaults.retry_reads, None);
        assert_eq!(defaults.retry_writes, None);
        request.insert("options", doc! {"retryReads": false});
        let reads = settings(&request).unwrap();
        assert_eq!(reads.retry_reads, Some(false));
        assert_eq!(reads.retry_writes, None);
        request.insert("options", doc! {"retryWrites": false});
        let writes = settings(&request).unwrap();
        assert_eq!(writes.retry_writes, Some(false));
        assert_eq!(writes.retry_reads, None);
    }

    #[test]
    fn invalid_ports_and_non_boolean_settings_are_rejected() {
        for port in [-1, 0, 65536] {
            assert!(settings(&doc! {"port": port, "options": {}}).is_err());
        }
        for options in [doc! {"retryReads": 0}, doc! {"unknown": true}] {
            assert!(settings(&doc! {"port": 27017, "options": options}).is_err());
        }
    }
}
