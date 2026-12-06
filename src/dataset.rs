// SPDX-License-Identifier: MPL-2.0
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use arrow_array::RecordBatch;
use serde::{Deserialize, Serialize};

use crate::{media, parquet_io as pq};

const DATA_TEMPLATE: &str = "data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet";
const VIDEO_TEMPLATE: &str = "videos/{video_key}/chunk-{chunk_index:03d}/file-{file_index:03d}.mp4";
const EPISODE_FIELDS: &[&str] = &[
    "episode_index",
    "length",
    "dataset_from_index",
    "dataset_to_index",
    "data/chunk_index",
    "data/file_index",
];

#[derive(Deserialize)]
struct Info {
    codebase_version: String,
    total_episodes: u64,
    total_frames: u64,
    fps: f64,
    data_path: String,
    video_path: Option<String>,
    features: BTreeMap<String, Feature>,
}

#[derive(Deserialize)]
struct Feature {
    dtype: String,
    video_info: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Range<T> {
    pub start: T,
    pub end_exclusive: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shard {
    chunk: u64,
    file: u64,
}

impl Shard {
    fn path(self, base: &str, extension: &str) -> String {
        format!(
            "{base}/chunk-{:03}/file-{:03}.{extension}",
            self.chunk, self.file
        )
    }
}

#[derive(Clone, Copy)]
struct Video {
    shard: Shard,
    nominal: Range<f64>,
    frames: Range<u64>,
}

struct Episode {
    id: u64,
    shard: Shard,
    indices: Range<u64>,
    videos: Vec<Video>,
    metadata_file: String,
    metadata_row: u64,
}

struct Camera {
    key: String,
    columns: [String; 4],
}

#[derive(Serialize)]
pub struct Location {
    schema_version: u32,
    pub(crate) dataset: PathBuf,
    dataset_version: String,
    episode_index: u64,
    fps: f64,
    episode_metadata: MetadataLocation,
    pub(crate) actions: Actions,
    pub(crate) cameras: Vec<CameraLocation>,
    limitations: [&'static str; 3],
}

#[derive(Serialize)]
struct MetadataLocation {
    file: String,
    row: u64,
}

#[derive(Serialize)]
pub(crate) struct Actions {
    pub(crate) file: String,
    pub(crate) file_rows: Range<u64>,
    dataset_indices: Range<u64>,
    timestamp_seconds: Range<f64>,
    observed_last_timestamp_seconds: f64,
    time_source: &'static str,
}

#[derive(Serialize)]
pub(crate) struct CameraLocation {
    pub(crate) key: String,
    pub(crate) file: String,
    nominal_seconds: Range<f64>,
    nominal_time_source: &'static str,
    pub(crate) verified_container_samples: Range<u64>,
    verified_container_seconds: Range<f64>,
    container_total_samples: u64,
    pub(crate) container_ticks_per_second: u64,
    pub(crate) container_ticks_per_sample: u64,
    pub(crate) container_time_source: &'static str,
}

pub fn locate(root: &Path, id: u64) -> Result<Location> {
    locate_internal(root, id, None)
}

pub(crate) fn locate_with_actions(
    root: &Path,
    id: u64,
    rows: &mut crate::replay::ActionRows,
) -> Result<Location> {
    locate_internal(root, id, Some(rows))
}

fn locate_internal(
    root: &Path,
    id: u64,
    replay: Option<&mut crate::replay::ActionRows>,
) -> Result<Location> {
    let root = root.canonicalize().context("open dataset root")?;
    let info: Info = serde_json::from_reader(File::open(file(&root, "meta/info.json")?)?)
        .context("parse meta/info.json")?;
    ensure!(
        info.codebase_version == "v3.0",
        "meta/info.json: unsupported codebase_version {:?}",
        info.codebase_version
    );
    ensure!(
        info.data_path == DATA_TEMPLATE,
        "meta/info.json: unsupported data_path {:?}",
        info.data_path
    );
    ensure!(
        info.fps.is_finite() && (1.0..=1000.0).contains(&info.fps),
        "meta/info.json: unsupported fps {}",
        info.fps
    );
    ensure!(
        id < info.total_episodes,
        "episode outside meta/info.json total_episodes {}",
        info.total_episodes
    );
    ensure!(
        info.features.contains_key("action"),
        "meta/info.json: missing action feature"
    );
    let cameras = cameras(&info)?;
    let episodes = episode_index(&root, &info, &cameras)?;
    let target = &episodes[usize::try_from(id)?];
    let actions = actions(&root, target, &episodes, info.fps, replay)?;
    let cameras = cameras
        .iter()
        .enumerate()
        .map(|(i, camera)| locate_camera(&root, target, &episodes, i, camera, info.fps))
        .collect::<Result<_>>()?;
    Ok(Location {
        schema_version: 1,
        dataset: root,
        dataset_version: info.codebase_version,
        episode_index: id,
        fps: info.fps,
        episode_metadata: MetadataLocation {
            file: target.metadata_file.clone(),
            row: target.metadata_row,
        },
        actions,
        cameras,
        limitations: [
            "MP4 verification uses container tables; video payload is not decoded.",
            "Action validation checks row identity, time and non-null action, not action values.",
            "Container time and action row correspondence do not establish physical synchronization.",
        ],
    })
}

fn cameras(info: &Info) -> Result<Vec<Camera>> {
    let mut result = Vec::new();
    let mut aliases = BTreeSet::new();
    for (key, feature) in &info.features {
        if feature.dtype != "video" {
            continue;
        }
        ensure!(
            key.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
                && !key.ends_with('.'),
            "meta/info.json: unsafe video key {key:?}"
        );
        ensure!(
            aliases.insert(key.to_ascii_lowercase()),
            "meta/info.json: camera aliases for {key}"
        );
        if let Some(fps) = feature
            .video_info
            .as_ref()
            .and_then(|map| map.get("video.fps"))
        {
            ensure!(
                fps.as_f64() == Some(info.fps),
                "meta/info.json: {key} video.fps differs from dataset fps"
            );
        }
        result.push(Camera {
            key: key.clone(),
            columns: [
                "chunk_index",
                "file_index",
                "from_timestamp",
                "to_timestamp",
            ]
            .map(|field| format!("videos/{key}/{field}")),
        });
    }
    ensure!(
        !result.is_empty(),
        "meta/info.json: no video camera features"
    );
    ensure!(
        info.video_path.as_deref() == Some(VIDEO_TEMPLATE),
        "meta/info.json: unsupported video_path {:?}",
        info.video_path
    );
    Ok(result)
}

// The root may itself be a symlink selected by the caller. Its contents must
// remain stable throughout the command. Refuse symlinks in all internal paths.
fn checked_path(root: &Path, relative: &str, directory: bool) -> Result<PathBuf> {
    let mut path = root.to_owned();
    let mut segments = relative.split('/').peekable();
    while let Some(segment) = segments.next() {
        ensure!(
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.contains(['\\', ':']),
            "unsafe dataset path {relative:?}"
        );
        path.push(segment);
        let metadata =
            fs::symlink_metadata(&path).with_context(|| format!("inspect {}", path.display()))?;
        ensure!(!metadata.is_symlink(), "unsafe symlink {}", path.display());
        let expect_directory = segments.peek().is_some() || directory;
        ensure!(
            if expect_directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            },
            "unexpected file type at {}",
            path.display()
        );
        #[cfg(unix)]
        if !expect_directory {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                metadata.nlink() == 1,
                "unsupported hard-linked file {}",
                path.display()
            );
        }
    }
    ensure!(
        path.canonicalize()?.starts_with(root),
        "dataset path escapes root: {relative}"
    );
    Ok(path)
}

pub(crate) fn file(root: &Path, relative: &str) -> Result<PathBuf> {
    checked_path(root, relative, false)
}

fn episode_files(root: &Path) -> Result<Vec<String>> {
    fn numbered(name: &str, prefix: &str, suffix: &str) -> bool {
        let Some(digits) = name
            .strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(suffix))
        else {
            return false;
        };
        digits
            .parse::<u64>()
            .is_ok_and(|number| digits == format!("{number:03}"))
    }
    let mut files = Vec::new();
    for chunk in fs::read_dir(checked_path(root, "meta/episodes", true)?)? {
        let chunk = chunk?.file_name();
        let chunk = chunk.to_str().context("non-UTF-8 name in meta/episodes")?;
        if !chunk.starts_with("chunk-") {
            continue;
        }
        ensure!(
            numbered(chunk, "chunk-", ""),
            "unsupported metadata directory {chunk}"
        );
        let base = format!("meta/episodes/{chunk}");
        let mut count = 0;
        for entry in fs::read_dir(checked_path(root, &base, true)?)? {
            let name = entry?.file_name();
            let name = name
                .to_str()
                .with_context(|| format!("non-UTF-8 name in {base}"))?;
            if !name.ends_with(".parquet") {
                continue;
            }
            ensure!(
                numbered(name, "file-", ".parquet"),
                "unsupported metadata shard {base}/{name}"
            );
            files.push(format!("{base}/{name}"));
            count += 1;
        }
        ensure!(count > 0, "missing Parquet shards in {base}");
    }
    files.sort();
    ensure!(!files.is_empty(), "no meta/episodes Parquet files");
    Ok(files)
}

fn episode_index(root: &Path, info: &Info, cameras: &[Camera]) -> Result<Vec<Episode>> {
    let columns: Vec<_> = EPISODE_FIELDS
        .iter()
        .copied()
        .chain(
            cameras
                .iter()
                .flat_map(|camera| camera.columns.iter().map(String::as_str)),
        )
        .collect();
    let mut episodes = Vec::new();
    for relative in episode_files(root)? {
        let path = file(root, &relative)?;
        let read = || -> Result<Vec<Episode>> {
            let mut rows = Vec::new();
            for batch in pq::projected(&path, &columns)? {
                let batch = batch?;
                for row in 0..batch.num_rows() {
                    let offset = rows.len() as u64;
                    let episode = parse_episode(&batch, row, &relative, offset, info.fps, cameras)
                        .with_context(|| format!("metadata row {offset}"))?;
                    rows.push(episode);
                }
            }
            Ok(rows)
        };
        episodes.extend(read().with_context(|| relative.clone())?);
    }
    episodes.sort_by_key(|episode| episode.id);
    let mut end = 0;
    for (i, episode) in episodes.iter().enumerate() {
        ensure!(
            episode.id == i as u64,
            "{} row {}: expected episode {i}, found {} (missing or duplicate episode)",
            episode.metadata_file,
            episode.metadata_row,
            episode.id
        );
        ensure!(
            episode.indices.start == end && episode.indices.end_exclusive <= info.total_frames,
            "{} row {}, episode {}: dataset index range {:?} does not start at {end} or exceeds total_frames {}",
            episode.metadata_file,
            episode.metadata_row,
            episode.id,
            episode.indices,
            info.total_frames
        );
        end = episode.indices.end_exclusive;
    }
    ensure!(
        episodes.len() as u64 == info.total_episodes && end == info.total_frames,
        "meta/episodes incomplete: found {} episodes and {end} frames, expected {} and {}",
        episodes.len(),
        info.total_episodes,
        info.total_frames
    );
    Ok(episodes)
}

fn parse_episode(
    batch: &RecordBatch,
    row: usize,
    file: &str,
    offset: u64,
    fps: f64,
    cameras: &[Camera],
) -> Result<Episode> {
    let integer = |field| pq::integer(batch, field, row);
    let id = integer("episode_index")?;
    let parse = || -> Result<Episode> {
        let length = integer("length")?;
        let start = integer("dataset_from_index")?;
        let end = integer("dataset_to_index")?;
        ensure!(
            length > 0 && end.checked_sub(start) == Some(length),
            "invalid dataset_from_index/dataset_to_index for length {length}: [{start}, {end})"
        );
        let mut videos = Vec::new();
        for camera in cameras {
            let [chunk, file, from, to] = camera.columns.each_ref().map(String::as_str);
            let (start_seconds, start_epsilon) = pq::seconds(batch, from, row)?;
            let (end_seconds, end_epsilon) = pq::seconds(batch, to, row)?;
            let first = grid_frame(start_seconds, fps, start_epsilon, from)?;
            let last = grid_frame(end_seconds, fps, end_epsilon, to)?;
            ensure!(
                last.checked_sub(first) == Some(length),
                "{} interval [{first}, {last}) does not match episode length {length}",
                camera.key
            );
            videos.push(Video {
                shard: Shard {
                    chunk: integer(chunk)?,
                    file: integer(file)?,
                },
                nominal: Range {
                    start: start_seconds,
                    end_exclusive: end_seconds,
                },
                frames: Range {
                    start: first,
                    end_exclusive: last,
                },
            });
        }
        Ok(Episode {
            id,
            indices: Range {
                start,
                end_exclusive: end,
            },
            videos,
            shard: Shard {
                chunk: integer("data/chunk_index")?,
                file: integer("data/file_index")?,
            },
            metadata_file: file.to_owned(),
            metadata_row: offset,
        })
    };
    parse().with_context(|| format!("episode {id}"))
}

// Allow rounding in stored floats while requiring an unambiguous grid position.
// Bound the tolerance in frame units so it cannot absorb a meaningful shift.
fn grid_frame(seconds: f64, fps: f64, epsilon: f64, field: &str) -> Result<u64> {
    let position = seconds * fps;
    let nearest = position.round();
    let tolerance = (2.0 * epsilon * position.abs()).max(1e-9);
    ensure!(
        nearest >= 0.0
            && nearest <= f64::from(u32::MAX)
            && tolerance < 0.125
            && (position - nearest).abs() <= tolerance,
        "{field}={seconds} is not a confirmed boundary on the {fps} fps frame grid"
    );
    Ok(nearest as u64)
}

fn actions(
    root: &Path,
    target: &Episode,
    episodes: &[Episode],
    fps: f64,
    mut replay: Option<&mut crate::replay::ActionRows>,
) -> Result<Actions> {
    let relative = target.shard.path("data", "parquet");
    let mut read = || -> Result<Actions> {
        let path = file(root, &relative)?;
        let mut shard_episodes = episodes
            .iter()
            .filter(|episode| episode.shard == target.shard);
        let mut current = shard_episodes.next();
        let mut stop = 0;
        let mut first_row = 0;
        let mut first_time = 0.0;
        let mut last_time = 0.0;
        for batch in pq::projected(
            &path,
            &[
                "episode_index",
                "index",
                "frame_index",
                "timestamp",
                "action",
            ],
        )? {
            let batch = batch?;
            for row in 0..batch.num_rows() {
                let episode =
                    current.with_context(|| format!("unexpected extra action row {stop}"))?;
                let frame = stop - first_row;
                let timestamp =
                    check_action(&batch, row, episode, frame, fps).with_context(|| {
                        format!(
                            "action row {stop}, expected episode {} local frame {frame}",
                            episode.id
                        )
                    })?;
                if episode.id == target.id {
                    if frame == 0 {
                        first_time = timestamp;
                    }
                    last_time = timestamp;
                    if let Some(replay) = replay.as_deref_mut() {
                        replay.push(
                            &batch,
                            row,
                            stop,
                            episode.indices.start + frame,
                            frame,
                            timestamp,
                        )?;
                    }
                }
                stop += 1;
                if frame + 1 == episode.indices.end_exclusive - episode.indices.start {
                    current = shard_episodes.next();
                    first_row = stop;
                }
            }
        }
        ensure!(
            current.is_none(),
            "action shard ended at row {stop}; missing rows for episode {}",
            current.map_or(target.id, |episode| episode.id)
        );
        let start: u64 = episodes
            .iter()
            .filter(|episode| episode.id < target.id && episode.shard == target.shard)
            .map(|episode| episode.indices.end_exclusive - episode.indices.start)
            .sum();
        let length = target.indices.end_exclusive - target.indices.start;
        Ok(Actions {
            file: relative.clone(),
            file_rows: Range {
                start,
                end_exclusive: start + length,
            },
            dataset_indices: target.indices,
            timestamp_seconds: Range {
                start: first_time,
                end_exclusive: length as f64 / fps,
            },
            observed_last_timestamp_seconds: last_time,
            time_source: "Parquet timestamp (local start and last row), length / meta/info.json fps (exclusive end)",
        })
    };
    read().with_context(|| relative)
}

fn check_action(
    batch: &RecordBatch,
    row: usize,
    episode: &Episode,
    frame: u64,
    fps: f64,
) -> Result<f64> {
    for (field, expected) in [
        ("episode_index", episode.id),
        ("index", episode.indices.start + frame),
        ("frame_index", frame),
    ] {
        let observed = pq::integer(batch, field, row)?;
        ensure!(
            observed == expected,
            "{field}={observed}, expected {expected}"
        );
    }
    pq::value(batch, "action", row)?;
    let (timestamp, epsilon) = pq::seconds(batch, "timestamp", row)?;
    ensure!(
        grid_frame(timestamp, fps, epsilon, "timestamp")? == frame,
        "timestamp={timestamp}, expected local frame {frame} at {fps} fps"
    );
    Ok(timestamp)
}

fn locate_camera(
    root: &Path,
    target: &Episode,
    episodes: &[Episode],
    i: usize,
    camera: &Camera,
    fps: f64,
) -> Result<CameraLocation> {
    let selected = target.videos[i];
    let relative = selected
        .shard
        .path(&format!("videos/{}", camera.key), "mp4");
    let read = || -> Result<CameraLocation> {
        let mut ranges: Vec<_> = episodes
            .iter()
            .filter_map(|episode| {
                let video = episode.videos[i];
                (video.shard == selected.shard).then_some((video.frames, episode.id))
            })
            .collect();
        ranges.sort_by_key(|(frames, _)| frames.start);
        for pair in ranges.windows(2) {
            let [(previous, before), (next, after)] = pair else {
                unreachable!()
            };
            ensure!(
                previous.end_exclusive <= next.start,
                "overlapping video ranges: episodes {before} and {after} share samples [{}, {})",
                next.start,
                previous.end_exclusive.min(next.end_exclusive)
            );
        }
        let container = media::read(&file(root, &relative)?, fps)?;
        let mut end = 0;
        for (frames, id) in ranges {
            ensure!(
                frames.end_exclusive <= container.samples,
                "episode {id} video range {frames:?} exceeds MP4 sample count {}",
                container.samples
            );
            ensure!(
                frames.start == end,
                "video gap before episode {id}: expected frame {end}, got {}",
                frames.start
            );
            end = frames.end_exclusive;
        }
        ensure!(
            end == container.samples,
            "metadata ends at sample {end}, but MP4 contains {} samples",
            container.samples
        );
        Ok(CameraLocation {
            key: camera.key.clone(),
            file: relative.clone(),
            nominal_seconds: selected.nominal,
            nominal_time_source: "meta/episodes Parquet videos/<key>/{from_timestamp,to_timestamp}",
            verified_container_samples: selected.frames,
            verified_container_seconds: Range {
                start: container.seconds_at(selected.frames.start),
                end_exclusive: container.seconds_at(selected.frames.end_exclusive),
            },
            container_total_samples: container.samples,
            container_ticks_per_second: container.timescale,
            container_ticks_per_sample: container.ticks_per_sample,
            container_time_source: "MP4 video sample table on the zero-based constant-rate timeline",
        })
    };
    read().with_context(|| format!("camera {} file {relative}", camera.key))
}
