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

const NODES: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-card.json");

fn node_fixture() -> NodeSnapshot {
    parse_node_snapshot(NODES.as_bytes()).unwrap()
}

/// The capture with an out-of-profile text key on `Label`, which keeps that
/// layer opaque.
fn node_fixture_with_opaque_label() -> NodeSnapshot {
    let mut snapshot = node_fixture();
    let label = snapshot.roots[0]["children"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|child| child["name"] == "Label")
        .unwrap();
    label["textDecoration"] = json!("underline");
    snapshot
}

fn entity_named<'a>(document: &'a Document, name: &str) -> &'a nuif_core::Entity {
    document
        .entities
        .values()
        .find(|entity| entity.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("entity {name}"))
}

fn identity_node_results(plan: &NodePlan) -> Vec<Option<String>> {
    let created: BTreeMap<usize, &String> =
        plan.created.iter().map(|(step, id)| (*step, id)).collect();
    (0..plan.steps.len())
        .map(|step| created.get(&step).map(|id| (*id).clone()))
        .collect()
}

#[test]
fn captured_layer_tree_imports_with_independent_expected_values() {
    use nuif_core::{Align, EntityKind, FlowDirection, LayoutFamily, ShapeKind, SizeIntent};
    let imported = import_nodes(&node_fixture(), &NodeCorrespondence::default()).unwrap();
    let document = &imported.document;
    assert_eq!(document.entities.len(), 6);
    let card = entity_named(document, "Card");
    assert_eq!(card.kind, EntityKind::Container);
    assert_eq!(card.authored.layout.family, LayoutFamily::Stack);
    assert_eq!(card.authored.layout.direction, FlowDirection::Column);
    assert_eq!(card.authored.layout.gap, 8.0);
    assert_eq!(card.authored.layout.padding.left, 16.0);
    assert_eq!(card.authored.layout.align, Align::Center);
    assert_eq!(card.authored.width, SizeIntent::Fixed(200.0));
    let bar = entity_named(document, "Bar");
    assert_eq!(bar.kind, EntityKind::Shape(ShapeKind::Rectangle));
    assert_eq!(bar.authored.width, SizeIntent::Fill);
    assert_eq!(bar.authored.fill.unwrap().red, 23.0 / 255.0);
    assert_eq!(
        entity_named(document, "Row").authored.width,
        SizeIntent::Auto
    );
    let label = entity_named(document, "Label");
    assert_eq!(label.kind, EntityKind::Text);
    assert_eq!(label.authored.width, SizeIntent::Auto);
    let text = label.authored.text.as_ref().unwrap();
    assert_eq!(text.content, "Hello");
    assert_eq!(text.size, 12.0);
    assert_eq!(text.line_height, None);
    assert_eq!(text.font_sha256, None);
    assert_eq!(
        text.style.line_height_rule,
        Some(nuif_core::LineHeightRule::FontMetrics)
    );
    assert_eq!(
        text.style.line_height_snap,
        nuif_core::LineHeightSnap::WholePixel
    );
    assert_eq!(text.style.leading, nuif_core::LeadingModel::HalfLeading);
    assert_eq!(text.style.align, nuif_core::TextAlign::Left);
    assert_eq!(text.style.wrap, nuif_core::TextWrap::None);
    assert_eq!(text.style.color, None);
    let face = nuif_core::FontFaceName {
        family: "Inter".to_owned(),
        style: Some("Regular".to_owned()),
        weight: None,
        slant: None,
        postscript_name: None,
        version: None,
    };
    assert_eq!(text.font_asset, Some(face_asset_id(&face)));
    assert_eq!(document.assets.len(), 1);
    assert!(matches!(
        nuif_core::resolve_text_font_binding(document, text),
        nuif_core::TextFontBinding::LinkedFace { .. }
    ));
    let approximated: BTreeSet<&str> = imported
        .report
        .fidelity
        .iter()
        .filter(|entry| matches!(entry.status, Fidelity::Approximated { .. }))
        .map(|entry| entry.pointer.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(approximated, BTreeSet::from(["text"]));
    assert_eq!(card.children.len(), 5);
    assert_eq!(imported.repaired.len(), 6);
    let unsupported: BTreeSet<&str> = imported
        .report
        .fidelity
        .iter()
        .filter(|entry| matches!(entry.status, Fidelity::Unsupported { .. }))
        .map(|entry| entry.pointer.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(unsupported, BTreeSet::from(["absolute"]));
    assert!(card.authored.visual.clip_content);
    let badge = entity_named(document, "Badge");
    assert_eq!(badge.authored.visual.opacity, 0.5);
    assert_eq!(
        badge.authored.visual.corner_radius,
        nuif_core::CornerRadii::uniform(4.0)
    );
    assert_eq!(document.schema_version, 4);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks identity, updates, creation, reordering and visual edits"
)]
fn layer_plans_write_identity_update_create_and_reorder() {
    use nuif_core::{EntityKind, ShapeKind, SizeIntent};
    let snapshot = node_fixture();
    let first = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let document = first.document.clone();

    let identity = plan_nodes(
        &document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    assert_eq!(identity.steps.len(), 6);
    assert!(
        identity
            .steps
            .iter()
            .all(|step| step.params.get("pluginData").is_some())
    );
    let after = simulate_node_plan(&snapshot, &identity).unwrap();
    let reread = import_nodes(&after, &NodeCorrespondence::default()).unwrap();
    assert_eq!(reread.repaired, Vec::<String>::new());
    assert_eq!(reread.document, document);
    assert_eq!(
        plan_nodes(
            &document,
            &after,
            &reread.correspondence,
            &HostOptions::default()
        )
        .unwrap()
        .steps,
        []
    );

    let mut edited = document.clone();
    let card = entity_named(&edited, "Card").id;
    let bar = entity_named(&edited, "Bar").id;
    let dot = entity_named(&edited, "Dot").id;
    edited.entities.get_mut(&card).unwrap().authored.layout.gap = 12.0;
    edited.entities.get_mut(&bar).unwrap().authored.fill = None;
    let footer = EntityId::new(4_242);
    let mut entity = nuif_core::Entity::new(footer, EntityKind::Shape(ShapeKind::Rectangle));
    entity.name = Some("Footer".to_owned());
    entity.authored.width = SizeIntent::Fixed(40.0);
    entity.authored.height = SizeIntent::Fixed(4.0);
    edited.entities.insert(footer, entity);
    let children = &mut edited.entities.get_mut(&card).unwrap().children;
    children.push(footer);
    children.swap(0, 1);
    assert_eq!(children[0], dot);
    let plan = plan_nodes(
        &edited,
        &after,
        &reread.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert!(commands.contains(&"node.create"));
    assert!(commands.contains(&"node.reorder"));
    assert_eq!(
        commands
            .iter()
            .filter(|command| **command == "node.set")
            .count(),
        2
    );
    let bound = bind_node_results(&plan, &identity_node_results(&plan)).unwrap();
    assert_eq!(
        bound
            .nodes
            .values()
            .filter(|entity| **entity == footer)
            .count(),
        1
    );

    let mut stroked = document.clone();
    let visual = &mut stroked.entities.get_mut(&bar).unwrap().authored.visual;
    visual.stroke = Some(nuif_core::Stroke {
        color: nuif_core::Color {
            space: nuif_core::ColorSpace::Srgb,
            red: 1.0,
            green: 0.0,
            blue: 0.0,
            alpha: 1.0,
        },
        width: 2.0,
        align: nuif_core::StrokeAlign::Center,
        sides: None,
    });
    visual.visible = false;
    stroked.normalize_schema_version();
    let plan = plan_nodes(
        &stroked,
        &after,
        &reread.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    let params = &plan.steps[0].params;
    assert_eq!(params["strokes"], json!(["#FF0000"]));
    assert_eq!(params["strokeWeight"], json!(2.0));
    assert_eq!(params["strokeAlign"], json!("center"));
    assert_eq!(params["visible"], json!(false));
}

fn renumber(node: &mut Value, next: &mut u64) {
    node["id"] = json!(*next);
    *next += 1;
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            renumber(child, next);
        }
    }
}

#[test]
fn duplicated_identity_is_repaired_and_opaque_layers_are_protected() {
    let snapshot = node_fixture_with_opaque_label();
    assert!(matches!(
        entity_named(
            &import_nodes(&snapshot, &NodeCorrespondence::default())
                .unwrap()
                .document,
            "Label"
        )
        .kind,
        nuif_core::EntityKind::Unknown(_)
    ));
    let first = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let identity = plan_nodes(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let mut host = simulate_node_plan(&snapshot, &identity).unwrap();
    // A designer duplicates the card: every layer keeps its pluginData.
    let mut copy = host.roots[0].clone();
    let mut next = 100;
    renumber(&mut copy, &mut next);
    host.roots.push(copy);
    let imported = import_nodes(&host, &NodeCorrespondence::default()).unwrap();
    assert_eq!(imported.repaired.len(), 6);
    assert!(
        imported
            .repaired
            .iter()
            .all(|id| id.parse::<u64>().unwrap() >= 100)
    );
    assert_eq!(imported.document.entities.len(), 12);

    let mut changed = first.document.clone();
    let label = entity_named(&changed, "Label").id;
    changed.entities.get_mut(&label).unwrap().name = Some("Caption".to_owned());
    assert!(matches!(
        plan_nodes(
            &changed,
            &snapshot,
            &first.correspondence,
            &HostOptions::default()
        ),
        Err(AdapterError::UnsupportedHostChange(_))
    ));
    let mut changed = first.document.clone();
    if let nuif_core::EntityKind::Unknown(unknown) =
        &mut changed.entities.get_mut(&label).unwrap().kind
    {
        unknown.payload.bytes = b"{}".to_vec();
    }
    assert!(matches!(
        plan_nodes(
            &changed,
            &snapshot,
            &first.correspondence,
            &HostOptions::default()
        ),
        Err(AdapterError::UnsupportedHostChange(_))
    ));

    let mut removed = first.document.clone();
    let dot = entity_named(&removed, "Dot").id;
    removed.entities.remove(&dot);
    let card = entity_named(&removed, "Card").id;
    removed
        .entities
        .get_mut(&card)
        .unwrap()
        .children
        .retain(|child| *child != dot);
    assert!(matches!(
        plan_nodes(
            &removed,
            &snapshot,
            &first.correspondence,
            &HostOptions::default()
        ),
        Err(AdapterError::UnsupportedHostChange(_))
    ));
    let deleting = HostOptions {
        allow_deletions: true,
        ..HostOptions::default()
    };
    let plan = plan_nodes(&removed, &snapshot, &first.correspondence, &deleting).unwrap();
    assert!(plan.steps.iter().any(|step| step.command == "edit.delete"));
}

fn label_text(document: &mut Document) -> &mut nuif_core::TextContent {
    let label = entity_named(document, "Label").id;
    document
        .entities
        .get_mut(&label)
        .unwrap()
        .authored
        .text
        .as_mut()
        .unwrap()
}

#[test]
fn text_plans_write_only_changed_text_keys_and_create_text() {
    use nuif_core::{EntityKind, LineHeightRule, SizeIntent, TextAlign, TextLength};
    let snapshot = node_fixture();
    let first = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let identity = plan_nodes(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current = import_nodes(&host, &NodeCorrespondence::default()).unwrap();
    assert_eq!(current.document, first.document);

    let mut edited = current.document.clone();
    let text = label_text(&mut edited);
    text.content = "Hi there".to_owned();
    text.size = 14.0;
    text.style.line_height_rule = Some(LineHeightRule::Percent(150.0));
    text.style.letter_spacing = TextLength::Percent(-2.0);
    text.style.align = TextAlign::Center;
    text.style.color = Some(nuif_core::Color {
        space: nuif_core::ColorSpace::Srgb,
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    });
    let plan = plan_nodes(
        &edited,
        &host,
        &current.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    let params = plan.steps[0].params.as_object().unwrap();
    let keys: BTreeSet<&str> = params.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "characters",
            "fills",
            "fontSize",
            "ids",
            "letterSpacing",
            "lineHeight",
            "textAlign"
        ])
    );
    assert_eq!(params["lineHeight"], json!("150%"));
    assert_eq!(params["letterSpacing"], json!("-2%"));
    assert_eq!(params["fills"], json!(["#FF0000"]));

    // A new fixed-width wrapping caption in the card reuses the linked face.
    let mut created = current.document.clone();
    let caption = EntityId::new(5_151);
    let mut entity = nuif_core::Entity::new(caption, EntityKind::Text);
    entity.name = Some("Caption".to_owned());
    entity.authored.width = SizeIntent::Fixed(120.0);
    let mut text = label_text(&mut created).clone();
    text.content = "A longer caption".to_owned();
    text.style.wrap = nuif_core::TextWrap::Word;
    entity.authored.text = Some(text);
    created.entities.insert(caption, entity);
    let card = entity_named(&created, "Card").id;
    created
        .entities
        .get_mut(&card)
        .unwrap()
        .children
        .push(caption);
    let plan = plan_nodes(
        &created,
        &host,
        &current.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let create = plan
        .steps
        .iter()
        .find(|step| step.command == "node.create")
        .unwrap();
    assert_eq!(create.params["type"], json!("text"));
    let props = &create.params["props"];
    assert_eq!(props["fontFamily"], json!("Inter"));
    assert_eq!(props["fontStyle"], json!("Regular"));
    assert_eq!(props["textAutoResize"], json!("height"));
    assert_eq!(props["width"], json!(120.0));
    assert_eq!(props["lineHeight"], json!("auto"));
    assert!(props.get("strokes").is_none() && props.get("cornerRadius").is_none());
}

#[test]
fn text_without_a_verifiable_figcraft_form_is_refused() {
    let snapshot = node_fixture();
    let current = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let refused = |change: fn(&mut Document)| {
        let mut document = current.document.clone();
        change(&mut document);
        document.normalize_schema_version();
        match plan_nodes(
            &document,
            &snapshot,
            &current.correspondence,
            &HostOptions::default(),
        ) {
            Err(AdapterError::UnsupportedDocument(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    assert!(
        refused(|document| {
            label_text(document).style.vertical_align = nuif_core::TextVerticalAlign::Middle;
        })
        .contains("vertical")
    );
    assert!(
        refused(|document| label_text(document).style.align = nuif_core::TextAlign::Start)
            .contains("logical")
    );
    assert!(
        refused(|document| label_text(document).style.wrap = nuif_core::TextWrap::Word)
            .contains("auto-resize")
    );
    assert!(
        refused(|document| {
            label_text(document).font_sha256 = Some("a".repeat(64));
        })
        .contains("linked face")
    );
    assert!(
        refused(|document| {
            let label = entity_named(document, "Label").id;
            document.entities.get_mut(&label).unwrap().authored.fill = Some(nuif_core::black());
        })
        .contains("glyph colour")
    );
}

#[test]
fn edited_text_bookkeeping_is_ignored() {
    let mut snapshot = node_fixture();
    let plain = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let label = snapshot.roots[0]["children"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|child| child["name"] == "Label")
        .unwrap();
    label["overrides"] = json!(["characters"]);
    let marked = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    assert_eq!(marked.document, plain.document);
}

#[test]
fn reported_text_defaults_round_trip_without_unnecessary_writes() {
    for (name, weight) in [
        ("Regular", 400),
        ("Semi Bold Italic", 600),
        ("Extra-Light", 200),
        ("650 Italic", 650),
        ("Black", 900),
    ] {
        let mut snapshot = node_fixture();
        let children = snapshot.roots[0]["children"].as_array_mut().unwrap();
        let index = children
            .iter()
            .position(|node| node["name"] == "Label")
            .unwrap();
        children[index]["fontStyle"] = json!(name);
        let plain = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
        let label = &mut snapshot.roots[0]["children"][index];
        label["wordBreak"] = json!("normal");
        label["fontWeight"] = json!(weight);
        let current = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
        assert_eq!(current.document, plain.document);
        let identity = plan_nodes(
            &current.document,
            &snapshot,
            &current.correspondence,
            &HostOptions::default(),
        )
        .unwrap();
        let host = simulate_node_plan(&snapshot, &identity).unwrap();
        let mut target = current.document;
        let noop = plan_nodes(
            &target,
            &host,
            &current.correspondence,
            &HostOptions::default(),
        )
        .unwrap();
        assert_eq!(noop.steps, []);
        "New".clone_into(&mut label_text(&mut target).content);
        let edit = plan_nodes(
            &target,
            &host,
            &current.correspondence,
            &HostOptions::default(),
        )
        .unwrap();
        assert_eq!(edit.steps.len(), 1);
        assert!(edit.steps[0].params.get("fontWeight").is_none());
        assert!(edit.steps[0].params.get("wordBreak").is_none());
        let next = simulate_node_plan(&host, &edit).unwrap();
        assert_eq!(next.roots[0]["children"][index]["fontWeight"], weight);
    }
}

#[test]
fn text_outside_the_plain_profile_stays_opaque() {
    for (key, value) in [
        ("textAutoResize", json!("truncate")),
        ("fontWeight", json!(600)),
        ("fontWeight", json!("400")),
        ("wordBreak", json!("keepAll")),
        ("fontVariations", json!({"wght":400})),
        ("paragraphIndent", json!(12)),
        ("textAlignVertical", json!("center")),
        ("features", json!({"liga":false})),
        ("textAlign", json!("justified")),
        ("styledRuns", json!([{"start": 0, "end": 2}])),
        ("lineHeight", json!("0%")),
        (
            "fills",
            json!([{"type": "solid", "color": "#000000", "opacity": 0.5}]),
        ),
        ("overrides", json!(["characters", "fills"])),
    ] {
        let mut snapshot = node_fixture();
        let label = snapshot.roots[0]["children"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|child| child["name"] == "Label")
            .unwrap();
        label[key] = value;
        let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
        assert!(
            matches!(
                entity_named(&imported.document, "Label").kind,
                nuif_core::EntityKind::Unknown(_)
            ),
            "{key}"
        );
        assert!(imported.document.assets.is_empty(), "{key}");
    }
}

const COMPONENTS: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-components.json");
const COMPONENTS_SAVED: &str =
    include_str!("../../../adapters/figcraft/fixtures/nodes-components-saved.json");

fn component_fixture() -> (NodeSnapshot, SavedSupplement) {
    (
        parse_node_snapshot(COMPONENTS.as_bytes()).unwrap(),
        parse_saved_document(COMPONENTS_SAVED.as_bytes()).unwrap(),
    )
}

fn instance_named(document: &Document, y: f64) -> &nuif_core::Entity {
    document
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, nuif_core::EntityKind::Instance { .. })
                && entity.authored.position.y.to_bits() == y.to_bits()
        })
        .unwrap()
}

#[test]
fn saved_documents_supply_bindings_and_sources() {
    let (_, supplement) = component_fixture();
    assert_eq!(
        supplement.bindings["3"],
        BTreeMap::from([("characters".to_owned(), "Text".to_owned())])
    );
    assert_eq!(
        supplement.bindings["4"],
        BTreeMap::from([("visible".to_owned(), "Show icon".to_owned())])
    );
    assert_eq!(supplement.sources["6"], "3");
    // The same document inside a zip archive, as FigCraft saves it.
    let mut archive = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut archive));
        writer
            .start_file("document.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, COMPONENTS_SAVED.as_bytes()).unwrap();
        writer.finish().unwrap();
    }
    assert_eq!(read_saved_supplement(&archive).unwrap(), supplement);
    let other = COMPONENTS_SAVED.replace("\"version\": 1", "\"version\": 2");
    assert!(matches!(
        parse_saved_document(other.as_bytes()),
        Err(AdapterError::InvalidSnapshot(_))
    ));
    assert!(read_saved_supplement(b"not a zip").is_err());
}

#[test]
fn components_and_instances_import_with_independent_expected_values() {
    use nuif_core::{
        BindingField, EntityKind, OverrideValue, ParameterKind, ParameterValue, materialized_id,
    };
    let (snapshot, supplement) = component_fixture();
    let imported =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let document = &imported.document;
    assert_eq!(document.schema_version, 5);
    let button = entity_named(document, "Button");
    assert_eq!(button.kind, EntityKind::Component);
    let definition = button.authored.component.as_ref().unwrap();
    let parameters: Vec<(&str, &ParameterKind)> = definition
        .parameters
        .iter()
        .map(|parameter| (parameter.name.as_str(), &parameter.kind))
        .collect();
    assert_eq!(
        parameters,
        [
            ("Show icon", &ParameterKind::Boolean { default: true }),
            (
                "Text",
                &ParameterKind::Text {
                    default: "Click".to_owned()
                }
            ),
        ]
    );
    let label = entity_named(document, "Label");
    let icon = entity_named(document, "Icon");
    assert_eq!(
        label.authored.bindings,
        BTreeMap::from([(BindingField::TextContent, "Text".to_owned())])
    );
    assert_eq!(
        icon.authored.bindings,
        BTreeMap::from([(BindingField::Visible, "Show icon".to_owned())])
    );

    let changed = instance_named(document, 0.0);
    assert_eq!(
        changed.kind,
        EntityKind::Instance {
            component: button.id
        }
    );
    assert_eq!(changed.authored.position.x, 200.0);
    let state = changed.authored.instance.as_ref().unwrap();
    assert_eq!(
        state.parameters,
        BTreeMap::from([
            ("Show icon".to_owned(), ParameterValue::Boolean(false)),
            ("Text".to_owned(), ParameterValue::Text("Go".to_owned())),
        ])
    );
    let values: Vec<&OverrideValue> = state.overrides.iter().map(|item| &item.value).collect();
    assert_eq!(values.len(), 2);
    assert!(matches!(
        values[0],
        OverrideValue::Fill(Some(color)) if color.red.to_bits() == (17.0_f32 / 255.0).to_bits()
    ));
    assert_eq!(values[1], &OverrideValue::Opacity(0.5));
    assert!(state.overrides.iter().all(|item| item.path.is_empty()));
    assert_eq!(instance_named(document, 60.0).authored.instance, None);

    // With the bindings, NUIF's expansion agrees with the host's children:
    // only the text mapping itself is approximated.
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .filter(|entry| matches!(entry.status, Fidelity::Approximated { .. }))
            .all(|entry| entry.pointer.ends_with("/text")),
        "{:?}",
        imported.report.fidelity
    );
    let expanded = nuif_core::expand_instances(document).unwrap().document;
    let label_copy = &expanded.entities[&materialized_id(changed.id, &[label.id])];
    assert_eq!(label_copy.authored.text.as_ref().unwrap().content, "Go");
    assert!(
        !expanded.entities[&materialized_id(changed.id, &[icon.id])]
            .authored
            .visual
            .visible
    );
}

#[test]
fn inline_component_bindings_match_the_saved_document_and_reject_disagreement() {
    let (mut snapshot, supplement) = component_fixture();
    let expected =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let main = snapshot
        .roots
        .iter()
        .position(|node| node["type"] == "COMPONENT")
        .unwrap();
    for child in snapshot.roots[main]["children"].as_array_mut().unwrap() {
        child["propertyReferences"] = json!(supplement.bindings[&child["id"].to_string()]);
    }
    let observed = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    assert_eq!(observed.document, expected.document);
    assert_eq!(observed.report, expected.report);
    snapshot.roots[main]["children"][0]["propertyReferences"] = json!({"characters":"Caption"});
    let result = import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement));
    assert!(
        matches!(result, Err(AdapterError::InvalidSnapshot(reason)) if reason.contains("propertyReferences"))
    );
    snapshot.roots[main]["children"][0]["propertyReferences"] = json!({"characters":false});
    assert!(import_nodes(&snapshot, &NodeCorrespondence::default()).is_err());
}

#[test]
fn instances_keep_one_size_pair_and_reset_both_groups() {
    use nuif_core::{OverrideValue, SizeIntent};
    let (mut snapshot, supplement) = component_fixture();
    let plain =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let instance = snapshot
        .roots
        .iter()
        .position(|node| node["type"] == "INSTANCE" && node["y"] == json!(60.0))
        .unwrap();
    snapshot.roots[instance]["overrides"] = json!(["resizing"]);
    let root_only =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    assert_eq!(root_only.document, plain.document);
    let icon = &mut snapshot.roots[instance]["children"][1];
    icon["overrides"] = json!(["resizing", "size"]);
    icon["width"] = json!(14.0);
    let current =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let state = instance_named(&current.document, 60.0)
        .authored
        .instance
        .as_ref()
        .unwrap();
    assert_eq!(state.overrides.len(), 2);
    assert!(
        state
            .overrides
            .iter()
            .any(|item| item.value == OverrideValue::Width(SizeIntent::Fixed(14.0)))
    );
    let reset = plan_nodes_with(
        &plain.document,
        &snapshot,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let groups: Vec<_> = reset
        .steps
        .iter()
        .filter(|step| step.command == "component.resetOverride")
        .map(|step| step.params["group"].as_str().unwrap())
        .collect();
    assert_eq!(groups, ["size", "resizing"]);
    let after = simulate_node_plan(&snapshot, &reset).unwrap();
    let restored =
        import_nodes_with(&after, &reset.planned_correspondence, Some(&supplement)).unwrap();
    assert_eq!(restored.document, plain.document);
}

#[test]
fn omitted_property_references_without_a_saved_file_are_reported_approximated() {
    let (snapshot, _) = component_fixture();
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let approximated: BTreeSet<&str> = imported
        .report
        .fidelity
        .iter()
        .filter(|entry| matches!(entry.status, Fidelity::Approximated { .. }))
        .map(|entry| entry.pointer.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(
        approximated,
        BTreeSet::from(["children", "componentPropertyDefinitions", "text"])
    );
    assert!(
        entity_named(&imported.document, "Label")
            .authored
            .bindings
            .is_empty()
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks identity, property changes, resets and creation"
)]
fn instance_plans_set_properties_and_create_instances() {
    use nuif_core::{EntityKind, InstanceState, ParameterValue};
    let (snapshot, supplement) = component_fixture();
    let first =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let identity = plan_nodes_with(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    assert_eq!(current.document, first.document);
    assert_eq!(
        plan_nodes_with(
            &current.document,
            &host,
            &current.correspondence,
            &HostOptions::default(),
            Some(&supplement)
        )
        .unwrap()
        .steps,
        []
    );

    let mut edited = current.document.clone();
    let untouched = instance_named(&edited, 60.0).id;
    edited
        .entities
        .get_mut(&untouched)
        .unwrap()
        .authored
        .instance = Some(InstanceState {
        parameters: BTreeMap::from([("Text".to_owned(), ParameterValue::Text("Hi".to_owned()))]),
        overrides: Vec::new(),
    });
    let plan = plan_nodes_with(
        &edited,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].command, "instance.setProperties");
    assert_eq!(plan.steps[0].params["properties"], json!({"Text": "Hi"}));

    // Reset the changed instance's parameters to their defaults.
    let mut reset = current.document.clone();
    let changed = instance_named(&reset, 0.0).id;
    reset
        .entities
        .get_mut(&changed)
        .unwrap()
        .authored
        .instance
        .as_mut()
        .unwrap()
        .parameters
        .clear();
    let plan = plan_nodes_with(
        &reset,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    assert_eq!(
        plan.steps[0].params["properties"],
        json!({"Show icon": true, "Text": "Click"})
    );

    let mut created = current.document.clone();
    let button = entity_named(&created, "Button").id;
    let fresh = EntityId::new(7_070);
    let mut instance = nuif_core::Entity::new(fresh, EntityKind::Instance { component: button });
    instance.name = Some("Third".to_owned());
    instance.authored.position.x = 200.0;
    instance.authored.position.y = 120.0;
    instance.authored.instance = Some(InstanceState {
        parameters: BTreeMap::from([("Show icon".to_owned(), ParameterValue::Boolean(false))]),
        overrides: Vec::new(),
    });
    created.entities.insert(fresh, instance);
    created.roots.push(fresh);
    let plan = plan_nodes_with(
        &created,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands,
        ["instance.create", "node.set", "instance.setProperties"]
    );
    let bound = bind_node_results(&plan, &identity_node_results(&plan)).unwrap();
    assert!(bound.nodes.values().any(|entity| *entity == fresh));
}

#[test]
fn component_edits_outside_the_profile_are_refused() {
    use nuif_core::{Override, OverrideValue};
    let (snapshot, supplement) = component_fixture();
    let current =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let refused = |document: &Document| {
        plan_nodes_with(
            document,
            &snapshot,
            &current.correspondence,
            &HostOptions::default(),
            Some(&supplement),
        )
        .unwrap_err()
    };
    let mut overridden = current.document.clone();
    let changed = instance_named(&overridden, 0.0).id;
    overridden
        .entities
        .get_mut(&changed)
        .unwrap()
        .authored
        .instance
        .as_mut()
        .unwrap()
        .overrides
        .push(Override {
            path: Vec::new(),
            value: OverrideValue::Rotation(15.0),
        });
    assert!(format!("{}", refused(&overridden)).contains("rotation overrides"));

    // FigCraft shows a property's default on a newly bound layer.
    let mut redefined = current.document.clone();
    let button = entity_named(&redefined, "Button").id;
    let definition = redefined
        .entities
        .get_mut(&button)
        .unwrap()
        .authored
        .component
        .as_mut()
        .unwrap();
    definition.parameters.insert(
        0,
        nuif_core::ComponentParameter {
            name: "Badge".to_owned(),
            kind: nuif_core::ParameterKind::Text {
                default: "New".to_owned(),
            },
        },
    );
    let label = entity_named(&redefined, "Label").id;
    redefined
        .entities
        .get_mut(&label)
        .unwrap()
        .authored
        .bindings
        .insert(nuif_core::BindingField::TextContent, "Badge".to_owned());
    assert!(format!("{}", refused(&redefined)).contains("does not show"));

    let mut grown = current.document.clone();
    let extra = EntityId::new(8_080);
    let mut entity = nuif_core::Entity::new(
        extra,
        nuif_core::EntityKind::Shape(nuif_core::ShapeKind::Rectangle),
    );
    entity.authored.width = nuif_core::SizeIntent::Fixed(4.0);
    entity.authored.height = nuif_core::SizeIntent::Fixed(4.0);
    grown.entities.insert(extra, entity);
    grown
        .entities
        .get_mut(&button)
        .unwrap()
        .children
        .push(extra);
    assert!(format!("{}", refused(&grown)).contains("inside components"));
}

#[test]
fn unsupported_components_and_their_instances_stay_opaque() {
    let mut snapshot = parse_node_snapshot(COMPONENTS.as_bytes()).unwrap();
    snapshot.roots[0]["componentPropertyDefinitions"]["Badge"] =
        json!({"type": "instanceSwap", "default": 99});
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    assert!(
        imported
            .document
            .entities
            .values()
            .all(|entity| matches!(entity.kind, nuif_core::EntityKind::Unknown(_)))
    );
    // An instance whose override group is outside the profile stays opaque
    // while its component maps.
    let mut snapshot = parse_node_snapshot(COMPONENTS.as_bytes()).unwrap();
    snapshot.roots[1]["overrides"] = json!(["effects"]);
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let kinds: Vec<&str> = imported
        .document
        .entities
        .values()
        .map(|entity| match &entity.kind {
            nuif_core::EntityKind::Unknown(unknown) => unknown.kind.as_str(),
            nuif_core::EntityKind::Instance { .. } => "mapped instance",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds.iter().filter(|kind| **kind == "instance").count(), 1);
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| **kind == "mapped instance")
            .count(),
        1
    );
}

const SET: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-set.json");
const SET_SAVED: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-set-saved.json");

fn set_fixture() -> (NodeSnapshot, SavedSupplement) {
    (
        parse_node_snapshot(SET.as_bytes()).unwrap(),
        parse_saved_document(SET_SAVED.as_bytes()).unwrap(),
    )
}

#[test]
fn component_sets_map_to_one_component_with_variants() {
    use nuif_core::{
        EntityKind, LayoutFamily, OverrideValue, ParameterKind, ParameterValue, materialized_id,
    };
    let (snapshot, supplement) = set_fixture();
    let imported =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let document = &imported.document;
    let components: Vec<&nuif_core::Entity> = document
        .entities
        .values()
        .filter(|entity| entity.kind == EntityKind::Component)
        .collect();
    assert_eq!(components.len(), 1);
    let button = components[0];
    assert_eq!(button.name.as_deref(), Some("Button"));
    assert_eq!(button.authored.layout.family, LayoutFamily::Stack);
    assert_eq!(button.authored.layout.padding.left, 16.0);
    let definition = button.authored.component.as_ref().unwrap();
    assert_eq!(
        definition.parameters[0].kind,
        ParameterKind::Enum {
            options: vec!["Small".to_owned(), "Large".to_owned()],
            default: "Small".to_owned(),
        }
    );
    assert_eq!(definition.parameters.len(), 3);
    assert_eq!(definition.variants.len(), 1);
    let large = &definition.variants[0];
    assert_eq!(
        large.values,
        BTreeMap::from([("Size".to_owned(), "Large".to_owned())])
    );
    let label = entity_named(document, "Label");
    let properties: Vec<(&[EntityId], String)> = large
        .overrides
        .iter()
        .map(|item| (item.path.as_slice(), item.value.property().into_owned()))
        .collect();
    assert_eq!(
        properties,
        [
            (&[][..], "layout".to_owned()),
            (&[label.id][..], "text".to_owned())
        ]
    );
    assert!(matches!(
        &large.overrides[1].value,
        OverrideValue::Text(text) if text.size.to_bits() == 16.0_f64.to_bits() && text.content == "Click"
    ));
    assert_eq!(button.children.len(), 2);

    let large_instance = instance_named(document, 0.0);
    assert_eq!(
        large_instance
            .authored
            .instance
            .as_ref()
            .unwrap()
            .parameters,
        BTreeMap::from([
            ("Size".to_owned(), ParameterValue::Enum("Large".to_owned())),
            ("Text".to_owned(), ParameterValue::Text("Go".to_owned())),
        ])
    );
    assert_eq!(instance_named(document, 80.0).authored.instance, None);
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .filter(|entry| matches!(entry.status, Fidelity::Approximated { .. }))
            .all(|entry| entry.pointer.ends_with("/text")),
        "{:?}",
        imported.report.fidelity
    );
    let expanded = nuif_core::expand_instances(document).unwrap().document;
    let copy = expanded.entities[&materialized_id(large_instance.id, &[label.id])]
        .authored
        .text
        .clone()
        .unwrap();
    assert_eq!((copy.content.as_str(), copy.size), ("Go", 16.0));
    assert_eq!(
        expanded.entities[&large_instance.id]
            .authored
            .layout
            .padding
            .left,
        24.0
    );
}

#[test]
fn variant_plans_switch_and_create_from_sets() {
    use nuif_core::{EntityKind, InstanceState, ParameterValue};
    let (snapshot, supplement) = set_fixture();
    let first =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let identity = plan_nodes_with(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    assert_eq!(current.document, first.document);

    let mut switched = current.document.clone();
    let small = instance_named(&switched, 80.0).id;
    switched.entities.get_mut(&small).unwrap().authored.instance = Some(InstanceState {
        parameters: BTreeMap::from([("Size".to_owned(), ParameterValue::Enum("Large".to_owned()))]),
        overrides: Vec::new(),
    });
    let plan = plan_nodes_with(
        &switched,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].params["properties"], json!({"Size": "Large"}));
    let after = simulate_node_plan(&host, &plan).unwrap();
    let switched_host = after
        .roots
        .iter()
        .find(|root| root["y"] == json!(80.0))
        .unwrap();
    assert_eq!(switched_host["mainComponentName"], json!("Size=Large"));
    let reread =
        import_nodes_with(&after, &plan.planned_correspondence, Some(&supplement)).unwrap();
    assert_eq!(reread.document, switched);

    let mut created = current.document.clone();
    let button = created
        .entities
        .values()
        .find(|entity| entity.kind == EntityKind::Component)
        .unwrap()
        .id;
    let fresh = EntityId::new(9_090);
    let mut instance = nuif_core::Entity::new(fresh, EntityKind::Instance { component: button });
    instance.name = Some("Button".to_owned());
    instance.authored.position.x = 300.0;
    instance.authored.position.y = 160.0;
    instance.authored.instance = Some(InstanceState {
        parameters: BTreeMap::from([("Size".to_owned(), ParameterValue::Enum("Large".to_owned()))]),
        overrides: Vec::new(),
    });
    created.entities.insert(fresh, instance);
    created.roots.push(fresh);
    let plan = plan_nodes_with(
        &created,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands,
        ["instance.create", "node.set", "instance.setProperties"]
    );
}

#[test]
fn incomplete_or_duplicate_variant_snapshots_stay_opaque() {
    let mut snapshot = complete_snapshot(&parse_node_snapshot(SET.as_bytes()).unwrap());
    let large = &mut snapshot.roots[0]["children"][1];
    let extra = large["children"][1].clone();
    large["children"].as_array_mut().unwrap().push(extra);
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    assert!(
        imported
            .document
            .entities
            .values()
            .all(|entity| matches!(entity.kind, nuif_core::EntityKind::Unknown(_)))
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario sets, resets and refuses overrides on shared host state"
)]
fn instance_overrides_are_planned_and_reset() {
    use nuif_core::{Override, OverrideValue};
    let (snapshot, supplement) = component_fixture();
    let first =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let identity = plan_nodes_with(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let plan_for = |document: &Document| {
        plan_nodes_with(
            document,
            &host,
            &current.correspondence,
            &HostOptions::default(),
            Some(&supplement),
        )
    };
    let label = entity_named(&current.document, "Label").id;
    let icon = entity_named(&current.document, "Icon").id;

    // Hide the icon and restyle the label of the default instance.
    let mut edited = current.document.clone();
    let untouched = instance_named(&edited, 60.0).id;
    let mut text = edited.entities[&label].authored.text.clone().unwrap();
    text.content = "Override".to_owned();
    text.size = 14.0;
    edited
        .entities
        .get_mut(&untouched)
        .unwrap()
        .authored
        .instance = Some(nuif_core::InstanceState {
        parameters: BTreeMap::new(),
        overrides: {
            let mut overrides = vec![
                Override {
                    path: vec![icon],
                    value: OverrideValue::Visible(false),
                },
                Override {
                    path: vec![label],
                    value: OverrideValue::Text(text),
                },
            ];
            nuif_core::sort_overrides(&mut overrides);
            overrides
        },
    });
    let plan = plan_for(&edited).unwrap();
    assert_eq!(plan.steps.len(), 2);
    assert!(plan.steps.iter().all(|step| step.command == "node.set"));
    let after = simulate_node_plan(&host, &plan).unwrap();
    let reread =
        import_nodes_with(&after, &plan.planned_correspondence, Some(&supplement)).unwrap();
    assert_eq!(reread.document, edited);

    // Reset the changed instance's root overrides.
    let mut reset = current.document.clone();
    let changed = instance_named(&reset, 0.0).id;
    reset
        .entities
        .get_mut(&changed)
        .unwrap()
        .authored
        .instance
        .as_mut()
        .unwrap()
        .overrides
        .clear();
    let plan = plan_for(&reset).unwrap();
    let groups: Vec<&Value> = plan
        .steps
        .iter()
        .map(|step| &step.params["group"])
        .collect();
    assert_eq!(groups, [&json!("fills"), &json!("opacity")]);
    let after = simulate_node_plan(&host, &plan).unwrap();
    let reread =
        import_nodes_with(&after, &plan.planned_correspondence, Some(&supplement)).unwrap();
    assert_eq!(reread.document, reset);

    // Width alone and a text layer's fill have no FigCraft override.
    for value in [
        OverrideValue::Width(nuif_core::SizeIntent::Fixed(10.0)),
        OverrideValue::Fill(None),
    ] {
        let mut refused = current.document.clone();
        refused
            .entities
            .get_mut(&untouched)
            .unwrap()
            .authored
            .instance = Some(nuif_core::InstanceState {
            parameters: BTreeMap::new(),
            overrides: vec![Override {
                path: vec![if matches!(value, OverrideValue::Fill(_)) {
                    label
                } else {
                    icon
                }],
                value,
            }],
        });
        assert!(matches!(
            plan_for(&refused),
            Err(AdapterError::UnsupportedDocument(_))
        ));
    }
}

const SWAP: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-swap.json");
const SWAP_SAVED: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-swap-saved.json");

#[test]
fn instance_swap_properties_map_to_component_parameters() {
    use nuif_core::{BindingField, EntityKind, ParameterKind, ParameterValue, materialized_id};
    let snapshot = parse_node_snapshot(SWAP.as_bytes()).unwrap();
    let supplement = parse_saved_document(SWAP_SAVED.as_bytes()).unwrap();
    let imported =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let document = &imported.document;
    let component_named = |name: &str| {
        document
            .entities
            .values()
            .find(|entity| {
                entity.kind == EntityKind::Component && entity.name.as_deref() == Some(name)
            })
            .unwrap()
    };
    let (dot, square, card) = (
        component_named("Dot"),
        component_named("Square"),
        component_named("Card"),
    );
    assert_eq!(dot.kind, EntityKind::Component);
    assert_eq!(
        card.authored.component.as_ref().unwrap().parameters[0].kind,
        ParameterKind::Component { default: dot.id }
    );
    let nested = card.children[0];
    assert_eq!(
        document.entities[&nested].authored.bindings,
        BTreeMap::from([(BindingField::Component, "Badge".to_owned())])
    );
    let swapped = document
        .entities
        .values()
        .find(|entity| {
            matches!(entity.kind, EntityKind::Instance { component } if component == card.id)
                && entity.authored.instance.is_some()
        })
        .unwrap();
    assert_eq!(
        swapped.authored.instance.as_ref().unwrap().parameters,
        BTreeMap::from([("Badge".to_owned(), ParameterValue::Component(square.id))])
    );
    let expanded = nuif_core::expand_instances(document).unwrap().document;
    assert_eq!(
        expanded.entities[&materialized_id(swapped.id, &[nested])].kind,
        EntityKind::Instance {
            component: square.id
        }
    );

    // Swapping back to the default is one property change.
    let identity = plan_nodes_with(
        document,
        &snapshot,
        &imported.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let mut reverted = current.document.clone();
    reverted
        .entities
        .get_mut(&swapped.id)
        .unwrap()
        .authored
        .instance = None;
    let plan = plan_nodes_with(
        &reverted,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].command, "instance.setProperties");
    let dot_host = current
        .correspondence
        .nodes
        .iter()
        .find(|(_, entity)| **entity == dot.id)
        .map(|(host, _)| host.parse::<u64>().unwrap())
        .unwrap();
    assert_eq!(
        plan.steps[0].params["properties"],
        json!({"Badge": dot_host})
    );
}

/// Rotated rectangles as `figcraft-cli 0.18.1` reports them: created at
/// (100, 100), 40 × 20, then rotated about their centre.
fn rotated_snapshot(rotation: f64, x: f64, y: f64) -> NodeSnapshot {
    let mut node = json!({
        "id": 2, "type": "RECTANGLE", "name": "R", "x": x, "y": y,
        "width": 40.0, "height": 20.0,
        "sizing": {"horizontal": "fixed", "vertical": "fixed"},
        "fills": [{"type": "solid", "color": "#D9D9D9"}]
    });
    if rotation != 0.0 {
        node["rotation"] = json!(rotation);
    }
    NodeSnapshot { roots: vec![node] }
}

#[test]
fn right_angle_rotations_convert_exactly() {
    for (rotation, x, y, expected) in [
        (90.0, 110.0, 130.0, -90.0),
        (-90.0, 130.0, 90.0, 90.0),
        (180.0, 140.0, 120.0, 180.0),
    ] {
        let snapshot = rotated_snapshot(rotation, x, y);
        let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
        let entity = imported.document.entities.values().next().unwrap();
        assert_eq!(entity.authored.visual.rotation, expected, "{rotation}");
        assert_eq!(
            (entity.authored.position.x, entity.authored.position.y),
            (100.0, 100.0),
            "{rotation}"
        );
        assert!(
            imported
                .report
                .fidelity
                .iter()
                .all(|entry| !entry.pointer.ends_with("/rotation")),
            "{rotation}"
        );
        // The plan writes FigCraft's rotation and rotated origin back.
        let mut document = imported.document.clone();
        let id = entity.id;
        document
            .entities
            .get_mut(&id)
            .unwrap()
            .authored
            .visual
            .rotation = 0.0;
        document.normalize_schema_version();
        let unturned = plan_nodes(
            &document,
            &snapshot,
            &imported.correspondence,
            &HostOptions::default(),
        )
        .unwrap();
        let set = unturned
            .steps
            .iter()
            .find(|step| step.params.get("rotation").is_some())
            .unwrap();
        assert_eq!(set.params["rotation"], json!(0.0));
        assert_eq!(
            (&set.params["x"], &set.params["y"]),
            (&json!(100.0), &json!(100.0))
        );
        let identity = plan_nodes(
            &imported.document,
            &snapshot,
            &imported.correspondence,
            &HostOptions::default(),
        )
        .unwrap();
        assert!(
            identity
                .steps
                .iter()
                .all(|step| step.params.get("rotation").is_none())
        );
    }
    // A non-right angle stays unsupported and unmapped.
    let imported = import_nodes(
        &rotated_snapshot(30.0, 97.68, 111.34),
        &NodeCorrespondence::default(),
    )
    .unwrap();
    let entity = imported.document.entities.values().next().unwrap();
    assert_eq!(entity.authored.visual.rotation, 0.0);
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .any(|entry| entry.pointer.ends_with("/rotation")
                && matches!(entry.status, Fidelity::Unsupported { .. }))
    );
}

#[test]
fn rotated_layers_are_created_with_their_rotated_origin() {
    use nuif_core::{EntityKind, ShapeKind, SizeIntent};
    let snapshot = rotated_snapshot(0.0, 0.0, 0.0);
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let mut document = imported.document.clone();
    let turned = EntityId::new(6_060);
    let mut entity = nuif_core::Entity::new(turned, EntityKind::Shape(ShapeKind::Rectangle));
    entity.name = Some("Turned".to_owned());
    entity.authored.width = SizeIntent::Fixed(40.0);
    entity.authored.height = SizeIntent::Fixed(20.0);
    entity.authored.position = nuif_core::Point { x: 100.0, y: 100.0 };
    entity.authored.visual.rotation = -90.0;
    document.entities.insert(turned, entity);
    document.roots.push(turned);
    document.normalize_schema_version();
    let plan = plan_nodes(
        &document,
        &snapshot,
        &imported.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let create = plan
        .steps
        .iter()
        .find(|step| step.command == "node.create")
        .unwrap();
    let props = &create.params["props"];
    assert_eq!(props["rotation"], json!(90.0));
    assert_eq!((&props["x"], &props["y"]), (&json!(110.0), &json!(130.0)));

    let mut skewed = document.clone();
    skewed
        .entities
        .get_mut(&turned)
        .unwrap()
        .authored
        .visual
        .rotation = 30.0;
    assert!(matches!(
        plan_nodes(
            &skewed,
            &snapshot,
            &imported.correspondence,
            &HostOptions::default()
        ),
        Err(AdapterError::UnsupportedDocument(_))
    ));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks a default change, a removal and an addition on shared host state"
)]
fn component_definition_changes_are_planned() {
    use nuif_core::ParameterKind;
    let (snapshot, supplement) = component_fixture();
    let first =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let identity = plan_nodes_with(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let button = entity_named(&current.document, "Button").id;
    let icon = entity_named(&current.document, "Icon").id;

    // A new default: the untouched instance follows it explicitly.
    let mut retexted = current.document.clone();
    for parameter in &mut retexted
        .entities
        .get_mut(&button)
        .unwrap()
        .authored
        .component
        .as_mut()
        .unwrap()
        .parameters
    {
        if parameter.name == "Text" {
            parameter.kind = ParameterKind::Text {
                default: "Press".to_owned(),
            };
        }
    }
    let mismatch = plan_nodes_with(
        &retexted,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    );
    assert!(
        matches!(mismatch, Err(AdapterError::UnsupportedDocument(reason)) if reason.contains("new default"))
    );
    "Press".clone_into(&mut label_text(&mut retexted).content);
    let plan = plan_nodes_with(
        &retexted,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands,
        [
            "component.editProperty",
            "node.set",
            "instance.setProperties"
        ]
    );
    assert_eq!(plan.steps[1].params["characters"], "Press");
    assert_eq!(plan.steps[2].params["properties"], json!({"Text": "Press"}));

    // Removing a property and its binding.
    let mut reduced = current.document.clone();
    reduced
        .entities
        .get_mut(&button)
        .unwrap()
        .authored
        .component
        .as_mut()
        .unwrap()
        .parameters
        .retain(|parameter| parameter.name != "Show icon");
    reduced
        .entities
        .get_mut(&icon)
        .unwrap()
        .authored
        .bindings
        .clear();
    let changed = instance_named(&reduced, 0.0).id;
    reduced
        .entities
        .get_mut(&changed)
        .unwrap()
        .authored
        .instance
        .as_mut()
        .unwrap()
        .parameters
        .remove("Show icon");
    let plan = plan_nodes_with(
        &reduced,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands,
        ["component.deleteProperty", "component.bindProperty"]
    );
    assert_eq!(plan.steps[1].params["property"], json!(""));

    // Adding a boolean property bound to the icon, which shows its default.
    let mut extended = current.document.clone();
    let definition = extended
        .entities
        .get_mut(&button)
        .unwrap()
        .authored
        .component
        .as_mut()
        .unwrap();
    definition.parameters.insert(
        0,
        nuif_core::ComponentParameter {
            name: "Accent".to_owned(),
            kind: ParameterKind::Boolean { default: true },
        },
    );
    extended
        .entities
        .get_mut(&icon)
        .unwrap()
        .authored
        .bindings
        .insert(nuif_core::BindingField::Visible, "Accent".to_owned());
    let plan = plan_nodes_with(
        &extended,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let commands: Vec<&str> = plan
        .steps
        .iter()
        .map(|step| step.command.as_str())
        .collect();
    assert_eq!(
        commands,
        ["component.addProperty", "component.bindProperty"]
    );
    assert_eq!(
        plan.steps[0].params,
        json!({"id": plan.steps[0].params["id"], "name": "Accent", "type": "boolean", "default": true})
    );
}

const BOUND: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-bound.json");
const BOUND_SAVED: &str =
    include_str!("../../../adapters/figcraft/fixtures/nodes-bound-saved.json");
const BOUND_VARIABLES: &str =
    include_str!("../../../adapters/figcraft/fixtures/variables-bound.json");

fn bound_fixture() -> (NodeSnapshot, SavedSupplement, VariablesContext) {
    let variables = import_snapshot(
        &parse_snapshot(BOUND_VARIABLES.as_bytes()).unwrap(),
        &VariablesCorrespondence::default(),
    )
    .unwrap();
    (
        parse_node_snapshot(BOUND.as_bytes()).unwrap(),
        parse_saved_document(BOUND_SAVED.as_bytes()).unwrap(),
        VariablesContext {
            tokens: variables.document,
            correspondence: variables.correspondence,
        },
    )
}

#[test]
fn bound_variables_map_to_token_bindings_in_their_modes() {
    use nuif_core::BoundProperty;
    let (snapshot, supplement, variables) = bound_fixture();
    let imported = import_nodes_in(
        &snapshot,
        &NodeCorrespondence::default(),
        NodeContext {
            supplement: Some(&supplement),
            variables: Some(&variables),
        },
    )
    .unwrap();
    let document = &imported.document;
    assert_eq!(document.schema_version, 6);
    let token = |name: &str| {
        document
            .tokens
            .values()
            .find(|token| token.name == name)
            .unwrap()
            .id
    };
    let card = entity_named(document, "Card");
    assert_eq!(
        card.authored.token_bindings,
        BTreeMap::from([
            (BoundProperty::Fill, token("surface")),
            (BoundProperty::CornerRadius, token("radius")),
            (BoundProperty::Gap, token("space")),
            (BoundProperty::PaddingRight, token("space")),
            (BoundProperty::PaddingLeft, token("space")),
        ])
    );
    assert_eq!(
        entity_named(document, "Title").authored.token_bindings,
        BTreeMap::from([(BoundProperty::TextColor, token("ink"))])
    );
    // The swatch sits in a frame whose explicit mode (from the saved file)
    // is Dark, so its bound fill resolves to the dark value it shows.
    let dark = entity_named(document, "Dark").id;
    assert_eq!(document.token_mode_selections[&dark].len(), 1);
    let swatch = entity_named(document, "Swatch");
    assert_eq!(
        swatch.authored.token_bindings,
        BTreeMap::from([(BoundProperty::Fill, token("surface"))])
    );
    assert_eq!(swatch.authored.fill.unwrap().red, 23.0 / 255.0);
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .all(|entry| !entry.pointer.contains("boundVariables")),
        "{:?}",
        imported.report.fidelity
    );
}

#[test]
fn inline_variable_modes_select_the_same_values_as_the_saved_document() {
    let (mut snapshot, supplement, variables) = bound_fixture();
    let context = NodeContext {
        supplement: Some(&supplement),
        variables: Some(&variables),
    };
    let expected = import_nodes_in(&snapshot, &NodeCorrespondence::default(), context).unwrap();
    let dark = snapshot
        .roots
        .iter()
        .position(|node| node["name"] == "Dark")
        .unwrap();
    let host = snapshot.roots[dark]["id"].to_string();
    snapshot.roots[dark]["variableModes"] = json!(supplement.modes[&host]);
    let read = import_nodes_in(
        &snapshot,
        &NodeCorrespondence::default(),
        NodeContext {
            supplement: None,
            ..context
        },
    )
    .unwrap();
    assert_eq!(read.document, expected.document);
    snapshot.roots[dark]["variableModes"] = json!({});
    let result = import_nodes_in(&snapshot, &NodeCorrespondence::default(), context);
    assert!(
        matches!(result, Err(AdapterError::InvalidSnapshot(reason)) if reason.contains("variableModes"))
    );
}

#[test]
fn bindings_that_disagree_with_the_host_are_kept_as_extensions() {
    use nuif_core::BoundProperty;
    let (snapshot, _, variables) = bound_fixture();
    // Neither this snapshot nor the context supplies the Dark mode.
    let imported = import_nodes_in(
        &snapshot,
        &NodeCorrespondence::default(),
        NodeContext {
            supplement: None,
            variables: Some(&variables),
        },
    )
    .unwrap();
    let swatch = entity_named(&imported.document, "Swatch");
    assert!(
        !swatch
            .authored
            .token_bindings
            .contains_key(&BoundProperty::Fill)
    );
    let extension = &swatch.extensions.0[BINDINGS_NAMESPACE];
    let fields: Value = serde_json::from_slice(&extension.bytes).unwrap();
    assert_eq!(fields["fill"], json!("VariableID:1"));
    assert!(imported.report.fidelity.iter().any(|entry| {
        entry.pointer.ends_with("boundVariables/fill")
            && matches!(entry.status, Fidelity::Approximated { .. })
    }));
    // Without variables, every binding is kept as an extension.
    let plain = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let card = entity_named(&plain.document, "Card");
    assert!(card.authored.token_bindings.is_empty());
    assert!(card.extensions.0.contains_key(BINDINGS_NAMESPACE));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks rebinding, unbinding, rewriting, creation and refusals"
)]
fn token_binding_plans_bind_unbind_and_rebind() {
    use nuif_core::BoundProperty;
    let (snapshot, supplement, variables) = bound_fixture();
    let context = NodeContext {
        supplement: Some(&supplement),
        variables: Some(&variables),
    };
    let first = import_nodes_in(&snapshot, &NodeCorrespondence::default(), context).unwrap();
    let identity = plan_nodes_in(
        &first.document,
        &snapshot,
        &first.correspondence,
        &HostOptions::default(),
        context,
    )
    .unwrap();
    assert!(identity.steps.iter().all(|step| step.command == "node.set"));
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current = import_nodes_in(&host, &NodeCorrespondence::default(), context).unwrap();
    assert_eq!(current.document, first.document);
    let token = |name: &str| {
        current
            .document
            .tokens
            .values()
            .find(|token| token.name == name)
            .unwrap()
            .id
    };
    let plan_for = |document: &Document| {
        plan_nodes_in(
            document,
            &host,
            &current.correspondence,
            &HostOptions::default(),
            context,
        )
    };
    let commands = |plan: &NodePlan| -> Vec<(String, Value)> {
        plan.steps
            .iter()
            .map(|step| {
                (
                    step.command.clone(),
                    step.params.get("field").cloned().unwrap_or(Value::Null),
                )
            })
            .collect()
    };
    let card = entity_named(&current.document, "Card").id;

    // Rebind the fill to another token: its literal, then the binding.
    let mut rebound = current.document.clone();
    rebound
        .entities
        .get_mut(&card)
        .unwrap()
        .authored
        .token_bindings
        .insert(BoundProperty::Fill, token("ink"));
    rebound.refresh_token_bindings();
    let plan = plan_for(&rebound).unwrap();
    assert_eq!(
        commands(&plan),
        [
            ("node.set".to_owned(), Value::Null),
            ("variable.bind".to_owned(), json!("fill")),
        ]
    );
    let after = simulate_node_plan(&host, &plan).unwrap();
    let reread = import_nodes_in(&after, &plan.planned_correspondence, context).unwrap();
    assert_eq!(reread.document, rebound);

    // Unbind the gap: the literal stays.
    let mut unbound = current.document.clone();
    unbound
        .entities
        .get_mut(&card)
        .unwrap()
        .authored
        .token_bindings
        .remove(&BoundProperty::Gap);
    let plan = plan_for(&unbound).unwrap();
    assert_eq!(
        commands(&plan),
        [("variable.bind".to_owned(), json!("gap"))]
    );
    assert_eq!(plan.steps[0].params["variable"], Value::Null);

    // Writing the unbound top padding rewrites the padding, so the bound
    // horizontal padding is bound again.
    let mut padded = current.document.clone();
    padded
        .entities
        .get_mut(&card)
        .unwrap()
        .authored
        .layout
        .padding
        .top = 4.0;
    let plan = plan_for(&padded).unwrap();
    assert_eq!(
        commands(&plan),
        [
            ("node.set".to_owned(), Value::Null),
            ("variable.bind".to_owned(), json!("paddingHorizontal")),
        ]
    );
    let after = simulate_node_plan(&host, &plan).unwrap();
    let reread = import_nodes_in(&after, &plan.planned_correspondence, context).unwrap();
    assert_eq!(reread.document, padded);

    // A new bound rectangle.
    let mut created = current.document.clone();
    let chip = EntityId::new(3_030);
    let mut entity = nuif_core::Entity::new(
        chip,
        nuif_core::EntityKind::Shape(nuif_core::ShapeKind::Rectangle),
    );
    entity.name = Some("Chip".to_owned());
    entity.authored.width = nuif_core::SizeIntent::Fixed(10.0);
    entity.authored.height = nuif_core::SizeIntent::Fixed(10.0);
    entity
        .authored
        .token_bindings
        .insert(BoundProperty::Fill, token("surface"));
    created.entities.insert(chip, entity);
    created.roots.push(chip);
    created.refresh_token_bindings();
    let plan = plan_for(&created).unwrap();
    assert_eq!(
        commands(&plan),
        [
            ("node.create".to_owned(), Value::Null),
            ("variable.bind".to_owned(), json!("fill")),
        ]
    );

    // Token values and variable modes belong to other plans.
    let mut retoned = current.document.clone();
    retoned.tokens.get_mut(&token("space")).unwrap().value = nuif_core::PropertyValue::Real(9.0);
    retoned.refresh_token_bindings();
    assert!(format!("{}", plan_for(&retoned).unwrap_err()).contains("variables first"));
    let mut remoded = current.document.clone();
    remoded.token_mode_selections.clear();
    remoded.refresh_token_bindings();
    assert!(format!("{}", plan_for(&remoded).unwrap_err()).contains("modes are read-only"));
}

const STYLED: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-styled.json");

#[test]
fn styled_text_maps_and_keeps_its_named_style() {
    let snapshot = parse_node_snapshot(STYLED.as_bytes()).unwrap();
    let imported = import_nodes(&snapshot, &NodeCorrespondence::default()).unwrap();
    let document = &imported.document;
    let title = entity_named(document, "Title");
    assert_eq!(title.kind, nuif_core::EntityKind::Text);
    assert_eq!(title.authored.text.as_ref().unwrap().size, 20.0);
    let styles: Value =
        serde_json::from_slice(&title.extensions.0[STYLES_NAMESPACE].bytes).unwrap();
    assert_eq!(styles, json!({"text": "S:1"}));
    // Partly styled text is rich text.
    assert!(matches!(
        entity_named(document, "Mixed").kind,
        nuif_core::EntityKind::Unknown(_)
    ));

    let identity = plan_nodes(
        document,
        &snapshot,
        &imported.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current = import_nodes(&host, &NodeCorrespondence::default()).unwrap();
    let id = entity_named(&current.document, "Title").id;
    let mut retitled = current.document.clone();
    retitled
        .entities
        .get_mut(&id)
        .unwrap()
        .authored
        .text
        .as_mut()
        .unwrap()
        .content = "Another title".to_owned();
    let plan = plan_nodes(
        &retitled,
        &host,
        &current.correspondence,
        &HostOptions::default(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].params["characters"], json!("Another title"));
    let mut resized = current.document.clone();
    resized
        .entities
        .get_mut(&id)
        .unwrap()
        .authored
        .text
        .as_mut()
        .unwrap()
        .size = 24.0;
    let refused = plan_nodes(
        &resized,
        &host,
        &current.correspondence,
        &HostOptions::default(),
    )
    .unwrap_err();
    assert!(format!("{refused}").contains("named style"));
}

const BOUND_SET: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-bound-set.json");
const BOUND_SET_SAVED: &str =
    include_str!("../../../adapters/figcraft/fixtures/nodes-bound-set-saved.json");
const BOUND_SET_VARIABLES: &str =
    include_str!("../../../adapters/figcraft/fixtures/variables-bound-set.json");

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks variant overrides, instance rebinding, identity and a rebind plan"
)]
fn variants_and_instances_rebind_and_swap_through_overrides() {
    use nuif_core::{BoundProperty, EntityKind, OverrideValue};
    let variables = import_snapshot(
        &parse_snapshot(BOUND_SET_VARIABLES.as_bytes()).unwrap(),
        &VariablesCorrespondence::default(),
    )
    .unwrap();
    let context = VariablesContext {
        tokens: variables.document,
        correspondence: variables.correspondence,
    };
    let supplement = parse_saved_document(BOUND_SET_SAVED.as_bytes()).unwrap();
    let snapshot = parse_node_snapshot(BOUND_SET.as_bytes()).unwrap();
    let node_context = NodeContext {
        supplement: Some(&supplement),
        variables: Some(&context),
    };
    let imported =
        import_nodes_in(&snapshot, &NodeCorrespondence::default(), node_context).unwrap();
    let document = &imported.document;
    let token = |name: &str| {
        document
            .tokens
            .values()
            .find(|token| token.name == name)
            .unwrap()
            .id
    };
    let component = |name: &str| {
        document
            .entities
            .values()
            .find(|entity| {
                entity.kind == EntityKind::Component && entity.name.as_deref() == Some(name)
            })
            .unwrap()
    };
    let button = component("Button");
    let definition = button.authored.component.as_ref().unwrap();
    assert_eq!(definition.variants.len(), 1);
    let values: Vec<&OverrideValue> = definition.variants[0]
        .overrides
        .iter()
        .map(|item| &item.value)
        .collect();
    // The Danger variant binds the fill to another variable and shows
    // another icon component; the literal fill follows the binding.
    assert_eq!(
        values,
        [
            &OverrideValue::Binding {
                property: BoundProperty::Fill,
                token: Some(token("danger")),
            },
            &OverrideValue::Component(component("Square").id),
        ]
    );
    // The rebound instance carries a binding override and no literal.
    let rebound = instance_named(document, 120.0);
    let overrides = &rebound.authored.instance.as_ref().unwrap().overrides;
    assert_eq!(overrides.len(), 1);
    assert_eq!(
        overrides[0].value,
        OverrideValue::Binding {
            property: BoundProperty::Fill,
            token: Some(token("danger")),
        }
    );
    // NUIF's expansion agrees with what FigCraft shows.
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .all(|entry| !entry.pointer.ends_with("/children")
                || !matches!(entry.status, Fidelity::Approximated { .. })),
        "{:?}",
        imported.report.fidelity
    );
    let expanded = nuif_core::expand_instances(document).unwrap().document;
    let danger = instance_named(document, 60.0);
    assert_eq!(
        expanded.entities[&danger.id].authored.fill,
        expanded.entities[&rebound.id].authored.fill
    );

    // Identity and a no-op round trip.
    let identity = plan_nodes_in(
        document,
        &snapshot,
        &imported.correspondence,
        &HostOptions::default(),
        node_context,
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current = import_nodes_in(&host, &NodeCorrespondence::default(), node_context).unwrap();
    assert_eq!(&current.document, document);

    // Rebinding the plain instance's fill is one variable.bind on it.
    let mut edited = current.document.clone();
    let rebinding = instance_named(&edited, 0.0).id;
    edited
        .entities
        .get_mut(&rebinding)
        .unwrap()
        .authored
        .instance = Some(nuif_core::InstanceState {
        parameters: BTreeMap::new(),
        overrides: vec![nuif_core::Override {
            path: Vec::new(),
            value: OverrideValue::Binding {
                property: BoundProperty::Fill,
                token: Some(token("danger")),
            },
        }],
    });
    let plan = plan_nodes_in(
        &edited,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        node_context,
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].command, "variable.bind");
    let after = simulate_node_plan(&host, &plan).unwrap();
    let reread = import_nodes_in(&after, &plan.planned_correspondence, node_context).unwrap();
    assert_eq!(reread.document, edited);
}

const NESTED: &str = include_str!("../../../adapters/figcraft/fixtures/nodes-nested.json");
const NESTED_SAVED: &str =
    include_str!("../../../adapters/figcraft/fixtures/nodes-nested-saved.json");

#[test]
fn nested_instance_values_map_to_parameter_overrides() {
    use nuif_core::{EntityKind, OverrideValue, ParameterValue, materialized_id};
    let snapshot = parse_node_snapshot(NESTED.as_bytes()).unwrap();
    let supplement = parse_saved_document(NESTED_SAVED.as_bytes()).unwrap();
    let imported =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let document = &imported.document;
    let row = document
        .entities
        .values()
        .find(|entity| {
            entity.kind == EntityKind::Component && entity.name.as_deref() == Some("Row")
        })
        .unwrap();
    let nested = row.children[0];
    let variant = &row.authored.component.as_ref().unwrap().variants[0];
    assert_eq!(
        variant
            .overrides
            .iter()
            .map(|item| (&item.path, &item.value))
            .collect::<Vec<_>>(),
        [(
            &vec![nested],
            &OverrideValue::Parameter {
                name: "Text".to_owned(),
                value: ParameterValue::Text("Active".to_owned()),
            }
        )]
    );
    let custom = instance_named(document, 160.0);
    assert_eq!(
        custom.authored.instance.as_ref().unwrap().overrides[0].value,
        OverrideValue::Parameter {
            name: "Text".to_owned(),
            value: ParameterValue::Text("Custom".to_owned()),
        }
    );
    // The plain instance has no state, and the expansion matches the host.
    assert_eq!(instance_named(document, 100.0).authored.instance, None);
    assert!(
        imported
            .report
            .fidelity
            .iter()
            .all(|entry| !entry.pointer.ends_with("/children")
                || !matches!(entry.status, Fidelity::Approximated { .. })),
        "{:?}",
        imported.report.fidelity
    );
    let chip_label = document
        .entities
        .values()
        .find(|entity| {
            entity.name.as_deref() == Some("Label") && !entity.authored.bindings.is_empty()
        })
        .unwrap()
        .id;
    let expanded = nuif_core::expand_instances(document).unwrap().document;
    let label = materialized_id(custom.id, &[nested, chip_label]);
    assert_eq!(
        expanded.entities[&label]
            .authored
            .text
            .as_ref()
            .unwrap()
            .content,
        "Custom"
    );

    // Resetting the nested value is one resetOverride of its props group.
    let identity = plan_nodes_with(
        document,
        &snapshot,
        &imported.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &identity).unwrap();
    let current =
        import_nodes_with(&host, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    assert_eq!(&current.document, document);
    let mut reset = current.document.clone();
    reset
        .entities
        .get_mut(&custom.id)
        .unwrap()
        .authored
        .instance = None;
    let plan = plan_nodes_with(
        &reset,
        &host,
        &current.correspondence,
        &HostOptions::default(),
        Some(&supplement),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].params["group"], json!("props"));
}

#[test]
fn structural_variants_preserve_separate_trees_and_plan_instance_selection() {
    use nuif_core::{EntityKind, ParameterValue};
    let (source, supplement) = set_fixture();
    let mut snapshot = complete_snapshot(&source);
    let large = &mut snapshot.roots[0]["children"][1];
    large["children"].as_array_mut().unwrap().push(json!({
        "id": 22, "type": "RECTANGLE", "name": "Large-only badge", "width": 15, "height": 10
    }));
    large.as_object_mut().unwrap().remove("childCount");
    let shown = snapshot
        .roots
        .iter_mut()
        .find(|root| root["id"] == 9)
        .unwrap();
    shown["children"].as_array_mut().unwrap().push(json!({
        "id": 23, "type": "RECTANGLE", "name": "Large-only badge", "width": 15, "height": 10
    }));

    let original =
        import_nodes_with(&snapshot, &NodeCorrespondence::default(), Some(&supplement)).unwrap();
    let mapping = &original.correspondence.nodes;
    let definition = &original.document.entities[&mapping["5"]];
    let branch = mapping["6"];
    assert_eq!(definition.kind, EntityKind::Component);
    assert_eq!(
        definition.authored.component.as_ref().unwrap().variants[0].alternate_tree,
        Some(branch)
    );
    let instance = &original.document.entities[&mapping["9"]];
    let expanded = nuif_core::expand_instances(&original.document)
        .unwrap()
        .document;
    assert_eq!(expanded.entities[&instance.id].children.len(), 3);
    assert!(
        expanded
            .entities
            .contains_key(&nuif_core::materialized_id(instance.id, &[mapping["22"]]))
    );

    let options = HostOptions::default();
    let link = plan_nodes_with(
        &original.document,
        &snapshot,
        &original.correspondence,
        &options,
        Some(&supplement),
    )
    .unwrap();
    let host = simulate_node_plan(&snapshot, &link).unwrap();
    let mut wanted = original.document.clone();
    let instance = wanted.entities.get_mut(&mapping["12"]).unwrap();
    instance.authored.instance = Some(nuif_core::InstanceState {
        parameters: BTreeMap::from([("Size".to_owned(), ParameterValue::Enum("Large".to_owned()))]),
        overrides: Vec::new(),
    });
    let plan = plan_nodes_with(
        &wanted,
        &host,
        &link.planned_correspondence,
        &options,
        Some(&supplement),
    )
    .unwrap();
    let simulated = simulate_node_plan(&host, &plan).unwrap();
    let imported =
        import_nodes_with(&simulated, &plan.planned_correspondence, Some(&supplement)).unwrap();
    assert_eq!(imported.document, wanted);
    wanted.entities.get_mut(&branch).unwrap().name = Some("Forbidden branch edit".to_owned());
    assert!(matches!(
        plan_nodes_with(&wanted, &host, &link.planned_correspondence, &options, Some(&supplement)),
        Err(AdapterError::UnsupportedDocument(reason)) if reason.contains("structurally varied")
    ));
}
