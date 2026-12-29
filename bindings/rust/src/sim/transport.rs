//! Exactly one in-flight command. The worker performs both blocking pipe
//! operations so the same deadline also applies when a tool stops reading.
use crate::{Error, Result, error::protocol};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

const REQUEST_LIMIT: usize = 1024 * 1024;
const RESPONSE_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Pipe {
    child: Child,
    send: Sender<Vec<u8>>,
    receive: Receiver<io::Result<Vec<u8>>>,
    timeout: Duration,
    stderr: File,
    exited: bool,
}

fn receive_line(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    reader.take(RESPONSE_LIMIT).read_until(b'\n', &mut line)?;
    if line.len() as u64 == RESPONSE_LIMIT {
        return Err(io::Error::other("sylc response exceeded 64 MiB"));
    }
    if line.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "missing sylc response",
        ));
    }
    Ok(line)
}

impl Pipe {
    pub fn open(cmd: &mut Command, timeout: Duration) -> Result<(Self, Value)> {
        if timeout.is_zero() {
            return Err(Error::Invalid("timeout must be positive".into()));
        }
        let stderr = tempfile::tempfile()?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.try_clone()?)
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (send, requests) = mpsc::channel::<Vec<u8>>();
        let (responses, receive) = mpsc::channel();
        let mut pipe = Self {
            child,
            send,
            receive,
            timeout,
            stderr,
            exited: false,
        };
        thread::Builder::new()
            .name("syltest-io".into())
            .spawn(move || {
                if responses.send(receive_line(&mut output)).is_err() {
                    return;
                }
                for request in requests {
                    let result = input
                        .write_all(&request)
                        .and_then(|_| input.flush())
                        .and_then(|_| receive_line(&mut output));
                    let failed = result.is_err();
                    if responses.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        let hello = pipe.read()?;
        Ok((pipe, hello))
    }

    pub fn limit_timeout(&mut self, limit: Duration) {
        self.timeout = self.timeout.min(limit);
    }

    fn stop(&mut self) {
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = true;
        }
    }

    fn diagnostics(&mut self) -> String {
        let mut bytes = Vec::new();
        let tail = self
            .stderr
            .metadata()
            .map_or(0, |m| m.len().saturating_sub(64 * 1024));
        let _ = self
            .stderr
            .seek(SeekFrom::Start(tail))
            .and_then(|_| self.stderr.read_to_end(&mut bytes));
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn broken(&mut self, reason: impl std::fmt::Display) -> Error {
        self.stop();
        let status = self
            .child
            .wait()
            .map_or_else(|e| e.to_string(), |s| s.to_string());
        Error::Process {
            status,
            stderr: format!("{reason}\n{}", self.diagnostics()),
        }
    }

    fn read(&mut self) -> Result<Value> {
        match self.receive.recv_timeout(self.timeout) {
            Ok(Ok(line)) => crate::json::parse(&line).map_err(protocol),
            Ok(Err(e)) => Err(self.broken(e)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.stop();
                Err(Error::Timeout(self.timeout))
            }
            Err(e) => Err(self.broken(e)),
        }
    }

    pub fn request(&mut self, request: &Value) -> Result<Value> {
        let mut line = serde_json::to_vec(request).map_err(protocol)?;
        if line.len() > REQUEST_LIMIT {
            return Err(Error::Invalid(
                "request exceeds the 1 MiB line limit".into(),
            ));
        }
        line.push(b'\n');
        if self.send.send(line).is_err() {
            return Err(self.broken("communication worker terminated"));
        }
        self.read()
    }

    pub fn finish(mut self, expect_success: bool) -> Result<()> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.exited = true;
                if status.code() != Some(if expect_success { 0 } else { 1 }) {
                    return Err(Error::Process {
                        status: status.to_string(),
                        stderr: self.diagnostics(),
                    });
                }
                return Ok(());
            }
            if start.elapsed() >= self.timeout {
                return Err(Error::Timeout(self.timeout));
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stop();
    }
}
