// SPDX-License-Identifier: MPL-2.0
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createContext, runInContext } from 'node:vm';
import ts from 'typescript';

const sandbox = createContext({});
const source = readFileSync(new URL('./src/contract.ts', import.meta.url), 'utf8');
runInContext(ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
}).outputText, sandbox);
const {parse: parseReport, parseReplay, parseAnnotations} = runInContext('AuditReport', sandbox);

const range = (start, end_exclusive) => ({start, end_exclusive});
const actionRows = range(0, 2);
const samples = range(2, 4);
const file = 'videos/cam/chunk-000/file-000.mp4';
const location = {
  schema_version:1, dataset:'/fixture', dataset_version:'v3.0', episode_index:1, fps:10,
  episode_metadata:{file:'meta/episodes/chunk-000/file-000.parquet',row:1},
  actions:{file:'data/chunk-000/file-001.parquet',file_rows:actionRows,dataset_indices:samples,
    timestamp_seconds:range(0,0.2),observed_last_timestamp_seconds:0.10000000149011612,time_source:'Parquet'},
  cameras:[{key:'cam', file, nominal_seconds:range(0.2,0.4), nominal_time_source:'Parquet',
    verified_container_samples:samples,verified_container_seconds:range(0.2,0.4),container_time_source:'MP4',
    container_total_samples:4,container_ticks_per_second:1000,container_ticks_per_sample:100}],
  limitations:[],
};
const decisions = {value:'unknown', evidence:[], note:null, review_source:null};
const counts = {
  observed_start_count:1, start_count:null, completed_count:0, failed_count:0, result_unknown_count:1,
  intervention_count:0, intervention_unknown_count:1, autonomous_completed_count:0, autonomous_completion_rate:null,
};
const report = {
  kind:'audit_report',schema_version:1,batch_id:'test',
  inputs:{launch_manifest:'launch.json',annotations:'annotations.json',datasets:'datasets.json',reviews:null},
  batch:counts,groups:[],comparisons:[],issues:[],
  runs:[{run_id:'run1',input_rows:[0],started_at:null,run_state:'finished',
    conditions:{task_id:'test',start_position_id:'left',controller_version:'v1',variant:'A',setup_id:null,
      camera_setup_id:null,calibration_id:null,close_wait_ms:null},
    locate:{dataset_id:'fixture',episode_index:1,locate_schema_version:1},location,upstream_label:null,
    evidence_status:'unknown',evidence_review_source:null,cross_source_alignment:'unknown',
    annotation_revision:null,annotation_sources:[],result:decisions,intervention:decisions,failure_stage:decisions}],
};
const bundle = {
  kind:'replay_bundle',schema_version:1,location,action_time_source:'Parquet raw values',
  actions:{dimensions:2,rows:[{file_row:0,dataset_index:2,frame_index:0,timestamp_seconds:0,values:[1,-2]},
    {file_row:1,dataset_index:3,frame_index:1,timestamp_seconds:0.10000000149011612,values:[3,4]}]},
  media:[{camera_key:'cam',file,size_bytes:128,sha256:'a'.repeat(64)}],
};
const trusted = parseReport(JSON.stringify(report)).runs[0].location;

test('the read-only demo batches use the shared report reader without local paths', () => {
  const catalog = JSON.parse(readFileSync(new URL('./demos.json', import.meta.url), 'utf8'));
  const demos = catalog.map(item => parseReport(JSON.stringify(item)));
  assert.deepEqual(demos.map(item => item.batch_id), ['demo-desktop', 'demo-complete', 'demo-partial']);
  assert.deepEqual(demos.map(item => item.batch.start_count), [100, 4, null]);
  assert.deepEqual(demos.map(item => item.batch.autonomous_completion_rate), [0.79, 0.25, null]);
  assert.deepEqual(demos.map(item => item.overview.task_completion_rate), [0.85, 0.5, null]);
  assert.deepEqual(Array.from(demos[0].overview.trend, point => point.task_completion_rate), [0.75,0.85,0.8,0.95,0.9]);
  assert.equal(demos[2].overview.trend, null);
  for (const item of demos) {
    assert.equal(item.inputs.identities, null);
    for (const run of item.runs) {
      if (run.location) assert.equal(run.location.dataset, 'synthetic-grasp-v1');
    }
    assert.doesNotMatch(JSON.stringify(item), /\/Users\/|\/private\/|\/tmp\/|\/home\/|[a-z]:\\\\/i);
  }
});

test('overview v1 leaves gaps distinct from 0 and requires a versioned rate projection', () => {
  const overview = {
    schema_version:1, task_completion_rate:null,
    trend:[{first_start:1, last_start:2, task_completion_rate:0},
      {first_start:3, last_start:4, task_completion_rate:null}],
  };
  const read = extension => parseReport(JSON.stringify({...report, overview:extension})).overview;
  assert.equal(read(undefined), null);
  assert.equal(read(null), null);
  assert.equal(read({schema_version:1}).task_completion_rate, undefined);
  assert.equal(read({schema_version:1}).trend, undefined);
  assert.equal(read({...overview, task_completion_rate:0}).task_completion_rate, 0);
  assert.equal(read(overview).task_completion_rate, null);
  assert.equal(read(overview).trend[0].task_completion_rate, 0);
  assert.equal(read(overview).trend[1].task_completion_rate, null);
  assert.throws(() => read({...overview, schema_version:2}), /版本 1/);
  assert.throws(() => read({...overview, task_completion_rate:1.2}), /比例/);
  assert.throws(() => read({...overview, trend:[{...overview.trend[0], first_start:0}]}), /启动区间/);
  assert.throws(() => read({...overview, trend:[{...overview.trend[0], first_start:3}]}), /启动区间/);
  assert.throws(() => read({...overview, trend:[{...overview.trend[0], task_completion_rate:'0'}]}), /有限数值/);
});

test('audit v1 is compatible and replay preserves distinct file rows and dataset indices', () => {
  assert.equal(parseReport(JSON.stringify(report)).batch.autonomous_completion_rate,null);
  const verify = parseReplay(JSON.stringify(bundle),trusted);
  assert.equal(verify.actions.rows[0].file_row,0);
  assert.equal(verify.actions.rows[0].dataset_index,2);
  assert.equal(verify.actions.rows[1].timestamp_seconds,0.10000000149011612);
});
test('wrong episode, camera file, digest, row order and timestamp fail closed', () => {
  for (const [edit, error] of [
    [x=>x.location.episode_index=0, /定位不一致/],
    [x=>x.media[0].file='other.mp4', /文件校验信息无效/],
    [x=>x.media[0].sha256='bad', /文件校验信息无效/],
    [x=>x.actions.rows.reverse(), /时间与定位不一致/],
    [x=>x.actions.rows[0].file_row=2, /索引、时间或分量不一致/],
    [x=>x.actions.rows[1].timestamp_seconds=1, /时间与定位不一致/],
  ]) {
    const changed = structuredClone(bundle);
    edit(changed);
    assert.throws(() => parseReplay(JSON.stringify(changed),trusted), error);
  }
});

test('audit retains optional binding identities and rejects malformed digests', () => {
  const current = structuredClone(report);
  assert.equal(parseReport(JSON.stringify(current)).inputs.identities, null);
  current.inputs.identities = {launch_manifest:null, datasets:null,
    annotations:{size_bytes:10, sha256:'a'.repeat(64)}};
  assert.equal(parseReport(JSON.stringify(current)).inputs.identities.annotations.size_bytes, 10);
  current.inputs.identities.annotations.sha256 = 'bad';
  assert.throws(() => parseReport(JSON.stringify(current)), /SHA-256/);
});

test('the public annotation fixture preserves history and rejects invalid v1 shapes', () => {
  const original = JSON.parse(readFileSync(new URL('../../tests/rb003/annotations.json', import.meta.url), 'utf8'));
  assert.deepEqual(JSON.parse(JSON.stringify(parseAnnotations(JSON.stringify(original)))), original);
  for (const [edit, error] of [
    [x => x.schema_version = 2, /版本 1/],
    [x => x.annotations[0].result.value = {completed:null}, /值之一/],
    [x => x.annotations[0].result.evidence = [], /必要证据/],
    [x => x.annotations[0].result.evidence[0].path = 'different.mp4', /契约字段/],
    [x => delete x.annotations[0].annotated_at, /字符串/],
    [x => x.annotations[0].revision = 0, /正整数/],
  ]) {
    const changed = structuredClone(original);
    edit(changed);
    assert.throws(() => parseAnnotations(JSON.stringify(changed)), error);
  }
});

test('simulation keeps fixed link lengths and stops unresolved runs before the grasp', () => {
  const motion = readFileSync(new URL('./src/motion.ts', import.meta.url), 'utf8');
  const {pose, lastFrame, fps} = runInContext(ts.transpileModule(motion, {
    compilerOptions: {target:ts.ScriptTarget.ES2022, module:ts.ModuleKind.None},
  }).outputText + '\nMotion', createContext({}));
  assert.equal(lastFrame('approach'), 1.6 * fps);
  assert.equal(lastFrame('transfer'), 8 * fps);
  for (const mode of ['approach', 'transfer', 'drop']) {
    const end = lastFrame(mode);
    assert.deepEqual(pose(mode, -1), pose(mode, 0));
    assert.deepEqual(pose(mode, end + 1), pose(mode, end));
    for (let frame = 0; frame <= end; frame++) {
      const p = pose(mode, frame);
      assert.ok(Math.abs(Math.hypot(p.elbowX - 145, p.elbowY - 139) - 138) < 1e-6);
      assert.ok(Math.abs(Math.hypot(p.elbowX - p.x, p.elbowY - p.y + 25) - 160) < 1e-6);
      assert.ok(p.cubeY <= 161 + 1e-6 && p.cubeY >= 96 - 1e-6);
      if (mode === 'approach') assert.equal(p.cubeX, 250);
    }
  }
  assert.equal(pose('transfer', 160).cubeX, 414);
  assert.ok(pose('drop', 160).cubeX < 363);
  assert.equal(pose('transfer', 160).cubeY, 161);
});

test('v1 group drill links stay in scope and missing legacy projections stay absent',()=>{
  const [full,,partial]=JSON.parse(readFileSync(new URL('./demos.json',import.meta.url),'utf8'));
  const load=x=>parseReport(JSON.stringify(x));
  assert.equal(load(full).groups[0].breakdown.task_completion_rate,0.78);
  assert.equal(load(partial).groups[0].breakdown.task_completion_rate,null);
  assert.equal(load(partial).comparisons[0].difference_b_minus_a,null);
  partial.comparisons[0].difference_b_minus_a=full.comparisons[0].difference_b_minus_a;
  assert.throws(()=>load(partial),/百分点/);
  const bad=structuredClone(full);
  bad.groups[0].breakdown.run_ids[0]='R-002';
  assert.throws(()=>load(bad),/分组运行/);
  const other=structuredClone(full);
  other.groups[1].breakdown.failure_stages.find(s=>s.stage==='transport').run_ids[0]='R-003';
  assert.throws(()=>load(other),/分组运行/);
  const unknown=structuredClone(full);
  unknown.groups[0].breakdown.schema_version=2;
  assert.throws(()=>load(unknown),/版本/);
  delete full.comparisons[0].difference_b_minus_a;
  for(const g of full.groups) delete g.breakdown;
  assert.equal(load(full).groups[0].breakdown,null);
  assert.equal(load(full).comparisons[0].difference_b_minus_a,null);
});
