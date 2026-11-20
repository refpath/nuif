//! Exporters pinned to exact-bytes profile-0 text refuse RFC 0017 text style
//! and name-only fonts instead of dropping them.

use nuif_core::{Document, EntityKind, LineHeightRule, TextLength};

fn text_variants(document: &Document) -> Vec<(&'static str, Document)> {
    let Some(id) = document
        .entities
        .values()
        .find(|entity| entity.kind == EntityKind::Text && entity.authored.text.is_some())
        .map(|entity| entity.id)
    else {
        return Vec::new();
    };
    let edit = |change: fn(&mut nuif_core::TextContent)| {
        let mut copy = document.clone();
        change(
            copy.entities
                .get_mut(&id)
                .unwrap()
                .authored
                .text
                .as_mut()
                .unwrap(),
        );
        copy.normalize_schema_version();
        copy
    };
    vec![
        (
            "letter_spacing",
            edit(|text| text.style.letter_spacing = TextLength::Px(1.0)),
        ),
        (
            "line_height_rule",
            edit(|text| {
                text.line_height = None;
                text.style.line_height_rule = Some(LineHeightRule::Percent(150.0));
            }),
        ),
    ]
}

macro_rules! refuses {
    ($fixture:expr, $export:expr) => {{
        let fixture = $fixture;
        assert!($export(&fixture).is_ok(), "the fixture itself must export");
        let variants = text_variants(&fixture);
        assert!(!variants.is_empty(), "the fixture must contain text");
        for (name, document) in variants {
            assert!($export(&document).is_err(), "{name} must be refused");
        }
    }};
}

#[test]
fn exporters_refuse_text_style() {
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
    refuses!(
        nuif_testing::responsive_card_fixture(),
        nuif_html::export_v0_document
    );
}
