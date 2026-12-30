//! Keep the legacy `sylc [OUTPUT] FILES...` form compatible with subcommands.
//! Only this module reconciles arguments on both sides of a command name.

use crate::cli::{CliInvocation, OutputArgs, RunMode, SylcApp, SylcCommand};
use crate::formal::args as formal;
use clap::{Command, CommandFactory, FromArgMatches, Parser};
use std::ffi::OsString;

#[derive(Debug)]
pub(crate) struct ParseFailure {
    pub(crate) error: clap::Error,
    pub(crate) machine: bool,
}

impl OutputArgs {
    fn merge(self, other: Self) -> Result<Self, String> {
        fn unique<T>(a: Option<T>, b: Option<T>, flag: &str) -> Result<Option<T>, String> {
            if a.is_some() && b.is_some() {
                return Err(format!("{flag} was specified more than once"));
            }
            Ok(a.or(b))
        }
        Ok(Self {
            top: unique(self.top, other.top, "--top")?,
            params: self.params.into_iter().chain(other.params).collect(),
            out_path: unique(self.out_path, other.out_path, "--out")?,
            out_dir: unique(self.out_dir, other.out_dir, "--out-dir")?,
            filelist: unique(self.filelist, other.filelist, "--filelist")?,
            source_map: unique(self.source_map, other.source_map, "--source-map")?,
            source_comments: self.source_comments || other.source_comments,
        })
    }
    fn validate(&self) -> Result<(), String> {
        if !self.params.is_empty() && self.top.is_none() {
            return Err("--param requires --top".into());
        }
        if self.out_path.is_some() && self.out_dir.is_some() {
            return Err("--out and --out-dir are mutually exclusive".into());
        }
        if self.filelist.is_some() && self.out_dir.is_none() {
            return Err("--filelist requires --out-dir".into());
        }
        Ok(())
    }
}

impl SylcApp {
    pub(crate) fn try_parse_from<I, T>(args: I) -> Result<Self, ParseFailure>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString>,
    {
        let command = Self::command();
        let (args, machine) = explicit_option_values(&command, args.into_iter().map(Into::into));
        Self::parse_normalized(command, args).map_err(|error| ParseFailure { error, machine })
    }

    fn parse_normalized(
        mut command: Command,
        mut args: Vec<OsString>,
    ) -> Result<Self, clap::Error> {
        for option in ["--instance", "--manifest"] {
            normalize_input_option(&mut command, &mut args, option)?;
        }
        let mut matches = command.try_get_matches_from_mut(&args)?;
        let mut app =
            Self::from_arg_matches_mut(&mut matches).map_err(|error| error.format(&mut command))?;

        // Clap propagates the deepest global value back to its parents, replacing
        // earlier occurrences even for Append. Only if values were lost, replay
        // the validated options together so clap retains their order and OS paths.
        let repeated: Vec<_> = args
            .iter()
            .skip(1)
            .take_while(|arg| *arg != "--")
            .filter(|arg| {
                arg.as_encoded_bytes().starts_with(b"--std-root=")
                    || arg.as_encoded_bytes().starts_with(b"--package-root=")
                    || arg.as_encoded_bytes().starts_with(b"--resource=")
            })
            .collect();
        if repeated.len()
            > app.common.std_roots.len()
                + app.common.package_roots.len()
                + app.common.resources.len()
        {
            let parsed =
                <Self as Parser>::try_parse_from(args.first().into_iter().chain(repeated))?;
            app.common.std_roots = parsed.common.std_roots;
            app.common.package_roots = parsed.common.package_roots;
            app.common.resources = parsed.common.resources;
        }
        Ok(app)
    }

    pub(crate) fn into_invocation(self) -> Result<CliInvocation, String> {
        self.validate_legacy_arguments()?;
        let (mode, inputs) = match self.command {
            Some(SylcCommand::Csr(args)) => {
                let inputs = vec![args.map.clone()];
                (RunMode::Csr(args), inputs)
            }
            Some(SylcCommand::Deps(options)) => (RunMode::Deps(options), Vec::new()),
            Some(SylcCommand::Capabilities(options)) => {
                (RunMode::Capabilities(options), Vec::new())
            }
            Some(SylcCommand::Explain(options)) => (RunMode::Explain(options), Vec::new()),
            Some(SylcCommand::Init { path } | SylcCommand::New { path }) => {
                (RunMode::Init(path), Vec::new())
            }
            Some(SylcCommand::ImportSv { options, inputs }) => (RunMode::ImportSv(options), inputs),
            Some(SylcCommand::Fmt { check, files }) => (RunMode::Fmt(check), files.inputs),
            Some(SylcCommand::Inspect { options, files }) => {
                (RunMode::Inspect(options), files.inputs)
            }
            Some(SylcCommand::Test { options, files }) => (RunMode::Test(options), files.inputs),
            Some(SylcCommand::Build { options, files }) => (RunMode::Build(options), files.inputs),
            Some(SylcCommand::Synth { options, files }) => (RunMode::Synth(options), files.inputs),
            Some(SylcCommand::Report(options)) => (RunMode::Report(options), Vec::new()),
            Some(SylcCommand::Trace { options, files }) => {
                if !options.requires_analysis(&self.common) && !files.inputs.is_empty() {
                    return Err("trace source inputs require --top, --instance or --case".into());
                }
                (RunMode::Trace(Box::new(options)), files.inputs)
            }
            Some(SylcCommand::Prove { options, files }) => (
                RunMode::Formal(Box::new(formal::Command::Prove(options))),
                files.inputs,
            ),
            Some(SylcCommand::Cover { options, files }) => (
                RunMode::Formal(Box::new(formal::Command::Cover(options))),
                files.inputs,
            ),
            Some(SylcCommand::Replay { options, files }) => (options.into_mode()?, files.inputs),
            Some(SylcCommand::Sim(args)) => {
                let inputs = args.input.iter().cloned().collect();
                (RunMode::Sim(args), inputs)
            }
            Some(SylcCommand::Check { options, files }) => (RunMode::Check(options), files.inputs),
            Some(SylcCommand::Instance { options, files }) => {
                (RunMode::Instance(options), files.inputs)
            }
            Some(SylcCommand::Fix { options, files }) => (RunMode::Fix(options), files.inputs),
            Some(SylcCommand::Emit(args)) => (
                RunMode::Emit(self.legacy.output.merge(args.output)?),
                args.inputs,
            ),
            None => (RunMode::Emit(self.legacy.output), self.legacy.inputs),
        };
        if let RunMode::Emit(output) = &mode {
            output.validate()?;
        }
        if !self.common.resources.is_empty() && self.common.instance.is_none() {
            match &mode {
                RunMode::Instance(_) | RunMode::Sim(_) | RunMode::Check(_) | RunMode::Build(_) | RunMode::Synth(_) => {}
                RunMode::Case(_, _) => {}
                RunMode::Trace(options) if options.requires_analysis(&self.common) => {}
                RunMode::Test(options) if options.bench.plan.is_some() => {}
                _ => return Err("--resource requires a selected instance or a command that consumes memory images".into()),
            }
        }
        if self.common.instance.is_some() {
            match &mode {
                RunMode::Test(options) if options.bench.plan.is_none() => {
                    return Err("test --instance requires --plan".into());
                }
                RunMode::Check(_)
                | RunMode::Emit(_)
                | RunMode::Build(_)
                | RunMode::Synth(_)
                | RunMode::Inspect(_)
                | RunMode::Sim(_)
                | RunMode::Formal(_)
                | RunMode::Test(_)
                | RunMode::Trace(_) => {}
                _ => return Err("--instance is not supported by this command".into()),
            }
        }
        Ok(CliInvocation {
            common: self.common,
            mode,
            inputs,
        })
    }

    // New commands must never silently discard a legacy input or output.
    fn validate_legacy_arguments(&self) -> Result<(), String> {
        let Some(command) = &self.command else {
            return Ok(());
        };
        let has_inputs = !self.legacy.inputs.is_empty();
        let has_output = self.legacy.output != OutputArgs::default();
        if !has_inputs && !has_output {
            return Ok(());
        }
        let message = match command {
            SylcCommand::Emit(_) if !has_inputs => return Ok(()),
            SylcCommand::Emit(_) => "unexpected positional arguments before `emit`",
            SylcCommand::Check { .. } if has_output => "output options are only valid for `emit`",
            SylcCommand::Check { .. } => "unexpected positional arguments before `check`",
            SylcCommand::Sim(_) => "unexpected emit arguments before sim",
            _ => "unexpected emit arguments before subcommand",
        };
        Err(message.into())
    }
}

fn explicit_option_values(
    command: &Command,
    args: impl Iterator<Item = OsString>,
) -> (Vec<OsString>, bool) {
    let mut args = args.peekable();
    let mut normalized: Vec<_> = args.next().into_iter().collect();
    let mut machine = false;
    while let Some(mut arg) = args.next() {
        if arg == "--" {
            normalized.push(arg);
            normalized.extend(args);
            break;
        }
        if let Some(name) = arg.to_str().and_then(|arg| arg.strip_prefix("--"))
            && let Some(option) = command
                .get_arguments()
                .find(|option| option.get_long() == Some(name))
        {
            // A parse error leaves no matches. Remember the declared global
            // flag here, where option values and paths after -- are distinct.
            machine |= option.get_id() == "machine";
            if option.get_action().takes_values()
                && let Some(value) = args
                    .next_if(|value| !value.as_encoded_bytes().starts_with(b"-") || value == "-")
            {
                // Subcommand precedence must not turn an option value such as
                // `--manifest check` into a command. Missing values stay clap errors.
                arg.push("=");
                arg.push(value);
            }
        }
        normalized.push(arg);
    }
    (normalized, machine)
}

// Clap checks conflicts and required alternatives before propagating parent
// globals into a subcommand. Move input options there before parsing,
// while values are still unambiguous --name=value arguments.
fn normalize_input_option(
    command: &mut Command,
    args: &mut [OsString],
    option: &str,
) -> Result<(), clap::Error> {
    let key = format!("{option}=");
    let prefix = args
        .iter()
        .enumerate()
        .skip(1)
        .take_while(|(_, arg)| *arg != "--");
    let mut paths = prefix
        .clone()
        .filter(|(_, arg)| arg.as_encoded_bytes().starts_with(key.as_bytes()));
    let Some((index, _)) = paths.next() else {
        return Ok(());
    };
    if paths.next().is_some() {
        return Err(command.error(
            clap::error::ErrorKind::ArgumentConflict,
            format!("{option} cannot be used multiple times"),
        ));
    }
    if let Some((subcommand, _)) = prefix.into_iter().find(|(_, arg)| {
        arg.to_str()
            .is_some_and(|value| command.find_subcommand(value).is_some())
    }) && index < subcommand
    {
        args[index..=subcommand].rotate_left(1);
    }
    Ok(())
}
