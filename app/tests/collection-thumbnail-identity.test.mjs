import assert from 'node:assert/strict';
import {collectionThumbnailIdentity,isCurrentThumbnailReply} from '../src/collectionThumbnailIdentity.ts';
const photo={asset_id:7,asset_uuid:'fixture-a',kind:'photo',resource_kind:'original',rel_path:'imported/SYNTH.HEIC',
    sha256:'a'.repeat(64),size:1234,verified_import:true,available:true};
const token=collectionThumbnailIdentity('archive-A',photo);
for(const changed of [
    {asset_id:8},{asset_uuid:'fixture-b'},{rel_path:'imported/OTHER.HEIC'},
    {sha256:'b'.repeat(64)},{size:0},{available:false},{verified_import:false},
    {browse_session:8},{resource_kind:'thumbnail'},{kind:'video'},{live_is_motion:true}
])assert.notEqual(collectionThumbnailIdentity('archive-A',{...photo,...changed}),token);
assert.notEqual(collectionThumbnailIdentity('archive-B',photo),token);
const stamp={archive:'archive-A',sequence:1,generation:3,token};
assert.equal(isCurrentThumbnailReply(stamp,{...stamp}),true);
for(const changed of [{archive:'archive-B'},{sequence:2},{generation:4},{token:'changed'}])
    assert.equal(isCurrentThumbnailReply(stamp,{...stamp,...changed}),false);
console.log('PASS exact archive/resource identity and stale request-generation refusal');
