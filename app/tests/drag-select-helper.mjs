import assert from 'node:assert/strict';
// Genuine CDP mouse movement (not .click() mocks), with re-entry and release.
// Choose two visible adjacent candidates; pointer returns over both before up.
export async function dragPair(call,ev,selector,selectedSelector){
 const rects=await ev(`(()=>{const nodes=[...document.querySelectorAll(${JSON.stringify(selector)})].filter(n=>{const r=n.getBoundingClientRect(),x=r.left+r.width/2,y=r.top+r.height/2;return document.elementFromPoint(x,y)?.closest('[data-drag-select]')===n});return nodes.slice(0,2).map(n=>{const r=n.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2,id:n.dataset.dragSelect}})})()`);
 assert.equal(rects.length,2,'two visible selectable targets');
 const [a,b]=rects;
 const gesture=async()=>{
  await call('Input.dispatchMouseEvent',{type:'mousePressed',x:a.x,y:a.y,button:'left',buttons:1,clickCount:1});
  for(const p of [b,a,b])await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:p.x,y:p.y,button:'left',buttons:1});
  await call('Input.dispatchMouseEvent',{type:'mouseReleased',x:b.x,y:b.y,button:'left',buttons:0,clickCount:1});
  await new Promise(r=>setTimeout(r,100));
  return ev(`[...document.querySelectorAll(${JSON.stringify(selectedSelector)})].map(n=>n.dataset.dragSelect)`);
 };
 const selected=await gesture();
 assert(selected.includes(a.id)&&selected.includes(b.id),'both crossed targets selected despite re-entry');
 assert.equal(selected.length,2,'only two crossed entries, no trailing click toggle');
 assert.deepEqual(await gesture(),[],'drag starting on selected item clears both, despite re-entry');
 const restored=await gesture();
 assert.deepEqual(new Set(restored),new Set([a.id,b.id]),'third drag reliably selects both again');
}
