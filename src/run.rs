//! Running another program and reading what it prints, with a limit on how long it may take.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What a program printed and whether it said it succeeded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// Both streams: tmutil prints some of its refusals on stdout and some on stderr.
    pub fn text(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }
}

/// Runs the command to its end. None: it could not be started, or was stopped for taking
/// longer than `limit`.
pub fn output(cmd: &mut Command, limit: Duration) -> Option<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // Read on threads: a program that fills a pipe nobody empties never exits.
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = reader(child.stdout.take().map(|p| Box::new(p) as _));
    let err = reader(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let (stdout, stderr) = (out.join().ok()?, err.join().ok()?);
    Some(Output {
        ok: status?.success(),
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_streams_and_the_exit_status() {
        let out = output(
            Command::new("/bin/sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            (out.ok, out.stdout.trim(), out.stderr.trim()),
            (false, "out", "err")
        );
        assert!(out.text().contains("out") && out.text().contains("err"));
    }

    #[test]
    fn a_program_that_takes_too_long_is_stopped() {
        let began = Instant::now();
        let out = output(
            Command::new("/bin/sleep").arg("30"),
            Duration::from_millis(100),
        );
        assert!(out.is_none() && began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_program_that_does_not_exist_is_none() {
        assert!(
            output(
                &mut Command::new("/no/such/program"),
                Duration::from_secs(1)
            )
            .is_none()
        );
    }
}
