<script lang="ts">
    import RenditionGallery from "./RenditionGallery.svelte";
    import { invoke } from '@tauri-apps/api/core';
    import { onDestroy, createEventDispatcher } from 'svelte';
    import VirtualPhotoGrid from './VirtualPhotoGrid.svelte';
    import {thumbnailLane,thumbnailBatchLimit,type ThumbnailLane} from './thumbnailLanes';
    import { archiveDay, sortArchiveItems, photoGrouping, type PhotoTile } from './photoLayout';
    export let archivePath:string;
    export let section='library';
    export let items:any[]=[];
    export let query="";
    export let decoderBootstrap='';
    export let browseStatus:{found:number;examined:number;skipped:number;unavailable?:number;excluded?:number;done:boolean;limited:boolean;limit_reason?:'resident_rows'|'worker_unavailable'|null;revision:number}|null=null;
    const dispatch=createEventDispatcher();
    let density=152,filter='all',thumbs:Record<string,string|null>={},wanted:string[]=[],closed=false;
    const laneBusy:Record<ThumbnailLane,boolean>={quick:false,complex:false};
    let timer:ReturnType<typeof setTimeout>|undefined;
    const cache=new Map<string,string|null>();const LIMIT=192, OVERVIEW_LIMIT=1088;
    $: grouping=photoGrouping(density);
    const retry=new Map<string,{attempts:number;at:number}>(),directUsed=new Set<string>();
    let byId=new Map<string,any>();
    let selected=new Set<string>(),selectMode=false; export let selectionBusy=false; export let deleteDisabled=false; export let deleteRevision=0;
    let lastDeleteRevision=deleteRevision;
    $: if(deleteRevision!==lastDeleteRevision){lastDeleteRevision=deleteRevision;clearSelection()}
    function toggle(id:string){if(!byId.has(id))return;const next=new Set(selected);if(next.has(id))next.delete(id);else next.add(id);selected=next}
    function clearSelection(){selected=new Set();selectMode=false}
    function favoriteSelected(){
        if(selectionBusy)return;
        const chosen=Array.from(selected).map(id=>byId.get(id)).filter(i=>i?.asset_id>0);
        dispatch('favoritebatch',chosen);clearSelection();
    }
    function makeTiles(list:any[],filter:string):{tiles:PhotoTile[];total:number}{
        const pairs=new Map<number,any[]>();
        for(const i of list){const p=pairs.get(i.asset_id)??[];p.push(i);pairs.set(i.asset_id,p)}
        const representedMotion=new Set(list.filter(i=>i.live_companion_asset_id!=null&&i.live_companion_rel_path)
            .map(i=>i.live_companion_asset_id+':'+i.live_companion_rel_path));
        const result:PhotoTile[]=[];let total=0;byId=new Map();
        for(const group of pairs.values()){
            const original=group.find(i=>i.resource_kind==='original')??group[0];
            if(original.live_is_motion&&representedMotion.has(original.asset_id+':'+original.rel_path))continue;
            total++;
            const live=!original.live_is_motion&&(!!(original.live_companion_asset_id!=null&&original.live_companion_rel_path)||group.some(i=>i.resource_kind==='live_video')&&original.resource_kind==='original');
            const kind=original.kind==='video'||/\.(mov|mp4|m4v|webm|avi)$/i.test(original.rel_path)?'video':'photo';
            if(filter==='video'&&(kind!=='video'||original.live_is_motion||live)||filter==='photo'&&kind!=='photo'||filter==='live'&&!live)continue;
            const id=original.asset_id+':'+original.rel_path;
            byId.set(id,original);
            result.push({id,name:original.rel_path.split(/[\\/]/).pop()??original.rel_path,day:archiveDay(original),kind,live,favorite:original.favorite,size:original.size,label:(original.available??!!original.abs_path)?undefined:'Нет файла',readonly:original.asset_id<0});
        }
        const tileById=new Map(result.map(tile=>[tile.id,tile]));return {tiles:sortArchiveItems([...byId.values()],false,i=>tileById.get(i.asset_id+":"+i.rel_path)!).filter(Boolean),total};
    }
    $: gallery=makeTiles(items,filter);
    $: tiles=gallery.tiles;
    $: logicalTotal=gallery.total;
    $: searching=!!query.trim();
    $: countLabel=selectMode?selected.size+' выбрано':filter!=='all'?tiles.length.toLocaleString('ru-RU')+' / '+logicalTotal.toLocaleString('ru-RU'):searching?'Найдено '+tiles.length.toLocaleString('ru-RU'):tiles.length.toLocaleString('ru-RU');
    $: countDescription=selectMode?selected.size+' выбрано':filter!=='all'?tiles.length+' из '+logicalTotal+' '+(searching?'найденных объектов':'объектов текущего раздела'):searching?tiles.length+' найденных объектов':tiles.length+' объектов медиатеки';
    $: liveCount=tiles.filter(t=>t.live).length;
    function transient(e:unknown){return /заняты|не ответили|не удалось получить миниатюры|timeout|busy|temporar/i.test(String(e))}
    function failed(id:string,item:any,mayRetry:boolean){
        if(!wanted.includes(id)){retry.delete(id);return}
        const attempts=(retry.get(id)?.attempts??0)+1;
        if(mayRetry&&attempts<3){retry.set(id,{attempts,at:Date.now()+(attempts===1?750:2500)});return}
        retry.delete(id);cache.set(id,null);
    }
    function schedule(delay=25){
        clearTimeout(timer);if(closed)return;
        const pending=wanted.filter(id=>!cache.has(id)&&!laneBusy[thumbnailLane(byId.get(id)?.rel_path)]);
        if(!pending.length)return;
        const earliest=Math.min(...pending.map(id=>retry.get(id)?.at??0));
        timer=setTimeout(()=>void pump(),Math.max(delay,earliest-Date.now()));
    }
    function range(ids:string[]){
        wanted=ids.slice(0,grouping==='day'?160:1024);
        for(const id of retry.keys())if(!wanted.includes(id))retry.delete(id);
        schedule(20);
    }
    function pump(){
        if(closed)return;
        const now=Date.now();
        for(const lane of ['quick','complex'] as const){
            if(laneBusy[lane])continue;
            const ready=wanted.filter(id=>!cache.has(id)&&(retry.get(id)?.at??0)<=now&&thumbnailLane(byId.get(id)?.rel_path)===lane);
            if(ready.length)void loadBatch(lane,ready.slice(0,thumbnailBatchLimit(lane,retry.has(ready[0]))));
        }
        schedule();
    }
    async function loadBatch(lane:ThumbnailLane,ids:string[]){
        laneBusy[lane]=true;
        const batch=ids.map(id=>({id,item:byId.get(id)})).filter(x=>x.item&&(x.item.available??!!x.item.abs_path));
        for(const id of ids)if(!batch.some(x=>x.id===id)){cache.set(id,null);retry.delete(id)}
        try{
            if(batch.length){
                const r=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:batch.map(x=>({asset_id:x.item.asset_id,rel_path:x.item.rel_path,browse_session:x.item.browse_session??null})),size:256});
                if(!closed)batch.forEach((x,i)=>{if(r[i]){retry.delete(x.id);cache.set(x.id,r[i])}else failed(x.id,x.item,true)});
            }
        }catch(e){
            if(!closed)for(const x of batch)failed(x.id,x.item,transient(e));
        }finally{
            laneBusy[lane]=false;
            if(!closed){
                const active=new Set(wanted);
                for(const id of wanted)if(cache.has(id)){const v=cache.get(id)??null;cache.delete(id);cache.set(id,v)}
                while(cache.size>(grouping==='day'?LIMIT:OVERVIEW_LIMIT)){const old=[...cache.keys()].find(k=>!active.has(k))??cache.keys().next().value;if(!old)break;cache.delete(old);directUsed.delete(old)}
                thumbs=Object.fromEntries(cache);schedule();
            }
        }
    }
    function deleteSelected(id?:string){if(deleteDisabled)return;const ids=id&&!selected.has(id)?[id]:[...selected];const chosen=ids.map(k=>byId.get(k)).filter(Boolean);if(chosen.length)dispatch('delete',chosen)}
    function contextActions(id:string){
        const i=byId.get(id);if(!i)return [];const actions=[{id:'open',label:'Открыть'},{id:'select',label:selected.has(id)?'Снять выбор':'Выбрать'}];
        if(i.asset_id>0)actions.push({id:'favorite',label:i.favorite?'Убрать из избранного':'Добавить в избранное'},{id:'hide',label:i.hidden?'Показать в медиатеке':'Скрыть в медиатеке'});
        actions.push({id:'delete',label:'Удалить',disabled:deleteDisabled});return actions;
    }
    function contextAction({id,action}:{id:string;action:string}){
        const i=byId.get(id);if(!i)return;
        if(action==='open')dispatch('open',{item:{...i,preview:thumbs[id]??null},siblings:tiles.map(t=>({...byId.get(t.id),preview:thumbs[t.id]??null}))});
        else if(action==='select'){selectMode=true;toggle(id)}
        else if(action==='delete')deleteSelected(id)
        else if(i.asset_id>0&&(action==='favorite'||action==='hide'))dispatch(action,i);
    }
    function selectFilter(f:string){filter=f;clearSelection()}
    function retryAfterDecoder(){for(const [id,value] of cache){if(value===null)cache.delete(id)}retry.clear();thumbs=Object.fromEntries(cache);schedule();}
    $: if(decoderBootstrap==='ready')retryAfterDecoder();
    function brokenThumb(id:string){retry.delete(id);cache.set(id,null);thumbs=Object.fromEntries(cache)}
    onDestroy(()=>{closed=true;clearTimeout(timer);cache.clear();retry.clear();directUsed.clear();thumbs={}})
</script>
<div class="archive-gallery">
    <header class="archive-head">
        <div class="archive-title"><h1>{section==='favorites'?'Избранное':section==='hidden'?'Скрытые':'Медиатека'}</h1><span class="archive-count" title={selectMode?countDescription:countDescription+' · Live Photo: '+liveCount.toLocaleString('ru-RU')+' · подтверждённые фото и видео Live считаются одним объектом · несопоставленные файлы не объединяются'} aria-label={countDescription}>{countLabel}</span></div>
        <input class="archive-search search-input" type="search" placeholder="Поиск" aria-label="Поиск по имени, дате и типу файла" bind:value={query} on:input={()=>dispatch('search')}/>
        {#if section==='library'}<button type="button" class="cleanup-action" title="Очистка медиатеки" aria-label="Очистка медиатеки" on:click={()=>dispatch('cleanup')}><svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 8h16M9 8V5h6v3M6 8l1 12h10l1-12M10 12v5M14 12v5"/></svg>Очистка</button>{/if}
        <div class="archive-actions">
            {#if selectMode}
                <button type="button" class="icon-action" title="В избранное" aria-label="Добавить выбранное в избранное" disabled={selectionBusy||![...selected].some(id=>byId.get(id)?.asset_id>0)} on:click={favoriteSelected}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><path d="M12 20c-1.6-1.2-7.9-5.8-8.3-9.6C3.2 7.1 5.3 5.2 8 5.2c1.7 0 3.1.9 4 2.3.9-1.4 2.3-2.3 4-2.3 2.7 0 4.8 1.9 4.3 5.2C19.9 14.2 13.6 18.8 12 20Z"/></svg></button>
                <button type="button" class="icon-action" title="Удалить из архива" aria-label="Удалить выбранное" disabled={deleteDisabled||!selected.size} on:click={()=>deleteSelected()}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg></button>
                <button type="button" class="icon-action" title="Снять выбор" aria-label="Снять выбор" disabled={selectionBusy} on:click={clearSelection}><svg viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg></button>
            {:else}
                <button type="button" class="icon-action" title="Выбрать" aria-label="Выбрать фото и видео" on:click={()=>selectMode=true}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3"/><path d="m8 12 3 3 5-6"/></svg></button>
            {/if}
            <div class="filters" role="group" aria-label="Тип медиа">{#each [{id:'all',label:'Все'},{id:'photo',label:'Фото'},{id:'video',label:'Видео'},{id:'live',label:'Live'}] as f}<button type="button" class:active={filter===f.id} aria-pressed={filter===f.id} on:click={()=>selectFilter(f.id)}>{f.label}</button>{/each}</div>
            <div class="density"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="2"/><path d="M4 12h16M12 4v16"/></svg><input type="range" min="32" max="224" step="12" bind:value={density} aria-label="Размер миниатюр" title={grouping==='year'?'По годам':grouping==='month'?'По месяцам':'По дням'}/></div>
        </div>
    </header>
    {#if import.meta.env.VITE_CLOUD_RENDITION_GALLERY==='1'&&section==='library'&&!query&&(filter==='all'||filter==='photo')&&!selectMode}{#key archivePath}<RenditionGallery {archivePath}/>{/key}{/if}
    {#if browseStatus&&!browseStatus.done}<p class="browse-status" role="status">Читаем архив… {browseStatus.found.toLocaleString('ru-RU')} файлов</p>
    {:else if browseStatus?.limited}<p class="browse-status" role="status">{browseStatus.limit_reason==='resident_rows'?'Показаны первые 100 000 файлов. Остальные пока не отображаются.':browseStatus.limit_reason==='worker_unavailable'?'Не удалось начать чтение папки. Повторите выбор архива.':'Сканирование завершено не полностью.'}</p>{/if}
    {#if browseStatus?.done&&browseStatus.unavailable}<p class="browse-status" role="status">Не удалось прочитать: {browseStatus.unavailable.toLocaleString('ru-RU')} файлов. Доступные файлы показаны.</p>{/if}
    {#if tiles.length}
        {#key filter}<VirtualPhotoGrid items={tiles} {thumbs} {density} {grouping} {selected} {selectMode} selectable={selectMode} allowReadonlySelection={true} deleteEnabled={!deleteDisabled} on:deleteSelection={()=>deleteSelected()} disabled={selectionBusy} on:toggle={e=>toggle(e.detail)} on:range={e=>range(e.detail)} on:broken={e=>brokenThumb(e.detail)} on:open={e=>dispatch('open',{item:byId.has(e.detail)?{...byId.get(e.detail),preview:thumbs[e.detail]??null}:null,siblings:tiles.map(t=>({...byId.get(t.id),preview:thumbs[t.id]??null}))})} {contextActions} on:context={e=>contextAction(e.detail)} on:favorite={e=>{const i=byId.get(e.detail);if(i?.asset_id>0)dispatch('favorite',i)}}/>{/key}
    {:else}
        <div class="empty"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="8" cy="9" r="1.5"/><path d="m3 17 6-5 4 4 3-3 5 5"/></svg><h2>{browseStatus&&!browseStatus.done?"Загружаем медиатеку…":query||filter!=='all'?"Ничего не найдено":section==='favorites'?"Нет избранных фото":section==='hidden'?"Нет скрытых фото":"Медиатека пуста"}</h2>{#if !browseStatus||browseStatus.done}<p>{query||filter!=='all'?"Попробуйте другой запрос или фильтр.":section==='favorites'?"Отметьте понравившиеся фото сердечком.":section==='hidden'?"Здесь появятся скрытые фото и видео.":"Импортируйте фото и видео или выберите другую папку."}</p>{/if}</div>
    {/if}
</div>
<style>
.archive-gallery{height:100%;min-height:0;display:flex;flex-direction:column;overflow:hidden}
.archive-head{display:flex;align-items:center;gap:8px;padding:5px 10px;flex:none;min-height:38px}
.archive-title{display:flex;align-items:baseline;gap:6px;min-width:0;white-space:nowrap}
h1{font-size:17px;letter-spacing:-.25px;font-weight:650;margin:0;line-height:1.2}
.archive-count{font-size:11px;font-weight:600;font-variant-numeric:tabular-nums;color:var(--text-secondary)}
.archive-search{width:130px;max-width:190px;min-width:75px;flex:0 1 190px;font-size:12px;padding:4px 7px;margin-left:auto}
.cleanup-action{display:flex;align-items:center;gap:4px;padding:5px 7px;border:1px solid var(--border);border-radius:6px;color:var(--text-secondary);background:transparent;font-size:11px;cursor:pointer;white-space:nowrap}.cleanup-action svg{width:15px;height:15px}.cleanup-action:hover{color:var(--text-primary);background:var(--bg-grid)}
.archive-actions{display:flex;gap:5px;align-items:center;flex:none}
.icon-action{display:grid;place-items:center;width:27px;height:27px;border:1px solid var(--border);border-radius:6px;background:transparent;color:var(--text-secondary);cursor:pointer;padding:3px;font-size:18px}
.icon-action svg,.density svg{width:16px;height:16px}.icon-action:hover{background:var(--bg-grid);color:var(--text-primary)}.icon-action:disabled{opacity:.4}
.density{display:flex;align-items:center;gap:4px;color:var(--text-secondary)}.density input{width:60px;accent-color:var(--accent)}
.filters{display:flex;gap:1px;margin:0;padding:2px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:7px;flex-shrink:0}
.filters button{color:var(--text-secondary);background:none;border:0;border-radius:5px;padding:4px 7px;font-size:11px;cursor:pointer;white-space:nowrap}.filters button.active{color:var(--text-primary);background:var(--bg-grid)}
.empty{flex:1;display:grid;place-content:center;justify-items:center;text-align:center;color:var(--text-secondary);padding:12px}.empty span{font-size:28px;color:var(--accent)}.empty h2{font-size:17px;color:var(--text-primary);margin:5px 0}.empty p{font-size:12px;max-width:300px}
@media(max-width:730px){.archive-head{flex-wrap:wrap}.archive-search{margin-left:auto}.archive-actions{margin-left:auto}.density input{width:46px}}
.browse-status{margin:2px 12px;font-size:11px;color:var(--text-secondary);flex:none}</style>