//! RFC 0014 schema-version and RFC 0015 token-collection semantics at the
//! public patch boundary.

use nuif_codec::{CanonicalText, Decoder as _, DeterministicCbor, Encoder as _, canonical_hash};
use nuif_core::{
    CollectionToken, Document, Entity, EntityId, EntityKind, Extensions, OpaqueEncoding,
    OpaquePayload, PROFILE0_MAX_TOKEN_MODES, PropertyValue, Severity, Token, TokenCollection,
    TokenMode, TokenType, resolve_token_value, srgb_color_value, validate,
};
use nuif_protocol::{ApplyError, Operation, Patch, Transaction, apply_patch_with_inverse};
use std::collections::BTreeMap;

const DOC: EntityId = EntityId::new(1);
const ROOT: EntityId = EntityId::new(2);
const CHILD: EntityId = EntityId::new(3);
const SURFACE: EntityId = EntityId::new(10);
const BASE: EntityId = EntityId::new(11);
const COLOURS: EntityId = EntityId::new(20);
const LIGHT: EntityId = EntityId::new(21);
const DARK: EntityId = EntityId::new(22);

fn base_document() -> Document {
    let mut document = Document::empty(DOC);
    let mut root = Entity::new(ROOT, EntityKind::Container);
    root.children.push(CHILD);
    root.extensions = Extensions(BTreeMap::from([(
        "org.example.retained".to_owned(),
        OpaquePayload {
            encoding: OpaqueEncoding::Octets,
            bytes: vec![0, 255, 7, 42],
        },
    )]));
    document.roots.push(ROOT);
    document.entities.insert(ROOT, root);
    document
        .entities
        .insert(CHILD, Entity::new(CHILD, EntityKind::Container));
    document
        .extension_declarations
        .used
        .insert("org.example.retained".to_owned());
    document.tokens.insert(
        BASE,
        Token {
            id: BASE,
            name: "neutral-900".to_owned(),
            value: srgb_color_value(0.09, 0.09, 0.09, 1.0),
        },
    );
    document
}

fn surface_token(value: PropertyValue) -> Operation {
    Operation::SetToken {
        token: Token {
            id: SURFACE,
            name: "surface".to_owned(),
            value,
        },
    }
}

fn colours(dark_value: PropertyValue) -> TokenCollection {
    TokenCollection {
        id: COLOURS,
        name: "Colour".to_owned(),
        modes: vec![
            TokenMode {
                id: LIGHT,
                name: "Light".to_owned(),
            },
            TokenMode {
                id: DARK,
                name: "Dark".to_owned(),
            },
        ],
        default_mode: LIGHT,
        tokens: BTreeMap::from([(
            SURFACE,
            CollectionToken {
                token_type: TokenType::Color,
                mode_values: BTreeMap::from([(DARK, dark_value)]),
            },
        )]),
    }
}

fn patch(operations: Vec<Operation>) -> Patch {
    Patch {
        base_revision: None,
        transactions: vec![Transaction { id: 1, operations }],
    }
}

fn invalid_codes(document: &mut Document, operations: Vec<Operation>) -> Vec<String> {
    match apply_patch_with_inverse(document, &patch(operations)) {
        Err(ApplyError::InvalidResult { codes }) => codes,
        other => panic!("expected InvalidResult, got {other:?}"),
    }
}

fn error_codes(document: &Document) -> Vec<String> {
    validate(document)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn version_one_documents_keep_their_bytes() {
    let document = base_document();
    assert_eq!(document.schema_version, 1);
    let text = String::from_utf8(CanonicalText.encode(&document).unwrap()).unwrap();
    assert!(text.contains("\"schema_version\": 1"));
    assert!(!text.contains("token_collections"));
    assert!(!text.contains("token_mode_selections"));
}

#[test]
fn collection_round_trip_bumps_version_and_inverse_restores_exact_bytes() {
    let mut document = base_document();
    let original_text = CanonicalText.encode(&document).unwrap();
    let original_cbor = DeterministicCbor.encode(&document).unwrap();

    let inverse = apply_patch_with_inverse(
        &mut document,
        &patch(vec![
            surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0)),
            Operation::SetTokenCollection {
                collection: colours(PropertyValue::Token(BASE)),
            },
            Operation::SetTokenModeSelection {
                entity: ROOT,
                collection: COLOURS,
                mode: Some(DARK),
            },
        ]),
    )
    .unwrap();
    assert_eq!(document.schema_version, 2);

    for encoded in [
        CanonicalText.encode(&document).unwrap(),
        DeterministicCbor.encode(&document).unwrap(),
    ] {
        let decoded = if encoded.first() == Some(&b'{') {
            CanonicalText.decode(&encoded).unwrap()
        } else {
            DeterministicCbor.decode(&encoded).unwrap()
        };
        assert_eq!(decoded, document);
        assert_eq!(
            decoded.entities[&ROOT].extensions,
            base_document().entities[&ROOT].extensions
        );
    }

    let child_mode = document.effective_token_mode(CHILD, COLOURS).unwrap();
    assert_eq!(child_mode, DARK);
    let modes = BTreeMap::from([(COLOURS, child_mode)]);
    assert_eq!(
        resolve_token_value(&document, SURFACE, &modes).unwrap(),
        &srgb_color_value(0.09, 0.09, 0.09, 1.0)
    );
    assert_eq!(
        resolve_token_value(&document, SURFACE, &BTreeMap::new()).unwrap(),
        &srgb_color_value(1.0, 1.0, 1.0, 1.0)
    );

    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(document.schema_version, 1);
    assert_eq!(CanonicalText.encode(&document).unwrap(), original_text);
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), original_cbor);
}

#[test]
fn stale_base_revision_is_refused_without_mutation() {
    let mut document = base_document();
    let stale = canonical_hash(&document).unwrap();
    apply_patch_with_inverse(
        &mut document,
        &patch(vec![surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0))]),
    )
    .unwrap();
    let before = CanonicalText.encode(&document).unwrap();
    let mut stale_patch = patch(vec![
        surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0)),
        Operation::SetTokenCollection {
            collection: colours(PropertyValue::Token(BASE)),
        },
    ]);
    stale_patch.base_revision = Some(stale);
    assert!(matches!(
        apply_patch_with_inverse(&mut document, &stale_patch),
        Err(ApplyError::BaseRevisionMismatch { .. })
    ));
    assert_eq!(CanonicalText.encode(&document).unwrap(), before);
}

#[test]
fn invalid_collections_are_refused_atomically() {
    let mut document = base_document();
    let before = CanonicalText.encode(&document).unwrap();

    let codes = invalid_codes(
        &mut document,
        vec![
            surface_token(PropertyValue::String("#ffffff".to_owned())),
            Operation::SetTokenCollection {
                collection: colours(PropertyValue::Token(BASE)),
            },
        ],
    );
    assert!(
        codes.contains(&"MODEL_TOKEN_TYPE_MISMATCH".to_owned()),
        "{codes:?}"
    );

    let mut default_mode_value = colours(PropertyValue::Token(BASE));
    default_mode_value
        .tokens
        .get_mut(&SURFACE)
        .unwrap()
        .mode_values
        .insert(LIGHT, srgb_color_value(0.0, 0.0, 0.0, 1.0));
    let codes = invalid_codes(
        &mut document,
        vec![
            surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0)),
            Operation::SetTokenCollection {
                collection: default_mode_value,
            },
        ],
    );
    assert!(
        codes.contains(&"MODEL_TOKEN_MODE_VALUE_INVALID".to_owned()),
        "{codes:?}"
    );

    let codes = invalid_codes(
        &mut document,
        vec![
            surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0)),
            Operation::SetTokenCollection {
                collection: colours(PropertyValue::Token(SURFACE)),
            },
        ],
    );
    assert!(
        codes.contains(&"MODEL_TOKEN_ALIAS_CYCLE".to_owned()),
        "{codes:?}"
    );

    let codes = invalid_codes(
        &mut document,
        vec![Operation::SetTokenCollection {
            collection: colours(PropertyValue::Token(BASE)),
        }],
    );
    assert!(
        codes.contains(&"MODEL_TOKEN_COLLECTION_MEMBER_MISSING".to_owned()),
        "{codes:?}"
    );

    let codes = invalid_codes(
        &mut document,
        vec![Operation::SetTokenModeSelection {
            entity: ROOT,
            collection: COLOURS,
            mode: Some(DARK),
        }],
    );
    assert!(
        codes.contains(&"MODEL_TOKEN_MODE_SELECTION_INVALID".to_owned()),
        "{codes:?}"
    );

    assert_eq!(CanonicalText.encode(&document).unwrap(), before);
}

#[test]
fn mode_count_one_over_the_limit_is_refused() {
    let mut document = base_document();
    let mut collection = colours(PropertyValue::Token(BASE));
    collection.modes = (0..=PROFILE0_MAX_TOKEN_MODES)
        .map(|index| TokenMode {
            id: EntityId::new(1_000 + u128::try_from(index).unwrap()),
            name: format!("mode-{index}"),
        })
        .collect();
    collection.default_mode = collection.modes[0].id;
    collection
        .tokens
        .get_mut(&SURFACE)
        .unwrap()
        .mode_values
        .clear();
    let codes = invalid_codes(
        &mut document,
        vec![
            surface_token(srgb_color_value(1.0, 1.0, 1.0, 1.0)),
            Operation::SetTokenCollection { collection },
        ],
    );
    assert_eq!(codes, ["MODEL_RESOURCE_LIMIT_EXCEEDED"]);
}

#[test]
fn envelope_versions_must_be_supported_and_minimal() {
    let mut document = base_document();
    document.schema_version = 2;
    assert!(error_codes(&document).contains(&"MODEL_DOCUMENT_VERSION_NOT_MINIMAL".to_owned()));

    document.schema_version = nuif_core::MAX_DOCUMENT_SCHEMA_VERSION + 1;
    assert!(error_codes(&document).contains(&"MODEL_DOCUMENT_VERSION_UNSUPPORTED".to_owned()));

    let mut collections = base_document();
    collections.tokens.insert(
        SURFACE,
        Token {
            id: SURFACE,
            name: "surface".to_owned(),
            value: srgb_color_value(1.0, 1.0, 1.0, 1.0),
        },
    );
    collections
        .token_collections
        .insert(COLOURS, colours(PropertyValue::Token(BASE)));
    assert!(error_codes(&collections).contains(&"MODEL_DOCUMENT_VERSION_TOO_LOW".to_owned()));
    collections.normalize_schema_version();
    assert!(
        error_codes(&collections).is_empty(),
        "{:?}",
        error_codes(&collections)
    );
}
