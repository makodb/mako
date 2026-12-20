//! Bounded per-listener log buffers. Only locally generated messages and
//! explicitly supplied certificate log messages are recorded here. Never
//! include a command document, authentication payload or client metadata.
use super::*;
use std::{collections::VecDeque, io::Write, sync::Mutex};

const CAPACITY: usize = 1024;

#[derive(Default)]
struct Buffer {
    count: i64,
    entries: VecDeque<String>,
}

impl Buffer {
    fn push(&mut self, entry: String) {
        self.count = self.count.saturating_add(1);
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    fn document(&self) -> Document {
        let count = i32::try_from(self.count)
            .map(Bson::Int32)
            .unwrap_or(Bson::Int64(self.count));
        doc! {"totalLinesWritten":count,"log":self.entries.iter().cloned().collect::<Vec<_>>(),"ok":1.0}
    }
}

#[derive(Default)]
pub(crate) struct Logs {
    global: Mutex<Buffer>,
    startup: Mutex<Buffer>,
}

fn line(severity: &str, component: &str, id: i32, context: &str, message: &str) -> String {
    Bson::Document(
        doc! {"t":bson::DateTime::now(),"s":severity,"c":component,"id":id,
        "ctx":context,"msg":message},
    )
    .into_relaxed_extjson()
    .to_string()
}

impl Logs {
    pub(crate) fn completed(&self, component: &'static str, level: i32, id: i64, success: bool) {
        let (code, message) = if success {
            (8020001, "Command completed")
        } else {
            (8020002, "Command failed")
        };
        let entry = line(
            &format!("D{level}"),
            component,
            code,
            &format!("conn{id}"),
            message,
        );
        self.global
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
    }

    pub(crate) fn started(&self) {
        let warning=line("W","CONTROL",22120,"initandlisten","Access control is disabled. Read and write access to data and configuration is unrestricted.");
        self.startup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(warning.clone());
        let mut global = self.global.lock().unwrap_or_else(|e| e.into_inner());
        global.push(warning);
        global.push(line(
            "I",
            "NETWORK",
            23016,
            "listener",
            "Waiting for connections",
        ));
    }

    pub(crate) fn connection(&self, id: i64, opened: bool) {
        let (event, message) = if opened {
            (22943, "Connection accepted")
        } else {
            (22944, "Connection ended")
        };
        let entry = line("I", "NETWORK", event, &format!("conn{id}"), message);
        self.global
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
    }

    pub(super) fn rotate(&self) -> Result<()> {
        // The default listener delegates log file ownership to the parent
        // process. Flush its stream before recording a rotation boundary.
        std::io::stderr().flush().map_err(|_| {
            Error::new(
                4,
                "NoSuchKey",
                "Log rotation failed due to one or more errors",
            )
        })?;
        let entry = line("I", "CONTROL", 23138, "listener", "Log rotation initiated");
        self.global
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        Ok(())
    }

    pub(super) fn certificates(&self, message: Option<&str>) {
        let message = message
            .unwrap_or("No TLS certificates configured")
            .chars()
            .take(256)
            .collect::<String>();
        let entry = line("I", "NETWORK", 4910900, "listener", &message);
        self.global
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
    }

    pub(super) fn read(&self, name: &str) -> Result<Document> {
        let buffer = match name {
            "*" => return Ok(doc! {"names":["global","startupWarnings"],"ok":1.0}),
            "global" => &self.global,
            "startupWarnings" => &self.startup,
            _ => {
                return Err(Error::new(
                    96,
                    "OperationFailed",
                    format!("No log named '{name}'"),
                ))
            }
        };
        Ok(buffer.lock().unwrap_or_else(|e| e.into_inner()).document())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_retention_is_bounded_and_separate_from_startup_warnings() {
        let logs = Logs::default();
        logs.started();
        for i in 0..CAPACITY + 8 {
            logs.connection(i as i64, true);
        }
        let global = logs.read("global").unwrap();
        assert_eq!(
            global.get_i32("totalLinesWritten"),
            Ok(CAPACITY as i32 + 10)
        );
        let lines = global.get_array("log").unwrap();
        assert_eq!(lines.len(), CAPACITY);
        assert!(lines[0].as_str().unwrap().contains("\"conn8\""));
        assert_eq!(
            logs.read("startupWarnings")
                .unwrap()
                .get_i32("totalLinesWritten"),
            Ok(1)
        );
    }
}
