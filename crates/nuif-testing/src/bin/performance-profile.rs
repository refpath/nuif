use nuif_api::{NuifDocument, Session, profile_zero_context};
use nuif_codec::{CanonicalText, Decoder, DeterministicCbor, Encoder};
use nuif_core::{EntityId, PropertyValue, SizeIntent, validate};
use nuif_font::{OPENTYPE_VARIABLE_TRUETYPE_PROFILE, inspect_opentype_static};
use nuif_layout::evaluate;
use nuif_media::{decode_png_rgba8, inspect_png_rgba8};
use nuif_package::{NuifPackage, PackageMode};
use nuif_protocol::{Operation, Patch, Transaction, apply_patch};
use nuif_render::{RenderTarget, build_scene, build_scene_with_resources, render_cpu};
use serde::Serialize;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};
use std::alloc::System;
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const SAMPLES: usize = 15;
const WARMUP_INVOCATIONS: usize = 3;
const MAX_ALLOCATED_BYTES_PER_INVOCATION: usize = 256 * 1024 * 1024;
const FOREIGN_PENPOT: &[u8] =
    include_bytes!("../../../../conformance/foreign/penpot/fixture.penpot");
const CSS_TOKENS_SOURCE: &str = ":root { --surface: #ffffff; --radius: 6px; }
.dark { --surface: #171717; }";
const FIGCRAFT_VARIABLES: &[u8] =
    include_bytes!("../../../../adapters/figcraft/fixtures/variables-list.json");
const FIGCRAFT_NODES: &[u8] =
    include_bytes!("../../../../adapters/figcraft/fixtures/nodes-card.json");
const ADAPTER_INDEX: &str = include_str!("../../../../adapters/index.json");

#[derive(Debug, Serialize)]
struct CaseReport {
    name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    adapter_profile: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adapter_direction: Option<&'static str>,
    scale: usize,
    iterations_per_sample: usize,
    samples: usize,
    median_nanoseconds: u128,
    p95_nanoseconds: u128,
    minimum_nanoseconds: u128,
    maximum_nanoseconds: u128,
    budget_nanoseconds: u128,
    allocations_per_invocation: usize,
    allocated_bytes_per_invocation: usize,
    retained_bytes_per_invocation: i128,
    checksum: u64,
    within_time_budget: bool,
    within_allocation_budget: bool,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct AdapterCoverage {
    expected_profiles: Vec<String>,
    benchmarked_profiles: Vec<String>,
    expected_directions: Vec<String>,
    benchmarked_directions: Vec<String>,
    missing_profiles: Vec<String>,
    unexpected_profiles: Vec<String>,
    missing_directions: Vec<String>,
    unexpected_directions: Vec<String>,
    passed: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "the ordered performance case matrix stays visible in one audit path"
)]
fn main() {
    if env::args().any(|argument| matches!(argument.as_str(), "--help" | "-h")) {
        println!("usage: performance-profile [--output <json>]");
        return;
    }
    let output = parse_output().unwrap_or_else(|error| fail(&error));
    let large = nuif_testing::performance_fixture(1_024, true);
    let text = CanonicalText
        .encode(&large)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let cbor = DeterministicCbor
        .encode(&large)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let package = NuifPackage::new(large.clone(), PackageMode::Portable);
    let package_bytes = package
        .encode()
        .unwrap_or_else(|error| fail(&error.to_string()));
    let context = profile_zero_context(1_440.0, 900.0);
    let layout = evaluate(&large, &context);
    let scene =
        build_scene(&large, &layout, &context).unwrap_or_else(|error| fail(&error.to_string()));
    let card = nuif_testing::responsive_card_fixture();
    let card_context = profile_zero_context(768.0, 640.0);
    let card_layout = evaluate(&card, &card_context);
    let card_scene = build_scene(&card, &card_layout, &card_context)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let raster_target = RenderTarget {
        width: 768,
        height: 640,
        scale_factor: 1.0,
    };
    let patch = Patch {
        base_revision: None,
        transactions: vec![Transaction {
            id: 1,
            operations: vec![Operation::Rename {
                entity: EntityId::new(1_025),
                name: Some("performance edit".to_owned()),
            }],
        }],
    };
    let mut warmed_session = Session::new(large.clone());
    warmed_session
        .apply_transaction(
            0,
            vec![Operation::Rename {
                entity: EntityId::new(1_025),
                name: Some("warm session".to_owned()),
            }],
        )
        .unwrap_or_else(|error| fail(&error.to_string()));

    let html_document = nuif_html::profile_fixture();
    let html_exported = nuif_html::export_document(&html_document).unwrap();
    let html_imported = nuif_html::import_source(&html_exported.source).unwrap();
    let html_v0_exported = nuif_html::export_v0_document(&html_document).unwrap();
    let html_v0_imported = nuif_html::import_v0_source(&html_v0_exported.source).unwrap();
    let mut html_edited = html_document.clone();
    html_edited
        .tokens
        .get_mut(&EntityId::new(0x100))
        .unwrap()
        .value = PropertyValue::Real(32.0);

    let svg_document = nuif_svg::profile_fixture();
    let svg_exported = nuif_svg::export_document(&svg_document).unwrap();
    let svg_imported = nuif_svg::import_source(&svg_exported.source).unwrap();
    let mut svg_edited = svg_document.clone();
    svg_edited
        .entities
        .get_mut(&EntityId::new(0x21))
        .unwrap()
        .authored
        .position
        .x = 22.0;

    let dtcg_document = nuif_dtcg::profile_fixture();
    let dtcg_exported = nuif_dtcg::export_document(&dtcg_document).unwrap();
    let dtcg_imported = nuif_dtcg::import_source(&dtcg_exported.source).unwrap();
    let mut dtcg_edited = dtcg_document.clone();
    dtcg_edited
        .tokens
        .get_mut(&EntityId::new(0x102))
        .unwrap()
        .value = PropertyValue::Integer(8);

    let react_document = nuif_react::profile_fixture();
    let react_exported = nuif_react::export_document(&react_document).unwrap();
    let react_imported = nuif_react::import_source(&react_exported.source).unwrap();
    let mut react_edited = react_document.clone();
    react_edited
        .entities
        .get_mut(&EntityId::new(0x10))
        .unwrap()
        .authored
        .layout
        .gap = 20.0;

    let svelte_document = nuif_svelte::profile_fixture();
    let svelte_exported = nuif_svelte::export_document(&svelte_document).unwrap();
    let svelte_imported = nuif_svelte::import_source(&svelte_exported.source).unwrap();
    let mut svelte_edited = svelte_document.clone();
    svelte_edited
        .entities
        .get_mut(&EntityId::new(0x10))
        .unwrap()
        .authored
        .layout
        .gap = 20.0;

    let penpot_document = nuif_penpot::profile_fixture();
    let penpot_exported = nuif_penpot::export_document(&penpot_document).unwrap();
    let penpot_imported = nuif_penpot::import_package(&penpot_exported.bytes).unwrap();
    let mut penpot_edited = penpot_document.clone();
    penpot_edited
        .entities
        .get_mut(&EntityId::new(0x21))
        .unwrap()
        .authored
        .width = SizeIntent::Fixed(280.0);

    let figma_document = nuif_figma::profile_fixture();
    let figma_plan = nuif_figma::plan_import(&figma_document, "performance-fixture").unwrap();
    let figma_snapshot = serde_json::to_vec(&figma_plan.snapshot).unwrap();
    let canva_document = nuif_canva::profile_fixture();
    let canva_page = nuif_canva::export_page(&canva_document, "performance-fixture").unwrap();
    let canva_snapshot = serde_json::to_vec(&canva_page.page).unwrap();
    let accessibility_document = nuif_html::accessibility::web_accessibility_fixture();
    let accessibility_projection =
        nuif_html::accessibility::project_web_accessibility(&accessibility_document).unwrap();
    let (behavior_document, behavior_program, _) = nuif_behavior::behavior_fixture();
    let behavior_projection =
        nuif_html::behavior::project_web_behavior(&behavior_document, &behavior_program).unwrap();

    let mut image_package = nuif_testing::rgba8_image_package_fixture();
    let image_entity = image_package
        .document
        .entities
        .get_mut(&EntityId::new(2))
        .expect("image performance fixture entity");
    image_entity.authored.width = SizeIntent::Fixed(256.0);
    image_entity.authored.height = SizeIntent::Fixed(256.0);
    let image_digest = image_package
        .resources
        .keys()
        .next()
        .expect("image performance fixture resource")
        .clone();
    let image_resource = image_package
        .embedded(&image_digest)
        .expect("embedded image performance fixture")
        .to_vec();
    let image_package_bytes = image_package.encode().unwrap();
    let image_context = profile_zero_context(256.0, 256.0);
    let image_layout = evaluate(&image_package.document, &image_context);
    let image_scene = build_scene_with_resources(
        &image_package.document,
        &image_layout,
        &image_context,
        |digest| image_package.embedded(digest),
    )
    .unwrap();
    let image_target = RenderTarget {
        width: 256,
        height: 256,
        scale_factor: 1.0,
    };
    let font_package = nuif_testing::static_font_package_fixture();
    let font_digest = font_package
        .resources
        .keys()
        .next()
        .expect("font performance fixture resource")
        .clone();
    let font_resource = font_package
        .embedded(&font_digest)
        .expect("embedded font performance fixture");
    let font_package_bytes = font_package.encode().unwrap();
    let variable_font_package = nuif_testing::variable_font_package_fixture(
        nuif_testing::VariableFontFixtureLocation::Interior,
    );
    let variable_font_package_bytes = variable_font_package.encode().unwrap();
    let variable_font_capabilities =
        BTreeSet::from([OPENTYPE_VARIABLE_TRUETYPE_PROFILE.to_owned()]);
    let variable_font_document = NuifDocument::load_package_with_capabilities(
        &variable_font_package_bytes,
        &variable_font_capabilities,
    )
    .unwrap();
    let variable_font_context = profile_zero_context(640.0, 96.0);

    let mut cases = vec![
        measure("validate", 1_024, 3, 500_000_000, || {
            black_box(validate(black_box(&large))).len() as u64
        }),
        measure("canonical_text_encode", 1_024, 1, 1_000_000_000, || {
            black_box(CanonicalText.encode(black_box(&large)).unwrap()).len() as u64
        }),
        measure("canonical_text_decode", 1_024, 1, 1_000_000_000, || {
            black_box(CanonicalText.decode(black_box(&text)).unwrap())
                .entities
                .len() as u64
        }),
        measure("deterministic_cbor_encode", 1_024, 1, 1_000_000_000, || {
            black_box(DeterministicCbor.encode(black_box(&large)).unwrap()).len() as u64
        }),
        measure("deterministic_cbor_decode", 1_024, 1, 1_000_000_000, || {
            black_box(DeterministicCbor.decode(black_box(&cbor)).unwrap())
                .entities
                .len() as u64
        }),
        measure("package_encode", 1_024, 1, 1_000_000_000, || {
            black_box(package.encode().unwrap()).len() as u64
        }),
        measure("package_decode", 1_024, 1, 1_000_000_000, || {
            black_box(NuifPackage::decode(black_box(&package_bytes)).unwrap())
                .document
                .entities
                .len() as u64
        }),
        measure("protocol_apply", 1_024, 1, 1_000_000_000, || {
            let mut candidate = black_box(large.clone());
            apply_patch(&mut candidate, black_box(&patch)).unwrap();
            candidate.entities.len() as u64
        }),
        measure("session_transaction_cold", 1_024, 1, 1_000_000_000, || {
            let mut session = Session::new(black_box(large.clone()));
            let applied = session
                .apply_transaction(
                    1,
                    vec![Operation::Rename {
                        entity: EntityId::new(1_025),
                        name: Some("performance edit".to_owned()),
                    }],
                )
                .unwrap();
            session.document().entities.len() as u64 ^ applied.transactions.len() as u64
        }),
        measure("session_transaction_warm", 1_024, 1, 1_000_000_000, || {
            let mut session = black_box(warmed_session.clone());
            let applied = session
                .apply_transaction(
                    2,
                    vec![Operation::Rename {
                        entity: EntityId::new(1_025),
                        name: Some("performance edit".to_owned()),
                    }],
                )
                .unwrap();
            session.document().entities.len() as u64 ^ applied.transactions.len() as u64
        }),
        measure("layout", 1_024, 5, 500_000_000, || {
            black_box(evaluate(black_box(&large), black_box(&context)))
                .boxes
                .len() as u64
        }),
        measure("scene_lowering", 1_024, 2, 2_000_000_000, || {
            let observed = black_box(
                build_scene(black_box(&large), black_box(&layout), black_box(&context)).unwrap(),
            );
            (observed.commands.len() + observed.fidelity.len()) as u64
        }),
        measure("cpu_raster", 768 * 640, 1, 1_000_000_000, || {
            let image = black_box(render_cpu(black_box(&card_scene), raster_target).unwrap());
            image.rgba.len() as u64 ^ u64::from(image.rgba[0])
        }),
        measure("api_snapshot", 768 * 640, 1, 2_000_000_000, || {
            let snapshot = black_box(
                Session::new(black_box(card.clone()))
                    .snapshot(black_box(&card_context))
                    .unwrap(),
            );
            snapshot.raster.rgba.len() as u64 ^ snapshot.canonical_hash.len() as u64
        }),
        measure(
            "media_png_inspect",
            image_resource.len(),
            50,
            500_000_000,
            || {
                let header = inspect_png_rgba8(black_box(&image_resource)).unwrap();
                (u64::from(header.width) * u64::from(header.height)) ^ header.chunks as u64
            },
        ),
        measure(
            "media_png_decode",
            image_resource.len(),
            20,
            500_000_000,
            || {
                let image = decode_png_rgba8(black_box(&image_resource)).unwrap();
                image.rgba.len() as u64 ^ u64::from(image.rgba[0])
            },
        ),
        measure(
            "font_static_inspect",
            font_resource.len(),
            20,
            500_000_000,
            || {
                let font = inspect_opentype_static(black_box(font_resource), 0).unwrap();
                u64::from(font.glyph_count)
                    ^ font.table_tags.len() as u64
                    ^ font.coverage.len() as u64
            },
        ),
        measure(
            "image_package_encode",
            image_package.document.assets.len(),
            5,
            1_000_000_000,
            || black_box(image_package.encode().unwrap()).len() as u64,
        ),
        measure(
            "image_package_decode",
            image_package.document.assets.len(),
            5,
            1_000_000_000,
            || {
                let decoded = NuifPackage::decode(black_box(&image_package_bytes)).unwrap();
                decoded.resources.len() as u64 ^ decoded.document.entities.len() as u64
            },
        ),
        measure(
            "font_package_encode",
            font_package.document.assets.len(),
            5,
            1_000_000_000,
            || black_box(font_package.encode().unwrap()).len() as u64,
        ),
        measure(
            "font_package_decode",
            font_package.document.assets.len(),
            5,
            1_000_000_000,
            || {
                let decoded = NuifPackage::decode(black_box(&font_package_bytes)).unwrap();
                decoded.resources.len() as u64 ^ decoded.document.assets.len() as u64
            },
        ),
        measure(
            "variable_font_package_load_and_authorize",
            variable_font_package_bytes.len(),
            2,
            1_000_000_000,
            || {
                let loaded = NuifDocument::load_package_with_capabilities(
                    black_box(&variable_font_package_bytes),
                    black_box(&variable_font_capabilities),
                )
                .unwrap();
                loaded.document().assets.len() as u64 ^ loaded.document().entities.len() as u64
            },
        ),
        measure(
            "variable_font_snapshot_authorized",
            640 * 96,
            1,
            2_000_000_000,
            || {
                let snapshot = black_box(
                    variable_font_document
                        .snapshot(black_box(&variable_font_context))
                        .unwrap(),
                );
                snapshot.raster.rgba.len() as u64 ^ snapshot.canonical_hash.len() as u64
            },
        ),
        measure(
            "variable_font_package_load_authorize_and_snapshot",
            variable_font_package_bytes.len(),
            1,
            2_000_000_000,
            || {
                let loaded = NuifDocument::load_package_with_capabilities(
                    black_box(&variable_font_package_bytes),
                    black_box(&variable_font_capabilities),
                )
                .unwrap();
                let snapshot = loaded.snapshot(black_box(&variable_font_context)).unwrap();
                snapshot.raster.rgba.len() as u64 ^ snapshot.scene.commands.len() as u64
            },
        ),
        measure(
            "resource_scene_lowering",
            256 * 256,
            10,
            1_000_000_000,
            || {
                let scene = build_scene_with_resources(
                    black_box(&image_package.document),
                    black_box(&image_layout),
                    black_box(&image_context),
                    |digest| image_package.embedded(digest),
                )
                .unwrap();
                scene.commands.len() as u64 ^ scene.fidelity.len() as u64
            },
        ),
        measure("resource_cpu_raster", 256 * 256, 2, 1_000_000_000, || {
            let image = render_cpu(black_box(&image_scene), image_target).unwrap();
            image.rgba.len() as u64 ^ u64::from(image.rgba[0])
        }),
        measure_adapter(
            "nuif-html-css-0",
            "export",
            "adapter_html_export",
            2,
            20,
            500_000_000,
            || {
                nuif_html::export_document(black_box(&html_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-html-css-0",
            "import",
            "adapter_html_import",
            2,
            20,
            500_000_000,
            || {
                nuif_html::import_source(black_box(&html_exported.source))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-html-css-0",
            "synchronize",
            "adapter_html_sync",
            2,
            20,
            500_000_000,
            || {
                nuif_html::synchronize(black_box(&html_imported.retentive), black_box(&html_edited))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-html-css-v0",
            "export",
            "adapter_html_v0_export",
            2,
            20,
            500_000_000,
            || {
                nuif_html::export_v0_document(black_box(&html_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-html-css-v0",
            "import",
            "adapter_html_v0_import",
            2,
            20,
            500_000_000,
            || {
                nuif_html::import_v0_source(black_box(&html_v0_exported.source))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-html-css-v0",
            "synchronize",
            "adapter_html_v0_sync",
            2,
            20,
            500_000_000,
            || {
                nuif_html::synchronize_v0(
                    black_box(&html_v0_imported.retentive),
                    black_box(&html_edited),
                )
                .unwrap()
                .source
                .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svg-0",
            "export",
            "adapter_svg_export",
            4,
            20,
            500_000_000,
            || {
                nuif_svg::export_document(black_box(&svg_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svg-0",
            "import",
            "adapter_svg_import",
            4,
            20,
            500_000_000,
            || {
                nuif_svg::import_source(black_box(&svg_exported.source))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svg-0",
            "synchronize",
            "adapter_svg_sync",
            4,
            20,
            500_000_000,
            || {
                nuif_svg::synchronize(black_box(&svg_imported.retentive), black_box(&svg_edited))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-dtcg-scalar-0",
            "export",
            "adapter_dtcg_export",
            3,
            20,
            500_000_000,
            || {
                nuif_dtcg::export_document(black_box(&dtcg_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-dtcg-scalar-0",
            "import",
            "adapter_dtcg_import",
            3,
            20,
            500_000_000,
            || {
                nuif_dtcg::import_source(black_box(&dtcg_exported.source))
                    .unwrap()
                    .document
                    .tokens
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-dtcg-scalar-0",
            "synchronize",
            "adapter_dtcg_sync",
            3,
            20,
            500_000_000,
            || {
                nuif_dtcg::synchronize(black_box(&dtcg_imported.retentive), black_box(&dtcg_edited))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-react-jsx-0",
            "export",
            "adapter_react_export",
            2,
            20,
            500_000_000,
            || {
                nuif_react::export_document(black_box(&react_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-react-jsx-0",
            "import",
            "adapter_react_import",
            2,
            20,
            500_000_000,
            || {
                nuif_react::import_source(black_box(&react_exported.source))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-react-jsx-0",
            "synchronize",
            "adapter_react_sync",
            2,
            20,
            500_000_000,
            || {
                nuif_react::synchronize(
                    black_box(&react_imported.retentive),
                    black_box(&react_edited),
                )
                .unwrap()
                .source
                .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svelte-static-0",
            "export",
            "adapter_svelte_export",
            2,
            20,
            500_000_000,
            || {
                nuif_svelte::export_document(black_box(&svelte_document))
                    .unwrap()
                    .source
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svelte-static-0",
            "import",
            "adapter_svelte_import",
            2,
            20,
            500_000_000,
            || {
                nuif_svelte::import_source(black_box(&svelte_exported.source))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-svelte-static-0",
            "synchronize",
            "adapter_svelte_sync",
            2,
            20,
            500_000_000,
            || {
                nuif_svelte::synchronize(
                    black_box(&svelte_imported.retentive),
                    black_box(&svelte_edited),
                )
                .unwrap()
                .source
                .len() as u64
            },
        ),
        measure_adapter(
            "nuif-penpot-v3-0",
            "export",
            "adapter_penpot_export",
            4,
            20,
            500_000_000,
            || {
                nuif_penpot::export_document(black_box(&penpot_document))
                    .unwrap()
                    .bytes
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-penpot-v3-0",
            "import",
            "adapter_penpot_import",
            4,
            20,
            500_000_000,
            || {
                nuif_penpot::import_package(black_box(&penpot_exported.bytes))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-penpot-v3-0",
            "import",
            "adapter_penpot_foreign_import",
            4,
            20,
            500_000_000,
            || {
                nuif_penpot::import_package(black_box(FOREIGN_PENPOT))
                    .unwrap()
                    .document
                    .entities
                    .len() as u64
            },
        ),
        measure_adapter(
            "nuif-penpot-v3-0",
            "synchronize",
            "adapter_penpot_sync_noop",
            4,
            50,
            500_000_000,
            || {
                nuif_penpot::synchronize(
                    black_box(&penpot_imported.retentive),
                    black_box(&penpot_document),
                )
                .unwrap()
                .bytes
                .len() as u64
            },
        ),
        measure_adapter(
            "nuif-penpot-v3-0",
            "synchronize",
            "adapter_penpot_sync_edit",
            4,
            20,
            500_000_000,
            || {
                nuif_penpot::synchronize(
                    black_box(&penpot_imported.retentive),
                    black_box(&penpot_edited),
                )
                .unwrap()
                .bytes
                .len() as u64
            },
        ),
        measure_adapter(
            "nuif-figma-plugin-snapshot-0",
            "export",
            "adapter_figma_export_plan",
            3,
            20,
            500_000_000,
            || {
                let plan = nuif_figma::plan_import(
                    black_box(&figma_document),
                    black_box("performance-fixture"),
                )
                .unwrap();
                plan.report.fidelity.len() as u64 ^ plan.snapshot.root.children.len() as u64
            },
        ),
        measure_adapter(
            "nuif-figma-plugin-snapshot-0",
            "import",
            "adapter_figma_import_snapshot",
            3,
            20,
            500_000_000,
            || {
                let imported = nuif_figma::import_snapshot(black_box(&figma_snapshot)).unwrap();
                imported.document.entities.len() as u64
                    ^ imported.report.correspondences.len() as u64
            },
        ),
        measure_adapter(
            "nuif-canva-design-editing-0",
            "export",
            "adapter_canva_export_page",
            canva_document.entities.len(),
            20,
            500_000_000,
            || {
                let exported = nuif_canva::export_page(
                    black_box(&canva_document),
                    black_box("performance-fixture"),
                )
                .unwrap();
                exported.page.elements.len() as u64 ^ exported.report.fidelity.len() as u64
            },
        ),
        measure_adapter(
            "nuif-canva-design-editing-0",
            "import",
            "adapter_canva_import_page",
            canva_document.entities.len(),
            20,
            500_000_000,
            || {
                let imported = nuif_canva::import_current_page(black_box(&canva_snapshot)).unwrap();
                imported.document.entities.len() as u64
                    ^ imported.report.correspondences.len() as u64
            },
        ),
        measure_adapter(
            "nuif-web-accessibility-0",
            "export",
            "adapter_web_accessibility_export",
            accessibility_document.entities.len(),
            20,
            500_000_000,
            || {
                let projection = nuif_html::accessibility::project_web_accessibility(black_box(
                    &accessibility_document,
                ))
                .unwrap();
                projection.html.len() as u64 ^ projection.nodes.len() as u64
            },
        ),
        measure_adapter(
            "nuif-web-behavior-0",
            "export",
            "adapter_web_behavior_export",
            behavior_document.entities.len(),
            20,
            500_000_000,
            || {
                let projection = nuif_html::behavior::project_web_behavior(
                    black_box(&behavior_document),
                    black_box(&behavior_program),
                )
                .unwrap();
                projection.html.len() as u64 ^ projection.event_sources.len() as u64
            },
        ),
    ];
    cases.extend(measure_css_tokens());
    cases.extend(measure_figcraft_variables());
    cases.extend(measure_figcraft_nodes());
    cases.sort_by_key(|case| case.name);
    let adapter_coverage = adapter_benchmark_coverage(&cases);
    let passed = cases.iter().all(|case| case.passed) && adapter_coverage.passed;
    let report = serde_json::json!({
        "schema_version": 1,
        "experiment": "nuif:experiment:profile-zero-performance",
        "status": if passed { "passed" } else { "failed" },
        "measurement": {
            "kind": "portable release-mode smoke profile",
            "samples": SAMPLES,
            "warmup_invocations": WARMUP_INVOCATIONS,
            "latency_statistic": "median and nearest-rank p95 of per-invocation wall-clock nanoseconds",
            "allocation_statistic": "one warmed invocation through stats_alloc",
            "criterion_suites": ["cargo bench -p nuif-conformance --bench profile_zero", "cargo bench -p nuif-conformance --bench system_surfaces"],
            "interpretation": "budgets detect catastrophic regressions; Criterion comparisons on controlled hardware detect smaller changes"
        },
        "toolchain": rustc_version(),
        "build_profile": "release",
        "platform": {
            "os": env::consts::OS,
            "architecture": env::consts::ARCH,
            "available_parallelism": std::thread::available_parallelism().map_or(1, usize::from),
            "cpu_model": cpu_model()
        },
        "fixture": {
            "entities": large.entities.len(),
            "canonical_text_bytes": text.len(),
            "deterministic_cbor_bytes": cbor.len(),
            "package_bytes": package_bytes.len(),
            "layout_boxes": layout.boxes.len(),
            "scene_commands": scene.commands.len(),
            "scene_fidelity_records": scene.fidelity.len()
        },
        "adapter_fixtures": {
            "html_css_bytes": html_exported.source.len(),
            "html_css_v0_bytes": html_v0_exported.source.len(),
            "svg_bytes": svg_exported.source.len(),
            "dtcg_bytes": dtcg_exported.source.len(),
            "react_jsx_bytes": react_exported.source.len(),
            "svelte_bytes": svelte_exported.source.len(),
            "penpot_bytes": penpot_exported.bytes.len(),
            "foreign_penpot_bytes": FOREIGN_PENPOT.len(),
            "figma_snapshot_bytes": figma_snapshot.len(),
            "css_tokens_bytes": CSS_TOKENS_SOURCE.len(),
            "figcraft_variables_bytes": FIGCRAFT_VARIABLES.len(),
            "figcraft_nodes_bytes": FIGCRAFT_NODES.len(),
            "canva_snapshot_bytes": canva_snapshot.len(),
            "web_accessibility_bytes": accessibility_projection.html.len(),
            "web_behavior_bytes": behavior_projection.html.len()
        },
        "adapter_coverage": adapter_coverage,
        "resource_fixtures": {
            "image_resource_bytes": image_resource.len(),
            "image_package_bytes": image_package_bytes.len(),
            "font_resource_bytes": font_resource.len(),
            "font_package_bytes": font_package_bytes.len(),
            "variable_font_package_bytes": variable_font_package_bytes.len(),
            "resource_scene_commands": image_scene.commands.len()
        },
        "limits": {
            "allocated_bytes_per_invocation": MAX_ALLOCATED_BYTES_PER_INVOCATION
        },
        "cases": cases
    });
    let encoded = serde_json::to_vec_pretty(&report).expect("performance report serializes");
    if let Some(path) = output {
        fs::write(&path, &encoded)
            .unwrap_or_else(|error| fail(&format!("cannot write {}: {error}", path.display())));
    }
    println!("{}", String::from_utf8(encoded).expect("JSON is UTF-8"));
    if !passed {
        std::process::exit(1);
    }
}

fn measure_css_tokens() -> [CaseReport; 2] {
    let profile = nuif_css_tokens::CssTokenProfile {
        collections: vec![nuif_css_tokens::CollectionProfile {
            name: "Theme".to_owned(),
            modes: vec!["Light".to_owned(), "Dark".to_owned()],
        }],
        scopes: vec![
            nuif_css_tokens::ModeScope {
                selector: ":root".to_owned(),
                collection: None,
                mode: None,
            },
            nuif_css_tokens::ModeScope {
                selector: ".dark".to_owned(),
                collection: None,
                mode: Some("Dark".to_owned()),
            },
        ],
        root_font_size_px: None,
        string_tokens: Vec::new(),
    };
    let imported = nuif_css_tokens::import_source(CSS_TOKENS_SOURCE, &profile).unwrap();
    let mut edited = imported.document.clone();
    edited
        .tokens
        .values_mut()
        .find(|token| token.name == "radius")
        .unwrap()
        .value = PropertyValue::Real(8.0);
    let scale = edited.tokens.len();
    [
        measure_adapter(
            nuif_css_tokens::PROFILE_NAME,
            "import",
            "adapter_css_tokens_import",
            scale,
            20,
            500_000_000,
            || {
                let imported = nuif_css_tokens::import_source(
                    black_box(CSS_TOKENS_SOURCE),
                    black_box(&profile),
                )
                .unwrap();
                imported.document.tokens.len() as u64
            },
        ),
        measure_adapter(
            nuif_css_tokens::PROFILE_NAME,
            "synchronize",
            "adapter_css_tokens_sync",
            scale,
            20,
            500_000_000,
            || {
                let synchronized = nuif_css_tokens::synchronize(
                    black_box(&imported.retentive),
                    black_box(&edited),
                    black_box(&profile),
                )
                .unwrap();
                synchronized.source.len() as u64 ^ synchronized.edits.len() as u64
            },
        ),
    ]
}

fn measure_figcraft_variables() -> [CaseReport; 2] {
    let snapshot = nuif_figcraft::parse_snapshot(FIGCRAFT_VARIABLES).unwrap();
    let correspondence = nuif_figcraft::VariablesCorrespondence::default();
    let imported = nuif_figcraft::import_snapshot(&snapshot, &correspondence).unwrap();
    let mut edited = imported.document;
    edited
        .tokens
        .values_mut()
        .find(|token| token.name == "radius-md")
        .unwrap()
        .value = PropertyValue::Real(8.0);
    let scale = snapshot.variables.len();
    [
        measure_adapter(
            nuif_figcraft::PROFILE_NAME,
            "import",
            "adapter_figcraft_variables_import",
            scale,
            20,
            500_000_000,
            || {
                let snapshot =
                    nuif_figcraft::parse_snapshot(black_box(FIGCRAFT_VARIABLES)).unwrap();
                let imported =
                    nuif_figcraft::import_snapshot(&snapshot, black_box(&correspondence)).unwrap();
                imported.document.tokens.len() as u64
            },
        ),
        measure_adapter(
            nuif_figcraft::PROFILE_NAME,
            "export",
            "adapter_figcraft_variables_plan",
            scale,
            20,
            500_000_000,
            || {
                let plan = nuif_figcraft::plan_variables(
                    black_box(&edited),
                    black_box(&snapshot),
                    black_box(&imported.correspondence),
                )
                .unwrap();
                plan.steps.len() as u64
            },
        ),
    ]
}

fn measure_figcraft_nodes() -> [CaseReport; 2] {
    let snapshot = nuif_figcraft::parse_node_snapshot(FIGCRAFT_NODES).unwrap();
    let correspondence = nuif_figcraft::NodeCorrespondence::default();
    let options = nuif_figcraft::HostOptions::default();
    let imported = nuif_figcraft::import_nodes(&snapshot, &correspondence).unwrap();
    let mut edited = imported.document;
    let root = edited.roots[0];
    edited.entities.get_mut(&root).unwrap().authored.layout.gap = 12.0;
    let scale = edited.entities.len();
    [
        measure_adapter(
            nuif_figcraft::NODES_PROFILE_NAME,
            "import",
            "adapter_figcraft_nodes_import",
            scale,
            20,
            500_000_000,
            || {
                let snapshot =
                    nuif_figcraft::parse_node_snapshot(black_box(FIGCRAFT_NODES)).unwrap();
                let imported =
                    nuif_figcraft::import_nodes(&snapshot, black_box(&correspondence)).unwrap();
                imported.document.entities.len() as u64
            },
        ),
        measure_adapter(
            nuif_figcraft::NODES_PROFILE_NAME,
            "export",
            "adapter_figcraft_nodes_plan",
            scale,
            20,
            500_000_000,
            || {
                let plan = nuif_figcraft::plan_nodes(
                    black_box(&edited),
                    black_box(&snapshot),
                    black_box(&imported.correspondence),
                    black_box(&options),
                )
                .unwrap();
                plan.steps.len() as u64
            },
        ),
    ]
}

fn adapter_benchmark_coverage(cases: &[CaseReport]) -> AdapterCoverage {
    let index: serde_json::Value =
        serde_json::from_str(ADAPTER_INDEX).expect("checked-in adapter index parses");
    let integrated = index["targets"]
        .as_array()
        .expect("adapter targets array")
        .iter()
        .filter(|target| target["status"] == "integrated")
        .collect::<Vec<_>>();
    let mut expected_profiles = Vec::new();
    let mut expected_directions = Vec::new();
    for target in integrated {
        for profile in target["profiles"]
            .as_array()
            .expect("integrated profiles array")
        {
            let name = profile["name"].as_str().expect("integrated profile name");
            expected_profiles.push(name.to_owned());
            let directions = profile["directions"]
                .as_array()
                .expect("integrated profile directions array");
            for direction in directions {
                expected_directions.push(format!(
                    "{name}:{}",
                    direction.as_str().expect("integrated direction")
                ));
            }
        }
    }
    expected_profiles.sort();
    expected_profiles.dedup();
    expected_directions.sort();
    expected_directions.dedup();
    let mut benchmarked_profiles = cases
        .iter()
        .filter_map(|case| case.adapter_profile.map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    benchmarked_profiles.sort();
    benchmarked_profiles.dedup();
    let mut benchmarked_directions = cases
        .iter()
        .filter_map(|case| {
            Some(format!(
                "{}:{}",
                case.adapter_profile?, case.adapter_direction?
            ))
        })
        .collect::<Vec<_>>();
    benchmarked_directions.sort();
    benchmarked_directions.dedup();
    let missing_profiles = expected_profiles
        .iter()
        .filter(|profile| !benchmarked_profiles.contains(profile))
        .cloned()
        .collect::<Vec<_>>();
    let unexpected_profiles = benchmarked_profiles
        .iter()
        .filter(|profile| !expected_profiles.contains(profile))
        .cloned()
        .collect::<Vec<_>>();
    let missing_directions = expected_directions
        .iter()
        .filter(|direction| !benchmarked_directions.contains(direction))
        .cloned()
        .collect::<Vec<_>>();
    let unexpected_directions = benchmarked_directions
        .iter()
        .filter(|direction| !expected_directions.contains(direction))
        .cloned()
        .collect::<Vec<_>>();
    let passed = missing_profiles.is_empty()
        && unexpected_profiles.is_empty()
        && missing_directions.is_empty()
        && unexpected_directions.is_empty();
    AdapterCoverage {
        expected_profiles,
        benchmarked_profiles,
        expected_directions,
        benchmarked_directions,
        missing_profiles,
        unexpected_profiles,
        missing_directions,
        unexpected_directions,
        passed,
    }
}

fn measure_adapter(
    adapter_profile: &'static str,
    adapter_direction: &'static str,
    name: &'static str,
    scale: usize,
    iterations_per_sample: usize,
    budget_nanoseconds: u128,
    operation: impl FnMut() -> u64,
) -> CaseReport {
    let mut report = measure(
        name,
        scale,
        iterations_per_sample,
        budget_nanoseconds,
        operation,
    );
    report.adapter_profile = Some(adapter_profile);
    report.adapter_direction = Some(adapter_direction);
    report
}

fn measure(
    name: &'static str,
    scale: usize,
    iterations_per_sample: usize,
    budget_nanoseconds: u128,
    mut operation: impl FnMut() -> u64,
) -> CaseReport {
    for _ in 0..WARMUP_INVOCATIONS {
        black_box(operation());
    }
    let region = Region::new(GLOBAL);
    let allocation_checksum = black_box(operation());
    let allocation = region.change();
    let retained = retained_bytes(allocation);

    let mut samples = Vec::with_capacity(SAMPLES);
    let mut checksum = allocation_checksum;
    for sample in 0..SAMPLES {
        let started = Instant::now();
        for iteration in 0..iterations_per_sample {
            let value = black_box(operation());
            checksum = checksum.rotate_left(7) ^ value ^ (sample as u64) ^ (iteration as u64);
        }
        samples.push(started.elapsed().as_nanos() / iterations_per_sample as u128);
    }
    samples.sort_unstable();
    let median = samples[SAMPLES / 2];
    let p95 = samples[(SAMPLES * 95).div_ceil(100).saturating_sub(1)];
    let within_time = median <= budget_nanoseconds && p95 <= budget_nanoseconds * 2;
    let within_allocations = allocation.bytes_allocated <= MAX_ALLOCATED_BYTES_PER_INVOCATION;
    CaseReport {
        name,
        adapter_profile: None,
        adapter_direction: None,
        scale,
        iterations_per_sample,
        samples: SAMPLES,
        median_nanoseconds: median,
        p95_nanoseconds: p95,
        minimum_nanoseconds: samples[0],
        maximum_nanoseconds: samples[SAMPLES - 1],
        budget_nanoseconds,
        allocations_per_invocation: allocation.allocations,
        allocated_bytes_per_invocation: allocation.bytes_allocated,
        retained_bytes_per_invocation: retained,
        checksum,
        within_time_budget: within_time,
        within_allocation_budget: within_allocations,
        passed: within_time && within_allocations,
    }
}

fn retained_bytes(stats: Stats) -> i128 {
    stats.bytes_allocated as i128 - stats.bytes_deallocated as i128
}

fn parse_output() -> Result<Option<PathBuf>, String> {
    let mut args = env::args().skip(1);
    let mut output = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--output" => {
                output = Some(
                    args.next()
                        .ok_or_else(|| "--output requires a path".to_owned())?
                        .into(),
                );
            }
            unknown => return Err(format!("unknown argument {unknown:?}")),
        }
    }
    Ok(output)
}

fn rustc_version() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map_or_else(|| "unknown".to_owned(), |version| version.trim().to_owned())
}

fn cpu_model() -> Option<String> {
    if let Ok(output) = Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        && output.status.success()
    {
        return String::from_utf8(output.stdout)
            .ok()
            .map(|value| value.trim().to_owned());
    }
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|cpuinfo| {
            cpuinfo.lines().find_map(|line| {
                line.strip_prefix("model name\t:")
                    .map(|value| value.trim().to_owned())
            })
        })
}

fn fail(message: &str) -> ! {
    eprintln!("performance-profile: {message}");
    std::process::exit(1)
}
