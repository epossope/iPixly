<script lang="ts">
    import {coverageBreakdown,sourceGap,type WifiCoverage,type WifiDevice} from './wifiTransfer';
    export let device:WifiDevice;
    export let unreachable=false;
    // Stable, previously completed snapshot, scoped by the parent's exact
    // device and archive key; never infer fresh coverage from partial batches.
    let previous:WifiCoverage|null=null;
    $: current=coverageBreakdown(device.coverage);
    $: if(current&&device.coverage)previous=device.coverage;
    $: checking=!!device.pass_active||!!device.active;
    $: snapshot=current?device.coverage:(checking?previous:null);
    $: summary=coverageBreakdown(snapshot);
    $: prior=!!summary&&(!current||checking||unreachable||device.revision_only||device.phase==='recent_ready');
    $: gap=sourceGap(snapshot);
    $: pending=summary?summary.unconfirmed+summary.outside:0;
    // These two sets are disjoint. Association in Apple's metadata is NOT
    // proof an original is available in iCloud, or lost from the iPhone.
    $: linked=summary?(snapshot?.outside_cpl??0)+(gap?.cloud_linked??0):0;
    $: other=Math.max(0,pending-linked);
    const fmt=(n:number)=>n.toLocaleString('ru-RU');
    const count=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0;
    const proportion=(n:number,total:number)=>total>0?String(n/total*100)+'%':'0%';
</script>

<div class="reconciliation">
    {#if summary}
        <div class="coverage-summary">
            <div class="coverage-line" class:incomplete={summary.unconfirmed>0}>
                <span class="headline">В архиве <strong>{fmt(summary.saved)} <span>из {fmt(summary.total)}</span></strong> <span class="unit">объектов</span></span>
            </div>
            <small class="coverage-caption">{prior?'По предыдущей полной сверке':'Подтверждено текущей полной сверкой'}{prior&&checking?' · Проверяем снова':''}</small>
            {#if summary.total>0}
                <div class="coverage-bar" aria-hidden="true">
                    {#if summary.saved}<span class="saved" style:width={proportion(summary.saved,summary.total)}></span>{/if}
                    {#if summary.unconfirmed}<span class="unconfirmed" style:width={proportion(summary.unconfirmed,summary.total)}></span>{/if}
                    {#if summary.outside}<span class="outside" style:width={proportion(summary.outside,summary.total)}></span>{/if}
                    {#if summary.removed}<span class="removed" style:width={proportion(summary.removed,summary.total)}></span>{/if}
                </div>
            {/if}
            {#if pending}
                <p class="coverage-message">Не подтверждено <b>{fmt(pending)}</b> объектов.{linked?' Часть может быть в iCloud.':''}</p>
                {#if linked}<small class="cloud-gap">Связаны с iCloud: <b>{fmt(linked)}</b>{#if other} · Другие или не установлено: <b>{fmt(other)}</b>{/if}</small>
                {:else}<small class="cloud-gap">Причина пока не установлена.</small>{/if}
            {:else if summary.total===0}<p class="coverage-message">В этой сверке нет объектов.</p>{/if}
            {#if summary.removed}<small class="removed-caption">Удалено вами: {fmt(summary.removed)}.</small>{/if}
        </div>
    {:else}
        <small class="coverage-line">Полнота медиатеки ещё не подтверждена.{checking?' Сверяем объекты…':''}</small>
    {/if}
    {#if device.counts&&count(device.counts.new_files)&&device.counts.new_files>0}
        <small class="wifi-new">Новых файлов {checking?'сейчас':'за последнюю проверку'}: <b>{fmt(device.counts.new_files)}</b></small>
    {/if}
</div>

<style>
.reconciliation{min-width:0;color:var(--text-secondary);font-size:11px;line-height:1.4;margin-top:5px}
.coverage-summary{display:grid;gap:5px;min-width:0}
.coverage-line{color:var(--text-primary);font-size:12px}
.headline{display:flex;align-items:baseline;gap:3px 6px;flex-wrap:wrap}
.headline strong{font-size:18px;font-weight:650;font-variant-numeric:tabular-nums;letter-spacing:-.4px}
.headline strong span{font-size:13px;font-weight:550;color:var(--text-secondary);white-space:nowrap}
.unit{font-size:11px;color:var(--text-secondary)}
.coverage-caption,.removed-caption,.cloud-gap,.wifi-new{font-size:11px;color:var(--text-secondary)}
.coverage-bar{display:flex;width:100%;max-width:360px;height:5px;border-radius:10px;overflow:hidden;background:var(--border-strong)}
.coverage-bar span{display:block;height:100%;flex:none}
.saved{background:var(--accent-fill)}
.unconfirmed{background:var(--status-warning,var(--warning))}
.outside{background:var(--border-strong)}
.removed{background:var(--text-tertiary)}
.coverage-message{margin:1px 0 0;font-size:12px;color:var(--text-primary);overflow-wrap:anywhere}
.coverage-message b,.cloud-gap b,.wifi-new b{font-weight:650;font-variant-numeric:tabular-nums}
.wifi-new{display:block;margin-top:4px}
</style>
