use rustmotion::loader::load_scenario_from_source;
use serde_json::{json, Value};
use std::path::PathBuf;

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rm_limits_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn load_err(doc: &Value) -> String {
    match load_scenario_from_source(None, Some(&doc.to_string())) {
        Ok(_) => panic!("expected a named error, the scenario loaded"),
        Err(e) => e.to_string(),
    }
}

fn doubling_components(levels: usize) -> Value {
    let mut components = serde_json::Map::new();
    for i in 0..levels {
        let template = if i + 1 == levels {
            json!({ "type": "text", "content": "leaf" })
        } else {
            json!({ "type": "div", "children": [
                { "use": format!("c{}", i + 1) },
                { "use": format!("c{}", i + 1) }
            ]})
        };
        components.insert(
            format!("c{i}"),
            json!({ "params": {}, "template": template }),
        );
    }
    json!({
        "video": { "width": 100, "height": 100 },
        "components": components,
        "scenes": [{ "duration": 1.0, "children": [{ "use": "c0" }] }]
    })
}

fn nested_div_component_chain(components: usize, divs_each: usize) -> Value {
    let mut defs = serde_json::Map::new();
    for i in 0..components {
        let mut node = if i + 1 == components {
            json!({ "type": "text", "content": "leaf" })
        } else {
            json!({ "use": format!("c{}", i + 1) })
        };
        for _ in 0..divs_each {
            node = json!({ "type": "div", "children": [node] });
        }
        defs.insert(format!("c{i}"), json!({ "params": {}, "template": node }));
    }
    json!({
        "video": { "width": 100, "height": 100 },
        "components": defs,
        "scenes": [{ "duration": 1.0, "children": [{ "use": "c0" }] }]
    })
}

fn scenario_with_video_and_duration(video: Value, duration: f64) -> Value {
    json!({ "video": video, "scenes": [{ "duration": duration, "children": [] }] })
}

#[test]
fn doubling_use_chain_is_refused_by_the_node_budget_before_memory_is_exhausted() {
    let message = load_err(&doubling_components(26));
    assert!(message.contains("budget"), "{message}");
}

#[test]
fn for_each_of_ten_thousand_small_items_still_loads() {
    let items: Vec<Value> = (0..10_000).map(|i| json!({ "label": i })).collect();
    let doc = json!({
        "video": { "width": 100, "height": 100 },
        "scenes": [{ "duration": 1.0, "children": [{
            "for-each": items,
            "template": { "type": "div", "children": [
                { "type": "text", "content": "$label" }
            ]}
        }]}]
    });
    let resolved = load_scenario_from_source(None, Some(&doc.to_string())).expect("loads");
    assert_eq!(resolved.views[0].scenes[0].children.len(), 10_000);
}

#[test]
fn for_each_charges_the_nodes_it_produces_not_its_item_count() {
    let items: Vec<Value> = (0..50_000).map(|i| json!({ "label": i })).collect();
    let mut template = json!({ "type": "text", "content": "$label" });
    for _ in 0..40 {
        template =
            json!({ "type": "div", "children": [template, { "type": "text", "content": "x" }] });
    }
    let doc = json!({
        "video": { "width": 100, "height": 100 },
        "scenes": [{ "duration": 1.0, "children": [{ "for-each": items, "template": template }] }]
    });
    let message = load_err(&doc);
    assert!(message.contains("budget"), "{message}");
}

#[test]
fn a_tree_deeper_than_the_nesting_limit_is_a_named_error() {
    let message = load_err(&nested_div_component_chain(10, 40));
    assert!(message.contains("nesting"), "{message}");
    assert!(message.contains("<inline>"), "{message}");
    assert!(message.contains("scenes[0]"), "{message}");
}

fn nested_divs_reaching_the_nesting_limit(divs: usize) -> Value {
    let mut node = json!({ "type": "text", "content": "leaf", "style": { "color": "#ffffff" } });
    for _ in 0..divs {
        node = json!({ "type": "div", "children": [node] });
    }
    json!({
        "video": { "width": 100, "height": 100 },
        "components": { "inner": { "params": {}, "template": node } },
        "scenes": [{ "duration": 1.0, "children": [{ "use": "inner" }] }]
    })
}

fn stack_bytes_for_the_build_profile() -> usize {
    if cfg!(debug_assertions) {
        64 * 1024 * 1024
    } else {
        2 * 1024 * 1024
    }
}

#[test]
fn a_tree_at_the_nesting_limit_loads_validates_and_renders_on_a_two_megabyte_stack() {
    let doc = nested_divs_reaching_the_nesting_limit(61);
    let outcome = std::thread::Builder::new()
        .stack_size(stack_bytes_for_the_build_profile())
        .spawn(move || {
            let scenario = load_scenario_from_source(None, Some(&doc.to_string()))
                .expect("loads at the limit");
            let _ = rustmotion::cli::validate_scenario(&scenario);
            let tasks = rustmotion::encode::build_frame_tasks(&scenario);
            rustmotion::encode::render_frame_task_scaled(
                &scenario.video,
                &scenario,
                &tasks[0],
                1.0,
            )
            .expect("renders at the limit");
        })
        .unwrap()
        .join();
    assert!(outcome.is_ok(), "stack overflow or panic at the limit");
}

fn two_components_nesting(first_divs: usize, second_divs: usize) -> Value {
    let mut leaf = json!({ "type": "text", "content": "leaf", "style": { "color": "#ffffff" } });
    for _ in 0..second_divs {
        leaf = json!({ "type": "div", "children": [leaf] });
    }
    let mut first = json!({ "use": "second" });
    for _ in 0..first_divs {
        first = json!({ "type": "div", "children": [first] });
    }
    json!({
        "video": { "width": 100, "height": 100 },
        "components": {
            "first": { "params": {}, "template": first },
            "second": { "params": {}, "template": leaf }
        },
        "scenes": [{ "duration": 1.0, "children": [{ "use": "first" }] }]
    })
}

#[test]
fn the_nesting_limit_counts_levels_across_components() {
    load_scenario_from_source(None, Some(&two_components_nesting(30, 31).to_string()))
        .expect("exactly at the limit");
    let message = load_err(&two_components_nesting(31, 31));
    assert!(message.contains("nesting"), "{message}");
}

#[test]
fn include_fan_out_is_capped_by_a_total_file_count() {
    let dir = scratch_dir("fanout");
    let levels = 8;
    for level in 0..levels {
        let scenes: Vec<Value> = if level + 1 == levels {
            vec![json!({ "duration": 1.0, "children": [] })]
        } else {
            (0..5)
                .map(|_| json!({ "include": format!("l{}.json", level + 1) }))
                .collect()
        };
        std::fs::write(
            dir.join(format!("l{level}.json")),
            json!({ "video": { "width": 100, "height": 100 }, "scenes": scenes }).to_string(),
        )
        .unwrap();
    }
    let err =
        rustmotion::loader::load_input(&dir.join("l0.json")).expect_err("fan-out must be refused");
    let message = err.to_string();
    assert!(message.contains("1000"), "{message}");
    assert!(message.contains("include"), "{message}");
}

#[test]
fn a_modest_include_fan_out_still_loads() {
    let dir = scratch_dir("modest");
    std::fs::write(
        dir.join("leaf.json"),
        json!({ "video": { "width": 100, "height": 100 },
            "scenes": [{ "duration": 1.0, "children": [] }] })
        .to_string(),
    )
    .unwrap();
    let scenes: Vec<Value> = (0..50).map(|_| json!({ "include": "leaf.json" })).collect();
    std::fs::write(
        dir.join("root.json"),
        json!({ "video": { "width": 100, "height": 100 }, "scenes": scenes }).to_string(),
    )
    .unwrap();
    let resolved = rustmotion::loader::load_input(&dir.join("root.json")).expect("loads");
    assert_eq!(resolved.views[0].scenes.len(), 50);
}

#[test]
fn an_absurd_fps_is_refused_with_field_value_and_limit() {
    let message = load_err(&scenario_with_video_and_duration(
        json!({ "width": 100, "height": 100, "fps": 4_000_000_000u64 }),
        1.0,
    ));
    assert!(message.contains("fps"), "{message}");
    assert!(message.contains("4000000000"), "{message}");
    assert!(message.contains("1000"), "{message}");
}

#[test]
fn an_oversized_width_or_height_is_refused() {
    let wide = load_err(&scenario_with_video_and_duration(
        json!({ "width": 20000, "height": 100 }),
        1.0,
    ));
    assert!(wide.contains("width") && wide.contains("16384"), "{wide}");
    let tall = load_err(&scenario_with_video_and_duration(
        json!({ "width": 100, "height": 16385 }),
        1.0,
    ));
    assert!(tall.contains("height") && tall.contains("16384"), "{tall}");
}

#[test]
fn the_limits_themselves_are_accepted() {
    let doc = scenario_with_video_and_duration(
        json!({ "width": 16384, "height": 16384, "fps": 1000 }),
        1.0,
    );
    load_scenario_from_source(None, Some(&doc.to_string())).expect("limits are inclusive");
}

#[test]
fn a_total_frame_count_past_the_cap_is_refused() {
    let message = load_err(&scenario_with_video_and_duration(
        json!({ "width": 100, "height": 100, "fps": 60 }),
        1.0e9,
    ));
    assert!(message.contains("frames"), "{message}");
    assert!(message.contains("1000000"), "{message}");
}

#[test]
fn a_non_finite_scene_duration_is_refused() {
    let raw = r#"{"video":{"width":100,"height":100},"scenes":[{"duration":1e999,"children":[]}]}"#;
    let outcome = load_scenario_from_source(None, Some(raw));
    assert!(outcome.is_err());
}

#[test]
fn zero_fps_is_still_left_to_the_existing_validator() {
    let doc =
        scenario_with_video_and_duration(json!({ "width": 100, "height": 100, "fps": 0 }), 1.0);
    load_scenario_from_source(None, Some(&doc.to_string()))
        .expect("zero is reported by validate, not by the limits");
}
