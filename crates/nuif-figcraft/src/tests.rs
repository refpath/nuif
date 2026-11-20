use super::*;
use nuif_css_tokens::{CssTokenProfile, ModeScope};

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
    assert!(matches!(
        plan_variables(&document, &renamed_host, &bound),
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
