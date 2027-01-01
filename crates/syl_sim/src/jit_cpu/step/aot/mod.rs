//! Opt-in Linux experiment. The cache is an executable trust boundary, like
//! Cargo's target directory. Only use a process-owner-private local directory.
#[cfg(any(feature = "aot-cone", feature = "aot-prefix"))]
mod cone;
mod emit;
#[cfg(test)]
mod tests;

use super::{FastOp, Phase, RuntimeError, liveness};
use crate::FastProgram;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Command,
};

const CC: &str = "/usr/bin/gcc";
const FLAGS: &[&str] = &[
    "-std=gnu11",
    "-O3",
    "-march=native",
    "-fPIC",
    "-shared",
    "-o",
    "model.so",
    "model.c",
];
fn invalid(e: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Invalid(format!("cpu-aot: {e}"))
}

fn output(command: &mut Command) -> Result<String, RuntimeError> {
    let result = command.output().map_err(invalid)?;
    if !result.status.success() {
        return Err(invalid(format!(
            "{command:?} failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    String::from_utf8(result.stdout).map_err(invalid)
}

pub(super) struct Library(*mut libc::c_void);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: sole owner of the handle. Phase pointers never escape the stepper.
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

impl Library {
    fn phase(&self, symbol: &CStr) -> Result<Phase, RuntimeError> {
        // SAFETY: valid handle and static NUL-terminated symbol.
        let p = unsafe { libc::dlsym(self.0, symbol.as_ptr()) };
        if p.is_null() {
            return Err(invalid(format!("missing {symbol:?}")));
        }
        // SAFETY: only the three uint64_t(uint64_t*) entry points are requested.
        Ok(unsafe { std::mem::transmute::<*mut libc::c_void, Phase>(p) })
    }
}

pub(super) struct Program {
    pub library: Library,
    pub requests: Option<Phase>,
    pub full: Phase,
    pub edge: Phase,
    pub bytes: usize,
    pub memo_words: usize,
}

pub(super) fn compile(
    dir: &Path,
    p: &FastProgram,
    requests: Option<&[u64]>,
    outputs: &[u64],
    edge_ops: &[FastOp],
    edge_inputs: &[u64],
    state: &[u64],
) -> Result<Program, RuntimeError> {
    let mut source = String::from(emit::HEADER);
    // Record the selected schedule even when both plans happen to emit the
    // same operations. The full source, including this marker, keys the cache.
    #[cfg(feature = "jit-edgecut")]
    source.push_str("/* jit-edgecut */\n");
    #[cfg(feature = "aot-cone")]
    cone::write_header(&mut source);
    let mut settle = |name, published: &[u64]| {
        let mut inputs = published.to_vec();
        let ops = liveness::trace(p.comb.iter(), &mut inputs);
        // The dedicated FastProgram constant is outside all RAM and signal slots.
        // As in the JIT, an omitted live-in reads the literal zero (v0).
        #[cfg(feature = "jit-const-zero")]
        {
            inputs[p.zero_slot] = 0;
        }
        emit::phase(&mut source, name, &ops, &inputs, published)
    };
    if let Some(words) = requests {
        settle("syl_requests", words);
    }
    let memo_words = settle("syl_full", outputs);
    emit::phase(&mut source, "syl_edge", edge_ops, edge_inputs, state);
    let (library, bytes) = load(dir, &source)?;
    #[cfg(feature = "aot-prefix")]
    eprintln!("cpu-aot prefix=true memo_words={memo_words}");
    Ok(Program {
        requests: requests
            .map(|_| library.phase(c"syl_requests"))
            .transpose()?,
        full: library.phase(c"syl_full")?,
        edge: library.phase(c"syl_edge")?,
        library,
        memo_words,
        bytes,
    })
}

fn load(dir: &Path, source: &str) -> Result<(Library, usize), RuntimeError> {
    let dir = dir.canonicalize().map_err(invalid)?;
    let m = dir.metadata().map_err(invalid)?;
    // SAFETY: geteuid has no preconditions.
    if !m.is_dir() || m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
        return Err(invalid(
            "expected private cache directory owned by caller (mode 0700)",
        ));
    }
    let version = output(Command::new(CC).arg("--version"))?;
    let target = output(Command::new(CC).args(["-march=native", "-Q", "--help=target"]))?;
    let build = format!("{CC} {}\n{version}\n{target}", FLAGS.join(" "));
    let key = format!(
        "{:x}",
        Sha256::new()
            .chain_update(build.as_bytes())
            .chain_update([0])
            .chain_update(source.as_bytes())
            .finalize()
    );
    let path = dir.join(&key);
    let hit = path.try_exists().map_err(invalid)?;
    if !hit {
        let tmp = tempfile::tempdir_in(&dir).map_err(invalid)?;
        fs::write(tmp.path().join("model.c"), source).map_err(invalid)?;
        fs::write(tmp.path().join("build.txt"), &build).map_err(invalid)?;
        output(Command::new(CC).current_dir(tmp.path()).args(FLAGS))?;
        let object = fs::read(tmp.path().join("model.so")).map_err(invalid)?;
        fs::write(
            tmp.path().join("sha256"),
            format!("{:x}", Sha256::digest(object)),
        )
        .map_err(invalid)?;
        // Atomic publication. If a concurrent builder wins, verify its output too.
        if let Err(e) = fs::rename(tmp.path(), &path)
            && !path.is_dir()
        {
            return Err(invalid(e));
        }
    }
    let so = path.join("model.so");
    let object = fs::read(&so).map_err(invalid)?;
    let digest = format!("{:x}", Sha256::digest(&object));
    if fs::read(path.join("model.c")).map_err(invalid)? != source.as_bytes()
        || fs::read(path.join("build.txt")).map_err(invalid)? != build.as_bytes()
        || fs::read_to_string(path.join("sha256")).map_err(invalid)? != digest
    {
        return Err(invalid("AOT artifact mismatch"));
    }
    let sections = output(Command::new("/usr/bin/size").arg("-A").arg(&so))?;
    let bytes = sections
        .lines()
        .find_map(|line| {
            let mut f = line.split_whitespace();
            if f.next()? != ".text" {
                return None;
            }
            f.next()?.parse::<usize>().ok()
        })
        .filter(|&n| n > 0)
        .ok_or_else(|| invalid("missing .text"))?;
    let name = CString::new(so.as_os_str().as_encoded_bytes()).map_err(invalid)?;
    // SAFETY: generated artifact in a trusted cache with local compiler and source.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW) };
    if handle.is_null() {
        return Err(invalid(format!("dlopen failed for {so:?}")));
    }
    let library = Library(handle);
    eprintln!(
        "cpu-aot cache_hit={hit} path={path:?} sha256={digest} object_bytes={} text_bytes={bytes} edgecut={} zero={} part_select={} truncated_shr={} cone={} command={CC} {}",
        object.len(),
        cfg!(feature = "jit-edgecut"),
        cfg!(feature = "jit-const-zero"),
        cfg!(feature = "fast-part-select"),
        cfg!(feature = "fast-truncated-shr"),
        cfg!(feature = "aot-cone"),
        FLAGS.join(" ")
    );
    Ok((library, bytes))
}
