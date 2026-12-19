//! Read locally available Linux diagnostics. Avoid subprocesses and never
//! expose process arguments, environment entries or filesystem credentials.
use super::*;
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader},
};

fn file(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim())
}
fn number(text: &str, key: &str) -> Option<i64> {
    field(text, key)?.split_whitespace().next()?.parse().ok()
}
fn selected(path: &str) -> Option<String> {
    let line = file(path);
    let text = line.trim();
    if text.is_empty() {
        return None;
    }
    Some(
        text.split_once('[')
            .and_then(|(_, s)| s.split_once(']'))
            .map_or(text, |(s, _)| s)
            .to_owned(),
    )
}
fn page_size() -> Option<i64> {
    let maps = BufReader::new(fs::File::open("/proc/self/smaps").ok()?);
    for line in maps.lines().take(20) {
        if let Some(kb) = number(&line.ok()?, "KernelPageSize") {
            return kb.checked_mul(1024).filter(|bytes| *bytes > 0);
        }
    }
    None
}

fn os_info() -> Document {
    let release = file("/etc/os-release");
    let value = |key: &str| {
        release
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim_matches('"'))
            .unwrap_or("")
    };
    let kind = if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    };
    doc! {"type":kind,"name":value("NAME"),"version":value("VERSION_ID")}
}

pub(super) fn info(host: &str) -> Document {
    let cpu = file("/proc/cpuinfo");
    let available = std::thread::available_parallelism().map_or(1, |n| n.get() as i32);
    let mut sockets = BTreeSet::new();
    let mut physical = BTreeSet::new();
    let mut cores = 0_i32;
    for block in cpu.split("\n\n") {
        if field(block, "processor").is_none() {
            continue;
        }
        cores += 1;
        if let Some(socket) = field(block, "physical id") {
            sockets.insert(socket);
            if let Some(core) = field(block, "core id") {
                physical.insert((socket, core));
            }
        }
    }
    let nodes = fs::read_dir("/sys/devices/system/node").map_or(0, |items| {
        items
            .flatten()
            .filter(|item| {
                item.file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix("node"))
                    .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
            })
            .count() as i32
    });
    let mut system =
        doc! {"currentTime":bson::DateTime::now(),"hostname":host,"cpuAddrSize":usize::BITS as i32};
    let total = number(&file("/proc/meminfo"), "MemTotal");
    if let Some(kb) = total {
        let limit = [
            "/sys/fs/cgroup/memory.max",
            "/sys/fs/cgroup/memory/memory.limit_in_bytes",
        ]
        .into_iter()
        .filter_map(|path| file(path).trim().parse::<i64>().ok())
        .filter(|bytes| *bytes > 0)
        .map(|bytes| bytes / 1024)
        .fold(kb, i64::min);
        system.insert("memSizeMB", kb / 1024);
        system.insert("memLimitMB", limit / 1024);
    }
    system.insert("numCores", if cores == 0 { available } else { cores });
    system.insert("numCoresAvailableToProcess", available);
    if !physical.is_empty() {
        system.insert("numPhysicalCores", physical.len() as i32);
    }
    if !sockets.is_empty() {
        system.insert("numCpuSockets", sockets.len() as i32);
    }
    system.insert("cpuArch", std::env::consts::ARCH);
    system.insert("numaEnabled", nodes > 1);
    system.insert("numNumaNodes", nodes);
    let mut extra = Document::new();
    for (key, path) in [
        ("versionString", "/proc/version"),
        ("kernelVersion", "/proc/sys/kernel/osrelease"),
    ] {
        let info = file(path);
        if !info.is_empty() {
            extra.insert(key, info.trim());
        }
    }
    for (key, name) in [
        ("cpuString", "model name"),
        ("cpuFrequencyMHz", "cpu MHz"),
        ("cpuFeatures", "flags"),
    ] {
        if let Some(value) = field(&cpu, name) {
            extra.insert(key, value);
        }
    }
    if let Some(bytes) = page_size() {
        extra.insert("pageSize", bytes);
        if let Some(kb) = total {
            extra.insert(
                "numPages",
                (kb.saturating_mul(1024) / bytes).min(i64::from(i32::MAX)) as i32,
            );
        }
    }
    let limits = file("/proc/self/limits");
    if let Some(soft) = limits
        .lines()
        .find_map(|line| line.strip_prefix("Max open files"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse::<i32>().ok())
    {
        extra.insert("maxOpenFiles", soft);
    }
    for (key, path) in [
        ("thp_enabled", "/sys/kernel/mm/transparent_hugepage/enabled"),
        ("thp_defrag", "/sys/kernel/mm/transparent_hugepage/defrag"),
        (
            "thp_max_ptes_none",
            "/sys/kernel/mm/transparent_hugepage/khugepaged/max_ptes_none",
        ),
        ("overcommit_memory", "/proc/sys/vm/overcommit_memory"),
    ] {
        if let Some(value) = selected(path) {
            extra.insert(key, value);
        }
    }
    doc! {"system":system,"os":os_info(),"extra":extra,"ok":1.0}
}

pub(super) fn memory() -> Document {
    let text = file("/proc/self/status");
    let mut memory = doc! {"bits":usize::BITS as i32};
    for (key, name) in [("resident", "VmRSS"), ("virtual", "VmSize")] {
        if let Some(kb) = number(&text, name) {
            memory.insert(key, (kb / 1024).min(i64::from(i32::MAX)) as i32);
        }
    }
    memory.insert(
        "supported",
        memory.contains_key("resident") && memory.contains_key("virtual"),
    );
    memory
}

pub(super) fn extra() -> Document {
    let text = file("/proc/self/status");
    let mut extra = doc! {"note":"fields vary by platform"};
    for (key, field) in [
        ("maximum_resident_set_kb", "VmHWM"),
        ("voluntary_context_switches", "voluntary_ctxt_switches"),
        ("involuntary_context_switches", "nonvoluntary_ctxt_switches"),
        ("threads", "Threads"),
    ] {
        if let Some(value) = number(&text, field) {
            extra.insert(key, value);
        }
    }
    extra
}
