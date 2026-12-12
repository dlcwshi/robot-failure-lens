// SPDX-License-Identifier: MPL-2.0
mod evidence;
mod input;
mod json_shape;
mod model;
mod stats;
pub(crate) use input::unique_document;
pub(crate) use model::Id as InputId;

use std::path::Path;

use chrono::SecondsFormat;
use serde::Serialize;

use crate::dataset::Location;
use evidence::{Effective, ReviewContext};
use input::{Annotations, FileIdentity, Manifest};
use model::*;

#[derive(Serialize)]
pub struct Report<'a> {
    kind: &'static str,
    schema_version: u32,
    batch_id: Option<Id>,
    inputs: Inputs<'a>,
    batch: stats::Counts,
    overview: stats::Overview,
    runs: Vec<RunReport>,
    groups: Vec<stats::Group>,
    comparisons: Vec<stats::Comparison>,
    issues: Vec<Issue>,
}

#[derive(Serialize)]
struct Inputs<'a> {
    launch_manifest: &'a Path,
    annotations: &'a Path,
    datasets: &'a Path,
    reviews: Option<&'a Path>,
    identities: InputIdentities,
}

#[derive(Serialize)]
struct InputIdentities {
    launch_manifest: Option<FileIdentity>,
    annotations: Option<FileIdentity>,
    datasets: Option<FileIdentity>,
}

#[derive(Serialize)]
struct RunReport {
    run_id: Id,
    input_rows: Vec<usize>,
    started_at: Option<String>,
    run_state: RunState,
    conditions: Conditions,
    locate: Option<Binding>,
    location: Option<Location>,
    upstream_label: Option<Upstream>,
    evidence_status: EvidenceStatus,
    evidence_review_source: Option<String>,
    cross_source_alignment: Alignment,
    annotation_revision: Option<u64>,
    annotation_sources: Vec<AnnotationSource>,
    result: Effective<TaskResult>,
    intervention: Effective<Intervention>,
    failure_stage: Effective<Stage>,
}

pub fn run<'a>(
    launch_file: &'a Path,
    annotation_file: &'a Path,
    dataset_file: &'a Path,
    review_file: Option<&'a Path>,
) -> Report<'a> {
    let mut issues = Vec::new();
    let manifest = Manifest::load(launch_file, &mut issues);
    let (annotations, annotation_identity) =
        Annotations::load(annotation_file, &manifest, &mut issues);
    let batch = manifest.batch_id.as_ref();
    let mut diagnostics = Diagnostics {
        file: dataset_file,
        batch_id: batch,
        run_id: None,
        issues: &mut issues,
    };
    let (datasets, dataset_identity) = evidence::datasets(&mut diagnostics);
    let reviews = review_file
        .map(|file| {
            evidence::reviews(
                &mut Diagnostics {
                    file,
                    ..diagnostics
                },
                &manifest,
            )
        })
        .unwrap_or_default();
    let collisions = evidence::collisions(&datasets, &manifest);
    let runs = manifest
        .runs
        .iter()
        .map(|run| {
            let mut d = Diagnostics {
                file: launch_file,
                batch_id: batch,
                run_id: Some(&run.run_id),
                issues: &mut issues,
            };
            let location = evidence::locate(run.locate.as_ref(), &datasets, &collisions, &mut d);
            d.file = review_file.unwrap_or(launch_file);
            let context = ReviewContext::new(
                location.as_ref(),
                run.locate.as_ref(),
                reviews.get(&run.run_id),
                &mut d,
            );
            d.file = annotation_file;
            let selected = match &annotations {
                Annotations::Unreadable => None,
                Annotations::Parsed(rows) => {
                    let selected = rows.get(&run.run_id);
                    if selected.is_none() {
                        d.push("annotation_missing", None, "launch has no annotation");
                    }
                    selected
                }
            };
            let revision = selected.and_then(|value| value.revision);
            let result = context.evaluate(
                selected.and_then(|ann| ann.result.as_ref()),
                revision,
                Field::Result,
                false,
                &mut d,
            );
            let intervention = selected.and_then(|ann| ann.intervention.as_ref());
            let intervention = context.evaluate(
                intervention,
                revision,
                Field::Intervention,
                intervention.is_some_and(|value| value.value == Intervention::None),
                &mut d,
            );
            let failure_stage = selected.and_then(|ann| ann.failure_stage.as_ref());
            let failure_stage = context.evaluate(
                failure_stage,
                revision,
                Field::FailureStage,
                failure_stage.is_some_and(|value| value.value == Stage::NotApplicable),
                &mut d,
            );
            if let Some(label) = &run.upstream_label
                && label.normalized_result != TaskResult::Unknown
                && result.value != TaskResult::Unknown
                && label.normalized_result != result.value
            {
                d.push(
                    "upstream_label_disagrees",
                    Some("result"),
                    "upstream and effective annotated results differ",
                );
            }
            RunReport {
                run_id: run.run_id.clone(),
                input_rows: run.input_rows.clone(),
                started_at: run
                    .started_at
                    .map(|time| time.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
                run_state: run.run_state,
                conditions: run.conditions.clone(),
                locate: run.locate.clone(),
                evidence_status: context.status,
                evidence_review_source: context.source_ref().map(str::to_owned),
                cross_source_alignment: context.alignment(),
                location,
                upstream_label: run.upstream_label.clone(),
                annotation_revision: revision,
                annotation_sources: selected
                    .map(|value| value.sources.clone())
                    .unwrap_or_default(),
                result,
                intervention,
                failure_stage,
            }
        })
        .collect::<Vec<_>>();
    let batch_counts = stats::Counts::for_runs(&runs, manifest.complete);
    let overview = stats::overview(&batch_counts, &runs, &manifest.runs);
    let (groups, comparisons) = stats::summarize(&runs, &manifest.runs, manifest.complete);
    Report {
        kind: "audit_report",
        schema_version: 1,
        batch_id: manifest.batch_id,
        inputs: Inputs {
            launch_manifest: launch_file,
            annotations: annotation_file,
            datasets: dataset_file,
            reviews: review_file,
            identities: InputIdentities {
                launch_manifest: manifest.identity,
                annotations: annotation_identity,
                datasets: dataset_identity,
            },
        },
        batch: batch_counts,
        overview,
        runs,
        groups,
        comparisons,
        issues,
    }
}
