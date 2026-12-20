//! One process group per remote lookup. A blocked socket, a retry, and the
//! CNKI browser all share the same deadline. No timeout applies to downloads.
use std::{
    io::{self, PipeReader},
    os::unix::process::ExitStatusExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    process::{kill_process_group, setsid, Signal},
};

use super::{native, RemoteResult};
use crate::error::{exit_code, fail};

type Reply = Result<Vec<RemoteResult>, (i32, String)>;

fn budget(source: &str) -> Duration {
    Duration::from_secs(if source == "cnki" { 30 } else { 15 })
}

pub(super) fn request(
    source: &str,
    query: &str,
    limit: usize,
    detail: bool,
    cancel: Option<&PipeReader>,
) -> Result<Vec<RemoteResult>> {
    // The TUI Job owns the write end. For the CLI, keep it open until return;
    // even abrupt parent exit closes it and wakes the worker's watchdog.
    let (input, _keep_alive) = match cancel {
        Some(reader) => (reader.try_clone()?, None),
        None => {
            let (reader, writer) = io::pipe()?;
            (reader, Some(writer))
        }
    };
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["source-worker", source]).arg(limit.to_string());
    if detail {
        cmd.arg("--detail");
    }
    if cancel.is_none() {
        cmd.stderr(Stdio::inherit()); // CLI can show interactive CNKI prompts.
    } else {
        cmd.stderr(Stdio::null());
    }
    let start = Instant::now();
    let output = cmd
        .args(["--", query])
        .stdin(input)
        .output()
        .map_err(|e| fail(5, format!("{source}: cannot start search: {e}")))?;
    if !output.status.success() {
        let timeout = budget(source);
        if output.status.signal() == Some(Signal::KILL.as_raw()) && start.elapsed() >= timeout {
            return Err(fail(
                5,
                format!("{source}: timeout after {}s", timeout.as_secs()),
            ));
        }
        return Err(fail(
            5,
            format!("{source}: worker stopped ({})", output.status),
        ));
    }
    let reply: Reply = serde_json::from_slice(&output.stdout)
        .map_err(|e| fail(5, format!("{source}: invalid search response: {e}")))?;
    reply.map_err(|(code, message)| fail(code, message))
}

pub(crate) fn source_worker(source: &str, query: &str, limit: usize, detail: bool) -> Result<()> {
    // Only signal a fresh group we created, never the caller's terminal group.
    let group = setsid()?;
    let deadline = Instant::now() + budget(source);
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = Timespec::try_from(remaining).unwrap();
            if poll(&mut fds, Some(&timeout)) != Err(rustix::io::Errno::INTR) {
                break; // Deadline expired, parent closed the pipe, or pipe failed.
            }
        }
        let _ = kill_process_group(group, Signal::KILL);
    });
    let reply: Reply = if detail {
        native::fetch_paper(source, query).map(|row| vec![row])
    } else {
        native::discover(source, query, limit)
    }
    .map_err(|err| (exit_code(&err), format!("{err:#}")));
    serde_json::to_writer(io::stdout().lock(), &reply)?;
    Ok(())
}
