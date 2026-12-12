// SPDX-License-Identifier: MPL-2.0
use arrow_array::{ArrayRef, Float32Array, Float64Array, Int64Array};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::support::{Dataset, mp4, parquet};

pub fn examples() -> (Value, Value, Value, Value) {
    let parse = |text| serde_json::from_str(text).unwrap();
    (
        parse(include_str!("launch-complete.json")),
        parse(include_str!("launch-unknown.json")),
        parse(include_str!("annotations.json")),
        parse(include_str!("expected.json")),
    )
}

// A project-authored synthetic LeRobot v3 dataset. Parquet is generated from
// scratch; the MP4 has valid sample tables but deliberately dummy payload.
pub fn dataset() -> Dataset {
    dataset_with_episodes(3)
}

pub fn dataset_with_episodes(count: u32) -> Dataset {
    let data = Dataset::empty();
    let frames = count * 10;
    data.write(
        "meta/info.json",
        &serde_json::to_vec(&json!({
            "codebase_version": "v3.0",
            "total_episodes": count,
            "total_frames": frames,
            "fps": 10,
            "data_path": "data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet",
            "video_path": "videos/{video_key}/chunk-{chunk_index:03d}/file-{file_index:03d}.mp4",
            "features": {
                "observation.overhead": {"dtype":"video"},
                "action": {"dtype":"float32"}
            }
        }))
        .unwrap(),
    );
    let ints = |array: &[i64]| -> ArrayRef { Arc::new(Int64Array::from(array.to_vec())) };
    let times = |array: &[f64]| -> ArrayRef { Arc::new(Float64Array::from(array.to_vec())) };
    let ids: Vec<i64> = (0..i64::from(count)).collect();
    let starts: Vec<_> = ids.iter().map(|i| i * 10).collect();
    let ends: Vec<_> = starts.iter().map(|i| i + 10).collect();
    let from: Vec<_> = ids.iter().map(|&i| i as f64).collect();
    let to: Vec<_> = from.iter().map(|i| i + 1.0).collect();
    let zeros = vec![0; ids.len()];
    let metadata = [
        ("episode_index", ints(&ids)),
        ("length", ints(&vec![10; ids.len()])),
        ("dataset_from_index", ints(&starts)),
        ("dataset_to_index", ints(&ends)),
        ("data/chunk_index", ints(&zeros)),
        ("data/file_index", ints(&zeros)),
        ("videos/observation.overhead/chunk_index", ints(&zeros)),
        ("videos/observation.overhead/file_index", ints(&zeros)),
        ("videos/observation.overhead/from_timestamp", times(&from)),
        ("videos/observation.overhead/to_timestamp", times(&to)),
    ];
    parquet(
        &data.prepare("meta/episodes/chunk-000/file-000.parquet"),
        metadata
            .into_iter()
            .map(|(name, values)| (name.to_owned(), values))
            .collect(),
    );
    let index: Vec<_> = (0..i64::from(frames)).collect();
    let local: Vec<_> = index.iter().map(|index| index % 10).collect();
    let episodes: Vec<_> = index.iter().map(|index| index / 10).collect();
    let rows = [
        ("index", ints(&index)),
        ("frame_index", ints(&local)),
        ("episode_index", ints(&episodes)),
        (
            "timestamp",
            Arc::new(Float32Array::from_iter_values(
                local.iter().map(|&value| value as f32 / 10.0),
            )) as ArrayRef,
        ),
        (
            "action",
            Arc::new(Float32Array::from(vec![0.0; frames as usize])) as ArrayRef,
        ),
    ];
    parquet(
        &data.prepare("data/chunk-000/file-000.parquet"),
        rows.into_iter()
            .map(|(name, values)| (name.to_owned(), values))
            .collect(),
    );
    data.write(
        "videos/observation.overhead/chunk-000/file-000.mp4",
        &mp4(frames, 0),
    );
    data
}

pub fn reviews(manifest: &Value, annotations: &Value) -> Value {
    let mut doc = json!({"schema_version":1, "batch_id":"example-batch", "reviews":{}});
    for (i, annotation) in annotations["annotations"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let run_id = annotation["run_id"].as_str().unwrap();
        let interval =
            json!({"coverage":"whole_run", "ranges":[{"start":i*10, "end_exclusive":(i+1)*10}]});
        let mut row = json!({
            "source_ref":"synthetic review for test only",
            "locate":manifest["runs"][i]["locate"],
            "revision":1,
            "video":{"observation.overhead": interval},
            "actions":interval,
            "alignment":"unknown",
            "judgements":{}
        });
        for field in ["result", "intervention", "failure_stage"] {
            if annotation[field]["value"] != "unknown" {
                row["judgements"][field] =
                    json!({"judgement":annotation[field], "requires_alignment":false});
            }
        }
        doc["reviews"][run_id] = row;
    }
    doc
}
