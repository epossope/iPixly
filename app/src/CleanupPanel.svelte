<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import {createEventDispatcher,onDestroy,tick} from 'svelte';
    import {dragSelect} from './dragSelect';
    import {invoke} from '@tauri-apps/api/core';
    export let archive:string|null=null;
    export let importActive=false;
    export let wifiPauseAvailable=false;
    export let wifiPausePending=false;
    export let manualPending=false;
    // No mutating confirmation until the parent reports the file-boundary
    // pause settled and all existing archive/queue guards are idle.
    $: transferBlocked=importActive||wifiPauseAvailable||wifiPausePending||manualPending;
    $: wifiPauseAction=wifiPauseAvailable&&!wifiPausePending&&!manualPending;
    $: transferHint=manualPending?'Завершите ручную очередь импорта. Пауза Wi-Fi не завершает очередь USB.':wifiPausePending?'Дождитесь сохранения текущего файла. Wi-Fi приостановится автоматически.':wifiPauseAction?'Приостановите Wi-Fi, чтобы переместить выбранные файлы в корзину.':'Дождитесь окончания импорта или завершите очередь, чтобы удалить или восстановить файлы.';
    function requestWifiPause(){if(wifiPauseAction)dispatch('wifiPause')}
    export let deletionEnabled=false;
    type Reason='duplicate'|'similar_hint'|'small_file'|'small_dimensions'|'blur_hint'|'screenshot_hint'|'screenshot_metadata'|'screenshot_dimensions';
    type Ref={asset_id:number;rel_path:string;browse_session:number|null};
    type Candidate=Ref&{size:number;reason:Reason;group:string|null;score:number|null};
    type Progress={total:number;examined:number;hashed:number;hashed_bytes:number;prefiltered?:number;prefilter_bytes?:number;hash_skipped?:number;similar_checked?:number;similar_comparisons?:number;similar_limited?:boolean;decoded:number;decode_skipped:number;skipped:number;result_count:number;limited:boolean;done:boolean;cancelled:boolean;photos_total?:number;dimensions_checked?:number;dimensions_unknown?:number;low_texture?:number;not_examined?:number};
    type Poll={progress:Progress;candidates:Candidate[];next:number};
    const dispatch=createEventDispatcher();
    let token:number|null=null,progress:Progress|null=null,results:Candidate[]=[],offset=0,starting=false,cancelling=false,error='',generation=0;
    let filter='all',page=1,selected=new Map<string,Ref>(),confirming=false,deleting=false,details=false,removalNotice='',showRemoveBlocked=false;
    type TrashItem={operation_id:string;rel_path:string;size:number;file_count?:number;is_live?:boolean;purge_started:boolean};
    let purgePlan:{token:number;count:number;files:number;bytes:number}|null=null;
    let trashOpen=false,trashItems:TrashItem[]=[],trashSelection=new Set<string>(),trashBusy=false,trashConfirm=false;
    let confirmDialog:HTMLDialogElement,trashThumbs:Record<string,string|null>={},trashThumbBusy=false,trashRevision=0,trashPage=1;
    let trashThumbTimer:ReturnType<typeof setTimeout>|null=null;
    $: trashDisplayed=trashItems.slice(0,trashPage*pageSize);
    $: if(confirmDialog)syncDialog(confirmDialog,confirming||trashConfirm||!!purgePlan);
    function syncDialog(dialog:HTMLDialogElement,open:boolean){if(open&&!dialog.open){dialog.showModal();void tick().then(()=>{if(dialog.open)dialog.querySelector<HTMLElement>('footer button')?.focus()})}else if(!open&&dialog.open)dialog.close()}
    function closeConfirmation(){confirming=false;trashConfirm=false;purgePlan=null}
    function clearTrashPreviews(resetPage=true){trashRevision++;trashThumbs={};if(resetPage)trashPage=1;if(trashThumbTimer)clearTimeout(trashThumbTimer);trashThumbTimer=null}
    function pruneTrashPreviews(){
        trashRevision++;if(trashThumbTimer)clearTimeout(trashThumbTimer);trashThumbTimer=null;
        const keep=new Set(trashItems.filter(x=>!x.purge_started).map(x=>x.operation_id));
        trashThumbs=Object.fromEntries(Object.entries(trashThumbs).filter(([id])=>keep.has(id)));
    }
    $: scheduleTrashThumbs(trashDisplayed,archive,trashRevision,trashOpen&&!trashBusy&&!trashConfirm&&!purgePlan&&!trashSelection.size);
    function scheduleTrashThumbs(rows:TrashItem[],path:string|null,revision:number,allowed:boolean){
        if(!mounted||!path||!allowed||trashThumbBusy||trashThumbTimer)return;
        const ids=rows.filter(x=>!x.purge_started&&!(x.operation_id in trashThumbs)).slice(0,8).map(x=>x.operation_id);
        if(!ids.length)return;
        trashThumbTimer=setTimeout(()=>{trashThumbTimer=null;void loadTrashThumbs(ids,path,revision)},40);
    }
    async function loadTrashThumbs(ids:string[],path:string,revision:number){
        if(!mounted||archive!==path||revision!==trashRevision||!trashOpen||trashBusy||trashConfirm||purgePlan||trashSelection.size||trashThumbBusy)return;
        trashThumbBusy=true;
        try{
            const data=await invoke<(string|null)[]>('cleanup_trash_thumbnails',{archivePath:path,operationIds:ids});
            if(mounted&&archive===path&&revision===trashRevision&&trashOpen){const next={...trashThumbs};ids.forEach((id,i)=>next[id]=data[i]??null);trashThumbs=next;}
        }catch{if(mounted&&revision===trashRevision){const next={...trashThumbs};ids.forEach(id=>next[id]=null);trashThumbs=next;}}
        finally{trashThumbBusy=false;if(mounted)scheduleTrashThumbs(trashDisplayed,archive,trashRevision,trashOpen&&!trashBusy&&!trashConfirm&&!purgePlan&&!trashSelection.size)}
    }
    function refreshTrashPreviews(){clearTrashPreviews(false);scheduleTrashThumbs(trashDisplayed,archive,trashRevision,trashOpen&&!trashBusy&&!trashSelection.size)}
    function closeTrash(){trashOpen=false;trashConfirm=false;purgePlan=null;clearTrashPreviews()}

    const pageSize=60;
    const labels:Record<Reason,string>={duplicate:'Точные копии',similar_hint:'Похожий снимок',small_file:'Небольшие файлы',small_dimensions:'Маленькое разрешение',blur_hint:'Возможная нерезкость',screenshot_hint:'Возможные скриншоты',screenshot_metadata:'Скриншоты iPhone',screenshot_dimensions:'Возможные скриншоты по размеру'};
    type Filter='all'|'duplicate'|'similar'|'quality'|'screenshots';
    const categories:Filter[]=['all','duplicate','similar','quality','screenshots'];
    const filterLabels:Record<Filter,string>={all:'Все',duplicate:'Копии',similar:'Похожие фото',quality:'Качество',screenshots:'Скриншоты'};
    const matches=(r:Candidate,value:string)=>value==='all'||value==='duplicate'&&r.reason==='duplicate'||value==='similar'&&r.reason==='similar_hint'||value==='quality'&&['small_file','small_dimensions','blur_hint'].includes(r.reason)||value==='screenshots'&&r.reason.startsWith('screenshot_');
    let mounted=true,lastArchive=archive,timer:ReturnType<typeof setTimeout>|null=null,thumbTimer:ReturnType<typeof setTimeout>|null=null;
    let thumbs:Record<string,string|null>={},thumbBusy=false; const thumbRetry=new Map<string,{attempts:number;due:number}>(); let lastImportActive=importActive;
    const identity=(r:Ref)=>JSON.stringify([r.asset_id,r.rel_path,r.browse_session??null]);
    const key=(r:Candidate)=>identity(r)+'|'+r.reason;
    const ref=(r:Ref):Ref=>({asset_id:r.asset_id,rel_path:r.rel_path,browse_session:r.browse_session??null});
    $: if(archive!==lastArchive){lastArchive=archive;reset()}
    const unique=(rows:Candidate[])=>{const map=new Map<string,Candidate>();for(const r of rows)if(!map.has(identity(r))||map.get(identity(r))?.reason==='similar_hint'&&r.reason!=='similar_hint')map.set(identity(r),r);return [...map.values()]};
    function exactGroups(rows:Candidate[]){
        const groups=new Map<string,Candidate[]>(),seen=new Set<string>();
        for(const r of rows){if(r.reason!=='duplicate'||!r.group)continue;const groupKey=r.size+':'+r.group;const member=groupKey+'|'+identity(r);if(seen.has(member))continue;seen.add(member);const group=groups.get(groupKey)??[];group.push(r);groups.set(groupKey,group)}
        return groups;
    }
    const duplicateKey=(r:Candidate)=>r.size+':'+(r.group??'');
    function removesLast(next:Map<string,Ref>,groups:Map<string,Candidate[]>){
        return [...groups.values()].some(g=>g.length>0&&g.every(r=>next.has(identity(r))));
    }
    function selectedWithinLimits(next:Map<string,Ref>){
        return next.size<=128&&unique(results).filter(x=>next.has(identity(x))).reduce((n,x)=>n+x.size,0)<=512*1024*1024;
    }
    $: duplicateGroups=exactGroups(results);
    $: totalUnique=unique(results).length;
    $: visible=unique(results.filter(r=>matches(r,filter))).sort((a,b)=>filter==='similar'?(a.group??'').localeCompare(b.group??'',undefined,{numeric:true}):filter==='duplicate'?duplicateKey(a).localeCompare(duplicateKey(b)):0);
    $: displayed=visible.slice(0,page*pageSize);
    $: busy=starting||!!progress&&!progress.done||token!==null&&progress===null;
    $: reviewable=!!progress?.done&&offset>=progress.result_count&&token!==null&&!error;
    $: complete=reviewable;
    $: selectedBytes=unique(results).filter(r=>selected.has(identity(r))).reduce((n,r)=>n+r.size,0);
    $: removeBlocked=!deletionEnabled?'Удаление в этой версии недоступно.':!complete?'Дождитесь окончания анализа.':transferBlocked?(manualPending||wifiPausePending||wifiPauseAction?transferHint+' Выбранные файлы пока не перемещены.':'Импорт ещё не завершён. Дождитесь окончания или завершите очередь. Выбранные файлы пока не перемещены.'):deleting?'Перемещаем выбранные файлы…':selected.size>128||selectedBytes>512*1024*1024?'За один раз — не более 128 файлов и 512 МБ.':removesLast(selected,duplicateGroups)?'Оставьте хотя бы одну копию в каждой группе.':'';
    $: canRemove=selected.size>0&&!removeBlocked;
    // Explain a blocked action without bypassing the native writer/scan gate.
    function requestRemoval(){if(!selected.size||deleting)return;if(canRemove){confirming=true;removalNotice='';showRemoveBlocked=false}else{confirming=false;showRemoveBlocked=true}}
    $: if(transferBlocked||busy){confirming=false;trashConfirm=false;purgePlan=null;}
        $: scheduleThumbs(displayed,archive,generation,trashOpen);
    $: if(lastImportActive!==transferBlocked){lastImportActive=transferBlocked;if(!transferBlocked)retryMissing();}
    function reset(){
        generation++;if(timer)clearTimeout(timer);timer=null;if(thumbTimer)clearTimeout(thumbTimer);thumbTimer=null;
        if(token!==null)void invoke('cleanup_cancel',{token}).catch(()=>{});
        token=null;progress=null;results=[];offset=0;error='';starting=false;cancelling=false;page=1;filter='all';selected=new Map();confirming=false;showRemoveBlocked=false;thumbs={};thumbRetry.clear();trashOpen=false;trashItems=[];trashSelection=new Set();trashConfirm=false;purgePlan=null;clearTrashPreviews();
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
        const batch=unique(rows.filter(r=>eligible(r,Date.now()))).slice(0,8);if(!batch.length){scheduleThumbs(displayed,archive,generation,trashOpen);return}
        thumbBusy=true;
        try{
            const response=await invoke<(string|null)[]>('archive_thumbnails',{archivePath:path,entries:batch.map(ref),size:256});
            if(!mounted||run!==generation||path!==archive)return;
            const next={...thumbs};batch.forEach((r,i)=>{const id=identity(r);if(response[i]){next[id]=response[i];thumbRetry.delete(id)}else failedThumb(id,next)});thumbs=next;
        }catch{if(mounted&&run===generation){const next={...thumbs};batch.forEach(r=>failedThumb(identity(r),next));thumbs=next}}
        finally{thumbBusy=false;if(mounted)scheduleThumbs(displayed,archive,generation,trashOpen)}
    }
    function setDragged(id:string,value:boolean){const r=displayed.find(r=>identity(r)===id);if(r&&selected.has(id)!==value)toggle(r)}
    function setTrashDragged(id:string,value:boolean){if(trashItems.some(r=>r.operation_id===id)&&trashSelection.has(id)!==value)toggleTrash(id)}
    function applySelection(next:Map<string,Ref>){
        confirming=false;
        if(!selectedWithinLimits(next)){removalNotice="За один раз — не более 128 файлов и 512 МБ.";return}
        if(removesLast(next,duplicateGroups)){removalNotice="Оставьте хотя бы одну копию в каждой группе.";return}
        selected=next;confirming=false;removalNotice='';showRemoveBlocked=false;
    }
    function toggle(r:Candidate){
        if(!reviewable||deleting||filter==='similar'||r.reason==='similar_hint')return;
        const next=new Map(selected);const id=identity(r);if(next.has(id))next.delete(id);else next.set(id,ref(r));applySelection(next);
    }
    function keepThis(r:Candidate){
        if(filter!=='duplicate'||!reviewable||deleting)return;
        const group=duplicateGroups.get(duplicateKey(r));if(!group||group.length<2)return;
        const next=new Map(selected);next.delete(identity(r));
        for(const item of group)if(identity(item)!==identity(r))next.set(identity(item),ref(item));
        applySelection(next);
    }
    function setFilter(value:string){if(value==='similar')selected=new Map();filter=value;page=1;confirming=false}
    async function removeSelected(){
        if(!confirming||!canRemove||token===null||!archive)return;
        const run=generation,path=archive,scan=token,entries=[...selected.values()];confirming=false;deleting=true;error='';removalNotice='';
        try{
            const r=await invoke<{removed:Ref[];failed:(Ref&{error:string})[];quarantine_path:string;remaining_results:number|null}>('cleanup_remove',{archivePath:path,token:scan,entries,confirm:true});
            if(!mounted||run!==generation||archive!==path)return;
            removalNotice='Перемещено: '+r.removed.length+(r.failed.length?' · Не перемещено: '+r.failed.length+' ('+r.failed[0].error+')':'');
            const moved=new Set(r.removed.map(identity));
            results=results.filter(x=>!moved.has(identity(x)));
            selected=new Map([...selected].filter(([id])=>!moved.has(id)));
            const keptThumbs={...thumbs};moved.forEach(id=>{delete keptThumbs[id];thumbRetry.delete(id)});thumbs=keptThumbs;
            if(progress&&typeof r.remaining_results==='number'){offset=r.remaining_results;progress={...progress,result_count:r.remaining_results}}
            else{token=null;error='Актуальность анализа не подтверждена. При необходимости повторите анализ.'}
            if(moved.size)dispatch('changed');
        }catch(e){if(mounted&&run===generation){token=null;error=String(e)+' · Проверьте корзину и при необходимости повторите анализ.'}}
        finally{if(mounted&&run===generation)deleting=false}
    }
    async function openTrash(){
        if(!archive||!deletionEnabled||trashBusy)return;
        if(trashOpen){closeTrash();return}
        trashOpen=true;trashSelection=new Set();trashConfirm=false;purgePlan=null;clearTrashPreviews();
        const run=generation,path=archive;trashItems=[];trashBusy=true;
        try{const rows=await invoke<TrashItem[]>('cleanup_trash_list',{archivePath:path});if(mounted&&run===generation&&path===archive)trashItems=rows}
        catch(e){if(mounted&&run===generation)error=String(e)}
        finally{trashBusy=false}
    }
    function toggleTrash(id:string){const next=new Set(trashSelection);if(next.has(id))next.delete(id);else if(next.size<128)next.add(id);else{removalNotice="За один раз — не более 128 файлов.";return}trashSelection=next;trashConfirm=false;purgePlan=null}
    async function restoreSelected(){
        if(!trashConfirm||!archive||!trashSelection.size||trashItems.some(x=>x.purge_started&&trashSelection.has(x.operation_id))||trashBusy||trashThumbBusy||deleting||busy||transferBlocked)return;
        const run=generation,path=archive,ids=[...trashSelection];trashConfirm=false;purgePlan=null;trashBusy=true;error='';
        try{
            const r=await invoke<{restored:string[];failed:{operation_id:string;error:string}[]}>('cleanup_restore',{archivePath:path,operationIds:ids,confirm:true});
            if(!mounted||run!==generation||path!==archive)return;
            removalNotice='Восстановлено: '+r.restored.length+(r.failed.length?' · Не восстановлено: '+r.failed.length+' ('+r.failed[0].error+')':'');
            const restored=new Set(r.restored);
            trashItems=trashItems.filter(x=>!restored.has(x.operation_id));
            trashSelection=new Set([...trashSelection].filter(id=>!restored.has(id)));
            if(restored.size){dispatch('changed');const previous=token;if(previous!==null)void invoke("cleanup_cancel",{token:previous}).catch(()=>{});token=null;error='';progress=null;results=[];offset=0;selected=new Map();thumbs={};thumbRetry.clear();}
            pruneTrashPreviews();
        }catch(e){if(mounted&&run===generation){error=String(e);trashSelection=new Set()}}
        finally{trashBusy=false}
    }
    async function preparePurge(){
        if(!archive||!trashSelection.size||trashBusy||trashThumbBusy||transferBlocked||busy)return;
        const path=archive,run=generation;trashBusy=true;trashConfirm=false;purgePlan=null;error='';
        try{const p=await invoke<{token:number;count:number;files:number;bytes:number}>('cleanup_purge_prepare',{archivePath:path,operationIds:[...trashSelection]});
            if(mounted&&run===generation&&archive===path&&!transferBlocked&&!busy)purgePlan=p;
        }catch(e){if(mounted&&run===generation)error=String(e)}finally{trashBusy=false}
    }
    async function purgeSelected(){
        if(!archive||!purgePlan||trashBusy||trashThumbBusy||transferBlocked||busy)return;
        const path=archive,run=generation,plan=purgePlan;purgePlan=null;trashBusy=true;error='';
        try{const r=await invoke<{purged:string[];failed:{operation_id:string;error:string}[];bytes:number}>('cleanup_purge_commit',{archivePath:path,token:plan.token,confirm:true});
            if(mounted&&run===generation&&archive===path){
                removalNotice='Удалено объектов: '+r.purged.length+'. Удалённые данные: '+size(r.bytes)+(r.failed.length?' · Ошибок: '+r.failed.length+' ('+r.failed[0].error+')':'');
                const purged=new Set(r.purged);trashSelection=new Set([...trashSelection].filter(id=>!purged.has(id)));dispatch('changed');
                const rows=await invoke<TrashItem[]>('cleanup_trash_list',{archivePath:path});if(mounted&&run===generation&&archive===path){trashItems=rows;trashSelection=new Set([...trashSelection].filter(id=>rows.some(x=>x.operation_id===id)));pruneTrashPreviews()}
            }
        }catch(e){if(mounted&&run===generation)error=String(e)}finally{trashBusy=false}
    }
    const number=(n:number)=>n.toLocaleString('ru-RU');
    const size=(n:number)=>n<1024?number(n)+' Б':n<1024*1024?(n/1024).toFixed(1)+' КБ':(n/(1024*1024)).toFixed(1)+' МБ';
    const reasonText=(r:Candidate)=>r.reason==='duplicate'?'Совпадают размер и SHA-256':r.reason==='similar_hint'?'Визуальное сходство, не точная копия. Сравните снимки вручную.':r.reason==='small_file'?'Небольшой размер файла, качество не установлено':r.reason==='small_dimensions'?'Небольшое разрешение по метаданным':r.reason==='screenshot_metadata'?'Скриншот по метаданным iPhone':r.reason==='screenshot_hint'?'Возможный скриншот по имени':r.reason==='screenshot_dimensions'?'Возможный скриншот по разрешению':'Возможная нерезкость, требуется просмотр';
</script>
<section class="cleanup-panel" aria-label="Очистка медиатеки">
    <header class="cleanup-head">
        <button class="icon-action" type="button" title={trashOpen?'Назад к анализу':'Назад в медиатеку'} aria-label={trashOpen?'Назад к анализу':'Назад в медиатеку'} disabled={deleting||trashBusy} on:click={()=>{if(trashOpen)closeTrash();else dispatch('back')}}>
            <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>
        </button>
        <h1>{trashOpen?'Корзина iPixly':'Очистка медиатеки'}</h1><span class="count">{trashOpen?(trashSelection.size?number(trashSelection.size)+' выбрано':number(trashItems.length)+' объектов'):selected.size?number(selected.size)+' выбрано':number(totalUnique)+' найдено'}</span>
        <div class="spacer"></div>
        {#if !trashOpen}
        {#if deletionEnabled}<button type="button" title="Корзина iPixly" aria-pressed={trashOpen} disabled={trashBusy||deleting} on:click={openTrash}>Корзина iPixly</button>{/if}
        {#if selected.size}<button type="button" class="subtle" disabled={deleting} on:click={()=>{selected=new Map();confirming=false}}>Снять выбор</button>
          <button type="button" class="danger-action" disabled={deleting} title={removeBlocked||'Переместить выбранное в корзину iPixly'} on:click={requestRemoval}>В корзину iPixly ({selected.size})</button>{/if}
        {#if busy}
            <button type="button" disabled={cancelling||token===null} on:click={cancel}>{cancelling?'Остановка…':'Остановить'}</button>
        {:else}
            <button type="button" class="primary" disabled={!archive||deleting} on:click={start}>{progress?.done?'Повторить анализ':'Начать анализ'}</button>
        {/if}
        {:else}<button type="button" disabled={trashBusy||transferBlocked||busy||!trashSelection.size||trashItems.some(x=>x.purge_started&&trashSelection.has(x.operation_id))} on:click={()=>{trashConfirm=true;purgePlan=null}}>Восстановить ({trashSelection.size})</button>{/if}
    </header>
    {#if !trashOpen}

    {#if progress}
        <div class="progress-row" role="status">
            <span>{progress.cancelled?'Остановлено':progress.done?'Анализ завершён':'Проверяем медиатеку'}</span>
            <progress value={progress.examined} max={Math.max(1,progress.total)} aria-label="Ход анализа"></progress>
            <span>{number(progress.examined)} / {number(progress.total)}</span>
            <button class="icon-action" type="button" title="Подробности анализа" aria-label="Подробности анализа" aria-expanded={details} on:click={()=>details=!details}>ⓘ</button>
        </div>
        {#if details}<div class="notice">Проверено хэшей: {number(progress.hashed)}{#if progress.prefiltered!==undefined} · Быстро проверено: {number(progress.prefiltered)}{/if}{#if (progress.hash_skipped??0)>0} · Точное сравнение недоступно: {number(progress.hash_skipped??0)}{/if}{#if progress.similar_checked!==undefined} · Отпечатки фото: {number(progress.similar_checked)}{/if}{#if progress.similar_limited} · Поиск похожих ограничен{/if} · качество оценено: {number(progress.decoded)} · файлы недоступны: {number(progress.skipped)} · качество не оценено: {number(progress.decode_skipped)}{#if progress.low_texture!==undefined} · однотонные/без оценки: {number(progress.low_texture)}{/if}{#if progress.not_examined!==undefined} · не проверено: {number(progress.not_examined)}{/if}{#if progress.dimensions_unknown!==undefined} · разрешение неизвестно: {number(progress.dimensions_unknown)}{/if}. {#if progress.limited||progress.cancelled}Результаты частичные.{/if} Отсутствие кандидата не гарантирует качество снимка.</div>{/if}
    {/if}
    {#if transferBlocked||progress&&(progress.limited||progress.cancelled||progress.skipped>0||progress.decode_skipped>0||(progress.low_texture??0)>0||(progress.not_examined??0)>0)}<div class="status-hint">{#if progress&&(progress.limited||progress.cancelled||progress.skipped>0||progress.decode_skipped>0||(progress.low_texture??0)>0||(progress.not_examined??0)>0)}Частичный анализ. {/if}{#if transferBlocked}{transferHint} {#if wifiPauseAction}<button type="button" class="subtle queue-link wifi-pause-action" on:click={requestWifiPause}>Приостановить Wi-Fi</button>{:else if !wifiPausePending}<button type="button" class="subtle queue-link" on:click={()=>dispatch('queue')} title="При переходе анализ и выбор нужно будет повторить">Открыть очередь</button>{/if}{:else if progress?.cancelled}Найденные фото можно выбрать.{/if}</div>{/if}
    {#if showRemoveBlocked&&selected.size&&removeBlocked}<div class="notice" role="status">{removeBlocked}</div>{/if}
    {#if removalNotice}<div class="notice" role="status">{removalNotice}</div>{/if}
    {#if error}<div class="notice"><FriendlyError message={error} fallback="Не удалось завершить действие."/></div>{/if}

    {/if}
    {#if trashOpen}
        <div class="trash-panel" use:dragSelect={{enabled:!trashBusy,isSelected:id=>trashSelection.has(id),setSelected:setTrashDragged}}>
            <div class="trash-head"><span>Освободите место окончательным удалением.</span>{#if transferBlocked}<span>{transferHint}</span>{#if wifiPauseAction}<button type="button" class="subtle wifi-pause-action" on:click={requestWifiPause}>Приостановить Wi-Fi</button>{:else if !wifiPausePending}<button type="button" class="subtle queue-link" on:click={()=>dispatch('queue')}>Открыть очередь</button>{/if}{:else if busy}<span>Для восстановления дождитесь окончания анализа.</span>{/if}</div>
            {#if removalNotice}<div class="notice">{removalNotice}</div>{/if}
            {#if error}<div class="notice"><FriendlyError message={error} fallback="Не удалось завершить действие."/></div>{/if}

            <div class="trash-head">
                <button type="button" disabled={trashBusy||!trashItems.length||trashItems.length>128} on:click={()=>{trashSelection=new Set(trashItems.map(x=>x.operation_id));purgePlan=null;trashConfirm=false}}>Выбрать всё</button>
                <button type="button" class="danger-action" disabled={!trashSelection.size||trashBusy||trashThumbBusy||transferBlocked||busy} on:click={preparePurge}>Удалить навсегда</button>
            </div>

            {#if trashThumbBusy&&trashSelection.size}<span class="trash-empty">Дождитесь загрузки текущих миниатюр.</span>{/if}
            {#if trashItems.length}<div class="trash-grid cleanup-grid">{#each trashDisplayed as item (item.operation_id)}
                <article class="card trash-card" data-drag-select={item.operation_id} class:selected={trashSelection.has(item.operation_id)} title={item.rel_path}>
                    <button type="button" class="photo" aria-label={'Выбрать '+item.rel_path.split('/').pop()} aria-pressed={trashSelection.has(item.operation_id)} disabled={trashBusy} on:click={()=>toggleTrash(item.operation_id)}>
                      {#if trashThumbs[item.operation_id]}<img src={trashThumbs[item.operation_id]??''} alt="" loading="lazy" decoding="async" draggable="false"/>
                      {:else}<div class="placeholder"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="10" r="2"/><path d="m4 17 5-5 4 4 3-3 4 4"/></svg><small>{item.purge_started?'Удаление начато':trashThumbs[item.operation_id]===null?'Нет превью':'Фото'}</small></div>{/if}
                    </button>
                    <button class="check media-select-check" type="button" aria-label={'Выбрать '+item.rel_path.split('/').pop()} aria-pressed={trashSelection.has(item.operation_id)} disabled={trashBusy} on:click={()=>toggleTrash(item.operation_id)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 12 4 4 8-8"/></svg></button>
                    <div class="trash-caption"><small>{item.is_live?'LIVE · ':''}{size(item.size)}</small></div>
                </article>
            {/each}</div>{#if trashDisplayed.length<trashItems.length}<button class="more" on:click={()=>trashPage++}>Показать ещё ({number(trashItems.length-trashDisplayed.length)})</button>{/if}<button class="subtle" disabled={trashBusy||!!trashSelection.size} on:click={refreshTrashPreviews}>↻ Превью</button>{:else}<span class="trash-empty">{trashBusy?'Загрузка…':'Корзина пуста.'}</span>{/if}
        </div>
    {:else}
    <nav class="cleanup-filters" aria-label="Категории">
        {#each categories as value}<button type="button" class:active={filter===value} aria-pressed={filter===value} on:click={()=>setFilter(value)}>{filterLabels[value]} <span>{number(unique(results.filter(r=>matches(r,value))).length)}</span></button>{/each}
    <button type="button" class="subtle" on:click={retryMissing} title="Обновить недоступные превью">↻ Превью</button></nav>
    {#if filter==='duplicate'}<div class="status-hint">Одинаковое содержимое подтверждено SHA-256. Оставьте один файл в каждой группе; остальные можно переместить в корзину.</div>{/if}
    {#if filter==='similar'}<div class="status-hint">Похожие фото не являются точными копиями. Откройте и сравните снимки. Из этой категории ничего не удаляется.</div>{/if}
    <div class="cleanup-scroll" use:dragSelect={{enabled:filter!=='similar'&&reviewable&&!deleting,isSelected:id=>selected.has(id),setSelected:setDragged}}>
        {#if displayed.length}
            <div class="cleanup-grid">
                {#each displayed as r,i (key(r))}
                    {#if filter==='duplicate'&&(i===0||duplicateKey(displayed[i-1])!==duplicateKey(r))}
                        <div class="duplicate-group-title"><strong>Точные копии</strong><small>{(duplicateGroups.get(duplicateKey(r))?.length??0)===1?'Копия сохранена':'Файлов: '+(duplicateGroups.get(duplicateKey(r))?.length??0)+' · '+size(r.size)+' каждый'}</small></div>
                    {/if}
                    <article class="card" data-drag-select={r.reason==='similar_hint'?undefined:identity(r)} class:selected={selected.has(identity(r))}>
                        <button class="photo" type="button" aria-label={'Открыть '+r.rel_path.split('/').pop()} on:click={()=>dispatch('open',ref(r))}>
                            {#if thumbs[identity(r)]}<img src={thumbs[identity(r)]??''} alt={r.rel_path.split('/').pop()} loading="lazy" decoding="async" draggable="false" on:error={()=>brokenThumb(identity(r))}/>
                            {:else}<div class="placeholder"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="10" r="2"/><path d="m4 17 5-5 4 4 3-3 4 4"/></svg><small>{thumbs[identity(r)]===null?((thumbRetry.get(identity(r))?.attempts??0)>=4?'Нет превью':'Загрузка…'):''}</small></div>{/if}
                        </button>
                        {#if r.reason!=='similar_hint'}<button class="check media-select-check" type="button" aria-label={'Выбрать '+r.rel_path.split('/').pop()} aria-pressed={selected.has(identity(r))} disabled={!reviewable||deleting} on:click={()=>toggle(r)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 12 4 4 8-8"/></svg></button>{/if}
                        <div class="card-info"><strong title={r.rel_path}>{r.rel_path.split('/').pop()}</strong><small title={reasonText(r)}>{labels[r.reason]} · {size(r.size)}{#if r.reason==='similar_hint'&&r.group} · Группа {Number(r.group.slice(8))+1}{/if}</small>{#if filter==='duplicate'}<small class="duplicate-path" title={r.rel_path}>{r.rel_path}</small><button type="button" class="keep-copy subtle" disabled={!reviewable||deleting||(duplicateGroups.get(duplicateKey(r))?.length??0)<2} on:click={()=>keepThis(r)}>Оставить этот</button>{/if}</div>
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
    <dialog bind:this={confirmDialog} class="cleanup-dialog" aria-labelledby="cleanup-dialog-title" on:cancel|preventDefault={closeConfirmation}>
      {#if confirming}<div class="confirm"><h2 id="cleanup-dialog-title">Переместить в корзину?</h2><p>{selected.size} файлов · {size(selectedBytes)}. Их можно восстановить.</p><footer><button type="button" class="subtle" on:click={closeConfirmation}>Отмена</button><button type="button" class="danger-action" disabled={!canRemove} on:click={removeSelected}>Подтвердить</button></footer></div>
      {:else if trashConfirm}<div class="confirm"><h2 id="cleanup-dialog-title">Восстановить файлы?</h2><p>{trashSelection.size} объектов вернутся на прежние места.</p><footer><button type="button" class="subtle" on:click={closeConfirmation}>Отмена</button><button type="button" class="primary" disabled={transferBlocked||busy||trashBusy||trashThumbBusy} on:click={restoreSelected}>Подтвердить</button></footer></div>
      {:else if purgePlan}<div class="confirm"><h2 id="cleanup-dialog-title">Удалить навсегда?</h2><p>{purgePlan.count} объектов ({purgePlan.files} файлов, {size(purgePlan.bytes)}). Восстановить их будет невозможно.</p><footer><button type="button" class="subtle" on:click={closeConfirmation}>Отмена</button><button type="button" class="danger-action" disabled={trashBusy||trashThumbBusy||busy||transferBlocked} on:click={purgeSelected}>Удалить безвозвратно</button></footer></div>{/if}
    </dialog>
</section>
<style>
.cleanup-panel{height:100%;min-height:0;min-width:0;display:flex;flex-direction:column;color:var(--text-primary)}.cleanup-head{display:flex;align-items:center;gap:8px;padding:5px 10px;min-height:38px;flex:none;flex-wrap:wrap}h1{font-size:17px;line-height:1.15;margin:0;font-weight:650}.count{font-size:12px;color:var(--text-secondary);white-space:nowrap}.spacer{flex:1}button{font:inherit;color:inherit;border:1px solid var(--border);border-radius:6px;background:transparent;padding:5px 10px;font-size:12px;cursor:pointer;white-space:nowrap}button:hover:not(:disabled){background:var(--bg-grid)}button:disabled{opacity:.45;cursor:default}.icon-action{display:grid;place-items:center;width:27px;height:27px;padding:3px}.icon-action svg{width:18px;height:18px}.primary{background:var(--accent-fill);color:white;font-weight:600;border-color:var(--accent-fill)}.primary:hover:not(:disabled){background:var(--accent-fill);filter:brightness(1.07)}.subtle{border-color:transparent;color:var(--text-secondary)}.danger-action{color:var(--danger)}.progress-row{display:flex;align-items:center;gap:8px;min-height:25px;padding:0 12px;flex:none;color:var(--text-secondary);font-size:12px}.progress-row progress{flex:1;min-width:50px;height:5px;accent-color:var(--accent-fill)}.notice{padding:7px 12px;color:var(--text-secondary);font-size:12px;background:var(--bg-secondary);border-block:1px solid var(--border)}.error{color:var(--danger)}.cleanup-dialog{position:fixed;inset:0;margin:auto;box-sizing:border-box;width:min(360px,calc(100% - 36px));border:1px solid var(--border);border-radius:14px;padding:18px;background:var(--bg-secondary);color:var(--text-primary);box-shadow:0 16px 44px #0004}.cleanup-dialog::backdrop{background:#0005;backdrop-filter:blur(3px)}.confirm h2{font-size:16px;margin:0 0 8px;font-weight:650}.confirm p{font-size:13px;line-height:1.45;color:var(--text-secondary);margin:0 0 17px}.confirm footer{display:flex;justify-content:flex-end;gap:8px}.confirm footer button{padding:7px 12px}.confirm footer .danger-action{border-color:var(--danger)}.cleanup-filters{display:flex;align-items:center;gap:3px;flex-wrap:wrap;flex:none;padding:5px 10px 7px}.cleanup-filters button{border-color:transparent;border-radius:7px;color:var(--text-secondary);padding:4px 7px}.cleanup-filters .active{background:var(--bg-grid);color:var(--text-primary);border-color:var(--border)}.cleanup-filters button span{opacity:.7;margin-left:2px}.cleanup-scroll{flex:1;min-height:0;overflow:auto;padding:8px 10px 20px}.cleanup-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(145px,1fr));gap:8px}.card{position:relative;min-width:0;border:1px solid var(--border);border-radius:8px;overflow:hidden;background:var(--bg-secondary)}.card.selected{outline:2px solid var(--accent-fill);outline-offset:-2px}.photo{width:100%;display:block;border:0;border-radius:0;padding:0;aspect-ratio:1;overflow:hidden;background:var(--bg-grid)}.photo img{display:block;width:100%;height:100%;object-fit:cover}.placeholder{height:100%;display:grid;align-content:center;justify-items:center;gap:7px;color:var(--text-secondary)}.placeholder svg{width:30px;height:30px;opacity:.65}.placeholder small{font-size:11px}.card-info{padding:6px 8px;display:grid;gap:3px}.card-info strong,.card-info small{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}.card-info strong{font-size:12px;font-weight:500}.card-info small{font-size:11px;color:var(--text-secondary)}.more{display:block;margin:14px auto}.empty{min-height:220px;display:grid;place-content:center;justify-items:center;gap:7px;text-align:center;color:var(--text-secondary)}.empty svg{width:30px;height:30px;margin-bottom:3px;opacity:.6}.empty strong{font-size:15px;color:var(--text-primary)}.empty span,.empty small{font-size:12px}
.trash-panel{flex:1;min-height:0;overflow:auto;padding:8px 12px;background:var(--bg-secondary);border-block:1px solid var(--border)}.trash-head{display:flex;gap:8px;align-items:center;flex-wrap:wrap;font-size:12px}.trash-head span,.trash-empty{color:var(--text-secondary);font-size:12px}.trash-grid{margin:10px 0}.trash-caption{padding:4px 8px;text-align:right;color:var(--text-secondary);font-size:11px}.trash-caption small{font-size:inherit}
.duplicate-group-title{grid-column:1/-1;display:flex;align-items:center;gap:8px;padding:7px 2px 0;color:var(--text-primary);font-size:13px}.duplicate-group-title small{font-size:11px;font-weight:400;color:var(--text-secondary)}.duplicate-path{font-size:10px;opacity:.8}.keep-copy{justify-self:start;padding:3px 0;font-size:11px;color:var(--text-secondary)}.queue-link{padding:2px 6px;font-size:11px;color:var(--text-primary);border-color:var(--border);margin-left:4px}.status-hint{font-size:11px;line-height:1.4;color:var(--text-secondary);padding:1px 12px 4px;flex:none}</style>