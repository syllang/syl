//! Append one frame per accepted operation so long tests need no in-memory trace.
use super::{Session, Simulator};
use crate::{Error, Failure, Result};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};

/// A complete interactive trace verified against a fresh session.
#[derive(Debug)]
#[must_use]
pub struct RecordingReport {
    /// Number of simulator steps at the end of the trace.
    pub steps: u64,
    /// Number of committed rising-edge groups.
    pub cycle: u64,
    /// Reproduced terminal failure, if the recorded test failed.
    pub failure: Option<Failure>,
}

fn header(ready: &Value) -> Value {
    json!({"kind":"syltest.session","schema_version":1,"ready":ready})
}

pub(super) struct Recorder {
    file: File,
    count: u64,
}

impl Recorder {
    pub(super) fn create(path: &Path, hello: &Value) -> Result<Self> {
        let mut recorder = Self {
            file: File::create_new(path)?,
            count: 0,
        };
        recorder.write(&header(hello))?;
        Ok(recorder)
    }

    fn write(&mut self, value: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(value).map_err(record_error)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        Ok(())
    }

    pub(super) fn append(&mut self, request: &Value, reply: &Value) -> Result<()> {
        self.write(&json!({"request":request,"reply":reply}))?;
        self.count += 1;
        Ok(())
    }

    pub(super) fn complete(mut self) -> Result<()> {
        self.write(&json!({"end":self.count}))?;
        self.file.flush()?;
        Ok(())
    }
}

fn record_error(e: impl std::fmt::Display) -> Error {
    Error::Recording(e.to_string())
}

fn frame(reader: &mut impl BufRead) -> Result<Value> {
    let mut line = Vec::new();
    reader.take(66 * 1024 * 1024).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(record_error("incomplete or oversized trace record"));
    }
    crate::json::parse(&line).map_err(record_error)
}

impl Simulator<'_> {
    /// Run a recorded test again with the selected design and simulator options.
    ///
    /// The trace path is relative to the Rust process working directory.
    /// Every observed response, including a terminal error, must match. The
    /// selected design must produce the same complete greeting. The caller
    /// supplies the design, options and executable independently of the file.
    pub fn replay(self, path: impl AsRef<Path>) -> Result<RecordingReport> {
        if self.record.is_some() {
            return Err(record_error("cannot record during replay"));
        }
        let mut reader = BufReader::new(File::open(path)?);
        let first = frame(&mut reader)?;
        let mut session = self.launch()?;
        if first != header(&session.hello) {
            return Err(record_error("design or greeting changed"));
        }
        verify(&mut session, &mut reader)
    }
}

fn verify(session: &mut Session, reader: &mut impl BufRead) -> Result<RecordingReport> {
    let mut failure = None;
    let mut index = 0_u64;
    loop {
        let line = frame(reader)?;
        if line == json!({"end":index}) {
            if !reader.fill_buf()?.is_empty() {
                return Err(record_error("trailing data after completion"));
            }
            session.finish().map_err(record_error)?;
            return Ok(RecordingReport {
                steps: session.steps,
                cycle: session.cycle,
                failure,
            });
        }
        index += 1;
        if !line
            .as_object()
            .is_some_and(|f| f.len() == 2 && f.contains_key("request") && f.contains_key("reply"))
        {
            return Err(record_error(format!(
                "invalid record or end count at frame {index}"
            )));
        }
        let req = &line["request"];
        if failure.is_some()
            || !matches!(
                req["op"].as_str(),
                Some("step" | "peek" | "memory" | "describe" | "signals")
            )
        {
            return Err(record_error(format!("unexpected frame {index}")));
        }
        match session.exchange(req, Some(&line["reply"])) {
            Ok(_) => (),
            Err(Error::Simulation(e)) if e.terminal => failure = Some(*e),
            Err(err) => return Err(record_error(format!("frame {index}: {err}"))),
        }
    }
}
