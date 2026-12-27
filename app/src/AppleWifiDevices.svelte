<script lang="ts">
    import {onMount,onDestroy,tick} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import type {LanInterface} from './wifi-connect';
    import PhoneMark from './ipixly-motion/PhoneMark.svelte';
    import WifiReconciliation from './WifiReconciliation.svelte';
    import CloudSyncHost from './CloudSyncHost.svelte';
    export let visible=false;
    export let phoneMotion=false;
    export let archive:string|null=null;
    import {wifiControl,wifiSyncMotion,wifiCanPause,wifiCanResume,wifiCanCancel,coverageBreakdown,type WifiCounts as Counts,type WifiTransfer as CurrentTransfer,type WifiDevice as Device,type WifiStatus as Status,type WifiAction,type WifiControl} from './wifiTransfer';
    export let status:Status|null=null;
    export let unreachable=false;
    export let action:WifiAction|null=null;
    let waiting=true,disposed=false,refreshing=false;
    let confirmCancelId:string|null=null;
    let manualId:string|null=null,manualArchive:string|null=null,manualTimer:ReturnType<typeof setTimeout>|undefined;
    function stopMotion(){clearTimeout(manualTimer);manualId=null;manualArchive=null}
    function followPhone(id:string){stopMotion();manualId=id;manualArchive=archive;manualTimer=setTimeout(stopMotion,90000)}
    $: motionDevice=status?.devices.find(d=>d.id===manualId);
    // A manually requested check spans several real backend phases, not just
    // the old generic checking/syncing strings. Passive polling never sets manualId.
    const manualPhases=['checking','archive_check','queue_check','network_check','trust_check','usb_check','connecting','catalog_check','metadata_read','listing','comparing','syncing','saving','continuing'];
    $: manualPhoneMotion=visible&&!unreachable&&!!status?.available&&!!motionDevice?.enabled&&wifiControl(motionDevice)==='running'&&!motionDevice.pause_pending&&((action?.kind==='sync'&&action.id===manualId)||manualPhases.includes(motionDevice.phase));
    $: enrollmentMotion=visible&&flow==='usb'&&action?.kind==='enroll';
    $: automaticPhoneMotion=visible&&!unreachable&&!!status?.available&&!!status.devices.some(wifiSyncMotion);
    $: phoneMotion=manualPhoneMotion||enrollmentMotion||automaticPhoneMotion;
    $: if(manualId!==null&&(!visible||unreachable||archive!==manualArchive||!motionDevice?.enabled||wifiControl(motionDevice)!=='running'||motionDevice.pause_pending||(!action&&!manualPhoneMotion&&motionDevice.phase!=='waiting'&&!manualPhases.includes(motionDevice.phase))))stopMotion();
    let issue='',issueId:string|null=null;
    let selectionNetworks:LanInterface[]=[],selectedIp='',selectionArchive:string|null=null;
    let generation=0,timer:ReturnType<typeof setInterval>|undefined;
    type SetupFlow='usb';
    let flow:SetupFlow|null=null,flowArchive:string|null=null,flowRepairId:string|null=null,flowError='',setupModal:HTMLDialogElement;
    $: flowBusy=action?.kind==='enroll';
    $: canUsb=!!archive&&!action&&!unreachable&&!!status?.available&&!!status.can_enroll&&(selectionNetworks.length<=1||!!selectedIp);
    $: if(setupModal)syncSetupModal(setupModal,flow);
    $: if(flow&&flowArchive!==archive&&!flowBusy)closeFlow();
    function syncSetupModal(dialog:HTMLDialogElement,value:SetupFlow|null){
        if(value&&!dialog.open){dialog.showModal();void tick().then(()=>{if(dialog.open)dialog.querySelector<HTMLElement>('.setup-first')?.focus()})}
        else if(!value&&dialog.open)dialog.close();
    }
    function openFlow(value:SetupFlow,repairId:string|null=null){if(action||flow)return;flowArchive=archive;flowRepairId=repairId;flowError='';clearNetworks();flow=value}
    function repair(d:Device){
        if(action||flow)return;
        if(!archive||pathLabel(archive).toLowerCase()!==pathLabel(d.archive).toLowerCase()){issueId=d.id;issue='Выберите прежний архив из этой карточки в настройках, подключите устройство по USB и повторите.';return}
        openFlow('usb',d.id);
    }
    function closeFlow(){if(flowBusy)return;flow=null;flowArchive=null;flowRepairId=null;flowError='';clearNetworks()}
    const phases:Record<string,string>={
        waiting:'Проверка ожидается',checking:'Подключаем iPhone',archive_check:'Сверяем медиатеку',
        queue_check:'Проверка ожидается',queue_busy:'Очередь занята',queue_paused:'Очередь на паузе',
        network_check:'Подключаем iPhone',network_wait:'Нет выбранной домашней сети',
        trust_check:'Подключаем iPhone',trust_wait:'Нужно проверить доверие',
        usb_check:'Подключаем iPhone',usb_wait:'Отключите кабель USB',
        connecting:'Подключаем iPhone',reconnecting:'Повторяем подключение',phone_wait:'iPhone недоступен по Wi-Fi',
        catalog_check:'Сверяем медиатеку',metadata_read:'Сверяем медиатеку',metadata_wait:'Медиатека пока недоступна',
        listing:'Сверяем медиатеку',listing_wait:'Сверка прервана',comparing:'Сверяем медиатеку',
        syncing:'Перенос по Wi-Fi',saving:'Перенос по Wi-Fi',continuing:'Продолжаем синхронизацию',
        transfer_wait:'Перенос прерван',archive_error:'Проверьте архив',paused:'Приостановлено',
        error:'Не удалось продолжить',ready:'Полная сверка завершена',recent_ready:'Быстрая проверка завершена',partial:'Сверка неполная',limited:'Доступные оригиналы сверены',not_ready:'Нужно настроить подключение'
    };
    function busy(d:Device){return d.active??['checking','syncing'].includes(d.phase)}
    function averageRate(c:Counts|null|undefined):string{
        const bytes=c?.transfer_bytes,ms=c?.transfer_ms;
        if(typeof bytes!=='number'||typeof ms!=='number'||!Number.isSafeInteger(bytes)||!Number.isSafeInteger(ms)||bytes<=0||ms<=0)return '';
        const rate=bytes/(ms*1000);
        return rate>=0.05?new Intl.NumberFormat('ru-RU',{maximumFractionDigits:1}).format(rate)+' МБ/с':'';
    }
    function validTransfer(t:CurrentTransfer|null|undefined):t is CurrentTransfer{
        return !!t&&Number.isSafeInteger(t.written_bytes)&&Number.isSafeInteger(t.total_bytes)&&
            t.total_bytes>0&&t.written_bytes>=0&&t.written_bytes<=t.total_bytes;
    }
    function currentTransfer(d:Device):string{
        if(d.phase!=='syncing'&&!d.pause_pending||!validTransfer(d.current_transfer))return '';
        const a=d.current_transfer,b=validTransfer(d.secondary_transfer)?d.secondary_transfer:null;
        const total=a.total_bytes+(b?.total_bytes??0),written=a.written_bytes+(b?.written_bytes??0);
        if(!Number.isSafeInteger(total)||!Number.isSafeInteger(written))return '';
        const [scale,unit]=total>=1e9?[1e9,'ГБ'] as const:total>=1e6?[1e6,'МБ'] as const:[1e3,'КБ'] as const;
        const fmt=new Intl.NumberFormat('ru-RU',{maximumFractionDigits:1});
        const validRate=(x:number|null|undefined):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
        const rate=validRate(a.bytes_per_second)&&(!b||validRate(b.bytes_per_second))?a.bytes_per_second+(b?.bytes_per_second??0):null;
        return (b?'Загружаем 2 оригинала':'Загружаем оригинал')+' · '+fmt.format(written/scale)+' / '+fmt.format(total/scale)+' '+unit+
            (rate!==null&&Number.isSafeInteger(rate)?' · '+fmt.format(rate/1e6)+' МБ/с':'');
    }
    function phaseLabel(d:Device){
        if(!d.enabled)return 'Автоперенос выключен';
        if(d.pause_pending)return d.current_transfer?'Завершаем текущий файл':'Останавливаем синхронизацию…';
        if(wifiControl(d)==='paused')return 'На паузе';
        if(wifiControl(d)==='cancelled')return 'Синхронизация остановлена';
        if(d.pass_active&&['catalog_check','metadata_read','listing','comparing','syncing','saving','continuing'].includes(d.phase))return 'Синхронизация';
        const live=currentTransfer(d);if(live)return live;
        if(d.phase==='saving')return 'Проверяем и сохраняем';
        if(d.phase==='ready'&&!coverageBreakdown(d.coverage))return 'Проверка завершена';
        const text=phases[d.phase]??'Статус неизвестен';
        const rate=d.phase==='syncing'||d.phase==='saving'?averageRate(d.counts):'';
        return rate?text+' · '+rate+' в среднем':text;
    }
    function phaseColor(d:Device){const c=coverageBreakdown(d.coverage);return !d.enabled||wifiControl(d)!=='running'||d.pause_pending?'off':['error','archive_error'].includes(d.phase)?'error':busy(d)?'working':d.phase==='ready'&&!d.revision_only&&!d.pass_active&&!d.active&&c&&c.saved===c.total?'ready':d.phase==='partial'?'partial':'waiting'}
    const fmt=(n:number)=>n.toLocaleString('ru-RU');
    function networkTitle(n:LanInterface){const kind=n.kind==='Wi-Fi'?'Wi-Fi':'Ethernet (кабель)';const label=n.label.trim();return label&&label.toLowerCase()!==n.kind.toLowerCase()?kind+' · '+label:kind}
    function pathLabel(p:string){return p.replace(/^\\\\\?\\UNC\\/i,'\\\\').replace(/^\\\\\?\\/,'')}
    // Never surface native device identifiers, host addresses or raw protocol
    // errors. Only the backend's explicit user-safe Russian status is displayed.
    function userText(s:string|null|undefined):string{
        if(!s||!/[А-Яа-яЁё]/.test(s)||/\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b|(?:[0-9a-f]{2}:){4}|(?:[0-9a-f]{8}-){1}[0-9a-f-]{12,}|\b[0-9a-f]{24,}\b|(?:UDID|certificate|private key|lockdown|AFC|TLS)/i.test(s))return '';
        return s.length<=280?s:'';
    }
    function failure(e:unknown,fallback:string){return userText(typeof e==='string'?e:null)||fallback}
    function apply(result:Status){
        if(!result||!Array.isArray(result.devices)||typeof result.available!=='boolean'||typeof result.can_enroll!=='boolean')throw new Error('invalid status');
        status=result;unreachable=false;waiting=false;
    }
    async function refresh(){
        if(disposed||refreshing||action)return;
        refreshing=true;const ticket=generation;
        try{const result=await invoke<Status>('apple_auto_status');if(!disposed&&ticket===generation&&!action)apply(result)}
        catch{if(!disposed&&ticket===generation&&!action){waiting=false;unreachable=true}}
        finally{refreshing=false}
    }
    async function change(kind:'toggle'|'sync',d:Device,previewCheck=false){
        if(disposed||action||unreachable||!status||kind==='toggle'&&!d.enabled&&!status.available||kind==='sync'&&(!d.enabled||!status.available||busy(d)||wifiControl(d)!=='running'))return;
        const ticket=++generation;action={id:d.id,kind};issue='';issueId=null;confirmCancelId=null;
        if(kind==='sync')followPhone(d.id);else if(manualId===d.id)stopMotion();
        try{
            const result=await invoke<Status>(kind==='toggle'?'apple_auto_set_enabled':'apple_auto_sync_now',kind==='toggle'?{id:d.id,enabled:!d.enabled}:{id:d.id,...(previewCheck?{previewCheck:true}:{})});
            if(!disposed&&ticket===generation)apply(result);
        }catch(e){if(!disposed&&ticket===generation){if(kind==='sync')stopMotion();issue=failure(e,kind==='toggle'?'Не удалось изменить режим. Повторите.':'Не удалось запустить проверку. Повторите.');issueId=d.id}}
        finally{if(ticket===generation){action=null;void refresh()}}
    }
    export function requestCancel(id:string){
        const d=status?.devices.find(x=>x.id===id);
        if(d&&!action&&!unreachable&&wifiCanCancel(d))confirmCancelId=id;
    }
    export async function control(kind:WifiControl,id:string):Promise<boolean>{
        const d=status?.devices.find(x=>x.id===id);
        if(disposed||action||unreachable||!status?.available||!d||
            !(kind==='pause'?wifiCanPause(d):kind==='resume'?wifiCanResume(d):wifiCanCancel(d)))return false;
        if(kind==='cancel'&&confirmCancelId!==id)return false;
        const ticket=++generation;action={id,kind};issue='';issueId=null;confirmCancelId=null;
        try{
            const result=await invoke<Status>(kind==='pause'?'apple_auto_pause':kind==='resume'?'apple_auto_resume':'apple_auto_cancel_pass',{id});
            if(disposed||ticket!==generation)return false;
            apply(result);return true;
        }catch(e){if(!disposed&&ticket===generation){issue=failure(e,'Не удалось изменить синхронизацию. Повторите.');issueId=id}return false}
        finally{if(ticket===generation){action=null;void refresh()}}
    }
    function clearNetworks(){selectionNetworks=[];selectedIp='';selectionArchive=null}
    $: if(selectionArchive&&archive!==selectionArchive)clearNetworks();
    async function enroll(){
        if(disposed||flow!=='usb'||!canUsb||archive!==flowArchive)return;
        const ticket=++generation,root=archive;
        // The adapter picker is entered only on the explicit Add action. The
        // backend independently verifies physical/private LAN and USB identity.
        action={id:null,kind:'enroll'};issue='';issueId=null;flowError='';
        try{
            let ip:string|null=selectedIp||null;
            if(!ip){
                const networks=await invoke<LanInterface[]>('apple_auto_interfaces',flowRepairId?{repairId:flowRepairId}:{});
                if(disposed||ticket!==generation||archive!==root)return;
                if(networks.length>1){selectionNetworks=networks;selectionArchive=root;return}
                ip=networks.length===1?networks[0].ip:null;
            }
            if(disposed||ticket!==generation||archive!==root)return;
            const result=await invoke<Status>('apple_auto_enroll',{lanIp:ip,...(flowRepairId?{repairId:flowRepairId}:{})});
            if(!disposed&&ticket===generation&&archive===root){apply(result);clearNetworks();flow=null;flowArchive=null;flowRepairId=null}
        }catch(e){if(!disposed&&ticket===generation){flowError=failure(e,'Не удалось подключить iPhone. Проверьте USB, доверие и домашнюю сеть.')}}
        finally{if(ticket===generation){action=null;void refresh()}}
    }
    async function openSetup(){
        if(action)return;
        action={id:null,kind:'setup'};issue='';issueId=null;flowError='';
        try{await invoke('apple_auto_open_setup')}
        catch{if(!disposed){const text='Не удалось открыть инструкцию. Откройте Microsoft Store и найдите Apple Devices.';if(flow==='usb')flowError=text;else issue=text}}
        finally{action=null}
    }
    onMount(()=>{void refresh();timer=setInterval(()=>void refresh(),2000)});
    onDestroy(()=>{disposed=true;generation++;stopMotion();clearInterval(timer)});
</script>
<section class="apple-auto" aria-label="Автоимпорт с iPhone">
    <div class="apple-auto-head">
        <div class="auto-title"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="2" width="12" height="20" rx="3"/><path d="M9 4h4M10 19h2M18.5 8.5a5 5 0 0 1 3 4.5M18.5 12.5a1.4 1.4 0 0 1 .8 1.2"/></svg><div><h3>Автоимпорт с iPhone</h3><p>Новые фото и видео в выбранный архив по домашней сети.</p></div></div>
        <button type="button" class="auto-add" disabled={!!action} on:click={()=>openFlow('usb')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>{action?.kind==='enroll'?'Подключаем…':'Подключить iPhone'}</button>
    </div>
    {#if waiting}<p class="auto-status" role="status">Проверяем возможность подключения…</p>
    {:else if unreachable}<p class="auto-status" role="status">Статус автоимпорта недоступен. Повторяем проверку.</p>
    {:else if status&&!status.available}
        <div class="setup-row"><p class="auto-status">{userText(status.reason)||'Для подключения нужен Apple Devices и доверенный iPhone.'}</p><button type="button" class="secondary" disabled={!!action} on:click={openSetup}>Настроить Apple Devices</button></div>
    {/if}
    {#if status?.devices.length}
        <div class="phone-list">
            {#each status.devices as d(d.id)}
                {@const summary=coverageBreakdown(d.coverage)}
                <article class="phone-row" aria-label={d.label}>
                    <div class="phone-icon"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M11 19h2"/></svg></div>
                    <div class="phone-main">
                        <strong>{d.label||'iPhone'}</strong>
                        <span class="phone-archive" title={pathLabel(d.archive)}>Архив: {pathLabel(d.archive)}</span>
                        <span class="phone-status" role="status"><PhoneMark active={(manualPhoneMotion&&manualId===d.id)||(automaticPhoneMotion&&wifiSyncMotion(d))}><i class={phaseColor(d)}></i></PhoneMark>{action?.id===d.id?({'toggle':'Меняем режим…','pause':'Останавливаем после файла…','resume':'Продолжаем…','cancel':'Останавливаем синхронизацию…','sync':'Запускаем проверку…','enroll':'Подключаем…','setup':'Настраиваем…'}[action.kind]):phaseLabel(d)}</span>
                        {#if d.enabled&&d.pause_pending&&currentTransfer(d)}<small class="wifi-detail">{currentTransfer(d)}</small>{/if}
                        {#if d.enabled&&d.pass_active&&wifiControl(d)==='running'&&!d.pause_pending&&['catalog_check','metadata_read','listing','comparing','syncing','saving','continuing'].includes(d.phase)}<small class="wifi-detail">{currentTransfer(d)||((d.phase==='syncing'||d.phase==='saving')?'Проверяем и сохраняем':'Сверяем медиатеку')}</small>{/if}
                        {#if d.enabled}
                            {#key d.archive}<WifiReconciliation device={d} {unreachable}/>{/key}
                        {/if}
                        {#if d.enabled&&!busy(d)&&['phone_wait','network_wait','trust_wait','usb_wait','metadata_wait','listing_wait','transfer_wait','archive_error','error','not_ready','partial'].includes(d.phase)&&!(d.phase==='partial'&&summary)&&userText(d.detail)}<small>{userText(d.detail)}</small>{/if}
                        {#if !busy(d)&&['phone_wait','network_wait','trust_wait','not_ready','error'].includes(d.phase)}<button type="button" class="repair-button" disabled={!!action||unreachable} on:click={()=>repair(d)}>Восстановить подключение</button>{/if}
                        {#if issue&&issueId===d.id}<small class="auto-error" role="alert">{issue}</small>{/if}
                    </div>
                    <div class="phone-actions">
                        {#if wifiCanResume(d)}<button type="button" class="sync-button wifi-flow" aria-label={'Продолжить Wi-Fi: '+d.label} title="Продолжить Wi-Fi" disabled={!!action||unreachable||!status.available} on:click={()=>control('resume',d.id)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" aria-hidden="true"><path d="m8 5 12 7-12 7z"/></svg></button>
                        {:else if wifiCanPause(d)||d.pause_pending}<button type="button" class="sync-button wifi-flow" aria-label={'Приостановить Wi-Fi: '+d.label} title={d.pause_pending?'Завершаем текущий файл':'Приостановить Wi-Fi'} disabled={!!action||unreachable||!status.available||!!d.pause_pending} on:click={()=>control('pause',d.id)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M8 5v14M16 5v14"/></svg></button>{/if}
                        {#if wifiCanCancel(d)}<button type="button" class="sync-button wifi-flow" aria-label={'Отменить Wi-Fi: '+d.label} title="Остановить текущую синхронизацию" disabled={!!action||unreachable||!status.available} on:click={()=>requestCancel(d.id)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m7 7 10 10M17 7 7 17"/></svg></button>{/if}
                        <button type="button" class="sync-button" aria-label={'Проверить сейчас: '+d.label} title="Полная сверка медиатеки iPhone" disabled={!!action||unreachable||!status.available||!d.enabled||busy(d)||wifiControl(d)!=='running'} on:click={()=>change('sync',d)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button>
                        <button type="button" class="auto-switch" class:on={d.enabled} role="switch" aria-label={'Автоимпорт: '+d.label} aria-checked={d.enabled} aria-busy={action?.id===d.id&&action.kind==='toggle'} title={d.enabled?'Выключить автоимпорт':'Включить автоимпорт'} disabled={!!action||unreachable||!d.enabled&&!status.available} on:click={()=>change('toggle',d)}><span></span></button>
                    </div>
                    {#if confirmCancelId===d.id}<div class="wifi-confirm" role="alert"><span>Остановить текущую синхронизацию? Сохранённые файлы останутся в архиве.</span><button class="secondary" type="button" on:click={()=>confirmCancelId=null}>Назад</button><button class="secondary wifi-stop" type="button" disabled={!!action||unreachable||!wifiCanCancel(d)} on:click={()=>control('cancel',d.id)}>Остановить</button></div>{/if}
                </article>
            {/each}
        </div>
    {:else if status?.available&&!unreachable}
        <p class="auto-empty">Пока нет добавленных устройств.</p>
    {/if}
    {#if status?.available&&!unreachable}
        {#if !status.devices.length||status.can_enroll}
            <p class="auto-help">Для первого подключения выберите архив и подключите разблокированный iPhone по USB.</p>
            {#if !archive}<p class="auto-status">Сначала выберите архив в настройках.</p>
            {:else if !status.can_enroll&&userText(status.reason)}<p class="auto-status">{userText(status.reason)}</p>{/if}
        {/if}

    {/if}
    {#if issue&&issueId===null}<p class="auto-error" role="alert">{issue}</p>{/if}
</section>
<CloudSyncHost {archive} {visible}/>
<dialog bind:this={setupModal} class="connection-dialog" aria-labelledby="connection-title" on:cancel|preventDefault={closeFlow}>
  {#if flow==='usb'}
    <div class="dialog-top"><h2 id="connection-title">{flowRepairId?'Восстановить подключение':'Подключить iPhone'}</h2><button type="button" class="dialog-close setup-first" aria-label="Закрыть" disabled={flowBusy} on:click={closeFlow}><svg viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M4 4l8 8m0-8-8 8"/></svg></button></div>
    <p class="dialog-subtitle">Разблокируйте iPhone или iPad, подключите по USB и подтвердите доверие к компьютеру.</p>
    <div class="connection-destination"><small>Архив</small><strong title={archive??undefined}>{archive?pathLabel(archive):'Сначала выберите папку архива в настройках'}</strong></div>
    {#if unreachable}<p class="dialog-note">Статус подключения пока недоступен. Дождитесь повторной проверки.</p>
    {:else if !status?.available}<p class="dialog-subtitle">Для первого подключения может потребоваться Apple Devices.</p><button type="button" class="secondary" disabled={!!action} on:click={openSetup}>Инструкция Apple</button>
    {:else if !status.can_enroll&&!flowBusy}<p class="dialog-note">Сейчас добавление недоступно. Проверьте архив и подключение iPhone.</p>{/if}
    {#if selectionNetworks.length>1}<div class="network-choice"><label for="apple-auto-network">Подключение компьютера к домашней сети</label><select id="apple-auto-network" bind:value={selectedIp} disabled={!!action}><option value="">Выберите подключение</option>{#each selectionNetworks as network}<option value={network.ip}>{networkTitle(network)}</option>{/each}</select><small class="network-hint">Выберите кабель или Wi-Fi, через который ПК подключён к тому же роутеру, что и iPhone.</small></div>{/if}
    <p class="dialog-note">По вашему разрешению iPixly включит или восстановит показ устройства по Wi-Fi. При восстановлении выберите прежний архив; другие настройки устройства не изменятся.</p>
    <footer class="dialog-actions"><button type="button" class="secondary" disabled={flowBusy} on:click={closeFlow}>Отмена</button><button type="button" class="auto-add usb-continue" disabled={!canUsb} on:click={enroll}><PhoneMark active={enrollmentMotion}/>{flowBusy?'Подключаем…':'Продолжить'}</button></footer>
  {/if}
  {#if flowError}<p class="auto-error dialog-error" role="alert">{flowError}</p>{/if}
</dialog>
<style>
.apple-auto{padding:14px 0 16px;border-bottom:1px solid var(--border-subtle);color:var(--text-primary);min-width:0}
.apple-auto-head{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}
.auto-title{display:flex;align-items:center;gap:9px;min-width:0;flex:1 1 245px}.auto-title>svg{width:26px;height:26px;flex:none;color:var(--text-secondary)}
.auto-title h3{margin:0;font-size:16px;letter-spacing:-.2px;font-weight:650}.auto-title p,.auto-help,.auto-status,.auto-empty{font-size:12px;line-height:1.45;color:var(--text-secondary);margin:4px 0 0;overflow-wrap:anywhere}
.auto-add,.secondary{display:inline-flex;align-items:center;justify-content:center;gap:5px;min-height:30px;border:1px solid var(--border);border-radius:7px;padding:5px 10px;color:var(--text-primary);background:var(--bg-secondary);cursor:pointer;white-space:nowrap;font:inherit;font-size:12px}
.auto-add{background:var(--accent-fill);border-color:transparent;color:var(--accent-on);font-weight:600}.auto-add svg{width:16px;height:16px}.auto-add:hover:not(:disabled){background:var(--accent-hover)}.secondary:hover:not(:disabled){background:var(--hover)}button:disabled{opacity:.45;cursor:default}
.auto-empty{padding:12px 0 2px;text-align:left}.auto-help{margin:12px 0 0}.setup-row{display:flex;align-items:center;flex-wrap:wrap;gap:6px 12px;padding:12px 0 2px}.setup-row p{flex:1 1 220px}
.phone-list{display:grid;gap:0;margin-top:10px;border:1px solid var(--border);border-radius:10px;overflow:hidden;background:var(--bg-secondary)}
.phone-row{display:grid;grid-template-columns:34px minmax(0,1fr) auto;align-items:start;gap:9px;padding:10px 12px;min-width:0;border-bottom:1px solid var(--border-subtle)}
.wifi-confirm{grid-column:1/-1;display:flex;flex-wrap:wrap;align-items:center;gap:6px;font-size:12px;padding:4px 0;color:var(--text-secondary)}.wifi-confirm span{flex:1 1 210px}.wifi-stop{color:var(--danger)}.phone-row:last-child{border-bottom:0}.phone-icon{width:32px;height:38px;display:grid;place-items:center;color:var(--text-secondary)}.phone-icon svg{width:27px;height:34px}
.phone-main{display:grid;gap:3px;min-width:0}.phone-main strong{font-size:14px;font-weight:630;line-height:1.3;overflow-wrap:anywhere}.phone-archive{font-size:11px;color:var(--text-secondary);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.phone-status{font-size:11px;color:var(--text-secondary);display:flex;align-items:center;gap:5px;flex-wrap:wrap}.phone-status i{width:7px;height:7px;border-radius:50%;background:var(--status-neutral);flex:none}.phone-status i.ready{background:var(--success)}.phone-status i.working{background:var(--status-working)}.phone-status i.error{background:var(--danger)}.phone-status i.partial{background:var(--status-warning)}.phone-main small{font-size:11px;color:var(--text-secondary);line-height:1.35;overflow-wrap:anywhere}
.repair-button{justify-self:start;border:0;background:transparent;color:var(--accent);font:inherit;font-size:11px;padding:2px 0;text-align:left;cursor:pointer}.repair-button:disabled{opacity:.5;cursor:default}
.phone-actions{display:flex;align-items:center;gap:8px;flex:none;padding-top:1px}.sync-button{display:grid;place-items:center;width:30px;height:30px;border:0;background:transparent;color:var(--text-secondary);padding:5px;border-radius:7px;cursor:pointer}.sync-button svg{width:19px;height:19px}.sync-button:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}
:global(#app) .apple-auto .phone-actions button.auto-switch{box-sizing:border-box;width:37px;height:21px;min-height:21px;min-width:37px;margin:0;padding:2px;border:0;border-radius:20px;display:flex;align-items:center;justify-content:flex-start;background:var(--border-strong);cursor:pointer;flex:none}:global(#app) .apple-auto .phone-actions button.auto-switch.on{background:var(--accent-fill)}.auto-switch span{width:17px;height:17px;background:white;border-radius:50%;box-shadow:0 1px 3px #0003;transition:transform .15s}.auto-switch.on span{transform:translateX(16px)}
.auto-error,.phone-main .auto-error{color:var(--danger);font-size:12px;overflow-wrap:anywhere}.network-choice{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-top:10px;font-size:12px;color:var(--text-secondary)}.network-choice select{flex:1;min-width:100px;max-width:280px;height:30px;border:1px solid var(--border);border-radius:7px;color:var(--text-primary);background:var(--bg-secondary);padding:4px 7px}
@media(max-width:530px){.phone-row{grid-template-columns:25px minmax(0,1fr) auto;gap:6px;padding:9px 7px}.phone-icon{width:25px}.phone-actions{gap:4px}.auto-title{flex-basis:200px}.auto-add{margin-left:auto}.phone-main strong{font-size:13px}.phone-icon svg{width:23px}}
@media(prefers-reduced-motion:reduce){.auto-switch span{transition:none}}
.connection-dialog{position:fixed;inset:0;margin:auto;width:min(420px,calc(100% - 32px));max-height:calc(100% - 32px);overflow:auto;box-sizing:border-box;background:var(--bg-secondary);color:var(--text-primary);border:1px solid var(--border);border-radius:14px;padding:18px;box-shadow:0 18px 50px #0005}.connection-dialog::backdrop{background:#0006;backdrop-filter:blur(4px)}.dialog-top{display:flex;justify-content:space-between;align-items:center;gap:8px}.dialog-top h2{font-size:17px;font-weight:650;margin:0;letter-spacing:-.2px}.dialog-close{box-sizing:border-box;border:1px solid transparent;background:var(--bg-grid);color:var(--text-secondary);width:28px;height:28px;min-width:28px;min-height:28px;border-radius:7px;display:grid;place-items:center;flex:none;padding:0;cursor:pointer}.dialog-close svg{display:block;width:14px;height:14px;pointer-events:none}.dialog-close:hover{color:var(--text-primary)}.dialog-subtitle{font-size:12px;color:var(--text-secondary);line-height:1.5;margin:10px 0 13px}.method-row{display:grid;grid-template-columns:30px minmax(0,1fr) 15px;gap:10px;align-items:center;width:100%;border:1px solid var(--border);border-radius:9px;text-align:left;padding:12px 10px;margin-top:8px;color:var(--text-primary);background:var(--bg-grid);cursor:pointer;font:inherit}.method-row:hover:not(:disabled){border-color:var(--accent)}.method-row:disabled{opacity:1;cursor:default;background:transparent;color:var(--text-secondary)}.method-row strong{display:block;font-size:13px;font-weight:600}.method-row small{display:block;font-size:11px;line-height:1.4;color:var(--text-secondary);margin-top:3px}.method-row em{display:inline-block;font-size:10px;font-weight:500;font-style:normal;border:1px solid var(--border);border-radius:5px;padding:1px 5px;margin-left:3px;color:var(--text-secondary)}.method-icon{display:grid;place-items:center;color:var(--accent);width:30px;height:30px}.method-icon svg{width:22px;height:22px}.experimental .method-icon{color:var(--text-secondary)}.connection-destination{display:grid;gap:4px;border:1px solid var(--border);background:var(--bg-grid);border-radius:8px;padding:9px 10px;font-size:12px;min-width:0}.connection-destination small{color:var(--text-secondary);font-size:10px}.connection-destination strong{font-weight:550;overflow-wrap:anywhere}.dialog-note{font-size:11px;line-height:1.5;color:var(--text-secondary);margin:13px 0}.dialog-actions{display:flex;justify-content:flex-end;gap:8px;margin-top:14px}.dialog-actions button{min-height:32px}.dialog-error{font-size:12px;line-height:1.4;margin:12px 0 0}.connection-dialog .network-choice select{max-width:none}.connection-dialog .network-choice{display:grid;gap:5px}.connection-dialog .network-choice label{font-size:11px}.network-hint{font-size:11px;line-height:1.4;color:var(--text-secondary)}.connection-dialog .network-choice select{width:100%}.connection-dialog button:focus-visible{outline:2px solid var(--accent);outline-offset:2px}@media(max-width:500px){.connection-dialog{padding:14px}.method-row{padding:10px 8px}.method-row em{margin-left:0}.dialog-actions{flex-wrap:wrap}.dialog-actions button{flex:1}}
</style>
