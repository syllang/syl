//! Editor clients use the same parser, endpoint resolution and generated index as builds.
use crate::{
    generate, hashes,
    input::{Input, ident},
    lock, plan, read_json, write,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

pub fn explain(i: &Input, key: &str) -> Result<Value> {
    let p = plan::derive(i)?;
    let bindings=p.slots.iter().filter(|(slot,b)|slot.as_str()==key ||
        b.install==key || b.implementation==key || b.op==key).map(|(slot,b)|
        json!({"slot":slot,"binding":b,"operation":i.at(&b.op),"installation":i.at(&b.install),"implementation":i.at(&b.implementation)})).collect::<Vec<_>>();
    ensure!(!bindings.is_empty(), "no binding for {key}");
    Ok(json!({"bindings":bindings,"services":p.services}))
}

pub fn definition(i: &Input, out: &Path, file: &str, row: &str) -> Result<Value> {
    let path = out.join("origins.json");
    let record = read_json(&out.join("build.json"))?;
    let map = read_json(&path)?;
    ensure!(
        record["generator"] == crate::generator()
            && record["inputs"] == json!(hashes(&i.texts))
            && record["lock"] == lock(i)
            && record["files"]["origins.json"] == crate::digest(fs::read(path)?),
        "stale source map"
    );
    let keys = map["lines"][file][row]
        .as_array()
        .context("unknown generated location")?;
    ensure!(
        record["files"][file] == crate::digest(fs::read(out.join(file))?),
        "stale generated file"
    );
    let mut defs = BTreeMap::new();
    for key in keys {
        let name = key.as_str().context("invalid key")?;
        defs.insert(name, i.defs.get(name).context("missing source")?);
    }
    Ok(json!(defs))
}

pub fn rename(i: &Input, profile: &Path, out: &Path, old: &str, new: &str) -> Result<()> {
    let def = i.defs.get(old).context("unknown symbol")?;
    let split = |s: &str| s.split_once('.').map(|(p, _)| p.to_string());
    ensure!(
        split(old) == split(new)
            && new.split('.').all(ident)
            && !i.defs.contains_key(new)
            && !old.starts_with('@')
            && !old.ends_with(".syl"),
        "invalid, conflicting or cross-package rename"
    );
    // The profile is the transaction boundary. Refuse a package edit
    // which would leave any sibling root with a broken name or lock.
    if let Some(package) = def.file.strip_suffix(".pkg") {
        for entry in fs::read_dir(&i.base)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "profile")
                && path.canonicalize()? != profile.canonicalize()?
            {
                let sibling = fs::read_to_string(&path)?;
                for line in sibling.lines() {
                    let mut tokens = line.split('#').next().unwrap().split_whitespace();
                    ensure!(
                        tokens.next() != Some("use") || tokens.next() != Some(package),
                        "shared package {package} is also used by {}, rename refused before editing",
                        path.display()
                    );
                }
            }
        }
    }
    let lockfile = profile.with_extension("lock");
    ensure!(
        read_json(&lockfile)? == lock(i),
        "unlocked input, review package changes first"
    );
    let mut edits = BTreeMap::<String, Vec<_>>::new();
    for span in std::iter::once(def).chain(i.refs.get(old).into_iter().flatten()) {
        let text = &i.texts[&span.file];
        let start = text
            .split_inclusive('\n')
            .take(span.line - 1)
            .map(str::len)
            .sum::<usize>()
            + span.column
            - 1;
        edits
            .entry(span.file.clone())
            .or_default()
            .push(start..start + span.bytes);
    }
    let mut staged = Vec::new();
    for (file, mut ranges) in edits {
        let mut text = i.texts[&file].clone();
        ranges.sort_by_key(|r| r.start);
        for range in ranges.into_iter().rev() {
            ensure!(&text[range.clone()] == old, "stale span {file}");
            text.replace_range(range, new);
        }
        let path = i.base.join(&file);
        ensure!(
            !fs::metadata(&path)?.permissions().readonly()
                && fs::read_to_string(&path)? == i.texts[&file],
            "read-only or stale source {file}"
        );
        staged.push((path, text, &i.texts[&file]));
    }
    let mut written = 0;
    let result = (|| -> Result<()> {
        for (path, text, _) in &staged {
            fs::write(path, text)?;
            written += 1;
        }
        let fresh = Input::read(profile)?;
        generate(&fresh, out, "build")?;
        write(&lockfile, serde_json::to_vec_pretty(&lock(&fresh))?)
    })();
    if result.is_err() {
        for (path, _, text) in &staged[..written] {
            fs::write(path, text)?;
        }
    }
    result
}
