// Packaging precondition: never ship a V4 resource whose native activation pin
// differs from the reviewed builder pin. This is a static, offline preflight;
// it does not authorize an account, run Python, or replace native validation.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const digest=bytes=>crypto.createHash('sha256').update(bytes).digest('hex');
const validHash=s=>typeof s==='string'&&/^[0-9a-f]{64}$/.test(s);
const builder=fs.readFileSync(path.join(root,'scripts/build-cloud-provider-v4-package.py'),'utf8');
const bm=builder.match(/^ACTIVE=(\{[^\r\n]+\})$/m);assert(bm,'Missing reviewed builder ACTIVE pin');
const expected=JSON.parse(bm[1]);
const rust=fs.readFileSync(path.join(root,'core/src/cloud_worker_factory.rs'),'utf8');
const pins=[...rust.matchAll(/const\s+ACTIVE_PROVIDER_V4_PIN\s*:\s*Option<Pin>\s*=\s*Some\(Pin\s*\{\s*proof:\s*PackageProof\s*\{\s*files:\s*(\d+),\s*directories:\s*(\d+),\s*bytes:\s*(\d+)\s*,?\s*\},\s*tree:\s*"([0-9a-f]{64})",\s*dirs:\s*"([0-9a-f]{64})"\s*,?\s*\}\);/g)];
assert.equal(pins.length,1,'Exactly one reviewed native active V4 pin required');
const [,n,d,b,tree,dirs]=pins[0];
assert.deepEqual({files:+n,directories:+d,bytes:+b,tree,dirs},expected,'Native V4 pin differs from reviewed builder pin; refusing to package');
assert(validHash(expected.tree)&&validHash(expected.dirs));
const args=process.argv.slice(2);assert(args.length===0||args.length===2&&args[0]==='--package-root','Usage: verify-cloud-v4-local-pin.mjs [--package-root path]');
const packageRoot=path.resolve(args[1]??path.join(root,'app/src-tauri/cloud-provider-v4-session-local'));
const rt=path.join(packageRoot,'runtime');
function ordinary(p,isDir){const s=fs.lstatSync(p);assert(!s.isSymbolicLink()&&(isDir?s.isDirectory():s.isFile()),'Invalid provider entry');return s;}
ordinary(packageRoot,true);ordinary(rt,true);ordinary(path.join(packageRoot,'package-manifest.json'),false);
const rawManifest=fs.readFileSync(path.join(packageRoot,'package-manifest.json'));
assert.equal(digest(rawManifest),'1f42c93383e99d947a147f6eec23760af546b2d8d49e0afe10a9497b025b9e43','Unreviewed V4 package manifest');
const manifest=JSON.parse(rawManifest.toString('utf8'));
const sourceRoot=path.join(root,'tools/icloud-direct-lab');
const sourceManifest=fs.readFileSync(path.join(sourceRoot,'audit/native-provider-v4-manifest.json'));
assert.equal(digest(sourceManifest),manifest.v4_source_manifest_sha256,'Worker manifest changed since review');
assert.equal(builder.match(/^V4_MANIFEST="([0-9a-f]{64})"$/m)?.[1],digest(sourceManifest),'Builder source pin mismatch');
for(const [name,sha] of Object.entries(JSON.parse(sourceManifest.toString('utf8')).children)){
 assert(/^[a-z0-9_]+\.py$/.test(name)&&validHash(sha));
 const file=path.join(sourceRoot,name);
 ordinary(file,false);
 assert.equal(digest(fs.readFileSync(file)),sha,'V4 source changed without rebuilding '+name);
}
assert.equal(manifest.profile,'local-v4-session-owner-bounded');assert.equal(manifest.public_distribution,false);assert.equal(manifest.offline_import,true);
for(const k of ['files','directories','bytes','tree','dirs'])assert.equal(manifest.proof[k],expected[k],'Manifest proof mismatch: '+k);
let files=[],directories=[];
const max=64*1024*1024;
function walk(dir,prefix=''){
 for(const name of fs.readdirSync(dir)){
  const rel=prefix?prefix+'/'+name:name;assert(/^[\x20-\x7e]+$/.test(rel)&&Buffer.byteLength(rel)<=65535,'Unexpected provider path');
  const p=path.join(dir,name),s=fs.lstatSync(p);assert(!s.isSymbolicLink(),'Unexpected provider link');
  if(s.isDirectory()){directories.push(rel);assert(directories.length<=expected.directories,'Extra directory');walk(p,rel)}
  else {assert(s.isFile()&&s.size<=max,'Unexpected provider file');files.push([rel,p,s.size]);assert(files.length<=expected.files,'Extra file')}
 }
}
walk(rt);const cmp=(a,b)=>Buffer.compare(Buffer.from(a,'ascii'),Buffer.from(b,'ascii'));
files.sort((a,b)=>cmp(a[0],b[0]));directories.sort(cmp);
const h=crypto.createHash('sha256'),dh=crypto.createHash('sha256');let total=0;
function nameBytes(rel){const bytes=Buffer.from(rel,'ascii'),len=Buffer.alloc(2);len.writeUInt16LE(bytes.length);return Buffer.concat([len,bytes]);}
assert.equal(Object.keys(manifest.files).length,expected.files);assert.deepEqual([...manifest.directories].sort(cmp),directories);
for(const [rel,p,size] of files){total+=size;assert(total<=max,'Provider size budget exceeded');const bytes=fs.readFileSync(p);assert.equal(bytes.length,size);const sha=digest(bytes);assert.deepEqual(manifest.files[rel],{bytes:size,sha256:sha},'Manifest file mismatch: '+rel);const n=Buffer.alloc(8);n.writeBigUInt64LE(BigInt(size));h.update(nameBytes(rel)).update(n).update(Buffer.from(sha,'hex'));}
for(const rel of directories)dh.update(nameBytes(rel));
assert.deepEqual({files:files.length,directories:directories.length,bytes:total,tree:h.digest('hex'),dirs:dh.digest('hex')},expected,'Actual runtime differs from native activation pin');
console.log(`PASS V4 native pin + builder + exact runtime (${files.length} files, ${total} bytes). No account access.`);