// SPDX-License-Identifier: MPL-2.0
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    input::{self, FileIdentity, Manifest},
    json_shape::{self, ShapeError, object_shape},
    model::*,
};
use crate::dataset::{self, Location, Range};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatasetDocument {
    schema_version: u32,
    datasets: BTreeMap<Id, PathBuf>,
}
object_shape!(DatasetDocument { schema_version: u32, datasets: BTreeMap<Id, PathBuf> });

pub type Datasets = BTreeMap<Id, PathBuf>;

pub fn datasets(d: &mut Diagnostics<'_>) -> (Datasets, Option<FileIdentity>) {
    let Some((doc, identity)) = input::auxiliary_with_identity::<DatasetDocument>(d) else {
        return (Datasets::new(), None);
    };
    if doc.schema_version != 1 {
        d.push(
            "unsupported_schema_version",
            Some("/schema_version"),
            "expected dataset map version 1",
        );
        return (Datasets::new(), None);
    }
    let base = d.file.parent().unwrap_or_else(|| Path::new("."));
    let paths = doc
        .datasets
        .into_iter()
        .filter_map(|(id, path)| {
            if path.as_os_str().is_empty() {
                d.push(
                    "dataset_root_invalid",
                    Some(&format!("/datasets/{id}")),
                    "empty dataset path",
                );
                return None;
            }
            let path = base.join(path);
            match path.canonicalize() {
                Ok(root) if root.is_dir() => Some((id, root)),
                result => {
                    let error = result
                        .err()
                        .map_or_else(|| "expected directory".to_owned(), |e| e.to_string());
                    d.push(
                        "dataset_root_invalid",
                        Some(&format!("/datasets/{id}")),
                        format!("{}: {error}", path.display()),
                    );
                    None
                }
            }
        })
        .collect();
    (paths, Some(identity))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewDocument {
    schema_version: u32,
    batch_id: Id,
    // Individual rows are decoded separately so a bad review cannot affect others.
    reviews: BTreeMap<Id, serde_json::Value>,
}
object_shape!(ReviewDocument { schema_version: u32, batch_id: Id, reviews: BTreeMap<Id, serde_json::Value> });

pub fn reviews(d: &mut Diagnostics<'_>, manifest: &Manifest) -> BTreeMap<Id, Review> {
    let Some(doc) = input::auxiliary::<ReviewDocument>(d) else {
        return BTreeMap::new();
    };
    if doc.schema_version != 1 {
        d.push(
            "unsupported_schema_version",
            Some("/schema_version"),
            "expected evidence review version 1",
        );
        return BTreeMap::new();
    }
    if Some(&doc.batch_id) != d.batch_id {
        d.push(
            "review_batch_mismatch",
            Some("/batch_id"),
            "review batch does not match the launch manifest",
        );
        return BTreeMap::new();
    }
    let known: BTreeSet<_> = manifest.runs.iter().map(|launch| &launch.run_id).collect();
    doc.reviews
        .into_iter()
        .filter_map(|(id, value)| {
            let mut s = Diagnostics {
                run_id: Some(&id),
                issues: d.issues,
                ..*d
            };
            if !known.contains(&id) {
                s.push("review_orphan", None, "no matching launch");
                return None;
            }
            match json_shape::decode::<Review>(&value) {
                Ok(review)
                    if !review.source_ref.trim().is_empty()
                        && review
                            .revision
                            .is_none_or(|rev| (1..=MAX_INTEGER).contains(&rev)) =>
                {
                    Some((id, review))
                }
                otherwise => {
                    let error = otherwise.err().unwrap_or_else(|| {
                        ShapeError::expected("missing source or invalid revision")
                    });
                    s.push(
                        "invalid_review",
                        Some(&format!("/reviews/{id}{}", error.path)),
                        error.detail,
                    );
                    None
                }
            }
        })
        .collect()
}

pub fn collisions(datasets: &Datasets, manifest: &Manifest) -> BTreeSet<(PathBuf, u64)> {
    let mut owners = BTreeMap::new();
    let mut collisions = BTreeSet::new();
    for launch in &manifest.runs {
        for binding in &launch.possible_locations {
            if let Some(root) = datasets.get(&binding.dataset_id) {
                let key = (root.clone(), binding.episode_index);
                if owners
                    .insert(key.clone(), &launch.run_id)
                    .is_some_and(|owner| owner != &launch.run_id)
                {
                    collisions.insert(key);
                }
            }
        }
    }
    collisions
}

pub fn locate(
    binding: Option<&Binding>,
    datasets: &Datasets,
    collisions: &BTreeSet<(PathBuf, u64)>,
    d: &mut Diagnostics<'_>,
) -> Option<Location> {
    let Some(binding) = binding else {
        d.push(
            "evidence_missing",
            Some("locate"),
            "no available episode binding",
        );
        return None;
    };
    let Some(root) = datasets.get(&binding.dataset_id) else {
        d.push(
            "dataset_unmapped",
            Some("locate.dataset_id"),
            format!("no usable local root for {}", binding.dataset_id),
        );
        return None;
    };
    if collisions.contains(&(root.clone(), binding.episode_index)) {
        d.push(
            "episode_binding_conflict",
            Some("locate"),
            format!(
                "{} episode {} is bound to more than one launch",
                root.display(),
                binding.episode_index
            ),
        );
        return None;
    }
    match dataset::locate(root, binding.episode_index) {
        Ok(location) => Some(location),
        Err(e) => {
            d.push(
                "locate_failed",
                Some("locate"),
                format!(
                    "{} episode {}: {e:#}",
                    root.display(),
                    binding.episode_index
                ),
            );
            None
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Track {
    Camera(String),
    Actions,
}

impl From<&EvidenceRef> for Track {
    fn from(reference: &EvidenceRef) -> Self {
        match reference {
            EvidenceRef::VideoSamples { camera_key, .. } => Self::Camera(camera_key.to_string()),
            EvidenceRef::ActionFileRows { .. } => Self::Actions,
        }
    }
}

struct Source<'a> {
    file: &'a str,
    available: Span,
    time_source: &'static str,
    ticks: Option<(u64, u64)>,
}

impl From<Range<u64>> for Span {
    fn from(range: Range<u64>) -> Self {
        Self {
            start: range.start,
            end_exclusive: range.end_exclusive,
        }
    }
}

fn ranges_cover(ranges: impl IntoIterator<Item = Span>, target: Span) -> bool {
    let mut ranges: Vec<_> = ranges.into_iter().collect();
    ranges.sort_unstable();
    let mut end = target.start;
    for span in ranges {
        if span.start > end {
            break;
        }
        end = end.max(span.end_exclusive);
    }
    end >= target.end_exclusive
}

pub struct ReviewContext<'a> {
    location: Option<&'a Location>,
    sources: BTreeMap<Track, &'a SourceReview>,
    review: Option<&'a Review>,
    pub status: EvidenceStatus,
}

impl<'a> ReviewContext<'a> {
    pub fn source_ref(&self) -> Option<&str> {
        self.review.map(|review| review.source_ref.as_str())
    }

    pub fn alignment(&self) -> Alignment {
        self.review
            .map_or(Alignment::Unknown, |review| review.alignment)
    }

    pub fn new(
        location: Option<&'a Location>,
        binding: Option<&Binding>,
        review: Option<&'a Review>,
        d: &mut Diagnostics<'_>,
    ) -> Self {
        let review = review.filter(|review| {
            if Some(&review.locate) == binding {
                true
            } else {
                d.push(
                    "review_binding_mismatch",
                    Some("locate"),
                    "review refers to a different episode binding",
                );
                false
            }
        });
        let mut context = Self {
            location,
            sources: BTreeMap::new(),
            review,
            status: EvidenceStatus::Unknown,
        };
        let Some(location) = location else {
            context.status = EvidenceStatus::Unavailable;
            context.review = None;
            return context;
        };
        let Some(review) = review else {
            d.push(
                "evidence_review_missing",
                None,
                "container and row bounds located; evidence coverage not reviewed",
            );
            return context;
        };
        let candidates = review
            .video
            .iter()
            .map(|(key, source)| (Track::Camera(key.to_string()), source))
            .chain(std::iter::once((Track::Actions, &review.actions)));
        for (track, reviewed) in candidates {
            let field = match &track {
                Track::Camera(name) => format!("video/{name}"),
                Track::Actions => "actions".into(),
            };
            let Some(source) = context.source(&track) else {
                d.push(
                    "review_source_missing",
                    Some(&field),
                    "review refers to an unlocated source",
                );
                continue;
            };
            let span = source.available;
            let ranges_valid = reviewed.ranges.iter().all(|r| span.contains(*r));
            let coverage_valid = match reviewed.coverage {
                Coverage::WholeRun => ranges_cover(reviewed.ranges.iter().copied(), span),
                Coverage::Partial => !reviewed.ranges.is_empty(),
                Coverage::Unavailable | Coverage::Unknown => reviewed.ranges.is_empty(),
            };
            if ranges_valid && coverage_valid {
                context.sources.insert(track, reviewed);
            } else {
                d.push(
                    "review_coverage_invalid",
                    Some(&field),
                    "reviewed ranges do not support declared coverage within the located source",
                );
            }
        }
        let actual: Vec<_> = location
            .cameras
            .iter()
            .map(|camera| Track::Camera(camera.key.clone()))
            .chain(std::iter::once(Track::Actions))
            .map(|track| context.coverage(&track))
            .collect();
        if review.alignment == Alignment::Misaligned {
            d.push(
                "evidence_misaligned",
                Some("alignment"),
                "sources are known to be misaligned",
            );
        }
        context.status = if actual.iter().all(|c| *c == Coverage::Unavailable) {
            d.push(
                "evidence_missing",
                None,
                "all located sources were reviewed and found unavailable",
            );
            EvidenceStatus::Unavailable
        } else if actual.iter().all(|c| *c == Coverage::WholeRun)
            && review.alignment != Alignment::Misaligned
        {
            EvidenceStatus::Complete
        } else if actual.iter().any(|c| *c != Coverage::Unknown)
            || review.alignment == Alignment::Misaligned
        {
            d.push(
                "evidence_partial",
                None,
                "one or more sources lack whole-run verified coverage or alignment",
            );
            EvidenceStatus::Partial
        } else {
            EvidenceStatus::Unknown
        };
        context
    }

    fn coverage(&self, track: &Track) -> Coverage {
        self.sources
            .get(track)
            .map_or(Coverage::Unknown, |source| source.coverage)
    }

    fn source(&self, track: &Track) -> Option<Source<'_>> {
        let location = self.location?;
        match track {
            Track::Camera(key) => location
                .cameras
                .iter()
                .find(|camera| &camera.key == key)
                .map(|camera| Source {
                    file: &camera.file,
                    available: camera.verified_container_samples.into(),
                    time_source: camera.container_time_source,
                    ticks: Some((
                        camera.container_ticks_per_sample,
                        camera.container_ticks_per_second,
                    )),
                }),
            Track::Actions => Some(Source {
                file: &location.actions.file,
                available: location.actions.file_rows.into(),
                time_source: "Parquet per-row timestamp (episode-local); reference indexes physical file rows",
                ticks: None,
            }),
        }
    }

    fn clip(&self, reference: &EvidenceRef, field: Field, d: &mut Diagnostics<'_>) -> Clip {
        let track = Track::from(reference);
        let span = reference.span();
        let mut clip = Clip {
            reference: reference.clone(),
            status: ClipStatus::Unavailable,
            file: None,
            source_range: None,
            time_source: None,
            container_seconds: None,
        };
        let Some(source) = self.source(&track) else {
            d.push(
                "evidence_source_unavailable",
                Some(field.name()),
                "reference source could not be located",
            );
            return clip;
        };
        clip.file = Some(source.file.to_owned());
        clip.time_source = Some(source.time_source);
        clip.source_range = Some(source.available);
        if !source.available.contains(span) {
            d.push(
                "evidence_out_of_bounds",
                Some(field.name()),
                format!("reference {span:?} outside {:?}", source.available),
            );
            clip.status = ClipStatus::OutOfBounds;
            return clip;
        }
        if let Some((ticks, scale)) = source.ticks {
            clip.container_seconds = Some(Range {
                start: (u128::from(span.start) * u128::from(ticks)) as f64 / scale as f64,
                end_exclusive: (u128::from(span.end_exclusive) * u128::from(ticks)) as f64
                    / scale as f64,
            });
        }
        clip.status = if self
            .sources
            .get(&track)
            .is_some_and(|review| ranges_cover(review.ranges.iter().copied(), span))
        {
            ClipStatus::Reviewed
        } else {
            ClipStatus::Located
        };
        clip
    }

    pub fn evaluate<T: Copy + Default + Eq + Serialize>(
        &self,
        judgement: Option<&Judgement<T>>,
        revision: Option<u64>,
        field: Field,
        requires_whole_run: bool,
        d: &mut Diagnostics<'_>,
    ) -> Effective<T> {
        let Some(judgement) = judgement else {
            return Effective::default();
        };
        let evidence: Vec<_> = judgement
            .evidence
            .iter()
            .map(|reference| self.clip(reference, field, d))
            .collect();
        let mut effective = Effective {
            value: T::default(),
            evidence,
            note: judgement.note.clone(),
            review_source: None,
        };
        if judgement.value == T::default() {
            return effective;
        }
        if effective
            .evidence
            .iter()
            .any(|clip| clip.status != ClipStatus::Reviewed)
        {
            if effective
                .evidence
                .iter()
                .any(|clip| clip.status == ClipStatus::Located)
            {
                d.push(
                    "judgement_evidence_unreviewed",
                    Some(field.name()),
                    "one or more references lack verified readable coverage",
                );
            }
            return effective;
        }
        let Some(review) = self.review.filter(|review| review.revision == revision) else {
            d.push(
                "judgement_review_missing",
                Some(field.name()),
                "review of the selected revision is required",
            );
            return effective;
        };
        let expected = serde_json::to_value(judgement).ok();
        let Some(decision) = review
            .judgements
            .get(&field)
            .filter(|decision| expected.as_ref() == Some(&decision.judgement))
        else {
            d.push(
                "judgement_review_missing",
                Some(field.name()),
                "review must affirm the selected field value, references and note",
            );
            return effective;
        };
        if decision.requires_alignment && review.alignment != Alignment::Verified {
            d.push(
                "judgement_alignment_unverified",
                Some(field.name()),
                "this judgement requires verified cross-source alignment",
            );
            return effective;
        }
        if requires_whole_run {
            let mut by_track = BTreeMap::<Track, Vec<Span>>::new();
            for reference in &judgement.evidence {
                by_track
                    .entry(Track::from(reference))
                    .or_default()
                    .push(reference.span());
            }
            let whole = by_track.into_iter().any(|(track, ranges)| {
                self.coverage(&track) == Coverage::WholeRun
                    && self
                        .source(&track)
                        .is_some_and(|source| ranges_cover(ranges, source.available))
            });
            if !whole {
                d.push(
                    "whole_run_evidence_required",
                    Some(field.name()),
                    "this judgement requires a full reviewed source cited by the annotation",
                );
                return effective;
            }
        }
        effective.value = judgement.value;
        effective.review_source = Some(review.source_ref.clone());
        effective
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ClipStatus {
    OutOfBounds,
    Unavailable,
    Located,
    Reviewed,
}

#[derive(Serialize)]
pub struct Clip {
    reference: EvidenceRef,
    status: ClipStatus,
    file: Option<String>,
    source_range: Option<Span>,
    time_source: Option<&'static str>,
    container_seconds: Option<Range<f64>>,
}

#[derive(Default, Serialize)]
pub struct Effective<T> {
    pub value: T,
    evidence: Vec<Clip>,
    note: Option<String>,
    review_source: Option<String>,
}
