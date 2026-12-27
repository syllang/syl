use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::Duration,
};

/// Run the compiler outside its checkout so the standard library comes from
/// the installed layout or embedded archive, independent of the caller's env.
pub(crate) struct Compiler {
    path: PathBuf,
}

impl Compiler {
    pub(crate) fn new(root: &Path) -> Self {
        let source = Path::new(env!("CARGO_BIN_EXE_sylc"));
        let path = root.join(source.file_name().unwrap());
        if fs::hard_link(source, &path).is_err() {
            fs::copy(source, &path).unwrap();
        }
        Self { path }
    }

    pub(crate) fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(&self.path);
        command
            .current_dir(self.path.parent().unwrap())
            .env_remove("SYL_STD_ROOT")
            .args(args);

        // A parallel fork can inherit the copy's writer until exec. Only
        // retry this transient launch error, never a compiler exit status.
        let mut retries = 5;
        loop {
            match command.output() {
                Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && retries > 0 => {
                    retries -= 1;
                    thread::sleep(Duration::from_millis(10));
                }
                result => return result.unwrap(),
            }
        }
    }
}
