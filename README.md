# Robot Failure Lens

[Live demo](https://robot.gravioncloud.com/) · [简体中文](README.zh-CN.md) · [Deployment guide (Chinese)](SERVICE.md) · [MPL-2.0](LICENSE)

Inspect LeRobot v3.0 pick-and-place experiments. Trace each launch to action rows and camera samples, review failures and compare A/B groups. Rust validates evidence and computes results. The Chinese-language TypeScript interface supports offline review and optional private storage. The tool sends no commands to a robot.

These screenshots show the default synthetic batch. Its outcomes and simulated motion are illustrative.

![Experiment overview](docs/images/overview.png)

![Failure review](docs/images/review.png)

![A/B comparison](docs/images/compare.png)

## Quick start

Try the live demo above or build the offline viewer with Node.js 20+ and npm. Run these commands from the repository root in Bash. Use an empty output directory outside the repository.

```bash
work=$(mktemp -d)
web="$work/web"
(cd web/report && npm ci --ignore-scripts && npm run check && npm test && npm run build -- "$web")
```

Open `index.html` directly. Keep it together with `sample.js`, `report.js` and `report.css`. Their filenames stay fixed and the HTML references each resource by its SHA-256 query string. No network, server, Python or Node.js is required to view these files. TypeScript is pinned in the lockfile and compiled in strict mode.

The default demo contains 100 starts, 85 completions including 79 autonomous completions, 11 failures and four unknown results. Switch batches to see a four-start example or an unknown denominator. Use `#overview`, `#datasets`, `#tasks`, `#review`, `#compare` and `#reports` to open individual views. In the static viewer, datasets and tasks show references from the selected report. History shows its provenance. Other reports must be opened manually.

Select **打开本地报告** to read an `audit_report` v1 JSON in the browser. **返回演示** restores the last demo batch. To bundle a private report, run `npm run build -- "$work/private" --sample /absolute/path/to/report.json` in `web/report`. The entire report, including any local paths, goes into `sample.js`. Check the contents before sharing. Refreshing restores the build default. Switching reports clears media and filters. Pending annotations protect the current report until discarded or replaced by its matching recalculation.

## Build the CLI

Use stable Rust with edition 2024 support, Cargo and a C compiler for bundled SQLite. These commands assume the shell variables above. The compiled CLI reads JSON, Parquet and MP4 directly, without Python, FFmpeg or a network connection.

```bash
export CARGO_TARGET_DIR="$work/target"
cargo build --release --locked
cli="$CARGO_TARGET_DIR/release/robot-failure-lens"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

### Locate an episode

```bash
"$cli" locate /absolute/path/to/dataset 1
```

Success writes JSON with `schema_version: 1`. An invalid location produces a nonzero exit, a diagnostic on stderr and no stdout. All ranges use zero-based half-open boundaries `[start, end_exclusive)`.

| Field | Meaning |
| --- | --- |
| `dataset`, `episode_index`, `episode_metadata` | Absolute CLI dataset root, episode number, metadata shard and row. Other file paths are relative to the root. |
| `actions.file_rows`, `actions.dataset_indices` | Physical Parquet rows and global index interval |
| `actions.timestamp_seconds`, `actions.observed_last_timestamp_seconds` | Local action time. The first and last observations come from Parquet. The exclusive endpoint uses the row count and fps. |
| `cameras[].nominal_seconds` | Raw metadata offsets, including floating-point rounding |
| `verified_container_samples`, `verified_container_seconds` | Sample and time ranges verified against the MP4 container using integer sample boundaries |
| `container_ticks_per_second`, `container_ticks_per_sample` | Convert sample index to seconds by multiplying by ticks per sample and dividing by ticks per second |

The supported [LeRobot v3.0](https://huggingface.co/docs/lerobot/lerobot-dataset-v3) layout uses `meta/info.json`, `meta/episodes/chunk-NNN/file-NNN.parquet`, `data/chunk-NNN/file-NNN.parquet` and `videos/<camera>/chunk-NNN/file-NNN.mp4`. Freeze the complete dataset before reading. Custom templates, internal symlinks and Unix hard links are rejected. Camera keys start with an ASCII letter or digit and may also contain dots, underscores and hyphens.

Episode IDs and global indices must cover the declared totals contiguously from zero. The reader checks all episode metadata and every row of the target action shard for matching episode, global index, frame and local timestamp. Locate requires a non-null action. Replay additionally validates vector elements. Neither command verifies physical meaning.

Use one frame per action at a fixed 1–1000 fps. Each checked MP4 must be completely covered from zero without gaps or overlaps, including adjacent episodes sharing the file. Require one enabled, constant-rate, nonfragmented video track with no composition offsets. A single timeline-preserving edit is allowed. Movie, track and applicable edit durations must cover the last sample's full display interval. Upward rounding must be less than both one movie tick and one sample duration. [mp4parse](https://docs.rs/mp4parse/0.17.0/mp4parse/) checks container timing and byte ranges. Decoding, image content and physical synchronization need separate verification.

## Batch audit

```bash
"$cli" audit launches.json annotations.json datasets.json reviews.json > report.json
```

Use UTF-8 and matching batch IDs. See the [v1 schema](schemas/rb003-input-v1.schema.json), [launch example](tests/rb003/launch-complete.json) and [annotation example](tests/rb003/annotations.json). Records are JSON objects, enums are strings and lists are arrays. Identical records are deduplicated with diagnostics. A malformed latest annotation leaves the affected judgement unknown. A reliable launch remains counted. A verified ledger establishes the denominator. Available recordings alone establish only a lower bound.

Map each `locate.dataset_id` to an operator-verified frozen directory. Paths may be absolute or relative to the mapping file.

```json
{
  "schema_version": 1,
  "datasets": {
    "synthetic-grasp-v1": "./dataset"
  }
}
```

The last argument is optional. It records independently checked coverage, alignment and field-level decisions. This example confirms the outcome of r01 using video samples [7, 10).

```json
{
  "schema_version": 1,
  "batch_id": "example-batch",
  "reviews": {
    "r01": {
      "source_ref": "review-record/r01",
      "locate": {
        "dataset_id": "synthetic-grasp-v1",
        "episode_index": 0,
        "locate_schema_version": 1
      },
      "revision": 1,
      "video": {
        "observation.overhead": {
          "coverage": "whole_run",
          "ranges": [{"start": 0, "end_exclusive": 10}]
        }
      },
      "actions": {
        "coverage": "whole_run",
        "ranges": [{"start": 0, "end_exclusive": 10}]
      },
      "alignment": "unknown",
      "judgements": {
        "result": {
          "judgement": {
            "value": "completed",
            "evidence": [{
              "source": "video_samples",
              "camera_key": "observation.overhead",
              "start": 7,
              "end_exclusive": 10
            }],
            "note": null
          },
          "requires_alignment": false
        }
      }
    }
  }
}
```

- Use physical action rows or video sample indices per camera. Coverage is `whole_run`, `partial`, `unavailable` or `unknown`. The last two require empty ranges. Whole-run coverage requires a readable source across the entire run.
- Review `result`, `intervention` and `failure_stage` separately. Revision, value, references and note must match. Use a null revision for coverage-only review. Claims requiring alignment need `requires_alignment: true` and independently verified alignment. Other alignment states are `unknown` and `misaligned`. Confirming no intervention or no failure stage requires a cited, fully reviewed source.
- Without sufficient review the corresponding value stays unknown. Rust checks file boundaries through locate, potentially rereading shared shards. The operator verifies visible content and timing. Successful report output exits zero even when evidence issues exist. Inspect `issues[].severity`, `code`, file and field. Argument or output errors exit nonzero.

### Metrics and A/B comparisons

Task completion divides all completed starts by total starts. Autonomous completion counts only completions with confirmed absence of intervention. Interruptions and missing recordings remain in the denominator. Unknown or zero denominators yield null. Zero confirmed completions with a known positive denominator yield 0%. `observed_start_count` is the observed lower bound.

Rust emits this optional `overview` extension within `audit_report` v1.

```json
{
  "schema_version": 1,
  "task_completion_rate": 0.5,
  "trend": [
    { "first_start": 1, "last_start": 4, "task_completion_rate": 0.5 }
  ]
}
```

The trend requires a known positive denominator and distinct valid start times. Rust sorts by UTC time and groups every 20 starts, including unknown outcomes and a shorter last window. The list keeps manifest order. Missing extensions in older reports stay unavailable. Missing trend points leave gaps.

A comparison uses one batch, task, starting position and controller version. Both groups need known, nonzero denominators, unambiguous membership and identical setup, cameras and calibration. Only gripper close wait may differ and it must be fixed within each group. Ambiguity affects possible groups without erasing a verified batch total. Ineligible groups show counts and reasons without a difference.

The optional `groups[].breakdown` v1 includes task completion rate, run IDs and confirmed failures by observed stage. A failure may have an unknown stage. Intervention or interruption alone does not imply failure. `comparisons[].difference_b_minus_a` gives percentage-point differences for eligible groups only. These describe observed outcomes and cannot establish causality.

Select a metric, group or stage count to review matching runs. Search by partial run ID and combine result, group and intervention filters. Changing group or result releases the stage filter. **清除筛查** clears the scope. Each page shows ten runs and initially selects its first failure if available. Filters leave batch metrics unchanged.

### Replay and annotation

In the demo, scrub the frame slider or click play and enter **失败复核**. The same run keeps its simulated frame across views. Navigation pauses playback. On narrow screens the queue follows the review tools. Simulated motion and annotation practice stay in memory, cannot be exported and do not change the report.

```bash
"$cli" replay /absolute/path/to/dataset 1 > episode-1.json
```

In a local report, choose **查看视频与动作** or follow an evidence reference. Select the matching `replay_bundle` v1, camera and original MP4. The bundle contains the location, physical rows, indices, frames, raw timestamps, actions, media sizes and SHA-256 hashes. Actions must be finite scalars or fixed-length one-dimensional vectors with safe JSON integers. Unsupported, missing and nonfinite values fail with row diagnostics.

The browser verifies file identity and presented frame time before showing the corresponding marker. Seek with the slider, step or replay frame by frame. Playback waits for confirmation and can be slower than real time. Reselecting media after an error restarts at the first frame of the segment. Adjacent segments may reuse verified media. Browser codec, frame callback and SHA-256 support are required. Hashing reads the full file into memory. Sample alignment alone does not prove physical synchronization.

1. Generate a current audit report and keep its original annotation file byte-for-byte. `inputs.identities` binds launches, annotations and dataset mapping by size and SHA-256. Older reports may need regeneration to enable editing.
2. Choose **编辑人工标注** and **打开原标注 JSON**. Identify the annotator and edit independent judgements using in-range evidence. Use unknown when evidence is insufficient.
3. Choose **导出标注 JSON** before closing the page. Changed runs append revisions, preserving older entries. Obtain independent review of each new revision.
4. Recalculate using the original launch ledger, mapping and dataset. Open the matching result on the same page to clear the pending state.

```bash
"$cli" audit launches.json downloaded-annotations.json datasets.json reviewed-revisions.json > recalculated-report.json
```

## Optional private service and history

On Linux or macOS use a dedicated nonprivileged account, a private 0700 store and a separate trusted input root. Use the default four-file build. Test with temporary credentials and synthetic data first.

```bash
node web/report/test-service.mjs "$cli" "$web"
node web/report/test-tasks.mjs "$cli" "$web"
umask 077
store="$HOME/.lens-store"
install -d -m 700 "$store"
set +x
read -r -s -p 'New admin password: ' lens_secret && printf '%s\n' "$lens_secret" | "$cli" passwd "$store"
result=$?
unset lens_secret
printf 'passwd exit %s\n' "$result"
```

Check for exit zero. Repeat the same command to rotate the password. Use 16–128 random bytes on a single UTF-8 line. There is no default password. Keep credentials out of arguments and logs. Pick one mode with a separate store per instance.

```bash
"$cli" serve local 8787 "$store" "$web" "$HOME/lens-input"
# Alternatively, behind a same-origin TLS reverse proxy
"$cli" serve server 8787 "$store" "$web" https://lens.example.org
```

Both listen only on 127.0.0.1. For local mode visit http://127.0.0.1:8787/ and import a relative directory under the configured root. Server mode accepts a folder upload from a browser supporting directory selection. Proxy the entire root including `/api/v1/`, preserving Host, Origin, Authorization, X-Lens and query strings. Disable caching and public access to data and backups. See [service operations and Nginx configuration](SERVICE.md).

Visitors see synthetic examples. An administrator signs in via **管理数据集**. One in-memory session lasts at most 30 minutes. Sign out explicitly. SQLite stores metadata, drafts and snapshots. Local media stays in place. Uploaded files are stored outside the web root. Use trusted inputs and enforce OS memory, CPU and disk limits. Each dataset allows 1–256 episodes, 512 files and 128 MiB. Each task binds one dataset and batch. A draft never starts a robot or fabricates launches.

Create a task, verify its dataset alias and A/B waits, attach a launch ledger and optional annotations and reviews, then analyze. Each successful analysis creates a separate snapshot even when repeated. In **历史快照**, filter by batch or search for a task, dataset or snapshot ID. Inspect the original report after source changes and download its JSON and original annotations. Treat them as private. Open the report offline to review or append revisions. Snapshots store no video. To use the original media independently, generate CLI audit and replay outputs with matching paths.

For **标注重算**, use the latest task result, submit the complete annotation export and optionally a new matching review file. Earlier reviews are not automatically reused. Successful recalculation atomically stores a new task revision and snapshot linked to its parent. Failed requests leave previous versions intact. The store allows 64 datasets, 64 tasks and 256 snapshots. No automatic eviction occurs. Back up the database and source files together while stopped. Only the last existing pre-history result can be migrated.

## Reproduce the demos

Integration tests generate synthetic Parquet and MP4 sample tables, annotations and reviews. To save a portable catalog to a new file, run the following command from the repository root.

```bash
rb_demo_dir="$(mktemp -d)"
RFL_DEMO_OUTPUT="$rb_demo_dir/demos.json" cargo test --locked --test audit bundled_demos_match_synthetic_audit_output
```

## License

Project source and synthetic screenshots are distributed under the [Mozilla Public License 2.0](LICENSE) (MPL-2.0). Third-party code and datasets retain their respective licenses. No original recordings are included.
