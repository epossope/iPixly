import assert from 'node:assert/strict';
import {RateSampler,stateLabel,sourceLabel,statusLabel,pendingCount,queueCanCancel,queueChromeVisible,queueActionFor,queueProgress,queueMediaProgress,isManualQueueJob} from '../src/queueStatus.ts';
const paused={total:5352,discovered:0,queued:0,copying:0,verifying:0,done:161,paused:5191,error:0,source_unavailable:0,verified_bytes:16100,known_total_bytes:535200,unknown_sizes:0};
assert.equal(pendingCount(paused),5191);
assert.equal(statusLabel(paused,{total:5191,done:0,imported:0,duplicates:0,failed:0,paused:true,running:false,errors:[]},null),'На паузе');
assert.equal(stateLabel('copying'),'Копируется');assert.equal(sourceLabel('apple_usb'),'iPhone по USB');
const r=new RateSampler();assert.equal(r.update(paused,false,0),null);
let s={...paused,paused:0,queued:5191,copying:1};
assert.equal(r.update(s,true,1000),null);
for(let i=1;i<=6;i++){s={...s,done:161+i,verified_bytes:16100+100*i};const result=r.update(s,true,1000+1000*i);if(i===6){assert.equal(result.filesPerMinute,60);assert.equal(result.verifiedBytesPerSecond,100)}}
assert.equal(r.update(s,false,8000),null);
assert.equal(r.update({...s,total:5353},true,9000),null);
console.log('PASS observed rate, pause, persisted summary and Russian labels');
// Logical progress is exact only for the current queue's proven roles.
const mediaBase={...paused,total:3,done:2,known_media_files:3,known_media_objects:2,known_media_done:1};
assert.deepEqual(queueMediaProgress(mediaBase),{objects:2,done:1,files:3,unknownFiles:0,exact:true,percent:50});
assert.deepEqual(queueMediaProgress({...mediaBase,total:4}),{objects:2,done:1,files:3,unknownFiles:1,exact:false,percent:50});
assert.equal(queueMediaProgress(paused),null,'legacy file rows cannot infer objects');
assert.equal(queueMediaProgress({...mediaBase,known_media_files:4}),null,'reject impossible native counters');
assert.equal(queueMediaProgress({...mediaBase,known_media_done:3}),null);
console.log('PASS proven Live role grouping, unknown legacy and validated logical queue progress');

// A single large completion stays averaged across the last 45s, not discarded after 20s.
const smooth=new RateSampler();let burst={...paused,total:100,done:0,verified_bytes:0,paused:0,queued:100};
for(let i=0;i<=40;i++){if(i===10)burst={...burst,done:1,verified_bytes:4500000};const v=smooth.update(burst,true,i*1000);if(i===40){assert.equal(v.verifiedBytesPerSecond,112500);assert.equal(v.filesPerMinute,1.5)}}
assert.equal(smooth.update(burst,false,41000),null);
console.log('PASS 45s average keeps large-file completion stable and resets on pause');

const running={total:5191,done:0,imported:0,duplicates:0,failed:0,paused:false,running:true,errors:[]};
assert.equal(queueActionFor(paused,{...running,paused:true,running:false},true,null),'resume');
assert.equal(queueActionFor({...paused,paused:200,queued:4991},running,false,null),'pause');
assert.equal(queueActionFor({...paused,paused:0,source_unavailable:5191},{...running,running:false},false,null),'resume');
assert.equal(queueActionFor({...paused,total:161,done:161,paused:0},{...running,running:false},false,null),'none');
assert.equal(queueActionFor(paused,running,true,{active:true,total:10,prepared:5,committed:false}),'none');
assert.equal(queueActionFor(null,running,false,null),'pause');
assert.equal(queueActionFor(null,null,false,null),'none');
console.log('PASS authoritative queue action for active/mixed/paused/unavailable/completed/preparation');

// Queue progress counts verified successful records, never failed attempts
// or bytes (which can have a very different percentage).
assert.deepEqual(queueProgress({...paused,verified_bytes:500000},running),{total:5352,done:161,percent:3});
const failed={...paused,total:10,done:8,paused:0,error:1,source_unavailable:1};
assert.deepEqual(queueProgress(failed,null),{total:10,done:8,percent:80});
assert.equal(statusLabel(failed,null,null),'Нужна проверка файлов');
assert.deepEqual(queueProgress(null,{...running,total:10,done:10,failed:2}),{total:10,done:10,percent:100});
assert.deepEqual(queueProgress(null,null),{total:0,done:0,percent:0});
assert.equal(statusLabel({...paused,total:161,done:161,paused:0},null,null),'Готово');
console.log('PASS verified record counts unaffected by byte percentage, errors not counted as done');
const completed={...paused,total:161,done:161,paused:0,archived_cancelled:5191,archived_errors:1};
assert.equal(queueChromeVisible(completed,{...running,running:false},null),false);
assert.equal(queueCanCancel(completed,null),false);
assert.equal(queueChromeVisible(paused,null,null),true);
assert.equal(queueCanCancel(paused,null),true);
assert.equal(queueChromeVisible(null,null,{active:true,total:10,prepared:3,committed:false}),true);
assert.equal(queueChromeVisible(null,null,null),false);
assert.equal(stateLabel('cancelled'),'Отменено');
assert.equal(sourceLabel('icloud_native'),'iCloud');
assert(!isManualQueueJob({source:'icloud_native',transport:'icloud_native'}));
assert(!isManualQueueJob({source:'folder',transport:'icloud_local'}));
assert(!isManualQueueJob({source:'apple_usb',transport:'apple_wifi'}));
assert(isManualQueueJob({source:'apple_usb',transport:null}));
console.log('PASS titlebar hidden for completed/history-only queue, active/paused/prep visible, cancel state label');