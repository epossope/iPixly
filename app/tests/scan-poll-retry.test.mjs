import assert from 'node:assert/strict';
import {scanPollRetryDelay} from '../src/scanPollRetry.ts';
assert.equal(scanPollRetryDelay(100,100,'temporary IPC'),750);
assert.equal(scanPollRetryDelay(100,30050,'temporary IPC'),50);
assert.equal(scanPollRetryDelay(100,30100,'temporary IPC'),null);
assert.equal(scanPollRetryDelay(100,30101,'temporary IPC'),null);
for(const e of ['USB session replaced','Invalid gallery page','Access denied','permission denied','not authorized','unsupported','Отказано в доступе'])assert.equal(scanPollRetryDelay(100,101,e),null);
assert.equal(scanPollRetryDelay(100,99,'temporary IPC'),null);
console.log('PASS bounded 30s initial scan retry, explicit terminal errors immediate');
