// SPDX-License-Identifier: MPL-2.0
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{RunReport, model::*};

#[derive(Default, Serialize)]
pub struct Counts {
    observed_start_count: usize,
    pub start_count: Option<usize>,
    completed_count: usize,
    failed_count: usize,
    result_unknown_count: usize,
    intervention_count: usize,
    intervention_unknown_count: usize,
    autonomous_completed_count: usize,
    autonomous_completion_rate: Option<f64>,
}

impl Counts {
    fn task_completion_rate(&self) -> Option<f64> {
        self.start_count
            .filter(|n| *n > 0)
            .map(|n| self.completed_count as f64 / n as f64)
    }

    pub fn for_runs<'a>(runs: impl IntoIterator<Item = &'a RunReport>, complete: bool) -> Self {
        let mut counts = Self::default();
        for run in runs {
            counts.observed_start_count += 1;
            match run.result.value {
                TaskResult::Completed => counts.completed_count += 1,
                TaskResult::Failed => counts.failed_count += 1,
                TaskResult::Unknown => counts.result_unknown_count += 1,
            }
            match run.intervention.value {
                Intervention::Present => counts.intervention_count += 1,
                Intervention::Unknown => counts.intervention_unknown_count += 1,
                Intervention::None if run.result.value == TaskResult::Completed => {
                    counts.autonomous_completed_count += 1
                }
                Intervention::None => {}
            }
        }
        counts.start_count = complete.then_some(counts.observed_start_count);
        counts.autonomous_completion_rate = counts
            .start_count
            .filter(|n| *n > 0)
            .map(|n| counts.autonomous_completed_count as f64 / n as f64);
        counts
    }
}

#[derive(Serialize)]
pub struct Overview {
    schema_version: u32,
    task_completion_rate: Option<f64>,
    trend: Option<Vec<TrendPoint>>,
}

#[derive(Serialize)]
struct TrendPoint {
    first_start: usize,
    last_start: usize,
    task_completion_rate: f64,
}

pub fn overview(batch: &Counts, runs: &[RunReport], launches: &[Launch]) -> Overview {
    let total = batch.start_count.filter(|n| *n > 0);
    Overview {
        schema_version: 1,
        task_completion_rate: batch.task_completion_rate(),
        trend: total.and_then(|_| completion_trend(runs, launches)),
    }
}

// The report preserves manifest order. Only the trend uses verified, distinct UTC starts.
fn completion_trend(runs: &[RunReport], launches: &[Launch]) -> Option<Vec<TrendPoint>> {
    const WINDOW: usize = 20;
    let mut ordered = BTreeMap::new();
    for (launch, run) in launches.iter().zip(runs) {
        if ordered.insert(launch.started_at?, run).is_some() {
            return None;
        }
    }
    let ordered: Vec<_> = ordered.into_values().collect();
    Some(
        ordered
            .chunks(WINDOW)
            .enumerate()
            .map(|(i, window)| {
                let counts = Counts::for_runs(window.iter().copied(), true);
                TrendPoint {
                    first_start: i * WINDOW + 1,
                    last_start: i * WINDOW + window.len(),
                    task_completion_rate: counts.completed_count as f64 / window.len() as f64,
                }
            })
            .collect(),
    )
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize)]
pub struct Scope {
    task_id: Option<Id>,
    start_position_id: Option<Id>,
    controller_version: Option<Id>,
}

impl Scope {
    fn known(&self) -> bool {
        self.task_id.is_some()
            && self.start_position_id.is_some()
            && self.controller_version.is_some()
    }
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize)]
struct GroupKey {
    #[serde(flatten)]
    scope: Scope,
    variant: Variant,
}

impl From<&Conditions> for GroupKey {
    fn from(conditions: &Conditions) -> Self {
        Self {
            scope: Scope {
                task_id: conditions.task_id.clone(),
                start_position_id: conditions.start_position_id.clone(),
                controller_version: conditions.controller_version.clone(),
            },
            variant: conditions.variant,
        }
    }
}

impl GroupKey {
    fn known(&self) -> bool {
        self.scope.known() && self.variant != Variant::Unknown
    }

    fn is_possible_for(&self, candidate: &Self) -> bool {
        candidate
            .scope
            .task_id
            .as_ref()
            .is_none_or(|id| Some(id) == self.scope.task_id.as_ref())
            && candidate
                .scope
                .start_position_id
                .as_ref()
                .is_none_or(|id| Some(id) == self.scope.start_position_id.as_ref())
            && candidate
                .scope
                .controller_version
                .as_ref()
                .is_none_or(|id| Some(id) == self.scope.controller_version.as_ref())
            && (candidate.variant == Variant::Unknown || self.variant == candidate.variant)
    }
}

#[derive(Serialize)]
struct Profile {
    conditions: Conditions,
    observed_start_count: usize,
}

#[derive(Serialize)]
pub struct Group {
    #[serde(flatten)]
    key: GroupKey,
    #[serde(flatten)]
    counts: Counts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unresolved_membership: Vec<Id>,
    profiles: Vec<Profile>,
    breakdown: Breakdown,
}

#[derive(Serialize)]
struct StageCount {
    stage: Stage,
    count: usize,
    run_ids: Vec<Id>,
}

#[derive(Serialize)]
struct Breakdown {
    schema_version: u32,
    task_completion_rate: Option<f64>,
    run_ids: Vec<Id>,
    failed_run_ids: Vec<Id>,
    failure_stages: Vec<StageCount>,
}

impl Breakdown {
    fn new(rows: &[&RunReport], counts: &Counts) -> Self {
        // Only effective failed results enter the distribution. Neither the
        // interruption flag nor a raw annotation implies a failure.
        let failures: Vec<_> = rows
            .iter()
            .copied()
            .filter(|r| r.result.value == TaskResult::Failed)
            .collect();
        let stages = [
            Stage::Approach,
            Stage::Grasp,
            Stage::Lift,
            Stage::Transport,
            Stage::Place,
            Stage::Release,
            Stage::NotApplicable,
            Stage::Unknown,
        ];
        let failure_stages = stages
            .into_iter()
            .map(|stage| {
                let run_ids: Vec<_> = failures
                    .iter()
                    .filter(|r| r.failure_stage.value == stage)
                    .map(|r| r.run_id.clone())
                    .collect();
                StageCount {
                    stage,
                    count: run_ids.len(),
                    run_ids,
                }
            })
            .collect();
        Self {
            schema_version: 1,
            task_completion_rate: counts.task_completion_rate(),
            run_ids: rows.iter().map(|r| r.run_id.clone()).collect(),
            failed_run_ids: failures.iter().map(|r| r.run_id.clone()).collect(),
            failure_stages,
        }
    }
}

#[derive(Serialize)]
struct Difference {
    schema_version: u32,
    task_completion_pp: f64,
    autonomous_completion_pp: f64,
}

#[derive(Serialize)]
pub struct Comparison {
    #[serde(flatten)]
    scope: Scope,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fields: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    close_wait_ms: Option<WaitTimes>,
    difference_b_minus_a: Option<Difference>,
}

#[derive(Serialize)]
struct WaitTimes {
    a: u64,
    b: u64,
}

pub fn summarize(
    runs: &[RunReport],
    launches: &[Launch],
    complete: bool,
) -> (Vec<Group>, Vec<Comparison>) {
    let mut members = BTreeMap::<GroupKey, Vec<&RunReport>>::new();
    let mut ambiguous = Vec::new();
    for (run, launch) in runs.iter().zip(launches) {
        let key = GroupKey::from(&run.conditions);
        members.entry(key.clone()).or_default().push(run);
        if !key.known() {
            let possibilities: Vec<_> = launch
                .possible_conditions
                .iter()
                .map(GroupKey::from)
                .collect();
            for candidate in possibilities.iter().filter(|group| group.scope.known()) {
                if candidate.variant == Variant::Unknown {
                    for variant in [Variant::A, Variant::B] {
                        members
                            .entry(GroupKey {
                                scope: candidate.scope.clone(),
                                variant,
                            })
                            .or_default();
                    }
                } else {
                    members.entry(candidate.clone()).or_default();
                }
            }
            ambiguous.push((&run.run_id, key, possibilities));
        }
    }
    let groups: Vec<_> = members
        .into_iter()
        .map(|(key, rows)| {
            let unresolved_membership: Vec<_> = ambiguous
                .iter()
                .filter_map(|(id, assigned, possibilities)| {
                    (key == *assigned
                        || possibilities
                            .iter()
                            .any(|candidate| key.is_possible_for(candidate)))
                    .then_some((*id).clone())
                })
                .collect();
            let counts = Counts::for_runs(
                rows.iter().copied(),
                complete && unresolved_membership.is_empty(),
            );
            let mut profiles = BTreeMap::<Conditions, usize>::new();
            let breakdown = Breakdown::new(&rows, &counts);
            for row in rows {
                *profiles.entry(row.conditions.clone()).or_default() += 1;
            }
            Group {
                key,
                counts,
                unresolved_membership,
                breakdown,
                profiles: profiles
                    .into_iter()
                    .map(|(conditions, observed_start_count)| Profile {
                        conditions,
                        observed_start_count,
                    })
                    .collect(),
            }
        })
        .collect();
    let scopes: BTreeSet<_> = groups.iter().map(|group| group.key.scope.clone()).collect();
    let comparisons = scopes
        .into_iter()
        .map(|scope| {
            let variant = |name| {
                groups
                    .iter()
                    .find(|group| group.key.scope == scope && group.key.variant == name)
            };
            let pick = [variant(Variant::A), variant(Variant::B)];
            let conclusion = compare(&scope, pick, complete);
            Comparison {
                scope,
                ..conclusion
            }
        })
        .collect();
    (groups, comparisons)
}

fn compare(scope: &Scope, sides: [Option<&Group>; 2], complete: bool) -> Comparison {
    let blocked = |reason, fields| Comparison {
        scope: scope.clone(),
        status: "not_comparable",
        reason: Some(reason),
        fields,
        close_wait_ms: None,
        difference_b_minus_a: None,
    };
    if !complete {
        return blocked("denominator_unknown", Vec::new());
    }
    if !scope.known()
        || sides
            .iter()
            .flatten()
            .any(|group| !group.unresolved_membership.is_empty())
    {
        return blocked("conditions_unknown", vec!["group_membership"]);
    }
    let [Some(a), Some(b)] = sides else {
        return blocked("variant_missing", vec!["variant"]);
    };
    if a.counts.start_count == Some(0) || b.counts.start_count == Some(0) {
        return blocked("zero_denominator", Vec::new());
    }
    let profiles = a.profiles.iter().chain(&b.profiles);
    let mut unknown = Vec::new();
    let mut differences = Vec::new();
    for (name, extract) in [
        (
            "setup_id",
            (|c: &Conditions| c.setup_id.as_ref()) as fn(&Conditions) -> Option<&Id>,
        ),
        ("camera_setup_id", |c: &Conditions| {
            c.camera_setup_id.as_ref()
        }),
        ("calibration_id", |c: &Conditions| c.calibration_id.as_ref()),
    ] {
        let values: BTreeSet<_> = profiles
            .clone()
            .map(|profile| extract(&profile.conditions))
            .collect();
        if values.contains(&None) {
            unknown.push(name);
        }
        if values.iter().filter(|value| value.is_some()).count() > 1 {
            differences.push(name);
        }
    }
    let waits = [a, b].map(|group| {
        group
            .profiles
            .iter()
            .map(|profile| profile.conditions.close_wait_ms)
            .collect::<BTreeSet<_>>()
    });
    if waits.iter().any(|set| set.contains(&None)) {
        unknown.push("close_wait_ms");
    }
    if waits
        .iter()
        .any(|set| set.iter().filter(|value| value.is_some()).count() > 1)
    {
        differences.push("close_wait_ms");
    }
    if !unknown.is_empty() {
        unknown.extend(differences);
        unknown.sort_unstable();
        unknown.dedup();
        return blocked("conditions_unknown", unknown);
    }
    if !differences.is_empty() {
        return blocked("conditions_differ", differences);
    }
    let [Some(wait_a), Some(wait_b)] = waits.map(|values| values.first().copied().flatten()) else {
        return blocked("conditions_unknown", vec!["close_wait_ms"]);
    };
    if wait_a == wait_b {
        return blocked("treatment_unchanged", vec!["close_wait_ms"]);
    }
    let (Some(task_a), Some(task_b), Some(auto_a), Some(auto_b)) = (
        a.breakdown.task_completion_rate,
        b.breakdown.task_completion_rate,
        a.counts.autonomous_completion_rate,
        b.counts.autonomous_completion_rate,
    ) else {
        return blocked("denominator_unknown", Vec::new());
    };
    Comparison {
        scope: scope.clone(),
        status: "comparable",
        difference_b_minus_a: Some(Difference {
            schema_version: 1,
            task_completion_pp: (task_b - task_a) * 100.0,
            autonomous_completion_pp: (auto_b - auto_a) * 100.0,
        }),
        reason: None,
        fields: Vec::new(),
        close_wait_ms: Some(WaitTimes {
            a: wait_a,
            b: wait_b,
        }),
    }
}
