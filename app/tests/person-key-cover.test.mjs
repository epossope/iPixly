import assert from 'node:assert/strict';
import {exactPersonKey,validPersonKeyThumbnail} from '../src/personKeyCover.ts';

const album={id:4,uuid:'apple-collection:person:'+'a'.repeat(64)+':11111111-1111-1111-1111-111111111111',visible_members:2,apple_key_photo_asset_id:5};
const key={asset_id:5,kind:'photo',resource_kind:'original',rel_path:'imported/SYNTH_KEY.HEIC',
    sha256:'a'.repeat(64),hidden:false,verified_import:true,available:true,size:150};
const another={...key,asset_id:9,rel_path:'imported/OTHER.HEIC'};
const result=exactPersonKey(album,[another,key]);
assert.equal(result.item,key);
assert.equal(exactPersonKey(album,[another]),null);
for(const changes of [
    {hidden:true},{available:false},{verified_import:false},{browse_session:1},
    {resource_kind:'thumbnail'},{kind:'video'},{live_is_motion:true},{size:0},
    {sha256:'unknown'},{rel_path:'imported/KEY.mov'},
])assert.equal(exactPersonKey(album,[another,{...key,...changes}]),null);
for(const changes of [{unverified_person:true},{visible_members:0},{apple_key_photo_asset_id:null},
    {apple_key_photo_asset_id:-5},{uuid:'local-album'}])assert.equal(exactPersonKey({...album,...changes},[key]),null);
assert.equal(exactPersonKey(album,[key,{...key,rel_path:'imported/AMBIGUOUS.HEIC'}]),null);
assert.notEqual(exactPersonKey({...album,uuid:album.uuid+'new'},[key]).token,result.token);
assert.notEqual(exactPersonKey(album,[{...key,sha256:'b'.repeat(64)}]).token,result.token);
assert.equal(validPersonKeyThumbnail('data:image/jpeg;base64,AA=='),true);
assert.equal(validPersonKeyThumbnail('data:image/png;base64,AA=='),true);
for(const bad of [null,'data:image/svg+xml,abc','file:///outside','data:text/html;base64,AA==','data:image/png;base64,'+'A'.repeat(700001)])assert.equal(validPersonKeyThumbnail(bad),false);
console.log('PASS exact Apple key fallback, stale identity and unavailable/hidden exclusions');
