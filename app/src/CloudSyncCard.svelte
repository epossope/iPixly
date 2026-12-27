<script lang="ts">
    import {onDestroy,tick} from 'svelte';
    import PhoneMark from './ipixly-motion/PhoneMark.svelte';
    import {archiveDisplay,safeDeviceLabel,cloudProgress,cloudControls,safeTransferSummary,scopedStatus,targetMatches,sameScope,type CloudSyncTarget,type CloudSyncStatus,type CloudSyncScope,type CloudSyncAction,type CloudSyncActionKind,type CloudSyncPhase,type CloudFailure,type CloudTargetReason} from './cloudSync';
    // Deliberately feature-off: cannot mount a live control surface accidentally.
    export let featureEnabled=false;
    export let selectedArchive:string|null=null;
    export let target:CloudSyncTarget|null=null;
    export let status:CloudSyncStatus|null=null;
    export let targetReason:CloudTargetReason|null=null;
    export let unreachable=false;
    export let actionPending:CloudSyncActionKind|null=null;
    // Trusted parent must validate exact native grant/scope on every call,
    // return only when authoritative action settles. No invoke or polling here.
    export let onAction:((action:CloudSyncAction)=>Promise<void>|void)|null=null;
    let localPending:CloudSyncActionKind|null=null,error='',errorScope:CloudSyncScope|null=null,disposed=false;
    let disconnectDialog:HTMLDialogElement,confirmScope:CloudSyncScope|null=null;
    $: exactTarget=targetMatches(target,selectedArchive)?target:null;
    $: current=scopedStatus(exactTarget,selectedArchive,status)?status:null;
    $: if(!sameScope(errorScope,exactTarget?.scope))error='';
    $: busy=!!localPending||!!actionPending;
    $: controls=cloudControls(current);
    $: actionable=featureEnabled&&!!exactTarget&&!!current&&!unreachable&&!busy&&!!onAction;
    $: progress=current?.progress??null;
    $: transfer=safeTransferSummary(current?.transfer_summary);
    $: coverage=transfer?.coverage??null;
    $: receipt=current?.session!=='none'||current?.active?cloudProgress(progress):null;
    $: if(confirmScope&&(!featureEnabled||!sameScope(confirmScope,exactTarget?.scope)||!current||unreachable||!controls.disconnect))closeDisconnect();
    const fmt=(n:number)=>n.toLocaleString('ru-RU');
    const labels:Record<CloudSyncPhase,string>={
        unavailable:'Синхронизация iCloud недоступна',disconnected:'Не подключено',connecting:'Подключаем iCloud…',authenticating:'Подтвердите вход в Apple Account',
        checking:'Сверяем медиатеку iCloud',syncing:'Переносим оригиналы',saving:'Проверяем и сохраняем',waiting:'Подключено',disabled:'Автосинхронизация выключена',
        paused:'На паузе',pausing:'Останавливаем после текущего файла…',retry:'Повторим при следующей проверке',network_unavailable:'Ожидаем сеть',archive_unavailable:'Архив недоступен',
        session_not_saved:'Не удалось сохранить подключение',reauthenticate:'Требуется повторный вход',completed:'Сверка завершена',partial:'Сверка неполная',error:'Не удалось продолжить',disconnecting:'Отключаем iCloud…'
    };
    const actionLabels:Record<CloudSyncActionKind,string>={
        connect:'Подключаем iCloud…',reauthenticate:'Повторяем вход…',set_enabled:'Меняем режим…',sync:'Запускаем сверку…',pause:'Приостанавливаем…',resume:'Продолжаем…',disconnect:'Отключаем iCloud…'
    };
    const failureLabels:Record<CloudFailure,string>={
        protocol:'Не удалось завершить проверку данных.',retryable_transport:'Связь прервалась. Проверку можно продолжить.',stale_or_cancelled:'Проверка остановлена или привязка изменилась.',
        provider_count:'Не удалось получить количество объектов.',provider_page:'Часть медиатеки пока не прочитана.',provider_fetch:'Оригинал пока не удалось получить.',provider_refused:'iCloud не предоставил оригинал.',
        authentication:'Не удалось подтвердить подключение.',local_disk:'Проверьте доступность и свободное место архива.',native_verification:'Файл не прошёл проверку. Он не добавлен в архив.'
    };
    function statusText(hasTarget:boolean,hasArchive:boolean,s:CloudSyncStatus|null,stalled:boolean,action:CloudSyncActionKind|null,r:ReturnType<typeof cloudProgress>){
        if(stalled)return 'Статус пока недоступен';
        if(!hasTarget)return hasArchive?'Подключение iCloud пока недоступно':'Архив не выбран';
        if(!s)return 'Проверяем подключение…';
        if(action)return actionLabels[action];
        if(s.session==='unknown')return 'Проверяем сохранённое подключение';
        if(s.active&&s.phase==='checking'&&s.session==='none')return 'Сохраняем подключение…';
        if(s.active&&s.phase==='saving'&&r&&s.progress&&r.pending>0)return 'Сохраняем оригиналы iCloud';
        if(s.pause_pending)return labels.pausing;
        if(s.active&&s.progress_current!==false&&s.progress?.failure&&r)return 'Завершаем проверку…';
        if(s.scan_kind==='lightweight'&&s.phase==='completed')return 'Проверка iCloud завершена';
        if((s.phase==='partial'||s.phase==='completed')&&!s.active&&r?.limited&&!s.progress?.failure)return 'Сверка продолжается';
        if(s.phase==='completed'&&!s.active&&!r?.complete)return 'Сверка неполная';
        if(s.phase==='completed'&&s.active)return 'Сверяем медиатеку iCloud';
        return labels[s.phase];
    }
    function nextHint(hasTarget:boolean,hasArchive:boolean,s:CloudSyncStatus|null,stalled:boolean,reason:CloudTargetReason|null,r:ReturnType<typeof cloudProgress>){
        if(stalled)return 'Повторяем проверку автоматически.';
        if(!hasTarget){
            if(!hasArchive||reason==='no_archive')return 'Выберите папку архива в настройках.';
            if(reason==='archive_unavailable')return 'Проверьте, подключён ли диск архива.';
            return 'Проверим доступ к выбранному архиву автоматически.';
        }
        if(!s)return '';
        if(s.session==='unknown')return 'Повторим автоматически. Повторный вход пока не нужен.';
        if(s.session==='unstored')return 'Загрузка остановлена до сохранения сеанса. Повторять вход сейчас не нужно.';
        if(s.session==='expired')return 'Войдите снова, чтобы продолжить.';
        if(s.phase==='archive_unavailable')return 'Проверьте доступность диска архива.';
        if(s.phase==='network_unavailable')return 'Продолжим, когда восстановится связь.';
        if(s.phase==='disconnected')return 'Войдите в Apple Account.';
        if(s.pause_pending||s.paused)return '';
        if(s.progress_current!==false&&s.progress?.failure&&r)return failureLabels[s.progress.failure];
        if(s.phase==='retry')return 'Повторим проверку автоматически.';
        if(s.progress_current===false)return '';
        if(r?.limited)return 'Продолжим с сохранённой позиции.';
        if(r?.reachedProviderEnd&&!r.complete)return 'Каталог прочитан. Полнота архива ещё не подтверждена.';
        if(s.progress?.deferred&&r)return 'Некоторые оригиналы пока недоступны для переноса.';
        if(s.session==='authenticated'&&s.enabled&&!s.active&&(s.phase==='waiting'||s.phase==='completed'))return 'Новые фото проверяются каждые 10 мин.';
        return '';
    }
    $: stateText=statusText(!!exactTarget,!!selectedArchive,current,unreachable||!!status&&!current,localPending??actionPending,receipt);
    $: hint=nextHint(!!exactTarget,!!selectedArchive,current,unreachable||!!status&&!current,targetReason,receipt);
    $: stateColor=unreachable||!current?'neutral':current.session==='unknown'||current.phase==='reauthenticate'||current.phase==='error'||current.phase==='archive_unavailable'||current.phase==='network_unavailable'?'warning':current.active||busy?'working':current.phase==='completed'&&current.progress_current!==false&&current.scan_kind!=='lightweight'&&receipt?.complete?'success':current.phase==='partial'&&!receipt?.limited?'warning':'neutral';
    async function request(kind:CloudSyncActionKind,enabled?:boolean,confirmed?:CloudSyncScope){
        if(disposed||localPending||actionPending||!featureEnabled||unreachable||!targetMatches(target,selectedArchive)||!scopedStatus(target,selectedArchive,status)||!cloudControls(status)[kind]||!onAction)return;
        if(kind==='disconnect'&&!sameScope(confirmed,target.scope))return;
        const scope={...target.scope};
        const event:CloudSyncAction=kind==='set_enabled'?{kind,scope,enabled:enabled===true}:{kind,scope};
        localPending=kind;error='';errorScope=scope;
        try{await onAction(event)}
        catch{if(!disposed&&sameScope(scope,target?.scope)&&targetMatches(target,selectedArchive)){error='Не удалось выполнить действие. Повторите проверку.'}}
        finally{if(!disposed)localPending=null}
    }
    async function askDisconnect(){
        if(confirmScope||localPending||actionPending||!actionable||!controls.disconnect||!exactTarget)return;
        confirmScope={...exactTarget.scope};await tick();
        if(confirmScope&&sameScope(confirmScope,exactTarget?.scope)&&!disconnectDialog.open)disconnectDialog.showModal();
    }
    function closeDisconnect(){confirmScope=null;if(disconnectDialog?.open)disconnectDialog.close()}
    function confirmDisconnect(){const scope=confirmScope;closeDisconnect();if(scope)void request('disconnect',undefined,scope)}
    onDestroy(()=>{disposed=true});
    const share=(n:number,total:number)=>total>0?String(n/total*100)+'%':'0%';
</script>

{#if featureEnabled}
<section class="cloud-sync-section" aria-label="Синхронизация iCloud">
    <header><h3>iCloud</h3><p>Оригиналы из облачной медиатеки в выбранный архив.</p></header>
    <article class="cloud-sync-card">
        <div class="cloud-icon" aria-hidden="true"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 18h12a4 4 0 0 0 .5-8A6.5 6.5 0 0 0 6 8a5 5 0 1 0 0 10Z"/></svg></div>
        <div class="cloud-main">
            <strong>Фото iCloud <span class="cloud-beta" title="Неофициальное подключение; Apple может изменить доступ">Бета</span></strong>
            {#if exactTarget}<small class="cloud-archive" title={archiveDisplay(exactTarget.archive)}>Архив: {archiveDisplay(exactTarget.archive)}</small>{#if exactTarget.linked_to_phone!==false&&safeDeviceLabel(exactTarget.device_label)!=='Фото iCloud'}<small class="cloud-device">{safeDeviceLabel(exactTarget.device_label)}</small>{/if}
            {:else if selectedArchive}<small class="cloud-archive" title={archiveDisplay(selectedArchive)}>Архив: {archiveDisplay(selectedArchive)}</small>{/if}
            {#if current?.session==='none'&&current.phase==='disconnected'}<small>Неофициальное подключение. Пароль не сохраняется.</small>{/if}
            <span class="cloud-status" role="status"><PhoneMark active={!unreachable&&!!current?.active&&!current.paused&&!current.pause_pending&&['checking','syncing','saving'].includes(current.phase)}><i class={stateColor}></i></PhoneMark>{stateText}</span>
            {#if current&&progress&&receipt}
                <div class="cloud-coverage">
                    {#if progress.library_count!==null}
                        {#if current.scan_kind==='lightweight'&&current.progress_current!==false&&receipt.position===0}
                            <p class="logical-count">В iCloud <strong>{fmt(progress.library_count)}</strong> объектов</p>
                        {:else}
                            <p class="logical-count">Проверено <strong>{fmt(receipt.position)}</strong> из {fmt(progress.library_count)} объектов iCloud</p>
                            {#if progress.library_count>0}<div class="resource-bar" aria-hidden="true"><span class="archived" style:width={share(receipt.position,progress.library_count)}></span></div>{/if}
                        {/if}
                    {:else}<p class="muted">Количество объектов пока неизвестно.</p>{/if}
                    {#if current.progress_current===false||unreachable}<small class="progress-prior">По последнему полученному результату.</small>{/if}
                    {#if transfer}
                        <div class="resource-counts"><span>Новых оригиналов (файлы): <b>{fmt(transfer.published_since_connect)}</b></span></div>
                        <small>За текущий запуск синхронизации</small>
                        {#if coverage}
                            <small>По завершённым частям сверки ({fmt(coverage.covered_objects)} объектов) · ресурсы</small>
                            <div class="resource-counts"><span>Уже сохранено: <b>{fmt(coverage.already_saved)}</b></span>
                                {#if coverage.deferred_scope}<span>Требуют сверки архива: <b>{fmt(coverage.deferred_scope)}</b></span>{/if}
                                {#if coverage.deferred_unsupported}<span>Неподдерживаемые ресурсы: <b>{fmt(coverage.deferred_unsupported)}</b></span>{/if}
                                {#if coverage.deferred_unavailable}<span>Пока недоступны: <b>{fmt(coverage.deferred_unavailable)}</b></span>{/if}
                            </div>
                            {#if coverage.unavailable_objects}<small>Объекты без доступного оригинала: {fmt(coverage.unavailable_objects)}</small>
                                {#if coverage.gap_reason_counts}<small>{coverage.gap_reason_counts.map((n,i)=>n?`${['нет исходных данных','другой тип ресурса','неподдерживаемый формат','оригинал недоступен','неполное Live Photo'][i]}: ${fmt(n)}`:'').filter(Boolean).join(' · ')}</small>{/if}
                            {/if}
                        {/if}
                        {#if current.active&&current.progress_current!==false&&receipt.pending>0}<small>В текущей части осталось {fmt(receipt.pending)} файлов.</small>{/if}
                    {:else}
                    {#if receipt.gaps>0}<small>Без доступного оригинала за эту часть сверки — {fmt(receipt.gaps)}</small>{/if}
                    {#if progress.planned_resources>0}
                        <div class="resource-headline">Файлы за последнюю часть сверки</div>
                        <div class="resource-counts">{#if receipt.native}<span>Новых: <b>{fmt(receipt.native.published)}</b></span>{:else}<span>Подтверждено: <b>{fmt(progress.committed)}</b></span>{/if}<span>Уже сохранено: <b>{fmt(progress.skipped_saved)}</b></span>{#if receipt.native?.withoutCopy}<span>Без новой копии: <b>{fmt(receipt.native.withoutCopy)}</b></span>{/if}{#if progress.deferred+progress.failed}<span>Не подтверждено: <b>{fmt(progress.deferred+progress.failed)}</b></span>{/if}</div>
                    {/if}
                    {/if}
                </div>
            {/if}
            {#if hint}<p class="coverage-message">{hint}</p>{/if}
            {#if error}<p class="action-error" role="alert">{error}</p>{/if}
        </div>
        <div class="cloud-actions">
            {#if current?.session==='none'&&current.phase==='disconnected'||current?.session==='unstored'&&!current.active}
                <button type="button" class="primary" disabled={!actionable||!controls.connect} on:click={()=>request('connect')}>Подключить iCloud</button>
            {:else if current?.session==='expired'}
                <button type="button" class="primary" disabled={!actionable||!controls.reauthenticate} on:click={()=>request('reauthenticate')}>Войти снова</button>
            {:else if current?.session==='authenticated'}
                {#if current.paused}
                    <button type="button" class="icon-button" title="Продолжить iCloud" aria-label="Продолжить iCloud" disabled={!actionable||!controls.resume} on:click={()=>request('resume')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" aria-hidden="true"><path d="m8 5 12 7-12 7z"/></svg></button>
                {:else}
                    <button type="button" class="icon-button" title="Приостановить iCloud" aria-label="Приостановить iCloud" disabled={!actionable||!controls.pause} on:click={()=>request('pause')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M8 5v14M16 5v14"/></svg></button>
                {/if}
                <button type="button" class="icon-button" title="Проверить iCloud сейчас" aria-label="Проверить iCloud сейчас" disabled={!actionable||!controls.sync} on:click={()=>request('sync')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button>
                <button type="button" class="auto-switch" class:on={current.enabled} role="switch" title="Первая проверка после запуска примерно через минуту; новые фото проверяются каждые 10 минут" aria-label="Автосинхронизация iCloud" aria-checked={current.enabled} disabled={!actionable||!controls.set_enabled} on:click={()=>request('set_enabled',!current?.enabled)}><span></span></button>
            {/if}
            {#if current&&(current.session==='authenticated'||current.session==='expired'||current.session==='unstored'||current.session==='unknown')}<button type="button" class="icon-button disconnect" title="Отключить iCloud" aria-label="Отключить iCloud" disabled={!actionable||!controls.disconnect} on:click={askDisconnect}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 5H5v14h5M10 12h10m-4-4 4 4-4 4"/></svg></button>{/if}
        </div>
    </article>
    <dialog class="disconnect-dialog" bind:this={disconnectDialog} aria-labelledby="cloud-disconnect-title" on:cancel|preventDefault={closeDisconnect}>
        <h3 id="cloud-disconnect-title">Отключить iCloud?</h3>
        <p>Автосинхронизация остановится, сеанс будет закрыт. Все сохранённые фотографии и видео останутся в архиве.</p>
        <footer><button type="button" class="secondary" on:click={closeDisconnect}>Отмена</button><button type="button" class="secondary danger" disabled={!actionable||!controls.disconnect} on:click={confirmDisconnect}>Отключить</button></footer>
    </dialog>
</section>
{/if}
<style>
.cloud-sync-section{padding:18px 0;color:var(--text-primary);min-width:0}
header{margin-bottom:10px}h3{margin:0;font-size:16px;letter-spacing:-.2px;font-weight:650}header p{font-size:12px;line-height:1.45;color:var(--text-secondary);margin:4px 0 0}
.cloud-sync-card{display:grid;grid-template-columns:34px minmax(0,1fr) auto;align-items:start;gap:9px;padding:12px;border:1px solid var(--border);border-radius:10px;background:var(--bg-secondary);min-width:0}
.cloud-icon{display:grid;place-items:center;color:var(--accent);width:32px;height:34px}.cloud-icon svg{width:25px;height:25px}
.cloud-main{display:grid;gap:3px;min-width:0}.cloud-main>strong{font-size:14px;font-weight:630}.cloud-beta{margin-left:4px;font-size:10px;font-weight:500;color:var(--text-secondary);border:1px solid var(--border);border-radius:5px;padding:1px 4px;vertical-align:middle}
small{font-size:11px;color:var(--text-secondary);min-width:0}.cloud-archive{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.cloud-status{font-size:11px;color:var(--text-secondary);display:flex;align-items:center;gap:5px;flex-wrap:wrap}.cloud-status i{width:7px;height:7px;border-radius:50%;background:var(--status-neutral);flex:none}
.cloud-status i.warning{background:var(--status-warning,var(--warning))}.cloud-status i.working{background:var(--status-working,var(--accent))}.cloud-status i.success{background:var(--success)}
.cloud-coverage{display:grid;gap:5px;margin-top:6px;min-width:0}.cloud-coverage p{margin:0;overflow-wrap:anywhere}.logical-count{font-size:12px;color:var(--text-primary);line-height:1.4}.logical-count strong{font-size:18px;font-weight:650;font-variant-numeric:tabular-nums;letter-spacing:-.4px}
.resource-headline{font-size:12px;color:var(--text-primary)}.resource-counts b{font-variant-numeric:tabular-nums}
.resource-bar{display:flex;width:100%;max-width:360px;height:5px;border-radius:10px;overflow:hidden;background:var(--border-strong)}.resource-bar span{flex:none;height:100%}.archived{background:var(--accent-fill)}
.resource-counts{display:flex;gap:3px 9px;flex-wrap:wrap;font-size:11px;line-height:1.4;color:var(--text-secondary)}
.coverage-message{margin:4px 0 0;font-size:12px;line-height:1.45;color:var(--text-secondary)}
.muted{font-size:11px;color:var(--text-secondary);line-height:1.45;overflow-wrap:anywhere;margin:4px 0}
.cloud-actions{display:flex;align-items:center;justify-content:flex-end;gap:5px;flex-wrap:wrap;max-width:100%;padding-top:1px}
button{font:inherit;cursor:pointer}button:disabled{opacity:.45;cursor:default}
.primary,.secondary{display:inline-flex;align-items:center;justify-content:center;min-height:30px;border-radius:7px;padding:5px 10px;font-size:12px;font-weight:600;white-space:normal;max-width:100%}
.primary{background:var(--accent-fill);border:1px solid transparent;color:var(--accent-on)}.primary:hover:not(:disabled){background:var(--accent-hover)}
.secondary{background:var(--bg-secondary);border:1px solid var(--border);color:var(--text-primary)}.secondary:hover:not(:disabled){background:var(--hover)}
.icon-button{display:grid;place-items:center;width:30px;height:30px;padding:5px;border:0;border-radius:7px;background:transparent;color:var(--text-secondary)}.icon-button:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}.icon-button svg{width:19px;height:19px}
:global(#app) .cloud-sync-card button.auto-switch{box-sizing:border-box;width:37px;height:21px;min-height:21px;min-width:37px;margin:0;padding:2px;border:0;border-radius:20px;display:flex;align-items:center;justify-content:flex-start;background:var(--border-strong);cursor:pointer;flex:none}
:global(#app) .cloud-sync-card button.auto-switch.on{background:var(--accent-fill)}.auto-switch span{width:17px;height:17px;background:white;border-radius:50%;box-shadow:0 1px 3px #0003;transition:transform .15s}.auto-switch.on span{transform:translateX(16px)}
.disconnect-dialog{box-sizing:border-box;position:fixed;inset:0;margin:auto;width:min(360px,calc(100vw - 32px));max-height:calc(100vh - 32px);overflow:auto;color:var(--text-primary);background:var(--bg-secondary);border:1px solid var(--border);border-radius:14px;padding:18px;box-shadow:0 18px 50px #0005}
.disconnect-dialog::backdrop{background:#0006;backdrop-filter:blur(4px)}.disconnect-dialog p{font-size:13px;line-height:1.45;color:var(--text-secondary);margin:10px 0 18px}.disconnect-dialog footer{display:flex;justify-content:flex-end;gap:8px}.danger,.action-error{color:var(--danger)}.action-error{font-size:12px;overflow-wrap:anywhere;margin:5px 0}
@media(max-width:680px){.cloud-sync-card{grid-template-columns:26px minmax(0,1fr);gap:7px;padding:10px}.cloud-icon{width:26px}.cloud-actions{grid-column:2/3;justify-content:flex-start}.icon-button{width:30px;height:30px}}
@media(prefers-reduced-motion:reduce){.auto-switch span{transition:none}}
</style>
