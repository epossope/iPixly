<script lang="ts">
    import {onMount,onDestroy} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    export let archivePath:string;
    type Tile={id:number;token:string;tier:'medium'|'thumb';size:number;favorite:boolean;original_pending:true};
    type Page={session:number;tiles:Tile[];next:number|null};
    type Preview={data:string;thumbnail:boolean;original_pending:true};
    let page:Page|null=null,expanded=false,unavailable=false,closed=false,busy=false;
    let generation=0,shown:Tile|null=null,full:Preview|null=null,notice='';
    let thumbnails:Record<number,string>={};
    let cursors:(number|null)[]=[null],index=0;
    let timer:ReturnType<typeof setInterval>|undefined;
    const valid=(p:Page)=>Number.isSafeInteger(p.session)&&Array.isArray(p.tiles)&&p.tiles.length<=24&&p.tiles.every(t=>Number.isSafeInteger(t.id)&&t.id>0&&/^[a-f0-9]{64}$/.test(t.token)&&t.original_pending===true&&['medium','thumb'].includes(t.tier));
    const safe=(p:Preview)=>p.original_pending===true&&typeof p.data==='string'&&p.data.startsWith('data:image/png;base64,')&&p.data.length<=24*1024*1024;
    async function load(nextIndex=index){
        if(closed||unavailable||busy)return;
        busy=true;const ticket=++generation;
        try{
            const previous=page;
            const result=await invoke<Page>('list_rendition_gallery',{archivePath,before:cursors[nextIndex],session:nextIndex===0?null:page?.session??null});
            if(closed||ticket!==generation)return;
            if(!valid(result))throw Error('bad rendition page');
            const same=previous?.session===result.session&&previous.tiles.length===result.tiles.length&&previous.tiles.every((t,i)=>t.token===result.tiles[i].token);
            if(!same){thumbnails={};shown=null;full=null}
            page=result;index=nextIndex;notice='';
            if(expanded&&!shown)void fill(ticket,result);
        }catch(e){
            if(closed||ticket!==generation)return;
            if(/^Command list_rendition_gallery not found\.?$/i.test(String(e).trim()))unavailable=true;
            page=null;shown=null;full=null;thumbnails={};
        }finally{if(ticket===generation)busy=false}
    }
    async function fill(ticket:number,p:Page){
        for(const t of p.tiles){
            if(closed||!expanded||ticket!==generation)return;
            if(thumbnails[t.id])continue;
            try{
                const image=await invoke<Preview>('rendition_gallery_preview',{archivePath,session:p.session,id:t.id,token:t.token,full:false});
                if(!closed&&expanded&&ticket===generation&&safe(image))thumbnails={...thumbnails,[t.id]:image.data};
            }catch{ /* no unverified substitute */ }
        }
    }
    function toggle(){
        expanded=!expanded;shown=null;full=null;notice='';
        if(expanded&&page)void fill(generation,page);
        else {generation++;busy=false}
    }
    async function open(t:Tile){
        if(!page)return;
        shown=t;full=null;notice='';const current=page;
        try{
            const image=await invoke<Preview>('rendition_gallery_preview',{archivePath,session:current.session,id:t.id,token:t.token,full:true});
            if(!closed&&shown?.token===t.token&&page?.session===current.session&&safe(image))full=image;
        }catch{if(!closed&&shown?.token===t.token)notice='Копия недоступна или изменилась.'}
    }
    function next(){if(!page?.next||busy)return;cursors=cursors.slice(0,index+1);cursors.push(page.next);void load(index+1)}
    function prev(){if(index>0&&!busy)void load(index-1)}
    onMount(()=>{void load();timer=setInterval(()=>{if(!unavailable&&!busy)void load(index)},15000)});
    onDestroy(()=>{closed=true;generation++;clearInterval(timer)});
</script>
{#if page?.tiles.length}
    <section class="rendition-panel" aria-label="Копии iCloud">
        <button type="button" class="rendition-header" aria-expanded={expanded} on:click={toggle}>
            <span>Копии iCloud</span><small>Оригиналы ожидаются</small><span aria-hidden="true">{expanded?'⌃':'⌄'}</span>
        </button>
        {#if expanded}
            <p class="rendition-info">Сохранённые копии. Просмотр доступен; изменение и удаление здесь пока отключены.</p>
            <div class="rendition-grid">
                {#each page.tiles as t(t.token)}
                    <button type="button" on:click={()=>open(t)} title="Открыть сохранённую копию" aria-label="Открыть копию iCloud">
                        {#if thumbnails[t.id]}<img src={thumbnails[t.id]} alt=""/>{:else}<span class="rendition-placeholder" aria-hidden="true">▧</span>{/if}
                        <span class="rendition-label">{t.tier==='medium'?'Копия':'Миниатюра'}</span>
                    </button>
                {/each}
            </div>
            {#if index>0||page.next}<div class="rendition-nav"><button disabled={index===0||busy} on:click={prev}>Назад</button><span>Страница {index+1}</span><button disabled={!page.next||busy} on:click={next}>Далее</button></div>{/if}
            {#if shown}
                <div class="rendition-view" role="region" aria-label="Просмотр копии iCloud">
                    <div><strong>Копия iCloud</strong><button type="button" on:click={()=>{shown=null;full=null;notice=''}}>Закрыть</button></div>
                    {#if full}<img src={full.data} alt="Сохранённая копия iCloud"/><p>{full.thumbnail?'Миниатюра сохранённой копии.':'Сохранённая версия.'} Оригинал ожидается.</p>
                    {:else}<p role="status">{notice||'Загрузка…'}</p>{/if}
                </div>
            {/if}
        {/if}
    </section>
{/if}
<style>
.rendition-panel{flex:none;padding:4px 10px 6px;border-bottom:1px solid var(--border);color:var(--text-primary);max-height:44%;overflow:auto}
.rendition-header{display:flex;align-items:center;gap:8px;width:100%;text-align:left;border:0;background:transparent;padding:6px 0;color:inherit;font-weight:600}
.rendition-header small,.rendition-info,.rendition-view p{font-size:11px;color:var(--text-secondary);font-weight:400;margin:0}
.rendition-header span:last-child{margin-left:auto}
.rendition-grid{display:flex;gap:5px;overflow-x:auto;padding:6px 0}
.rendition-grid button{position:relative;flex:none;width:72px;height:72px;padding:0;border:1px solid var(--border);border-radius:7px;overflow:hidden;background:var(--surface);color:inherit}
.rendition-grid img{width:100%;height:100%;object-fit:cover}
.rendition-placeholder{font-size:24px;opacity:.5}
.rendition-label{position:absolute;bottom:3px;left:3px;border-radius:4px;font-size:9px;background:#24262bde;color:white;padding:2px 4px}
.rendition-nav,.rendition-view>div{display:flex;align-items:center;justify-content:space-between;gap:8px;font-size:11px}
.rendition-view>img{display:block;max-width:100%;max-height:180px;object-fit:contain;margin:5px auto;border-radius:6px}
.rendition-view p{text-align:center}
</style>
