//! Public driver calls for the isolated MongoDB contract runner.
//! Receives a single BSON request on stdin and writes one observation on stdout.

use mongodb::{
    bson::{Bson, Document, doc},
    error::{Error, ErrorKind},
    event::{
        EventHandler,
        cmap::{CmapEvent, ConnectionCheckoutFailedReason},
        command::CommandEvent,
    },
    options::ClientOptions,
    sync::{Client, Collection},
};
use std::{
    io::{self, Read},
    sync::{Arc, Barrier, Mutex, mpsc},
    thread,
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
        ErrorKind::ConnectionPoolCleared { .. } => {
            doc! { "domain": "poolCleared", "labels": labels }
        }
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
            ("maxPoolSize", Bson::Int32(1)) => options.max_pool_size = Some(1),
            _ => return Err("unsupported helper option".into()),
        }
    }
    Ok(options)
}

// Only the public events that identify checkouts and pool clears are measured.
// Record every such event in order, including failures with other reasons.
fn pool_event(event: CmapEvent) -> Option<&'static str> {
    match event {
        CmapEvent::ConnectionCheckedOut(_) => Some("checkedOut"),
        CmapEvent::PoolCleared(_) => Some("cleared"),
        CmapEvent::ConnectionCheckoutFailed(e) => Some(match e.reason {
            ConnectionCheckoutFailedReason::ConnectionError => "failedConnection",
            _ => "failedOther",
        }),
        _ => None,
    }
}

fn worker(
    collection: &Collection<Document>,
    method: &str,
    arg: Document,
) -> mongodb::error::Result<Bson> {
    if method == "findOne" {
        collection.find_one(arg).run().map(Bson::from)
    } else {
        collection.insert_one(arg).run().map(|r| r.inserted_id)
    }
}

fn concurrent(
    collection: &Collection<Document>,
    method: &str,
    args: &Document,
) -> Result<Document> {
    if !matches!(method, "findOne" | "insertOne") {
        return Err("unsupported worker operation".into());
    }
    let inputs: [Document; 2] = args
        .get_array("workers")?
        .iter()
        .map(|arg| arg.as_document().cloned())
        .collect::<Option<Vec<_>>>()
        .ok_or("invalid worker argument")?
        .try_into()
        .map_err(|_| "expected two workers")?;
    let gate = Barrier::new(2);
    let results = thread::scope(|scope| {
        let workers = inputs.map(|arg| {
            let start = &gate;
            scope.spawn(move || {
                start.wait();
                worker(collection, method, arg)
            })
        });
        workers.map(|job| match job.join().unwrap() {
            Ok(value) => doc! { "success": true, "value": value },
            Err(error) => doc! { "success": false, "error": error_details(&error) },
        })
    });
    Ok(doc! { "workers": results.to_vec() })
}

// Hold the only connection with an ordinary read. A command-started
// notification lets the session operation queue behind it. The parent
// validates the checkout events independently of both method results.
fn waiting_read(
    client: &Client,
    collection: &Collection<Document>,
    args: &Document,
    started: mpsc::Receiver<()>,
) -> Result<Document> {
    let filter = args.get_document("first")?.clone();
    let queued = args.get_document("waiting")?.clone();
    let mut session = client.start_session().run()?;
    if args.get_bool("inTransaction")? {
        session.start_transaction().run()?;
    }
    thread::scope(|scope| {
        let holder = scope.spawn(move || collection.find_one(filter).run());
        started.recv_timeout(Duration::from_secs(15))?;
        let second = collection.find_one(queued).session(&mut session).run();
        let first = holder.join().map_err(|_| "read worker panicked")?;
        let workers = [first, second].map(|outcome| match outcome {
            Ok(value) => doc! { "success": true, "value": value },
            Err(error) => doc! { "success": false, "error": error_details(&error) },
        });
        Ok(doc! { "workers": workers.to_vec() })
    })
}

fn observe(request: Document) -> Result<Document> {
    let mut options = settings(&request)?;
    let pooled = options.max_pool_size == Some(1);
    let waiting = request.get_str("operation")? == "queuedFind";
    let cmap = Arc::new(Mutex::new(Vec::new()));
    if pooled {
        let observer = Arc::clone(&cmap);
        options.cmap_event_handler = Some(EventHandler::callback(move |event| {
            if waiting && matches!(event, CmapEvent::ConnectionCheckoutStarted(_)) {
                observer.lock().unwrap().push("checkoutStarted");
            } else if let Some(name) = pool_event(event) {
                observer.lock().unwrap().push(name);
            }
        }));
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let listener = Arc::clone(&events);
    let (signal, started) = mpsc::channel();
    options.command_event_handler = Some(EventHandler::callback(move |event| {
        let notify =
            waiting && matches!(&event, CommandEvent::Started(e) if e.command_name == "find");
        listener.lock().unwrap().push(observation(event));
        if notify {
            let _ = signal.send(());
        }
    }));
    let client = Client::with_options(options)?;
    let db = client.database(request.get_str("database")?);
    let collection = db.collection::<Document>(request.get_str("collection")?);
    if pooled {
        let args = request.get_document("arguments")?;
        let mut output = if waiting {
            waiting_read(&client, &collection, args, started)?
        } else {
            concurrent(&collection, request.get_str("operation")?, args)?
        };
        output.insert("events", events.lock().unwrap().clone());
        output.insert("cmap", cmap.lock().unwrap().clone());
        drop((collection, db));
        client.shutdown().run();
        return Ok(output);
    }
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
        for options in [
            doc! {"retryReads": 0},
            doc! {"unknown": true},
            doc! {"maxPoolSize": 2},
        ] {
            assert!(settings(&doc! {"port": 27017, "options": options}).is_err());
        }
    }
}
