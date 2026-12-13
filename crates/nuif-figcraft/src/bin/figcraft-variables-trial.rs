//! Native-host trial for `nuif-figcraft-variables-0` and `nuif-figcraft-nodes-0`.
//!
//! Usage: `figcraft-variables-trial <figcraft-cli> <work-dir>`
//!
//! Every scenario uses synthetic data and the real `figcraft-cli run`:
//! 1. create: CSS tokens planned into an empty file, re-read, canonical-hash
//!    equality and an empty no-op plan;
//! 2. host edit: a `FigCraft` value edit synchronizes to exactly one CSS edit;
//! 3. host addition: a variable created in `FigCraft` is inserted into the CSS
//!    and its id is remapped in the correspondence;
//! 4. link: an existing designer file (other names, `codeSyntax.WEB`, a missing
//!    mode and an unrelated collection) is linked, updated and re-read while
//!    unmanaged data stays untouched.
//!
//! The layer scenarios also exercise stack geometry, components, variant
//! sets, slots, swaps, variable bindings and styles. An existing trial file
//! is rewritten only when the scenario applies an edit to that same file.
//!
//! All files stay in `<work-dir>`; the report is written to
//! `<work-dir>/figcraft-variables-trial-report.json`.

use nuif_css_tokens::{CssSource, CssTokenProfile, ModeScope};
use nuif_figcraft::{
    CommandStep, HostOptions, NodeCorrespondence, NodeSnapshot, VariablesCorrespondence,
    VariablesPlan, VariablesSnapshot, bind_node_results, bind_results, import_nodes,
    import_nodes_with, import_snapshot_with, link_correspondence, parse_snapshot, plan_nodes,
    plan_nodes_with, plan_variables_with, read_saved_supplement,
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
        collections: vec![nuif_css_tokens::CollectionProfile {
            name: "Colour".to_owned(),
            modes: vec!["Light".to_owned(), "Dark".to_owned()],
        }],
        scopes: vec![
            ModeScope {
                selector: ":root".to_owned(),
                collection: None,
                mode: None,
            },
            ModeScope {
                selector: ".dark".to_owned(),
                collection: None,
                mode: Some("Dark".to_owned()),
            },
        ],
        root_font_size_px: Some(16.0),
        string_tokens: Vec::new(),
    }
}

fn sources() -> Vec<CssSource> {
    vec![CssSource {
        name: "tokens.css".to_owned(),
        text: CSS.to_owned(),
    }]
}

struct Host {
    cli: PathBuf,
    work: PathBuf,
}

fn command(name: &str, params: Value) -> CommandStep {
    CommandStep {
        command: name.to_owned(),
        params,
        name: None,
    }
}

impl Host {
    fn invocation(
        &self,
        script: &Path,
        steps: &[CommandStep],
        input: Option<&Path>,
        output: &Path,
    ) -> Command {
        let mut process = Command::new(&self.cli);
        process.arg("run").arg(script);
        if let Some(input) = input {
            process.arg("--in").arg(input);
        }
        process.arg("--automation-read-root").arg(&self.work);
        let same_file = input == Some(output);
        if same_file
            && steps
                .iter()
                .all(|step| matches!(step.command.as_str(), "node.get" | "variable.list"))
        {
            return process;
        }
        process.arg("--out").arg(output).arg("--strict");
        if same_file {
            process.arg("--in-place");
        }
        process.arg("--automation-write-root").arg(&self.work);
        process
    }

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
        let result = self
            .invocation(&script, steps, input, output)
            .output()
            .map_err(|error| error.to_string())?;
        if !result.status.success() {
            return Err(format!(
                "{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        Self::replies(name, steps, &result.stdout)
    }

    fn replies(name: &str, steps: &[CommandStep], bytes: &[u8]) -> Result<Vec<Value>, String> {
        let lines: Vec<Value> = std::str::from_utf8(bytes)
            .map_err(|error| format!("{name}: {error}"))?
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).map_err(|error| error.to_string()))
            .collect::<Result<_, _>>()?;
        if lines.len() != steps.len() {
            return Err(format!(
                "{name}: expected {} replies, got {}",
                steps.len(),
                lines.len()
            ));
        }
        for (index, (step, line)) in steps.iter().zip(&lines).enumerate() {
            if line["ok"] != true || line["step"] != index || line["command"] != step.command {
                return Err(format!(
                    "{name}: invalid reply for step {index} ({})",
                    step.command
                ));
            }
        }
        Ok(lines)
    }

    /// Applies a plan plus a trailing `variable.list`; returns bound
    /// correspondence and the post-apply snapshot.
    fn apply(
        &self,
        name: &str,
        plan: &VariablesPlan,
        input: Option<&Path>,
        output: &Path,
    ) -> Result<(VariablesCorrespondence, VariablesSnapshot), String> {
        let mut steps = plan.steps.clone();
        steps.push(command("variable.list", json!({})));
        let lines = self.run(name, &steps, input, output)?;
        let results: Vec<Option<String>> = lines[..plan.steps.len()]
            .iter()
            .map(|line| line["result"]["id"].as_str().map(str::to_owned))
            .collect();
        let after = snapshot_from(&lines[plan.steps.len()])?;
        let bound = bind_results(plan, &results, &after).map_err(|error| error.to_string())?;
        Ok((bound, after))
    }

    fn list(&self, name: &str, file: &Path) -> Result<VariablesSnapshot, String> {
        let lines = self.run(
            name,
            &[command("variable.list", json!({}))],
            Some(file),
            file,
        )?;
        snapshot_from(&lines[0])
    }
}

fn snapshot_from(line: &Value) -> Result<VariablesSnapshot, String> {
    let bytes = serde_json::to_vec(&line["result"]).map_err(|error| error.to_string())?;
    parse_snapshot(&bytes).map_err(|error| error.to_string())
}

fn hash(document: &nuif_core::Document) -> Result<String, String> {
    nuif_codec::canonical_hash(document).map_err(|error| error.to_string())
}

fn scoped_hash(
    document: &nuif_core::Document,
    keep: &nuif_core::Document,
) -> Result<String, String> {
    let mut scoped = document.clone();
    scoped
        .token_collections
        .retain(|id, _| keep.token_collections.contains_key(id));
    scoped.tokens.retain(|id, _| keep.tokens.contains_key(id));
    for collection in scoped.token_collections.values_mut() {
        collection
            .tokens
            .retain(|id, _| keep.tokens.contains_key(id));
    }
    scoped.normalize_schema_version();
    hash(&scoped)
}

#[expect(
    clippy::too_many_lines,
    reason = "the trial scenarios run in sequence and share host state"
)]
fn trial(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let version = Command::new(&host.cli)
        .arg("--version")
        .output()
        .map_err(|e| error(&e))?;
    if !version.status.success() {
        return Err(format!(
            "figcraft-cli --version: {}",
            String::from_utf8_lossy(&version.stderr)
        ));
    }
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    let options = HostOptions::default();
    let file = host.work.join("create.figcraft");

    // 1. create
    let css = nuif_css_tokens::import_sources(&sources(), &profile()).map_err(|e| error(&e))?;
    let plan = plan_variables_with(
        &css.document,
        &VariablesSnapshot::default(),
        &VariablesCorrespondence::default(),
        &options,
    )
    .map_err(|e| error(&e))?;
    let (mut bound, after) = host.apply("create.json", &plan, None, &file)?;
    let created = import_snapshot_with(&after, &bound, &options).map_err(|e| error(&e))?;
    let create_hash_equal = hash(&created.document)? == hash(&css.document)?;
    let noop =
        plan_variables_with(&css.document, &after, &bound, &options).map_err(|e| error(&e))?;

    // 2. host edit
    let surface = after
        .variables
        .iter()
        .find(|variable| variable.name == "surface")
        .ok_or("surface variable is missing")?
        .id
        .clone();
    host.run(
        "edit.json",
        &[command(
            "variable.set",
            json!({"variable": surface, "mode": "Dark", "value": "#000000"}),
        )],
        Some(&file),
        &file,
    )?;
    let edited = host.list("edit-list.json", &file)?;
    let host_edit = import_snapshot_with(&edited, &bound, &options).map_err(|e| error(&e))?;
    let synced =
        nuif_css_tokens::synchronize_sources(&css.retained, &host_edit.document, &profile())
            .map_err(|e| error(&e))?;
    let edit_ok = synced.edits[0].len() == 1
        && synced.sources[0].text
            == CSS.replacen("  --surface: #171717;", "  --surface: #000000;", 1);

    // 3. host addition with id remapping
    host.run(
        "add.json",
        &[command(
            "variable.create",
            json!({"collection": "Colour", "name": "gap-lg", "type": "number", "values": {"Light": 24, "Dark": 20}}),
        ), command("variable.update", json!({"variable": "gap-lg", "scopes": ["GAP"]}))],
        Some(&file),
        &file,
    )?;
    let added = host.list("add-list.json", &file)?;
    let host_added = import_snapshot_with(&added, &bound, &options).map_err(|e| error(&e))?;
    let retained = nuif_css_tokens::RetainedSources {
        sources: synced.sources.clone(),
        document: nuif_css_tokens::import_sources(&synced.sources, &profile())
            .map_err(|e| error(&e))?
            .document,
        reports: synced.reports.clone(),
    };
    let inserted =
        nuif_css_tokens::synchronize_sources(&retained, &host_added.document, &profile())
            .map_err(|e| error(&e))?;
    // The import's correspondence already names the new host variable.
    bound = host_added.correspondence.clone();
    bound.remap(&inserted.remapped);
    let reread = import_snapshot_with(&added, &bound, &options).map_err(|e| error(&e))?;
    let reimported_css =
        nuif_css_tokens::import_sources(&inserted.sources, &profile()).map_err(|e| error(&e))?;
    let addition_ok = inserted.remapped.len() == 1
        && inserted.sources[0].text.contains("  --gap-lg: 24px;\n")
        && inserted.sources[0].text.contains("  --gap-lg: 20px;\n")
        && hash(&reread.document)? == hash(&reimported_css.document)?;

    // 4. link an existing designer file
    let designer = host.work.join("designer.figcraft");
    host.run(
        "designer.json",
        &[
            command("variable.createCollection", json!({"name": "Primitives", "modes": ["Base"]})),
            command("variable.create", json!({"collection": "Primitives", "name": "grey/900", "type": "color", "value": "#111111"})),
            command("variable.createCollection", json!({"name": "Colour", "modes": ["Light"]})),
            command("variable.create", json!({"collection": "Colour", "name": "colour/surface", "type": "color", "value": "#EEEEEE"})),
            command("variable.update", json!({"variable": "colour/surface", "codeSyntax": {"WEB": "var(--surface)"}})),
            command("variable.create", json!({"collection": "Colour", "name": "colour/legacy", "type": "color", "value": "#123456"})),
        ],
        None,
        &designer,
    )?;
    let existing = host.list("designer-list.json", &designer)?;
    let (linked, link_report) = link_correspondence(&css.document, &existing);
    let link_options = HostOptions {
        names_from_code_syntax: true,
        retain_unmanaged: true,
        allow_deletions: false,
        resolved_values: false,
        skip_unlinked: false,
    };
    let link_plan = plan_variables_with(&css.document, &existing, &linked, &link_options)
        .map_err(|e| error(&e))?;
    let (link_bound, linked_after) =
        host.apply("link.json", &link_plan, Some(&designer), &designer)?;
    let link_import =
        import_snapshot_with(&linked_after, &link_bound, &link_options).map_err(|e| error(&e))?;
    let unmanaged_kept = linked_after
        .variables
        .iter()
        .any(|variable| variable.name == "grey/900")
        && linked_after
            .variables
            .iter()
            .any(|variable| variable.name == "colour/legacy")
        && linked_after
            .variables
            .iter()
            .any(|variable| variable.name == "colour/surface");
    let link_ok = link_report.linked_variables == 1
        && link_plan
            .steps
            .iter()
            .any(|step| step.command == "variable.addMode")
        && unmanaged_kept
        && scoped_hash(&link_import.document, &css.document)? == hash(&css.document)?;
    let link_noop = plan_variables_with(&css.document, &linked_after, &link_bound, &link_options)
        .map_err(|e| error(&e))?;

    let layers = layers(host)?;
    let geometry = stack_geometry(host)?;
    let components = components(host)?;
    let matching_sets = sets(host, false)?;
    let alternate_host = Host {
        cli: host.cli.clone(),
        work: host.work.join("structural-sets"),
    };
    std::fs::create_dir_all(&alternate_host.work).map_err(|error| error.to_string())?;
    let structural_sets = sets(&alternate_host, true)?;
    let slots = slots(host)?;
    let swaps = swaps(host)?;
    let bindings = bindings(host)?;
    let styles = styles(host)?;
    let passed = layers["passed"] == json!(true)
        && geometry["passed"] == json!(true)
        && styles["passed"] == json!(true)
        && bindings["passed"] == json!(true)
        && swaps["passed"] == json!(true)
        && components["passed"] == json!(true)
        && matching_sets["passed"] == json!(true)
        && structural_sets["passed"] == json!(true)
        && slots["passed"] == json!(true)
        && create_hash_equal
        && noop.steps.is_empty()
        && edit_ok
        && addition_ok
        && link_ok
        && link_noop.steps.is_empty();
    Ok(json!({
        "schema_version": 1,
        "profile": nuif_figcraft::PROFILE_NAME,
        "host_version": version,
        "create": {"plan_steps": plan.steps.len(), "canonical_hash_equal": create_hash_equal, "noop_plan_steps": noop.steps.len()},
        "host_edit": {"css_edits": synced.edits[0].len(), "matches_expected": edit_ok},
        "host_addition": {"remapped": inserted.remapped.len(), "passed": addition_ok},
        "link": {
            "linked_variables": link_report.linked_variables,
            "unmatched_tokens": link_report.unmatched_tokens.len(),
            "unmatched_host_variables": link_report.unmatched_host_variables.len(),
            "plan_steps": link_plan.steps.len(),
            "unmanaged_kept": unmanaged_kept,
            "passed": link_ok,
            "noop_plan_steps": link_noop.steps.len(),
        },
        "layers": layers,
        "stack_geometry": geometry,
        "components": components,
        "sets": matching_sets,
        "structural_sets": structural_sets,
        "slots": slots,
        "swaps": swaps,
        "bindings": bindings,
        "styles": styles,
        "passed": passed,
    }))
}

fn result_id(line: &Value) -> Option<String> {
    let id = &line["result"]["id"];
    id.as_u64()
        .map(|id| id.to_string())
        .or_else(|| id.as_str().map(str::to_owned))
}

fn node_snapshot(lines: &[Value]) -> NodeSnapshot {
    NodeSnapshot {
        roots: lines.iter().map(|line| line["result"].clone()).collect(),
    }
}

/// Layer scenario: identity writes, host edit, duplicate repair, and a
/// NUIF-side addition with reordering, all through the real CLI.
#[expect(
    clippy::too_many_lines,
    reason = "the native slot round trip shares one host file and fixture"
)]
fn slots(host: &Host) -> Result<Value, String> {
    use nuif_core::{InstanceState, ParameterValue};
    let message = |error: nuif_figcraft::AdapterError| error.to_string();
    let file = host.work.join("slots.figcraft");
    let script = [
        command(
            "node.create",
            json!({"type": "component", "name": "Card", "width": 100, "height": 64}),
        ),
        command(
            "node.create",
            json!({"type": "frame", "name": "Body", "width": 80, "height": 32,
            "parent": {"$step": 0}, "props": {"layout": "horizontal", "gap": 4}}),
        ),
        command(
            "node.create",
            json!({"type": "rectangle", "name": "Default content", "width": 25,
            "height": 10, "parent": {"$step": 1}}),
        ),
        command(
            "node.create",
            json!({"type": "component", "name": "Icon", "width": 12, "height": 12}),
        ),
        command(
            "node.create",
            json!({"type": "component", "name": "Tag", "width": 24, "height": 12}),
        ),
        command(
            "component.makeSlot",
            json!({"id": {"$step": 1}, "name": "Content",
            "preferred": [{"$step": 3}, {"$step": 4}]}),
        ),
        command(
            "instance.create",
            json!({"component": {"$step": 0}, "x": 140, "y": 0}),
        ),
        command("node.get", json!({"id": {"$step": 6}})),
    ];
    let built = host.run("slots-build.json", &script, None, &file)?;
    host.run(
        "slots-target-property.json",
        &[command(
            "component.addProperty",
            json!({
                "id": built[4]["result"]["id"], "name": "Tint", "type": "boolean", "default": true
            }),
        )],
        Some(&file),
        &file,
    )?;
    let ids = [
        built[0]["result"]["id"].clone(),
        built[1]["result"]["id"].clone(),
        built[3]["result"]["id"].clone(),
        built[4]["result"]["id"].clone(),
        built[6]["result"]["id"].clone(),
        built[7]["result"]["children"][0]["id"].clone(),
    ];
    let apply = |name: &str, mut steps: Vec<CommandStep>| -> Result<NodeSnapshot, String> {
        let after = steps.len();
        steps.extend(ids.iter().map(|id| command("node.get", json!({"id": id}))));
        let results = host.run(name, &steps, Some(&file), &file)?;
        Ok(node_snapshot(&results[after..]))
    };
    let snapshot = apply("slots-get.json", Vec::new())?;
    let original = import_nodes(&snapshot, &NodeCorrespondence::default()).map_err(message)?;
    let resolve = |index: usize| {
        original
            .correspondence
            .nodes
            .get(&ids[index].to_string())
            .copied()
            .ok_or("missing slot correspondence")
    };
    let instance = resolve(4)?;
    let mut edited = original.document.clone();
    edited
        .entities
        .get_mut(&instance)
        .ok_or("missing slot instance")?
        .authored
        .instance = Some(InstanceState {
        parameters: std::collections::BTreeMap::from([(
            "Content".to_owned(),
            ParameterValue::Slot(vec![resolve(2)?, resolve(3)?]),
        )]),
        overrides: Vec::new(),
    });
    let options = HostOptions::default();
    let insert =
        plan_nodes(&edited, &snapshot, &original.correspondence, &options).map_err(message)?;
    let filled = apply("slots-insert.json", insert.steps)?;
    let reread = import_nodes(&filled, &original.correspondence).map_err(message)?;
    let noop = plan_nodes(&edited, &filled, &reread.correspondence, &options).map_err(message)?;
    let reset = plan_nodes(
        &original.document,
        &filled,
        &reread.correspondence,
        &options,
    )
    .map_err(message)?;
    let restored = apply("slots-reset.json", reset.steps)?;
    let restored = import_nodes(&restored, &original.correspondence).map_err(message)?;
    let fills_match = reread.document == edited;
    let restored_defaults = restored.document == original.document;
    Ok(json!({
        "replacements_match": fills_match,
        "restored_defaults": restored_defaults,
        "noop_plan_steps": noop.steps.len(),
        "passed": fills_match && restored_defaults && noop.steps.is_empty()
    }))
}

fn stack_geometry(host: &Host) -> Result<Value, String> {
    let file = host.work.join("stack-geometry.figcraft");
    let mut build = vec![command(
        "node.create",
        json!({
            "type": "frame", "width": 100, "height": 64,
            "props": {
                "layout": "horizontal", "wrap": true, "gap": 8, "crossGap": 6,
                "mainAlign": "spaceAround", "crossAlign": "center", "padding": 4
            }
        }),
    )];
    for height in [10, 18, 10, 10] {
        build.push(command(
            "node.create",
            json!({
                "type": "rectangle", "parent": {"$step": 0}, "width": 35, "height": height,
                "props": {"stroke": "#111111", "strokeAlign": "inside", "strokeSides": [1, 2, 3, 4]}
            }),
        ));
    }
    build.push(command("node.get", json!({"id": {"$step": 0}})));
    let created = host.run("stack-geometry-build.json", &build, None, &file)?;
    let snapshot = node_snapshot(&created[5..]);
    let original = import_nodes(&snapshot, &NodeCorrespondence::default())
        .map_err(|error| format!("{error:?}"))?;
    let root = original.document.roots[0];
    let child = original.document.entities[&root].children[0];
    let options = HostOptions::default();

    let mut edited = original.document.clone();
    edited
        .entities
        .get_mut(&root)
        .ok_or("missing stack root")?
        .authored
        .layout
        .stack
        .main_align = nuif_core::MainAlign::SpaceBetween;
    edited
        .entities
        .get_mut(&child)
        .ok_or("missing stroked child")?
        .authored
        .visual
        .stroke
        .as_mut()
        .ok_or("missing stroke")?
        .sides = None;
    let plan = plan_nodes(&edited, &snapshot, &original.correspondence, &options)
        .map_err(|error| format!("{error:?}"))?;
    let mut steps = plan.steps.clone();
    steps.push(command(
        "node.get",
        json!({"id": created[0]["result"]["id"]}),
    ));
    let applied = host.run("stack-geometry-edit.json", &steps, Some(&file), &file)?;
    let after = node_snapshot(&applied[plan.steps.len()..]);
    let reread =
        import_nodes(&after, &original.correspondence).map_err(|error| format!("{error:?}"))?;
    let noop = plan_nodes(&edited, &after, &reread.correspondence, &options)
        .map_err(|error| format!("{error:?}"))?;

    let original_boxes = stack_geometry_boxes(&snapshot, &original)?;
    let edited_boxes = stack_geometry_boxes(&after, &reread)?;
    let boxes_match = original_boxes
        .iter()
        .chain(&edited_boxes)
        .all(|entry| entry["matches"] == true);
    let document_equal = reread.document == edited;
    Ok(json!({
        "initial_boxes": original_boxes,
        "edited_boxes": edited_boxes,
        "document_equal": document_equal,
        "noop_plan_steps": noop.steps.len(),
        "passed": boxes_match && document_equal && noop.steps.is_empty()
    }))
}

fn stack_geometry_boxes(
    snapshot: &NodeSnapshot,
    imported: &nuif_figcraft::ImportedNodes,
) -> Result<Vec<Value>, String> {
    let document = &imported.document;
    let context = nuif_layout::EvaluationContext::viewport(100.0, 64.0);
    let layout = nuif_layout::evaluate(document, &context);
    let children = snapshot.roots[0]["children"]
        .as_array()
        .ok_or("missing host children")?;
    children
        .iter()
        .map(|node| {
            let id = node["id"]
                .as_u64()
                .ok_or("missing host layer ID")?
                .to_string();
            let entity = imported
                .correspondence
                .nodes
                .get(&id)
                .ok_or("missing correspondence")?;
            let rect = layout.boxes.get(entity).ok_or("missing resolved box")?;
            let observed = [rect.x, rect.y, rect.width, rect.height];
            let host_box = &node["absoluteBounds"];
            let expected = ["x", "y", "width", "height"].map(|key| host_box[key].as_f64());
            let matches = expected.iter().zip(observed).all(|(expected, observed)| {
                expected.is_some_and(|expected| (expected - observed).abs() <= 0.01)
            });
            Ok(json!({"host": expected, "nuif": observed, "matches": matches}))
        })
        .collect()
}

#[expect(
    clippy::too_many_lines,
    reason = "the layer scenario steps share host state"
)]
fn layers(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("layers.figcraft");
    let build = vec![
        command(
            "node.create",
            json!({"type": "frame", "name": "Card", "width": 200, "height": 120}),
        ),
        command(
            "node.set",
            json!({"ids": [{"$step": 0}], "layout": "vertical", "gap": 8, "padding": [12, 16, 12, 16], "crossAlign": "center", "fills": ["#FFFFFF"]}),
        ),
        command(
            "node.create",
            json!({"type": "rectangle", "name": "Bar", "parent": {"$step": 0}, "width": 120, "height": 10}),
        ),
        command(
            "node.set",
            json!({"ids": [{"$step": 2}], "fills": ["#171717"], "sizingH": "fill"}),
        ),
        command(
            "node.create",
            json!({"type": "ellipse", "name": "Dot", "parent": {"$step": 0}, "width": 12, "height": 12}),
        ),
        command(
            "node.create",
            json!({"type": "text", "name": "Label", "parent": {"$step": 0}, "text": "Hello"}),
        ),
    ];
    let created_lines = host.run("layers-build.json", &build, None, &file)?;
    let card = result_id(&created_lines[0]).ok_or("no card id")?;
    let card_ref: Value = card
        .parse::<u64>()
        .map_or_else(|_| json!(card), |id| json!(id));
    let get = |id: &Value| command("node.get", json!({"id": id}));
    let options = HostOptions::default();

    let first = host.run("layers-get.json", &[get(&card_ref)], Some(&file), &file)?;
    let imported = import_nodes(&node_snapshot(&first), &NodeCorrespondence::default())
        .map_err(|e| error(&e))?;
    let identity = plan_nodes(
        &imported.document,
        &node_snapshot(&first),
        &imported.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let mut steps = identity.steps.clone();
    steps.push(get(&card_ref));
    let applied = host.run("layers-identity.json", &steps, Some(&file), &file)?;
    let after = node_snapshot(&applied[identity.steps.len()..]);
    let reread = import_nodes(&after, &NodeCorrespondence::default()).map_err(|e| error(&e))?;
    let identity_ok = reread.repaired.is_empty() && reread.document == imported.document;

    host.run(
        "layers-edit.json",
        &[command("node.set", json!({"ids": [card_ref], "gap": 12}))],
        Some(&file),
        &file,
    )?;
    let edited = host.run(
        "layers-edit-get.json",
        &[get(&card_ref)],
        Some(&file),
        &file,
    )?;
    let host_edit =
        import_nodes(&node_snapshot(&edited), &reread.correspondence).map_err(|e| error(&e))?;
    let mut expected = imported.document.clone();
    let card_entity = reread.correspondence.nodes[&card];
    expected
        .entities
        .get_mut(&card_entity)
        .ok_or("card entity")?
        .authored
        .layout
        .gap = 12.0;
    let edit_ok = host_edit.document == expected;

    let duplicated = host.run(
        "layers-duplicate.json",
        &[command("edit.duplicate", json!({"ids": [card_ref]}))],
        Some(&file),
        &file,
    )?;
    let copy = duplicated[0]["result"]["ids"][0].clone();
    let both = host.run(
        "layers-both.json",
        &[get(&card_ref), get(&copy)],
        Some(&file),
        &file,
    )?;
    let with_copy =
        import_nodes(&node_snapshot(&both), &host_edit.correspondence).map_err(|e| error(&e))?;
    let repair = plan_nodes(
        &with_copy.document,
        &node_snapshot(&both),
        &with_copy.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let mut steps = repair.steps.clone();
    steps.push(get(&card_ref));
    steps.push(get(&copy));
    let repaired = host.run("layers-repair.json", &steps, Some(&file), &file)?;
    let repaired_snapshot = node_snapshot(&repaired[repair.steps.len()..]);
    let clean =
        import_nodes(&repaired_snapshot, &NodeCorrespondence::default()).map_err(|e| error(&e))?;
    let duplicate_ok = with_copy.repaired.len() == 4
        && clean.repaired.is_empty()
        && clean.document == with_copy.document;

    let mut target = clean.document.clone();
    let footer = nuif_core::EntityId::new(0x00f0_07e7);
    let mut entity = nuif_core::Entity::new(
        footer,
        nuif_core::EntityKind::Shape(nuif_core::ShapeKind::Rectangle),
    );
    entity.name = Some("Footer".to_owned());
    entity.authored.width = nuif_core::SizeIntent::Fixed(40.0);
    entity.authored.height = nuif_core::SizeIntent::Fixed(4.0);
    target.entities.insert(footer, entity);
    let children = &mut target
        .entities
        .get_mut(&card_entity)
        .ok_or("card entity")?
        .children;
    children.insert(0, footer);
    let addition = plan_nodes(&target, &repaired_snapshot, &clean.correspondence, &options)
        .map_err(|e| error(&e))?;
    let mut steps = addition.steps.clone();
    steps.push(get(&card_ref));
    steps.push(get(&copy));
    let added = host.run("layers-add.json", &steps, Some(&file), &file)?;
    let results: Vec<Option<String>> = added[..addition.steps.len()]
        .iter()
        .map(result_id)
        .collect();
    let bound = bind_node_results(&addition, &results).map_err(|e| error(&e))?;
    let final_snapshot = node_snapshot(&added[addition.steps.len()..]);
    let final_import = import_nodes(&final_snapshot, &bound).map_err(|e| error(&e))?;
    let noop = plan_nodes(
        &target,
        &final_snapshot,
        &final_import.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let addition_ok = final_import.document == target && noop.steps.is_empty();

    // RFC 0017 text: restyle the captured label and create a wrapping caption
    // that reuses its linked face.
    let mut styled = target.clone();
    let label = styled
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some("Label"))
        .map(|entity| entity.id)
        .ok_or("label entity")?;
    let mut caption_text = {
        let text = styled
            .entities
            .get_mut(&label)
            .and_then(|entity| entity.authored.text.as_mut())
            .ok_or("label is not mapped as text")?;
        let original = text.clone();
        "Hi there".clone_into(&mut text.content);
        text.size = 14.0;
        text.style.line_height_rule = Some(nuif_core::LineHeightRule::Percent(150.0));
        text.style.letter_spacing = nuif_core::TextLength::Percent(-2.0);
        text.style.align = nuif_core::TextAlign::Center;
        text.style.color = Some(nuif_core::Color {
            space: nuif_core::ColorSpace::Srgb,
            red: 1.0,
            green: 0.0,
            blue: 0.0,
            alpha: 1.0,
        });
        original
    };
    "A longer caption that wraps".clone_into(&mut caption_text.content);
    caption_text.style.wrap = nuif_core::TextWrap::Word;
    let caption = nuif_core::EntityId::new(0x00ca_9710);
    let mut entity = nuif_core::Entity::new(caption, nuif_core::EntityKind::Text);
    entity.name = Some("Caption".to_owned());
    entity.authored.width = nuif_core::SizeIntent::Fixed(120.0);
    entity.authored.text = Some(caption_text);
    styled.entities.insert(caption, entity);
    styled
        .entities
        .get_mut(&card_entity)
        .ok_or("card entity")?
        .children
        .push(caption);
    let text_plan = plan_nodes(
        &styled,
        &final_snapshot,
        &final_import.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let mut steps = text_plan.steps.clone();
    steps.push(get(&card_ref));
    steps.push(get(&copy));
    let texted = host.run("layers-text.json", &steps, Some(&file), &file)?;
    let results: Vec<Option<String>> = texted[..text_plan.steps.len()]
        .iter()
        .map(result_id)
        .collect();
    let text_bound = bind_node_results(&text_plan, &results).map_err(|e| error(&e))?;
    let text_snapshot = node_snapshot(&texted[text_plan.steps.len()..]);
    let text_import = import_nodes(&text_snapshot, &text_bound).map_err(|e| error(&e))?;
    let text_noop = plan_nodes(
        &styled,
        &text_snapshot,
        &text_import.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let text_ok = text_import.document == styled && text_noop.steps.is_empty();

    // A right-angle rotation of a freeform layer, written as FigCraft's
    // counter-clockwise rotation about the centre and its rotated origin.
    let mut turned_target = styled.clone();
    let turned = nuif_core::EntityId::new(0x0007_0e9d);
    let mut entity = nuif_core::Entity::new(
        turned,
        nuif_core::EntityKind::Shape(nuif_core::ShapeKind::Rectangle),
    );
    entity.name = Some("Turned".to_owned());
    entity.authored.width = nuif_core::SizeIntent::Fixed(40.0);
    entity.authored.height = nuif_core::SizeIntent::Fixed(20.0);
    entity.authored.position = nuif_core::Point { x: 400.0, y: 300.0 };
    entity.authored.visual.rotation = -90.0;
    turned_target.entities.insert(turned, entity);
    turned_target.roots.push(turned);
    turned_target.normalize_schema_version();
    let turn_plan = plan_nodes(
        &turned_target,
        &text_snapshot,
        &text_import.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let turn_applied = host.run("layers-turn.json", &turn_plan.steps, Some(&file), &file)?;
    let turn_results: Vec<Option<String>> = turn_applied.iter().map(result_id).collect();
    let turn_bound = bind_node_results(&turn_plan, &turn_results).map_err(|e| error(&e))?;
    let turned_host = turn_bound
        .nodes
        .iter()
        .find(|(_, entity)| **entity == turned)
        .map(|(host, _)| host.clone())
        .ok_or("turned host id")?;
    let turned_ref = turned_host
        .parse::<u64>()
        .map_or_else(|_| json!(turned_host), |id| json!(id));
    let turned_lines = host.run(
        "layers-turn-get.json",
        &[get(&card_ref), get(&copy), get(&turned_ref)],
        Some(&file),
        &file,
    )?;
    let turned_snapshot = node_snapshot(&turned_lines);
    let turned_import = import_nodes(&turned_snapshot, &turn_bound).map_err(|e| error(&e))?;
    let turn_noop = plan_nodes(
        &turned_target,
        &turned_snapshot,
        &turned_import.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    let rotation_ok = turned_import.document == turned_target && turn_noop.steps.is_empty();

    Ok(json!({
        "identity_steps": identity.steps.len(),
        "identity_ok": identity_ok,
        "host_edit_ok": edit_ok,
        "duplicate_repaired": with_copy.repaired.len(),
        "duplicate_ok": duplicate_ok,
        "addition_steps": addition.steps.len(),
        "addition_ok": addition_ok,
        "text_steps": text_plan.steps.len(),
        "text_ok": text_ok,
        "text_noop_steps": text_noop.steps.len(),
        "rotation_ok": rotation_ok,
        "passed": identity_ok && edit_ok && duplicate_ok && addition_ok && text_ok && rotation_ok,
    }))
}

/// Component scenario (RFC 0018): a standalone component with bound boolean
/// and text properties and two instances, imported with the saved file's
/// bindings; identity writes; an instance property change and a new instance
/// planned from NUIF; each followed by an empty plan.
#[expect(
    clippy::too_many_lines,
    reason = "the component scenario steps share host state"
)]
fn components(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("components.figcraft");
    let mut script = vec![
        command(
            "node.create",
            json!({"type": "frame", "name": "Button", "width": 120, "height": 40, "props": {"layout": "horizontal", "gap": 4, "padding": [8, 16, 8, 16], "fills": ["#2255FF"], "sizingH": "hug", "sizingV": "hug"}}),
        ),
        command(
            "node.create",
            json!({"type": "text", "name": "Label", "parent": {"$step": 0}, "text": "Click", "props": {"fills": ["#FFFFFF"]}}),
        ),
        command(
            "node.create",
            json!({"type": "ellipse", "name": "Icon", "parent": {"$step": 0}, "width": 12, "height": 12}),
        ),
        command("component.create", json!({"ids": [{"$step": 0}]})),
        command(
            "component.addProperty",
            json!({"id": {"$step": 0}, "name": "Show icon", "type": "boolean", "layer": {"$step": 2}, "default": true}),
        ),
        command(
            "component.addProperty",
            json!({"id": {"$step": 0}, "name": "Text", "type": "text", "layer": {"$step": 1}}),
        ),
        command(
            "instance.create",
            json!({"component": {"$step": 0}, "x": 200, "y": 0}),
        ),
        command(
            "instance.setProperties",
            json!({"ids": [{"$step": 6}], "properties": {"Show icon": false, "Text": "Go"}}),
        ),
        command(
            "node.set",
            json!({"ids": [{"$step": 6}], "fills": ["#111111"], "opacity": 0.5}),
        ),
        command(
            "instance.create",
            json!({"component": {"$step": 0}, "x": 200, "y": 60}),
        ),
    ];
    let built = host.run("components-build.json", &script, None, &file)?;
    let ids: Vec<Value> = [0, 6, 9]
        .iter()
        .map(|step| built[*step]["result"]["id"].clone())
        .collect();
    script.clear();
    let get_all = |ids: &[Value]| -> Vec<CommandStep> {
        ids.iter()
            .map(|id| command("node.get", json!({"id": id})))
            .collect()
    };
    let saved = || -> Result<nuif_figcraft::SavedSupplement, String> {
        let bytes = std::fs::read(&file).map_err(|e| error(&e))?;
        read_saved_supplement(&bytes).map_err(|e| error(&e))
    };
    let mismatched = |report: &nuif_adapter::HostAdapterReport| {
        report
            .fidelity
            .iter()
            .filter(|entry| entry.pointer.ends_with("/children"))
            .count()
    };
    let options = HostOptions::default();

    let first = host.run("components-get.json", &get_all(&ids), Some(&file), &file)?;
    let supplement = saved()?;
    let imported = import_nodes_with(
        &node_snapshot(&first),
        &NodeCorrespondence::default(),
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let bindings = imported
        .document
        .entities
        .values()
        .filter(|entity| !entity.authored.bindings.is_empty())
        .count();
    let import_ok = bindings == 2 && mismatched(&imported.report) == 0;

    let identity = plan_nodes_with(
        &imported.document,
        &node_snapshot(&first),
        &imported.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = identity.steps.clone();
    steps.extend(get_all(&ids));
    let applied = host.run("components-identity.json", &steps, Some(&file), &file)?;
    let after = node_snapshot(&applied[identity.steps.len()..]);
    let supplement = saved()?;
    let reread = import_nodes_with(&after, &NodeCorrespondence::default(), Some(&supplement))
        .map_err(|e| error(&e))?;
    let identity_ok = reread.repaired.is_empty() && reread.document == imported.document;

    let mut target = reread.document.clone();
    let button = target
        .entities
        .values()
        .find(|entity| entity.kind == nuif_core::EntityKind::Component)
        .map(|entity| entity.id)
        .ok_or("component entity")?;
    let untouched = target
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, nuif_core::EntityKind::Instance { .. })
                && entity.authored.position.y.to_bits() == 60.0_f64.to_bits()
        })
        .map(|entity| entity.id)
        .ok_or("plain instance")?;
    target
        .entities
        .get_mut(&untouched)
        .ok_or("plain instance")?
        .authored
        .instance = Some(nuif_core::InstanceState {
        parameters: std::collections::BTreeMap::from([(
            "Text".to_owned(),
            nuif_core::ParameterValue::Text("Hi".to_owned()),
        )]),
        overrides: Vec::new(),
    });
    let third = nuif_core::EntityId::new(0x0007_4111);
    let mut instance =
        nuif_core::Entity::new(third, nuif_core::EntityKind::Instance { component: button });
    instance.name = Some("Third".to_owned());
    instance.authored.position = nuif_core::Point { x: 200.0, y: 120.0 };
    instance.authored.instance = Some(nuif_core::InstanceState {
        parameters: std::collections::BTreeMap::from([(
            "Show icon".to_owned(),
            nuif_core::ParameterValue::Boolean(false),
        )]),
        overrides: Vec::new(),
    });
    target.entities.insert(third, instance);
    target.roots.push(third);
    let edit = plan_nodes_with(
        &target,
        &after,
        &reread.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let applied = host.run("components-edit.json", &edit.steps, Some(&file), &file)?;
    let results: Vec<Option<String>> = applied.iter().map(result_id).collect();
    let bound = bind_node_results(&edit, &results).map_err(|e| error(&e))?;
    let third_host = bound
        .nodes
        .iter()
        .find(|(_, entity)| **entity == third)
        .map(|(host, _)| host.clone())
        .ok_or("third instance host id")?;
    let mut final_ids = ids.clone();
    final_ids.push(
        third_host
            .parse::<u64>()
            .map_or_else(|_| json!(third_host), |id| json!(id)),
    );
    let finished = host.run(
        "components-final.json",
        &get_all(&final_ids),
        Some(&file),
        &file,
    )?;
    let supplement = saved()?;
    let final_import = import_nodes_with(&node_snapshot(&finished), &bound, Some(&supplement))
        .map_err(|e| error(&e))?;
    let noop = plan_nodes_with(
        &target,
        &node_snapshot(&finished),
        &final_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let edit_ok = final_import.document == target
        && noop.steps.is_empty()
        && mismatched(&final_import.report) == 0;

    // Overrides: hide the icon of the untouched instance, restyle its label,
    // and reset the root overrides of the changed instance.
    let mut overridden = target.clone();
    let label = overridden
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some("Label"))
        .map(|entity| entity.id)
        .ok_or("label entity")?;
    let icon = overridden
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some("Icon"))
        .map(|entity| entity.id)
        .ok_or("icon entity")?;
    let mut text = overridden.entities[&label]
        .authored
        .text
        .clone()
        .ok_or("label text")?;
    "Styled".clone_into(&mut text.content);
    text.size = 14.0;
    let mut overrides = vec![
        nuif_core::Override {
            path: vec![icon],
            value: nuif_core::OverrideValue::Visible(false),
        },
        nuif_core::Override {
            path: vec![label],
            value: nuif_core::OverrideValue::Text(text),
        },
    ];
    nuif_core::sort_overrides(&mut overrides);
    if let Some(state) = overridden
        .entities
        .get_mut(&untouched)
        .and_then(|entity| entity.authored.instance.as_mut())
    {
        state.overrides = overrides;
    }
    let changed = overridden
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, nuif_core::EntityKind::Instance { .. })
                && entity.authored.position.y.to_bits() == 0.0_f64.to_bits()
        })
        .map(|entity| entity.id)
        .ok_or("changed instance")?;
    if let Some(state) = overridden
        .entities
        .get_mut(&changed)
        .and_then(|entity| entity.authored.instance.as_mut())
    {
        state.overrides.clear();
    }
    let override_plan = plan_nodes_with(
        &overridden,
        &node_snapshot(&finished),
        &final_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = override_plan.steps.clone();
    steps.extend(get_all(&final_ids));
    let applied = host.run("components-overrides.json", &steps, Some(&file), &file)?;
    let overridden_snapshot = node_snapshot(&applied[override_plan.steps.len()..]);
    let supplement = saved()?;
    let override_import = import_nodes_with(
        &overridden_snapshot,
        &final_import.correspondence,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let override_noop = plan_nodes_with(
        &overridden,
        &overridden_snapshot,
        &override_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let overrides_ok = override_import.document == overridden
        && override_noop.steps.is_empty()
        && mismatched(&override_import.report) == 0;

    // Definition: a new text default (the untouched instance follows it
    // explicitly) and a deleted boolean property with its binding.
    let mut redefined = overridden.clone();
    if let Some(definition) = redefined
        .entities
        .get_mut(&button)
        .and_then(|entity| entity.authored.component.as_mut())
    {
        definition
            .parameters
            .retain(|parameter| parameter.name != "Show icon");
        for parameter in &mut definition.parameters {
            if parameter.name == "Text" {
                parameter.kind = nuif_core::ParameterKind::Text {
                    default: "Press".to_owned(),
                };
            }
        }
    }
    // The main's bound text follows the default on the host as well.
    let bound_label = redefined
        .entities
        .get_mut(&label)
        .and_then(|entity| entity.authored.text.as_mut())
        .ok_or("bound label")?;
    "Press".clone_into(&mut bound_label.content);
    if let Some(entity) = redefined.entities.get_mut(&icon) {
        entity.authored.bindings.clear();
    }
    for entity in redefined.entities.values_mut() {
        if let Some(state) = entity.authored.instance.as_mut() {
            state.parameters.remove("Show icon");
        }
        if entity
            .authored
            .instance
            .as_ref()
            .is_some_and(|state| state == &nuif_core::InstanceState::default())
        {
            entity.authored.instance = None;
        }
    }
    let definition_plan = plan_nodes_with(
        &redefined,
        &overridden_snapshot,
        &override_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = definition_plan.steps.clone();
    steps.extend(get_all(&final_ids));
    let applied = host.run("components-definition.json", &steps, Some(&file), &file)?;
    let redefined_snapshot = node_snapshot(&applied[definition_plan.steps.len()..]);
    let supplement = saved()?;
    let definition_import = import_nodes_with(
        &redefined_snapshot,
        &override_import.correspondence,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let definition_noop = plan_nodes_with(
        &redefined,
        &redefined_snapshot,
        &definition_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let definition_ok = definition_import.document == redefined
        && definition_noop.steps.is_empty()
        && mismatched(&definition_import.report) == 0;

    Ok(json!({
        "definition_steps": definition_plan.steps.len(),
        "definition_ok": definition_ok,
        "definition_mismatches": mismatched(&definition_import.report),
        "override_steps": override_plan.steps.len(),
        "overrides_ok": overrides_ok,
        "bindings": bindings,
        "import_ok": import_ok,
        "identity_steps": identity.steps.len(),
        "identity_ok": identity_ok,
        "edit_steps": edit.steps.len(),
        "edit_ok": edit_ok,
        "noop_steps": noop.steps.len(),
        "passed": import_ok && identity_ok && edit_ok && overrides_ok && definition_ok,
    }))
}

/// Component-set scenario (RFC 0018 variants): a set with `Size=Small` and
/// `Size=Large` variants imported as one component; a default instance
/// switched to `Large` and a new `Large` instance created from NUIF; each
/// re-read equal with an empty plan and the expansion equal to the host.
#[expect(
    clippy::too_many_lines,
    reason = "the set scenario steps share host state"
)]
fn sets(host: &Host, structural: bool) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("sets.figcraft");
    let script = vec![
        command(
            "node.create",
            json!({"type": "frame", "name": "Button", "width": 120, "height": 40, "props": {"layout": "horizontal", "gap": 4, "padding": [8, 16, 8, 16], "fills": ["#2255FF"], "sizingH": "hug", "sizingV": "hug"}}),
        ),
        command(
            "node.create",
            json!({"type": "text", "name": "Label", "parent": {"$step": 0}, "text": "Click", "props": {"fills": ["#FFFFFF"]}}),
        ),
        command(
            "node.create",
            json!({"type": "ellipse", "name": "Icon", "parent": {"$step": 0}, "width": 12, "height": 12}),
        ),
        command("component.create", json!({"ids": [{"$step": 0}]})),
        command(
            "component.addProperty",
            json!({"id": {"$step": 0}, "name": "Text", "type": "text", "layer": {"$step": 1}}),
        ),
        command(
            "component.addProperty",
            json!({"id": {"$step": 0}, "name": "Size", "type": "variant", "default": "Small"}),
        ),
        command(
            "component.addVariant",
            json!({"id": {"$step": 0}, "property": "Size", "value": "Large"}),
        ),
    ];
    let built = host.run("sets-build.json", &script, None, &file)?;
    let small = built[0]["result"]["id"].clone();
    let set = built[5]["result"]["id"].clone();
    let large = built[6]["result"]["id"].clone();
    if structural {
        host.run(
            "sets-structural-child.json",
            &[command(
                "node.create",
                json!({
                    "type": "rectangle", "parent": large, "name": "Large-only badge",
                    "width": 15, "height": 10
                }),
            )],
            Some(&file),
            &file,
        )?;
    }
    let large_node = host.run(
        "sets-variant.json",
        &[command("node.get", json!({"id": large}))],
        Some(&file),
        &file,
    )?;
    let large_label = large_node[0]["result"]["children"][0]["id"].clone();
    let styled = host.run(
        "sets-style.json",
        &[
            command(
                "node.set",
                json!({
                    "ids": [large], "padding": [12, 24, 12, 24], "wrap": true,
                    "mainAlign": "spaceBetween", "crossGap": 6,
                    "stroke": "#111111", "strokeAlign": "outside", "strokeSides": [1, 2, 3, 4]
                }),
            ),
            command("node.set", json!({"ids": [large_label], "fontSize": 16})),
            command(
                "instance.create",
                json!({"component": set, "x": 300, "y": 0}),
            ),
            command(
                "instance.setProperties",
                json!({"ids": [{"$step": 2}], "properties": {"Size": "Large", "Text": "Go"}}),
            ),
            command(
                "instance.create",
                json!({"component": set, "x": 300, "y": 80}),
            ),
        ],
        Some(&file),
        &file,
    )?;
    let ids = vec![
        set.clone(),
        small,
        large,
        styled[2]["result"]["id"].clone(),
        styled[4]["result"]["id"].clone(),
    ];
    let get_all = |ids: &[Value]| -> Vec<CommandStep> {
        ids.iter()
            .map(|id| command("node.get", json!({"id": id})))
            .collect()
    };
    let saved = || -> Result<nuif_figcraft::SavedSupplement, String> {
        let bytes = std::fs::read(&file).map_err(|e| error(&e))?;
        read_saved_supplement(&bytes).map_err(|e| error(&e))
    };
    let mismatched = |report: &nuif_adapter::HostAdapterReport| {
        report
            .fidelity
            .iter()
            .filter(|entry| {
                entry.pointer.ends_with("/children")
                    && matches!(entry.status, nuif_core::Fidelity::Approximated { .. })
            })
            .count()
    };
    let options = HostOptions::default();
    let first = host.run("sets-get.json", &get_all(&ids), Some(&file), &file)?;
    let supplement = saved()?;
    let imported = import_nodes_with(
        &node_snapshot(&first),
        &NodeCorrespondence::default(),
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let variants = imported
        .document
        .entities
        .values()
        .find_map(|entity| entity.authored.component.as_ref())
        .map_or(0, |definition| definition.variants.len());
    let geometry_ok = imported.document.entities.values()
        .find_map(|entity| entity.authored.component.as_ref())
        .and_then(|definition| definition.variants.first())
        .is_some_and(|variant| {
            if structural {
                return variant.alternate_tree.and_then(|id| imported.document.entities.get(&id))
                    .is_some_and(|branch| branch.children.len() == 3
                        && branch.authored.layout.stack.main_align == nuif_core::MainAlign::SpaceBetween
                        && branch.authored.visual.stroke.is_some_and(|stroke| stroke.sides.is_some()));
            }
            variant.overrides.iter().any(|item| matches!(&item.value,
                nuif_core::OverrideValue::Layout(layout)
                    if layout.stack.main_align == nuif_core::MainAlign::SpaceBetween
                        && layout.stack.wrap == Some(nuif_core::StackWrap { cross_gap: 6.0, distribute_lines: false })
            )) && variant.overrides.iter().any(|item| matches!(item.value,
                nuif_core::OverrideValue::Stroke(Some(stroke))
                    if stroke.sides == Some(nuif_core::Edges { top: 1.0, right: 2.0, bottom: 3.0, left: 4.0 })
            ))
        });
    let import_ok = variants == 1 && geometry_ok && mismatched(&imported.report) == 0;

    let identity = plan_nodes_with(
        &imported.document,
        &node_snapshot(&first),
        &imported.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = identity.steps.clone();
    steps.extend(get_all(&ids));
    let applied = host.run("sets-identity.json", &steps, Some(&file), &file)?;
    let after = node_snapshot(&applied[identity.steps.len()..]);
    let supplement = saved()?;
    let reread = import_nodes_with(&after, &NodeCorrespondence::default(), Some(&supplement))
        .map_err(|e| error(&e))?;
    let identity_ok = reread.repaired.is_empty() && reread.document == imported.document;

    let mut target = reread.document.clone();
    let component = target
        .entities
        .values()
        .find(|entity| entity.kind == nuif_core::EntityKind::Component)
        .map(|entity| entity.id)
        .ok_or("component entity")?;
    let default_instance = target
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, nuif_core::EntityKind::Instance { .. })
                && entity.authored.position.y.to_bits() == 80.0_f64.to_bits()
        })
        .map(|entity| entity.id)
        .ok_or("default instance")?;
    let large_state = nuif_core::InstanceState {
        parameters: std::collections::BTreeMap::from([(
            "Size".to_owned(),
            nuif_core::ParameterValue::Enum("Large".to_owned()),
        )]),
        overrides: Vec::new(),
    };
    target
        .entities
        .get_mut(&default_instance)
        .ok_or("default instance")?
        .authored
        .instance = Some(large_state.clone());
    let added = nuif_core::EntityId::new(0x0005_e700);
    let mut instance = nuif_core::Entity::new(added, nuif_core::EntityKind::Instance { component });
    instance.name = Some("Button".to_owned());
    instance.authored.position = nuif_core::Point { x: 300.0, y: 160.0 };
    instance.authored.instance = Some(large_state);
    target.entities.insert(added, instance);
    target.roots.push(added);
    let edit = plan_nodes_with(
        &target,
        &after,
        &reread.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let applied = host.run("sets-edit.json", &edit.steps, Some(&file), &file)?;
    let results: Vec<Option<String>> = applied.iter().map(result_id).collect();
    let bound = bind_node_results(&edit, &results).map_err(|e| error(&e))?;
    let added_host = bound
        .nodes
        .iter()
        .find(|(_, entity)| **entity == added)
        .map(|(host, _)| host.clone())
        .ok_or("added instance host id")?;
    let mut final_ids = ids.clone();
    final_ids.push(
        added_host
            .parse::<u64>()
            .map_or_else(|_| json!(added_host), |id| json!(id)),
    );
    let finished = host.run("sets-final.json", &get_all(&final_ids), Some(&file), &file)?;
    let supplement = saved()?;
    let final_import = import_nodes_with(&node_snapshot(&finished), &bound, Some(&supplement))
        .map_err(|e| error(&e))?;
    let noop = plan_nodes_with(
        &target,
        &node_snapshot(&finished),
        &final_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let edit_ok = final_import.document == target
        && noop.steps.is_empty()
        && mismatched(&final_import.report) == 0;
    Ok(json!({
        "variants": variants,
        "import_ok": import_ok,
        "geometry_overrides": geometry_ok,
        "identity_ok": identity_ok,
        "edit_steps": edit.steps.len(),
        "edit_ok": edit_ok,
        "noop_steps": noop.steps.len(),
        "passed": import_ok && identity_ok && edit_ok,
    }))
}

/// Instance-swap scenario: a card component whose nested badge instance
/// follows an instance-swap property; an instance of it is swapped to
/// another component from NUIF and re-read equal with an empty plan.
#[expect(
    clippy::too_many_lines,
    reason = "the swap scenario steps share host state"
)]
fn swaps(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("swaps.figcraft");
    let script = vec![
        command(
            "node.create",
            json!({"type": "ellipse", "name": "Dot", "width": 10, "height": 10, "props": {"fills": ["#FF0000"]}}),
        ),
        command("component.create", json!({"ids": [{"$step": 0}]})),
        command(
            "node.create",
            json!({"type": "rectangle", "name": "Square", "width": 10, "height": 10, "x": 40, "props": {"fills": ["#00AA00"]}}),
        ),
        command("component.create", json!({"ids": [{"$step": 2}]})),
        command(
            "node.create",
            json!({"type": "frame", "name": "Card", "width": 120, "height": 40, "y": 100, "props": {"layout": "horizontal", "gap": 4, "padding": [8, 8, 8, 8], "fills": ["#FFFFFF"], "sizingV": "hug"}}),
        ),
        command(
            "instance.create",
            json!({"component": {"$step": 1}, "parent": {"$step": 4}}),
        ),
        command("component.create", json!({"ids": [{"$step": 4}]})),
        command(
            "component.addProperty",
            json!({"id": {"$step": 6}, "name": "Badge", "type": "instanceSwap", "layer": {"$step": 5}}),
        ),
        command(
            "instance.create",
            json!({"component": {"$step": 6}, "x": 200, "y": 100}),
        ),
    ];
    let built = host.run("swaps-build.json", &script, None, &file)?;
    let ids: Vec<Value> = [1, 3, 6, 8]
        .iter()
        .map(|step| built[*step]["result"]["id"].clone())
        .collect();
    let get_all = |ids: &[Value]| -> Vec<CommandStep> {
        ids.iter()
            .map(|id| command("node.get", json!({"id": id})))
            .collect()
    };
    let saved = || -> Result<nuif_figcraft::SavedSupplement, String> {
        let bytes = std::fs::read(&file).map_err(|e| error(&e))?;
        read_saved_supplement(&bytes).map_err(|e| error(&e))
    };
    let options = HostOptions::default();
    let first = host.run("swaps-get.json", &get_all(&ids), Some(&file), &file)?;
    let supplement = saved()?;
    let imported = import_nodes_with(
        &node_snapshot(&first),
        &NodeCorrespondence::default(),
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let identity = plan_nodes_with(
        &imported.document,
        &node_snapshot(&first),
        &imported.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = identity.steps.clone();
    steps.extend(get_all(&ids));
    let applied = host.run("swaps-identity.json", &steps, Some(&file), &file)?;
    let after = node_snapshot(&applied[identity.steps.len()..]);
    let reread = import_nodes_with(&after, &NodeCorrespondence::default(), Some(&saved()?))
        .map_err(|e| error(&e))?;
    let identity_ok = reread.repaired.is_empty() && reread.document == imported.document;

    let mut target = reread.document.clone();
    let square = target
        .entities
        .values()
        .find(|entity| {
            entity.kind == nuif_core::EntityKind::Component
                && entity.name.as_deref() == Some("Square")
        })
        .map(|entity| entity.id)
        .ok_or("square component")?;
    let instance = target
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, nuif_core::EntityKind::Instance { .. })
                && entity.authored.position.x.to_bits() == 200.0_f64.to_bits()
        })
        .map(|entity| entity.id)
        .ok_or("card instance")?;
    target
        .entities
        .get_mut(&instance)
        .ok_or("card instance")?
        .authored
        .instance = Some(nuif_core::InstanceState {
        parameters: std::collections::BTreeMap::from([(
            "Badge".to_owned(),
            nuif_core::ParameterValue::Component(square),
        )]),
        overrides: Vec::new(),
    });
    let supplement = saved()?;
    let swap = plan_nodes_with(
        &target,
        &after,
        &reread.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let mut steps = swap.steps.clone();
    steps.extend(get_all(&ids));
    let applied = host.run("swaps-edit.json", &steps, Some(&file), &file)?;
    let swapped = node_snapshot(&applied[swap.steps.len()..]);
    let final_import = import_nodes_with(&swapped, &reread.correspondence, Some(&saved()?))
        .map_err(|e| error(&e))?;
    let noop = plan_nodes_with(
        &target,
        &swapped,
        &final_import.correspondence,
        &options,
        Some(&supplement),
    )
    .map_err(|e| error(&e))?;
    let nested_main =
        applied[swap.steps.len() + 3]["result"]["children"][0]["mainComponent"].clone();
    let swap_ok = final_import.document == target && noop.steps.is_empty() && nested_main == ids[1];
    Ok(json!({
        "identity_ok": identity_ok,
        "swap_steps": swap.steps.len(),
        "swap_ok": swap_ok,
        "passed": identity_ok && swap_ok,
    }))
}

/// Variable-binding scenario (RFC 0019): a themed card bound to colour and
/// number variables and a swatch in a frame with an explicit Dark mode,
/// imported with the saved file's modes; the card's fill is rebound and its
/// top padding rewritten (rebinding its horizontal padding), and a bound
/// rectangle is created; then re-read equal with an empty plan.
#[expect(
    clippy::too_many_lines,
    reason = "the binding scenario steps share host state"
)]
fn bindings(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("bindings.figcraft");
    let script = vec![
        command(
            "variable.createCollection",
            json!({"name": "Theme", "modes": ["Light", "Dark"]}),
        ),
        command(
            "variable.create",
            json!({"collection": {"$step": 0}, "name": "surface", "type": "color", "values": {"Light": "#FFFFFF", "Dark": "#171717"}}),
        ),
        command(
            "variable.create",
            json!({"collection": {"$step": 0}, "name": "ink", "type": "color", "values": {"Light": "#111111", "Dark": "#EEEEEE"}}),
        ),
        command(
            "variable.create",
            json!({"collection": {"$step": 0}, "name": "space", "type": "number", "value": 8}),
        ),
        command(
            "node.create",
            json!({"type": "frame", "name": "Card", "width": 160, "height": 60, "props": {"layout": "vertical", "sizingV": "hug"}}),
        ),
        command(
            "variable.bind",
            json!({"ids": [{"$step": 4}], "field": "fill", "variable": {"$step": 1}}),
        ),
        command(
            "variable.bind",
            json!({"ids": [{"$step": 4}], "field": "paddingHorizontal", "variable": {"$step": 3}}),
        ),
        command(
            "node.create",
            json!({"type": "frame", "name": "Dark", "x": 200, "width": 100, "height": 60}),
        ),
        command(
            "variable.setMode",
            json!({"ids": [{"$step": 7}], "collection": {"$step": 0}, "mode": "Dark"}),
        ),
        command(
            "node.create",
            json!({"type": "rectangle", "name": "Swatch", "parent": {"$step": 7}, "width": 20, "height": 20}),
        ),
        command(
            "variable.bind",
            json!({"ids": [{"$step": 9}], "field": "fill", "variable": {"$step": 1}}),
        ),
    ];
    let built = host.run("bindings-build.json", &script, None, &file)?;
    let ids: Vec<Value> = [4, 7]
        .iter()
        .map(|step| built[*step]["result"]["id"].clone())
        .collect();
    let read = |name: &str, extra: &[Value]| -> Result<(NodeSnapshot, VariablesSnapshot), String> {
        let mut steps: Vec<CommandStep> = ids
            .iter()
            .chain(extra)
            .map(|id| command("node.get", json!({"id": id})))
            .collect();
        steps.push(command("variable.list", json!({})));
        let lines = host.run(name, &steps, Some(&file), &file)?;
        let (last, nodes) = lines.split_last().ok_or("no lines")?;
        Ok((node_snapshot(nodes), snapshot_from(last)?))
    };
    let saved = || -> Result<nuif_figcraft::SavedSupplement, String> {
        let bytes = std::fs::read(&file).map_err(|e| error(&e))?;
        read_saved_supplement(&bytes).map_err(|e| error(&e))
    };
    let context_for = |variables: &VariablesSnapshot,
                       correspondence: &VariablesCorrespondence|
     -> Result<nuif_figcraft::VariablesContext, String> {
        let imported = import_snapshot_with(variables, correspondence, &HostOptions::default())
            .map_err(|e| error(&e))?;
        Ok(nuif_figcraft::VariablesContext {
            tokens: imported.document,
            correspondence: imported.correspondence,
        })
    };
    let options = HostOptions::default();
    let (nodes, variables) = read("bindings-get.json", &[])?;
    let variables_context = context_for(&variables, &VariablesCorrespondence::default())?;
    let supplement = saved()?;
    let context = nuif_figcraft::NodeContext {
        supplement: Some(&supplement),
        variables: Some(&variables_context),
    };
    let imported = nuif_figcraft::import_nodes_in(&nodes, &NodeCorrespondence::default(), context)
        .map_err(|e| error(&e))?;
    let bound = imported
        .document
        .entities
        .values()
        .map(|entity| entity.authored.token_bindings.len())
        .sum::<usize>();
    let approximated = imported
        .report
        .fidelity
        .iter()
        .filter(|entry| entry.pointer.contains("boundVariables"))
        .count();
    let import_ok = bound == 4 && approximated == 0;

    let identity = nuif_figcraft::plan_nodes_in(
        &imported.document,
        &nodes,
        &imported.correspondence,
        &options,
        context,
    )
    .map_err(|e| error(&e))?;
    host.run(
        "bindings-identity.json",
        &identity.steps,
        Some(&file),
        &file,
    )?;
    let (after, variables) = read("bindings-after.json", &[])?;
    let variables_context = context_for(&variables, &variables_context.correspondence)?;
    let supplement = saved()?;
    let context = nuif_figcraft::NodeContext {
        supplement: Some(&supplement),
        variables: Some(&variables_context),
    };
    let reread = nuif_figcraft::import_nodes_in(&after, &NodeCorrespondence::default(), context)
        .map_err(|e| error(&e))?;
    let identity_ok = reread.repaired.is_empty() && reread.document == imported.document;

    let mut target = reread.document.clone();
    let token = |name: &str| {
        target
            .tokens
            .values()
            .find(|token| token.name == name)
            .map(|token| token.id)
    };
    let (ink, surface) = (
        token("ink").ok_or("ink")?,
        token("surface").ok_or("surface")?,
    );
    let card = target
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some("Card"))
        .map(|entity| entity.id)
        .ok_or("card")?;
    if let Some(entity) = target.entities.get_mut(&card) {
        entity
            .authored
            .token_bindings
            .insert(nuif_core::BoundProperty::Fill, ink);
        entity.authored.layout.padding.top = 4.0;
    }
    let chip = nuif_core::EntityId::new(0x00c4_1900);
    let mut entity = nuif_core::Entity::new(
        chip,
        nuif_core::EntityKind::Shape(nuif_core::ShapeKind::Rectangle),
    );
    entity.name = Some("Chip".to_owned());
    entity.authored.position = nuif_core::Point { x: 0.0, y: 200.0 };
    entity.authored.width = nuif_core::SizeIntent::Fixed(12.0);
    entity.authored.height = nuif_core::SizeIntent::Fixed(12.0);
    entity
        .authored
        .token_bindings
        .insert(nuif_core::BoundProperty::Fill, surface);
    target.entities.insert(chip, entity);
    target.roots.push(chip);
    target.refresh_token_bindings();
    target.normalize_schema_version();
    let edit =
        nuif_figcraft::plan_nodes_in(&target, &after, &reread.correspondence, &options, context)
            .map_err(|e| error(&e))?;
    let applied = host.run("bindings-edit.json", &edit.steps, Some(&file), &file)?;
    let results: Vec<Option<String>> = applied.iter().map(result_id).collect();
    let bound_correspondence = bind_node_results(&edit, &results).map_err(|e| error(&e))?;
    let chip_host = bound_correspondence
        .nodes
        .iter()
        .find(|(_, entity)| **entity == chip)
        .map(|(host, _)| host.clone())
        .ok_or("chip host id")?;
    let chip_ref = chip_host
        .parse::<u64>()
        .map_or_else(|_| json!(chip_host), |id| json!(id));
    let (finished, variables) = read("bindings-final.json", &[chip_ref])?;
    let variables_context = context_for(&variables, &variables_context.correspondence)?;
    let supplement = saved()?;
    let context = nuif_figcraft::NodeContext {
        supplement: Some(&supplement),
        variables: Some(&variables_context),
    };
    let final_import = nuif_figcraft::import_nodes_in(&finished, &bound_correspondence, context)
        .map_err(|e| error(&e))?;
    let noop = nuif_figcraft::plan_nodes_in(
        &target,
        &finished,
        &final_import.correspondence,
        &options,
        context,
    )
    .map_err(|e| error(&e))?;
    let edit_ok = final_import.document == target && noop.steps.is_empty();
    Ok(json!({
        "bound_properties": bound,
        "import_ok": import_ok,
        "identity_ok": identity_ok,
        "edit_steps": edit.steps.len(),
        "edit_ok": edit_ok,
        "noop_steps": noop.steps.len(),
        "passed": import_ok && identity_ok && edit_ok,
    }))
}

/// Named-style scenario: a text with a named text style imports with its
/// style kept; its characters change and the style still covers the text.
fn styles(host: &Host) -> Result<Value, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let file = host.work.join("styles.figcraft");
    let script = vec![
        command(
            "node.create",
            json!({"type": "text", "name": "Proto", "text": "x", "x": 400, "props": {"fontSize": 20, "lineHeight": 28}}),
        ),
        command(
            "style.create",
            json!({"type": "text", "name": "Heading", "from": {"$step": 0}}),
        ),
        command(
            "node.create",
            json!({"type": "frame", "name": "Card", "width": 200, "height": 80, "props": {"layout": "vertical", "sizingV": "hug"}}),
        ),
        command(
            "node.create",
            json!({"type": "text", "name": "Title", "parent": {"$step": 2}, "text": "Styled title"}),
        ),
        command(
            "style.apply",
            json!({"ids": [{"$step": 3}], "style": {"$step": 1}}),
        ),
    ];
    let built = host.run("styles-build.json", &script, None, &file)?;
    let card = built[2]["result"]["id"].clone();
    let get = || vec![command("node.get", json!({"id": card}))];
    let options = HostOptions::default();
    let first = node_snapshot(&host.run("styles-get.json", &get(), Some(&file), &file)?);
    let imported = import_nodes(&first, &NodeCorrespondence::default()).map_err(|e| error(&e))?;
    let styled = imported.document.entities.values().any(|entity| {
        entity
            .extensions
            .0
            .contains_key(nuif_figcraft::STYLES_NAMESPACE)
    });
    let identity = plan_nodes(
        &imported.document,
        &first,
        &imported.correspondence,
        &options,
    )
    .map_err(|e| error(&e))?;
    host.run("styles-identity.json", &identity.steps, Some(&file), &file)?;
    let after = node_snapshot(&host.run("styles-after.json", &get(), Some(&file), &file)?);
    let reread = import_nodes(&after, &NodeCorrespondence::default()).map_err(|e| error(&e))?;
    let mut target = reread.document.clone();
    let title = target
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some("Title"))
        .map(|entity| entity.id)
        .ok_or("title")?;
    if let Some(text) = target
        .entities
        .get_mut(&title)
        .and_then(|entity| entity.authored.text.as_mut())
    {
        "A longer styled title".clone_into(&mut text.content);
    }
    let edit =
        plan_nodes(&target, &after, &reread.correspondence, &options).map_err(|e| error(&e))?;
    host.run("styles-edit.json", &edit.steps, Some(&file), &file)?;
    let finished = node_snapshot(&host.run("styles-final.json", &get(), Some(&file), &file)?);
    let final_import = import_nodes(&finished, &reread.correspondence).map_err(|e| error(&e))?;
    let noop = plan_nodes(&target, &finished, &final_import.correspondence, &options)
        .map_err(|e| error(&e))?;
    let edit_ok = final_import.document == target && noop.steps.is_empty();
    Ok(json!({
        "styled": styled,
        "edit_steps": edit.steps.len(),
        "edit_ok": edit_ok,
        "passed": styled && edit_ok,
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

#[cfg(test)]
mod tests {
    use super::{Host, command, json};
    use std::path::Path;

    #[test]
    fn only_a_same_file_edit_uses_in_place() {
        let host = Host {
            cli: "figcraft-cli".into(),
            work: "work".into(),
        };
        let file = Path::new("work/input.figcraft");
        let copy = Path::new("work/copy.figcraft");
        for (input, output, edit, writes, in_place) in [
            (None, file, true, true, false),
            (Some(file), file, false, false, false),
            (Some(file), copy, true, true, false),
            (Some(file), file, true, true, true),
        ] {
            let mut steps = vec![
                command("variable.list", json!({})),
                command("node.get", json!({"id": 2})),
            ];
            if edit {
                steps.push(command("node.set", json!({"id":2,"name":"Heading"})));
            }
            let process = host.invocation(Path::new("work/run.json"), &steps, input, output);
            let args = process.get_args().collect::<Vec<_>>();
            let has = |flag: &str| args.iter().any(|arg| *arg == flag);
            assert_eq!(has("--in"), input.is_some());
            assert!(has("--automation-read-root"));
            assert_eq!(has("--out"), writes);
            assert_eq!(has("--strict"), writes);
            assert_eq!(has("--automation-write-root"), writes);
            assert_eq!(has("--in-place"), in_place);
        }
    }

    #[test]
    fn readback_requires_one_successful_reply_for_each_command_in_order() {
        let steps = [
            command("node.get", json!({})),
            command("variable.list", json!({})),
        ];
        let first = json!({"step":0,"ok":true,"command":"node.get","result":{}});
        let last = json!({"step":1,"ok":true,"command":"variable.list","result":{}});
        let parse = |text: &str| Host::replies("read.json", &steps, text.as_bytes());
        assert_eq!(
            parse(&format!(
                "{first}
{last}"
            ))
            .unwrap()
            .len(),
            2
        );
        for bad in [
            first.to_string(),
            format!(
                "{last}
{first}"
            ),
            format!(
                "{first}
{last}
{last}"
            ),
            format!(
                "{first}
{}",
                json!({"step":1,"ok":false,"command":"variable.list"})
            ),
            format!(
                "{first}
{}",
                json!({"step":1,"ok":true,"command":"node.get"})
            ),
            format!(
                "{first}
invalid"
            ),
        ] {
            assert!(parse(&bad).is_err());
        }
    }
}
