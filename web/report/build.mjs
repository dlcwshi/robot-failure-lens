// SPDX-License-Identifier: MPL-2.0
import { createHash } from "node:crypto";
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const [destination, option, samplePath, ...extra] = process.argv.slice(2);
if (!destination || extra.length || (option !== undefined && (option !== '--sample' || !samplePath))) {
  console.error('Usage: npm run build -- OUT_DIR [--sample AUDIT_REPORT_JSON]');
  process.exit(1);
}

const repo = realpathSync(join(here, '../..'));
const out = resolve(destination);
function insideRepo(directory) {
  const rel = relative(repo, directory);
  return rel === '' || (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep));
}
if (insideRepo(out)) throw new Error('Choose an output directory outside the repository.');
mkdirSync(out, { recursive: true });
if (insideRepo(realpathSync(out))) throw new Error('The output directory resolves inside the repository.');
if (readdirSync(out).length) throw new Error('Choose an empty output directory.');

const sample = samplePath ? new TextDecoder('utf-8', { fatal: true }).decode(readFileSync(resolve(samplePath))) : null;
execFileSync(process.execPath, [
  join(here, 'node_modules/typescript/bin/tsc'), '--project', join(here, 'tsconfig.json'),
  '--outFile', join(out, 'report.js'),
], { stdio: 'inherit' });
copyFileSync(join(here,'report.css'), join(out,'report.css'));
// Keep the operator-supplied report separate from the read-only synthetic catalog.
const demos = JSON.parse(readFileSync(join(here, 'demos.json'), 'utf8')).map(report => JSON.stringify(report));
function literal(value) {
  return JSON.stringify(value).replace(/</g, '\\u003c').replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
}
writeFileSync(join(out, 'sample.js'), [
  '"use strict";',
  `const bundledAuditReport = ${literal(sample)};`,
  `const demoAuditReports = ${literal(demos)};`,
  '',
].join('\n'));
// Keep the four-file layout and invalidate each resource by its final bytes.
let html=readFileSync(join(here,'index.html'),'utf8');
for (const name of ['report.css','sample.js','report.js']) {
  const digest=createHash('sha256').update(readFileSync(join(out,name))).digest('hex');
  const marker='"'+name+'"';
  if(!html.includes(marker)) throw new Error('Missing resource '+name);
  html=html.replace(marker,'"'+name+'?v='+digest+'"');
}
writeFileSync(join(out,'index.html'),html);
console.log(join(out, 'index.html'));
