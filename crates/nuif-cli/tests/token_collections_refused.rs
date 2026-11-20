//! Every exporter that predates RFC 0015 refuses token collections and mode
//! selections instead of silently dropping them. Each case starts from the
//! adapter's own exportable fixture, so the refusal comes from the collection.

use nuif_core::{Document, EntityId, TokenCollection, TokenMode};
use std::collections::BTreeMap;

fn with_empty_collection(mut document: Document) -> Document {
    let id = EntityId::new(0x0c01_1ec7);
    document.token_collections.insert(
        id,
        TokenCollection {
            id,
            name: "Colour".to_owned(),
            modes: vec![TokenMode {
                id: EntityId::new(0x0c01_1ec8),
                name: "Default".to_owned(),
            }],
            default_mode: EntityId::new(0x0c01_1ec8),
            tokens: BTreeMap::new(),
        },
    );
    document.normalize_schema_version();
    document
}

macro_rules! refuses {
    ($fixture:expr, $export:expr) => {{
        let fixture = $fixture;
        assert!($export(&fixture).is_ok(), "the fixture itself must export");
        assert!(
            $export(&with_empty_collection(fixture)).is_err(),
            "a token collection must be refused"
        );
    }};
}

#[test]
fn exporters_refuse_token_collections() {
    refuses!(nuif_dtcg::profile_fixture(), nuif_dtcg::export_document);
    refuses!(nuif_html::profile_fixture(), nuif_html::export_document);
    refuses!(nuif_svg::profile_fixture(), nuif_svg::export_document);
    refuses!(nuif_react::profile_fixture(), nuif_react::export_document);
    refuses!(nuif_svelte::profile_fixture(), nuif_svelte::export_document);
    refuses!(nuif_penpot::profile_fixture(), nuif_penpot::export_document);
    refuses!(nuif_figma::profile_fixture(), |document: &Document| {
        nuif_figma::plan_import(document, "test")
    });
    refuses!(nuif_canva::profile_fixture(), |document: &Document| {
        nuif_canva::export_page(document, "test")
    });
}
