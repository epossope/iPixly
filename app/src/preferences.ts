/** Exact known UI preference migration, in the unchanged WebView profile. */
export function readPreference(key:string,storage:Storage=localStorage):string|null {
    const current=storage.getItem(key);
    if(current!==null)return current;
    // Only keys explicitly passed by our application, never inspect other storage.
    if(!/^ipixly-(theme-preference|sidebar-collapsed-v1|import-expanded-v1|update-next-84h-v1|update-known-version-v1|pins-v1-[0-9a-f]+)$/.test(key))return null;
    const legacy='ifoto-'+key.slice('ipixly-'.length),value=storage.getItem(legacy);
    if(value===null)return null;
    try{
        storage.setItem(key,value);
        if(storage.getItem(key)===value)storage.removeItem(legacy);
    }catch{/* Old value remains readable if the new key could not be committed. */}
    return value;
}
