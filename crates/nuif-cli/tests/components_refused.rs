//! Exporters that do not map RFC 0018 components refuse a component
//! definition instead of dropping it. Each case starts from an exportable
//! fixture that contains a component and gives that component a definition.

use nuif_core::{ComponentDefinition, Document, EntityKind};

fn with_definition(document: &Document) -> Option<Document> {
    let id = document
        .entities
        .values()
        .find(|entity| entity.kind == EntityKind::Component)?
        .id;
    let mut copy = document.clone();
    copy.entities.get_mut(&id)?.authored.component = Some(ComponentDefinition::default());
    copy.normalize_schema_version();
    Some(copy)
}

macro_rules! refuses {
    ($fixture:expr, $export:expr, $checked:ident) => {{
        let fixture = $fixture;
        if let Some(document) = with_definition(&fixture) {
            assert!($export(&fixture).is_ok(), "the fixture itself must export");
            let message = format!("{:?}", $export(&document).err().expect("refused"));
            assert!(message.contains("RFC 0018"), "{message}");
            $checked += 1;
        }
    }};
}

#[test]
fn exporters_refuse_component_definitions() {
    let mut checked = 0;
    refuses!(
        nuif_testing::responsive_card_fixture(),
        nuif_html::export_v0_document,
        checked
    );
    refuses!(
        nuif_html::profile_fixture(),
        nuif_html::export_document,
        checked
    );
    refuses!(
        nuif_svg::profile_fixture(),
        nuif_svg::export_document,
        checked
    );
    refuses!(
        nuif_react::profile_fixture(),
        nuif_react::export_document,
        checked
    );
    refuses!(
        nuif_svelte::profile_fixture(),
        nuif_svelte::export_document,
        checked
    );
    refuses!(
        nuif_penpot::profile_fixture(),
        nuif_penpot::export_document,
        checked
    );
    assert!(checked >= 1);
}
