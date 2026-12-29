//! A trusted, explicitly selected executable. Keep all blocking pipe I/O off
//! the simulator thread, including writes to a child that stops reading.
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};

const FRAME_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LIMIT: u64 = 4096;

struct Request {
    line: Vec<u8>,
    finish: bool,
}

pub(super) struct Process {
    child: Option<Child>,
    requests: SyncSender<Request>,
    replies: Receiver<io::Result<Vec<u8>>>,
    stderr: Receiver<Vec<u8>>,
    timeout: Duration,
}

impl Process {
    pub fn spawn(path: &Path, timeout: Duration) -> io::Result<Self> {
        let mut command = if path.extension().is_some_and(|ext| ext == "py") {
            let mut python = Command::new("python3");
            // Keep sibling imports from the selected script's directory.
            // Ignore PYTHONPATH and the user's site packages.
            python.args(["-E", "-s", "-B", "-u"]).arg(path);
            python
        } else {
            Command::new(path)
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // A model may run an RTL simulator that inherits its pipes.
            command.process_group(0);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped model stdin");
        let stdout = child.stdout.take().expect("piped model stdout");
        let mut stderr = child.stderr.take().expect("piped model stderr");
        let (requests, incoming) = mpsc::sync_channel(1);
        let (outgoing, replies) = mpsc::sync_channel(1);
        let (errors, diagnostics) = mpsc::sync_channel(1);
        // Own the child before spawning workers so thread startup failure
        // follows the same kill-and-reap path as simulation errors.
        let process = Self {
            child: Some(child),
            requests,
            replies,
            stderr: diagnostics,
            timeout,
        };
        thread::Builder::new().spawn(move || run(stdin, stdout, incoming, outgoing))?;
        thread::Builder::new().spawn(move || {
            let mut prefix = Vec::new();
            let _ = stderr.by_ref().take(STDERR_LIMIT).read_to_end(&mut prefix);
            let _ = errors.send(prefix);
            let _ = io::copy(&mut stderr, &mut io::sink());
        })?;
        Ok(process)
    }

    pub fn exchange(&mut self, mut line: Vec<u8>, finish: bool) -> Result<Vec<u8>, String> {
        if line.len() >= FRAME_LIMIT {
            return Err(format!("model request exceeds {FRAME_LIMIT} bytes"));
        }
        line.push(b'\n');
        self.request(Request { line, finish })
            .map_err(|mut reason| {
                if let Some(code) = self.terminate() {
                    reason.push_str(&format!("; model exit code {code}"));
                }
                if let Ok(bytes) = self.stderr.recv_timeout(Duration::from_millis(50))
                    && !bytes.is_empty()
                {
                    reason.push_str(&format!(
                        "; model stderr: {}",
                        String::from_utf8_lossy(&bytes).trim()
                    ));
                }
                reason
            })
    }

    fn request(&mut self, request: Request) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        let finish = request.finish;
        let timeout = || format!("model timed out after {} ms", self.timeout.as_millis());
        self.requests
            .try_send(request)
            .map_err(|_| "model pipe closed")?;
        let line = self
            .replies
            .recv_timeout(self.timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => timeout(),
                RecvTimeoutError::Disconnected => "model pipe closed".into(),
            })?
            .map_err(|e| e.to_string())?;
        if finish {
            let child = self.child.as_mut().expect("active model");
            loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    self.child = None;
                    if !status.success() {
                        return Err(format!("model exited with {status}"));
                    }
                    break;
                }
                if start.elapsed() >= self.timeout {
                    return Err(timeout());
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(line)
    }

    fn terminate(&mut self) -> Option<i32> {
        let mut child = self.child.take()?;
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        }
        let _ = child.kill();
        child.wait().ok()?.code()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn run(
    stdin: ChildStdin,
    stdout: ChildStdout,
    requests: Receiver<Request>,
    replies: SyncSender<io::Result<Vec<u8>>>,
) {
    let mut input = Some(stdin);
    let mut output = BufReader::new(stdout);
    for request in requests {
        let reply = (|| {
            input
                .as_mut()
                .expect("open model stdin")
                .write_all(&request.line)?;
            if request.finish {
                input.take();
            }
            let mut line = Vec::new();
            output
                .by_ref()
                .take(FRAME_LIMIT as u64)
                .read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") {
                let message = if line.len() == FRAME_LIMIT {
                    format!("model reply exceeds {FRAME_LIMIT} bytes")
                } else {
                    "unexpected EOF before a complete model reply".into()
                };
                return Err(io::Error::new(io::ErrorKind::InvalidData, message));
            }
            if request.finish && !output.fill_buf()?.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "extra output after model finish",
                ));
            }
            Ok(line)
        })();
        let stop = reply.is_err() || request.finish;
        if replies.send(reply).is_err() || stop {
            break;
        }
    }
}
