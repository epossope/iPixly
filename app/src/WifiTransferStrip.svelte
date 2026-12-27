<script lang="ts">
    import {createEventDispatcher} from 'svelte';
    import {wifiVisible,wifiBrief,wifiCanPause,wifiCanResume,wifiCanCancel,type WifiStatus,type WifiAction,type WifiControl} from './wifiTransfer';
    export let status:WifiStatus|null=null;
    export let action:WifiAction|null=null;
    export let unreachable=false;
    const dispatch=createEventDispatcher();
    $: devices=status?.devices.filter(wifiVisible)??[];
    $: single=devices.length===1?devices[0]:null;
    $: label=single?wifiBrief(single):devices.length+' iPhone';
    $: count=single?.counts?.new_files;
    $: pending=!!action||unreachable||!status?.available;
    function send(kind:WifiControl){if(single&&!pending)dispatch('control',{id:single.id,kind})}
</script>
{#if devices.length}
<div class="wifi-transfer-strip" aria-label="Передача по Wi-Fi">
    <button type="button" class="wifi-open" title="Открыть приём по Wi-Fi" aria-label="Открыть приём по Wi-Fi" on:click={()=>dispatch('open')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M3 9a14 14 0 0 1 18 0M6 12.5a9 9 0 0 1 12 0M9 16a5 5 0 0 1 6 0"/><circle cx="12" cy="19" r="1" fill="currentColor" stroke="none"/></svg><strong>Wi-Fi</strong></button>
    <div class="wifi-mini-state" role="status" title={unreachable?'Статус временно недоступен':label}><span class="wifi-dot" class:paused={single?.queue_control!=='running'&&single?.queue_control!=null} class:pending={!!single?.pause_pending}></span><span>{unreachable?'Нет статуса':label}</span>{#if typeof count==='number'&&Number.isSafeInteger(count)&&count>=0}<small>{count.toLocaleString('ru-RU')} файлов</small>{/if}</div>
    {#if single}
        {#if wifiCanResume(single)}<button type="button" class="wifi-mini-control" disabled={pending} title="Продолжить Wi-Fi" aria-label="Продолжить Wi-Fi" on:click={()=>send('resume')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" aria-hidden="true"><path d="m8 5 12 7-12 7z"/></svg></button>
        {:else}<button type="button" class="wifi-mini-control" disabled={pending||!wifiCanPause(single)} title={single.pause_pending?'Завершаем текущий файл':'Приостановить Wi-Fi'} aria-label="Приостановить Wi-Fi" on:click={()=>send('pause')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M8 5v14M16 5v14"/></svg></button>{/if}
        <button type="button" class="wifi-mini-control" disabled={pending||!wifiCanCancel(single)} title="Остановить текущую синхронизацию" aria-label="Отменить Wi-Fi" on:click={()=>send('cancel')}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m7 7 10 10M17 7 7 17"/></svg></button>
    {/if}
</div>
{/if}
<style>
.wifi-transfer-strip{display:flex;align-items:center;gap:5px;flex:0 1 auto;min-width:0;padding:0 7px;border-left:1px solid var(--border-subtle);font-size:11px;white-space:nowrap;color:var(--text-secondary)}
button{font:inherit;color:inherit;background:transparent;border:0;border-radius:5px;display:flex;align-items:center;justify-content:center;gap:4px;padding:3px;cursor:pointer;flex:none}button:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}button:disabled{opacity:.45;cursor:default}svg{width:16px;height:16px;pointer-events:none}strong{color:var(--text-primary);font-weight:600}.wifi-mini-control{width:24px;height:24px}.wifi-mini-state{display:flex;align-items:center;min-width:0;gap:5px}.wifi-mini-state>span:nth-child(2){min-width:0;overflow:hidden;text-overflow:ellipsis}.wifi-dot{width:6px;height:6px;flex:none;border-radius:50%;background:var(--status-working)}.wifi-dot.paused,.wifi-dot.pending{background:var(--status-neutral)}.wifi-mini-state small{font-size:10px;color:var(--text-secondary)}
@media(max-width:970px){.wifi-mini-state small{display:none}}@media(max-width:780px){.wifi-mini-state>span:nth-child(2){display:none}.wifi-transfer-strip{gap:2px;padding:0 4px}}
</style>
