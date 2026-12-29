//! Binding paths are relative to the JSON file. The fingerprints detect stale
//! inputs and edits, and carry no assertion about the origin of third-party IP.
use super::{Result, abi::Abi, frontend::Frontend, invalid, options::syl_identifier};
use crate::{file_identity::FileIdentity, project_error_io};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    schema_version: u32,
    abi: Abi,
    sources: Vec<Artifact>,
    declaration: Artifact,
    adapter: Artifact,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    path: PathBuf,
    sha256: String,
}

/// Identity and verified bytes come from the same open file.
pub(crate) struct VerifiedFile {
    pub path: PathBuf,
    pub identity: FileIdentity,
    bytes: Vec<u8>,
}

pub(crate) struct Binding {
    pub cell: String,
    /// Compilation order, with the generated adapter last.
    pub sources: Vec<VerifiedFile>,
    pub declaration: PathBuf,
    manifest: PathBuf,
    declaration_text: String,
}

impl Binding {
    /// The exact source bytes whose fingerprints were checked on load.
    pub fn source_text(&self, index: usize) -> Result<&str> {
        let source = self
            .sources
            .get(index)
            .ok_or_else(|| invalid(format!("binding source index {index} is out of range")))?;
        std::str::from_utf8(&source.bytes)
            .map_err(|err| invalid(format!("SV binding source {index} is not UTF-8: {err}")))
    }

    pub fn declaration_text(&self) -> &str {
        &self.declaration_text
    }

    pub fn protected(&self) -> impl Iterator<Item = &Path> {
        self.sources
            .iter()
            .map(|source| source.path.as_path())
            .chain([self.declaration.as_path(), self.manifest.as_path()])
    }
}

fn fingerprint(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(project_error_io)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(project_error_io)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn register_source(
    seen: &mut HashMap<FileIdentity, PathBuf>,
    path: &Path,
    identity: FileIdentity,
) -> Result<()> {
    if !path.is_file() || !matches!(path.extension().and_then(|s| s.to_str()), Some("v" | "sv")) {
        return Err(invalid(format!(
            "expected a regular .sv or .v source file, got {}",
            path.display()
        )));
    }
    if let Some(previous) = seen.insert(identity, path.to_owned()) {
        return Err(invalid(format!(
            "duplicate SV source {} refers to the same file as {}",
            path.display(),
            previous.display()
        )));
    }
    Ok(())
}

pub(super) fn source_files(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    for source in inputs {
        let path = source.canonicalize().map_err(project_error_io)?;
        let identity = FileIdentity::at(&path).map_err(project_error_io)?;
        register_source(&mut seen, &path, identity)?;
        out.push(path);
    }
    if out.is_empty() {
        return Err(invalid("expected one or more SV sources"));
    }
    Ok(out)
}

fn relative(dir: &Path, source: &Path) -> Result<PathBuf> {
    // Both paths have already been canonicalized. Never guess a relative path
    // between volumes or serialize lossy file names.
    for (up, parent) in dir.ancestors().enumerate() {
        if let Ok(suffix) = source.strip_prefix(parent)
            && parent.has_root()
            && suffix.to_str().is_some()
        {
            let mut path = PathBuf::new();
            for _ in 0..up {
                path.push("..");
            }
            return Ok(path.join(suffix));
        }
    }
    Err(invalid(format!(
        "cannot represent {} as a relative UTF-8 binding path",
        source.display()
    )))
}

impl Artifact {
    fn output(cell: &str, extension: &str, content: &str) -> Self {
        Self {
            path: format!("{cell}.{extension}").into(),
            sha256: format!("{:x}", Sha256::digest(content)),
        }
    }

    fn check_output(&self, dir: &Path, abi: &Abi) -> Result<VerifiedFile> {
        let file = self.check(dir)?;
        if !file
            .bytes
            .starts_with(super::render::header(abi).as_bytes())
        {
            return Err(invalid(format!(
                "binding ABI does not match {}",
                file.path.display()
            )));
        }
        Ok(file)
    }

    fn check(&self, dir: &Path) -> Result<VerifiedFile> {
        if self.path.is_absolute() || self.path.has_root() {
            return Err(invalid("binding paths must be relative to the manifest"));
        }
        let path = dir.join(&self.path);
        let stale = || {
            invalid(format!(
                "stale binding, missing or modified file {}",
                path.display()
            ))
        };
        if !path.is_file() {
            return Err(stale());
        }
        let canonical = path.canonicalize().map_err(project_error_io)?;
        let mut file = fs::File::open(&canonical).map_err(project_error_io)?;
        let identity = FileIdentity::opened(&canonical, &file).map_err(project_error_io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(project_error_io)?;
        if format!("{:x}", Sha256::digest(&bytes)) != self.sha256 {
            return Err(stale());
        }
        Ok(VerifiedFile {
            path: canonical,
            identity,
            bytes,
        })
    }
}

impl Manifest {
    pub fn generate(
        dir: &Path,
        abi: Abi,
        frontend: &Frontend,
        declaration: &str,
        adapter: &str,
    ) -> Result<Self> {
        let mut sources = Vec::new();
        for (source, copy) in frontend.sources().iter().zip(frontend.staged()) {
            let sha256 = fingerprint(&copy)?;
            if fingerprint(source)? != sha256 {
                return Err(invalid(format!(
                    "SV source changed during import: {}",
                    source.display()
                )));
            }
            sources.push(Artifact {
                path: relative(dir, source)?,
                sha256,
            });
        }
        Ok(Self {
            schema_version: 1,
            declaration: Artifact::output(&abi.cell, "syl", declaration),
            adapter: Artifact::output(&abi.cell, "sv", adapter),
            sources,
            abi,
        })
    }

    pub fn json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map(|mut json| {
                json.push('\n');
                json
            })
            .map_err(|err| invalid(format!("cannot encode SV binding: {err}")))
    }

    fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Err(invalid(format!(
                "expected a binding manifest at {}",
                path.display()
            )));
        }
        let bytes = fs::read(path).map_err(project_error_io)?;
        let manifest: Self = serde_json::from_slice(&bytes)
            .map_err(|err| invalid(format!("invalid binding {}: {err}", path.display())))?;
        let cell = &manifest.abi.cell;
        syl_identifier(cell)?;
        if manifest.schema_version != 1
            || manifest.declaration.path != Path::new(&format!("{cell}.syl"))
            || manifest.adapter.path != Path::new(&format!("{cell}.sv"))
        {
            return Err(invalid(format!(
                "unsupported SV binding or artifact names in {}",
                path.display()
            )));
        }
        Ok(manifest)
    }

    /// A previous import may be refreshed after its RTL or options change.
    /// Hand-written files and local edits are never silently replaced.
    pub fn check_existing(&self, dir: &Path, path: &Path) -> Result<()> {
        for output in [
            path.to_owned(),
            dir.join(&self.declaration.path),
            dir.join(&self.adapter.path),
        ] {
            if output.is_symlink() {
                return Err(invalid(format!(
                    "refusing to overwrite symlink {}",
                    output.display()
                )));
            }
        }
        // Missing artifacts can be rebuilt. If the manifest itself was
        // removed, surviving files must exactly match the new generation.
        let previous = path
            .try_exists()
            .map_err(project_error_io)?
            .then(|| Self::load(path))
            .transpose()?;
        let known = previous.as_ref().unwrap_or(self);
        if known.abi.cell != self.abi.cell {
            return Err(invalid(format!(
                "refusing to overwrite a different binding at {}",
                path.display()
            )));
        }
        for artifact in [&known.declaration, &known.adapter] {
            if dir
                .join(&artifact.path)
                .try_exists()
                .map_err(project_error_io)?
            {
                artifact.check_output(dir, &known.abi)?;
            }
        }
        Ok(())
    }
}

/// Resolve an existing binding without running a compiler or executing code.
pub(crate) fn read_binding(path: &Path) -> Result<Binding> {
    let path = path.canonicalize().map_err(|err| {
        invalid(format!(
            "cannot resolve SV binding {}: {err}",
            path.display()
        ))
    })?;
    let manifest = Manifest::load(&path)?;
    if manifest.sources.is_empty() {
        return Err(invalid("binding has no SV implementation sources"));
    }
    let dir = path
        .parent()
        .ok_or_else(|| invalid("expected a binding file"))?;
    let mut records = manifest
        .sources
        .iter()
        .map(|source| source.check(dir))
        .collect::<Result<Vec<_>>>()?;
    records.push(manifest.adapter.check_output(dir, &manifest.abi)?);
    let mut seen = HashMap::new();
    for file in &records {
        register_source(&mut seen, &file.path, file.identity.clone())?;
    }
    let declaration = manifest.declaration.check_output(dir, &manifest.abi)?;
    Ok(Binding {
        sources: records,
        declaration: declaration.path,
        declaration_text: String::from_utf8(declaration.bytes)
            .map_err(|err| invalid(format!("binding declaration is not UTF-8: {err}")))?,
        cell: manifest.abi.cell,
        manifest: path,
    })
}

#[cfg(test)]
#[path = "binding_test.rs"]
mod tests;
