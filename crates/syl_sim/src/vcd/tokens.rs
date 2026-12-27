//! The VCD grammar is whitespace separated, including across lines. Bound the
//! scratch buffers even for a single unbroken line from a malformed producer.
use std::io::{self, BufRead};

pub(super) const MAX_BITS: u32 = 1 << 20;

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) struct Tokens<R> {
    input: R,
    line: u64,
}

impl<R: BufRead> Tokens<R> {
    pub(super) fn new(input: R) -> Self {
        Self { input, line: 1 }
    }

    pub(super) fn locate(&self, error: io::Error) -> io::Error {
        io::Error::new(error.kind(), format!("VCD line {}: {error}", self.line))
    }

    pub(super) fn next<'a>(&mut self, buf: &'a mut Vec<u8>) -> io::Result<Option<&'a str>> {
        buf.clear();
        loop {
            let bytes = self.input.fill_buf()?;
            if bytes.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if buf.is_empty() && bytes[0].is_ascii_whitespace() {
                let mut count = 0;
                for &c in bytes {
                    if !c.is_ascii_whitespace() {
                        break;
                    }
                    self.line += u64::from(c == b'\n');
                    count += 1;
                }
                self.input.consume(count);
                continue;
            }
            let size = bytes
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(bytes.len());
            let done = size < bytes.len();
            if size > MAX_BITS as usize + 1 - buf.len() {
                return Err(invalid("token exceeds the 1 MiB VCD limit"));
            }
            buf.extend_from_slice(&bytes[..size]);
            self.input.consume(size);
            if done {
                break;
            }
        }
        let text = std::str::from_utf8(buf).map_err(|_| invalid("token is not UTF-8"))?;
        Ok(Some(text))
    }

    pub(super) fn get<'a>(&mut self, buf: &'a mut Vec<u8>) -> io::Result<&'a str> {
        self.next(buf)?
            .ok_or_else(|| invalid("unexpected end of file"))
    }

    pub(super) fn end(&mut self, buf: &mut Vec<u8>) -> io::Result<()> {
        if self.get(buf)? == "$end" {
            Ok(())
        } else {
            Err(invalid("expected $end"))
        }
    }

    pub(super) fn skip(&mut self, buf: &mut Vec<u8>) -> io::Result<()> {
        while self.get(buf)? != "$end" {}
        Ok(())
    }
}
