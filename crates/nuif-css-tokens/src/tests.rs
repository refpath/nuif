use super::*;
use nuif_adapter::CorrespondenceTarget;
use nuif_core::{Fidelity, PropertyValue, Token, TokenCollection, TokenType, srgb_color_value};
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

fn scope(selector: &str, mode: Option<&str>) -> ModeScope {
    ModeScope {
        selector: selector.to_owned(),
        collection: None,
        mode: mode.map(str::to_owned),
    }
}

fn collection_profile(name: &str, modes: &[&str]) -> CollectionProfile {
    CollectionProfile {
        name: name.to_owned(),
        modes: modes.iter().map(|mode| (*mode).to_owned()).collect(),
    }
}

fn profile() -> CssTokenProfile {
    CssTokenProfile {
        collections: vec![collection_profile("Colour", &["Light", "Dark"])],
        scopes: vec![scope(":root", None), scope(".dark", Some("Dark"))],
        root_font_size_px: Some(16.0),
        string_tokens: Vec::new(),
    }
}

fn token(name: &str) -> EntityId {
    derived_id(&["token", "Colour", name])
}

fn mode(name: &str) -> EntityId {
    derived_id(&["mode", "Colour", name])
}

fn collection_id() -> EntityId {
    derived_id(&["collection", "Colour"])
}

fn collection(document: &Document) -> &TokenCollection {
    &document.token_collections[&collection_id()]
}

fn hex(r: u8, g: u8, b: u8) -> PropertyValue {
    srgb_color_value(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        1.0,
    )
}

fn set_mode_value(document: &mut Document, name: &str, mode_name: &str, value: PropertyValue) {
    document
        .token_collections
        .get_mut(&collection_id())
        .unwrap()
        .tokens
        .get_mut(&token(name))
        .unwrap()
        .mode_values
        .insert(mode(mode_name), value);
}

fn statuses(report: &AdapterReport, wanted: fn(&Fidelity) -> bool) -> Vec<String> {
    report
        .fidelity
        .iter()
        .filter(|entry| wanted(&entry.status))
        .map(|entry| entry.pointer.clone())
        .collect()
}

fn is_unsupported(status: &Fidelity) -> bool {
    matches!(status, Fidelity::Unsupported { .. })
}

fn is_approximated(status: &Fidelity) -> bool {
    matches!(status, Fidelity::Approximated { .. })
}

#[test]
fn import_maps_base_and_mode_scopes_with_independent_expected_values() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let document = &imported.document;
    assert_eq!(document.schema_version, 2);
    assert_eq!(document.tokens.len(), 5);
    assert_eq!(document.tokens[&token("surface")].value, hex(255, 255, 255));
    assert_eq!(document.tokens[&token("ink")].value, hex(23, 23, 23));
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
    assert_eq!(members[&token("radius-md")].mode_values.len(), 0);
    assert_eq!(members[&token("leading")].token_type, TokenType::Number);
    assert_eq!(
        members[&token("surface")].mode_values[&mode("Dark")],
        hex(23, 23, 23)
    );
    assert_eq!(
        members[&token("ink")].mode_values[&mode("Dark")],
        srgb_color_value(245.0 / 255.0, 245.0 / 255.0, 245.0 / 255.0, 0.5)
    );
    assert_eq!(
        members[&token("accent")].mode_values[&mode("Dark")],
        PropertyValue::Token(token("surface"))
    );

    let report = &imported.retentive.report;
    assert_eq!(report.correspondences.len(), 10);
    assert!(report.unmapped_source_preserved);
    assert_eq!(
        statuses(report, is_unsupported),
        [
            "/css/source/custom_properties/--brand",
            "/css/source/custom_properties/--color-surface",
            "/css/source/custom_properties/--only-dark",
        ]
    );
    let dark_surface = report
        .correspondences
        .iter()
        .find(|record| {
            record.target
                == CorrespondenceTarget::Token {
                    id: token("surface"),
                }
                && record.pointer.ends_with(&mode("Dark").to_string())
        })
        .unwrap();
    assert_eq!(
        &SOURCE[dark_surface.span.start..dark_surface.span.end],
        "#171717"
    );
}

#[test]
fn equal_mode_values_collapse_to_the_default() {
    let imported =
        import_source(":root { --x: #fff; }\n.dark { --x: #FFFFFF; }", &profile()).unwrap();
    assert_eq!(
        collection(&imported.document).tokens[&token("x")]
            .mode_values
            .len(),
        0
    );
}

#[test]
fn shared_base_with_per_mode_overrides_follows_cascade_order() {
    let source = ":root {\n  --a: #111111;\n  --b: #222222;\n}\n:root:not(.dark) {\n  --a: #eeeeee;\n}\n.dark {\n  --b: #333333;\n}\n";
    let profile = CssTokenProfile {
        collections: vec![collection_profile("Colour", &["Dark", "Light"])],
        scopes: vec![
            scope(":root", None),
            scope(":root:not(.dark)", Some("Light")),
            scope(".dark", Some("Dark")),
        ],
        root_font_size_px: None,
        string_tokens: Vec::new(),
    };
    let imported = import_source(source, &profile).unwrap();
    let document = &imported.document;
    let members = &collection(document).tokens;
    assert_eq!(document.tokens[&token("a")].value, hex(0x11, 0x11, 0x11));
    assert_eq!(
        members[&token("a")].mode_values[&mode("Light")],
        hex(0xee, 0xee, 0xee)
    );
    assert_eq!(document.tokens[&token("b")].value, hex(0x33, 0x33, 0x33));
    assert_eq!(
        members[&token("b")].mode_values[&mode("Light")],
        hex(0x22, 0x22, 0x22)
    );

    let reversed = ".dark { --a: #000000; }\n:root { --a: #ffffff; }";
    let imported = import_source(reversed, &profile).unwrap();
    assert_eq!(imported.document.tokens.len(), 0);
    assert_eq!(
        statuses(&imported.retentive.report, is_unsupported),
        ["/css/source/custom_properties/--a"]
    );
}

#[test]
fn fallbacks_and_rem_values_import_and_write_back_exactly() {
    let source = ":root {\n  --primary: var(--brand-500, #3b82f6);\n  --ring: var(--primary, #000000);\n  --radius: 0.375rem;\n}\n";
    let imported = import_source(source, &profile()).unwrap();
    let document = &imported.document;
    assert_eq!(
        document.tokens[&token("primary")].value,
        hex(0x3b, 0x82, 0xf6)
    );
    assert_eq!(
        document.tokens[&token("ring")].value,
        PropertyValue::Token(token("primary"))
    );
    assert_eq!(
        document.tokens[&token("radius")].value,
        PropertyValue::Real(6.0)
    );
    assert_eq!(
        statuses(&imported.retentive.report, is_approximated).len(),
        2
    );

    let mut edited = document.clone();
    edited.tokens.get_mut(&token("primary")).unwrap().value = hex(0x25, 0x63, 0xeb);
    edited.tokens.get_mut(&token("radius")).unwrap().value = PropertyValue::Real(8.0);
    let synced = synchronize(&imported.retentive, &edited, &profile()).unwrap();
    assert_eq!(
        synced.source,
        source
            .replacen("#3b82f6", "#2563eb", 1)
            .replacen("0.375rem", "0.5rem", 1)
    );
}

#[test]
fn later_sources_override_earlier_sources() {
    let sources = [
        CssSource {
            name: "tokens.css".to_owned(),
            text: ":root {\n  --a: #ffffff;\n  --b: 4px;\n}\n".to_owned(),
        },
        CssSource {
            name: "overrides.css".to_owned(),
            text: ":root {\n  --a: #000000;\n}\n".to_owned(),
        },
    ];
    let imported = import_sources(&sources, &profile()).unwrap();
    assert_eq!(imported.document.tokens[&token("a")].value, hex(0, 0, 0));

    let mut edited = imported.document.clone();
    edited.tokens.get_mut(&token("a")).unwrap().value = hex(0x10, 0x10, 0x10);
    let synced = synchronize_sources(&imported.retained, &edited, &profile()).unwrap();
    assert_eq!(synced.sources[0].text, sources[0].text);
    assert_eq!(synced.sources[1].text, ":root {\n  --a: #101010;\n}\n");
}

#[test]
fn unchanged_synchronization_is_a_byte_fixpoint() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let synced = synchronize(&imported.retentive, &imported.document, &profile()).unwrap();
    assert_eq!(synced.edits, []);
    assert_eq!(synced.source, SOURCE);
}

#[test]
fn value_alias_and_dimension_edits_change_only_their_spans() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let mut edited = imported.document.clone();
    set_mode_value(&mut edited, "surface", "Dark", hex(0, 0, 0));
    edited.tokens.get_mut(&token("accent")).unwrap().value = PropertyValue::Token(token("surface"));
    edited.tokens.get_mut(&token("radius-md")).unwrap().value = PropertyValue::Real(8.5);
    let synced = synchronize(&imported.retentive, &edited, &profile()).unwrap();
    assert_eq!(synced.edits.len(), 3);
    assert_eq!(
        synced.source,
        SOURCE
            .replacen("--surface:   #171717;", "--surface:   #000000;", 1)
            .replacen("--accent: var(--ink);", "--accent: var(--surface);", 1)
            .replacen("--radius-md: 6px;", "--radius-md: 8.5px;", 1)
    );
}

#[test]
fn diverging_and_new_tokens_are_inserted_into_scope_blocks() {
    let imported = import_source(SOURCE, &profile()).unwrap();
    let mut edited = imported.document.clone();
    set_mode_value(&mut edited, "radius-md", "Dark", PropertyValue::Real(4.0));
    let foreign = EntityId::new(42);
    edited.tokens.insert(
        foreign,
        Token {
            id: foreign,
            name: "gap-lg".to_owned(),
            value: PropertyValue::Real(24.0),
        },
    );
    edited
        .token_collections
        .get_mut(&collection_id())
        .unwrap()
        .tokens
        .insert(
            foreign,
            nuif_core::CollectionToken {
                token_type: TokenType::Dimension,
                mode_values: BTreeMap::from([(mode("Dark"), PropertyValue::Real(20.0))]),
            },
        );
    let retained = RetainedSources {
        sources: vec![CssSource {
            name: "source".to_owned(),
            text: SOURCE.to_owned(),
        }],
        document: imported.document.clone(),
        reports: vec![imported.retentive.report.clone()],
    };
    let synced = synchronize_sources(&retained, &edited, &profile()).unwrap();
    assert_eq!(
        synced.remapped,
        BTreeMap::from([(foreign, token("gap-lg"))])
    );
    assert_eq!(
        synced.sources[0].text,
        SOURCE
            .replacen(
                "  color-scheme: light;\n}",
                "  color-scheme: light;\n  --gap-lg: 24px;\n}",
                1
            )
            .replacen(
                "  --only-dark: #000000;\n}",
                "  --only-dark: #000000;\n  --radius-md: 4px;\n  --gap-lg: 20px;\n}",
                1
            )
    );
}

#[test]
fn stale_structural_and_unrepresentable_edits_are_refused() {
    let imported = import_source(SOURCE, &profile()).unwrap();

    let mut stale = imported.retentive.clone();
    stale.source = stale.source.replacen("#FFF", "#FFE", 1);
    assert!(matches!(
        synchronize(&stale, &imported.document, &profile()),
        Err(AdapterError::StaleSource)
    ));

    let mut renamed = imported.document.clone();
    renamed.tokens.get_mut(&token("surface")).unwrap().name = "canvas".to_owned();
    assert!(matches!(
        synchronize(&imported.retentive, &renamed, &profile()),
        Err(AdapterError::UnsupportedChange(_))
    ));

    let mut removed = imported.document.clone();
    removed.tokens.remove(&token("leading"));
    removed
        .token_collections
        .get_mut(&collection_id())
        .unwrap()
        .tokens
        .remove(&token("leading"));
    assert!(matches!(
        synchronize(&imported.retentive, &removed, &profile()),
        Err(AdapterError::UnsupportedChange(_))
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
        statuses(&imported.retentive.report, is_unsupported),
        [
            "/css/source/custom_properties/--a",
            "/css/source/custom_properties/--b",
            "/css/source/custom_properties/--c",
            "/css/source/custom_properties/--d",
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
    duplicate.scopes.push(scope(" :root ", Some("Light")));
    assert!(matches!(
        import_source(SOURCE, &duplicate),
        Err(AdapterError::InvalidProfile(_))
    ));
    let mut unknown_mode = profile();
    unknown_mode.scopes.push(scope(".hc", Some("Contrast")));
    assert!(matches!(
        import_source(SOURCE, &unknown_mode),
        Err(AdapterError::InvalidProfile(_))
    ));
    let too_many: Vec<CssSource> = (0..=MAX_SOURCES)
        .map(|index| CssSource {
            name: format!("s{index}"),
            text: String::new(),
        })
        .collect();
    assert!(matches!(
        import_sources(&too_many, &profile()),
        Err(AdapterError::InvalidSources(_))
    ));
}

#[test]
fn primitives_and_semantic_tokens_map_to_separate_collections() {
    let source = "@theme {\n  --brand-500: #3b82f6;\n  --brand-600: #2563eb;\n}\n:root {\n  --primary: var(--brand-500);\n}\n.dark {\n  --primary: var(--brand-600);\n}\n";
    let mut profile = profile();
    profile
        .collections
        .push(collection_profile("Palette", &["Value"]));
    profile.scopes.push(ModeScope {
        selector: "@theme".to_owned(),
        collection: Some("Palette".to_owned()),
        mode: None,
    });
    let imported = import_source(source, &profile).unwrap();
    let document = &imported.document;
    let brand = derived_id(&["token", "Palette", "brand-500"]);
    let brand_dark = derived_id(&["token", "Palette", "brand-600"]);
    let palette = &document.token_collections[&derived_id(&["collection", "Palette"])];
    assert!(palette.tokens.contains_key(&brand));
    assert_eq!(
        document.tokens[&token("primary")].value,
        PropertyValue::Token(brand)
    );
    assert_eq!(
        collection(document).tokens[&token("primary")].mode_values[&mode("Dark")],
        PropertyValue::Token(brand_dark)
    );

    let mut edited = document.clone();
    edited.tokens.get_mut(&brand).unwrap().value = hex(0x1d, 0x4e, 0xd8);
    let new = EntityId::new(7);
    edited.tokens.insert(
        new,
        Token {
            id: new,
            name: "brand-700".to_owned(),
            value: hex(0x1e, 0x40, 0xaf),
        },
    );
    edited
        .token_collections
        .get_mut(&derived_id(&["collection", "Palette"]))
        .unwrap()
        .tokens
        .insert(
            new,
            nuif_core::CollectionToken {
                token_type: TokenType::Color,
                mode_values: BTreeMap::new(),
            },
        );
    let retained = RetainedSources {
        sources: vec![CssSource {
            name: "source".to_owned(),
            text: source.to_owned(),
        }],
        document: document.clone(),
        reports: vec![imported.retentive.report.clone()],
    };
    let synced = synchronize_sources(&retained, &edited, &profile).unwrap();
    assert_eq!(
        synced.remapped,
        BTreeMap::from([(new, derived_id(&["token", "Palette", "brand-700"]))])
    );
    assert_eq!(
        synced.sources[0].text,
        source
            .replacen("--brand-500: #3b82f6;", "--brand-500: #1d4ed8;", 1)
            .replacen(
                "  --brand-600: #2563eb;\n}",
                "  --brand-600: #2563eb;\n  --brand-700: #1e40af;\n}",
                1
            )
    );

    let multi_mode_target = "@theme {\n  --brand-500: #3b82f6;\n}\n:root {\n  --surface: #ffffff;\n}\n.dark {\n  --surface: #000000;\n}\n.hc {\n  --accent: var(--surface);\n}\n";
    let mut cross = profile.clone();
    cross
        .collections
        .push(collection_profile("Contrast", &["Base"]));
    cross.scopes.push(ModeScope {
        selector: ".hc".to_owned(),
        collection: Some("Contrast".to_owned()),
        mode: None,
    });
    let imported = import_source(multi_mode_target, &cross).unwrap();
    assert_eq!(
        statuses(&imported.retentive.report, is_unsupported),
        ["/css/source/custom_properties/--accent"]
    );
}

#[test]
fn declared_string_tokens_keep_their_exact_text() {
    let source = ":root {\n  --duration-fast: 150ms;\n  --ease-default: cubic-bezier(0.4, 0, 0.2, 1);\n  --font-sans: \"Inter\", system-ui, sans-serif;\n  --font-display: var(--font-sans);\n  --shadow-sm: 0 1px 2px rgba(10, 10, 10, 0.08);\n}\n";
    let mut profile = profile();
    profile.string_tokens = vec![
        "duration-*".to_owned(),
        "ease-*".to_owned(),
        "font-*".to_owned(),
        "shadow-sm".to_owned(),
    ];
    let imported = import_source(source, &profile).unwrap();
    let document = &imported.document;
    assert_eq!(
        document.tokens[&token("font-sans")].value,
        PropertyValue::String("\"Inter\", system-ui, sans-serif".to_owned())
    );
    assert_eq!(
        document.tokens[&token("font-display")].value,
        PropertyValue::Token(token("font-sans"))
    );
    assert_eq!(
        collection(document).tokens[&token("duration-fast")].token_type,
        TokenType::String
    );
    assert_eq!(
        statuses(&imported.retentive.report, is_unsupported),
        Vec::<String>::new()
    );

    let mut edited = document.clone();
    edited
        .tokens
        .get_mut(&token("duration-fast"))
        .unwrap()
        .value = PropertyValue::String("120ms".to_owned());
    let synced = synchronize(&imported.retentive, &edited, &profile).unwrap();
    assert_eq!(synced.source, source.replacen("150ms", "120ms", 1));

    edited
        .tokens
        .get_mut(&token("duration-fast"))
        .unwrap()
        .value = PropertyValue::String("1ms; color: red".to_owned());
    assert!(matches!(
        synchronize(&imported.retentive, &edited, &profile),
        Err(AdapterError::UnrepresentableValue { .. })
    ));
}
