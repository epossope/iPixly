<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import {createEventDispatcher,onDestroy} from 'svelte';
    import {dragSelect} from './dragSelect';
    import {invoke} from '@tauri-apps/api/core';
    export let archive:string|null=null;
    export let importActive=false;
    export let deletionEnabled=false;
    type Reason='duplicate'|'small_file'|'small_dimensions'|'blur_hint'|'screenshot_hint'|'screenshot_metadata'|'screenshot_dimensions';
    type Ref={asset_id:number;rel_path:string;browse_session:number|null};
    type Candidate=Ref&{size:number;reason:Reason;group:string|null;score:number|null};
    type Progress={total:number;examined:number;hashed:number;hashed_bytes:number;decoded:number;decode_skipped:number;skipped:number;result_count:number;limited:boolean;done:boolean;cancelled:boolean;photos_total?:number;dimensions_checked?:number;dimensions_unknown?:number;low_texture?:number;not_examined?:number};
    type Poll={progress:Progress;candidates:Candidate[];next:number};
    const dispatch=createEventDispatcher();
    let token:number|null=null,progress:Progress|null=null,results:Candidate[]=[],offset=0,starting=false,cancelling=false,error='',generation=0;
    let filter='all',page=1,selected=new Map<string,Ref>(),confirming=false,deleting=false,details=false,removalNotice='';
    type TrashItem={operation_id:string;rel_path:string;size:number;purge_started:boolean};
    let purgePlan:{token:number;count:number;files:number;bytes:number}|null=null;
    let trashOpen=false,trashItems:TrashItem[]=[],trashSelection=new Set<string>(),trashBusy=false,trashConfirm=false;
    const pageSize=60;
    const labels:Record<Reason,string>={duplicate:'Точные копии',small_file:'Небольшие файлы',small_dimensions:'Маленькое разрешение',blur_hint:'Возможная нерезкость',screenshot_hint:'Возможные скриншоты',screenshot_metadata:'Скриншоты iPhone',screenshot_dimensions:'Возможные скриншоты по размеру'};
    type Filter='all'|'duplicate'|'quality'|'screenshots';
    const categories:Filter[]=['all','duplicate','quality','screenshots'];
    const filterLabels:Record<Filter,string>={all:'Все',duplicate:'Копии',quality:'Качество',screenshots:'Скриншоты'};
    const matches=(r:Candidate,value:string)=>value==='all'||value==='duplicate'&&r.reason==='duplicate'||value==='quality'&&['small_file','small_dimensions','blur_hint'].includes(r.reason)||value==='screenshots'&&r.reason.startsWith('screenshot_');
    let mounted=true,lastArchive=archive,timer:ReturnType<typeof setTimeout>|null=null,thumbTimer:ReturnType<typeof setTimeout>|null=null;
    let thumbs:Record<string,string|null>={},thumbBusy=false; const thumbRetry=new Map<string,{attempts:number;due:number}>(); let lastImportActive=importActive;
    const identity=(r:Ref)=>JSON.stringify([r.asset_id,r.rel_path,r.browse_session??null]);
    const key=(r:Candidate)=>identity(r)+'|'+r.reason;
    const ref=(r:Ref):Ref=>({asset_id:r.asset_id,rel_path:r.rel_path,browse_session:r.browse_session??null});
    $: if(archive!==lastArchive){lastArchive=archive;reset()}
    const unique=(rows:Candidate[])=>{const map=new Map<string,Candidate>();for(const r of rows)if(!map.has(identity(r)))map.set(identity(r),r);return [...map.values()]};
    $: totalUnique=unique(results).length;
    $: visible=unique(results.filter(r=>matches(r,filter)));
    $: displayed=visible.slice(0,page*pageSize);
    $: busy=starting||!!progress&&!progress.done||token!==null&&progress===null;
    $: reviewable=!!progress?.done&&offset>=progress.result_count&&token!==null&&!error;
    $: complete=reviewable;
    $: selectedBytes=unique(results).filter(r=>selected.has(identity(r))).reduce((n,r)=>n+r.size,0);
    $: canRemove=deletionEnabled&&complete&&!importActive&&!deleting&&selected.size>0&&selected.size<=128&&selectedBytes<=512*1024*1024;
    $: if(importActive||busy){confirming=false;trashConfirm=false;purgePlan=null;}
        $: scheduleThumbs(displayed,archive,generation,trashOpen);
    $: if(lastImportActive!==importActive){lastImportActive=importActive;if(!importActive)retryMissing();}
    function reset(){
        generation++;if(timer)clearTimeout(timer);timer=null;if(thumbTimer)clearTimeout(thumbTimer);thumbTimer=null;
        if(token!==null)void invoke('cleanup_cancel',{token}).catch(()=>{});
        token=null;progress=null;results=[];offset=0;error='';starting=false;cancelling=false;page=1;filter='all';selected=new Map();confirming=false;thumbs={};thumbRetry.clear();trashOpen=false;trashItems=[];trashSelection=new Set();trashConfirm=false;purgePlan=null;
    }
    onDestroy(()=>{mounted=false;reset()});
    async function start(){
        if(!archive||busy||deleting)return;reset();starting=true;const run=++generation;
        try{const r=await invoke<{token:number}>('cleanup_start');if(!mounted||run!==generation){void invoke('cleanup_cancel',{token:r.token}).catch(()=>{});return}token=r.token;void poll(run)}
        catch(e){if(run===generation)error=String(e)}finally{if(run===generation)starting=false}
    }
    async function poll(run:number){
        if(!mounted||run!==generation||token===null)return;
        try{const r=await invoke<Poll>('cleanup_poll',{token,offset});if(!mounted||run!==generation)return;
            progress=r.progress;const known=new Set(results.map(key));results=[...results,...r.candidates.filter(x=>!known.has(key(x)))];offset=r.next;
            if(!r.progress.done||offset<r.progress.result_count)timer=setTimeout(()=>void poll(run),offset<r.progress.result_count?50:500);else cancelling=false;
        }catch(e){if(run===generation){error=String(e);cancelling=false;token=null;selected=new Map();if(progress)progress={...progress,done:true,limited:true}}}
    }
    async function cancel(){if(token===null||cancelling)return;cancelling=true;try{await invoke('cleanup_cancel',{token})}catch(e){error=String(e);cancelling=false}}
    function retryMissing(){
        const next={...thumbs};for(const key of Object.keys(next))if(!next[key])delete next[key];
        thumbs=next;thumbRetry.clear();if(thumbTimer)clearTimeout(thumbTimer);thumbTimer=null;
        scheduleThumbs(displayed,archive,generation,trashOpen);
    }
    function failedThumb(id:string,next:Record<string,string|null>){
        const attempts=(thumbRetry.get(id)?.attempts??0)+1;
        thumbRetry.set(id,{attempts,due:Date.now()+[0,350,1000,3000,6000][Math.min(attempts,4)]});
        next[id]=null;
    }
    function brokenThumb(id:string){const next={...thumbs};failedThumb(id,next);thumbs=next;scheduleThumbs(displayed,archive,generation,trashOpen)}
    function eligible(r:Candidate,now:number){const id=identity(r),tryAgain=thumbRetry.get(id);return !thumbs[id]&&(!tryAgain||tryAgain.attempts<4&&tryAgain.due<=now)}
    function scheduleThumbs(rows:Candidate[],path:string|null,run:number,hidden=false){
        if(!mounted||!path||thumbBusy||thumbTimer||hidden)return;
        const now=Date.now(),waiting=rows.filter(r=>!thumbs[identity(r)]&&(thumbRetry.get(identity(r))?.attempts??0)<4);
        if(!waiting.length)return;
        const due=Math.min(...waiting.map(r=>thumbRetry.get(identity(r))?.due??now));
        thumbTimer=setTimeout(()=>{thumbTimer=null;void loadThumbs(rows,path,run)},Math.max(35,due-now));
    }
    async function loadThumbs(rows:Candidate[],path:string,run:number){
        if(!mounted||run!==generation||path!==archive||thumbBusy||trashOpen)return;
        const batch=unique(rows.filter(r=>eligible(r,Date.now()))).slice(0,12);if(!batch.length){scheduleThumbs(displayed,archive,generation,trashOpen);return}
        thumbBusy=true;
        try{
            const response=await invoke<(string|null)[]>('archive_thumbnails',{archivePath:path,entries:batch.map(ref),size:256});
            if(!mounted||run!==generation||path!==archive)return;
            const next={...thumbs};batch.forEach((r,i)=>{const id=identity(r);if(response[i]){next[id]=response[i];thumbRetry.delete(id)}else failedThumb(id,next)});thumbs=next;
        }catch{if(mounted&&run===generation){const next={...thumbs};batch.forEach(r=>failedThumb(identity(r),next));thumbs=next}}
        finally{thumbBusy=false;if(mounted)scheduleThumbs(displayed,archive,generation,trashOpen)}
    }
    function addDragged(id:string){const r=displayed.find(r=>identity(r)===id);if(r&&!selected.has(id))toggle(r)}
    function addTrashDragged(id:string){if(trashItems.some(r=>r.operation_id===id)&&!trashSelection.has(id))toggleTrash(id)}
    function toggle(r:Candidate){if(!reviewable||deleting)return;const next=new Map(selected);const id=identity(r);if(next.has(id))next.delete(id);else if(next.size<128&&unique(results).filter(x=>next.has(identity(x))).reduce((n,x)=>n+x.size,0)+r.size<=512*1024*1024)next.set(id,ref(r));else{removalNotice="За один раз — не более 128 файлов и 512 МБ.";return}selected=next;confirming=false}
    function setFilter(value:string){filter=value;page=1;confirming=false}
    async function removeSelected(){
        if(!confirming||!canRemove||token===null||!archive)return;
        const run=generation,path=archive,scan=token,entries=[...selected.values()];confirming=false;deleting=true;error='';removalNotice='';
        try{
            const r=await invoke<{removed:Ref[];failed:(Ref&{error:string})[];quarantine_path:string}>('cleanup_remove',{archivePath:path,token:scan,entries,confirm:true});
            if(!mounted||run!==generation||archive!==path)return;
            removalNotice='Перемещено: '+r.removed.length+(r.failed.length?' · Не перемещено: '+r.failed.length+' ('+r.failed[0].error+')':'')+(r.removed.length&&r.quarantine_path?' · Корзина iPixly: '+r.quarantine_path:'');
            dispatch('changed');selected=new Map();deleting=false;await start();
        }catch(e){if(mounted&&run===generation){selected=new Map();results=[];progress=null;token=null;error=String(e)+' · Повторите анализ.'}}
        finally{if(mounted&&run===generation)deleting=false}
    }
    async function openTrash(){
        if(!archive||!deletionEnabled||trashBusy)return;
        trashOpen=!trashOpen;trashSelection=new Set();trashConfirm=false;purgePlan=null;
        if(!trashOpen)return;
        const run=generation,path=archive;trashItems=[];trashBusy=true;
        try{const rows=await invoke<TrashItem[]>('cleanup_trash_list',{archivePath:path});if(mounted&&run===generation&&path===archive)trashItems=rows}
        catch(e){if(mounted&&run===generation)error=String(e)}
        finally{trashBusy=false}
    }
    function toggleTrash(id:string){const next=new Set(trashSelection);if(next.has(id))next.delete(id);else if(next.size<128)next.add(id);else{removalNotice="За один раз — не более 128 файлов.";return}trashSelection=next;trashConfirm=false;purgePlan=null}
    async function restoreSelected(){
        if(!trashConfirm||!archive||!trashSelection.size||trashItems.some(x=>x.purge_started&&trashSelection.has(x.operation_id))||trashBusy||deleting||busy||importActive)return;
        const run=generation,path=archive,ids=[...trashSelection];trashConfirm=false;purgePlan=null;trashBusy=true;error='';
        try{
            const r=await invoke<{restored:string[];failed:{operation_id:string;error:string}[]}>('cleanup_restore',{archivePath:path,operationIds:ids,confirm:true});
            if(!mounted||run!==generation||path!==archive)return;
            removalNotice='Восстановлено: '+r.restored.length+(r.failed.length?' · Не восстановлено: '+r.failed.length+' ('+r.failed[0].error+')':'');
            trashSelection=new Set();dispatch('changed');
            trashBusy=false;const previous=token;generation++;if(previous!==null)void invoke("cleanup_cancel",{token:previous}).catch(()=>{});token=null;progress=null;results=[];offset=0;selected=new Map();thumbs={};thumbRetry.clear();trashOpen=false;await openTrash();
        }catch(e){if(mounted&&run===generation){error=String(e);trashSelection=new Set()}}
        finally{trashBusy=false}
    }
    async function preparePurge(){
        if(!archive||!trashSelection.size||trashBusy||importActive||busy)return;
        const path=archive,run=generation;trashBusy=true;trashConfirm=false;purgePlan=null;error='';
        try{const p=await invoke<{token:number;count:number;files:number;bytes:number}>('cleanup_purge_prepare',{archivePath:path,operationIds:[...trashSelection]});
            if(mounted&&run===generation&&archive===path&&!importActive&&!busy)purgePlan=p;
        }catch(e){if(mounted&&run===generation)error=String(e)}finally{trashBusy=false}
    }
    async function purgeSelected(){
        if(!archive||!purgePlan||trashBusy||importActive||busy)return;
        const path=archive,run=generation,plan=purgePlan;purgePlan=null;trashBusy=true;error='';
        try{const r=await invoke<{purged:string[];failed:{operation_id:string;error:string}[];bytes:number}>('cleanup_purge_commit',{archivePath:path,token:plan.token,confirm:true});
            if(mounted&&run===generation&&archive===path){
                removalNotice='Удалено объектов: '+r.purged.length+'. Удалённые данные: '+size(r.bytes)+(r.failed.length?' · Ошибок: '+r.failed.length+' ('+r.failed[0].error+')':'');
                trashSelection=new Set();dispatch('changed');trashItems=await invoke<TrashItem[]>('cleanup_trash_list',{archivePath:path});
            }
        }catch(e){if(mounted&&run===generation)error=String(e)}finally{trashBusy=false}
    }
    const number=(n:number)=>n.toLocaleString('ru-RU');
    const size=(n:number)=>n<1024?number(n)+' Б':n<1024*1024?(n/1024).toFixed(1)+' КБ':(n/(1024*1024)).toFixed(1)+' МБ';
    const reasonText=(r:Candidate)=>r.reason==='duplicate'?'Совпадают размер и SHA-256':r.reason==='small_file'?'Небольшой размер файла, качество не установлено':r.reason==='small_dimensions'?'Небольшое разрешение по метаданным':r.reason==='screenshot_metadata'?'Скриншот по метаданным iPhone':r.reason==='screenshot_hint'?'Возможный скриншот по имени':r.reason==='screenshot_dimensions'?'Возможный скриншот по разрешению':'Возможная нерезкость, требуется просмотр';
</script>
<section class="cleanup-panel" aria-label="Очистка медиатеки">
    <header class="cleanup-head">
        <button class="icon-action" type="button" title={trashOpen?'Назад к анализу':'Назад в медиатеку'} aria-label={trashOpen?'Назад к анализу':'Назад в медиатеку'} disabled={deleting||trashBusy} on:click={()=>{if(trashOpen){trashOpen=false;trashConfirm=false;purgePlan=null;}else dispatch('back')}}>
            <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>
        </button>
        <h1>{trashOpen?'Корзина iPixly':'Очистка медиатеки'}</h1><span class="count">{trashOpen?number(trashItems.length)+' файлов':selected.size?number(selected.size)+' выбрано':number(totalUnique)+' найдено'}</span>
        <div class="spacer"></div>
        {#if !trashOpen}
        {#if deletionEnabled}<button type="button" title="Корзина iPixly" aria-pressed={trashOpen} disabled={trashBusy||deleting} on:click={openTrash}>Корзина iPixly</button>{/if}
        {#if selected.size}<button type="button" class="subtle" disabled={deleting} on:click={()=>{selected=new Map();confirming=false}}>Снять выбор</button>
          <button type="button" class="danger-action" disabled={!canRemove} title={deletionEnabled?'Переместить выбранное в корзину iPixly':'Удаление пока недоступно'} on:click={()=>{confirming=true}}>В корзину iPixly ({selected.size})</button>{/if}
        {#if busy}
            <button type="button" disabled={cancelling||token===null} on:click={cancel}>{cancelling?'Остановка…':'Остановить'}</button>
        {:else}
            <button type="button" class="primary" disabled={!archive||deleting} on:click={start}>{progress?.done?'Повторить анализ':'Начать анализ'}</button>
        {/if}
        {:else}<button type="button" disabled={trashBusy||importActive||busy||!trashSelection.size||trashItems.some(x=>x.purge_started&&trashSelection.has(x.operation_id))} on:click={()=>{trashConfirm=true;purgePlan=null}}>Восстановить ({trashSelection.size})</button>{/if}
    </header>
    {#if !trashOpen}

    {#if progress}
        <div class="progress-row" role="status">
            <span>{progress.cancelled?'Остановлено':progress.done?'Анализ завершён':'Проверяем медиатеку'}</span>
            <progress value={progress.examined} max={Math.max(1,progress.total)} aria-label="Ход анализа"></progress>
            <span>{number(progress.examined)} / {number(progress.total)}</span>
            <button class="icon-action" type="button" title="Подробности анализа" aria-label="Подробности анализа" aria-expanded={details} on:click={()=>details=!details}>ⓘ</button>
        </div>
        {#if details}<div class="notice">Проверено хэшей: {number(progress.hashed)} · качество оценено: {number(progress.decoded)} · файлы недоступны: {number(progress.skipped)} · качество не оценено: {number(progress.decode_skipped)}{#if progress.low_texture!==undefined} · однотонные/без оценки: {number(progress.low_texture)}{/if}{#if progress.not_examined!==undefined} · не проверено: {number(progress.not_examined)}{/if}{#if progress.dimensions_unknown!==undefined} · разрешение неизвестно: {number(progress.dimensions_unknown)}{/if}. {#if progress.limited||progress.cancelled}Результаты частичные.{/if} Отсутствие кандидата не гарантирует качество снимка.</div>{/if}
    {/if}
    {#if importActive||progress&&(progress.limited||progress.cancelled||progress.skipped>0||progress.decode_skipped>0||(progress.low_texture??0)>0||(progress.not_examined??0)>0)}<div class="status-hint">{#if progress&&(progress.limited||progress.cancelled||progress.skipped>0||progress.decode_skipped>0||(progress.low_texture??0)>0||(progress.not_examined??0)>0)}Частичный анализ. {/if}{#if importActive}Завершите импорт или приём по Wi-Fi, чтобы удалить или восстановить файлы.{:else if progress?.cancelled}Найденные фото можно выбрать.{/if}</div>{/if}
    {#if removalNotice}<div class="notice" role="status">{removalNotice}</div>{/if}
    {#if error}<div class="notice"><FriendlyError message={error} fallback="Не удалось завершить действие."/></div>{/if}
    {#if confirming}<div class="notice confirm" role="alert">Переместить {selected.size} файлов в корзину? Их можно восстановить. <button class="subtle" type="button" on:click={()=>confirming=false}>Отмена</button><button type="button" class="danger-action" disabled={!canRemove} on:click={removeSelected}>Подтвердить</button></div>{/if}
    {/if}
    {#if trashOpen}
        <div class="trash-panel" use:dragSelect={{enabled:!trashBusy&&!importActive&&!busy,add:addTrashDragged}}>
            <div class="trash-head"><span>Освободите место окончательным удалением.</span>{#if importActive||busy}<span>Для восстановления завершите очередь и анализ.</span>{/if}</div>
            {#if removalNotice}<div class="notice">{removalNotice}</div>{/if}
            {#if error}<div class="notice"><FriendlyError message={error} fallback="Не удалось завершить действие."/></div>{/if}
            {#if trashConfirm}<div class="notice confirm">Вернуть {trashSelection.size} файлов на прежние места? <button type="button" class="subtle" on:click={()=>trashConfirm=false}>Отмена</button><button type="button" class="primary" disabled={importActive||busy||trashBusy} on:click={restoreSelected}>Подтвердить</button></div>{/if}
            <div class="trash-head">
                <button type="button" disabled={trashBusy||!trashItems.length||trashItems.length>128} on:click={()=>{trashSelection=new Set(trashItems.map(x=>x.operation_id));purgePlan=null;trashConfirm=false}}>Выбрать всё</button>
                <button type="button" class="danger-action" disabled={!trashSelection.size||trashBusy||importActive||busy} on:click={preparePurge}>Удалить навсегда</button>
            </div>
            {#if purgePlan}<div class="notice confirm" role="alert">Удалить навсегда {purgePlan.count} объектов ({purgePlan.files} файлов, {size(purgePlan.bytes)})? Восстановить их будет невозможно.
                <button type="button" on:click={()=>purgePlan=null}>Отмена</button>
                <button type="button" class="danger-action" disabled={trashBusy||busy||importActive} on:click={purgeSelected}>Удалить безвозвратно</button>
            </div>{/if}
            {#if trashItems.length}<div class="trash-list">{#each trashItems as item (item.operation_id)}
                <label data-drag-select={item.operation_id}><input type="checkbox" checked={trashSelection.has(item.operation_id)} disabled={trashBusy} on:change={()=>toggleTrash(item.operation_id)}/><span title={item.rel_path}>{item.rel_path.split('/').pop()}</span><small>{item.purge_started?"Удаление начато · ":""}{size(item.size)}</small></label>
            {/each}</div>{:else}<span class="trash-empty">{trashBusy?'Загрузка…':'Корзина пуста.'}</span>{/if}
        </div>
    {:else}
    <nav class="cleanup-filters" aria-label="Категории">
        {#each categories as value}<button type="button" class:active={filter===value} aria-pressed={filter===value} on:click={()=>setFilter(value)}>{filterLabels[value]} <span>{number(unique(results.filter(r=>matches(r,value))).length)}</span></button>{/each}
    <button type="button" class="subtle" on:click={retryMissing} title="Обновить недоступные превью">↻ Превью</button></nav>
    <div class="cleanup-scroll" use:dragSelect={{enabled:reviewable&&!deleting&&!importActive,add:addDragged}}>
        {#if displayed.length}
            <div class="cleanup-grid">
                {#each displayed as r (key(r))}
                    <article class="card" data-drag-select={identity(r)} class:selected={selected.has(identity(r))}>
                        <button class="photo" type="button" aria-label={'Открыть '+r.rel_path.split('/').pop()} on:click={()=>dispatch('open',ref(r))}>
                            {#if thumbs[identity(r)]}<img src={thumbs[identity(r)]??''} alt={r.rel_path.split('/').pop()} loading="lazy" decoding="async" draggable="false" on:error={()=>brokenThumb(identity(r))}/>
                            {:else}<div class="placeholder"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="10" r="2"/><path d="m4 17 5-5 4 4 3-3 4 4"/></svg><small>{thumbs[identity(r)]===null?((thumbRetry.get(identity(r))?.attempts??0)>=4?'Нет превью':'Загрузка…'):''}</small></div>{/if}
                        </button>
                        <button class="check" type="button" aria-label={'Выбрать '+r.rel_path.split('/').pop()} aria-pressed={selected.has(identity(r))} disabled={!reviewable||deleting} on:click={()=>toggle(r)}>{selected.has(identity(r))?'✓':''}</button>
                        <div class="card-info"><strong title={r.rel_path}>{r.rel_path.split('/').pop()}</strong><small title={reasonText(r)}>{labels[r.reason]} · {size(r.size)}</small></div>
                    </article>
                {/each}
            </div>
            {#if displayed.length<visible.length}<button class="more" on:click={()=>page++}>Показать ещё ({number(visible.length-displayed.length)})</button>{/if}
        {:else}
            <div class="empty"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.3" aria-hidden="true"><path d="M4 8h16M9 8V5h6v3M6 8l1 12h10l1-12M10 12v5M14 12v5"/></svg><strong>{progress?.done?'В этой категории ничего не найдено':'Проверка медиатеки'}</strong><span>{progress?.done?'Выберите другую категорию или повторите анализ.':'Найдите дубликаты и неудачные снимки.'}</span><small>Ничего не удаляется автоматически.</small></div>
        {/if}
        {#if selected.size>0&&selectedBytes>512*1024*1024}<div class="notice">Уменьшите выбор до 512 МБ.</div>{/if}
    {#if selected.size&&!deletionEnabled}<div class="notice">Выбор доступен для просмотра. Удаление в этой версии пока не подключено.</div>{/if}
    </div>
    {/if}
</section>
<style>
.cleanup-panel{height:100%;min-height:0;min-width:0;display:flex;flex-direction:column;color:var(--text-primary)}.cleanup-head{display:flex;align-items:center;gap:8px;padding:5px 10px;min-height:38px;flex:none;flex-wrap:wrap}h1{font-size:17px;line-height:1.15;margin:0;font-weight:650}.count{font-size:12px;color:var(--text-secondary);white-space:nowrap}.spacer{flex:1}button{font:inherit;color:inherit;border:1px solid var(--border);border-radius:6px;background:transparent;padding:5px 10px;font-size:12px;cursor:pointer;white-space:nowrap}button:hover:not(:disabled){background:var(--bg-grid)}button:disabled{opacity:.45;cursor:default}.icon-action{display:grid;place-items:center;width:27px;height:27px;padding:3px}.icon-action svg{width:18px;height:18px}.primary{background:var(--accent-fill);color:white;font-weight:600;border-color:var(--accent-fill)}.primary:hover:not(:disabled){background:var(--accent-fill);filter:brightness(1.07)}.subtle{border-color:transparent;color:var(--text-secondary)}.danger-action{color:var(--danger)}.progress-row{display:flex;align-items:center;gap:8px;min-height:25px;padding:0 12px;flex:none;color:var(--text-secondary);font-size:12px}.progress-row progress{flex:1;min-width:50px;height:5px;accent-color:var(--accent-fill)}.notice{padding:7px 12px;color:var(--text-secondary);font-size:12px;background:var(--bg-secondary);border-block:1px solid var(--border)}.error{color:var(--danger)}.confirm{display:flex;align-items:center;gap:8px}.cleanup-filters{display:flex;align-items:center;gap:3px;flex-wrap:wrap;flex:none;padding:5px 10px 7px}.cleanup-filters button{border-color:transparent;border-radius:7px;color:var(--text-secondary);padding:4px 7px}.cleanup-filters .active{background:var(--bg-grid);color:var(--text-primary);border-color:var(--border)}.cleanup-filters button span{opacity:.7;margin-left:2px}.cleanup-scroll{flex:1;min-height:0;overflow:auto;padding:8px 10px 20px}.cleanup-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(145px,1fr));gap:8px}.card{position:relative;min-width:0;border:1px solid var(--border);border-radius:8px;overflow:hidden;background:var(--bg-secondary)}.card.selected{outline:2px solid var(--accent-fill);outline-offset:-2px}.photo{width:100%;display:block;border:0;border-radius:0;padding:0;aspect-ratio:1;overflow:hidden;background:var(--bg-grid)}.photo img{display:block;width:100%;height:100%;object-fit:cover}.placeholder{height:100%;display:grid;align-content:center;justify-items:center;gap:7px;color:var(--text-secondary)}.placeholder svg{width:30px;height:30px;opacity:.65}.placeholder small{font-size:11px}.check{position:absolute;top:7px;right:7px;border:1px solid white;background:#2228;color:white;border-radius:50%;width:24px;height:24px;padding:0;display:grid;place-items:center;box-shadow:0 1px 4px #0004;font-size:15px}.check[aria-pressed=true]{background:var(--accent-fill)}.card-info{padding:6px 8px;display:grid;gap:3px}.card-info strong,.card-info small{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}.card-info strong{font-size:12px;font-weight:500}.card-info small{font-size:11px;color:var(--text-secondary)}.more{display:block;margin:14px auto}.empty{min-height:220px;display:grid;place-content:center;justify-items:center;gap:7px;text-align:center;color:var(--text-secondary)}.empty svg{width:30px;height:30px;margin-bottom:3px;opacity:.6}.empty strong{font-size:15px;color:var(--text-primary)}.empty span,.empty small{font-size:12px}
.trash-panel{flex:1;min-height:0;overflow:auto;padding:8px 12px;background:var(--bg-secondary);border-block:1px solid var(--border);flex:none}.trash-head{display:flex;gap:8px;align-items:center;flex-wrap:wrap;font-size:12px}.trash-head span,.trash-empty{color:var(--text-secondary);font-size:12px}.trash-list{overflow:auto;display:grid;gap:4px;padding-top:6px}.trash-list label{display:flex;align-items:center;gap:8px;font-size:12px}.trash-list label span{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.trash-list small{color:var(--text-secondary)}
.status-hint{font-size:11px;line-height:1.4;color:var(--text-secondary);padding:1px 12px 4px;flex:none}</style>