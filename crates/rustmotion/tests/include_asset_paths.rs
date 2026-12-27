use rustmotion::loader::{load_input, load_scenario_document_at};
use serde_json::{json, Value};
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rm_include_assets_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    std::fs::write(dir.join("parts/logo.png"), b"x").unwrap();
    dir
}

fn part() -> Value {
    json!({
        "video": { "width": 320, "height": 180 },
        "scenes": [{ "duration": 1.0, "children": [{
            "for-each": [{ "img": "logo.png" }],
            "template": { "type": "image", "src": "$img" }
        }] }]
    })
}

fn first_source(scenario: &rustmotion::schema::ResolvedScenario) -> PathBuf {
    let src = &scenario.views[0].scenes[0].children[0]["src"];
    PathBuf::from(src.as_str().expect("src is a string"))
}

#[test]
fn a_path_bound_by_for_each_resolves_next_to_the_included_file() {
    let dir = scratch("for_each");
    std::fs::write(dir.join("parts/part.json"), part().to_string()).unwrap();
    let parent = dir.join("main.json");
    std::fs::write(
        &parent,
        json!({
            "video": { "width": 320, "height": 180 },
            "scenes": [{ "include": "parts/part.json" }]
        })
        .to_string(),
    )
    .unwrap();

    let source = first_source(&load_input(&parent).expect("include resolves"));

    assert!(source.is_absolute(), "left relative: {}", source.display());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unsaved_document_loads_as_if_it_were_the_file_at_its_path() {
    let dir = scratch("document");
    let source = first_source(
        &load_scenario_document_at(part(), &dir.join("parts/part.json")).expect("document loads"),
    );

    assert!(source.is_absolute(), "left relative: {}", source.display());
    std::fs::remove_dir_all(&dir).unwrap();
}
