//! `nuif css-tokens …` and `nuif figcraft …` command groups.
//!
//! These wrap `nuif-css-tokens-0` and `nuif-figcraft-variables-0` with explicit
//! file arguments. They read and write only the named paths and never start
//! `FigCraft`; host scripts are applied by the caller with `figcraft-cli run`.

use super::{CliError, load_document, print_json, read_input, write_document, write_output};
use nuif_css_tokens::{CssSource, CssTokenProfile, RetainedSources};
use nuif_figcraft::{
    HostOptions, NodeCorrespondence, NodePlan, VariablesCorrespondence, VariablesPlan,
    VariablesSnapshot, bind_node_results, bind_results, import_nodes_in, import_snapshot_with,
    link_correspondence, parse_node_snapshot, parse_snapshot, plan_nodes_in, plan_variables_with,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

struct Flags {
    named: BTreeMap<String, String>,
    positional: Vec<String>,
}

fn flags(args: &[String]) -> Result<Flags, CliError> {
    let mut named = BTreeMap::new();
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if let Some(key) = argument.strip_prefix("--") {
            let value = args.get(index + 1).ok_or_else(|| {
                CliError::new(2, "ARGUMENT_MISSING", format!("--{key} requires a value"))
            })?;
            if named.insert(key.to_owned(), value.clone()).is_some() {
                return Err(CliError::new(
                    2,
                    "ARGUMENT_DUPLICATE",
                    format!("--{key} is repeated"),
                ));
            }
            index += 2;
        } else {
            positional.push(argument.clone());
            index += 1;
        }
    }
    Ok(Flags { named, positional })
}

impl Flags {
    fn required(&self, key: &str) -> Result<&str, CliError> {
        self.named
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| CliError::new(2, "ARGUMENT_MISSING", format!("--{key} is required")))
    }

    fn optional(&self, key: &str) -> Option<&str> {
        self.named.get(key).map(String::as_str)
    }

    fn only(&self, allowed: &[&str], positional: bool) -> Result<(), CliError> {
        if let Some(key) = self
            .named
            .keys()
            .find(|key| !allowed.contains(&key.as_str()))
        {
            return Err(CliError::new(
                2,
                "ARGUMENT_UNKNOWN",
                format!("--{key} is not accepted"),
            ));
        }
        if !positional && !self.positional.is_empty() {
            return Err(CliError::new(
                2,
                "ARGUMENT_UNKNOWN",
                "positional arguments are not accepted",
            ));
        }
        Ok(())
    }
}

/// Variables for token bindings from `--variables variable-list.json`
/// (with `--variables-correspondence` and `--options` as for `import`).
fn read_variables(flags: &Flags) -> Result<Option<nuif_figcraft::VariablesContext>, CliError> {
    let Some(path) = flags.optional("variables") else {
        return Ok(None);
    };
    let snapshot = parse_snapshot(&read_input(path)?)
        .map_err(|error| adapter("FIGCRAFT_SNAPSHOT_INVALID", &error))?;
    let correspondence: VariablesCorrespondence =
        flags.optional("variables-correspondence").map_or_else(
            || Ok(VariablesCorrespondence::default()),
            |path| read_json(path, "variables-correspondence"),
        )?;
    let imported = import_snapshot_with(&snapshot, &correspondence, &read_options(flags)?)
        .map_err(|error| adapter("FIGCRAFT_IMPORT_FAILED", &error))?;
    Ok(Some(nuif_figcraft::VariablesContext {
        tokens: imported.document,
        correspondence: imported.correspondence,
    }))
}

/// Component bindings from `--saved file.figcraft`, when given.
fn read_saved(flags: &Flags) -> Result<Option<nuif_figcraft::SavedSupplement>, CliError> {
    flags
        .optional("saved")
        .map(|path| {
            let bytes = super::read_input_with_limit(path, nuif_figcraft::MAX_SAVED_ARCHIVE_BYTES)?;
            nuif_figcraft::read_saved_supplement(&bytes)
                .map_err(|error| adapter("FIGCRAFT_SAVED_INVALID", &error))
        })
        .transpose()
}

fn read_json<T: DeserializeOwned>(path: &str, label: &str) -> Result<T, CliError> {
    serde_json::from_slice(&read_input(path)?)
        .map_err(|error| CliError::new(1, "JSON_INVALID", format!("{label}: {error}")))
}

fn write_json(path: &str, value: &impl Serialize) -> Result<(), CliError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| CliError::new(1, "JSON_FAILED", error.to_string()))?;
    bytes.push(b'\n');
    write_output(path, &bytes)
}

fn adapter(code: &str, error: &impl std::fmt::Display) -> CliError {
    CliError::new(3, code, error.to_string())
}

fn css_sources(paths: &[String]) -> Result<Vec<CssSource>, CliError> {
    if paths.is_empty() {
        return Err(CliError::new(
            2,
            "ARGUMENT_MISSING",
            "at least one CSS source is required",
        ));
    }
    paths
        .iter()
        .map(|path| {
            let text = String::from_utf8(read_input(path)?)
                .map_err(|error| CliError::new(1, "CSS_UTF8_INVALID", error.to_string()))?;
            let name = Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path)
                .to_owned();
            Ok(CssSource { name, text })
        })
        .collect()
}

/// `nuif css-tokens import|sync …`
pub(super) fn css_tokens(args: &[String]) -> Result<(), CliError> {
    let subcommand = args.first().map(String::as_str).unwrap_or_default();
    let flags = flags(args.get(1..).unwrap_or_default())?;
    match subcommand {
        "import" => {
            flags.only(&["profile", "output", "report"], true)?;
            let profile: CssTokenProfile = read_json(flags.required("profile")?, "profile")?;
            let sources = css_sources(&flags.positional)?;
            let imported = nuif_css_tokens::import_sources(&sources, &profile)
                .map_err(|error| adapter("CSS_TOKENS_IMPORT_FAILED", &error))?;
            write_document(flags.required("output")?, &imported.document)?;
            if let Some(report) = flags.optional("report") {
                write_json(report, &imported.retained.reports)?;
            }
            Ok(())
        }
        "sync" => {
            flags.only(&["profile", "edited", "output-dir", "report"], true)?;
            let profile: CssTokenProfile = read_json(flags.required("profile")?, "profile")?;
            let sources = css_sources(&flags.positional)?;
            let edited = load_document(flags.required("edited")?)?;
            let imported = nuif_css_tokens::import_sources(&sources, &profile)
                .map_err(|error| adapter("CSS_TOKENS_IMPORT_FAILED", &error))?;
            let retained = RetainedSources {
                sources,
                document: imported.document,
                reports: imported.retained.reports,
            };
            let synchronized = nuif_css_tokens::synchronize_sources(&retained, &edited, &profile)
                .map_err(|error| adapter("CSS_TOKENS_SYNC_FAILED", &error))?;
            let directory = Path::new(flags.required("output-dir")?);
            for source in &synchronized.sources {
                let path = directory.join(&source.name);
                write_output(&path.to_string_lossy(), source.text.as_bytes())?;
            }
            if let Some(report) = flags.optional("report") {
                write_json(report, &synchronized.reports)?;
            }
            print_json(&json!({
                "status": "ok",
                "edits": synchronized.edits.iter().map(Vec::len).collect::<Vec<_>>(),
                "remapped": synchronized.remapped,
            }))
        }
        _ => Err(CliError::new(
            2,
            "USAGE",
            "usage: nuif css-tokens import --profile P --output O [--report R] SOURCE... | sync --profile P --edited E --output-dir D [--report R] SOURCE...",
        )),
    }
}

/// Reads a `variable.list` result object, or a `figcraft-cli run` output line
/// whose `result` is one.
fn read_snapshot(path: &str) -> Result<VariablesSnapshot, CliError> {
    let bytes = read_input(path)?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| CliError::new(1, "JSON_INVALID", format!("snapshot: {error}")))?;
    let object = if value.get("collections").is_some() {
        value
    } else {
        value.get("result").cloned().unwrap_or(value)
    };
    let bytes = serde_json::to_vec(&object)
        .map_err(|error| CliError::new(1, "JSON_FAILED", error.to_string()))?;
    parse_snapshot(&bytes).map_err(|error| adapter("FIGCRAFT_SNAPSHOT_INVALID", &error))
}

fn read_options(flags: &Flags) -> Result<HostOptions, CliError> {
    flags.optional("options").map_or_else(
        || Ok(HostOptions::default()),
        |path| read_json(path, "options"),
    )
}

fn read_correspondence(flags: &Flags) -> Result<VariablesCorrespondence, CliError> {
    flags.optional("correspondence").map_or_else(
        || Ok(VariablesCorrespondence::default()),
        |path| read_json(path, "correspondence"),
    )
}

/// `nuif figcraft import|link|plan|bind|remap …`
#[expect(
    clippy::too_many_lines,
    reason = "one match arm per subcommand keeps each file contract visible"
)]
pub(super) fn figcraft(args: &[String]) -> Result<(), CliError> {
    let subcommand = args.first().map(String::as_str).unwrap_or_default();
    let flags = flags(args.get(1..).unwrap_or_default())?;
    match subcommand {
        "import" => {
            flags.only(
                &[
                    "snapshot",
                    "output",
                    "correspondence",
                    "options",
                    "correspondence-out",
                    "report",
                ],
                false,
            )?;
            let imported = import_snapshot_with(
                &read_snapshot(flags.required("snapshot")?)?,
                &read_correspondence(&flags)?,
                &read_options(&flags)?,
            )
            .map_err(|error| adapter("FIGCRAFT_IMPORT_FAILED", &error))?;
            write_document(flags.required("output")?, &imported.document)?;
            if let Some(path) = flags.optional("correspondence-out") {
                write_json(path, &imported.correspondence)?;
            }
            if let Some(path) = flags.optional("report") {
                write_json(path, &imported.report)?;
            }
            Ok(())
        }
        "link" => {
            flags.only(
                &["document", "snapshot", "correspondence-out", "report"],
                false,
            )?;
            let document = load_document(flags.required("document")?)?;
            let (correspondence, report) =
                link_correspondence(&document, &read_snapshot(flags.required("snapshot")?)?);
            write_json(flags.required("correspondence-out")?, &correspondence)?;
            if let Some(path) = flags.optional("report") {
                write_json(path, &report)?;
            }
            print_json(&report)
        }
        "plan" => {
            flags.only(
                &[
                    "document",
                    "snapshot",
                    "correspondence",
                    "options",
                    "script",
                    "plan",
                    "report",
                ],
                false,
            )?;
            let document = load_document(flags.required("document")?)?;
            let plan = plan_variables_with(
                &document,
                &read_snapshot(flags.required("snapshot")?)?,
                &read_correspondence(&flags)?,
                &read_options(&flags)?,
            )
            .map_err(|error| adapter("FIGCRAFT_PLAN_FAILED", &error))?;
            write_json(flags.required("script")?, &plan.steps)?;
            write_json(flags.required("plan")?, &plan)?;
            if let Some(path) = flags.optional("report") {
                write_json(path, &plan.report)?;
            }
            print_json(&json!({"status": "ok", "steps": plan.steps.len()}))
        }
        "bind" => {
            flags.only(&["plan", "results", "after", "correspondence-out"], false)?;
            let plan: VariablesPlan = read_json(flags.required("plan")?, "plan")?;
            let output = String::from_utf8(read_input(flags.required("results")?)?)
                .map_err(|error| CliError::new(1, "RESULTS_UTF8_INVALID", error.to_string()))?;
            let lines: Vec<Value> = output
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(serde_json::from_str)
                .collect::<Result<_, _>>()
                .map_err(|error| CliError::new(1, "JSON_INVALID", format!("results: {error}")))?;
            if lines.len() < plan.steps.len() {
                return Err(CliError::new(
                    3,
                    "FIGCRAFT_RESULTS_SHORT",
                    format!(
                        "{} result lines for {} steps",
                        lines.len(),
                        plan.steps.len()
                    ),
                ));
            }
            let results: Vec<Option<String>> = lines[..plan.steps.len()]
                .iter()
                .map(|line| line["result"]["id"].as_str().map(str::to_owned))
                .collect();
            let bound = bind_results(&plan, &results, &read_snapshot(flags.required("after")?)?)
                .map_err(|error| adapter("FIGCRAFT_BIND_FAILED", &error))?;
            write_json(flags.required("correspondence-out")?, &bound)
        }
        "remap" => {
            flags.only(&["correspondence", "remapped", "correspondence-out"], false)?;
            let mut correspondence: VariablesCorrespondence =
                read_json(flags.required("correspondence")?, "correspondence")?;
            let remapped: BTreeMap<nuif_core::EntityId, nuif_core::EntityId> =
                read_json(flags.required("remapped")?, "remapped")?;
            correspondence.remap(&remapped);
            write_json(flags.required("correspondence-out")?, &correspondence)
        }
        "nodes-import" => {
            flags.only(
                &[
                    "snapshot",
                    "output",
                    "correspondence",
                    "correspondence-out",
                    "report",
                    "saved",
                    "variables",
                    "variables-correspondence",
                    "options",
                ],
                false,
            )?;
            let supplement = read_saved(&flags)?;
            let variables = read_variables(&flags)?;
            let snapshot = parse_node_snapshot(&read_input(flags.required("snapshot")?)?)
                .map_err(|error| adapter("FIGCRAFT_SNAPSHOT_INVALID", &error))?;
            let correspondence: NodeCorrespondence = flags.optional("correspondence").map_or_else(
                || Ok(NodeCorrespondence::default()),
                |path| read_json(path, "correspondence"),
            )?;
            let imported = import_nodes_in(
                &snapshot,
                &correspondence,
                nuif_figcraft::NodeContext {
                    supplement: supplement.as_ref(),
                    variables: variables.as_ref(),
                },
            )
            .map_err(|error| adapter("FIGCRAFT_IMPORT_FAILED", &error))?;
            write_document(flags.required("output")?, &imported.document)?;
            if let Some(path) = flags.optional("correspondence-out") {
                write_json(path, &imported.correspondence)?;
            }
            if let Some(path) = flags.optional("report") {
                write_json(path, &imported.report)?;
            }
            print_json(&json!({"status": "ok", "repaired": imported.repaired}))
        }
        "nodes-plan" => {
            flags.only(
                &[
                    "document",
                    "snapshot",
                    "correspondence",
                    "options",
                    "script",
                    "plan",
                    "report",
                    "saved",
                    "variables",
                    "variables-correspondence",
                ],
                false,
            )?;
            let supplement = read_saved(&flags)?;
            let variables = read_variables(&flags)?;
            let document = load_document(flags.required("document")?)?;
            let snapshot = parse_node_snapshot(&read_input(flags.required("snapshot")?)?)
                .map_err(|error| adapter("FIGCRAFT_SNAPSHOT_INVALID", &error))?;
            let correspondence: NodeCorrespondence = flags.optional("correspondence").map_or_else(
                || Ok(NodeCorrespondence::default()),
                |path| read_json(path, "correspondence"),
            )?;
            let plan = plan_nodes_in(
                &document,
                &snapshot,
                &correspondence,
                &read_options(&flags)?,
                nuif_figcraft::NodeContext {
                    supplement: supplement.as_ref(),
                    variables: variables.as_ref(),
                },
            )
            .map_err(|error| adapter("FIGCRAFT_PLAN_FAILED", &error))?;
            write_json(flags.required("script")?, &plan.steps)?;
            write_json(flags.required("plan")?, &plan)?;
            if let Some(path) = flags.optional("report") {
                write_json(path, &plan.report)?;
            }
            print_json(&json!({"status": "ok", "steps": plan.steps.len()}))
        }
        "nodes-bind" => {
            flags.only(&["plan", "results", "correspondence-out"], false)?;
            let plan: NodePlan = read_json(flags.required("plan")?, "plan")?;
            let output = String::from_utf8(read_input(flags.required("results")?)?)
                .map_err(|error| CliError::new(1, "RESULTS_UTF8_INVALID", error.to_string()))?;
            let lines: Vec<Value> = output
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(serde_json::from_str)
                .collect::<Result<_, _>>()
                .map_err(|error| CliError::new(1, "JSON_INVALID", format!("results: {error}")))?;
            if lines.len() < plan.steps.len() {
                return Err(CliError::new(
                    3,
                    "FIGCRAFT_RESULTS_SHORT",
                    "fewer result lines than steps",
                ));
            }
            let results: Vec<Option<String>> = lines[..plan.steps.len()]
                .iter()
                .map(|line| {
                    let id = &line["result"]["id"];
                    id.as_u64()
                        .map(|id| id.to_string())
                        .or_else(|| id.as_str().map(str::to_owned))
                })
                .collect();
            let bound = bind_node_results(&plan, &results)
                .map_err(|error| adapter("FIGCRAFT_BIND_FAILED", &error))?;
            write_json(flags.required("correspondence-out")?, &bound)
        }
        _ => Err(CliError::new(
            2,
            "USAGE",
            "usage: nuif figcraft import|link|plan|bind|remap|nodes-import|nodes-plan|nodes-bind (see crates/nuif-cli/src/token_commands.rs)",
        )),
    }
}
