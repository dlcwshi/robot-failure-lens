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
