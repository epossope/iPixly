<script lang="ts">
    import { invoke } from '@tauri-apps/api/core';
    import { createEventDispatcher } from 'svelte';
    export let archivePath: string;
    const dispatch = createEventDispatcher();
    type Report = {
        scanned:number; imported_missing:boolean; skipped_non_media:number; indexed:number; already_indexed:number; duplicates:number;
        conflicts:number; skipped_unsafe:number; unreadable:number;
    };
    let scanning = false;
    let report: Report | null = null;
    let error = '';
    async function recover() {
        if (scanning) return;
        scanning = true;
        error = '';
        report = null;
        try {
            const result = await invoke<Report|null>('recover_archive', { archivePath });
            if (result) {
                report = result;
                dispatch('done');
            }
        } catch(e) {
            error = String(e);
        } finally { scanning = false; }
    }
</script>
<div class="repair">
    <h2>Восстановление медиатеки</h2>
    <p>Если переустановили iPixly или потеряли каталог, откройте прежнюю папку архива. Программа может снова добавить уже сохранённые оригиналы из <code>imported/</code>.</p>
    <p>Файлы останутся на своих местах. Ничего не копируем, не переименовываем и не удаляем. В существующем каталоге записи не заменяются. Точные дубликаты останутся на диске, но в каталоге появятся один раз.</p>
    <p>Утраченные альбомы, избранное, скрытые и даты съёмки не восстанавливаются из имён файлов. У новых восстановленных записей дата съёмки неизвестна. Пары Live Photo не угадываются.</p>
    <button type="button" class="repair-button" on:click={recover} disabled={scanning}>
        {scanning ? 'Проверяем файлы и SHA-256…' : 'Выбрать папку архива и восстановить каталог'}
    </button>
    {#if scanning}<p role="status">Проверка большого архива может занять некоторое время. Дождитесь её завершения.</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if report}
        <div class="report" role="status">
            <strong>{report.imported_missing ? "Папка imported не найдена" : "Проверка завершена"}</strong>
            <dl>
                <dt>Проверено медиафайлов</dt><dd>{report.scanned}</dd>
                <dt>Добавлено в каталог</dt><dd>{report.indexed}</dd>
                <dt>Уже были в каталоге</dt><dd>{report.already_indexed}</dd>
                <dt>Точные дубликаты (не удалены)</dt><dd>{report.duplicates}</dd>
                <dt>Конфликты с существующим каталогом</dt><dd>{report.conflicts}</dd>
                <dt>Пропущено файлов других типов</dt><dd>{report.skipped_non_media}</dd>
                <dt>Небезопасные пути пропущены</dt><dd>{report.skipped_unsafe}</dd>
                <dt>Не удалось проверить файлы</dt><dd>{report.unreadable}</dd>
            </dl>
            {#if report.imported_missing}
                <p>Выберите прежнюю корневую папку iPixly, в которой есть imported. Ничего не создано внутри imported.</p>
            {:else if report.conflicts || report.unreadable || report.skipped_unsafe}
                <p>Не все файлы удалось добавить. Существующие записи и оригиналы не изменялись.</p>
            {/if}
        </div>
    {/if}
</div>
<style>
    .repair { margin: 24px; max-width: 760px; line-height: 1.6; }
    .repair-button { border: 0; border-radius: 8px; padding: 10px 16px; background:var(--accent-fill); color:white; font:inherit; cursor:pointer; }
    .repair-button:disabled { opacity:.5; cursor:wait; }
    .report { margin-top:20px; padding:14px; border:1px solid var(--border); border-radius:10px; }
    dl { display:grid; grid-template-columns:minmax(0,1fr) auto; gap:6px 20px; }
    dd { margin:0; font-weight:600; }
    .error { color:var(--danger); }
</style>