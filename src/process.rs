//! Running a program that isn't trusted to end or to be quiet.

use std::io::{self, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::scene::escape;

/// The most kept of each output; the rest is read and dropped, so the program never blocks on a full pipe.
const MAX_OUTPUT: u64 = 4 << 20;
/// The most lines of its messages shown when it fails.
const SHOWN_LINES: usize = 5;

pub(crate) struct Ran {
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Runs `command` with no input for at most `limit`, then kills it. An exit code other than 0 is an error that shows
/// the last lines of its messages.
pub(crate) fn run(command: &mut Command, limit: Duration) -> Result<Ran, String> {
    let deadline = Instant::now() + limit;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("it can't be started: {e}"))?;
    let (send, receive) = mpsc::channel();
    let pipes: [Option<Box<dyn Read + Send>>; 2] =
        [child.stdout.take().map(|p| Box::new(p) as _), child.stderr.take().map(|p| Box::new(p) as _)];
    for (i, mut pipe) in pipes.into_iter().flatten().enumerate() {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            // A pipe that breaks ends the output; the exit code says whether the program worked.
            let _ = pipe.by_ref().take(MAX_OUTPUT).read_to_end(&mut kept);
            let _ = io::copy(&mut pipe, &mut io::sink());
            let _ = send.send((i, kept));
        });
    }
    let mut outputs = [Vec::new(), Vec::new()];
    let mut late = false;
    for _ in 0..outputs.len() {
        match receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((i, kept)) => outputs[i] = kept,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                late = true;
                break;
            }
        }
    }
    // Both outputs are closed: it has ended, or is about to, or closed them and goes on.
    let status = loop {
        if late || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("it didn't end within {} seconds and was stopped", limit.as_secs_f64()));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::park_timeout(Duration::from_millis(1)),
            Err(e) => return Err(format!("it can't be waited for: {e}")),
        }
    };
    let [stdout, stderr] = outputs;
    if status.success() { Ok(Ran { stdout, stderr }) } else { Err(failure(status, &stderr)) }
}

fn failure(status: ExitStatus, stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out = format!("it failed ({status})");
    for line in &lines[lines.len().saturating_sub(SHOWN_LINES)..] {
        out.push_str(&format!("\n    {}", escape(line)));
    }
    out
}
