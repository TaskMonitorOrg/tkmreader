// SPDX-License-Identifier: GPL-3.0-or-later

//! JSON output, one compact object per line, as the C++ TkmReader writes it
//! (`Dispatcher.cpp` / `JsonWriter.cpp`).
//!
//! Each session starts with a header object
//! `{"device":NAME,"session":HASH,"type":"session"}`, then every sample
//! becomes one object with `type`, `system_time`, `monotonic_time`,
//! `receive_time` and `session`, plus its data. Keys are sorted, as jsoncpp
//! sorts them. The `type` values are `acct`, `procinfo`, `ctxinfo`,
//! `procstats`, `stat`, `buddyinfo`, `wireless`, `meminfo`, `diskstats`,
//! `psi`, `vmstat` and `logpackage`.
//!
//! A `logpackage` object (LibTaskMonitor v1.2.0, `cpid` since v1.3.0, the
//! `*_usec` fields since v1.4.1) holds the package's entries under `entry`,
//! an array in arrival order; each entry has the `logger::LogEntry` fields
//! under their protobuf names (`app_name`, `pid`, `cpid`, `cid`, `prio`,
//! `message`, `system_time_sec`, `system_time_usec`, `monotonic_time_sec`,
//! `monotonic_time_usec`), with
//! `prio` as its name (`fatal`, `error`, `warn`, `notice`, `info`, `debug`,
//! `verbose`).
//!
//! One deliberate difference: the C++ reader wrote the `ctx` counters under
//! `acct.swap` (a copy-paste slip); this writer puts the swap-in counters
//! (`swapin_count`, `swapin_delay_total`, `swapin_delay_average`) there.

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::proto::{logger, monitor};
use crate::sample::{Payload, Sample};

/// Where JSON lines go.
pub struct JsonWriter {
    /// Output stream: standard output or an appended file.
    out: Box<dyn Write + Send>,
}

impl JsonWriter {
    /// Opens the JSON output.
    ///
    /// # Arguments
    /// * `dest` - `stdout`, or a file path. A file is appended to; when it
    ///   already holds data a blank line separates the runs, as in C++.
    ///
    /// # Errors
    /// I/O errors from opening the file.
    pub fn open(dest: &str) -> io::Result<Self> {
        if dest == "stdout" {
            return Ok(Self { out: Box::new(io::stdout()) });
        }
        let path = Path::new(dest);
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        if f.seek(SeekFrom::End(0))? > 0 {
            f.write_all(b"\n")?;
        }
        Ok(Self { out: Box::new(BufWriter::new(f)) })
    }

    /// A writer into any stream (tests).
    pub fn to_writer(out: Box<dyn Write + Send>) -> Self {
        Self { out }
    }

    /// Writes the session header.
    ///
    /// # Arguments
    /// * `device` - Device name (`--name`).
    /// * `session` - Session hash from the device.
    pub fn session(&mut self, device: &str, session: &str) -> io::Result<()> {
        self.line(&json!({"type": "session", "device": device, "session": session}))
    }

    /// Writes one sample.
    ///
    /// # Arguments
    /// * `session` - Hash of the session the sample belongs to.
    /// * `s` - The sample.
    pub fn sample(&mut self, session: &str, s: &Sample) -> io::Result<()> {
        self.line(&sample_value(session, s))
    }

    /// Writes one value as a line and flushes, so readers of a pipe or a
    /// growing file see complete records.
    fn line(&mut self, v: &Value) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, v)?;
        self.out.write_all(b"\n")?;
        self.out.flush()
    }
}

/// Builds the JSON object for a sample, as the C++ `print*` functions do.
///
/// # Arguments
/// * `session` - Session hash.
/// * `s` - The sample.
pub fn sample_value(session: &str, s: &Sample) -> Value {
    let mut head = Map::new();
    let kind = match &s.payload {
        Payload::ProcAcct(a) => {
            proc_acct(&mut head, a);
            "acct"
        }
        Payload::ProcInfo(p) => {
            for e in &p.entry {
                head.insert(
                    e.pid.to_string(),
                    json!({
                        "comm": e.comm, "pid": e.pid, "ppid": e.ppid, "nstgid": e.nstgid, "ctx_id": e.ctx_id,
                        "ctx_name": e.ctx_name, "cpu_time": e.cpu_time, "cpu_percent": e.cpu_percent,
                        "mem_rss": e.mem_rss, "mem_pss": e.mem_pss, "fd_count": e.fd_count,
                    }),
                );
            }
            "procinfo"
        }
        Payload::ContextInfo(c) => {
            for e in &c.entry {
                head.insert(
                    e.ctx_name.clone(),
                    json!({
                        "ctx_id": e.ctx_id, "ctx_name": e.ctx_name, "total_cpu_time": e.total_cpu_time,
                        "total_cpu_percent": e.total_cpu_percent, "total_mem_rss": e.total_mem_rss,
                        "total_mem_pss": e.total_mem_pss, "total_fd_count": e.total_fd_count,
                    }),
                );
            }
            "ctxinfo"
        }
        Payload::ProcEvent(e) => {
            head.insert(
                "procstats".into(),
                json!({
                    "fork_count": e.fork_count, "exec_count": e.exec_count, "exit_count": e.exit_count,
                    "uid_count": e.uid_count, "gid_count": e.gid_count,
                }),
            );
            "procstats"
        }
        Payload::SysProcStat(st) => {
            let c = st.cpu.clone().unwrap_or_default();
            head.insert("cpu".into(), cpu_stat(&c));
            for core in &st.core {
                head.insert(core.name.clone(), cpu_stat(core));
            }
            "stat"
        }
        Payload::SysProcBuddyInfo(b) => {
            for (i, n) in b.node.iter().enumerate() {
                head.insert(i.to_string(), json!({"name": n.name, "zone": n.zone, "data": n.data}));
            }
            "buddyinfo"
        }
        Payload::SysProcWireless(w) => {
            for (i, f) in w.ifw.iter().enumerate() {
                head.insert(
                    i.to_string(),
                    json!({
                        "name": f.name, "status": f.status, "quality_link": f.quality_link,
                        "quality_level": f.quality_level, "quality_noise": f.quality_noise,
                        "discarded_nwid": f.discarded_nwid, "discarded_crypt": f.discarded_crypt,
                        "discarded_frag": f.discarded_frag, "discarded_retry": f.discarded_retry,
                        "discarded_misc": f.discarded_misc, "missed_beacon": f.missed_beacon,
                    }),
                );
            }
            "wireless"
        }
        Payload::SysProcMemInfo(m) => {
            head.insert(
                "meminfo".into(),
                json!({
                    "mem_total": m.mem_total, "mem_free": m.mem_free, "mem_available": m.mem_available,
                    "mem_cached": m.mem_cached, "mem_available_percent": m.mem_percent, "active": m.active,
                    "inactive": m.inactive, "slab": m.slab, "kreclaimable": m.kreclaimable,
                    "sreclaimable": m.sreclaimable, "sunreclaim": m.sunreclaim, "kernel_stack": m.kernel_stack,
                    "swap_total": m.swap_total, "swap_free": m.swap_free, "swap_cached": m.swap_cached,
                    "swap_free_percent": m.swap_percent,
                }),
            );
            "meminfo"
        }
        Payload::SysProcDiskStats(d) => {
            for e in &d.disk {
                head.insert(
                    e.name.clone(),
                    json!({
                        "major": e.node_major, "minor": e.node_minor, "name": e.name,
                        "reads_completed": e.reads_completed, "reads_merged": e.reads_merged,
                        "reads_spent_ms": e.reads_spent_ms, "writes_completed": e.writes_completed,
                        "writes_merged": e.writes_merged, "writes_spent_ms": e.writes_spent_ms,
                        "io_in_progress": e.io_in_progress, "io_spent_ms": e.io_spent_ms,
                        "io_weighted_ms": e.io_weighted_ms,
                    }),
                );
            }
            "diskstats"
        }
        Payload::SysProcPressure(p) => {
            for (key, some, full) in [("cpu", &p.cpu_some, &p.cpu_full), ("mem", &p.mem_some, &p.mem_full), ("io", &p.io_some, &p.io_full)] {
                if some.is_none() && full.is_none() {
                    continue;
                }
                let mut o = Map::new();
                if let Some(d) = some {
                    o.insert("some".into(), psi(d));
                }
                if let Some(d) = full {
                    o.insert("full".into(), psi(d));
                }
                head.insert(key.into(), Value::Object(o));
            }
            "psi"
        }
        Payload::LogPackage(l) => {
            let entries: Vec<Value> = l.entry.iter().map(log_entry).collect();
            head.insert("entry".into(), Value::Array(entries));
            "logpackage"
        }
        Payload::SysProcVmStat(v) => {
            let vals = crate::model::vm_values(v);
            let o: Map<String, Value> = crate::model::VM_FIELDS.iter().zip(vals).map(|(k, v)| ((*k).to_string(), json!(v))).collect();
            head.insert("vmstat".into(), Value::Object(o));
            "vmstat"
        }
    };
    head.insert("type".into(), json!(kind));
    head.insert("system_time".into(), json!(s.times.system));
    head.insert("monotonic_time".into(), json!(s.times.monotonic));
    head.insert("receive_time".into(), json!(s.times.receive));
    head.insert("session".into(), json!(session));
    Value::Object(head)
}

/// One log entry, with the priority by name.
fn log_entry(e: &logger::LogEntry) -> Value {
    json!({
        "app_name": e.app_name, "pid": e.pid, "cpid": e.cpid, "cid": e.cid, "prio": prio_name(e.prio),
        "message": e.message, "system_time_sec": e.system_time_sec,
        "system_time_usec": e.system_time_usec, "monotonic_time_sec": e.monotonic_time_sec,
        "monotonic_time_usec": e.monotonic_time_usec,
    })
}

/// Name of a `LogEntry.Priority` value, e.g. `"warn"`; the number as text
/// when this build doesn't know it.
pub fn prio_name(prio: i32) -> String {
    logger::log_entry::Priority::try_from(prio).map(|p| p.as_str_name().to_string()).unwrap_or_else(|_| prio.to_string())
}

/// One /proc/stat CPU line.
fn cpu_stat(c: &monitor::CpuStat) -> Value {
    json!({"all": c.all, "usr": c.usr, "sys": c.sys, "iow": c.iow})
}

/// One PSI line; the averages are widened from `float` as jsoncpp does.
fn psi(d: &monitor::PsiData) -> Value {
    json!({"avg10": d.avg10 as f64, "avg60": d.avg60 as f64, "avg300": d.avg300 as f64, "total": d.total})
}

/// Fills the `acct` object groups.
fn proc_acct(head: &mut Map<String, Value>, a: &monitor::ProcAcct) {
    head.insert(
        "common".into(),
        json!({
            "ac_comm": a.ac_comm, "ac_uid": a.ac_uid, "ac_gid": a.ac_gid, "ac_pid": a.ac_pid,
            "ac_ppid": a.ac_ppid, "ac_utime": a.ac_utime, "ac_stime": a.ac_stime,
        }),
    );
    let c = a.cpu.unwrap_or_default();
    head.insert(
        "cpu".into(),
        json!({
            "cpu_count": c.cpu_count, "cpu_run_real_total": c.cpu_run_real_total,
            "cpu_run_virtual_total": c.cpu_run_virtual_total, "cpu_delay_total": c.cpu_delay_total,
            "cpu_delay_average": c.cpu_delay_average,
        }),
    );
    let m = a.mem.unwrap_or_default();
    head.insert(
        "mem".into(),
        json!({"coremem": m.coremem, "virtmem": m.virtmem, "hiwater_rss": m.hiwater_rss, "hiwater_vm": m.hiwater_vm}),
    );
    let x = a.ctx.unwrap_or_default();
    head.insert("ctx".into(), json!({"nvcsw": x.nvcsw, "nivcsw": x.nivcsw}));
    let s = a.swp.unwrap_or_default();
    head.insert(
        "swap".into(),
        json!({"swapin_count": s.swapin_count, "swapin_delay_total": s.swapin_delay_total, "swapin_delay_average": s.swapin_delay_average}),
    );
    let i = a.io.unwrap_or_default();
    head.insert(
        "io".into(),
        json!({
            "blkio_count": i.blkio_count, "blkio_delay_total": i.blkio_delay_total,
            "blkio_delay_average": i.blkio_delay_average, "read_bytes": i.read_bytes,
            "write_bytes": i.write_bytes, "read_char": i.read_char, "write_char": i.write_char,
            "read_syscalls": i.read_syscalls, "write_syscalls": i.write_syscalls,
        }),
    );
    let r = a.reclaim.unwrap_or_default();
    head.insert(
        "reclaim".into(),
        json!({"freepages_count": r.freepages_count, "freepages_delay_total": r.freepages_delay_total, "freepages_delay_average": r.freepages_delay_average}),
    );
    let t = a.thrashing.unwrap_or_default();
    head.insert(
        "thrashing".into(),
        json!({"thrashing_count": t.thrashing_count, "thrashing_delay_total": t.thrashing_delay_total, "thrashing_delay_average": t.thrashing_delay_average}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Times;

    /// A sample with fixed clocks.
    fn smp(payload: Payload) -> Sample {
        Sample { times: Times { system: 100, monotonic: 50, receive: 101 }, payload }
    }

    #[test]
    fn header_fields_and_sorted_keys() {
        let v = sample_value("h1", &smp(Payload::ProcEvent(monitor::ProcEvent { fork_count: 3, ..Default::default() })));
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"monotonic_time":50,"procstats":{"exec_count":0,"exit_count":0,"fork_count":3,"gid_count":0,"uid_count":0},"receive_time":101,"session":"h1","system_time":100,"type":"procstats"}"#
        );
    }

    #[test]
    fn lists_are_keyed_like_cpp() {
        let st = monitor::SysProcStat {
            cpu: Some(monitor::CpuStat { name: "cpu".into(), all: 10, ..Default::default() }),
            core: vec![monitor::CpuStat { name: "cpu0".into(), all: 7, ..Default::default() }],
        };
        let v = sample_value("h", &smp(Payload::SysProcStat(st)));
        assert_eq!(v["type"], "stat");
        assert_eq!(v["cpu"]["all"], 10);
        assert_eq!(v["cpu0"]["all"], 7);

        let p = monitor::ProcInfo { entry: vec![monitor::ProcInfoEntry { pid: 42, comm: "x".into(), ..Default::default() }] };
        assert_eq!(sample_value("h", &smp(Payload::ProcInfo(p)))["42"]["comm"], "x");
        let p = monitor::ProcInfo { entry: vec![monitor::ProcInfoEntry { pid: 42, nstgid: 5, ..Default::default() }] };
        assert_eq!(sample_value("h", &smp(Payload::ProcInfo(p)))["42"]["nstgid"], 5);

        let b = monitor::SysProcBuddyInfo { node: vec![monitor::BuddyInfo { name: "Node 0".into(), zone: "DMA".into(), data: "1 2".into() }] };
        assert_eq!(sample_value("h", &smp(Payload::SysProcBuddyInfo(b)))["0"]["zone"], "DMA");
    }

    #[test]
    fn psi_skips_missing_groups() {
        let p = monitor::SysProcPressure { cpu_some: Some(monitor::PsiData { avg10: 1.5, ..Default::default() }), ..Default::default() };
        let v = sample_value("h", &smp(Payload::SysProcPressure(p)));
        assert_eq!(v["cpu"]["some"]["avg10"], 1.5);
        assert!(v["cpu"].get("full").is_none());
        assert!(v.get("mem").is_none() && v.get("io").is_none());
    }

    #[test]
    fn acct_and_vmstat_groups() {
        let a = monitor::ProcAcct { ac_pid: 9, swp: Some(monitor::ProcAcctSwp { swapin_count: 4, ..Default::default() }), ..Default::default() };
        let v = sample_value("h", &smp(Payload::ProcAcct(a)));
        assert_eq!(v["type"], "acct");
        assert_eq!(v["common"]["ac_pid"], 9);
        assert_eq!(v["swap"]["swapin_count"], 4);
        let v = sample_value("h", &smp(Payload::SysProcVmStat(monitor::SysProcVmStat { oom_kill: 2, ..Default::default() })));
        assert_eq!(v["vmstat"]["oom_kill"], 2);
        assert_eq!(v["vmstat"].as_object().unwrap().len(), 32);
    }

    #[test]
    fn log_package_lists_entries() {
        let pkg = logger::LogPackage {
            entry: vec![
                logger::LogEntry { app_name: "app".into(), pid: 7, cpid: 2, cid: u64::MAX, prio: 2, message: "low disk".into(), system_time_sec: 5, system_time_usec: 120, monotonic_time_sec: 3, monotonic_time_usec: 45 },
                logger::LogEntry { app_name: "b".into(), prio: 4, ..Default::default() },
            ],
        };
        let v = sample_value("h", &smp(Payload::LogPackage(pkg)));
        assert_eq!(v["type"], "logpackage");
        assert_eq!(v["entry"].as_array().unwrap().len(), 2);
        assert_eq!(v["entry"][0]["prio"], "warn");
        assert_eq!(v["entry"][0]["cid"], u64::MAX);
        assert_eq!((v["entry"][0]["pid"].as_u64(), v["entry"][0]["cpid"].as_u64()), (Some(7), Some(2)));
        assert_eq!(v["entry"][0]["message"], "low disk");
        assert_eq!(v["entry"][0]["system_time_sec"], 5);
        assert_eq!(v["entry"][0]["system_time_usec"], 120);
        assert_eq!(v["entry"][0]["monotonic_time_sec"], 3);
        assert_eq!(v["entry"][0]["monotonic_time_usec"], 45);
        assert_eq!(v["entry"][1]["prio"], "info");
        assert_eq!(prio_name(42), "42");
    }

    #[test]
    fn file_runs_are_separated() {
        let p = std::env::temp_dir().join(format!("tkmreader-json-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let ps = p.to_str().unwrap();
        JsonWriter::open(ps).unwrap().session("dev", "1").unwrap();
        JsonWriter::open(ps).unwrap().session("dev", "2").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text, "{\"device\":\"dev\",\"session\":\"1\",\"type\":\"session\"}\n\n{\"device\":\"dev\",\"session\":\"2\",\"type\":\"session\"}\n");
        let _ = std::fs::remove_file(&p);
    }
}
