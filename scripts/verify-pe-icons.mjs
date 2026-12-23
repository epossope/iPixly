import fs from 'node:fs';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
const hash=b=>crypto.createHash('sha256').update(b).digest('hex');
const [icoPath,...executables]=process.argv.slice(2);
assert(icoPath&&executables.length,'usage: node scripts/verify-pe-icons.mjs icon.ico app.exe setup.exe');
const ico=fs.readFileSync(icoPath);assert.equal(ico.readUInt16LE(2),1);
const expected=Array.from({length:ico.readUInt16LE(4)},(_,i)=>{
  const p=6+i*16,size=ico.readUInt32LE(p+8),offset=ico.readUInt32LE(p+12);
  assert(offset+size<=ico.length);
  return {w:ico[p]||256,h:ico[p+1]||256,hash:hash(ico.subarray(offset,offset+size))};
});
assert.equal(expected[0].w,32);
for(const size of [16,24,32,48,64,256])assert(expected.some(x=>x.w===size&&x.h===size));
function resources(exe){
  const b=fs.readFileSync(exe);
  assert.equal(b.toString('ascii',0,2),'MZ');
  const pe=b.readUInt32LE(60);assert.equal(b.toString('ascii',pe,pe+4),'PE\0\0');
  const n=b.readUInt16LE(pe+6),opts=b.readUInt16LE(pe+20),op=pe+24,magic=b.readUInt16LE(op);
  assert([0x10b,0x20b].includes(magic));
  const dd=op+(magic===0x20b?112:96),base=b.readUInt32LE(dd+16),length=b.readUInt32LE(dd+20);
  assert(base&&length,'PE resource directory missing');
  const sections=Array.from({length:n},(_,i)=>{const p=op+opts+40*i;return {va:b.readUInt32LE(p+12),size:b.readUInt32LE(p+16),raw:b.readUInt32LE(p+20)}});
  function offset(rva,size=1){const s=sections.find(s=>rva>=s.va&&rva+size<=s.va+s.size);assert(s,'invalid resource RVA');const p=s.raw+rva-s.va;assert(p+size<=b.length);return p}
  const begin=offset(base);
  function list(rel){assert(rel+16<=length);const p=begin+rel,ct=b.readUInt16LE(p+12)+b.readUInt16LE(p+14);assert(ct<=20000&&rel+16+ct*8<=length);return Array.from({length:ct},(_,i)=>{const e=p+16+i*8,key=b.readUInt32LE(e),data=b.readUInt32LE(e+4);return {key:key&0x7fffffff,named:!!(key>>>31),dir:!!(data>>>31),rel:data&0x7fffffff}})}
  function values(type){
    const root=list(0).find(x=>!x.named&&x.key===type&&x.dir);if(!root)return [];
    return list(root.rel).flatMap(id=>!id.dir||id.named?[]:list(id.rel).filter(x=>!x.dir).map(x=>{
      assert(x.rel+16<=length);const e=begin+x.rel,rva=b.readUInt32LE(e),size=b.readUInt32LE(e+4),p=offset(rva,size);return {id:id.key,data:b.subarray(p,p+size)};
    }));
  }
  return {groups:values(14),images:values(3)};
}
for(const exe of executables){
  const {groups,images}=resources(exe);
  let exact=false;
  for(const {data:g} of groups){
    if(g.length<6||g.readUInt16LE(2)!==1)continue;
    const n=g.readUInt16LE(4);if(g.length<6+14*n)continue;
    const rows=Array.from({length:n},(_,i)=>{const p=6+14*i,id=g.readUInt16LE(p+12);return{w:g[p]||256,h:g[p+1]||256,hashes:images.filter(v=>v.id===id).map(v=>hash(v.data))}});
    if(expected.every(e=>rows.some(r=>r.w===e.w&&r.h===e.h&&r.hashes.includes(e.hash))))exact=true;
    console.log(exe,'group',rows.map(x=>x.w+'x'+x.h).join(','));
  }
  assert(exact,exe+' does not contain every exact branded ICO frame');
  console.log('PASS embedded branded PE icon:',exe);
}
