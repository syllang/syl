//! Local repositories only. No test needs an external network or user Git config.
use super::*;

const SOURCE: &str = "source IP";
const CORE: &str = "cell Forward(a: in Bit) -> y: Bit { y := a }\n";
const BINARY: &[u8] = &[0xfe, 0, 1, 2, 0xff, 0x0d, 0x0a];

fn git(p: &TestProject, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .current_dir(p.0.join(SOURCE))
        .env_clear()
        .env("HOME", &p.0)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("USERPROFILE", &p.0)
        .env("XDG_CONFIG_HOME", &p.0);
    for key in ["PATH", "SystemRoot", "PATHEXT"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let output = command
        .args([
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.hooksPath=disabled",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    success(&output);
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn commit(p: &TestProject) -> String {
    git(p, &["commit", "-q", "-m", "fixture"]);
    git(p, &["rev-parse", "HEAD"])
}

fn pin(p: &TestProject, rev: &str) {
    p.write(
        "app/syl.toml",
        &format!("schema_version=1\n[dependencies]\nq={{git='file:../source IP', rev='{rev}', package='queue', version='1.2.3'}}\n"),
    );
}

fn fixture() -> (TestProject, String) {
    let p = TestProject::new();
    p.write("source IP/syl.toml",
        "schema_version=1\n[project]\nname='queue'\nversion='1.2.3'\nexports=['core']\n[ip]\nfiles=['chip.sv','binary.bin']\n");
    p.write("source IP/core.syl", CORE);
    p.write("source IP/chip.sv", "module Chip; endmodule\n");
    p.write(
        "source IP/.gitattributes",
        "*.syl filter=trap export-ignore\n",
    );
    fs::write(p.0.join("source IP/binary.bin"), BINARY).unwrap();
    git(&p, &["init", "-q", "--template=", "."]);
    git(&p, &["add", "."]);
    let rev = commit(&p);
    pin(&p, &rev);
    p.write("app/top.syl", "use q.core.Forward\ncell Top(a: in Bit) -> y: Bit {\n    let x = place Forward(a: a)\n    y := x\n}\n");
    (p, rev)
}

fn offline(p: &TestProject, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(p.0.join("app"))
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

fn error(p: &TestProject, args: &[&str], expected: &str) {
    let mut command = args.to_vec();
    command.extend(["--diagnostics-format", "json"]);
    let out = p.run("app", &command);
    failure(&out);
    assert_eq!(report(&out)["diagnostics"][0]["code"], expected, "{out:?}");
}

fn update(p: &TestProject, rev: &str) -> (PathBuf, Vec<u8>) {
    // Inheriting the invoking shell's Git environment would break resolution
    // or cause Git to write trace files outside the isolated repository.
    let trace = p.0.join("user-trace.json");
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(p.0.join("app"))
        .env("GIT_CONFIG_COUNT", "invalid")
        .env("GIT_TRACE2_EVENT", &trace)
        .args(["deps", "update", "--json"])
        .output()
        .unwrap();
    success(&output);
    assert!(!trace.exists());
    let graph: Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = &graph["packages"][0];
    assert_eq!(package["rev"], rev);
    assert_eq!(package["git"], "file:../source IP");
    let relative = package["path"].as_str().unwrap();
    assert!(relative.starts_with(".syl/deps/"));
    (p.0.join("app").join(relative), output.stdout)
}

#[cfg(unix)]
#[test]
fn git_search_resolves_relative_tool_directories_before_changing_directory() {
    let (p, _) = fixture();
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|file| file.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let tools = p.0.join("tools 路径");
    fs::create_dir(&tools).unwrap();
    std::os::unix::fs::symlink(&git, tools.join("git")).unwrap();
    // An empty PATH must not pick up a command from the project itself.
    std::os::unix::fs::symlink(&git, p.0.join("app/git")).unwrap();
    failure(&offline(&p, &["deps", "update"]));
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(p.0.join("app"))
        .env("PATH", "../tools 路径")
        .args(["deps", "update"])
        .output()
        .unwrap();
    success(&output);
    success(&offline(&p, &["check"]));
}

#[cfg(target_os = "linux")]
#[test]
fn git_https_verifies_caller_ca_and_refetches_locked_commits_on_loopback() {
    for (tool, argument) in [("python3", "--version"), ("openssl", "version")] {
        if let Err(error) = Command::new(tool).arg(argument).output() {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
            eprintln!("skipping loopback HTTPS because {tool} is missing");
            return;
        }
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cli_test/deps_https_test.py");
    let output = Command::new("python3")
        .arg("-I")
        .arg(script)
        .arg(env!("CARGO_BIN_EXE_sylc"))
        .output()
        .unwrap();
    success(&output);
}

#[test]
fn git_pins_use_commit_blobs_support_locked_fetch_and_stay_offline() {
    let (p, rev) = fixture();
    let lock = p.0.join("app/syl.lock");
    for args in [
        &["check"][..],
        &["deps", "check"],
        &["deps", "update", "--offline"],
    ] {
        error(&p, args, "E_DEPENDENCY_FETCH");
    }
    error(&p, &["deps", "fetch"], "E_DEPENDENCY_LOCK");
    assert!(!lock.exists());
    assert!(!p.0.join("app/.syl").exists());
    // No checkout filters and no working-tree substitution.
    p.write("source IP/core.syl", "uncommitted invalid Syl\n");
    git(&p, &["config", "filter.trap.required", "true"]);
    git(&p, &["config", "filter.trap.smudge", "false"]);
    p.write("source IP/.gitattributes", "*.syl filter=trap\n");
    let (snapshot, report) = update(&p, &rev);
    assert_eq!(fs::read_to_string(snapshot.join("core.syl")).unwrap(), CORE);
    assert_eq!(fs::read(snapshot.join("binary.bin")).unwrap(), BINARY);
    assert!(!snapshot.join(".git").exists());
    let bytes = fs::read(&lock).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(p.0.to_str().unwrap()));

    fs::rename(p.0.join(SOURCE), p.0.join("unavailable")).unwrap();
    for command in ["check", "fetch", "update"] {
        let result = offline(&p, &["deps", command, "--offline", "--json"]);
        success(&result);
        assert_eq!(result.stdout, report);
        assert_eq!(fs::read(&lock).unwrap(), bytes);
    }
    success(&offline(&p, &["check"]));
    success(&offline(&p, &["emit"]));
    fs::rename(&snapshot, p.0.join("app/.syl/deps/backup")).unwrap();
    error(&p, &["deps", "fetch", "--offline"], "E_DEPENDENCY_FETCH");
    error(&p, &["check"], "E_DEPENDENCY_FETCH");
    fs::rename(p.0.join("unavailable"), p.0.join(SOURCE)).unwrap();
    let fetch = p.run("app", &["deps", "fetch", "--json"]);
    success(&fetch);
    assert_eq!(fetch.stdout, report);
    assert_eq!(fs::read(&lock).unwrap(), bytes);
    assert_eq!(fs::read(snapshot.join("binary.bin")).unwrap(), BINARY);
    success(&p.run("app", &["check"]));
}

#[test]
fn git_cache_is_immutable_across_updates_and_never_overwrites_existing_data() {
    let (p, rev) = fixture();
    let (snapshot, _) = update(&p, &rev);
    let lock = p.0.join("app/syl.lock");
    let bytes = fs::read(&lock).unwrap();
    let core = snapshot.join("core.syl");
    fs::write(&core, "edited in cache\n").unwrap();
    for args in [
        &["check"][..],
        &["deps", "check"],
        &["deps", "fetch"],
        &["deps", "update"],
    ] {
        error(&p, args, "E_DEPENDENCY_LOCK");
        assert_eq!(fs::read_to_string(&core).unwrap(), "edited in cache\n");
        assert_eq!(fs::read(&lock).unwrap(), bytes);
    }
    // A pre-existing directory without a lock needs independent verification.
    fs::rename(&lock, p.0.join("old.lock")).unwrap();
    error(&p, &["deps", "update"], "E_DEPENDENCY_FETCH");
    assert!(!lock.exists());
    assert_eq!(fs::read_to_string(&core).unwrap(), "edited in cache\n");
    fs::write(&core, CORE).unwrap();
    success(&p.run("app", &["deps", "update"]));
    assert_eq!(fs::read(&lock).unwrap(), bytes);
}

#[test]
fn new_revisions_need_update_and_old_revisions_stay_out_of_format_and_build() {
    let (p, rev) = fixture();
    let (old, _) = update(&p, &rev);
    let old_lock = fs::read(p.0.join("app/syl.lock")).unwrap();
    let changed = CORE.replace("y := a", "y := not a");
    p.write("source IP/core.syl", &changed);
    git(&p, &["add", "core.syl"]);
    let next = commit(&p);
    pin(&p, &next);
    error(&p, &["deps", "fetch"], "E_DEPENDENCY_LOCK");
    error(&p, &["deps", "update", "--offline"], "E_DEPENDENCY_FETCH");
    assert_eq!(fs::read(p.0.join("app/syl.lock")).unwrap(), old_lock);
    let (new, _) = update(&p, &next);
    assert_ne!(new, old);
    assert_eq!(fs::read_to_string(new.join("core.syl")).unwrap(), changed);
    let unused = "cell    Old(  ) {}";
    fs::write(old.join("core.syl"), unused).unwrap();
    success(&p.run("app", &["check"]));
    success(&p.run("app", &["fmt"]));
    assert_eq!(fs::read_to_string(old.join("core.syl")).unwrap(), unused);
    assert_eq!(fs::read_to_string(new.join("core.syl")).unwrap(), changed);
}

#[test]
fn git_rejects_non_commits_symlinks_and_submodules_without_installing() {
    for mode in ["100644", "120000", "160000"] {
        let (p, rev) = fixture();
        let blob = git(&p, &["rev-parse", "HEAD:core.syl"]);
        let id = if mode == "100644" {
            blob
        } else {
            let object = if mode == "120000" { blob } else { rev };
            git(
                &p,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("{mode},{object},other"),
                ],
            );
            commit(&p)
        };
        pin(&p, &id);
        error(&p, &["deps", "update"], "E_DEPENDENCY_FETCH");
        assert!(!p.0.join("app/syl.lock").exists());
        assert_eq!(fs::read_dir(p.0.join("app/.syl/deps")).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn git_never_installs_through_cache_symlinks() {
    let (p, _) = fixture();
    let other = p.0.join("other");
    fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, p.0.join("app/.syl")).unwrap();
    error(&p, &["deps", "update"], "E_DEPENDENCY_FETCH");
    assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    assert!(!p.0.join("app/syl.lock").exists());
}

#[test]
fn shared_transitive_git_pins_are_relative_to_each_manifest_and_conflict_explicitly() {
    let (p, rev) = fixture();
    let child = |name: &str, pin: &str| {
        p.write(
            &format!("app/vendor/{name}/syl.toml"),
            &format!(
                "schema_version=1\n[project]\nname='{name}'\nversion='1.0.0'\n[dependencies]\nshared={{git='file:../../../source IP', rev='{pin}', package='queue'}}\n"
            ),
        );
    };
    for (name, cell) in [("alpha", "First"), ("beta", "Second")] {
        child(name, &rev);
        p.write(
            &format!("app/vendor/{name}/pipe.syl"),
            &format!(
                "use shared.core.Forward\ncell {cell}(i: in Bit) -> y: Bit {{\n let result = place Forward(a: i)\n y := result\n}}\n"
            ),
        );
    }
    p.write("app/syl.toml",
        "schema_version=1\n[dependencies]\nalpha={path='vendor/alpha'}\nbeta={path='vendor/beta'}\n");
    p.write("app/top.syl",
        "use alpha.pipe.First\nuse beta.pipe.Second\ncell Top(i: in Bit) -> y: Bit {\n let one = place First(i: i)\n let two = place Second(i: one)\n y := two\n}\n");
    let result = p.run("app", &["deps", "update", "--json"]);
    success(&result);
    let graph: Value = serde_json::from_slice(&result.stdout).unwrap();
    let packages = graph["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 3);
    assert_eq!(packages[2]["git"], "file:../source IP");
    for package in &packages[..2] {
        assert_eq!(package["dependencies"]["shared"], "queue");
    }
    let cache = p.0.join("app/.syl/deps");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    let lock = p.0.join("app/syl.lock");
    let original = fs::read(&lock).unwrap();
    let check = offline(&p, &["deps", "check", "--json"]);
    success(&check);
    assert_eq!(check.stdout, result.stdout);
    success(&offline(&p, &["check"]));
    success(&offline(&p, &["emit"]));
    p.write("app/top.syl", "use queue.core.Forward\n");
    error(&p, &["check"], "E_IMPORT_VISIBILITY");
    p.write("source IP/core.syl", &CORE.replace("y := a", "y := not a"));
    git(&p, &["add", "core.syl"]);
    let next = commit(&p);
    child("beta", &next);
    let conflict = p.run("app", &["deps", "update", "--diagnostics-format", "json"]);
    failure(&conflict);
    let diagnostic = &report(&conflict)["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_DEPENDENCY_CONFLICT");
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains(&rev) && message.contains(&next),
        "{message}"
    );
    assert_eq!(fs::read(&lock).unwrap(), original);
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
}
