//! End-to-end wiring of `nuif css-tokens` and `nuif figcraft` through the binary.

use std::fs;
use std::path::Path;
use std::process::Command;

fn nuif(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_nuif"))
        .args(args)
        .output()
        .expect("the nuif binary runs")
}

fn ok(args: &[&str]) -> String {
    let output = nuif(args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn path(directory: &Path, name: &str) -> String {
    directory.join(name).to_string_lossy().into_owned()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one end-to-end composition of every command keeps the shared files visible"
)]
fn css_tokens_and_figcraft_commands_compose() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let css =
        ":root {\n  --surface: #ffffff;\n  --radius: 6px;\n}\n.dark {\n  --surface: #171717;\n}\n";
    fs::write(dir.join("tokens.css"), css).unwrap();
    fs::write(
        dir.join("profile.json"),
        r#"{"collections":[{"name":"Colour","modes":["Light","Dark"]}],"scopes":[{"selector":":root","mode":null},{"selector":".dark","mode":"Dark"}]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("empty.json"),
        r#"{"collections":[],"variables":[]}"#,
    )
    .unwrap();

    ok(&[
        "css-tokens",
        "import",
        "--profile",
        &path(dir, "profile.json"),
        "--output",
        &path(dir, "tokens.nuif.json"),
        "--report",
        &path(dir, "css-report.json"),
        &path(dir, "tokens.css"),
    ]);
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("css-report.json")).unwrap()).unwrap();
    assert_eq!(report[0]["correspondences"].as_array().unwrap().len(), 4);

    fs::create_dir(dir.join("out")).unwrap();
    let sync = ok(&[
        "css-tokens",
        "sync",
        "--profile",
        &path(dir, "profile.json"),
        "--edited",
        &path(dir, "tokens.nuif.json"),
        "--output-dir",
        &path(dir, "out"),
        &path(dir, "tokens.css"),
    ]);
    assert!(sync.contains("\"edits\""));
    assert_eq!(fs::read_to_string(dir.join("out/tokens.css")).unwrap(), css);

    let plan = ok(&[
        "figcraft",
        "plan",
        "--document",
        &path(dir, "tokens.nuif.json"),
        "--snapshot",
        &path(dir, "empty.json"),
        "--script",
        &path(dir, "script.json"),
        "--plan",
        &path(dir, "plan.json"),
    ]);
    assert!(plan.contains("\"steps\": 5"));
    let script: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("script.json")).unwrap()).unwrap();
    assert_eq!(script[0]["command"], "variable.createCollection");

    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../adapters/figcraft/fixtures/variables-list.json"
    );
    ok(&[
        "figcraft",
        "import",
        "--snapshot",
        fixture,
        "--output",
        &path(dir, "host.nuif.json"),
        "--correspondence-out",
        &path(dir, "correspondence.json"),
    ]);
    let link = ok(&[
        "figcraft",
        "link",
        "--document",
        &path(dir, "tokens.nuif.json"),
        "--snapshot",
        fixture,
        "--correspondence-out",
        &path(dir, "linked.json"),
    ]);
    assert!(link.contains("\"linked_variables\": 1"));

    let nodes = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../adapters/figcraft/fixtures/nodes-card.json"
    );
    let imported = ok(&[
        "figcraft",
        "nodes-import",
        "--snapshot",
        nodes,
        "--output",
        &path(dir, "layers.nuif.json"),
        "--correspondence-out",
        &path(dir, "layers-c.json"),
    ]);
    assert!(imported.contains("\"repaired\""));
    let layer_plan = ok(&[
        "figcraft",
        "nodes-plan",
        "--document",
        &path(dir, "layers.nuif.json"),
        "--snapshot",
        nodes,
        "--correspondence",
        &path(dir, "layers-c.json"),
        "--script",
        &path(dir, "layers-script.json"),
        "--plan",
        &path(dir, "layers-plan.json"),
    ]);
    assert!(layer_plan.contains("\"steps\": 6"));

    // Components: the saved file must be a FigCraft archive.
    let components = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../adapters/figcraft/fixtures/nodes-components.json"
    );
    let imported = ok(&[
        "figcraft",
        "nodes-import",
        "--snapshot",
        components,
        "--output",
        &path(dir, "components.nuif.json"),
    ]);
    assert!(imported.contains("\"repaired\""));
    fs::write(dir.join("not-saved.figcraft"), b"plain text").unwrap();
    let refused = nuif(&[
        "figcraft",
        "nodes-import",
        "--snapshot",
        components,
        "--output",
        &path(dir, "components.nuif.json"),
        "--saved",
        &path(dir, "not-saved.figcraft"),
    ]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("FIGCRAFT_SAVED_INVALID"));

    // Variable bindings resolve through a variable.list snapshot.
    let fixtures = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../adapters/figcraft/fixtures/"
    );
    ok(&[
        "figcraft",
        "nodes-import",
        "--snapshot",
        &format!("{fixtures}nodes-bound.json"),
        "--variables",
        &format!("{fixtures}variables-bound.json"),
        "--output",
        &path(dir, "bound.nuif.json"),
    ]);
    let bound = fs::read_to_string(dir.join("bound.nuif.json")).unwrap();
    assert!(bound.contains("\"token_bindings\""));

    let refused = nuif(&[
        "figcraft",
        "plan",
        "--document",
        &path(dir, "tokens.nuif.json"),
        "--bogus",
        "x",
    ]);
    assert_eq!(refused.status.code(), Some(2));
}
