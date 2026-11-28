use super::{
    args::{Cli, Command, Format},
    dispatch, interrupted, legacy, Failure, INTERRUPTED,
};
use clap::{CommandFactory, FromArgMatches, ValueEnum};
use rustyline::{
    completion::{Completer, Pair},
    error::ReadlineError,
    highlight::Highlighter,
    hint::Hinter,
    validate::Validator,
    Context, Helper,
};
use std::{
    io::{self, BufRead, Write},
    sync::atomic::Ordering,
};
use sto_core::protocol::contracts::Transport;
struct Completion;
impl Helper for Completion {}
impl Hinter for Completion {
    type Hint = String;
}
impl Highlighter for Completion {}
impl Validator for Completion {}
impl Completer for Completion {
    type Candidate = Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let line = &line[..pos];
        let start = line.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        let prefix = &line[start..];
        let mut command = Cli::command();
        for token in line[..start].split_whitespace() {
            if let Some(child) = command.find_subcommand(token) {
                command = child.clone();
            }
        }
        let mut names: Vec<String> = command
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .chain(
                command
                    .get_arguments()
                    .filter_map(|a| a.get_long().map(|s| format!("--{s}"))),
            )
            .collect();
        if start == 0 {
            names.extend(["help", "exit", "quit", "connect", "format"].map(String::from));
        }
        names.sort();
        names.dedup();
        Ok((
            start,
            names
                .into_iter()
                .filter(|n| n.starts_with(prefix))
                .map(|s| Pair {
                    display: s.clone(),
                    replacement: format!("{s} "),
                })
                .collect(),
        ))
    }
}
pub fn parse(base: &Cli, line: &str) -> Result<Option<Cli>, Failure> {
    if line.len() > 65536 {
        return Err(Failure::usage("command exceeds 64 KiB"));
    }
    let mut words =
        shlex::split(line).ok_or_else(|| Failure::usage("unterminated quote or escape"))?;
    if words.is_empty() {
        return Ok(None);
    }
    if words[0] == "mako_admin" {
        words.remove(0);
    }
    let mut command = Cli::command();
    for name in ["endpoints", "cluster", "config", "context", "timeout_ms"] {
        command = command.mut_arg(name, |a| a.env(None::<&str>));
    }
    let matches = command
        .try_get_matches_from(std::iter::once("mako_admin".to_string()).chain(words))
        .map_err(|e| Failure::new(e.exit_code(), "usage", e.to_string()))?;
    let mut cli = Cli::from_arg_matches(&matches).map_err(|e| Failure::usage(e.to_string()))?;
    if cli.action.is_none()
        || matches!(cli.action, Some(Command::Shell))
        || cli.file.is_some()
        || !cli.commands.is_empty()
    {
        return Err(Failure::usage(
            "nested shells and scripts are not supported",
        ));
    }
    // An explicit connection context selects its own deployment. Do not let
    // inherited endpoint/cluster options silently redirect it to the parent.
    let connection_scope = cli.context.is_some()
        || cli
            .config
            .as_ref()
            .is_some_and(|path| Some(path) != base.config.as_ref());
    if !connection_scope && cli.endpoints.is_empty() {
        cli.endpoints = base.endpoints.clone();
    }
    if !connection_scope && cli.cluster.is_none() {
        cli.cluster = base.cluster.clone();
    }
    if cli.config.is_none() {
        cli.config = base.config.clone();
    }
    if !connection_scope && cli.context.is_none() {
        cli.context = base.context.clone();
    }
    if cli.timeout_ms.is_none() {
        cli.timeout_ms = base.timeout_ms;
    }
    if cli.format.is_none() {
        cli.format = base.format;
    }
    cli.timing |= base.timing;
    Ok(Some(cli))
}
fn line(
    base: &mut Cli,
    text: &str,
    transport: &dyn Transport,
    writer: &mut dyn Write,
) -> Result<Option<i32>, Failure> {
    let words = shlex::split(text).ok_or_else(|| Failure::usage("unterminated quote or escape"))?;
    if matches!(
        words.first().map(String::as_str),
        Some("exit" | "quit" | "\\q")
    ) && words.len() == 1
    {
        return Ok(None);
    }
    if words.first().map(String::as_str) == Some("connect") {
        if words.len() != 2 {
            return Err(Failure::usage("connect CONTEXT"));
        }
        let mut next = base.clone();
        next.context = Some(words[1].clone());
        next.cluster = None;
        next.endpoints.clear();
        let profile = super::profiles::resolve(&next)?;
        *base = next;
        writeln!(writer, "context={} cluster={}", words[1], profile.cluster)?;
        return Ok(Some(0));
    }
    if words.first().map(String::as_str) == Some("format") {
        if words.len() != 2 {
            return Err(Failure::usage("format table|json|jsonl|csv|tsv"));
        }
        base.format = Some(Format::from_str(&words[1], false).map_err(Failure::usage)?);
        return Ok(Some(0));
    }
    match parse(base, text) {
        Ok(None) => Ok(Some(0)),
        Ok(Some(cli)) => {
            if let Some(path) = &cli.output {
                let mut file = super::output::create_file(path)?;
                Ok(Some(dispatch(
                    &cli,
                    transport,
                    &mut file,
                    legacy::Style::None,
                )))
            } else {
                Ok(Some(dispatch(&cli, transport, writer, legacy::Style::None)))
            }
        }
        Err(e) if e.exit == 0 => {
            write!(writer, "{}", e.message)?;
            Ok(Some(0))
        }
        Err(e) => Err(e),
    }
}
fn process(
    base: &mut Cli,
    text: &str,
    transport: &dyn Transport,
    writer: &mut dyn Write,
) -> Option<i32> {
    match line(base, text, transport, writer) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("mako_admin: {}", e.message);
            Some(e.exit)
        }
    }
}
fn script(
    base: &mut Cli,
    mut reader: impl BufRead,
    transport: &dyn Transport,
    writer: &mut dyn Write,
) -> i32 {
    use std::io::Read;
    let mut status = 0;
    let mut number = 0;
    loop {
        let mut text = String::new();
        match reader.by_ref().take(65537).read_line(&mut text) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("mako_admin: {e}");
                return 1;
            }
        }
        number += 1;
        if text.len() > 65536 {
            eprintln!("mako_admin: line {number} exceeds 64 KiB");
            return 2;
        }
        let Some(code) = process(base, &text, transport, writer) else {
            break;
        };
        if code != 0 {
            status = code;
            eprintln!("mako_admin: script line {number} failed (exit {code})");
            if !base.keep_going {
                break;
            }
        }
        if interrupted() {
            return 130;
        }
    }
    status
}
pub fn run(mut cli: Cli, transport: &dyn Transport, writer: &mut dyn Write, terminal: bool) -> i32 {
    if !cli.commands.is_empty() {
        let mut code = 0;
        for text in std::mem::take(&mut cli.commands) {
            let Some(result) = process(&mut cli, &text, transport, writer) else {
                break;
            };
            if result != 0 {
                code = result;
                if !cli.keep_going {
                    break;
                }
            }
            if interrupted() {
                return 130;
            }
        }
        return code;
    }
    if let Some(path) = cli.file.take() {
        if path.as_os_str() == "-" {
            return script(&mut cli, io::stdin().lock(), transport, writer);
        }
        return match std::fs::File::open(path) {
            Ok(f) => script(&mut cli, io::BufReader::new(f), transport, writer),
            Err(e) => {
                eprintln!("mako_admin: {e}");
                1
            }
        };
    }
    if !terminal {
        return script(&mut cli, io::stdin().lock(), transport, writer);
    }
    let config = rustyline::Config::builder()
        .history_ignore_space(true)
        .completion_type(rustyline::CompletionType::List)
        .build();
    let mut editor =
        match rustyline::Editor::<Completion, rustyline::history::DefaultHistory>::with_config(
            config,
        ) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("mako_admin: {e}");
                return 1;
            }
        };
    editor.set_helper(Some(Completion));
    if let Some(path) = &cli.history_file {
        if path.exists() {
            if let Err(e) = editor.load_history(path) {
                eprintln!("mako_admin: history: {e}");
            }
        }
    }
    eprintln!(
        "Mako admin {}. Type help or press Tab; exit or Ctrl-D to leave.",
        env!("CARGO_PKG_VERSION")
    );
    let mut status = 0;
    loop {
        INTERRUPTED.store(false, Ordering::Relaxed);
        let prompt = format!(
            "mako[{}]> ",
            cli.context
                .as_deref()
                .or(cli.cluster.as_deref())
                .unwrap_or("unconfigured")
        );
        match editor.readline(&prompt) {
            Ok(text) => {
                let _ = editor.add_history_entry(&text);
                let Some(code) = process(&mut cli, &text, transport, writer) else {
                    break;
                };
                if code != 0 {
                    status = code;
                }
            }
            Err(ReadlineError::Interrupted) => continue,
            Err(ReadlineError::Eof) => break,
            Err(e) => {
                eprintln!("mako_admin: {e}");
                status = 1;
                break;
            }
        }
    }
    if let Some(path) = &cli.history_file {
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(path)?;
            editor.save_history(path)?;
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("mako_admin: history: {e}");
            status = 1;
        }
    }
    status
}
