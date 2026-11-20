use super::*;
use nuif_core::{TokenType, srgb_color_value};
use std::fmt::Write as _;

const SOURCE: &str = "/* Synthetic token sheet for nuif-css-tokens-0. */
@import url(\"base.css\");

@theme inline {
  --color-surface: var(--surface);
}

:root {
  /* light surfaces */
  --surface: #FFF;
  --ink: rgb(23, 23, 23);
  --accent: var(--ink);
  --radius-md: 6px;
  --leading: 1.5;
  --brand: oklch(0.7 0.1 250);
  color-scheme: light;
}

.dark {
  --surface:   #171717;
  --ink: rgb(245 245 245 / 50%);
  --accent: var(--surface);
  --only-dark: #000000;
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

fn token(name: &str) -> EntityId {
    derived_id(&["token", "Colour", name])
}

fn mode(name: &str) -> EntityId {
    derived_id(&["mode", "Colour", name])
}

fn collection(document: &Document) -> &TokenCollection {
    document
        .token_collections
        .get(&derived_id(&["collection", "Colour"]))
        .expect("collection is imported")
}

fn unsupported_pointers(report: &AdapterReport) -> Vec<String> {
    report
        .fidelity
        .iter()
        .filter(|entry| matches!(entry.status, Fidelity::Unsupported { .. }))
        .map(|entry| entry.pointer.clone())
        .collect()
}

#[test]
fn import_maps_declared_scopes_with_independent_expected_values() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let document = &imported.document;
    assert_eq!(document.schema_version, 2);
    assert_eq!(
        document.tokens[&token("surface")].value,
        srgb_color_value(1.0, 1.0, 1.0, 1.0)
    );
    assert_eq!(
        document.tokens[&token("ink")].value,
        srgb_color_value(23.0 / 255.0, 23.0 / 255.0, 23.0 / 255.0, 1.0)
    );
    assert_eq!(
        document.tokens[&token("accent")].value,
        PropertyValue::Token(token("ink"))
    );
    assert_eq!(
        document.tokens[&token("radius-md")].value,
        PropertyValue::Real(6.0)
    );
    let members = &collection(document).tokens;
    assert_eq!(
        members[&token("radius-md")].token_type,
        TokenType::Dimension
    );
    assert_eq!(members[&token("leading")].token_type, TokenType::Number);
    assert_eq!(members[&token("accent")].token_type, TokenType::Color);
    assert_eq!(
        members[&token("surface")].mode_values[&mode("Dark")],
        srgb_color_value(23.0 / 255.0, 23.0 / 255.0, 23.0 / 255.0, 1.0)
    );
    assert_eq!(
        members[&token("ink")].mode_values[&mode("Dark")],
        srgb_color_value(245.0 / 255.0, 245.0 / 255.0, 245.0 / 255.0, 0.5)
    );
    assert_eq!(
        members[&token("accent")].mode_values[&mode("Dark")],
        PropertyValue::Token(token("surface"))
    );
    assert_eq!(document.tokens.len(), 5);

    let report = &imported.retentive.report;
    assert_eq!(report.correspondences.len(), 8);
    assert!(report.unmapped_source_preserved);
    assert_eq!(
        unsupported_pointers(report),
        [
            "/css/custom_properties/--brand",
            "/css/custom_properties/--color-surface",
            "/css/custom_properties/--only-dark",
        ]
    );
    let surface_dark = report
        .correspondences
        .iter()
        .find(|record| {
            record.pointer.ends_with(&mode("Dark").to_string())
                && record.target
                    == CorrespondenceTarget::Token {
                        id: token("surface"),
                    }
        })
        .unwrap();
    assert_eq!(
        &SOURCE[surface_dark.span.start..surface_dark.span.end],
        "#171717"
    );
}

#[test]
fn unchanged_synchronization_is_a_byte_fixpoint() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let synced = synchronize(&imported.retentive, &imported.document, &profile()).unwrap();
    assert_eq!(synced.edits, []);
    assert_eq!(synced.source, SOURCE);
}

#[test]
fn one_value_edit_changes_exactly_one_span() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let mut edited = imported.document.clone();
    let collection_id = derived_id(&["collection", "Colour"]);
    edited
        .token_collections
        .get_mut(&collection_id)
        .unwrap()
        .tokens
        .get_mut(&token("surface"))
        .unwrap()
        .mode_values
        .insert(mode("Dark"), srgb_color_value(0.0, 0.0, 0.0, 1.0));
    let synced = synchronize(&imported.retentive, &edited, &profile()).unwrap();
    assert_eq!(synced.edits.len(), 1);
    assert_eq!(
        synced.source,
        SOURCE.replacen("--surface:   #171717;", "--surface:   #000000;", 1)
    );
}

#[test]
fn alias_and_dimension_edits_write_profile_syntax() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let mut edited = imported.document.clone();
    edited.tokens.get_mut(&token("accent")).unwrap().value = PropertyValue::Token(token("surface"));
    edited.tokens.get_mut(&token("radius-md")).unwrap().value = PropertyValue::Real(8.5);
    let synced = synchronize(&imported.retentive, &edited, &profile()).unwrap();
    assert_eq!(synced.edits.len(), 2);
    assert_eq!(
        synced.source,
        SOURCE
            .replacen("--accent: var(--ink);", "--accent: var(--surface);", 1)
            .replacen("--radius-md: 6px;", "--radius-md: 8.5px;", 1)
    );
}

#[test]
fn stale_unmapped_and_unrepresentable_edits_are_refused() {
    let imported = import_source(SOURCE, &profile()).unwrap();

    let mut stale = imported.retentive.clone();
    stale.source = stale.source.replacen("#FFF", "#FFE", 1);
    assert!(matches!(
        synchronize(&stale, &imported.document, &profile()),
        Err(AdapterError::StaleSource)
    ));

    let mut structural = imported.document.clone();
    structural.tokens.get_mut(&token("surface")).unwrap().name = "canvas".to_owned();
    assert!(matches!(
        synchronize(&imported.retentive, &structural, &profile()),
        Err(AdapterError::UnmappedChanges { .. })
    ));

    let mut fractional = imported.document.clone();
    fractional.tokens.get_mut(&token("surface")).unwrap().value =
        srgb_color_value(0.3, 0.3, 0.3, 1.0);
    assert!(matches!(
        synchronize(&imported.retentive, &fractional, &profile()),
        Err(AdapterError::UnrepresentableValue { .. })
    ));
}

#[test]
fn ambiguous_and_cyclic_declarations_are_reported_not_imported() {
    let source = ":root { --a: var(--b); --b: var(--a); --c: #fff; --c: #000; --d: 1px; }\n.dark { --d: #fff; }";
    let imported = import_source(source, &profile()).unwrap();
    assert_eq!(imported.document.tokens.len(), 0);
    assert_eq!(
        unsupported_pointers(&imported.retentive.report),
        [
            "/css/custom_properties/--a",
            "/css/custom_properties/--b",
            "/css/custom_properties/--c",
            "/css/custom_properties/--d",
        ]
    );
}

#[test]
fn hostile_and_limit_inputs_are_refused() {
    assert!(matches!(
        import_source(&" ".repeat(MAX_SOURCE_BYTES + 1), &profile()),
        Err(AdapterError::SourceTooLarge)
    ));
    assert!(matches!(
        import_source(":root { --a: #fff; /* open", &profile()),
        Err(AdapterError::Syntax { .. })
    ));
    assert!(matches!(
        import_source(":root { --a: #fff; ", &profile()),
        Err(AdapterError::Syntax { .. })
    ));
    let mut over = String::new();
    for index in 0..=MAX_TOKENS {
        write!(over, "--t{index}: {index};").unwrap();
    }
    assert!(matches!(
        import_source(&format!(":root {{{over}}}"), &profile()),
        Err(AdapterError::TooManyTokens)
    ));
    let mut duplicate = profile();
    duplicate.scopes.push(ModeScope {
        selector: " :root ".to_owned(),
        mode: "Other".to_owned(),
    });
    assert!(matches!(
        import_source(SOURCE, &duplicate),
        Err(AdapterError::InvalidProfile(_))
    ));
}
