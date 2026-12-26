//! Child processes that cannot hang, prompt, or return unlimited output.
use crate::error::ErrorCode;
use anyhow::{bail, Context};
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Limits {
    pub timeout: Duration,
    pub stdout: usize,
    pub stderr: usize,
}

pub struct BoundedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn terminate(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        // Every command gets a fresh group, so timeout also stops its descendants.
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn capture(
    mut reader: impl Read + Send + 'static,
    label: String,
    cap: usize,
) -> mpsc::Receiver<anyhow::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = reader
            .by_ref()
            .take(cap as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(anyhow::Error::from)
            .and_then(|_| {
                if bytes.len() > cap {
                    bail!("{label} output exceeded the {cap} byte limit");
                }
                Ok(bytes)
            });
        let _ = sender.send(result);
    });
    receiver
}

/// Run without stdin and stop the whole process group on timeout or excess output.
/// `label` names the command in errors. A nonzero exit status is not an error here.
pub fn run_bounded(
    mut command: Command,
    label: &str,
    output_label: &str,
    limits: Limits,
    spawn_context: impl FnOnce() -> String,
) -> anyhow::Result<BoundedOutput> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().with_context(spawn_context)?;
    let stdout_rx = capture(
        child.stdout.take().unwrap(),
        output_label.into(),
        limits.stdout,
    );
    let stderr_rx = capture(
        child.stderr.take().unwrap(),
        output_label.into(),
        limits.stderr,
    );
    let result = wait(&mut child, label, limits.timeout, &stdout_rx, &stderr_rx);
    if result.is_err() {
        terminate(&mut child);
    }
    result
}

fn wait(
    child: &mut Child,
    label: &str,
    timeout: Duration,
    stdout_rx: &mpsc::Receiver<anyhow::Result<Vec<u8>>>,
    stderr_rx: &mpsc::Receiver<anyhow::Result<Vec<u8>>>,
) -> anyhow::Result<BoundedOutput> {
    let deadline = Instant::now() + timeout;
    let (mut stdout, mut stderr, mut status) = (None, None, None);
    loop {
        if stdout.is_none() {
            stdout = stdout_rx.try_recv().ok().transpose()?;
        }
        if stderr.is_none() {
            stderr = stderr_rx.try_recv().ok().transpose()?;
        }
        if status.is_none() {
            status = child.try_wait()?;
        }
        match (status, stdout.take(), stderr.take()) {
            (Some(status), Some(stdout), Some(stderr)) => {
                return Ok(BoundedOutput {
                    status,
                    stdout,
                    stderr,
                })
            }
            (_, out, err) => (stdout, stderr) = (out, err),
        }
        if Instant::now() >= deadline {
            bail!(ErrorCode::Timeout.says(format!(
                "{label} command timed out after {} ms",
                timeout.as_millis()
            )));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str, timeout: u64, cap: usize) -> anyhow::Result<BoundedOutput> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let limits = Limits {
            timeout: Duration::from_millis(timeout),
            stdout: cap,
            stderr: cap,
        };
        run_bounded(command, "fixture", "Fixture", limits, || "spawn".into())
    }

    #[test]
    fn output_and_status_are_returned_even_for_failures() {
        let output = shell("echo out; echo err >&2; exit 3", 5000, 100).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(
            (output.stdout.as_slice(), output.stderr.as_slice()),
            (&b"out\n"[..], &b"err\n"[..])
        );
    }

    #[test]
    fn slow_noisy_and_interactive_commands_are_stopped() {
        let started = Instant::now();
        let error = |script, timeout, cap| shell(script, timeout, cap).err().unwrap().to_string();
        assert!(error("sleep 20", 100, 100).contains("timed out after 100 ms"));
        assert!(error("sleep 20 & wait", 100, 100).contains("timed out"));
        assert!(error("yes", 5000, 100).contains("exceeded the 100 byte limit"));
        assert!(shell("read line", 5000, 100).unwrap().status.code() != Some(0));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
