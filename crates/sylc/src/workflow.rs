use crate::{cli_error, output::write_outputs, project::ResolvedProject, project_error_io};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use syl_session::ProjectManifest;
use syl_span::Diagnostic;

const STARTER: &str = r#"cell Counter(clk: in Clock, rst: in Reset) -> count: UInt<8> {
    reg value: UInt<8> reset(rst, 0)
    next value := value + 1
    count := value
}

cell TestCounter(clk: in Clock, rst: in Reset) {
    let count = place Counter(clk: clk, rst: rst)
    reg expected: UInt<8> reset(rst, 0)
    next expected := expected + 1
    assert(count eq expected, "unexpected count {count}")
}
"#;

pub(super) fn init(path: &Path) -> Result<(), Box<Diagnostic>> {
    let files = [
        (
            "syl.toml",
            "[project]\nname = \"counter\"\n\n[paths]\nworkspace_roots = [\"src\"]\n",
        ),
        (
            ".gitignore",
            "/build/\n/.syl/deps/\n**/target/syl-formal/\n*.vcd\n",
        ),
        ("src/top.syl", STARTER),
    ];
    for (name, _) in files {
        let file = path.join(name);
        if file.try_exists().map_err(project_error_io)? || file.is_symlink() {
            return Err(cli_error(
                "E_INIT",
                format!("{} already exists", file.display()),
            ));
        }
    }
    fs::create_dir_all(path.join("src")).map_err(project_error_io)?;
    for (name, contents) in files {
        fs::File::create_new(path.join(name))
            .and_then(|mut file| file.write_all(contents.as_bytes()))
            .map_err(project_error_io)?;
    }
    Ok(())
}

fn collect(
    path: &Path,
    files: &mut BTreeSet<PathBuf>,
    excluded: &[PathBuf],
) -> std::io::Result<()> {
    if path.ends_with(".syl/deps") {
        return Ok(());
    }
    if !excluded.is_empty() {
        let canonical = path.canonicalize()?;
        if excluded.iter().any(|root| canonical.starts_with(root)) {
            return Ok(());
        }
    }
    if path.metadata()?.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !entry.file_type()?.is_symlink() {
                collect(&entry.path(), files, excluded)?;
            }
        }
    } else if path.extension().is_some_and(|s| s == "syl") {
        files.insert(path.canonicalize()?);
    }
    Ok(())
}

pub(super) fn format(project: &ResolvedProject, check: bool) -> Result<(), Box<Diagnostic>> {
    let mut files = BTreeSet::new();
    let excluded = project
        .manifest
        .as_ref()
        .map_or(&[][..], ProjectManifest::dependency_roots);
    for input in project.require_inputs()? {
        collect(input, &mut files, excluded).map_err(project_error_io)?;
    }
    let mut dirty = Vec::new();
    let mut writes = Vec::new();
    for path in files {
        let source = fs::read_to_string(&path).map_err(project_error_io)?;
        let formatted = syl_syntax::format_source(&source);
        if formatted != source {
            if check {
                dirty.push(path.display().to_string());
            } else {
                writes.push((path, formatted));
            }
        }
    }
    if !dirty.is_empty() {
        return Err(cli_error(
            "E_FMT",
            format!("formatting required in {}", dirty.join(", ")),
        ));
    }
    if !writes.is_empty() {
        write_outputs(
            writes
                .iter()
                .map(|(p, text)| (p.clone(), text.as_str()))
                .collect(),
            project.metadata_inputs(),
        )?;
    }
    Ok(())
}
