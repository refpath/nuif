use super::*;
use nuif_css_tokens::{CssTokenProfile, ModeScope};
use serde_json::json;

const FIXTURE: &str = include_str!("../../../adapters/figcraft/fixtures/variables-list.json");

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

fn css_profile() -> CssTokenProfile {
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
        root_font_size_px: None,
        string_tokens: Vec::new(),
    }
}

fn byte(value: u8) -> f64 {
    f64::from(value) / 255.0
}

fn token_named<'a>(document: &'a Document, name: &str) -> &'a Token {
    document
        .tokens
        .values()
        .find(|token| token.name == name)
        .unwrap_or_else(|| panic!("token {name}"))
}

fn identity_results(plan: &VariablesPlan) -> Vec<Option<String>> {
    let created: BTreeMap<usize, &String> =
        plan.created.iter().map(|(step, id)| (*step, id)).collect();
    (0..plan.steps.len())
        .map(|step| created.get(&step).map(|id| (*id).clone()))
        .collect()
}

#[test]
fn stored_f32_values_have_exact_canonical_reals() {
    assert_eq!(
        canonical_component(host_f32(byte(23))).to_bits(),
        byte(23).to_bits()
    );
    assert_eq!(canonical_component(0.5_f32).to_bits(), 0.5_f64.to_bits());
    assert_eq!(canonical_number(0.1_f32).to_bits(), 0.1_f64.to_bits());
    assert!(representable_component(byte(200)));
    assert!(!representable_component(0.123_456_789_012_f64));
}

#[test]
fn captured_cli_snapshot_imports_with_independent_expected_values() {
    let snapshot = parse_snapshot(FIXTURE.as_bytes()).unwrap();
    let imported = import_snapshot(&snapshot, &VariablesCorrespondence::default()).unwrap();
    let document = &imported.document;
    assert_eq!(document.schema_version, 2);
    assert_eq!(document.tokens.len(), 5);
    assert_eq!(
        token_named(document, "ink").value,
        srgb_color_value(byte(23), byte(23), byte(23), 1.0)
    );
    let collection = document.token_collections.values().next().unwrap();
    let dark = collection.modes[1].id;
    let ink = token_named(document, "ink").id;
    assert_eq!(
        collection.tokens[&ink].mode_values[&dark],
        srgb_color_value(byte(245), byte(245), byte(245), 0.5)
    );
    let radius = token_named(document, "radius-md").id;
    assert_eq!(collection.tokens[&radius].token_type, TokenType::Dimension);
    assert_eq!(collection.tokens[&radius].mode_values.len(), 0);
    let leading = token_named(document, "leading").id;
    assert_eq!(collection.tokens[&leading].token_type, TokenType::Number);
    assert_eq!(
        token_named(document, "leading").value,
        PropertyValue::Real(1.5)
    );
    let accent = token_named(document, "accent");
    assert_eq!(accent.value, PropertyValue::Token(ink));

    let unsupported: Vec<&str> = imported
        .report
        .fidelity
        .iter()
        .filter(|entry| matches!(entry.status, Fidelity::Unsupported { .. }))
        .map(|entry| entry.pointer.as_str())
        .collect();
    assert_eq!(
        unsupported,
        [
            "/host/variables/VariableID:1/description",
            "/host/variables/VariableID:6"
        ]
    );
    assert_eq!(imported.report.validation_errors(), []);
}

#[test]
fn css_tokens_round_trip_through_a_figcraft_plan() {
    let css = nuif_css_tokens::import_source(CSS, &css_profile()).unwrap();
    let document = css.document.clone();

    let plan = plan_variables(
        &document,
        &VariablesSnapshot::default(),
        &VariablesCorrespondence::default(),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands
            .iter()
            .filter(|command| **command == "variable.create")
            .count(),
        5
    );
    assert_eq!(commands[0], "variable.createCollection");

    let after = simulate_plan(&VariablesSnapshot::default(), &plan).unwrap();
    let bound = bind_results(&plan, &identity_results(&plan), &after).unwrap();
    let reimported = import_snapshot(&after, &bound).unwrap();
    assert_eq!(
        nuif_codec::canonical_hash(&reimported.document).unwrap(),
        nuif_codec::canonical_hash(&document).unwrap()
    );

    let noop = plan_variables(&document, &after, &bound).unwrap();
    assert_eq!(noop.steps, []);

    // A designer edits one FigCraft value; the CSS changes in exactly one span.
    let mut edited_host = after.clone();
    let surface = edited_host
        .variables
        .iter_mut()
        .find(|variable| variable.name == "surface")
        .unwrap();
    let dark_mode = edited_host.collections[0].modes[1].id.clone();
    surface.values.insert(
        dark_mode,
        json!({"type": "color", "value": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0}}),
    );
    let host_edit = import_snapshot(&edited_host, &bound).unwrap();
    let synced =
        nuif_css_tokens::synchronize(&css.retentive, &host_edit.document, &css_profile()).unwrap();
    assert_eq!(synced.edits.len(), 1);
    assert_eq!(
        synced.source,
        CSS.replacen("  --surface: #171717;", "  --surface: #000000;", 1)
    );

    // A NUIF default-mode edit of a token without a Dark value changes the
    // effective value in both FigCraft modes (RFC 0015 mode fallback).
    let mut nuif_edit = document.clone();
    let leading = token_named(&nuif_edit, "leading").id;
    nuif_edit.tokens.get_mut(&leading).unwrap().value = PropertyValue::Real(1.25);
    let update = plan_variables(&nuif_edit, &after, &bound).unwrap();
    let sets: Vec<(&str, &Value)> = update
        .steps
        .iter()
        .map(|step| {
            assert_eq!(step.command, "variable.set");
            (step.params["mode"].as_str().unwrap(), &step.params["value"])
        })
        .collect();
    assert_eq!(sets, [("Light", &json!(1.25)), ("Dark", &json!(1.25))]);
}

#[test]
fn unsupported_documents_and_host_changes_are_refused() {
    let css = nuif_css_tokens::import_source(CSS, &css_profile()).unwrap();
    let document = css.document;
    let plan = plan_variables(
        &document,
        &VariablesSnapshot::default(),
        &VariablesCorrespondence::default(),
    )
    .unwrap();
    let after = simulate_plan(&VariablesSnapshot::default(), &plan).unwrap();
    let bound = bind_results(&plan, &identity_results(&plan), &after).unwrap();

    let mut fractional = document.clone();
    let surface = token_named(&fractional, "surface").id;
    fractional.tokens.get_mut(&surface).unwrap().value =
        srgb_color_value(0.123_456_789_012, 0.0, 0.0, 1.0);
    assert!(matches!(
        plan_variables(&fractional, &after, &bound),
        Err(AdapterError::UnrepresentableValue { .. })
    ));

    let mut renamed_host = after.clone();
    renamed_host.collections[0].modes[1].name = "Night".to_owned();
    let rename_back = plan_variables(&document, &renamed_host, &bound).unwrap();
    assert_eq!(rename_back.steps.len(), 1);
    assert_eq!(rename_back.steps[0].command, "variable.renameMode");
    assert_eq!(rename_back.steps[0].params["name"], json!("Dark"));

    let mut extra_mode_host = after.clone();
    extra_mode_host.collections[0].modes.push(HostMode {
        id: "VariableCollectionId:x/mode9".to_owned(),
        name: "Sepia".to_owned(),
    });
    for variable in &mut extra_mode_host.variables {
        let value = variable.values.values().next().unwrap().clone();
        variable
            .values
            .insert("VariableCollectionId:x/mode9".to_owned(), value);
    }
    assert!(matches!(
        plan_variables(&document, &extra_mode_host, &bound),
        Err(AdapterError::UnsupportedHostChange(_))
    ));

    let mut removed = document.clone();
    let leading = token_named(&removed, "leading").id;
    removed.tokens.remove(&leading);
    for collection in removed.token_collections.values_mut() {
        collection.tokens.remove(&leading);
    }
    assert!(matches!(
        plan_variables(&removed, &after, &bound),
        Err(AdapterError::UnsupportedHostChange(_))
    ));

    let mut flat = document.clone();
    let flat_id = EntityId::new(7);
    flat.tokens.insert(
        flat_id,
        Token {
            id: flat_id,
            name: "flat".to_owned(),
            value: PropertyValue::Real(1.0),
        },
    );
    assert!(matches!(
        plan_variables(&flat, &after, &bound),
        Err(AdapterError::UnsupportedDocument(_))
    ));
}

#[test]
fn hostile_snapshots_are_refused() {
    assert!(matches!(
        parse_snapshot(&vec![b' '; MAX_SNAPSHOT_BYTES + 1]),
        Err(AdapterError::SnapshotTooLarge)
    ));
    assert!(matches!(
        parse_snapshot(b"{"),
        Err(AdapterError::SnapshotSyntax(_))
    ));
    let mut snapshot = parse_snapshot(FIXTURE.as_bytes()).unwrap();
    let template = snapshot.variables[0].clone();
    snapshot.variables = (0..=MAX_VARIABLES)
        .map(|index| {
            let mut variable = template.clone();
            variable.id = format!("VariableID:x{index}");
            variable
        })
        .collect();
    assert!(matches!(
        import_snapshot(&snapshot, &VariablesCorrespondence::default()),
        Err(AdapterError::InvalidSnapshot(_))
    ));
    let mut orphan = parse_snapshot(FIXTURE.as_bytes()).unwrap();
    orphan.variables[0].collection = "VariableCollectionId:missing".to_owned();
    assert!(matches!(
        import_snapshot(&orphan, &VariablesCorrespondence::default()),
        Err(AdapterError::InvalidSnapshot(_))
    ));
}

fn created_host() -> (Document, VariablesSnapshot, VariablesCorrespondence) {
    let css = nuif_css_tokens::import_source(CSS, &css_profile()).unwrap();
    let plan = plan_variables(
        &css.document,
        &VariablesSnapshot::default(),
        &VariablesCorrespondence::default(),
    )
    .unwrap();
    let after = simulate_plan(&VariablesSnapshot::default(), &plan).unwrap();
    let bound = bind_results(&plan, &identity_results(&plan), &after).unwrap();
    (css.document, after, bound)
}

#[test]
fn link_matches_code_syntax_then_names_and_reports_the_rest() {
    let (document, mut host, _) = created_host();
    for variable in &mut host.variables {
        if variable.name == "surface" {
            variable.name = "colour/surface".to_owned();
        }
        if variable.name == "ink" {
            variable.code_syntax.clear();
        }
    }
    let template = host.variables[0].clone();
    host.variables.push(HostVariable {
        id: "VariableID:extra".to_owned(),
        name: "legacy".to_owned(),
        code_syntax: BTreeMap::new(),
        ..template
    });
    let (linked, report) = link_correspondence(&document, &host);
    assert_eq!(report.linked_collections, 1);
    assert_eq!(report.linked_variables, 5);
    assert_eq!(report.unmatched_host_variables, ["VariableID:extra"]);
    assert_eq!(report.unmatched_tokens, Vec::<String>::new());

    let refused = plan_variables(&document, &host, &linked);
    assert!(matches!(
        refused,
        Err(AdapterError::UnsupportedHostChange(_))
    ));

    let options = HostOptions {
        names_from_code_syntax: true,
        retain_unmanaged: true,
        allow_deletions: false,
        ..HostOptions::default()
    };
    let plan = plan_variables_with(&document, &host, &linked, &options).unwrap();
    assert!(
        plan.steps
            .iter()
            .all(|step| step.params.get("name").is_none())
    );
    assert!(
        plan.steps
            .iter()
            .all(|step| step.params["variable"] != json!("VariableID:extra"))
    );

    let deleting = HostOptions {
        allow_deletions: true,
        ..HostOptions::default()
    };
    let plan = plan_variables_with(&document, &host, &linked, &deleting).unwrap();
    assert!(plan.steps.contains(&CommandStep {
        command: "variable.delete".to_owned(),
        params: json!({"variable": "VariableID:extra"}),
        name: None,
    }));
}

#[test]
fn mode_and_collection_changes_are_planned_and_verified() {
    let (mut document, host, bound) = created_host();
    let collection_id = *document.token_collections.keys().next().unwrap();
    let contrast = EntityId::new(9_001);
    {
        let collection = document.token_collections.get_mut(&collection_id).unwrap();
        collection.name = "Theme".to_owned();
        collection.modes[1].name = "Night".to_owned();
        collection.modes.insert(
            0,
            nuif_core::TokenMode {
                id: contrast,
                name: "Contrast".to_owned(),
            },
        );
        collection.default_mode = contrast;
    }
    // The new default mode takes each token's former default value; the
    // former default becomes an explicit mode value where it differs.
    let light = document.token_collections[&collection_id].modes[1].id;
    let ids: Vec<EntityId> = document.tokens.keys().copied().collect();
    for id in ids {
        let value = document.tokens[&id].value.clone();
        let collection = document.token_collections.get_mut(&collection_id).unwrap();
        collection
            .tokens
            .get_mut(&id)
            .unwrap()
            .mode_values
            .insert(light, value);
    }
    document.collapse_redundant_mode_values();

    let plan = plan_variables(&document, &host, &bound).unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert!(commands.contains(&"variable.renameCollection"));
    assert!(commands.contains(&"variable.renameMode"));
    assert!(commands.contains(&"variable.addMode"));
    assert!(commands.contains(&"variable.moveMode"));

    let after = simulate_plan(&host, &plan).unwrap();
    let rebound = bind_results(&plan, &identity_results(&plan), &after).unwrap();
    let reimported = import_snapshot(&after, &rebound).unwrap();
    assert_eq!(reimported.document, document);
    assert_eq!(
        plan_variables(&document, &after, &rebound).unwrap().steps,
        []
    );
}

#[test]
fn correspondence_remap_follows_new_ids() {
    let mut correspondence = VariablesCorrespondence::default();
    correspondence
        .variables
        .insert("VariableID:9".to_owned(), EntityId::new(1));
    correspondence.remap(&BTreeMap::from([(EntityId::new(1), EntityId::new(2))]));
    assert_eq!(correspondence.variables["VariableID:9"], EntityId::new(2));
}

#[test]
fn resolved_value_plans_keep_host_alias_structure() {
    let (document, mut host, bound) = created_host();
    // The designer replaced `accent`'s Light alias (to ink) with the literal
    // ink value: resolved values are unchanged.
    let ink_light = host
        .variables
        .iter()
        .find(|variable| variable.name == "ink")
        .unwrap()
        .values[&host.collections[0].modes[0].id]
        .clone();
    let light = host.collections[0].modes[0].id.clone();
    host.variables
        .iter_mut()
        .find(|variable| variable.name == "accent")
        .unwrap()
        .values
        .insert(light.clone(), ink_light);
    let resolved = HostOptions {
        resolved_values: true,
        ..HostOptions::default()
    };
    assert_eq!(
        plan_variables(&document, &host, &bound)
            .unwrap()
            .steps
            .len(),
        1
    );
    assert_eq!(
        plan_variables_with(&document, &host, &bound, &resolved)
            .unwrap()
            .steps,
        []
    );

    // A source change to ink reaches the host's literal copy in accent.
    let mut edited = document.clone();
    let ink = token_named(&edited, "ink").id;
    edited.tokens.get_mut(&ink).unwrap().value =
        srgb_color_value(byte(40), byte(40), byte(40), 1.0);
    let plan = plan_variables_with(&edited, &host, &bound, &resolved).unwrap();
    let targets: Vec<(&str, &str)> = plan
        .steps
        .iter()
        .map(|step| {
            let id = step.params["variable"].as_str().unwrap();
            let name = host
                .variables
                .iter()
                .find(|variable| variable.id == id)
                .unwrap()
                .name
                .as_str();
            (name, step.params["mode"].as_str().unwrap())
        })
        .collect();
    assert_eq!(targets, [("ink", "Light"), ("accent", "Light")]);
}

#[test]
fn link_only_plans_never_create_variables() {
    let (mut document, host, bound) = created_host();
    let collection_id = *document.token_collections.keys().next().unwrap();
    let extra = EntityId::new(77);
    document.tokens.insert(
        extra,
        Token {
            id: extra,
            name: "unlinked".to_owned(),
            value: PropertyValue::Real(3.0),
        },
    );
    document
        .token_collections
        .get_mut(&collection_id)
        .unwrap()
        .tokens
        .insert(
            extra,
            nuif_core::CollectionToken {
                token_type: TokenType::Number,
                mode_values: BTreeMap::new(),
            },
        );
    let options = HostOptions {
        skip_unlinked: true,
        ..HostOptions::default()
    };
    assert_eq!(
        plan_variables_with(&document, &host, &bound, &options)
            .unwrap()
            .steps,
        []
    );
    assert!(
        plan_variables(&document, &host, &bound)
            .unwrap()
            .steps
            .iter()
            .any(|step| step.command == "variable.create")
    );
}

#[test]
fn library_copies_are_read_only() {
    assert!(is_library_id("781ddc0c34f6d1f0:VariableID:4:13"));
    assert!(!is_library_id("VariableID:4:13"));
    assert!(!is_library_id("nuif-plan:variable:1"));

    let host = parse_snapshot(FIXTURE.as_bytes()).unwrap();
    let imported = import_snapshot(&host, &VariablesCorrespondence::default()).unwrap();
    let (document, bound) = (imported.document, imported.correspondence);
    let prefix = |id: &str| format!("0123456789abcdef:{id}");
    let mut library = host.clone();
    for collection in &mut library.collections {
        collection.id = prefix(&collection.id);
        for mode in &mut collection.modes {
            mode.id = prefix(&mode.id);
        }
    }
    for variable in &mut library.variables {
        variable.id = prefix(&variable.id);
        variable.collection = prefix(&variable.collection);
        let values = std::mem::take(&mut variable.values);
        for (mode, mut value) in values {
            if value["type"] == "alias" {
                value["value"] = json!(prefix(value["value"].as_str().unwrap()));
            }
            variable.values.insert(prefix(&mode), value);
        }
    }
    let prefix_map = |map: &BTreeMap<String, EntityId>| {
        map.iter()
            .map(|(id, nuif)| (prefix(id), *nuif))
            .collect::<BTreeMap<_, _>>()
    };
    let linked = VariablesCorrespondence {
        document: bound.document,
        collections: prefix_map(&bound.collections),
        modes: prefix_map(&bound.modes),
        variables: prefix_map(&bound.variables),
    };
    let retained_noop = HostOptions {
        retain_unmanaged: true,
        ..HostOptions::default()
    };
    assert_eq!(
        plan_variables_with(&document, &library, &linked, &retained_noop)
            .unwrap()
            .steps,
        []
    );

    let mut edited = document.clone();
    let leading = token_named(&edited, "leading").id;
    edited.tokens.get_mut(&leading).unwrap().value = PropertyValue::Real(2.0);
    let retained = HostOptions {
        retain_unmanaged: true,
        ..HostOptions::default()
    };
    let refused = plan_variables_with(&edited, &library, &linked, &retained);
    let message = format!("{refused:?}");
    assert!(message.contains("library copy"), "{message}");
}
