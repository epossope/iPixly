<script lang="ts" context="module">
    export type BackgroundManual = {
        archive: string;
        progress: {paused:boolean; running:boolean};
        pending: number;
        done: number;
        failed: number;
        objects: [number,number] | null;
        resetting: boolean;
    };
</script>

<script lang="ts">
    import {createEventDispatcher} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import {archiveDisplay} from './cloudSync';
    import QueueToggle from './QueueToggle.svelte';

    export let rows: BackgroundManual[] = [];
    let busy = '', confirm = '', error = '';
    const dispatch = createEventDispatcher<{changed:void}>();

    async function change(row: BackgroundManual, action: 'pause'|'resume'|'cancel') {
        if (busy) return;
        busy = row.archive;
        confirm = '';
        error = '';
        try { await invoke('background_manual_action', {archive:row.archive,action}); }
        catch(e) { error = typeof e==='string'?e:'Не удалось изменить очередь.'; }
        finally { busy = ''; dispatch('changed'); }
    }
    const fmt = (count: number) => count.toLocaleString('ru-RU');
</script>

{#each rows as row (row.archive)}
    <section aria-label="Ручной импорт в другом архиве">
        <strong title={row.archive}>USB / ПК · {archiveDisplay(row.archive)}</strong>
        <small>{row.resetting?'Останавливаем…':row.progress.paused&&row.pending?'На паузе':row.pending?'Импорт':row.failed?'Есть ошибки':'Готово'}</small>
        <small>{row.objects?fmt(row.objects[0])+' / '+fmt(row.objects[1])+' объектов':fmt(row.done)+' готово · '+fmt(row.pending)+' файлов в очереди'}</small>
        <QueueToggle action={row.pending?row.progress.paused?'resume':'pause':'none'} disabled={!!busy||row.resetting} busy={busy===row.archive} on:toggle={e=>change(row,e.detail==='resume'?'resume':'pause')}/>
        {#if row.pending && confirm!==row.archive}
            <button type="button" disabled={!!busy||row.resetting} on:click={()=>confirm=row.archive}>Отменить</button>
        {/if}
        {#if confirm===row.archive}
            <div role="alert">
                <span>Отменить оставшиеся задания этого архива? Сохранённые файлы останутся.</span>
                <button type="button" on:click={()=>confirm=''}>Оставить</button>
                <button type="button" disabled={!!busy||row.resetting} on:click={()=>change(row,'cancel')}>Отменить задания</button>
            </div>
        {/if}
    </section>
{/each}
{#if error}<small role="alert">{error}</small>{/if}

<style>
    section{display:flex;flex-wrap:wrap;align-items:center;gap:8px;padding:6px 10px;border:1px solid var(--border-subtle);border-radius:9px}
    strong{font-size:12px;min-width:0;overflow-wrap:anywhere}
    small,div{font-size:12px;color:var(--text-secondary)}
    div{flex:1 0 100%;display:flex;flex-wrap:wrap;gap:8px;align-items:center}
    button{font:inherit;color:inherit;background:var(--bg-grid);border:1px solid var(--border);border-radius:6px;padding:4px 8px}
    button:not(:disabled){cursor:pointer}
</style>
