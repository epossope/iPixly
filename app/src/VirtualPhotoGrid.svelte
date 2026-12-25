<script lang="ts">
    import { createEventDispatcher, onMount, tick } from 'svelte';
    import {dragSelect} from './dragSelect';
    import PhotoContextMenu from './PhotoContextMenu.svelte';
    import { layoutPhotos, visibleRows, photoGroupLabel, overviewCell, type PhotoGrouping, type PhotoTile, type PhotoLayout } from './photoLayout';
    export let items:PhotoTile[]=[];
    export let thumbs:Record<string,string|null>={};
    export let selected:Set<string>=new Set();
    export let selectable=false;
    export let allowReadonlySelection=false;
    export let deleteEnabled=false;
    export let selectMode=false;
    export let disabled=false;
    export let density=150;
    export let grouping:PhotoGrouping='day';
    export let groupNote='';
    export let active=true;
    export let contextActions:(id:string)=>{id:string;label:string;disabled?:boolean}[]=()=>[];
    const dispatch=createEventDispatcher();
    let menu:{id:string;x:number;y:number;trigger:HTMLElement}|null=null;
    function dismissMenu(restore=false){const old=menu;menu=null;if(restore&&old?.trigger.isConnected)old.trigger.focus()}
    function showMenu(tile:PhotoTile,e:MouseEvent|KeyboardEvent){
        if(disabled||!active||!contextActions(tile.id).length)return;
        e.preventDefault();e.stopPropagation();
        const trigger=e.currentTarget as HTMLElement,rect=trigger.getBoundingClientRect();
        const mouse=e instanceof MouseEvent&&(e.clientX!==0||e.clientY!==0);
        menu={id:tile.id,x:mouse?e.clientX:rect.left+12,y:mouse?e.clientY:rect.top+12,trigger};
    }
    function menuKey(tile:PhotoTile,e:KeyboardEvent){if(e.key==='ContextMenu'||(e.shiftKey&&e.key==='F10'))showMenu(tile,e);else if(e.key==='Delete'&&deleteEnabled&&!disabled&&!e.repeat&&!e.ctrlKey&&!e.altKey&&!e.metaKey&&contextActions(tile.id).some(a=>a.id==='delete'&&!a.disabled)){e.preventDefault();e.stopPropagation();dispatch('context',{id:tile.id,action:'delete'})}}
    function regionKey(e:KeyboardEvent){if(e.key==='Delete'&&deleteEnabled&&!disabled&&!e.repeat&&!e.ctrlKey&&!e.altKey&&!e.metaKey&&selected.size){e.preventDefault();dispatch('deleteSelection')}}
    function perform(action:string){const id=menu?.id;dismissMenu(true);if(id&&items.some(x=>x.id===id))dispatch('context',{id,action})}
    $: if(!active||disabled||(menu&&!items.some(x=>x.id===menu?.id)))dismissMenu();
    let viewport:HTMLDivElement;
    let width=900,height=600,top=0,frame=0,lastRange='',mounted=false;
    let previousItems:PhotoTile[]|undefined;let anchorGeneration=0;
    let geometry:PhotoLayout=layoutPhotos([],width,density);
    // Keep the visible tile anchored if a later DCIM folder contributes a
    // newer capture date. This prevents scroll jumps as results append.
    function update(items:PhotoTile[],width:number,height:number,density:number,grouping:PhotoGrouping){
        const old=geometry;
        const next=layoutPhotos(items,width,grouping==='day'?density:overviewCell(width,height,density),grouping);
        const generation=++anchorGeneration,oldTop=top;
        const anchor=visibleRows(old,top,Math.max(1,old.cell+32),0).find(r=>r.tiles?.length);
        const anchorId=anchor?.tiles?.[0]?.id;
        geometry=next;
        if(viewport&&previousItems&&(previousItems!==items||old.cell!==next.cell||old.height!==next.height)&&anchorId&&top>24){
            const row=next.rows.find(r=>r.tiles?.some(t=>t.id===anchorId));
            if(row&&anchor&&row.top!==anchor.top){
                const fraction=Math.max(0,Math.min(1,(top-anchor.top)/Math.max(1,old.cell)));
                const target=Math.max(0,row.top+fraction*next.cell);
                if(active){void tick().then(()=>{if(viewport&&active&&generation===anchorGeneration&&Math.abs(top-oldTop)<3){viewport.scrollTop=target;top=viewport.scrollTop}})}
                else top=target;
            }
        }
        previousItems=items;
    }
    $: update(items,width,height,density,grouping);
    $: shown=visibleRows(geometry,top,height,Math.min(320,geometry.cell*1.5));
    function sendRange(rows:typeof shown){
        if(!mounted)return;
        const visible=visibleRows(geometry,top,height,0).flatMap(r=>r.tiles?.map(t=>t.id)??[]);
        const ids=[...new Set([...visible,...rows.flatMap(r=>r.tiles?.map(t=>t.id)??[])])];
        const sig=ids.join('|');
        if(sig!==lastRange){lastRange=sig;dispatch('range',ids)}
    }
    $: sendRange(shown);
    function onScroll(){
        if(menu)dismissMenu();
        if(frame||!active)return;
        frame=requestAnimationFrame(()=>{frame=0;if(viewport&&active)top=viewport.scrollTop});
    }
    function measure(){
        if(!active||!viewport||viewport.clientWidth===0||viewport.clientHeight===0)return;
        width=Math.max(100,viewport.clientWidth-24);
        height=viewport.clientHeight;
    }
    async function resumeScroll(isActive:boolean){
        if(!isActive)return;
        // display:none collapses client dimensions and may report scrollTop=0.
        // Preserve the logical offset while hidden, and reapplied after layout.
        const retained=top;
        await tick();
        if(!viewport||!active)return;
        measure();
        await tick();
        if(viewport&&active){viewport.scrollTop=retained;top=viewport.scrollTop}
    }
    $: void resumeScroll(active);
    onMount(()=>{
        const observer=new ResizeObserver(measure);observer.observe(viewport);measure();
        mounted=true;
        void tick().then(()=>{if(mounted){lastRange='';sendRange(shown)}});
        return()=>{mounted=false;observer.disconnect();if(frame)cancelAnimationFrame(frame)};
    });
    function addDragged(id:string){const tile=items.find(t=>t.id===id);if(active&&selectMode&&selectable&&!disabled&&tile&&(!tile.readonly||allowReadonlySelection)&&!selected.has(id))dispatch('toggle',id)}
    function activate(tile:PhotoTile){
        if(disabled)return;
        if(selectMode&&selectable&&(!tile.readonly||allowReadonlySelection))dispatch('toggle',tile.id);
        else dispatch('open',tile.id);
    }
</script>
<!-- svelte-ignore a11y-no-noninteractive-tabindex a11y-no-noninteractive-element-interactions: scroll region is intentionally keyboard-scrollable and supports explicit Delete for selection -->
<div class="photo-scroll" class:overview={grouping!=='day'} bind:this={viewport} use:dragSelect={{enabled:active&&selectMode&&selectable&&!disabled,add:addDragged}} on:scroll={onScroll} on:keydown={regionKey} role="region" aria-label="Лента фотографий" tabindex="0">
    <div class="photo-canvas" style:height={geometry.height+'px'}>
        {#each shown as row (row.key)}
            {#if row.tiles}
                <div class="photo-row" style:top={row.top+'px'} style:height={geometry.cell+'px'} style:grid-template-columns={'repeat('+geometry.columns+', minmax(0,1fr))'} style:gap={geometry.gap+'px'}>
                    {#each row.tiles as tile (tile.id)}
                        <article class="photo-tile" data-drag-select={selectMode&&selectable&&(!tile.readonly||allowReadonlySelection)?tile.id:undefined} class:selecting={selectMode} class:chosen={selected.has(tile.id)}>
                            <button type="button" class="photo-open" on:click={()=>activate(tile)} on:contextmenu={e=>showMenu(tile,e)} on:keydown={e=>menuKey(tile,e)} aria-haspopup="menu" aria-label={(selectMode?'Выбрать ':'Открыть ')+tile.name} title={tile.name} {disabled}>
                                {#if tile.preview || thumbs[tile.id]}
                                    <img src={tile.preview??thumbs[tile.id]??''} alt={tile.name} loading="lazy" decoding="async" draggable="false" on:error={()=>dispatch('broken',tile.id)}/>
                                {:else}
                                    <div class="photo-fallback" class:pending={selectable&&thumbs[tile.id]===undefined}>
                                        {#if tile.kind==='video'}<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m10 9 5 3-5 3z"/></svg>
                                        {:else}<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m3 17 6-5 4 4 3-3 5 5"/></svg>{/if}
                                        <small>{selectable&&thumbs[tile.id]===undefined?'':tile.label??(tile.kind==='video'?'Видео':'Фото')}</small>
                                    </div>
                                {/if}
                                {#if tile.live}<span class="tile-badge tile-live">◎ LIVE</span>
                                {:else if tile.kind==='video'}<span class="tile-badge">▶ Видео</span>{/if}
                                {#if tile.favorite && (tile.readonly || selectable)}
                                    <span class="tile-heart" aria-label="Избранное"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20c-1.6-1.2-7.9-5.8-8.3-9.6C3.2 7.1 5.3 5.2 8 5.2c1.7 0 3.1.9 4 2.3.9-1.4 2.3-2.3 4-2.3 2.7 0 4.8 1.9 4.3 5.2C19.9 14.2 13.6 18.8 12 20Z"/></svg></span>
                                {/if}
                            </button>
                            {#if selectable&&(!tile.readonly||allowReadonlySelection)}
                                <button type="button" class="photo-check" class:with-favorite={!!tile.favorite} class:checked={selected.has(tile.id)} aria-pressed={selected.has(tile.id)} aria-label={'Выбрать '+tile.name} disabled={disabled} on:click={()=>dispatch('toggle',tile.id)}>{#if selected.has(tile.id)}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 12 4 4 8-8"/></svg>{/if}</button>
                            {:else if !tile.readonly&&!selectable}
                                <button type="button" class="local-fav" class:checked={!!tile.favorite} aria-pressed={!!tile.favorite} aria-label={(tile.favorite?'Убрать из избранного ':'Добавить в избранное ')+tile.name} title={tile.favorite?'Убрать из избранного':'Добавить в избранное'} {disabled} on:click={()=>dispatch('favorite',tile.id)}>
                                     <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20c-1.6-1.2-7.9-5.8-8.3-9.6C3.2 7.1 5.3 5.2 8 5.2c1.7 0 3.1.9 4 2.3.9-1.4 2.3-2.3 4-2.3 2.7 0 4.8 1.9 4.3 5.2C19.9 14.2 13.6 18.8 12 20Z"/></svg>
                                 </button>
                            {/if}
                        </article>
                    {/each}
                </div>
            {:else}
                <h3 class="photo-day" style:top={row.top+'px'}><span>{photoGroupLabel(row.day??'',grouping)} {#if groupNote}<small>{groupNote}</small>{/if}</span><small>{row.count??0}</small></h3>
            {/if}
        {/each}
    </div>
</div>
{#if menu}
    <PhotoContextMenu x={menu.x} y={menu.y} actions={contextActions(menu.id)} on:choose={e=>perform(e.detail)} on:dismiss={e=>dismissMenu(e.detail)}/>
{/if}
<style>
.photo-scroll {flex:1;min-height:0;overflow:auto;overscroll-behavior:contain;scrollbar-gutter:stable;position:relative;outline:none;padding:0 12px 12px;}
.photo-canvas {position:relative;width:100%}
.photo-row {position:absolute;left:0;right:0;display:grid;align-items:stretch}
.photo-day {position:absolute;left:0;right:0;height:32px;display:flex;align-items:center;justify-content:space-between;gap:8px;margin:0;padding:3px 0;font-size:13px;letter-spacing:-.1px;font-weight:650;color:var(--text-primary)}
.photo-day small {font-size:11px;font-weight:500;color:var(--text-secondary);margin-left:5px}
.photo-tile {position:relative;background:var(--bg-grid);overflow:hidden;border-radius:5px;min-width:0;isolation:isolate;}
.photo-tile.chosen {box-shadow:inset 0 0 0 3px var(--accent-fill)}
.photo-open {display:block;background:none;border:0;position:absolute;inset:0;padding:0;width:100%;height:100%;cursor:pointer;color:inherit}
.photo-open:disabled{cursor:default}
.photo-open img{width:100%;height:100%;object-fit:cover;display:block;transition:filter .15s}
.photo-open:hover img{filter:brightness(1.08)}
.photo-tile.chosen .photo-open{inset:3px;width:calc(100% - 6px);height:calc(100% - 6px);border-radius:3px;overflow:hidden}
.photo-fallback {height:100%;display:flex;flex-direction:column;justify-content:center;align-items:center;gap:5px;background:linear-gradient(135deg,var(--thumb-a),var(--thumb-b));color:var(--text-secondary)}
.photo-fallback svg{width:25px;height:25px;stroke:currentColor;fill:none;stroke-width:1.5}
.photo-fallback small{font-size:10px}
.photo-fallback.pending{animation:pulse 1.5s ease-in-out infinite alternate}
@keyframes pulse{from{opacity:.6}to{opacity:1}}
@media(prefers-reduced-motion:reduce){.photo-fallback.pending{animation:none}}
.tile-badge{position:absolute;color:white;text-shadow:0 1px 4px #000;background:#10131a99;border-radius:4px;font-size:10px;font-weight:650;padding:3px 5px;pointer-events:none}
.tile-badge{left:5px;bottom:5px}.tile-live{letter-spacing:.3px}
.photo-check{position:absolute;right:6px;top:6px;width:24px;height:24px;border:1.5px solid #fff9;border-radius:50%;background:#12182066;color:white;font-size:15px;font-weight:650;display:grid;place-items:center;padding:0;cursor:pointer;opacity:0}
.photo-tile:hover .photo-check,.photo-check:focus-visible, .photo-check svg{width:17px;height:17px}.photo-check.checked{opacity:1} .photo-tile:focus-within .photo-check,.photo-tile.selecting .photo-check{opacity:1}
 .photo-check svg{width:17px;height:17px}.photo-check.checked{background:var(--accent-fill);border-color:var(--accent-fill)}
.photo-check:disabled{cursor:default}
.tile-heart,.local-fav{position:absolute;right:5px;top:5px;width:30px;height:30px;display:grid;place-items:center;padding:0;border:0;border-radius:4px;background:none;color:white;filter:drop-shadow(0 1px 2px #000b)}
.tile-heart{pointer-events:none}
.local-fav{cursor:pointer;opacity:0}
.local-fav svg,.tile-heart svg{width:20px;height:20px;fill:#18181840;stroke:currentColor;stroke-width:1.75;stroke-linejoin:round}
.local-fav.checked svg,.tile-heart svg{fill:#d96b7d;stroke:#fff9;stroke-width:.8}
.photo-tile:hover .local-fav,.photo-tile:focus-within .local-fav,.local-fav.checked{opacity:1}
.local-fav:focus-visible{outline:2px solid white;outline-offset:-1px}
.local-fav:disabled{cursor:default}
.photo-check.with-favorite{right:auto;left:6px}
.overview .photo-tile{border-radius:1px}
.overview .photo-fallback svg{width:14px;height:14px}
.overview .photo-fallback small{display:none}
.overview .tile-badge{font-size:0;left:2px;bottom:2px;padding:2px;border-radius:2px}
.overview .tile-badge::before{content:'▶';font-size:9px}
.overview .tile-live::before{content:'◎'}
.overview .tile-heart,.overview .local-fav{width:17px;height:17px;right:1px;top:1px}
.overview .tile-heart svg,.overview .local-fav svg{width:12px;height:12px}
.overview .photo-check{width:17px;height:17px;right:2px;top:2px}
.overview .photo-check.with-favorite{left:2px;right:auto}
.overview .photo-check svg{width:12px;height:12px}
</style>