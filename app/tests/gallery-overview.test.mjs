import assert from 'node:assert/strict';
import {layoutPhotos,visibleRows,photoGrouping,photoGroupLabel,overviewCell} from '../src/photoLayout.ts';
const media=Array.from({length:10000},(_,i)=>({id:`photo-${i}`,name:`Photo ${i}`,day:new Date(Date.UTC(2026,11,25-Math.floor(i/9))).toISOString().slice(0,10),kind:'photo'}));
media.push({id:'undated',name:'Undated',day:'',kind:'photo'});
for(const [density,group] of [[152,'day'],[92,'month'],[44,'year'],[32,'year']]){
 assert.equal(photoGrouping(density),group);
 for(const [width,height] of [[800,600],[1360,880],[3840,2160],[1500,3000]]){
  const layout=layoutPhotos(media,width,group==='day'?density:overviewCell(width,height,density),group);
  assert.deepEqual(layout.rows.flatMap(r=>r.tiles??[]).map(t=>t.id),media.map(t=>t.id));
  const groups=layout.rows.filter(r=>r.tiles===undefined);
  assert.equal(groups.at(-1).day,'');
  assert.equal(groups.reduce((s,r)=>s+r.count,0),media.length);
  assert.equal(groups.length,new Set(media.map(t=>t.day.slice(0,group==='year'?4:group==='month'?7:10))).size);
  if(group!=='day')for(const top of [0,layout.height/2,Math.max(0,layout.height-height)]){
   const visible=visibleRows(layout,top,height,0).flatMap(r=>r.tiles??[]);
   assert(visible.length<=1024,`${width}x${height}: ${visible.length} visible tiles`);
  }
 }
}
assert(layoutPhotos(media,800,overviewCell(800,600,32),'year').columns>layoutPhotos(media,800,overviewCell(800,600,44),'year').columns);
assert(layoutPhotos(media,1360,overviewCell(1360,880,32),'year').columns>layoutPhotos(media,1360,overviewCell(1360,880,44),'year').columns);
assert.equal(photoGroupLabel('2025','year'),'2025');
assert.match(photoGroupLabel('2025-12','month'),/Декабрь 2025/);
assert.equal(photoGroupLabel('','year'),'Дата неизвестна');
console.log('PASS 10001 media, no drops or reordering, unknown dates, day/month/year, 4 viewport sizes, bounded overview');
