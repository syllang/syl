//! Describe the built Clap tree. No project, filesystem, or tool probes.
mod outputs;
mod protocols;
mod rules;

use crate::{cli::SylcApp, diagnostics, explain};
use clap::{Arg, ArgAction, Command, CommandFactory};
use serde_json::{Value, json};
use std::{any::TypeId, collections::BTreeSet, path::PathBuf};

const SCHEMA_VERSION: u32 = 1;
const INSTANCE_COMMANDS: &[&str] = &[
    "build", "check", "cover", "emit", "inspect", "prove", "replay", "sim", "synth", "test",
    "trace",
];

#[derive(Debug, PartialEq, Eq, clap::Args)]
pub(crate) struct Options {
    /// Write a versioned command and output inventory to stdout.
    #[arg(long)]
    pub json: bool,
}

pub(crate) fn render(options: &Options) -> String {
    let mut app = SylcApp::command();
    if !options.json {
        return app.render_help().to_string();
    }
    // Resolve derived names, argument arity, global flags and built-in options.
    app.build();
    let exit_codes = json!({"success": 0, "failure": 1, "usage_error": 2});
    let inventory = json!({
        "schema_version": SCHEMA_VERSION,
        "name": app.get_name(),
        "version": app.get_version(),
        "default_command": "emit",
        "argument_rules": {
            "source": "clap",
            "arity": "per_occurrence",
            "conflicts_with": "parser_only",
            "additional_runtime_checks": true,
            "environment_probed": false,
            "legacy_arguments": "emit_only",
            "instance_commands": INSTANCE_COMMANDS,
            "resource_commands": {
                "with_instance": INSTANCE_COMMANDS,
                "without_instance": ["build", "check", "instance", "replay", "sim", "synth", "test", "trace"],
                "requires_without_instance": {"check": "--top", "replay": "--case", "test": "--plan"},
                "requires_any_without_instance": {"trace": ["--top", "--case"]},
            },
            "output_conditions": "all",
        },
        "arguments": arguments(&app, |arg| !arg.is_global_set()),
        "global_arguments": arguments(&app, Arg::is_global_set),
        "commands": commands(&app, &[]),
        "diagnostics": {
            "args": ["--diagnostics-format", "json"],
            "stream": "stderr",
            "scope": "all_commands_after_parsing",
            "documents": 1,
            "stdout_may_accompany_failure": true,
            "format": "json",
            "schema_version": diagnostics::SCHEMA_VERSION,
            "fields": ["schema_version", "diagnostics"],
            "diagnostic_fields": ["severity", "code", "source", "message", "location", "related"],
            "nullable": ["code", "source", "location"],
            "severities": ["error", "warning", "information", "hint"],
            "explainable_codes": explain::codes(),
            "unsupported_explanation": "E_EXPLAIN",
            "related_fields": ["message", "location"],
            "related_nullable": ["location"],
            "location": {
                "fields": ["file", "uri", "byte_start", "byte_end", "start_line", "start_column", "end_line", "end_column"],
                "byte_base": 0, "line_base": 1, "column_base": 1,
                "column_unit": "unicode_scalar", "end_exclusive": true,
            },
            "usage_error_format": "text",
        },
        "machine": {
            "args": ["--machine"],
            "overrides": ["--diagnostics-format"],
            "stream": "stderr", "format": "json", "documents": 1,
            "scope": "all_invocations",
            "schema_version": diagnostics::SCHEMA_VERSION,
            "schema_path": "api/cli-result-v1.schema.json",
            "fields": ["schema_version", "status", "exit_code", "diagnostics"],
            "optional_fields": ["usage", "test_status"],
            "status_exit_codes": exit_codes,
            "stdout": {"success": "command_output", "failure": "optional_command_output", "usage_error": "empty"},
            "usage_error_code": "E_USAGE",
            "usage_fields": ["kind", "arguments", "conflicts_with", "values", "valid_values"],
            "test_status_scope": "completed_native_test",
            "test_status_exit_codes": {"PASS": 0, "FAIL": 1, "NO_TESTS": 1},
        },
        "exit_codes": exit_codes,
    });
    format!("{inventory}\n")
}

fn commands<'a>(parent: &'a Command, path: &[&'a str]) -> Vec<Value> {
    parent
        .get_subcommands()
        // Clap builds a second tree under its generated "help" command.
        .filter(|command| !command.is_hide_set() && command.get_name() != "help")
        .map(|command| {
            let mut path = path.to_vec();
            path.push(command.get_name());
            let mut info = json!({
                "name": command.get_name(),
                "about": command.get_about().map(ToString::to_string),
                "arguments": arguments(command, |arg| !arg.is_global_set()),
                "commands": commands(command, &path),
                "subcommand_required": command.is_subcommand_required_set(),
                "outputs": outputs::describe(&path),
            });
            rules::describe(&path, command, &mut info);
            protocols::describe(&path, &mut info);
            // Global options are listed once, on the command declaring them.
            let globals = arguments(command, |arg| {
                arg.is_global_set() && !parent.get_arguments().any(|a| a.get_id() == arg.get_id())
            });
            if !globals.is_empty() {
                info["global_arguments"] = json!(globals);
            }
            let aliases: Vec<_> = command.get_visible_aliases().collect();
            if !aliases.is_empty() {
                info["aliases"] = json!(aliases);
            }
            info
        })
        .collect()
}

fn name(arg: &Arg) -> String {
    if let Some(long) = arg.get_long() {
        format!("--{long}")
    } else if let Some(short) = arg.get_short() {
        format!("-{short}")
    } else {
        arg.get_value_names()
            .and_then(|names| names.first())
            .map_or_else(|| arg.get_id().to_string(), ToString::to_string)
    }
}

fn arguments(command: &Command, include: impl Fn(&Arg) -> bool) -> Vec<Value> {
    let visible = || command.get_arguments().filter(|arg| !arg.is_hide_set());
    visible()
        .filter(|arg| include(arg))
        .map(|arg| {
            let mut info = argument(arg);
            // Clap accepts conflicts declared from either side.
            let direct = command.get_arg_conflicts_with(arg);
            let conflicts: BTreeSet<_> = visible()
                .filter(|other| {
                    direct.contains(other) || command.get_arg_conflicts_with(other).contains(&arg)
                })
                .map(name)
                .collect();
            if !conflicts.is_empty() {
                info["conflicts_with"] = json!(conflicts);
            }
            info
        })
        .collect()
}

fn argument(arg: &Arg) -> Value {
    let range = arg.get_num_args().expect("built Clap argument");
    let mut info = json!({
        "name": name(arg),
        "required": arg.is_required_set(),
        "repeatable": matches!(arg.get_action(), ArgAction::Append | ArgAction::Count),
        "min_values": range.min_values(),
        "max_values": (range.max_values() != usize::MAX).then_some(range.max_values()),
    });
    if let Some(position) = arg.get_index() {
        info["position"] = json!(position);
    }
    if let Some(short) = arg.get_short() {
        info["short"] = json!(format!("-{short}"));
    }
    if let Some(aliases) = arg.get_visible_aliases() {
        info["aliases"] = json!(aliases.iter().map(|n| format!("--{n}")).collect::<Vec<_>>());
    }
    if let Some(help) = arg.get_long_help().or_else(|| arg.get_help()) {
        info["help"] = json!(help.to_string());
    }
    if !range.takes_values() {
        return info;
    }
    if arg.is_require_equals_set() {
        info["require_equals"] = json!(true);
    }
    if let Some(delimiter) = arg.get_value_delimiter() {
        info["value_delimiter"] = json!(delimiter);
    }

    let ty = arg.get_value_parser().type_id();
    let unsigned = [
        TypeId::of::<u8>(),
        TypeId::of::<u16>(),
        TypeId::of::<u32>(),
        TypeId::of::<u64>(),
        TypeId::of::<u128>(),
        TypeId::of::<usize>(),
    ];
    if ty == TypeId::of::<PathBuf>() {
        info["value_type"] = json!("path");
    } else if unsigned.into_iter().any(|id| ty == id) {
        info["value_type"] = json!("unsigned_integer");
    } else if ty == TypeId::of::<String>() {
        info["value_type"] = json!("string");
    }
    if let Some(names) = arg.get_value_names() {
        info["value_names"] = json!(names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    }
    if !arg.is_hide_default_value_set() && !arg.get_default_values().is_empty() {
        info["defaults"] = json!(
            arg.get_default_values()
                .iter()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
        );
    }
    if !arg.is_hide_possible_values_set() {
        let possible = arg.get_possible_values();
        let mut values = Vec::new();
        for value in possible.iter().filter(|v| !v.is_hide_set()) {
            values.push(value.get_name());
            if let Some(help) = value.get_help() {
                info["value_help"][value.get_name()] = json!(help.to_string());
            }
        }
        if !values.is_empty() {
            info["value_type"] = json!("enum");
            info["values"] = json!(values);
        }
    }
    info
}

#[cfg(test)]
mod tests;
