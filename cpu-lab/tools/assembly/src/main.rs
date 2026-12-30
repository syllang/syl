mod editor;
mod emit;
mod input;
mod p0;
mod plan;

use anyhow::{Context, Result, bail, ensure};
use input::Input;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap as Map,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn generator() -> String {
    digest(concat!(
        include_str!("main.rs"),
        include_str!("input.rs"),
        include_str!("plan.rs"),
        include_str!("emit.rs"),
        include_str!("editor.rs"),
        include_str!("p0.rs"),
        include_str!("../Cargo.lock")
    ))
}
fn hashes(texts: &Map<String, String>) -> Map<String, String> {
    texts.iter().map(|(k, v)| (k.clone(), digest(v))).collect()
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    let bytes = bytes.as_ref();
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, bytes)?;
    let mut perms = fs::metadata(&temp)?.permissions();
    perms.set_readonly(true);
    fs::set_permissions(&temp, perms)?;
    fs::rename(temp, path)?;
    Ok(())
}

fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("invalid {}", path.display()))
}

fn lock(i: &Input) -> Value {
    let mut packages = hashes(&i.texts);
    packages.retain(|key, _| key.ends_with(".pkg"));
    json!({"format":1,"generator":env!("CARGO_PKG_VERSION"),"packages":packages,"sources":hashes(&i.sources)})
}

fn run_sylc(out: &Path, args: &[&str], i: &Input, index: &Value) -> Result<()> {
    let mut sylc = PathBuf::from(env::var_os("SYLC").unwrap_or_else(|| "sylc".into()));
    if sylc.components().count() > 1 {
        sylc = sylc.canonicalize()?
    }
    let result = Command::new(sylc)
        .current_dir(out)
        .args(args)
        .args(["--package-root", "src", "src/top.syl"])
        .output()
        .context("running sylc")?;
    if !result.status.success() {
        let report = String::from_utf8_lossy(&result.stderr);
        eprintln!("{report}");
        for line in report.lines() {
            for (file, lines) in index.as_object().unwrap() {
                if let Some((_, tail)) = line.split_once(&format!("{file}:")) {
                    let row = tail.split(':').next().unwrap();
                    if let Some(names) = lines[row].as_array() {
                        for id in names {
                            let name = id.as_str().unwrap();
                            eprintln!("  {name} declared at {}", i.at(name));
                        }
                    }
                }
            }
            for file in i.sources.keys() {
                if line.contains(file) {
                    eprintln!("  original {}", i.lab.join(file).display());
                }
            }
        }
        bail!("sylc {} failed", args[0]);
    }
    Ok(())
}

fn generate(i: &Input, out: &Path, mode: &str) -> Result<()> {
    let version = generator();
    let key = digest(serde_json::to_vec(&(
        &version,
        &i.spec,
        i.sources.get("cores/ooo/base.syl"),
        i.sources.get("cores/inorder/prefix.syl"),
    ))?);
    let old = read_json(&out.join("build.json")).ok();
    if out.exists() && old.is_none() {
        ensure!(
            fs::read_dir(out)?.next().is_none() || out.join(".assembly").is_file(),
            "refusing to write into unmanaged output {}",
            out.display()
        );
    }
    if mode != "verify" {
        write(&out.join(".assembly"), "syl-assembly 1")?
    }
    let cached = old
        .as_ref()
        .filter(|b| b["signature"] == key)
        .and_then(|b| {
            let bytes = fs::read(out.join("plan.json")).ok()?;
            if b["files"]["plan.json"] != digest(&bytes) {
                return None;
            }
            serde_json::from_slice(&bytes).ok()
        });
    let plan = if let Some(cached) = cached {
        eprintln!("reused binding");
        cached
    } else {
        eprintln!("resolved binding");
        plan::derive(i)?
    };
    let (top, adapter) = emit::emit(i, &plan)?;
    let (name, unit) = plan.host.names();
    let binding = format!("src/bindings/{unit}.syl");
    let index = json!({"src/top.syl":top.origins,binding.clone():adapter.origins});
    let origins = json!({"definitions":i.defs,"references":i.refs,"lines":index});
    let mut files = i
        .sources
        .iter()
        .map(|(file, text)| (format!("src/{file}"), text.clone()))
        .collect::<Map<_, _>>();
    files.insert("src/top.syl".into(), top.text);
    files.insert(binding, adapter.text);
    files.insert("plan.json".into(), serde_json::to_string_pretty(&plan)?);
    files.insert(
        "origins.json".into(),
        serde_json::to_string_pretty(&origins)?,
    );
    let lock = lock(i);
    let mut record = json!({"format":1,"generator":version,"signature":key,"lock":lock,"inputs":hashes(&i.texts),"files":hashes(&files),"top":name});
    let verify = mode == "verify";
    let compile = mode != "generate";
    if verify {
        ensure!(old.is_some(), "missing build.json");
        for (path, content) in &files {
            ensure!(
                fs::read(out.join(path))? == content.as_bytes(),
                "stale {path}"
            );
        }
    } else {
        for (path, content) in &files {
            write(&out.join(path), content)?
        }
    }
    if compile {
        let compiler = PathBuf::from(env::var_os("SYLC").unwrap_or_else(|| "sylc".into()));
        let resolved = if compiler.components().count() > 1 {
            compiler
        } else {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|d| d.join(&compiler))
                .find(|p| p.is_file())
                .context("missing sylc in PATH")?
        };
        record["compiler"] = json!(digest(fs::read(resolved)?));
        let artifacts = ["instance.json", "design.sv", "rtl.json"];
        let reuse = old.as_ref().is_some_and(|o| {
            o["generator"] == version
                && o["compiler"] == record["compiler"]
                && artifacts
                    .iter()
                    .all(|a| fs::read(out.join(a)).is_ok_and(|b| o["files"][a] == digest(b)))
                && files
                    .keys()
                    .filter(|k| k.starts_with("src/"))
                    .all(|k| o["files"][k] == record["files"][k])
        });
        if !reuse {
            ensure!(!verify, "stale inputs, generator or compiler outputs");
            run_sylc(out, &["check", "--top", name], i, &index)?;
            for file in artifacts {
                if out.join(file).exists() {
                    fs::remove_file(out.join(file))?;
                }
            }
            run_sylc(
                out,
                &["instance", "--top", name, "--out", "instance.json"],
                i,
                &index,
            )?;
            run_sylc(
                out,
                &[
                    "emit",
                    "--instance",
                    "instance.json",
                    "--out",
                    "design.sv",
                    "--source-map",
                    "rtl.json",
                ],
                i,
                &index,
            )?;
        } else {
            eprintln!("reused RTL");
            run_sylc(out, &["check", "--instance", "instance.json"], i, &index)?;
        }
        for file in artifacts {
            if !reuse {
                let mut perms = fs::metadata(out.join(file))?.permissions();
                perms.set_readonly(true);
                fs::set_permissions(out.join(file), perms)?;
            }
            record["files"][file] = json!(digest(fs::read(out.join(file))?));
        }
    }
    if verify {
        ensure!(old.as_ref() == Some(&record), "stale build record");
    } else {
        write(&out.join("build.json"), serde_json::to_vec_pretty(&record)?)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    ensure!(args.len() >= 2, "syl-assembly COMMAND PROFILE [OUT]");
    let profile = Path::new(&args[1]);
    let i = Input::read(profile)?;
    let lockfile = profile.with_extension("lock");
    let arg = |n: usize| args.get(n).context("missing argument");
    let mode = args[0].as_str();
    match mode {
        "explain" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&editor::explain(&i, arg(2)?)?)?
            );
            Ok(())
        }
        "complete" => {
            let prefix = arg(2)?;
            let names = i
                .defs
                .iter()
                .filter(|(id, _)| id.starts_with(prefix) && !id.starts_with('@'))
                .collect::<Map<_, _>>();
            println!("{}", serde_json::to_string_pretty(&names)?);
            Ok(())
        }
        "definition" => {
            let result = editor::definition(&i, Path::new(arg(2)?), arg(3)?, arg(4)?)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
        "rename" => editor::rename(&i, profile, Path::new(arg(2)?), arg(3)?, arg(4)?),
        "lock" => {
            plan::derive(&i)?;
            write(&lockfile, serde_json::to_vec_pretty(&lock(&i))?)
        }
        "build" | "verify" | "generate" => {
            if mode != "generate" {
                let expected = read_json(&lockfile)
                    .with_context(|| format!("run lock on {}", profile.display()))?;
                if expected != lock(&i) {
                    plan::derive(&i)?;
                    bail!(
                        "changed dependency, check inputs before refreshing {}",
                        lockfile.display()
                    );
                }
            }
            generate(&i, Path::new(arg(2)?), mode)
        }
        _ => bail!("unknown command {mode}"),
    }
}
