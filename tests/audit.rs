// SPDX-License-Identifier: MPL-2.0
mod rb003;
#[allow(dead_code)]
mod support;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::process::Command;
use support::Dataset;

fn invoke(files: &Dataset, review: bool) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_robot-failure-lens"));
    command
        .env_clear()
        .env("PATH", "/nonexistent")
        .arg("audit")
        .args(
            ["launches.json", "annotations.json", "datasets.json"].map(|name| files.0.join(name)),
        );
    if review {
        command.arg(files.0.join("reviews.json"));
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn write_json(data: &Dataset, file: &str, value: &Value) {
    data.write(file, &serde_json::to_vec(value).unwrap());
}

fn run_report(
    data: &Dataset,
    manifest: &Value,
    annotations: &Value,
    reviews: Option<&Value>,
) -> Value {
    write_json(data, "launches.json", manifest);
    write_json(data, "annotations.json", annotations);
    write_json(
        data,
        "datasets.json",
        &json!({"schema_version":1,"datasets":{"synthetic-grasp-v1":"."}}),
    );
    if let Some(review) = reviews {
        write_json(data, "reviews.json", review);
    }
    invoke(data, reviews.is_some())
}

fn row<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run_id"] == id)
        .unwrap()
}

fn group<'a>(report: &'a Value, position: &str, variant: &str) -> &'a Value {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["start_position_id"] == position && g["variant"] == variant)
        .unwrap_or_else(|| panic!("missing group {position}/{variant}: {}", report["groups"]))
}

fn comparison<'a>(report: &'a Value, position: &str) -> &'a Value {
    report["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["start_position_id"] == position)
        .unwrap()
}

fn has_issue(report: &Value, code: &str) -> bool {
    report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|issue| issue["code"] == code)
}

fn subset(actual: &Value, expected: &Value) {
    if let Some(object) = expected.as_object() {
        for (key, value) in object {
            assert!(actual.get(key).is_some(), "missing {key} in {actual}");
            subset(&actual[key], value);
        }
    } else if actual.is_f64() || expected.is_f64() {
        assert_eq!(actual.as_f64(), expected.as_f64());
    } else {
        assert_eq!(actual, expected);
    }
}

// The three public annotation examples cover autonomous, assisted and failed runs.
// Generate independent episode and evidence ranges, including four unresolved runs.
fn desktop_example() -> (Value, Value) {
    let (mut manifest, _, mut annotations, _) = rb003::examples();
    let mut launches = Vec::new();
    let mut labels = Vec::new();
    for i in 0..100 {
        let number = i + 1;
        let id = format!("R-{number:03}");
        let mut launch = manifest["runs"][i % 2].clone();
        launch["run_id"] = json!(id);
        launch["started_at"] = json!(format!("2026-12-05T07:{:02}:{:02}Z", i / 6, i % 6 * 10));
        launch["locate"]["episode_index"] = json!(i);
        let template = match number {
            2 | 12 | 28 | 46 | 67 | 98 => 1,
            3 | 7 | 11 | 15 | 25 | 31 | 42 | 51 | 58 | 77 | 99 => 2,
            _ => 0,
        };
        let mut label = annotations["annotations"][template].clone();
        label["run_id"] = json!(id);
        label["annotated_at"] = json!("2026-12-05T08:00:00Z");
        for field in ["result", "intervention", "failure_stage"] {
            if matches!(number, 19 | 36 | 60 | 97) {
                launch["run_state"] = json!("interrupted");
                label[field] = json!({"value":"unknown","evidence":[],"note":null});
                continue;
            }
            for clip in label[field]["evidence"].as_array_mut().unwrap() {
                for edge in ["start", "end_exclusive"] {
                    let offset = clip[edge].as_u64().unwrap() - template as u64 * 10;
                    clip[edge] = json!(i as u64 * 10 + offset);
                }
            }
        }
        launches.push(launch);
        labels.push(label);
    }
    manifest["coverage"]["declared_start_count"] = json!(launches.len());
    manifest["runs"] = json!(launches);
    annotations["annotations"] = json!(labels);
    (manifest, annotations)
}

#[test]
fn bundled_demos_match_synthetic_audit_output() {
    let (complete, mut partial, annotations, _) = rb003::examples();
    let (desktop, labels) = desktop_example();
    partial["runs"].as_array_mut().unwrap().pop();
    let mut reports = Vec::new();
    for (id, mut manifest, mut annotations, episodes) in [
        ("demo-desktop", desktop, labels, 100),
        ("demo-complete", complete, annotations.clone(), 3),
        ("demo-partial", partial, annotations, 3),
    ] {
        let data = rb003::dataset_with_episodes(episodes);
        manifest["batch_id"] = json!(id);
        annotations["batch_id"] = json!(id);
        let mut reviews = rb003::reviews(&manifest, &annotations);
        reviews["batch_id"] = json!(id);
        let mut report = run_report(&data, &manifest, &annotations, Some(&reviews));
        // Only package portable, read-only examples. No machine paths or input bindings.
        report["inputs"]
            .as_object_mut()
            .unwrap()
            .remove("identities");
        for path in report["inputs"].as_object_mut().unwrap().values_mut() {
            *path = json!(
                std::path::Path::new(path.as_str().unwrap())
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
            );
        }
        for issue in report["issues"].as_array_mut().unwrap() {
            let file = std::path::Path::new(issue["file"].as_str().unwrap());
            issue["file"] = json!(file.file_name().unwrap().to_str().unwrap());
        }
        for run in report["runs"].as_array_mut().unwrap() {
            if let Some(location) = run["location"].as_object_mut() {
                location.insert("dataset".into(), json!("synthetic-grasp-v1"));
            }
        }
        reports.push(report);
    }
    assert_eq!(reports[0]["batch"]["completed_count"], 85);
    assert_eq!(reports[0]["batch"]["autonomous_completed_count"], 79);
    assert_eq!(reports[0]["batch"]["result_unknown_count"], 4);
    assert_eq!(reports[0]["batch"]["intervention_count"], 6);
    for (i, expected) in [0.75, 0.85, 0.8, 0.95, 0.9].iter().enumerate() {
        assert_eq!(
            reports[0]["overview"]["trend"][i],
            json!({
                "first_start": 20*i+1, "last_start": 20*i+20, "task_completion_rate": expected
            })
        );
    }
    // A deterministic, portable snapshot, written only to a new file on explicit request.
    if let Some(path) = std::env::var_os("RFL_DEMO_OUTPUT") {
        let file = fs::File::create_new(path).unwrap();
        serde_json::to_writer(file, &reports).unwrap();
    }
    let expected: Vec<Value> =
        serde_json::from_str(include_str!("../web/report/demos.json")).unwrap();
    assert!(
        reports == expected,
        "bundled catalog differs from Rust audit output"
    );
}

#[test]
fn overview_needs_known_denominators_and_unambiguous_chronology() {
    let data = rb003::dataset();
    let (mut manifest, partial, annotations, _) = rb003::examples();
    let reviews = rb003::reviews(&manifest, &annotations);
    let read = |source: &Value| {
        run_report(&data, source, &annotations, Some(&reviews))["overview"].clone()
    };
    let unavailable = json!({"schema_version":1,"task_completion_rate":null,"trend":null});
    assert_eq!(read(&partial), unavailable);
    let mut empty = manifest.clone();
    empty["runs"] = json!([]);
    empty["coverage"]["declared_start_count"] = json!(0);
    assert_eq!(read(&empty), unavailable);
    assert_eq!(
        read(&manifest),
        json!({
            "schema_version":1, "task_completion_rate":0.5,
            "trend":[{"first_start":1,"last_start":4,"task_completion_rate":0.5}]
        })
    );
    for time in [
        Value::Null,
        json!("invalid"),
        manifest["runs"][0]["started_at"].clone(),
    ] {
        manifest["runs"][1]["started_at"] = time;
        assert_eq!(
            read(&manifest),
            json!({"schema_version":1,"task_completion_rate":0.5,"trend":null})
        );
    }
    manifest["runs"][1]["started_at"] = json!("2026-12-05T07:00:00.1Z");
    let zero = run_report(&data, &manifest, &annotations, None);
    assert_eq!(zero["overview"]["task_completion_rate"], 0.0);
    assert_eq!(zero["overview"]["trend"][0]["task_completion_rate"], 0.0);
}

#[test]
fn trend_sorts_by_time_before_splitting_a_short_last_window() {
    let data = rb003::dataset_with_episodes(21);
    let (mut manifest, mut annotations) = desktop_example();
    manifest["runs"].as_array_mut().unwrap().truncate(21);
    annotations["annotations"]
        .as_array_mut()
        .unwrap()
        .truncate(21);
    manifest["coverage"]["declared_start_count"] = json!(21);
    let reviews = rb003::reviews(&manifest, &annotations);
    // Move failure R-003 past all other starts without changing its row or ID.
    manifest["runs"][2]["started_at"] = json!("2026-12-05T07:10:00Z");
    let report = run_report(&data, &manifest, &annotations, Some(&reviews));
    assert_eq!(
        report["overview"]["trend"],
        json!([
            {"first_start":1,"last_start":20,"task_completion_rate":0.8},
            {"first_start":21,"last_start":21,"task_completion_rate":0.0}
        ])
    );
}

#[test]
fn input_identities_follow_the_bytes_passed_to_audit() {
    let data = rb003::dataset();
    let (manifest, _, annotations, _) = rb003::examples();
    let report = run_report(&data, &manifest, &annotations, None);
    let identity = |file| {
        let bytes = fs::read(data.0.join(file)).unwrap();
        json!({"size_bytes": bytes.len(), "sha256": format!("{:x}", Sha256::digest(bytes))})
    };
    for (key, file) in [
        ("launch_manifest", "launches.json"),
        ("annotations", "annotations.json"),
        ("datasets", "datasets.json"),
    ] {
        assert_eq!(report["inputs"]["identities"][key], identity(file));
    }

    let mut same_document = fs::read(data.0.join("annotations.json")).unwrap();
    same_document.push(b'\n');
    data.write("annotations.json", &same_document);
    let reformatted = invoke(&data, false);
    assert_eq!(reformatted["runs"], report["runs"]);
    assert_eq!(
        reformatted["inputs"]["identities"]["annotations"],
        identity("annotations.json")
    );
    assert_ne!(reformatted["inputs"], report["inputs"]);

    data.write("annotations.json", b"{");
    assert!(invoke(&data, false)["inputs"]["identities"]["annotations"].is_null());
}

#[test]
fn c2_complete_and_unknown_denominators() {
    let data = rb003::dataset();
    let (manifest, incomplete, annotations, expected) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    for (input, field) in [(&manifest, "complete"), (&incomplete, "unknown")] {
        let report = run_report(&data, input, &annotations, Some(&reviewed));
        println!("C2 {field}: {}", report["batch"]);
        assert_eq!(report["kind"], "audit_report");
        assert_eq!(report["schema_version"], 1);
        subset(&report["batch"], &expected[field]["batch"]);
        for (variant, counts) in expected[field]["variants"].as_object().unwrap() {
            subset(group(&report, "left", variant), counts);
        }
        subset(
            comparison(&report, "left"),
            &json!({"status":expected[field]["comparison"]["status"]}),
        );
        if field == "unknown" {
            assert_eq!(comparison(&report, "left")["reason"], "denominator_unknown");
        }
        if field == "complete" {
            assert_eq!(
                comparison(&report, "left")["close_wait_ms"],
                json!({"a":200,"b":1200})
            );
        }
        for expected_row in expected["complete"]["runs"].as_array().unwrap() {
            let actual = row(&report, expected_row["run_id"].as_str().unwrap());
            for field in ["result", "intervention", "failure_stage"] {
                assert_eq!(actual[field]["value"], expected_row[field]);
            }
            for field in ["run_state", "evidence_status"] {
                assert_eq!(actual[field], expected_row[field]);
            }
        }
        for issue in expected["complete"]["issues"].as_array().unwrap() {
            assert!(
                report["issues"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["run_id"] == issue["run_id"] && i["code"] == issue["code"])
            );
        }
        assert_eq!(
            row(&report, "r03")["upstream_label"]["raw"]["success"],
            true
        );
        assert_eq!(
            row(&report, "r01")["location"]["actions"]["file_rows"],
            json!({"start":0, "end_exclusive":10})
        );
        assert_eq!(
            row(&report, "r02")["location"]["cameras"][0]["verified_container_samples"],
            json!({"start":10, "end_exclusive":20})
        );
    }
}

fn apply_change(file: &mut Value, change: &Value) {
    let copy = change
        .get("copy_from")
        .map(|p| file.pointer(p.as_str().unwrap()).unwrap().clone());
    let target = change["target"].as_str().unwrap();
    let value = copy.unwrap_or_else(|| change["value"].clone());
    if let Some(parent) = target.strip_suffix("/-") {
        file.pointer_mut(parent)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(value);
    } else {
        *file.pointer_mut(target).unwrap() = value;
    }
}

#[test]
fn all_eight_c2_variants_through_cli() {
    let data = rb003::dataset();
    let (manifest, _, annotations, expected) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    for variant in expected["variations"].as_array().unwrap() {
        let mut launch = manifest.clone();
        let mut labels = annotations.clone();
        for change in variant["changes"].as_array().unwrap() {
            apply_change(
                if change["file"] == "launch-complete.json" {
                    &mut launch
                } else {
                    &mut labels
                },
                change,
            );
        }
        let result = run_report(&data, &launch, &labels, Some(&reviewed));
        let expect = &variant["expected"];
        println!("C2 {}: {}", variant["case_id"], result["batch"]);
        subset(&result["batch"], &expect["batch"]);
        if let Some(code) = expect["issue"].as_str() {
            assert!(has_issue(&result, code), "{result}");
        }
        if let Some(id) = expect["run_id"].as_str() {
            let run = row(&result, id);
            for field in ["result", "intervention"] {
                if let Some(value) = expect.get(field) {
                    assert_eq!(&run[field]["value"], value);
                }
            }
            if let Some(value) = expect.get("variant") {
                assert_eq!(&run["conditions"]["variant"], value);
            }
        }
        if let Some(issues) = expect["diagnostics"].as_array() {
            let actual: Vec<_> = result["issues"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|issue| issue["code"] == "duplicate_record")
                .collect();
            assert_eq!(actual.len(), issues.len());
            for (actual, expect) in actual.into_iter().zip(issues) {
                subset(actual, expect);
            }
        }
        if let Some(outcome) = expect.get("comparison") {
            subset(comparison(&result, "left"), outcome);
        }
        if let Some(groups) = expect["groups"].as_object() {
            for (position, variants) in groups {
                for (variant, counts) in variants.as_object().unwrap() {
                    subset(group(&result, position, variant), counts);
                }
            }
        }
        if let Some(comparisons) = expect["comparisons"].as_object() {
            for (position, outcome) in comparisons {
                subset(
                    comparison(&result, position),
                    &json!({"status":outcome["status"]}),
                );
            }
        }
    }
}

#[test]
fn retains_starts_without_evidence_review_and_blocks_short_no_intervention() {
    let data = rb003::dataset();
    let (manifest, _, mut labels, _) = rb003::examples();
    let no_review = run_report(&data, &manifest, &labels, None);
    assert_eq!(no_review["batch"]["start_count"], 4);
    assert_eq!(no_review["batch"]["result_unknown_count"], 4);
    assert_eq!(row(&no_review, "r01")["evidence_status"], "unknown");
    assert_eq!(
        row(&no_review, "r01")["result"]["evidence"][0]["status"],
        "located"
    );
    assert!(has_issue(&no_review, "evidence_review_missing"));

    labels["annotations"][0]["intervention"]["evidence"][0]["start"] = json!(2);
    labels["annotations"][0]["failure_stage"] = json!({
        "value":"not_applicable", "evidence":labels["annotations"][0]["result"]["evidence"], "note":null
    });
    let reviewed = rb003::reviews(&manifest, &labels);
    let short = run_report(&data, &manifest, &labels, Some(&reviewed));
    assert_eq!(row(&short, "r01")["result"]["value"], "completed");
    assert_eq!(row(&short, "r01")["intervention"]["value"], "unknown");
    assert_eq!(row(&short, "r01")["failure_stage"]["value"], "unknown");
    assert!(has_issue(&short, "whole_run_evidence_required"));
}

#[test]
fn misalignment_invalidates_dependent_judgement_only() {
    let data = rb003::dataset();
    let (manifest, _, labels, _) = rb003::examples();
    let mut reviewed = rb003::reviews(&manifest, &labels);
    reviewed["reviews"]["r03"]["alignment"] = json!("misaligned");
    reviewed["reviews"]["r03"]["judgements"]["failure_stage"]["requires_alignment"] = json!(true);
    let result = run_report(&data, &manifest, &labels, Some(&reviewed));
    let run = row(&result, "r03");
    assert_eq!(run["evidence_status"], "partial");
    assert_eq!(run["result"]["value"], "failed");
    assert_eq!(run["failure_stage"]["value"], "unknown");
    assert_eq!(
        run["failure_stage"]["evidence"].as_array().unwrap().len(),
        2
    );
    assert!(has_issue(&result, "judgement_alignment_unverified"));
}

#[test]
fn damaged_latest_and_duplicate_json_fields_fail_closed() {
    let data = rb003::dataset();
    let (manifest, _, mut labels, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &labels);
    let mut latest = labels["annotations"][0].clone();
    latest["revision"] = json!(2);
    latest["result"]["value"] = json!("invalid");
    labels["annotations"].as_array_mut().unwrap().push(latest);
    let initial = run_report(&data, &manifest, &labels, Some(&reviewed));
    assert_eq!(row(&initial, "r01")["result"]["value"], "unknown");
    assert!(has_issue(&initial, "invalid_annotation"));
    assert_eq!(initial["batch"]["start_count"], 4);
    let text = serde_json::to_string(&manifest).unwrap().replacen(
        "\"run_id\":\"r01\"",
        "\"run_id\":\"r01\",\"run_id\":\"other\"",
        1,
    );
    assert_ne!(text, serde_json::to_string(&manifest).unwrap());
    data.write("launches.json", text.as_bytes());
    let ambiguous = invoke(&data, true);
    assert_eq!(ambiguous["batch"]["observed_start_count"], 3);
    assert!(ambiguous["batch"]["start_count"].is_null());
    assert!(has_issue(&ambiguous, "duplicate_json_key"));
    data.write("annotations.json", b"{");
    let unreadable = invoke(&data, true);
    assert_eq!(unreadable["batch"]["result_unknown_count"], 3);
    assert!(has_issue(&unreadable, "input_unreadable"));
}

#[test]
fn identifies_reused_launch_id_and_episode_aliases() {
    let data = rb003::dataset();
    let (mut manifest, _, labels, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &labels);
    let mut duplicate = manifest["runs"][0].clone();
    duplicate["started_at"] = json!("2026-12-05T09:00:00Z");
    manifest["runs"].as_array_mut().unwrap().push(duplicate);
    let result = run_report(&data, &manifest, &labels, Some(&reviewed));
    assert_eq!(result["batch"]["observed_start_count"], 4);
    assert!(result["batch"]["start_count"].is_null());
    assert!(has_issue(&result, "launch_id_reused"));

    manifest["runs"][1]["locate"] =
        json!({"dataset_id":"alias","episode_index":0,"locate_schema_version":1});
    write_json(&data, "launches.json", &manifest);
    write_json(
        &data,
        "datasets.json",
        &json!({"schema_version":1,"datasets":{"synthetic-grasp-v1":".","alias":"."}}),
    );
    let alias = invoke(&data, true);
    assert!(row(&alias, "r01")["location"].is_null());
    assert!(row(&alias, "r02")["location"].is_null());
    assert!(has_issue(&alias, "episode_binding_conflict"));
}

fn shape_issue(report: &Value, code: &str, field: &str) {
    assert!(
        report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["code"] == code
                && issue["field"].as_str().unwrap_or_default() == field
                && issue["severity"] == "error"),
        "missing {code} at {field}: {}",
        report["issues"]
    );
}

#[test]
fn rejects_noncontract_launch_shapes_without_losing_known_starts() {
    let data = rb003::dataset();
    let (manifest, _, annotations, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    let cases = [
        (
            "/runs/0/locate",
            json!(["synthetic-grasp-v1", 0, 1]),
            "locate",
            Value::Null,
            0,
        ),
        (
            "/runs/0/conditions/variant",
            json!({"A":null}),
            "variant",
            json!("unknown"),
            1,
        ),
        (
            "/runs/0/run_state",
            json!({"finished":null}),
            "run_state",
            json!("unknown"),
            1,
        ),
        (
            "/runs/2/upstream_label/normalized_result",
            json!({"completed":null}),
            "upstream_label",
            Value::Null,
            1,
        ),
    ];
    for (path, invalid, key, effective, autonomous) in cases {
        let mut edited = manifest.clone();
        *edited.pointer_mut(path).unwrap() = invalid;
        let report = run_report(&data, &edited, &annotations, Some(&reviewed));
        shape_issue(&report, "invalid_field", path);
        assert_eq!(report["batch"]["observed_start_count"], 4, "{path}");
        assert_eq!(report["batch"]["start_count"], 4, "{path}");
        assert_eq!(
            report["batch"]["autonomous_completed_count"], autonomous,
            "{path}"
        );
        if key == "variant" {
            assert_eq!(row(&report, "r01")["conditions"][key], effective);
            for variant in ["A", "B", "unknown"] {
                assert!(group(&report, "left", variant)["start_count"].is_null());
            }
        } else {
            let id = if key == "upstream_label" {
                "r03"
            } else {
                "r01"
            };
            assert_eq!(row(&report, id)[key], effective);
        }
    }
}

#[test]
fn malformed_annotation_shapes_in_latest_revision_invalidate_only_that_run() {
    let data = rb003::dataset();
    let (manifest, _, annotations, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    for (path, invalid) in [
        ("/result/value", json!({"completed":null})),
        ("/result", json!(["completed", [], null])),
        (
            "/result/evidence/0",
            json!(["video_samples", "observation.overhead", 7, 10]),
        ),
        ("/result/evidence/0/source", json!({"video_samples":null})),
        ("/intervention/value", json!({"none":null})),
        ("/failure_stage/value", json!({"unknown":null})),
    ] {
        let mut edited = annotations.clone();
        let mut latest = edited["annotations"][0].clone();
        latest["revision"] = json!(2);
        *latest.pointer_mut(path).unwrap() = invalid;
        edited["annotations"].as_array_mut().unwrap().push(latest);
        let report = run_report(&data, &manifest, &edited, Some(&reviewed));
        shape_issue(
            &report,
            "invalid_annotation",
            &format!("/annotations/3{path}"),
        );
        assert_eq!(report["batch"]["start_count"], 4, "{path}");
        assert_eq!(report["batch"]["autonomous_completed_count"], 0, "{path}");
        let bad = row(&report, "r01");
        assert_eq!(bad["annotation_revision"], 2);
        for field in ["result", "intervention", "failure_stage"] {
            assert_eq!(bad[field]["value"], "unknown", "{path}");
        }
        assert_eq!(row(&report, "r02")["result"]["value"], "completed");
    }
    // Reproduce the original audit's in-place mutation at the reviewed revision.
    let mut edited = annotations.clone();
    edited["annotations"][0]["result"]["value"] = json!({"completed":null});
    let report = run_report(&data, &manifest, &edited, Some(&reviewed));
    shape_issue(&report, "invalid_annotation", "/annotations/0/result/value");
    assert_eq!(report["batch"]["autonomous_completed_count"], 0);
}

#[test]
fn malformed_nested_review_shapes_do_not_authorize_any_judgement_for_the_run() {
    let data = rb003::dataset();
    let (manifest, _, annotations, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    for (path, invalid) in [
        (
            "/video/observation.overhead/coverage",
            json!({"whole_run":null}),
        ),
        ("/video/observation.overhead/ranges/0", json!([0, 10])),
        (
            "/actions",
            json!(["whole_run",[{"start":0,"end_exclusive":10}]]),
        ),
        ("/locate", json!(["synthetic-grasp-v1", 0, 1])),
        ("/alignment", json!({"unknown":null})),
        (
            "/judgements/result/judgement",
            json!(["completed", [], null]),
        ),
        (
            "/judgements/result/judgement/value",
            json!({"completed":null}),
        ),
        ("/judgements/result/requires_alignment", json!([false])),
    ] {
        let mut edited = reviewed.clone();
        *edited["reviews"]["r01"].pointer_mut(path).unwrap() = invalid;
        let report = run_report(&data, &manifest, &annotations, Some(&edited));
        shape_issue(&report, "invalid_review", &format!("/reviews/r01{path}"));
        assert_eq!(report["batch"]["start_count"], 4, "{path}");
        assert_eq!(report["batch"]["autonomous_completed_count"], 0, "{path}");
        let bad = row(&report, "r01");
        assert!(bad["location"].is_object(), "{path}");
        assert!(bad["evidence_review_source"].is_null(), "{path}");
        assert_eq!(bad["result"]["value"], "unknown", "{path}");
        assert_eq!(bad["intervention"]["value"], "unknown", "{path}");
        assert_eq!(row(&report, "r02")["result"]["value"], "completed");
    }
}

#[test]
fn rejects_array_encoded_auxiliary_documents_and_preserves_explicit_raw_data() {
    let data = rb003::dataset();
    let (mut manifest, _, annotations, _) = rb003::examples();
    let reviewed = rb003::reviews(&manifest, &annotations);
    let raw = json!(["raw", {"completed":null}, [1,2]]);
    manifest["runs"][2]["upstream_label"]["raw"] = raw.clone();
    let valid = run_report(&data, &manifest, &annotations, Some(&reviewed));
    assert_eq!(row(&valid, "r03")["upstream_label"]["raw"], raw);
    assert_eq!(valid["batch"]["autonomous_completed_count"], 1);
    write_json(
        &data,
        "reviews.json",
        &json!([1, "example-batch", reviewed["reviews"]]),
    );
    let no_review = invoke(&data, true);
    shape_issue(&no_review, "invalid_document", "");
    assert_eq!(no_review["batch"]["start_count"], 4);
    assert_eq!(no_review["batch"]["autonomous_completed_count"], 0);
    write_json(
        &data,
        "datasets.json",
        &json!([1, {"synthetic-grasp-v1":"."}]),
    );
    let no_map = invoke(&data, false);
    shape_issue(&no_map, "invalid_document", "");
    assert_eq!(no_map["batch"]["start_count"], 4);
    assert!(row(&no_map, "r01")["location"].is_null());
}

#[test]
fn breakdown_tracks_effective_failures_and_only_compares_eligible_groups() {
    let data = rb003::dataset();
    let (manifest, partial, labels, _) = rb003::examples();
    let mut review = rb003::reviews(&manifest, &labels);
    let run = |doc: &Value, proof: Option<&Value>| run_report(&data, doc, &labels, proof);
    let complete = run(&manifest, Some(&review));
    let a = group(&complete, "left", "A");
    let b = group(&complete, "left", "B");
    assert_eq!(a["breakdown"]["task_completion_rate"], 0.5);
    assert_eq!(b["breakdown"]["task_completion_rate"], 0.5);
    assert_eq!(b["autonomous_completion_rate"], 0.0);
    assert_eq!(b["intervention_count"], 1);
    assert_eq!(b["breakdown"]["run_ids"], json!(["r02", "r04"]));
    assert_eq!(b["breakdown"]["failed_run_ids"], json!([]));
    assert_eq!(a["breakdown"]["failed_run_ids"], json!(["r03"]));
    assert_eq!(
        comparison(&complete, "left")["difference_b_minus_a"],
        json!({
            "schema_version":1,"task_completion_pp":0.0,"autonomous_completion_pp":-50.0
        })
    );
    let stages = |report: &Value, stage: &str| {
        group(report, "left", "A")["breakdown"]["failure_stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["stage"] == stage)
            .unwrap()
            .clone()
    };
    assert_eq!(stages(&complete, "transport")["run_ids"], json!(["r03"]));
    let unknown = run(&partial, Some(&review));
    assert!(comparison(&unknown, "left")["difference_b_minus_a"].is_null());
    assert!(group(&unknown, "left", "A")["breakdown"]["task_completion_rate"].is_null());
    assert_eq!(stages(&unknown, "transport")["count"], 1);
    let missing = run(&manifest, None);
    assert_eq!(
        group(&missing, "left", "A")["breakdown"]["task_completion_rate"],
        0.0
    );
    assert_eq!(stages(&missing, "transport")["count"], 0);
    let mut other = manifest.clone();
    other["runs"][1]["conditions"]["calibration_id"] = json!("other");
    let blocked = run(&other, Some(&review));
    assert_eq!(comparison(&blocked, "left")["reason"], "conditions_differ");
    assert!(comparison(&blocked, "left")["difference_b_minus_a"].is_null());
    assert_eq!(stages(&blocked, "transport")["count"], 1);
    review["reviews"]["r03"]["alignment"] = json!("misaligned");
    review["reviews"]["r03"]["judgements"]["failure_stage"]["requires_alignment"] = json!(true);
    let misaligned = run(&manifest, Some(&review));
    assert_eq!(stages(&misaligned, "transport")["count"], 0);
    assert_eq!(stages(&misaligned, "unknown")["run_ids"], json!(["r03"]));
}
