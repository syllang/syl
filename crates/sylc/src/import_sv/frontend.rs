//! Stage regular files under controlled names, then elaborate and link-check
//! in isolation. Never permit frontend object or dependency outputs in the project.
use super::{Result, abi::Abi, invalid, json, options::Request, xml};
use crate::{diagnostics::project_error, project_error_io};
use std::{fs, path::PathBuf, process::Command};
use syl_session::{AnalysisHost, ProjectConfig};

pub(super) struct Frontend {
    work: tempfile::TempDir,
    names: Vec<String>,
    sources: Vec<PathBuf>,
}

impl Frontend {
    pub fn new(sources: Vec<PathBuf>) -> Result<Self> {
        let work = tempfile::Builder::new()
            .prefix("syl-import-")
            .tempdir()
            .map_err(project_error_io)?;
        let mut names = Vec::new();
        for (i, source) in sources.iter().enumerate() {
            let name = format!("source_{i}.sv");
            fs::copy(source, work.path().join(&name)).map_err(project_error_io)?;
            names.push(name);
        }
        Ok(Self {
            work,
            names,
            sources,
        })
    }

    pub fn sources(&self) -> &[PathBuf] {
        &self.sources
    }

    pub fn staged(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.names.iter().map(|name| self.work.path().join(name))
    }

    fn command(&self, top: &str) -> Command {
        let mut command = Command::new("verilator");
        command
            .current_dir(self.work.path())
            .args([
                "--sv",
                "--no-std",
                "--top-module",
                top,
                "--prefix",
                "VImport",
                "--Mdir",
                "obj",
                "-Wno-LITENDIAN",
            ])
            .args(&self.names);
        command
    }

    fn check(&self, command: &mut Command) -> Result<()> {
        let output = command.output().map_err(|err| invalid(format!(
            "import-sv requires Verilator with --json-only or --xml-only support, failed to run 'verilator': {err}"
        )))?;
        if !output.status.success() {
            let mut message = String::from_utf8_lossy(&output.stderr).into_owned();
            for (name, path) in self.names.iter().zip(&self.sources) {
                message = message.replace(name, &path.to_string_lossy());
            }
            return Err(invalid(format!(
                "Verilator failed ({}): {}",
                output.status,
                message.trim()
            )));
        }
        Ok(())
    }

    // Verilator 5.032 accepts --json-only but omits *all* signed flags.
    // Check both forms in a private probe. A failed user elaboration is
    // never a reason to switch frontends or suppress its diagnostics.
    fn signed_json_available(&self) -> Result<bool> {
        fs::write(
            self.work.path().join("probe.sv"),
            "module SylImportProbe(input logic signed [2:0] x, input logic signed [1:0][2:0] lanes); endmodule\n",
        ).map_err(project_error_io)?;
        let output = Command::new("verilator")
            .current_dir(self.work.path())
            .args([
                "--json-only",
                "--sv",
                "--no-std",
                "--top-module",
                "SylImportProbe",
                "--Mdir",
                "probe",
                "probe.sv",
            ])
            .output()
            .map_err(|err| {
                invalid(format!(
                    "import-sv requires Verilator, failed to run 'verilator': {err}"
                ))
            })?;
        if !output.status.success() {
            return Ok(false);
        }
        let bytes = fs::read(self.work.path().join("probe/VSylImportProbe.tree.json"))
            .map_err(project_error_io)?;
        json::has_signed_types(&bytes)
    }

    pub fn elaborate(&self, request: &Request) -> Result<Abi> {
        let mut command = self.command(&request.module);
        let json = self.signed_json_available()?;
        // -G decimal values may be wider than a legal narrow override. Check
        // the actual elaborated constant for exact equality, then re-enable
        // width diagnostics for the generated, explicitly sized adapter.
        command.args([
            if json { "--json-only" } else { "--xml-only" },
            "-Wno-WIDTH",
        ]);
        for (name, value) in &request.params {
            let literal = if let Ok(n) = i32::try_from(*value) {
                format!("32'sh{n:x}")
            } else if let Ok(n) = i64::try_from(*value) {
                format!("64'sh{n:x}")
            } else {
                format!("64'h{value:x}")
            };
            command.arg(format!("-G{name}={literal}"));
        }
        self.check(&mut command)?;
        let obj = self.work.path().join("obj");
        if json {
            let meta = fs::read(obj.join("VImport.tree.meta.json")).map_err(project_error_io)?;
            let tree = fs::read(obj.join("VImport.tree.json")).map_err(project_error_io)?;
            json::decode(&tree, &meta, &self.names, request)
        } else {
            let tree = fs::read_to_string(obj.join("VImport.xml")).map_err(project_error_io)?;
            xml::decode(&tree, &self.names, request)
        }
    }

    pub fn validate(&self, abi: &Abi, declaration: &str, adapter: &str) -> Result<()> {
        let path = self.work.path().join(format!("{}.syl", abi.cell));
        fs::write(&path, declaration).map_err(project_error_io)?;
        let mut host = AnalysisHost::with_config(ProjectConfig::builder().no_std(true).build());
        let snapshot = host.load(&[path]).map_err(project_error)?;
        if let Some(error) = snapshot
            .diagnostics()
            .iter()
            .chain(&snapshot.semantic_diagnostics())
            .next()
        {
            return Err(invalid(format!(
                "invalid generated extern cell: {}",
                error.message
            )));
        }
        if !snapshot.hwir().is_some_and(|hwir| {
            hwir.modules()
                .iter()
                .any(|m| m.is_extern() && m.name() == abi.cell)
        }) {
            return Err(invalid(
                "generated declaration did not elaborate as the requested extern cell",
            ));
        }
        fs::write(self.work.path().join("adapter.sv"), adapter).map_err(project_error_io)?;
        self.check(self.command(&abi.cell).args(["--lint-only", "adapter.sv"]))
    }
}
