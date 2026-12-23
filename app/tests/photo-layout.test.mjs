import assert from 'node:assert/strict';
import {layoutPhotos,visibleRows,sortArchiveItems,localDate} from '../src/photoLayout.ts';
const items=Array.from({length:10000},(_,i)=>({id:'synthetic-'+i,name:'Photo '+i,day:new Date(Date.UTC(2026,11,23-Math.floor(i/48))).toISOString().slice(0,10),kind:i%11?'photo':'video'}));
for(const [width,density,height] of [[1080,146,700],[1800,92,900],[800,220,600]]){
 const geometry=layoutPhotos(items,width,density);
 assert.equal(geometry.rows.flatMap(r=>r.tiles??[]).length,10000);
 assert(geometry.rows.filter(r=>r.day).length===Math.ceil(10000/48));
 const stats=[];
 for(const position of [0,geometry.height/2,Math.max(0,geometry.height-height)]){
  const rs=visibleRows(geometry,position,height,Math.min(320,geometry.cell*1.5)),n=rs.flatMap(r=>r.tiles??[]).length;
  assert(n>0);assert(n<300);assert(rs.every(r=>r.top<position+height+320&&r.top+r.height>Math.max(0,position-320)));stats.push(n);
 }
 console.log(JSON.stringify({width,density,height,estimatedDOMTiles:stats,totalRows:geometry.rows.length,scrollHeight:Math.round(geometry.height)}));
}
console.log('PASS 10k items, day sections, bounded window, beginning/middle/end and 3 densities');
const shuffled=Array.from({length:10000},(_,i)=>({rel_path:'photo-'+i+'.jpg',taken_at_utc:new Date(Date.UTC(2026,11,23,12,0,(i*7919)%10000)).toISOString(),date_source:'apple_capture',tz_offset_minutes:0}));
shuffled.push({rel_path:'no-date.jpg',taken_at_utc:null,date_source:null});
const start=performance.now(),ordered=sortArchiveItems(shuffled),elapsed=performance.now()-start;
assert.equal(ordered.at(-1).rel_path,'no-date.jpg');
assert(ordered.slice(1,-1).every((item,i)=>Date.parse(ordered[i].taken_at_utc)>=Date.parse(item.taken_at_utc)));
const oldest=sortArchiveItems(shuffled,true);assert.equal(oldest.at(-1).rel_path,'no-date.jpg');assert(Date.parse(oldest[0].taken_at_utc)<Date.parse(oldest[1].taken_at_utc));
assert.equal(localDate('2026-12-23',new Date(2026,11,23,12)),'Сегодня');
assert.equal(localDate('2026-12-22',new Date(2026,11,23,12)),'Вчера');
console.log('PASS 10k scrambled records chronological newest-first incl same-day, unknown last, today/yesterday labels; sort ms='+elapsed.toFixed(1));