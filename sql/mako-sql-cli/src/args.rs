use mako_kv::TransactionId;
use std::path::PathBuf;

pub struct Args {
    pub config: PathBuf,
    pub mode: Mode,
}
pub enum Mode {
    Sql {
        table: u64,
        namespace: [u8; 16],
        initialize: bool,
        execute: Option<String>,
    },
    Resolve(TransactionId),
}
impl Args {
    pub fn parse() -> Result<Option<Self>, String> {
        let mut config = None;
        let mut table = None;
        let mut namespace = None;
        let mut execute = None;
        let mut resolve = None;
        let mut initialize = false;
        let mut args = std::env::args().skip(1);
        let mut seen = std::collections::BTreeSet::new();
        while let Some(arg) = args.next() {
            if !seen.insert(arg.clone()) {
                return Err(format!("duplicate option: {arg}"));
            }
            let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
            match arg.as_str() {
                "--config" => config = Some(PathBuf::from(value()?)),
                "--table" => table = Some(value()?.parse::<u64>().map_err(|e| e.to_string())?),
                "--namespace" => namespace = Some(parse_namespace(&value()?)?),
                "--execute" => execute = Some(value()?),
                "--resolve" => resolve = Some(parse_id(&value()?)?),
                "--init" => initialize = true,
                "--help" | "-h" => {
                    println!("Usage: mako_sql --config FILE --table ID --namespace HEX [--init] [--execute SQL]\n       mako_sql --config FILE --resolve COORDINATOR:WORKER:INCARNATION:ATTEMPT\n\nEmbed one Mako shard and run SQLite SQL. FILE is the ordinary Mako JSON/YAML node config.\nThe table must have access: sql. HEX is a stable 32-digit database namespace.\nWithout --execute, read SQL from stdin, using semicolons to finish statements.\n.quit closes the session. Uncommitted work is rolled back on EOF or .quit.\nResults are JSON lines on stdout; errors and saved transaction identities go to stderr.\nExit codes: 0 success, 1 local I/O, 2 usage/configuration, 4 SQL error or definite abort,\n5 uncertain outcome requiring resolution, 6 known commit with a lost reader.\n--resolve only resolves the saved transaction. It never replays SQL.");
                    return Ok(None);
                }
                _ => return Err(format!("unknown option: {arg}")),
            }
        }
        let config = config.ok_or("--config is required")?;
        let mode = if let Some(id) = resolve {
            if table.is_some() || namespace.is_some() || initialize || execute.is_some() {
                return Err("--resolve cannot be combined with SQL options".into());
            }
            Mode::Resolve(id)
        } else {
            let table = table.ok_or("--table is required")?;
            if table == 0 || table == u64::MAX {
                return Err("invalid table ID".into());
            }
            Mode::Sql {
                table,
                namespace: namespace.ok_or("--namespace is required")?,
                initialize,
                execute,
            }
        };
        Ok(Some(Self { config, mode }))
    }
}
fn parse_namespace(value: &str) -> Result<[u8; 16], String> {
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("--namespace requires exactly 32 hexadecimal digits".into());
    }
    let mut bytes = [0; 16];
    for (out, pair) in bytes.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *out = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    Ok(bytes)
}
fn parse_id(value: &str) -> Result<TransactionId, String> {
    let parts = value.split(':').collect::<Vec<_>>();
    if parts.len() != 4 {
        return Err("--resolve requires coordinator:worker:incarnation:attempt".into());
    }
    let id = TransactionId {
        coordinator: parts[0].parse::<u32>().map_err(|e| e.to_string())?,
        worker: parts[1].parse::<u32>().map_err(|e| e.to_string())?,
        incarnation: parts[2].parse::<u64>().map_err(|e| e.to_string())?,
        attempt: parts[3].parse::<u64>().map_err(|e| e.to_string())?,
    };
    if id.incarnation == 0 || id.attempt == 0 {
        return Err("transaction incarnation and attempt must be nonzero".into());
    }
    Ok(id)
}
