<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import {createEventDispatcher,onMount,onDestroy} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import QueueToggle from './QueueToggle.svelte';
    import {bytesLabel,stateLabel,sourceLabel,friendlyError,queueProgress,queueMediaProgress,statusLabel,type QueueSummary,type RuntimeProgress,type QueueJob,type QueueRate,type Preparation,type QueueAction} from './queueStatus';
    export let summary:QueueSummary|null=null;
    export let runtime:RuntimeProgress|null=null;
    export let preparation:Preparation|null=null;
    export let rate:QueueRate|null=null;
    export let jobs:QueueJob[]=[];
    export let compact=false;
    export let manual=false;
    export let unified=false;
    export let activityLabel='';
    export let source:'all'|'usb'|'wifi'|'icloud'='all';
    const sources = [
        {key:'all', label:'Все'}, {key:'usb', label:'USB'},
        {key:'wifi', label:'Wi-Fi'}, {key:'icloud', label:'iCloud'}
    ] as const;
    let scopedSummary:QueueSummary|null=null;
    let paged=false, loadingMore=false;
    $: presentedSummary=unified&&source!=='all'?scopedSummary:summary;
    $: presentedRuntime=unified&&source!=='all'?null:runtime;
    export let toggleAction:QueueAction='none';
    export let toggleBusy=false;
    export let toggleDisabled=false;
    export let controlError='';
    export let refreshKey=0;
    export let cancelAvailable=false;
    export let cancelDisabled=false;
    export let cancelBusy=false;
    export let cancelReason='Отменить оставшиеся задания очереди';
    export let retryingIds:number[]=[];
    const dispatch=createEventDispatcher();
    const n=(v:number)=>v.toLocaleString('ru-RU');
    const basename=(p:string)=>p.split(/[\\/]/).pop()??p;
    const fmtDate=(d:string|undefined)=>{if(!d)return '';const parsed=new Date(d.replace(' ','T')+(d.includes('Z')?'':'Z'));return Number.isNaN(parsed.getTime())?'':parsed.toLocaleString('ru-RU',{day:'numeric',month:'short',hour:'2-digit',minute:'2-digit'})};

    $: state=activityLabel||(presentedSummary?statusLabel(presentedSummary,presentedRuntime,preparation):preparation?.active?'Подготовка очереди':runtime?.paused?'На паузе':runtime?.running?'Выполняется импорт':'Очередь');
    $: progress=queueProgress(presentedSummary,presentedRuntime);
    $: media=queueMediaProgress(presentedSummary);
    $: displayed=media?.exact?{done:media.done,total:media.objects,percent:media.percent}:progress;
    $: progressValue=displayed.done;
    $: progressMax=Math.max(displayed.total,1);
    $: percent=displayed.percent;
    $: miniVisible=!!preparation?.active||!!(summary?.total??runtime?.total)||!!runtime?.running||toggleBusy||!!controlError;
    $: counts=presentedSummary?[
        {label:'Ожидают',value:presentedSummary.discovered+presentedSummary.queued,kind:'queued'},
        {label:'Копируются',value:presentedSummary.copying,kind:'copying'},
        {label:'Проверяются',value:presentedSummary.verifying,kind:'verifying'},
        {label:'Готово',value:presentedSummary.done,kind:'done'},
        {label:'На паузе',value:presentedSummary.paused,kind:'paused'},
        {label:'Ошибки',value:presentedSummary.error,kind:'error'},
        {label:'Недоступны',value:presentedSummary.source_unavailable,kind:'source_unavailable'}
    ]:[];
    let filter:'all'|'active'|'problems'|'done'|'history'|'all_imports'='all';
    const filterOptions:{key:typeof filter;label:string}[]=[{key:'all',label:'Все'},{key:'active',label:'В работе'},{key:'problems',label:'Проблемы'},{key:'done',label:'Готово'},{key:'history',label:'История'},{key:'all_imports',label:'Все импорты'}];
    let expandedId:number|null=null;
    let pageJobs:QueueJob[]|null=null,pageNext:number|null=null,pageBusy=false,pageError='',archiveBusy=false,localRetrying:number[]=[],archiveNote='',confirmArchive=false,generation=0;
    let seenRefresh=refreshKey;
    $: if(refreshKey!==seenRefresh){seenRefresh=refreshKey;if(!compact){paged=false;void loadPage(filter)}}
    onMount(()=>{
        if(!unified||compact)return;
        void loadPage(filter);
        const timer=setInterval(()=>{
            if(!pageBusy&&!paged)void loadPage(filter,null,true);
        },2500);
        return ()=>clearInterval(timer);
    });
    onDestroy(()=>generation++);
    async function loadPage(next:typeof filter,before:number|null=null,background=false){
        const token=++generation,selectedSource=source;
        pageBusy=true;loadingMore=before!==null;
        if(!background)pageError='';
        try{
            const combined=unified||!manual||next==='history'||next==='all_imports';
            const args={filter:next==='all_imports'?'all':next,before,source:unified?selectedSource:undefined};
            const [page,filteredSummary]=await Promise.all([
                invoke<{jobs:QueueJob[];next:number|null}>(combined?'get_jobs_page':'get_manual_jobs_page',args),
                unified&&selectedSource!=='all'?invoke<QueueSummary>('get_queue_summary',{source:selectedSource}):null,
            ]);
            if(token!==generation||selectedSource!==source)return;
            const previous=pageJobs??[];
            const existing=new Set(previous.map(j=>j.id));
            pageJobs=before===null?page.jobs:[...previous,...page.jobs.filter(j=>!existing.has(j.id))];
            if(before!==null)paged=true;
            pageNext=page.next;scopedSummary=filteredSummary;pageError='';
        }catch(e){
            if(token===generation&&(!background||!pageJobs))pageError=String(e);
        }finally{
            if(token===generation){pageBusy=false;loadingMore=false;}
        }
    }
    function chooseSource(next:typeof source){
        if(source===next)return;
        source=next;scopedSummary=null;
        chooseFilter('all');
    }
    async function archiveDone(){
        if(archiveBusy||!summary?.done||!confirmArchive)return;
        archiveBusy=true;archiveNote='';pageError='';confirmArchive=false;
        try{const n=await invoke<number>(manual?'archive_completed_manual_jobs':'archive_completed_jobs');archiveNote='Перенесено в историю: '+n.toLocaleString('ru-RU')+'. Остальные записи сохранены.';dispatch('changed');chooseFilter(summary.error||summary.source_unavailable?'problems':'all')}
        catch(e){pageError=String(e)}finally{archiveBusy=false}
    }
    $: visibleJobs=pageJobs??(unified&&source!=='all'?[]:jobs).filter(j=>filter==='all'||filter==='all_imports'||filter==='active'&&['discovered','queued','copying','verifying','paused'].includes(j.state)||filter==='problems'&&['error','source_unavailable'].includes(j.state)||filter==='done'&&j.state==='done');
    $: if(expandedId!==null&&!visibleJobs.some(j=>j.id===expandedId))expandedId=null;
    function chooseFilter(next:typeof filter){filter=next;expandedId=null;pageJobs=null;pageNext=null;paged=false;void loadPage(next)}
    async function retry(id:number){
        if(id<=0||filter==="history"||filter==='all_imports'||localRetrying.includes(id)||retryingIds.includes(id))return;
        localRetrying=[...localRetrying,id];pageError='';
        try{await invoke('retry_job',{id});dispatch('changed');void loadPage(filter)}catch(e){pageError=String(e)}finally{localRetrying=localRetrying.filter(x=>x!==id)}
    }
    function toggleDetails(id:number){expandedId=expandedId===id?null:id}
</script>
{#if compact}
    <div class="queue-mini" aria-label="Очередь импорта">
            <button type="button" class="mini-title" on:click={()=>dispatch('open')} title="Открыть очередь" aria-label="Открыть очередь">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 6h14M5 11h14M5 16h8"/><path d="m16 16 2 2 4-4"/></svg><strong>{manual?'USB / ПК':'Очередь'}</strong>
            </button>
            <div class="mini-progress" role="status">
                <span class="mini-state" title={state}><i class:problem={!!(summary?.error||summary?.source_unavailable)} class:complete={state==="Готово"} class:paused={state==='На паузе'||runtime?.paused} class:working={!!activityLabel||!!runtime?.running&&!runtime?.paused}></i><span>{state==="Очередь пуста"?"Пусто":state==="Очередь"?"Нет данных":state}</span></span>
                {#if !unified}<QueueToggle action={toggleAction} busy={toggleBusy} disabled={toggleDisabled} alwaysVisible on:toggle={e=>dispatch("toggle",e.detail)}/>{#if cancelAvailable||cancelBusy}<button type="button" class="queue-cancel" aria-label="Отменить очередь" title={cancelReason} disabled={cancelDisabled||cancelBusy} on:click={()=>dispatch("cancel")}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m7 7 10 10M17 7 7 17"/></svg></button>{/if}
                {/if}
                {#if miniVisible&&(!activityLabel||media?.exact)}
                {#if preparation?.active}
                    <progress aria-label="Подготовка очереди" max={Math.max(preparation.total,1)} value={preparation.prepared}></progress>
                    <span class="mini-count">{n(preparation.prepared)} / {n(preparation.total)} файлов</span>
                {:else}
                    <progress aria-label={media?.exact?'Объекты с готовыми заданиями':summary?'Готовые записи очереди':'Обработанные записи сессии'} max={progressMax} value={progressValue}></progress>
                    <span class="mini-count" title={media?.exact?`${n(progress.done)} из ${n(progress.total)} файлов · только текущие задания`:undefined}>{n(progressValue)} / {n(displayed.total)} {media?.exact?'объектов':'файлов'}</span>
                    {#if summary}<small>{percent}%</small>{/if}
                {/if}
                {/if}
            </div>
            {#if controlError}<details class="mini-error" data-tauri-drag-region="false"><summary title={controlError}>Ошибка</summary><p role="alert">{controlError}</p></details>{/if}
        </div>
{:else}
<div class="queue-panel">
    <header class="queue-heading"><h1>{manual?'Ручная очередь':'Очередь импорта'}</h1><div class="queue-heading-actions"><span class="queue-status" class:paused={state==='На паузе'}>{state}</span>{#if cancelAvailable||cancelBusy}<button type="button" class="queue-cancel" aria-label="Отменить очередь" title={cancelReason} disabled={cancelDisabled||cancelBusy} on:click={()=>dispatch("cancel")}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m7 7 10 10M17 7 7 17"/></svg></button>{/if}</div></header>
    {#if unified}
        <nav class="source-tabs filters" aria-label="Источник импорта">
            {#each sources as option}
                <button type="button" class:active={source===option.key} aria-pressed={source===option.key} on:click={()=>chooseSource(option.key)}>{option.label}</button>
            {/each}
        </nav>
        <slot name="controls" {source}/>
    {/if}
    {#if controlError}<FriendlyError message={controlError} fallback="Не удалось изменить очередь."/>{/if}
    {#if preparation?.active}
        <section class="queue-card preparation" role="status"><div class="card-title"><strong>Подготовка файлов</strong><span>{n(preparation.prepared)} / {n(preparation.total)} файлов</span></div><progress aria-label="Подготовка" max={Math.max(preparation.total,1)} value={preparation.prepared}></progress><p>{preparation.committed?'Записи сохранены.':'Файлы ещё не копируются.'}</p></section>
    {/if}
    {#if presentedSummary}
        {@const summary=presentedSummary}
        <section class="queue-card total-card">
            {#if media&&!media.exact&&media.objects>0}<p class="object-count-note"><b>Подтверждено объектов: {n(media.objects)}</b> · заданий по ним готово: {n(media.done)}. Ещё {n(media.unknownFiles)} файлов без подтверждённой связи; общий счётчик объектов неизвестен.</p>{/if}
            <div class="card-title"><div class="total-count" title={media?.exact?'Завершены все текущие задания по объекту. Это не доказательство, что все возможные ресурсы источника уже в очереди.':'Счётчик оригинальных файлов: Live Photo обычно состоит из фото и видео'}><span class="caption">{media?.exact?'Объекты с готовыми заданиями':'Файлов готово'}</span><strong class="big">{n(displayed.done)} <span>из {n(displayed.total)}</span></strong></div><span class="big-percent">{percent}%</span></div>
            <progress aria-label={media?.exact?'Объекты с готовыми заданиями':summary?'Готовые записи очереди':'Обработанные записи сессии'} max={progressMax} value={progressValue}></progress>
            {#if media?.exact}<p class="object-count-note">Файлов готово: {n(summary.done)} из {n(summary.total)}. Учтены только текущие задания, Live Photo с подтверждённой связью — один объект.</p>
            {:else if !media?.objects}<p class="object-count-note">Объекты в очереди: неизвестно. Live Photo может состоять из двух файлов. Прогресс показан по отдельным файлам.</p>{/if}<div class="bytes-line"><span>Проверено {bytesLabel(summary.verified_bytes)} из {bytesLabel(summary.known_total_bytes)}{summary.unknown_sizes?' известного объёма':''}</span>{#if summary.unknown_sizes}<span>Без размера: {n(summary.unknown_sizes)}</span>{/if}</div>
            <div class="queue-states" aria-label="Состояния файлов">
                {#each counts as entry}
                    <div class="state-card" class:empty={entry.value===0}><span class={'state-dot '+entry.kind}></span><span>{entry.label}</span><strong>{n(entry.value)}</strong></div>
                {/each}
            </div>
            {#if rate&&(!unified||source==='all')}<p class="rate">{Math.round(rate.filesPerMinute).toLocaleString('ru-RU')} файлов/мин · {bytesLabel(rate.verifiedBytesPerSecond)}/с в среднем</p>{/if}
            {#if summary.done>0&&(!unified||source==='all')}<div class="finish-actions"><button class="retry-button" type="button" disabled={archiveBusy||!!preparation?.active||summary.copying+summary.verifying>0||(!runtime?.paused&&summary.queued+summary.discovered>0)} on:click={()=>confirmArchive=!confirmArchive}>В историю ({n(summary.done)})</button>{#if confirmArchive}<p>Убрать готовые файлы из очереди? Оригиналы останутся в архиве.</p><button class="retry-button" type="button" disabled={archiveBusy||!!preparation?.active||summary.copying+summary.verifying>0||(!runtime?.paused&&summary.queued+summary.discovered>0)} on:click={archiveDone}>Подтвердить</button><button class="retry-button" type="button" on:click={()=>confirmArchive=false}>Отмена</button>{/if}</div>{/if}
            {#if summary.error||summary.source_unavailable}<button class="retry-button" type="button" on:click={()=>chooseFilter('problems')}>Файлы с ошибками ({n(summary.error+summary.source_unavailable)})</button>{/if}
            {#if archiveNote}<p role="status">{archiveNote}</p>{/if}
            {#if summary.archived_done||summary.archived_cancelled||summary.archived_errors}<p>Записи файлов в истории: {n(summary.archived_done??0)} готово{#if summary.archived_cancelled} · {n(summary.archived_cancelled)} отменено{/if}{#if summary.archived_errors} · {n(summary.archived_errors)} с ошибками/недоступно{/if}</p>{/if}
            {#if !unified&&(summary.paused||summary.source_unavailable)}<p class="resume-note">Подключите устройство и продолжите импорт.</p>{/if}
        </section>
    {:else if presentedRuntime}
        <section class="queue-card"><div class="card-title"><strong>Обработано файлов за сеанс</strong><span>{n(presentedRuntime.done)} / {n(presentedRuntime.total)}</span></div><progress aria-label="Обработанные записи сессии" max={Math.max(presentedRuntime.total,1)} value={presentedRuntime.done}></progress></section>
    {/if}
    {#if presentedRuntime&&runtime&&(!summary||summary.total>0)&&(runtime.imported||runtime.duplicates||runtime.failed)}
        <div class="session-line">Файлы за сеанс: {n(runtime.imported)} новых · {n(runtime.duplicates)} уже были · {n(runtime.failed)} ошибок/недоступных</div>
    {/if}
    <section class="journal">
        <div class="journal-head"><div><h2>Файлы</h2></div>
            <div class="filters" aria-label="Фильтр списка">
                {#each filterOptions.filter(option=>!unified||option.key!=='all_imports') as option}
                    <button type="button" class:active={filter===option.key} aria-pressed={filter===option.key} on:click={()=>chooseFilter(option.key)}>{option.label}</button>
                {/each}
            </div>
        </div>
        {#if pageError}<FriendlyError message={pageError} fallback="Не удалось загрузить список файлов."/>{/if}
        {#if visibleJobs.length}
            <div class="job-table">
                <div class="job-row table-header"><span>Файл</span><span>Источник</span><span>Статус</span><span>Размер</span><span></span></div>
                {#each visibleJobs as j (j.id)}
                    <div class="job-row" class:expanded={expandedId===j.id}>
                        <button class="job-name" type="button" on:click={()=>toggleDetails(j.id)} aria-expanded={expandedId===j.id} title={basename(j.rel_path)}>{basename(j.rel_path)}</button>
                        <span class="job-source">{sourceLabel(j.transport??j.source)}</span>
                        <span class={'job-pill '+j.state}><i></i>{stateLabel(j.state)}</span>
                        <span class="job-size">{bytesLabel(j.state==='done'?j.bytes_done:j.expected_size)}</span>
                        <button type="button" class="job-details-btn" aria-label={'Подробности '+basename(j.rel_path)} aria-expanded={expandedId===j.id} title="Подробности" on:click={()=>toggleDetails(j.id)}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" class:rotated={expandedId===j.id}/></svg></button>
                    </div>
                    {#if expandedId===j.id}
                        <div class="job-detail">
                            <span class="detail-path" title={j.rel_path}>{j.rel_path}</span>
                            <span>Попыток: {n(j.attempts)}{#if j.updated_at} · {fmtDate(j.updated_at)}{/if}{#if j.state==='done'} · проверено{/if}</span>
                            {#if j.last_error}<p class="job-error">{friendlyError(j.last_error)}</p><details><summary>Техническая причина</summary><small>{j.last_error}</small></details>{/if}
                            {#if ['error','source_unavailable'].includes(j.state)&&j.source==='localsend'}<p>Старый способ импорта недоступен. Оригинал можно импортировать заново с iPhone.</p>
                            {:else if ['error','source_unavailable'].includes(j.state)&&(j.transport==='icloud_native'||j.source==='icloud_native')}<p>Сохранение или проверка iCloud продолжается в разделе Wi-Fi / iCloud.</p>{:else if ['error','source_unavailable'].includes(j.state)&&j.transport==='icloud_local'}<p>Старый локальный импорт снят с поддержки. Запись сохранена.</p>{:else if ['error','source_unavailable'].includes(j.state)&&j.transport==='apple_wifi'}<p>Продолжим при следующей синхронизации iPhone. Проверить сейчас можно в разделе Wi-Fi.</p>{:else if j.id>0&&filter!=='history'&&filter!=='all_imports'&&['error','source_unavailable'].includes(j.state)&&['apple_usb','folder'].includes(j.source??'')}<button type="button" class="retry-button" disabled={retryingIds.includes(j.id)||localRetrying.includes(j.id)} on:click={()=>retry(j.id)}>{retryingIds.includes(j.id)||localRetrying.includes(j.id)?'Проверяем…':'Повторить'}</button>
                            {:else if j.state==='source_unavailable'}<p>Подключите устройство и продолжите импорт.</p>{/if}
                        </div>
                    {/if}
                {/each}
            </div>
        {:else if !pageError}
            <div class="queue-empty">{#if jobs.length}<strong>Нет файлов в этой группе</strong><p>Выберите другой фильтр.</p>{:else}<strong>Пока нет файлов</strong><p>Выберите фото на iPhone или папку на ПК.</p>{/if}</div>
        {/if}
        {#if loadingMore||pageBusy&&pageJobs===null}<p role="status">Загрузка записей…</p>{:else if pageNext!==null}<button class="retry-button" type="button" disabled={pageBusy} on:click={()=>loadPage(filter,pageNext)}>Загрузить ещё</button>{:else if pageJobs===null&&jobs.length>=50}<button class="retry-button" type="button" on:click={()=>loadPage(filter)}>Показать все страницы</button>{/if}
    </section>
</div>
{/if}
<style>
.queue-mini{display:flex;align-items:center;gap:7px;padding:0 9px;min-height:0;height:100%;min-width:0;background:transparent;border:0;font-size:11px;flex:1;flex-wrap:nowrap;position:relative}
.mini-title{display:flex;align-items:center;gap:5px;border:0;background:transparent;color:var(--text-primary);font-size:12px;cursor:pointer;padding:0 2px;flex:none}.mini-title svg{width:17px;height:17px;fill:none;stroke:currentColor;stroke-width:1.65;stroke-linecap:round;stroke-linejoin:round}.mini-title:hover{color:var(--text-primary)}
.mini-progress{display:flex;align-items:center;gap:6px;min-width:0;flex:1}.mini-state{min-width:0;overflow:hidden;text-overflow:ellipsis;color:var(--text-secondary);display:flex;align-items:center;gap:5px;white-space:nowrap}.mini-state i,.state-dot{width:7px;height:7px;border-radius:50%;background:var(--status-neutral);flex:none}.mini-state i.paused,.state-dot.paused{background:var(--status-warning)}.mini-state i.working,.state-dot.copying,.state-dot.verifying{background:var(--status-working)}
.mini-state span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.mini-state i.problem{background:var(--status-danger)}.mini-state i.complete{background:var(--status-success)}.mini-progress progress{min-width:42px;max-width:210px;width:100%;height:4px;flex:1}.mini-count{white-space:nowrap;font-variant-numeric:tabular-nums;color:var(--text-primary)}.mini-progress small{font-size:11px;color:var(--text-tertiary);white-space:nowrap}
progress{appearance:none;border:0;border-radius:5px;background:var(--control-track);overflow:hidden}progress::-webkit-progress-bar{background:var(--control-track);border-radius:5px}progress::-webkit-progress-value{background:var(--accent-fill);border-radius:5px}
.mini-error{color:var(--danger);font-size:11px}.mini-error summary{cursor:pointer}.mini-error p{position:absolute;top:100%;right:0;width:min(350px,70vw);background:var(--bg-secondary);padding:8px;border:1px solid var(--border);border-radius:6px;margin:3px 0;font-size:12px;max-width:500px;overflow-wrap:anywhere}
.queue-panel{padding:14px 16px 22px;max-width:1000px;margin:0 auto}.queue-heading{display:flex;justify-content:space-between;align-items:center;gap:9px;margin-bottom:10px}.queue-panel h1{font-size:20px;letter-spacing:-.35px;margin:0;font-weight:650}
.queue-status{color:var(--text-secondary);background:var(--bg-grid);border:1px solid var(--border);border-radius:7px;padding:5px 8px;font-size:11px;white-space:nowrap}.queue-status.paused{color:var(--warning);border-color:var(--warning-border);background:var(--warning-bg)}
.queue-card{border:1px solid var(--border);border-radius:10px;background:var(--bg-secondary);padding:12px 14px;margin-bottom:8px}.card-title{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px}.caption{display:block;font-size:11px;color:var(--text-secondary);margin-bottom:3px}.big{font-size:24px;line-height:1.1;letter-spacing:-.5px}.big span{font-size:15px;color:var(--text-secondary);font-weight:500}.big-percent{font-size:22px;color:var(--accent);font-weight:600}.queue-card progress{display:block;width:100%;height:5px}.bytes-line{display:flex;justify-content:space-between;gap:8px;margin-top:7px;color:var(--text-secondary);font-size:11px}.queue-card p{font-size:11px;color:var(--text-secondary);margin:7px 0 0}.queue-card .rate{color:var(--info)}.preparation{border-color:var(--selection-border)}
.queue-states{display:flex;flex-wrap:wrap;gap:6px 13px;margin:12px 0 2px}.state-card{display:flex;align-items:center;gap:5px;font-size:11px;color:var(--text-secondary);white-space:nowrap}.state-card strong{color:var(--text-primary);font-size:12px;font-variant-numeric:tabular-nums}.state-card.empty{opacity:.55}.state-dot.done{background:var(--status-success)}.state-dot.error,.state-dot.source_unavailable{background:var(--status-danger)}
.resume-note{color:var(--warning)!important}.session-line{font-size:11px;color:var(--text-secondary);margin:8px 0}
.journal{margin-top:16px}.journal-head{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;flex-wrap:wrap}.journal h2{font-size:15px;font-weight:650;margin:0 0 2px}
.filters{display:flex;align-items:center;gap:2px;background:var(--bg-grid);border:1px solid var(--border);border-radius:7px;padding:2px}.filters button{border:0;padding:5px 8px;background:transparent;border-radius:5px;color:var(--text-secondary);font-size:11px;cursor:pointer;white-space:nowrap}.filters button.active{background:var(--control-selected);color:var(--text-primary)}
.job-table{border:1px solid var(--border);border-radius:9px;background:var(--bg-secondary);overflow:hidden}.job-row{display:grid;grid-template-columns:minmax(110px,1.8fr) minmax(80px,.8fr) minmax(100px,1fr) minmax(55px,.5fr) 27px;align-items:center;gap:10px;min-height:37px;padding:5px 10px;border-bottom:1px solid var(--border-subtle);font-size:11px;color:var(--text-secondary)}.job-row:last-child{border:0}.table-header{min-height:29px;background:var(--bg-grid);color:var(--text-tertiary);font-size:10px;font-weight:600}.job-name{border:0;background:none;padding:0;color:var(--text-primary);font-size:12px;text-align:left;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;cursor:pointer;min-width:0}.job-source,.job-pill,.job-size{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.job-pill{display:flex;align-items:center;gap:5px;font-size:11px;color:var(--text-secondary)}.job-pill i{width:6px;height:6px;border-radius:50%;background:var(--text-tertiary);flex:none}.job-pill.done i{background:var(--status-success)}.job-pill.copying i,.job-pill.verifying i{background:var(--status-working)}.job-pill.paused i{background:var(--status-warning)}.job-pill.error i,.job-pill.source_unavailable i{background:var(--status-danger)}
.job-details-btn{border:0;background:none;color:var(--text-secondary);width:25px;height:26px;display:grid;place-items:center;border-radius:5px;cursor:pointer;padding:0}.job-details-btn:hover{background:var(--hover);color:var(--text-primary)}.job-details-btn svg{width:14px;height:14px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round}.job-details-btn .rotated{transform:rotate(90deg);transform-origin:12px 12px}
.job-row.expanded{background:var(--hover)}.job-detail{display:flex;flex-direction:column;align-items:flex-start;gap:5px;border-bottom:1px solid var(--border-subtle);padding:8px 12px 10px;color:var(--text-secondary);font-size:11px;overflow-wrap:anywhere}.detail-path{max-width:100%;font-size:11px;color:var(--text-primary)}.job-detail p{margin:2px 0}.job-error{color:var(--danger)}.job-detail summary{cursor:pointer}.retry-button{border:1px solid var(--border);background:var(--bg-grid);color:var(--accent);padding:5px 9px;border-radius:6px;font-size:11px;cursor:pointer}.retry-button:disabled{opacity:.5;cursor:default}
.queue-empty{text-align:center;padding:25px;color:var(--text-secondary);font-size:12px}.queue-empty strong{color:var(--text-primary)}.queue-empty p{margin:5px 0}
@media(max-width:900px){.queue-mini{gap:5px;padding:0 6px}.mini-title strong{display:none}.mini-state{max-width:120px}.mini-progress progress{min-width:26px}.mini-state{font-size:11px}.mini-progress{gap:6px}.mini-progress small{display:none}.mini-progress progress{max-width:150px}.queue-panel{padding:11px}.job-row{gap:5px;padding:5px 7px;grid-template-columns:minmax(90px,1.5fr) minmax(62px,.75fr) minmax(78px,1fr) minmax(52px,.5fr) 23px}.filters button{padding:5px 6px}}
.queue-heading-actions{display:flex;align-items:center;gap:5px}
.source-tabs{width:max-content;max-width:100%;margin:0 auto 12px}
.source-tabs button{min-width:54px}
@media(max-width:620px){.source-tabs button{min-width:44px}.filters{flex-wrap:wrap}}
.queue-cancel{width:25px;height:25px;display:grid;place-items:center;flex:none;border:1px solid var(--border);border-radius:7px;background:transparent;color:var(--text-secondary);padding:3px;cursor:pointer}
.queue-cancel svg{width:17px;height:17px}.queue-cancel:hover:not(:disabled){color:var(--danger);background:var(--danger-bg);border-color:var(--danger-border)}.queue-cancel:disabled{opacity:.45;cursor:default}
.job-pill.cancelled i{background:var(--status-neutral)}
</style>
