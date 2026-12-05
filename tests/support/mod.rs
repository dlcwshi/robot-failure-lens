// SPDX-License-Identifier: MPL-2.0
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use arrow_array::{ArrayRef, Float32Array, Float64Array, Int64Array, RecordBatch};
use parquet::arrow::ArrowWriter;
use serde_json::json;

pub const FRONT: &str = "videos/cam.front/chunk-000/file-000.mp4";
pub const SIDE: &str = "videos/cam.side/chunk-000/file-001.mp4";

pub struct Dataset(pub PathBuf);

impl Dataset {
    pub fn new() -> Self {
        let dataset = Self::empty();
        dataset.info("cam.front");
        dataset.episode(0, (0.0, 0.2), None);
        dataset.episode(1, (0.2, 0.2 + 0.1), None);
        dataset.actions([Some(2)], [0.0]);
        dataset.write(FRONT, &mp4(3, 0));
        dataset.write("videos/cam.side/chunk-000/file-000.mp4", &mp4(2, 0));
        dataset.write(SIDE, &mp4(1, 0));
        dataset
    }

    pub fn empty() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "rb002-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.prepare(name), bytes).unwrap();
    }

    pub fn prepare(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    pub fn info(&self, front_key: &str) {
        self.write("meta/info.json", &serde_json::to_vec(&json!({
            "codebase_version": "v3.0",
            "total_episodes": 2, "total_frames": 3, "fps": 10,
            "data_path": "data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet",
            "video_path": "videos/{video_key}/chunk-{chunk_index:03d}/file-{file_index:03d}.mp4",
            "features": {
                (front_key): {"dtype":"video", "video_info":{"video.fps": 10}},
                "cam.side": {"dtype":"video"},
                "action": {"dtype":"float32"}
            }
        })).unwrap());
    }

    pub fn episode(&self, id: i64, front: (f64, f64), missing: Option<&str>) {
        let len = 2 - id;
        let mut columns: Vec<(String, ArrayRef)> = [
            ("episode_index", id),
            ("length", len),
            ("dataset_from_index", 2 * id),
            ("dataset_to_index", 2 * id + len),
            ("data/chunk_index", 0),
            ("data/file_index", id),
        ]
        .into_iter()
        .map(|(key, v)| (key.to_owned(), int(v)))
        .collect();
        for (cam, file, (from, to)) in [
            ("cam.front", 0, front),
            ("cam.side", id, (0.0, len as f64 / 10.0)),
        ] {
            columns.extend([
                (format!("videos/{cam}/chunk_index"), int(0)),
                (format!("videos/{cam}/file_index"), int(file)),
                (
                    format!("videos/{cam}/from_timestamp"),
                    Arc::new(Float64Array::from(vec![from])) as ArrayRef,
                ),
                (
                    format!("videos/{cam}/to_timestamp"),
                    Arc::new(Float64Array::from(vec![to])) as ArrayRef,
                ),
            ]);
        }
        columns.retain(|(name, _)| Some(name.as_str()) != missing);
        parquet(
            &self.prepare(&format!("meta/episodes/chunk-{id:03}/file-000.parquet")),
            columns,
        );
    }

    pub fn actions<const N: usize>(&self, indices: [Option<i64>; N], times: [f32; N]) {
        for (shard, columns) in [
            (0, action_columns(vec![Some(0), Some(1)], vec![0.0, 0.1], 0)),
            (1, action_columns(indices.to_vec(), times.to_vec(), 1)),
        ] {
            parquet(
                &self.prepare(&format!("data/chunk-000/file-{shard:03}.parquet")),
                columns,
            );
        }
    }
}

impl Drop for Dataset {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn int(value: i64) -> ArrayRef {
    Arc::new(Int64Array::from(vec![value]))
}

fn action_columns(indices: Vec<Option<i64>>, times: Vec<f32>, id: i64) -> Vec<(String, ArrayRef)> {
    let length = indices.len();
    let columns: [(&str, ArrayRef); 5] = [
        ("index", Arc::new(Int64Array::from(indices))),
        (
            "episode_index",
            Arc::new(Int64Array::from(vec![id; length])),
        ),
        (
            "frame_index",
            Arc::new(Int64Array::from_iter_values(0..length as i64)),
        ),
        ("timestamp", Arc::new(Float32Array::from(times))),
        ("action", Arc::new(Float32Array::from(vec![1.0; length]))),
    ];
    columns
        .into_iter()
        .map(|(key, array)| (key.to_owned(), array))
        .collect()
}

pub fn parquet(path: &Path, columns: Vec<(String, ArrayRef)>) {
    let batch = RecordBatch::try_from_iter(columns).unwrap();
    let mut writer =
        ArrowWriter::try_new(File::create(path).unwrap(), batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

fn atom(name: &[u8; 4], fields: &[&[u8]]) -> Vec<u8> {
    let size = 8 + fields.iter().map(|part| part.len()).sum::<usize>();
    let mut bytes = (size as u32).to_be_bytes().to_vec();
    bytes.extend(name);
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

// A minimal MP4 for container tests. Each indexed sample has one dummy byte.
// Actual decoding is covered by the separately frozen RB-001 sample.
pub fn mp4(count: u32, offset_bias: u32) -> Vec<u8> {
    mp4_with_timing(
        count,
        offset_bias,
        MovieTiming {
            timescale: 10,
            movie_ticks: count,
            track_ticks: count,
            edit_ticks: None,
        },
    )
}

pub struct MovieTiming {
    pub timescale: u32,
    pub movie_ticks: u32,
    pub track_ticks: u32,
    pub edit_ticks: Option<u32>,
}

pub fn mp4_with_timing(count: u32, offset_bias: u32, timing: MovieTiming) -> Vec<u8> {
    let mdat = atom(b"mdat", &[&vec![1; count as usize]]);
    let sample = atom(b"av01", &[&[0; 78], &atom(b"av1C", &[&[0x81, 0, 0, 0]])]);
    let stsd = atom(b"stsd", &[&words(&[0, 1]), &sample]);
    let stts = atom(b"stts", &[&words(&[0, 1, count, 1])]);
    let stsc = atom(b"stsc", &[&words(&[0, 1, 1, count, 1])]);
    let stco = atom(b"stco", &[&words(&[0, 1, 8 + offset_bias])]);
    let stsz = atom(
        b"stsz",
        &[&words(&[0, 0, count]), &words(&vec![1; count as usize])],
    );
    let stbl = atom(b"stbl", &[&stsd, &stts, &stsc, &stco, &stsz]);
    let hdlr = atom(b"hdlr", &[&[0; 8], b"vide", &[0; 13]]);
    let mdhd = atom(b"mdhd", &[&words(&[0, 0, 0, 10, count, 0])]);
    let mdia = atom(b"mdia", &[&mdhd, &hdlr, &atom(b"minf", &[&stbl])]);
    let tkhd = atom(
        b"tkhd",
        &[&words(&[3, 0, 0, 1, 0, timing.track_ticks]), &[0; 60]],
    );
    let edts = timing.edit_ticks.map(|ticks| {
        atom(
            b"edts",
            &[&atom(b"elst", &[&words(&[0, 1, ticks, 0, 0x10000])])],
        )
    });
    let trak = atom(
        b"trak",
        &[&tkhd, &mdia, edts.as_deref().unwrap_or_default()],
    );
    let mvhd = atom(
        b"mvhd",
        &[
            &words(&[0, 0, 0, timing.timescale, timing.movie_ticks]),
            &[0; 80],
        ],
    );
    [mdat, atom(b"moov", &[&mvhd, &trak])].concat()
}
