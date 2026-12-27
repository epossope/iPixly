// Explicit public preview packaging preflight. The old decoder-free profile
// and local-only runtime gate remain unchanged. No live Apple account access.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const args=process.argv.slice(2);
assert(args.length===0||args.length===2&&args[0]==='--resource-root','Usage: verify-public-full-package.mjs [--resource-root path]');
const res=path.resolve(args[1]??path.join(root,'app/src-tauri'));
const sha=b=>crypto.createHash('sha256').update(b).digest('hex');
function ordinary(p,isDir=false){const st=fs.lstatSync(p);assert(!st.isSymbolicLink()&&(isDir?st.isDirectory():st.isFile()),'Nonordinary resource');return st;}
function pin(p,expected,size){const st=ordinary(p);if(size!==undefined)assert.equal(st.size,size,'Resource size mismatch');assert.equal(sha(fs.readFileSync(p)),expected,'Resource hash mismatch: '+path.basename(p));}
const disclosure=process.env.IPIXLY_PUBLIC_SOURCE_DISCLOSURE;
assert(disclosure,'Matching free iCloud source disclosure ZIP is required');
pin(disclosure,'f50a80fd8a547cf3d83d0583af2087bd526d25d2fd370511615d3881678456cf',27239553);
const pkg=path.join(res,'cloud-provider-v4-session-local');ordinary(pkg,true);
assert.deepEqual(fs.readdirSync(pkg).sort(),['PUBLIC-SOURCE-OFFER.txt','package-manifest.json','public-package-manifest.json','runtime'].sort());
pin(path.join(pkg,'public-package-manifest.json'),'03b967753395badcfaa7605e3132c6ed9cc7e1f2b490ff93bcc300f812659052');
pin(path.join(pkg,'PUBLIC-SOURCE-OFFER.txt'),'6245de0a854dbdf91dde541e6e646d23a93ca3fabb566696447d79e710245087');
const local=spawnSync(process.execPath,[path.join(root,'scripts/verify-cloud-v4-local-pin.mjs'),'--package-root',pkg],{stdio:'inherit'});assert.equal(local.status,0,'Exact reviewed V4 runtime rejected');
const heif={
 'heif.dll':[1759744,'e0d7202d09b69e71ad76cb3ef3edc2a706258b1c245ec2539bd979e17ba24171'],
 'libde265.dll':[556544,'b8a6cba21235650f7f2400f35c5e49c2d8eef4942ae3b7c44656079016b1006c'],
 'libheif-1.23.7-COPYING.txt':[44366,'fa81ce652315b013359d6e8e4744335f31a50c7c192907176d3632f78a3b4596'],
 'libde265-1.1.3-COPYING.txt':[44339,'02cc1585a20677992e0ba578fa692635dc193735f2691dc81de924b51c4e8020'],
 'libheif-1.23.7.tar.gz':[2439383,'f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475'],
 'libde265-1.1.3.tar.gz':[324452,'554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905'],
 'manifest.json':[1036,'beff0acd6fa800fd2bc3ffa87017c235948c02b6a66a0971de02710fd64dfdad'],
 'build-heif-decoder.ps1':[6070,'4be18b9aec8bd81609839a70838be6ecb919e35525f5dc6da034976aa497a99c'],
 'NATIVE_HEIF_DECODER.md':[6598,'0fa31b30fbcf05bd21df3aa597be77d34ebb64c7f9190b22913b044e8c2396a7']
};
const hd=path.join(res,'native-heif');ordinary(hd,true);assert.deepEqual(fs.readdirSync(hd).sort(),Object.keys(heif).sort());
for(const [name,[size,hash]] of Object.entries(heif))pin(path.join(hd,name),hash,size);
for(const name of ['THIRD_PARTY_LICENSES.txt','HEIF_REDISTRIBUTION.txt','HEIF_LEGACY_RECIPE.txt']){
 const src=path.join(root,'app/src-tauri/public-notices',name);const target=path.join(res,'public-notices',name);ordinary(src);pin(target,sha(fs.readFileSync(src)));
}
pin(path.join(res,'public-notices/HEIF_LEGACY_RECIPE.txt'),'c7876af671c63d12b43acf16f318e42df0432d9082c591d979f412ef6babdac5',6932);
const cfg=JSON.parse(fs.readFileSync(path.join(root,'app/src-tauri/tauri.public.full.conf.json'),'utf8'));
assert.deepEqual(cfg.bundle.resources.slice().sort(),['public-notices/THIRD_PARTY_LICENSES.txt','public-notices/HEIF_REDISTRIBUTION.txt','public-notices/HEIF_LEGACY_RECIPE.txt',...Object.keys(heif).map(n=>'native-heif/'+n),'cloud-provider-v4-session-local/'].sort());
console.log('PASS public preview V4 runtime, matching free source disclosure, 9 exact HEIF resources and notices. No live login or publication.');
