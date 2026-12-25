<script lang="ts">
    import {onMount,onDestroy} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import type {LanInterface} from './wifi-connect';
    export let archive:string|null=null;
    type Device={id:string;label:string;archive:string;enabled:boolean;phase:string;detail:string|null;last_sync:string|null;queued:number};
    type Status={devices:Device[];can_enroll:boolean;available:boolean;reason:string|null};
    let status:Status|null=null;
    let waiting=true,unreachable=false,disposed=false,refreshing=false;
    let action:{id:string|null;kind:'enroll'|'toggle'|'sync'|'setup'}|null=null;
    let issue='',issueId:string|null=null;
    let selectionNetworks:LanInterface[]=[],selectedIp='',selectionArchive:string|null=null;
    let generation=0,timer:ReturnType<typeof setInterval>|undefined;
    const phases:Record<string,string>={waiting:'Ожидаем iPhone',checking:'Проверяем связь',syncing:'Проверяем новые файлы',paused:'Приостановлено',error:'Не удалось подключиться',ready:'Готов к подключению',not_ready:'Нужно настроить подключение'};
    function phaseLabel(d:Device){return !d.enabled?'Автоимпорт выключен':phases[d.phase]??'Статус уточняется'}
    function phaseColor(d:Device){return !d.enabled?'off':d.phase==='error'?'error':d.phase==='checking'||d.phase==='syncing'?'working':d.phase==='ready'?'ready':'waiting'}
    function pathLabel(p:string){return p.replace(/^\\\\\?\\UNC\\/i,'\\\\').replace(/^\\\\\?\\/,'')}
    function lastSync(value:string|null){
        if(!value)return '';
        const date=new Date(value);return Number.isNaN(date.getTime())?'':new Intl.DateTimeFormat('ru-RU',{dateStyle:'short',timeStyle:'short'}).format(date);
    }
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
    async function change(kind:'toggle'|'sync',d:Device){
        if(disposed||action||unreachable||!status||kind==='toggle'&&!d.enabled&&!status.available||kind==='sync'&&(!d.enabled||!status.available||['syncing','checking'].includes(d.phase)))return;
        const ticket=++generation;action={id:d.id,kind};issue='';issueId=null;
        try{
            const result=await invoke<Status>(kind==='toggle'?'apple_auto_set_enabled':'apple_auto_sync_now',kind==='toggle'?{id:d.id,enabled:!d.enabled}:{id:d.id});
            if(!disposed&&ticket===generation)apply(result);
        }catch(e){if(!disposed&&ticket===generation){issue=failure(e,kind==='toggle'?'Не удалось изменить режим. Повторите.':'Не удалось запустить проверку. Повторите.');issueId=d.id}}
        finally{if(ticket===generation){action=null;void refresh()}}
    }
    function clearNetworks(){selectionNetworks=[];selectedIp='';selectionArchive=null}
    $: if(selectionArchive&&archive!==selectionArchive)clearNetworks();
    async function enroll(){
        if(disposed||action||unreachable||!archive||!status?.available||!status.can_enroll||selectionNetworks.length>1&&!selectedIp)return;
        const ticket=++generation,root=archive;
        // The adapter picker is entered only on the explicit Add action. The
        // backend independently verifies physical/private LAN and USB identity.
        action={id:null,kind:'enroll'};issue='';issueId=null;
        try{
            let ip:string|null=selectedIp||null;
            if(!ip){
                const networks=await invoke<LanInterface[]>('apple_auto_interfaces');
                if(disposed||ticket!==generation||archive!==root)return;
                if(networks.length>1){selectionNetworks=networks;selectionArchive=root;return}
                ip=networks.length===1?networks[0].ip:null;
            }
            if(disposed||ticket!==generation||archive!==root)return;
            const result=await invoke<Status>('apple_auto_enroll',{lanIp:ip});
            if(!disposed&&ticket===generation){apply(result);clearNetworks()}
        }catch(e){if(!disposed&&ticket===generation){issue=failure(e,'Не удалось добавить iPhone. Проверьте USB, доверие и домашнюю сеть.');issueId=null}}
        finally{if(ticket===generation){action=null;void refresh()}}
    }
    async function openSetup(){
        if(action)return;
        action={id:null,kind:'setup'};issue='';issueId=null;
        try{await invoke('apple_auto_open_setup')}
        catch{if(!disposed)issue='Откройте Microsoft Store и найдите Apple Devices. Затем вернитесь в iPixly.'}
        finally{action=null}
    }
    onMount(()=>{void refresh();timer=setInterval(()=>void refresh(),5000)});
    onDestroy(()=>{disposed=true;generation++;clearInterval(timer)});
</script>
<section class="apple-auto" aria-label="Автоимпорт с iPhone">
    <div class="apple-auto-head">
        <div class="auto-title"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="2" width="12" height="20" rx="3"/><path d="M9 4h4M10 19h2M18.5 8.5a5 5 0 0 1 3 4.5M18.5 12.5a1.4 1.4 0 0 1 .8 1.2"/></svg><div><h3>Автоимпорт с iPhone</h3><p>Новые фото и видео в выбранный архив по домашней сети.</p></div></div>
        <button type="button" class="auto-add" disabled={!!action||unreachable||!archive||!status?.available||!status.can_enroll||selectionNetworks.length>1&&!selectedIp} on:click={enroll}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>{action?.kind==='enroll'?'Добавляем…':'Добавить iPhone'}</button>
    </div>
    {#if waiting}<p class="auto-status" role="status">Проверяем возможность подключения…</p>
    {:else if unreachable}<p class="auto-status" role="status">Статус автоимпорта недоступен. Повторяем проверку.</p>
    {:else if status&&!status.available}
        <div class="setup-row"><p class="auto-status">{userText(status.reason)||'Для подключения нужен Apple Devices и доверенный iPhone.'}</p><button type="button" class="secondary" disabled={!!action} on:click={openSetup}>Настроить Apple Devices</button></div>
    {/if}
    {#if status?.devices.length}
        <div class="phone-list">
            {#each status.devices as d(d.id)}
                <article class="phone-row" aria-label={d.label}>
                    <div class="phone-icon"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M11 19h2"/></svg></div>
                    <div class="phone-main">
                        <strong>{d.label||'iPhone'}</strong>
                        <span class="phone-archive" title={pathLabel(d.archive)}>Архив: {pathLabel(d.archive)}</span>
                        <span class="phone-status" role="status"><i class={phaseColor(d)}></i>{action?.id===d.id?(action.kind==='toggle'?'Изменяем режим…':'Запускаем проверку…'):phaseLabel(d)}{#if d.queued>0} · В очереди: {d.queued.toLocaleString('ru-RU')}{/if}</span>
                        {#if userText(d.detail)}<small>{userText(d.detail)}</small>{/if}
                        {#if lastSync(d.last_sync)}<small>Последняя проверка: {lastSync(d.last_sync)}</small>{/if}
                        {#if issue&&issueId===d.id}<small class="auto-error" role="alert">{issue}</small>{/if}
                    </div>
                    <div class="phone-actions">
                        <button type="button" class="sync-button" aria-label={'Проверить сейчас: '+d.label} title="Проверить новые файлы сейчас" disabled={!!action||unreachable||!status.available||!d.enabled||['checking','syncing'].includes(d.phase)} on:click={()=>change('sync',d)}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button>
                        <button type="button" class="auto-switch" class:on={d.enabled} role="switch" aria-label={'Автоимпорт: '+d.label} aria-checked={d.enabled} aria-busy={action?.id===d.id&&action.kind==='toggle'} title={d.enabled?'Выключить автоимпорт':'Включить автоимпорт'} disabled={!!action||unreachable||!d.enabled&&!status.available} on:click={()=>change('toggle',d)}><span></span></button>
                    </div>
                </article>
            {/each}
        </div>
    {:else if status?.available&&!unreachable}
        <p class="auto-empty">Пока нет добавленных устройств.</p>
    {/if}
    {#if status?.available&&!unreachable}
        <p class="auto-help">Первый раз выберите архив, подключите и разблокируйте iPhone по USB. Нажмите «Добавить iPhone» — iPixly настроит Wi-Fi.</p>
        {#if !archive}<p class="auto-status">Сначала выберите архив в настройках.</p>
        {:else if !status.can_enroll&&userText(status.reason)}<p class="auto-status">{userText(status.reason)}</p>{/if}
        {#if selectionNetworks.length>1}<div class="network-choice"><label for="apple-auto-network">Домашняя сеть</label><select id="apple-auto-network" bind:value={selectedIp} disabled={!!action}><option value="">Выбрать сеть</option>{#each selectionNetworks as network,index}<option value={network.ip}>{network.label} ({index+1})</option>{/each}</select><button type="button" class="secondary" on:click={clearNetworks} disabled={!!action}>Отмена</button></div>{/if}
    {/if}
    {#if issue&&issueId===null}<p class="auto-error" role="alert">{issue}</p>{/if}
</section>
<style>
.apple-auto{padding:14px 0 16px;border-bottom:1px solid var(--border-subtle);color:var(--text-primary);min-width:0}
.apple-auto-head{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}
.auto-title{display:flex;align-items:center;gap:9px;min-width:0;flex:1 1 245px}.auto-title>svg{width:26px;height:26px;flex:none;color:var(--text-secondary)}
.auto-title h3{margin:0;font-size:16px;letter-spacing:-.2px;font-weight:650}.auto-title p,.auto-help,.auto-status,.auto-empty{font-size:12px;line-height:1.45;color:var(--text-secondary);margin:4px 0 0;overflow-wrap:anywhere}
.auto-add,.secondary{display:inline-flex;align-items:center;justify-content:center;gap:5px;min-height:30px;border:1px solid var(--border);border-radius:7px;padding:5px 10px;color:var(--text-primary);background:var(--bg-secondary);cursor:pointer;white-space:nowrap;font:inherit;font-size:12px}
.auto-add{background:var(--accent-fill);border-color:transparent;color:var(--accent-on);font-weight:600}.auto-add svg{width:16px;height:16px}.auto-add:hover:not(:disabled){background:var(--accent-hover)}.secondary:hover:not(:disabled){background:var(--hover)}button:disabled{opacity:.45;cursor:default}
.auto-empty{padding:12px 0 2px;text-align:left}.auto-help{margin:12px 0 0}.setup-row{display:flex;align-items:center;flex-wrap:wrap;gap:6px 12px;padding:12px 0 2px}.setup-row p{flex:1 1 220px}
.phone-list{display:grid;gap:0;margin-top:10px;border:1px solid var(--border);border-radius:10px;overflow:hidden;background:var(--bg-secondary)}
.phone-row{display:grid;grid-template-columns:34px minmax(0,1fr) auto;align-items:center;gap:9px;padding:10px 12px;min-width:0;border-bottom:1px solid var(--border-subtle)}
.phone-row:last-child{border-bottom:0}.phone-icon{width:32px;height:38px;display:grid;place-items:center;color:var(--text-secondary)}.phone-icon svg{width:27px;height:34px}
.phone-main{display:grid;gap:3px;min-width:0}.phone-main strong{font-size:14px;font-weight:630;line-height:1.3;overflow-wrap:anywhere}.phone-archive{font-size:11px;color:var(--text-secondary);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.phone-status{font-size:11px;color:var(--text-secondary);display:flex;align-items:center;gap:5px;flex-wrap:wrap}.phone-status i{width:7px;height:7px;border-radius:50%;background:var(--status-neutral);flex:none}.phone-status i.ready{background:var(--success)}.phone-status i.working{background:var(--status-working)}.phone-status i.error{background:var(--danger)}.phone-main small{font-size:11px;color:var(--text-secondary);line-height:1.35;overflow-wrap:anywhere}
.phone-actions{display:flex;align-items:center;gap:8px;flex:none}.sync-button{display:grid;place-items:center;width:30px;height:30px;border:0;background:transparent;color:var(--text-secondary);padding:5px;border-radius:7px;cursor:pointer}.sync-button svg{width:19px;height:19px}.sync-button:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}
:global(#app) .apple-auto .phone-actions button.auto-switch{box-sizing:border-box;width:37px;height:21px;min-height:21px;min-width:37px;margin:0;padding:2px;border:0;border-radius:20px;display:flex;align-items:center;justify-content:flex-start;background:var(--border-strong);cursor:pointer;flex:none}:global(#app) .apple-auto .phone-actions button.auto-switch.on{background:var(--accent-fill)}.auto-switch span{width:17px;height:17px;background:white;border-radius:50%;box-shadow:0 1px 3px #0003;transition:transform .15s}.auto-switch.on span{transform:translateX(16px)}
.auto-error,.phone-main .auto-error{color:var(--danger);font-size:12px;overflow-wrap:anywhere}.network-choice{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-top:10px;font-size:12px;color:var(--text-secondary)}.network-choice select{flex:1;min-width:100px;max-width:280px;height:30px;border:1px solid var(--border);border-radius:7px;color:var(--text-primary);background:var(--bg-secondary);padding:4px 7px}
@media(max-width:530px){.phone-row{grid-template-columns:25px minmax(0,1fr) auto;gap:6px;padding:9px 7px}.phone-icon{width:25px}.phone-actions{gap:4px}.auto-title{flex-basis:200px}.auto-add{margin-left:auto}.phone-main strong{font-size:13px}.phone-icon svg{width:23px}}
@media(prefers-reduced-motion:reduce){.auto-switch span{transition:none}}
</style>
