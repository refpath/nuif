//! Every exporter refuses RFC 0016 visual properties it does not map, rather
//! than dropping them. Each case starts from the adapter's own exportable
//! fixture and sets exactly one visual property on its first root.

use nuif_core::{Color, CornerRadii, Document, Stroke, StrokeAlign, VisualProperties};

fn variants() -> Vec<(&'static str, VisualProperties)> {
    let base = VisualProperties::default();
    vec![
        (
            "visible",
            VisualProperties {
                visible: false,
                ..base
            },
        ),
        (
            "opacity",
            VisualProperties {
                opacity: 0.5,
                ..base
            },
        ),
        (
            "rotation",
            VisualProperties {
                rotation: 15.0,
                ..base
            },
        ),
        (
            "corner_radius",
            VisualProperties {
                corner_radius: CornerRadii::uniform(4.0),
                ..base
            },
        ),
        (
            "stroke",
            VisualProperties {
                stroke: Some(Stroke {
                    color: Color {
                        space: nuif_core::ColorSpace::Srgb,
                        red: 0.0,
                        green: 0.0,
                        blue: 0.0,
                        alpha: 1.0,
                    },
                    width: 1.0,
                    align: StrokeAlign::Inside,
                    sides: None,
                }),
                ..base
            },
        ),
        (
            "clip_content",
            VisualProperties {
                clip_content: true,
                ..base
            },
        ),
    ]
}

fn with_visual(mut document: Document, visual: VisualProperties) -> Document {
    let root = document.roots[0];
    document.entities.get_mut(&root).unwrap().authored.visual = visual.into();
    document.normalize_schema_version();
    document
}

macro_rules! refuses {
    ($fixture:expr, $export:expr) => {{
        let fixture = $fixture;
        assert!($export(&fixture).is_ok(), "the fixture itself must export");
        for (property, visual) in variants() {
            let document = with_visual(fixture.clone(), visual);
            assert!(
                nuif_core::validate(&document)
                    .iter()
                    .all(|diagnostic| diagnostic.severity != nuif_core::Severity::Error),
                "{property} produced an invalid document"
            );
            assert!($export(&document).is_err(), "{property} must be refused");
        }
    }};
}

#[test]
fn exporters_refuse_visual_properties() {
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
