use crate::{
    Error, Result, Session, Simulator,
    formal::{Formal, Replay, ReplayReport},
};
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone)]
pub(crate) enum Selection {
    Top(String),
    Instance(PathBuf),
}

/// A Syl source and concrete target, shared by simulation and formal runs.
///
/// Paths passed to `sylc` are resolved in [`Design::cwd`] when one is set.
/// Choose an absolute compiler path when changing the working directory.
#[derive(Debug, Clone)]
pub struct Design {
    executable: OsString,
    cwd: Option<PathBuf>,
    pub(crate) selection: Selection,
    args: Vec<OsString>,
    pub(crate) parameters: Vec<(String, String)>,
}

impl Design {
    fn base(selection: Selection) -> Self {
        Self {
            executable: env::var_os("SYLC").unwrap_or_else(|| "sylc".into()),
            cwd: None,
            selection,
            args: Vec::new(),
            parameters: Vec::new(),
        }
    }

    /// Select a source file or directory and a top-level cell.
    pub fn new(source: impl AsRef<Path>, top: impl Into<String>) -> Self {
        let mut design = Self::base(Selection::Top(top.into()));
        design.args.push(source.as_ref().as_os_str().to_owned());
        design
    }

    /// Select a source file or directory and a saved concrete instance.
    pub fn from_instance(source: impl AsRef<Path>, instance: impl AsRef<Path>) -> Self {
        let mut design = Self::base(Selection::Instance(instance.as_ref().to_owned()));
        design.args.push(source.as_ref().as_os_str().to_owned());
        design
    }

    /// Select a project by manifest without passing a positional source file.
    pub fn project(manifest: impl AsRef<Path>, top: impl Into<String>) -> Self {
        Self::base(Selection::Top(top.into())).manifest(manifest)
    }

    /// Verify a saved instance against a project manifest.
    pub fn project_instance(manifest: impl AsRef<Path>, instance: impl AsRef<Path>) -> Self {
        Self::base(Selection::Instance(instance.as_ref().to_owned())).manifest(manifest)
    }

    fn option(mut self, name: &str, value: impl AsRef<OsStr>) -> Self {
        self.args.push(name.into());
        self.args.push(value.as_ref().to_owned());
        self
    }

    /// Set the compiler executable. Defaults to `$SYLC` or `sylc` on PATH.
    pub fn sylc(mut self, binary: impl AsRef<OsStr>) -> Self {
        self.executable = binary.as_ref().to_owned();
        self
    }

    /// Set the working directory of child processes, including relative
    /// formal outputs and witness paths. Session recordings are resolved
    /// in the calling Rust process independently of this setting.
    pub fn cwd(mut self, dir: impl AsRef<Path>) -> Self {
        self.cwd = Some(dir.as_ref().to_owned());
        self
    }

    /// Bind a top parameter, e.g. `.param("WIDTH", 16)`.
    /// A saved instance cannot be overridden.
    pub fn param(mut self, name: &str, value: impl std::fmt::Display) -> Self {
        self.parameters.push((name.into(), value.to_string()));
        self
    }

    /// Select a project manifest.
    pub fn manifest(self, path: impl AsRef<Path>) -> Self {
        self.option("--manifest", path.as_ref())
    }

    /// Add an explicit standard library search directory.
    pub fn std_root(self, path: impl AsRef<Path>) -> Self {
        self.option("--std-root", path.as_ref())
    }

    /// Disable implicit standard library discovery.
    pub fn no_std(mut self) -> Self {
        self.args.push("--no-std".into());
        self
    }

    /// Add an explicit package search directory.
    pub fn package_root(self, path: impl AsRef<Path>) -> Self {
        self.option("--package-root", path.as_ref())
    }

    /// Override a declared memory image, respecting any project digest pin.
    pub fn resource(self, declared: &str, path: impl AsRef<Path>) -> Self {
        let mut arg = OsString::from(format!("{declared}="));
        arg.push(path.as_ref());
        self.option("--resource", arg)
    }

    pub(crate) fn command(&self, name: &str) -> Result<Command> {
        let mut cmd = Command::new(&self.executable);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        cmd.arg(name).args(&self.args);
        match &self.selection {
            Selection::Top(top) => {
                cmd.arg("--top").arg(top);
                for (name, value) in &self.parameters {
                    cmd.arg("--param").arg(format!("{name}={value}"));
                }
            }
            Selection::Instance(path) => {
                if !self.parameters.is_empty() {
                    return Err(Error::Invalid("cannot override a saved instance".into()));
                }
                cmd.arg("--instance").arg(path);
            }
        }
        Ok(cmd)
    }

    pub(crate) fn absolute(&self, path: impl AsRef<Path>) -> Result<PathBuf> {
        let cwd = self.cwd.as_deref().unwrap_or(Path::new("."));
        Ok(env::current_dir()?.join(cwd).join(path))
    }

    /// Start a new interactive session. The design is not reset on creation.
    pub fn sim(&self) -> Result<Session> {
        self.simulator().open()
    }

    /// Configure an interactive simulation before starting it.
    pub fn simulator(&self) -> Simulator<'_> {
        Simulator::new(self)
    }

    /// Configure a fresh solver run.
    pub fn formal(&self) -> Formal<'_> {
        Formal::new(self)
    }

    /// Reproduce a formal counterexample with the native simulator.
    pub fn replay(&self, witness: impl AsRef<Path>) -> Result<ReplayReport> {
        self.witness(witness).run()
    }

    /// Prepare a standalone witness replay, optionally exporting a VCD or stimulus.
    pub fn witness(&self, witness: impl AsRef<Path>) -> Replay<'_> {
        Replay::new(self, witness.as_ref())
    }
}
