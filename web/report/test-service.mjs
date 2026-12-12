// SPDX-License-Identifier: MPL-2.0
// node test-service.mjs CLI DEFAULT_WEB_DIR
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, symlinkSync, rmSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

export async function fixture(mode, run) {
  const [, , cli, web] = process.argv;
  const root = mkdtempSync(join(tmpdir(), 'lens-'));
  const source = join(root, 'input');
  const store = join(root, 'private');
  mkdirSync(source);
  const socket = createServer().listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const port = String(socket.address().port);
  socket.close();
  await once(socket, 'close');
  const url = 'http://127.0.0.1:' + port;
  const origin = mode === 'local' ? url : url.replace('http:', 'https:');
  let child;
  function rotate() {
    const input = randomBytes(32).toString('hex');
    execFileSync(cli, ['passwd', store], { input });
    return input;
  }
  async function stop() {
    if (child && child.exitCode === null && !child.signalCode) {
      const done = once(child, 'exit');
      child.kill();
      await done;
    }
  }
  async function restart(serverOrigin = origin) {
    await stop();
    child = spawn(cli, ['serve', mode, port, store, web, mode === 'local' ? source : serverOrigin],
      { stdio: ['ignore','ignore','inherit'] });
    for (let i = 0; i < 100; i++) {
      if (child.exitCode !== null) throw Error('service unavailable');
      const response = await fetch(url,{headers:{Connection:'close'}}).catch(() => null);
      if (response?.ok && (await response.text()).includes('lens-api')) return;
      await delay(50);
    }
    throw Error('startup timeout');
  }
  try {
    const password = rotate();
    await restart();
    await run({ url, origin, source, store, password, rotate, restart });
  } finally {
    await stop();
    rmSync(root, { recursive: true, force: true });
  }
}

async function check({ url, origin, source, store, password, rotate, restart }) {
  const index=await fetch(url);
  assert.equal(index.headers.get('cache-control'),'no-store');
  const html=await index.text();
  for(const file of ['report.css','report.js','sample.js']){
    const prefix=file+'?v=';
    const digest=html.split(prefix)[1]?.split('"')[0];
    assert.match(digest??'',/^[0-9a-f]{64}$/);
    const asset=await fetch(url+'/'+prefix+digest);
    assert.equal(asset.headers.get('cache-control'),'no-store');
    assert.equal(createHash('sha256').update(new Uint8Array(await asset.arrayBuffer())).digest('hex'),digest);
  }
  let token;
  const local = url === origin;
  async function api(path, status, data, from = origin) {
    const headers = { Connection: 'close', Origin: from, 'X-Lens':'1' };
    if (token) headers.Authorization = 'Bearer ' + token;
    if (data && !(data instanceof FormData)) headers['Content-Type'] = 'application/json';
    const response = await fetch(url + '/api/v1/' + path, {
      method: data ? 'POST' : 'GET', headers,
      body: data instanceof FormData ? data : JSON.stringify(data),
    });
    assert.equal(response.status, status, path + ' returned ' + response.status);
    if (status === 200) return response.json();
  }
  const login = async () => { token = (await api('login', 200, { password })).token; };
  const name = local ? 'nested/run' : 'run';
  const info = JSON.stringify({codebase_version:'v3.0',total_episodes:1});
  function form(...files) {
    const data = new FormData();
    data.set('name', name);
    for (const file of files) data.append(file, new Blob([info]), 'unused.json');
    return data;
  }
  await api('datasets', 401);
  await api('upload', 401, form('meta/info.json'));
  await api('datasets', 401, {name});
  await api('login', 403, {password}, 'https://other.invalid');
  await api('login', 401, {password:'wrong'});
  await api('login', 422, {password:12345});
  await api('login', 413, {password:'x'.repeat(1100)});
  await login();
  let record;
  if (local) {
    await api('upload', 403, form('meta/info.json'));
    mkdirSync(join(source, name, 'meta'), { recursive:true });
    writeFileSync(join(source, name, 'meta/info.json'), info);
    symlinkSync(store, join(source,'alias'));
    for (const path of ['../private','alias','/tmp']) await api('datasets',400,{name:path});
    record = await api('datasets',200,{name});
  } else {
    await api('datasets',403,{name});
    for (const files of [['meta/../bad.json'], ['meta/info.json','meta/info.json'], ['data/chunk/file.parquet']]) {
      await api('upload',400,form(...files));
    }
    const large = form();
    large.append('meta/info.json', new Blob([new Uint8Array(1048577)]), 'info.json');
    await api('upload',413,large);
    assert.deepEqual(await api('datasets',200), []);
    assert.ok(readdirSync(store).every(f => f.startsWith('catalog.sqlite')));
    const files = ['meta/info.json','data/chunk-000/file-000.parquet'];
    record = await api('upload',200,form(...files));
    await api('upload',409,form(...files));
  }
  assert.equal(record.report.issues[0].episode,0);
  const path = 'datasets/' + record.id;
  assert.equal((await fetch(url + '/' + record.id + '/meta/info.json')).status,404);
  await api('logout',204,{});
  await api(path,401);
  await login();
  await restart();
  await api(path,401);
  await login();
  assert.deepEqual(await api('datasets',200), [{id:record.id,name}]);
  assert.deepEqual((await api(path,200)).changes,[]);
  const file = join(local ? source : store, local ? name : record.id, 'meta/info.json');
  writeFileSync(file,'modified');
  assert.match((await api(path,200)).changes[0],/内容改变/);
  rmSync(file);
  assert.match((await api(path,200)).changes[0],/文件缺失/);
  rotate();
  await api(path,401);
  await api('login',401,{password});
  console.log(local ? 'local OK' : 'server OK');
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  for (const mode of ['local','server']) await fixture(mode, check);
}
