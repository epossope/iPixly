import assert from 'node:assert/strict';
import {readPreference} from '../src/preferences.ts';
const storage=(values,deny=false)=>({getItem:k=>values[k]??null,setItem:(k,v)=>{if(deny)throw Error('quota');values[k]=v},removeItem:k=>delete values[k]});
for(const key of ['theme-preference','sidebar-collapsed-v1','import-expanded-v1','update-next-84h-v1','update-known-version-v1','pins-v1-123abc']){
 let v={['ifoto-'+key]:'value'};
 assert.equal(readPreference('ipixly-'+key,storage(v)),'value');
 assert.deepEqual(v,{['ipixly-'+key]:'value'});
 v={['ifoto-'+key]:'original'};
 assert.equal(readPreference('ipixly-'+key,storage(v,true)),'original');
 assert.deepEqual(v,{['ifoto-'+key]:'original'});
 v={['ifoto-'+key]:'old',['ipixly-'+key]:'new'};
 assert.equal(readPreference('ipixly-'+key,storage(v)),'new');
 assert.equal(v['ifoto-'+key],'old');
}
assert.equal(readPreference('ipixly-other',storage({'ifoto-other':'not an app grant'})),null);
console.log('PASS exact preference migration, verified write, quota failure, new authority, unknown key refusal');
