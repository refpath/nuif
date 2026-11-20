//! Native-host trial for `nuif-figcraft-variables-0`.
//!
//! Usage: `figcraft-variables-trial <figcraft-cli> <work-dir>`
//!
//! Imports a synthetic CSS token sheet, applies the generated plan with the
//! real `figcraft-cli run`, re-reads `variable.list`, checks canonical-hash
//! equality, a no-op plan, and a host edit that synchronizes back to exactly one
//! CSS span edit. All files stay in `<work-dir>`; the report is written to
//! `<work-dir>/figcraft-variables-trial-report.json`.

use nuif_css_tokens::{CssTokenProfile, ModeScope};
use nuif_figcraft::{
    CommandStep, VariablesCorrespondence, VariablesSnapshot, bind_results, import_snapshot,
    parse_snapshot, plan_variables,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const CSS: &str = ":root {
  --surface: #FFFFFF;
  --ink: #171717;
  --accent: var(--ink);
  --radius-md: 6px;
  --leading: 1.5;
}

.dark {
  --surface: #171717;
  --ink: rgb(245 245 245 / 50%);
  --accent: var(--surface);
}
";

fn profile() -> CssTokenProfile {
    CssTokenProfile {
        collection: "Colour".to_owned(),
        scopes: vec![
            ModeScope {
                selector: ":root".to_owned(),
                mode: "Light".to_owned(),
            },
            ModeScope {
                selector: ".dark".to_owned(),
                mode: "Dark".to_owned(),
            },
        ],
    }
}

struct Host {
    cli: PathBuf,
    work: PathBuf,
}

impl Host {
    fn run(
        &self,
        name: &str,
        steps: &[CommandStep],
        input: Option<&Path>,
        output: &Path,
    ) -> Result<Vec<Value>, String> {
        let script = self.work.join(name);
        let text = serde_json::to_string_pretty(steps).map_err(|error| error.to_string())?;
        std::fs::write(&script, text).map_err(|error| error.to_string())?;
        let mut command = Command::new(&self.cli);
        command.arg("run").arg(&script).arg("--out").arg(output);
        if let Some(input) = input {
            command.arg("--in").arg(input);
        }
        command.arg("--automation-write-root").arg(&self.work);
        let result = command.output().map_err(|error| error.to_string())?;
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr).into_owned());
        }
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).map_err(|error| error.to_string()))
            .collect()
    }
}

fn list_step() -> CommandStep {
    CommandStep {
        command: "variable.list".to_owned(),
        params: json!({}),
        name: None,
    }
}

fn snapshot_from(line: &Value) -> Result<VariablesSnapshot, String> {
    let bytes = serde_json::to_vec(&line["result"]).map_err(|error| error.to_string())?;
    parse_snapshot(&bytes).map_err(|error| error.to_string())
}

fn trial(host: &Host) -> Result<Value, String> {
    let version = Command::new(&host.cli)
        .arg("--version")
        .output()
        .map_err(|error| error.to_string())?;
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    let file = host.work.join("trial.figcraft");

    let css = nuif_css_tokens::import_source(CSS, &profile()).map_err(|error| error.to_string())?;
    let plan = plan_variables(
        &css.document,
        &VariablesSnapshot::default(),
        &VariablesCorrespondence::default(),
    )
    .map_err(|error| error.to_string())?;
    let mut steps = plan.steps.clone();
    steps.push(list_step());
    let lines = host.run("apply.json", &steps, None, &file)?;
    if lines.len() != steps.len() || lines.iter().any(|line| line["ok"] != json!(true)) {
        return Err(format!("apply failed: {lines:?}"));
    }
    let results: Vec<Option<String>> = lines[..plan.steps.len()]
        .iter()
        .map(|line| line["result"]["id"].as_str().map(str::to_owned))
        .collect();
    let after = snapshot_from(&lines[plan.steps.len()])?;
    let bound = bind_results(&plan, &results, &after).map_err(|error| error.to_string())?;
    let reimported = import_snapshot(&after, &bound).map_err(|error| error.to_string())?;
    let expected_hash =
        nuif_codec::canonical_hash(&css.document).map_err(|error| error.to_string())?;
    let observed_hash =
        nuif_codec::canonical_hash(&reimported.document).map_err(|error| error.to_string())?;

    let noop = plan_variables(&css.document, &after, &bound).map_err(|error| error.to_string())?;

    let surface = after
        .variables
        .iter()
        .find(|variable| variable.name == "surface")
        .ok_or("surface variable is missing")?;
    let edit = vec![
        CommandStep {
            command: "variable.set".to_owned(),
            params: json!({"variable": surface.id, "mode": "Dark", "value": "#000000"}),
            name: None,
        },
        list_step(),
    ];
    let edit_lines = host.run("edit.json", &edit, Some(&file), &file)?;
    let edited = snapshot_from(edit_lines.last().ok_or("no edit output")?)?;
    let host_edit = import_snapshot(&edited, &bound).map_err(|error| error.to_string())?;
    let synced = nuif_css_tokens::synchronize(&css.retentive, &host_edit.document, &profile())
        .map_err(|error| error.to_string())?;
    let expected_css = CSS.replacen("  --surface: #171717;", "  --surface: #000000;", 1);

    let passed = expected_hash == observed_hash
        && noop.steps.is_empty()
        && synced.edits.len() == 1
        && synced.source == expected_css;
    Ok(json!({
        "schema_version": 1,
        "profile": nuif_figcraft::PROFILE_NAME,
        "host_version": version,
        "plan_steps": plan.steps.len(),
        "expected_canonical_hash": expected_hash,
        "observed_canonical_hash": observed_hash,
        "noop_plan_steps": noop.steps.len(),
        "host_edit_css_edits": synced.edits.len(),
        "host_edit_css_matches_expected": synced.source == expected_css,
        "import_unsupported_entries": reimported.report.fidelity.iter().filter(|entry| matches!(entry.status, nuif_core::Fidelity::Unsupported { .. })).count(),
        "passed": passed,
    }))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, cli, work] = arguments.as_slice() else {
        eprintln!("usage: figcraft-variables-trial <figcraft-cli> <work-dir>");
        return ExitCode::from(2);
    };
    let host = Host {
        cli: PathBuf::from(cli),
        work: PathBuf::from(work),
    };
    if let Err(error) = std::fs::create_dir_all(&host.work) {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    let report = match trial(&host) {
        Ok(report) => report,
        Err(error) => json!({"schema_version": 1, "passed": false, "error": error}),
    };
    let path = host.work.join("figcraft-variables-trial-report.json");
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    println!("{text}");
    if std::fs::write(&path, text + "\n").is_err() || report["passed"] != json!(true) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
