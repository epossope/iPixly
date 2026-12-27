import assert from 'node:assert/strict';
import {coverageBreakdown,validCoverage} from '../src/wifiTransfer.ts';

// Historical overlap is deliberately never added to saved/current count.
const c={full:true,bounded:true,visible_dcim:4992,observed_dcim:4145,
    eligible_dcim:4145,settled_dcim:4143,removed_dcim:2,
    non_dcim_visible:668,history_dcim:4300,history_unconfirmed_dcim:157,years:[]};
assert.equal(validCoverage(c),true);
assert.deepEqual(coverageBreakdown(c),{saved:4143,total:5660,removed:2,outside:668,
    unconfirmed:847,notObserved:847,observedNotEligible:0,eligibleNotConfirmed:0});
for(const value of [-1,1.5,848,Infinity,'157']){
    assert.equal(validCoverage({...c,history_unconfirmed_dcim:value}),false);
}
assert.equal(validCoverage({...c,history_dcim:156}),false);
assert.equal(validCoverage({...c,history_dcim:null}),false);
for(const value of [undefined,null,0]){
    assert.equal(validCoverage({...c,history_unconfirmed_dcim:value}),true);
}
assert.equal(coverageBreakdown({...c,full:false}),null);
console.log('PASS bounded history overlap does not inflate current coverage');
