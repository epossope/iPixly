<script lang="ts">
    import {onMount} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import QueueToggle from './QueueToggle.svelte';
    import {archiveDisplay,cloudControls,scopedStatus,type CloudSyncTarget,type CloudSyncStatus,type CloudSyncAction} from './cloudSync';
    import {sameArchive} from './wifiTransfer';

    export let archive: string;
    type Entry = [CloudSyncTarget, CloudSyncStatus];
    let rows: Entry[] = [];
    let stopped = false, refreshing = false, pending = '', error = '';
    $: others = rows.filter(([target, status]) =>
        !sameArchive(target.archive, archive) && scopedStatus(target, target.archive, status));

    async function refresh() {
        if (stopped || refreshing) return;
        refreshing = true;
        try {
            const snapshot = await invoke<Entry[]>('cloud_sync_queue');
            if (!stopped) rows = snapshot;
        } catch {
            if (!stopped) rows = [];
        } finally { refreshing = false; }
    }

    async function act(action: CloudSyncAction) {
        if (pending || stopped) return;
        pending = action.scope.binding_token;
        error = '';
        try { await invoke('cloud_sync_action', {action}); }
        catch { if (!stopped) error = 'Не удалось изменить очередь iCloud. Повторите.'; }
        finally { pending = ''; void refresh(); }
    }

    onMount(() => {
        void refresh();
        const timer = setInterval(refresh, 2000);
        return () => { stopped = true; clearInterval(timer); };
    });
</script>

{#each others as [target, status] (target.scope.binding_token)}
    {@const controls = cloudControls(status)}
    <div class="background-cloud" aria-label="Режим iCloud для другого архива">
        <span title={target.archive}>iCloud · {archiveDisplay(target.archive)}</span>
        <small>{status.pause_pending?'Приостанавливаем…':status.paused?'На паузе':status.phase==='network_unavailable'?'Ожидаем сеть':status.active?'Синхронизация':!status.enabled?'Автосинхронизация выключена':status.phase==='reauthenticate'?'Требуется вход':'Ожидает проверки'}</small>
        {#if status.progress_current!==false && status.progress?.library_count!=null}
            <small>{status.progress.scanned_assets.toLocaleString('ru-RU')} / {status.progress.library_count.toLocaleString('ru-RU')} проверено</small>
        {/if}
        <QueueToggle action={controls.resume?'resume':controls.pause?'pause':'none'} busy={pending===target.scope.binding_token} disabled={!!pending} on:toggle={e=>act({kind:e.detail==='resume'?'resume':'pause',scope:target.scope})}/>
        {#if status.active&&status.enabled&&!status.pause_pending}
            <button type="button" disabled={!!pending} on:click={()=>act({kind:'set_enabled',enabled:false,scope:target.scope})}>Остановить</button>
        {:else if !status.enabled&&!status.active&&status.session==='authenticated'}
            <button type="button" disabled={!!pending} on:click={()=>act({kind:'set_enabled',enabled:true,scope:target.scope})}>Включить автоимпорт</button>
        {/if}
    </div>
{/each}
{#if error}<small role="alert">{error}</small>{/if}

<style>
    .background-cloud{display:flex;flex-wrap:wrap;align-items:center;gap:8px;padding:6px 10px;border:1px solid var(--border-subtle);border-radius:9px}
    .background-cloud span{min-width:0;overflow-wrap:anywhere}
    .background-cloud small{color:var(--text-secondary)}
    button{font:inherit;color:var(--text-secondary);background:transparent;border:1px solid var(--border-subtle);border-radius:6px;padding:4px 8px}
    button:not(:disabled){cursor:pointer}
</style>
