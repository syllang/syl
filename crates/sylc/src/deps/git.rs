//! Git transport for explicit dependency commands. Only a private, fresh
//! bare repository runs Git. Read raw committed blobs, bypassing checkout,
//! filters, attributes, submodules, hooks and user repository configuration.
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use syl_session::{GitDependency, MANIFEST_FILE_NAME, ProjectError};

pub(super) fn fetch(pin: &GitDependency) -> Result<(), ProjectError> {
    install(pin).map_err(|error| ProjectError::DependencyFetch {
        package: pin.package.clone(),
        message: format!("{} @ {}: {error}", pin.git, pin.rev),
    })
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    if let Err(error) = fs::create_dir(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    // Canonical comparison also rejects directory junctions.
    if !fs::symlink_metadata(path)?.is_dir() || path.canonicalize()? != path {
        return Err(io::Error::other(format!(
            "{} must be a non-symlink directory",
            path.display()
        )));
    }
    Ok(())
}

fn install(pin: &GitDependency) -> io::Result<()> {
    let cache = pin
        .destination
        .parent()
        .expect("validated cache destination");
    ensure_directory(cache.parent().expect("project cache"))?;
    ensure_directory(cache)?;
    let temporary = tempfile::tempdir_in(cache)?;
    let git = Git::prepare(temporary.path(), pin)?;
    let files = git.files(&pin.rev)?;
    let staging = temporary.path().join("snapshot");
    fs::create_dir(&staging)?;
    git.extract(&files, &staging)?;

    // An unpinned cache may remain from a failed update. Reuse it only
    // after comparing it to the actual commit, preserving any local edits.
    match fs::symlink_metadata(&pin.destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::rename(staging, &pin.destination)
        }
        Err(error) => Err(error),
        Ok(info) if info.is_dir() && identical(&staging, &pin.destination)? => Ok(()),
        Ok(_) => Err(io::Error::other(format!(
            "refusing to overwrite {}, move it aside and retry",
            pin.destination.display()
        ))),
    }
}

fn identical(expected: &Path, existing: &Path) -> io::Result<bool> {
    let mut pending = vec![(expected.to_owned(), existing.to_owned())];
    while let Some((a, b)) = pending.pop() {
        let mut unmatched = fs::read_dir(&a)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<BTreeSet<_>>>()?;
        for entry in fs::read_dir(&b)? {
            let entry = entry?;
            if !unmatched.remove(&entry.file_name()) {
                return Ok(false);
            }
            let left = a.join(entry.file_name());
            let right = entry.path();
            let Ok(meta) = fs::symlink_metadata(&left) else {
                return Ok(false);
            };
            if entry.file_type()? != meta.file_type() {
                return Ok(false);
            }
            if meta.is_dir() {
                pending.push((left, right));
            } else if !meta.is_file() || !same_contents(&left, &right)? {
                return Ok(false);
            }
        }
        if !unmatched.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_contents(a: &Path, b: &Path) -> io::Result<bool> {
    let mut left = File::open(a)?;
    let mut right = File::open(b)?;
    if left.metadata()?.len() != right.metadata()?.len() {
        return Ok(false);
    }
    let (mut expected, mut actual) = ([0; 8192], [0; 8192]);
    loop {
        let n = left.read(&mut expected)?;
        if n == 0 {
            return Ok(right.read(&mut actual)? == 0);
        }
        right.read_exact(&mut actual[..n])?;
        if expected[..n] != actual[..n] {
            return Ok(false);
        }
    }
}

struct Git<'a> {
    scratch: &'a Path,
    search_path: Option<OsString>,
    alternates: Option<OsString>,
}

// Git starts in a private working directory. Resolve caller-relative tool
// directories before switching to it, without adding cwd for empty entries.
fn git_search_path() -> io::Result<Option<OsString>> {
    let Some(path) = env::var_os("PATH") else {
        return Ok(None);
    };
    let cwd = env::current_dir()?;
    let dirs = env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| cwd.join(dir));
    env::join_paths(dirs).map(Some).map_err(io::Error::other)
}

impl<'a> Git<'a> {
    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(self.scratch)
            .env_clear()
            .env("HOME", self.scratch)
            .env("USERPROFILE", self.scratch)
            .env("XDG_CONFIG_HOME", self.scratch)
            .env("GIT_DIR", self.scratch.join("bare"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "https")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .args([
                "--no-pager",
                "-c",
                "core.hooksPath=disabled-hooks",
                "-c",
                "credential.helper=",
                "-c",
                "http.sslVerify=true",
                "-c",
                "http.followRedirects=false",
                "-c",
                "fetch.fsckObjects=true",
            ]);
        if let Some(path) = &self.search_path {
            cmd.env("PATH", path);
        }
        for key in ["SystemRoot", "PATHEXT"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        if let Some(objects) = &self.alternates {
            cmd.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects);
        }
        cmd
    }

    fn run(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        let mut command = self.command();
        // Only HTTPS fetches need the caller's trust bundle. Keep Git's other
        // environment settings, including credentials and TLS overrides, out.
        if args[0] == "fetch"
            && let Some(path) = env::var_os("GIT_SSL_CAINFO")
        {
            command.env("GIT_SSL_CAINFO", std::path::absolute(path)?);
        }
        let output = command
            .args(args)
            .output()
            .map_err(|error| io::Error::other(format!("failed to run git {}: {error}", args[0])))?;
        if !output.status.success() {
            let message: String = String::from_utf8_lossy(&output.stderr)
                .chars()
                .filter(|c| !c.is_control())
                .take(512)
                .collect();
            return Err(io::Error::other(format!(
                "git {} failed: {message}",
                args[0]
            )));
        }
        Ok(output.stdout)
    }

    fn prepare(scratch: &'a Path, pin: &GitDependency) -> io::Result<Self> {
        let mut git = Self {
            scratch,
            search_path: git_search_path()?,
            alternates: None,
        };
        let mut init = vec!["init", "--bare", "--template="];
        if pin.rev.len() == 64 {
            init.push("--object-format=sha256");
        }
        git.run(&init)?;
        if let Some(local) = &pin.local_repository {
            // Consult the local object database only. Do not start an
            // upload-pack process or read the source repository's config.
            let repository = local.canonicalize()?;
            let objects = if repository.join(".git/objects").is_dir() {
                repository.join(".git/objects")
            } else {
                repository.join("objects")
            };
            if !objects.is_dir() || objects.canonicalize()? != objects {
                return Err(io::Error::other(
                    "expected a local Git repository with an objects directory",
                ));
            }
            git.alternates = Some(env::join_paths([objects]).map_err(io::Error::other)?);
        } else {
            git.run(&[
                "fetch",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "--",
                &pin.git,
                &pin.rev,
            ])?;
        }
        if git.run(&["cat-file", "-t", &pin.rev])? != b"commit\n" {
            return Err(io::Error::other("rev must identify a commit"));
        }
        Ok(git)
    }

    fn files(&self, rev: &str) -> io::Result<BTreeMap<PathBuf, String>> {
        let listing = self.run(&["ls-tree", "--full-tree", "-r", "-z", rev])?;
        let mut files = BTreeMap::new();
        let invalid = || io::Error::other("invalid Git tree entry");
        for record in listing.split(|c| *c == 0).filter(|r| !r.is_empty()) {
            let text = std::str::from_utf8(record).map_err(|_| invalid())?;
            let (header, path) = text.split_once('\t').ok_or_else(invalid)?;
            let mut fields = header.split_ascii_whitespace();
            let mode = fields.next().ok_or_else(invalid)?;
            let kind = fields.next().ok_or_else(invalid)?;
            let id = fields.next().ok_or_else(invalid)?;
            if !matches!(mode, "100644" | "100755") || kind != "blob" {
                return Err(io::Error::other(
                    "Git packages may contain only regular files, no symlinks or submodules",
                ));
            }
            if id.len() != rev.len()
                || !id.bytes().all(|c| c.is_ascii_hexdigit())
                || !path.split('/').all(safe_component)
                || files.insert(PathBuf::from(path), id.to_owned()).is_some()
            {
                return Err(invalid());
            }
        }
        if !files.contains_key(Path::new(MANIFEST_FILE_NAME)) {
            return Err(io::Error::other("Git package must have a root syl.toml"));
        }
        Ok(files)
    }

    fn extract(&self, files: &BTreeMap<PathBuf, String>, root: &Path) -> io::Result<()> {
        let mut process = self
            .command()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let result = extract_blobs(
            files,
            root,
            process.stdin.take().expect("piped stdin"),
            BufReader::new(process.stdout.take().expect("piped stdout")),
        );
        let status = process.wait()?;
        result?;
        if !status.success() {
            return Err(io::Error::other("git cat-file failed"));
        }
        Ok(())
    }
}

fn safe_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains(['\\', ':', '?', '*', '"', '<', '>', '|'])
        || name.contains(char::is_control)
    {
        return false;
    }
    // Also exclude Git metadata aliases and Windows device files.
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap().trim_end();
    let device = matches!(stem.get(..3), Some("COM" | "LPT"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    !(matches!(upper.as_str(), ".GIT" | "GIT~1")
        || matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || device)
}

fn extract_blobs(
    files: &BTreeMap<PathBuf, String>,
    root: &Path,
    mut request: impl Write,
    mut response: impl BufRead,
) -> io::Result<()> {
    let invalid = || io::Error::other("incomplete Git blob");
    for (path, id) in files {
        writeln!(request, "{id}")?;
        request.flush()?;
        let mut header = String::new();
        response.read_line(&mut header)?;
        let size: u64 = header
            .trim_end()
            .strip_prefix(&format!("{id} blob "))
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        let destination = root.join(path);
        fs::create_dir_all(destination.parent().expect("validated relative path"))?;
        let mut output = File::create_new(destination)?;
        if io::copy(&mut response.by_ref().take(size), &mut output)? != size {
            return Err(invalid());
        }
        let mut newline = [0];
        response.read_exact(&mut newline)?;
        if newline[0] != b'\n' {
            return Err(invalid());
        }
    }
    Ok(())
}
