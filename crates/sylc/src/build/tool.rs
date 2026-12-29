//! Run tools in a fresh working directory and publish artifacts through the shared output writer.
use super::Result;
use crate::{cli_error, project_error_io};
use std::{
    fs, io,
    path::{Component, Path},
    process::Command,
};

pub(super) struct Workspace(tempfile::TempDir);

impl Workspace {
    pub fn new<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("sylc-synth-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir().map_err(project_error_io)?;
        for (name, contents) in files {
            if Path::new(name)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(cli_error(
                    "E_TOOL",
                    format!("invalid tool input path {name:?}"),
                ));
            }
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(project_error_io)?;
            }
            let mut file = fs::File::create_new(path).map_err(project_error_io)?;
            io::Write::write_all(&mut file, contents.as_bytes()).map_err(project_error_io)?;
        }
        Ok(Self(dir))
    }

    pub fn read(&self, name: &'static str) -> Result<String> {
        let path = self.0.path().join(name);
        fs::read_to_string(path).map_err(|e| {
            cli_error(
                "E_TOOL",
                format!("missing or unreadable tool artifact {name}: {e}"),
            )
        })
    }

    pub fn run(&self, tool: &'static str, args: &[&str]) -> Result<String> {
        let output = Command::new(tool)
            .current_dir(self.0.path())
            .args(args)
            .output()
            .map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    cli_error("E_TOOL", format!("cannot find {tool} on PATH"))
                } else {
                    cli_error("E_TOOL", format!("cannot run {tool}: {e}"))
                }
            })?;
        let mut log = String::from_utf8_lossy(&output.stdout).into_owned();
        log.push_str(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() {
            // Preserve the end of the tool's diagnostic without flooding JSON stderr.
            let start = log.char_indices().rev().nth(4095).map_or(0, |(i, _)| i);
            let message: String = log[start..]
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect();
            return Err(cli_error(
                "E_TOOL",
                format!("{tool} failed ({}): {}", output.status, message.trim()),
            ));
        }
        Ok(log)
    }
}
