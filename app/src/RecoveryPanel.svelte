<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import { invoke } from '@tauri-apps/api/core';
    import { createEventDispatcher } from 'svelte';
    export let archivePath: string;
    const dispatch = createEventDispatcher();
    type Report = {
        scanned:number; quick_matched:number; hashed:number; full_verify:boolean;
        imported_missing:boolean; skipped_non_media:number; indexed:number; already_indexed:number; duplicates:number;
        conflicts:number; skipped_unsafe:number; unreadable:number;
    };
    let scanning: 'browse'|'recover'|'full'|null = null;
    let report: Report | null = null;
    let error = '';
    async function browse() {
        if(scanning) return;
        scanning='browse'; error='';
        try {
            await invoke('refresh_folder_browse',{archivePath});
            dispatch('browse');
        } catch(e) { error=String(e); }
        finally { scanning=null; }
    }
    async function recover(fullVerify=false) {
        if(scanning) return;
        scanning=fullVerify?'full':'recover'; error=''; report=null;
        try {
            const result=await invoke<Report|null>('recover_archive',{archivePath,fullVerify});
            if(result) { report=result; dispatch('done'); }
        } catch(e) { error=String(e); }
        finally { scanning=null; }
    }
</script>
<div class="repair">
    <h2>Обновление медиатеки</h2>
    <div class="card">
        <h3>Обновить список файлов</h3>
        <p>Обновить список фото и видео в выбранной папке.</p>
        <button type="button" class="repair-button" on:click={browse} disabled={!!scanning}>
            {scanning==='browse'?'Обновляем…':'Обновить медиатеку'}
        </button>
    </div>
    <div class="card">
        <h3>Восстановить каталог</h3>
        <p>Если каталог повреждён или потерян. Оригиналы останутся на месте.</p>
        <button type="button" class="btn" on:click={()=>recover(false)} disabled={!!scanning}>
            {scanning==='recover'?'Восстанавливаем каталог…':'Быстрое восстановление…'}
        </button>
        <details>
            <summary>Расширенная проверка</summary>
            <p>Проверка целостности всех импортированных оригиналов (SHA-256). Может занять много времени. Утраченные альбомы и избранное не восстановятся.</p>
            <button type="button" class="btn" on:click={()=>recover(true)} disabled={!!scanning}>
                {scanning==='full'?'Проверяем оригиналы…':'Проверить оригиналы…'}
            </button>
        </details>
    </div>
    {#if scanning==='recover'||scanning==='full'}
        <p role="status">Оригиналы остаются на месте. Медиатеку можно просматривать в процессе проверки.</p>
    {/if}
    {#if error}<FriendlyError message={error} fallback="Не удалось обновить медиатеку."/>{/if}
    {#if report}
        <div class="report" role="status">
            <strong>{report.imported_missing ? "Импортированных оригиналов нет" : "Каталог обработан"}</strong>
            {#if report.imported_missing}<p>Обычные фото из выбранной папки всё равно видны в медиатеке.</p>{:else}
                <p>Найдено: {report.scanned} · добавлено: {report.indexed}</p>
                <details><summary>Подробности проверки</summary><dl>
                    <dt>Найдено медиафайлов</dt><dd>{report.scanned}</dd>
                    {#if !report.full_verify}<dt>Совпали по пути и размеру (без SHA)</dt><dd>{report.quick_matched}</dd>{/if}
                    <dt>Обработано с SHA-256</dt><dd>{report.hashed}</dd>
                    <dt>Добавлено в каталог</dt><dd>{report.indexed}</dd>
                    <dt>Уже были в каталоге (SHA)</dt><dd>{report.already_indexed}</dd>
                    <dt>Точные дубликаты (не удалены)</dt><dd>{report.duplicates}</dd>
                    <dt>Конфликты каталога</dt><dd>{report.conflicts}</dd>
                    <dt>Небезопасные пути пропущены</dt><dd>{report.skipped_unsafe}</dd>
                    <dt>Недоступные файлы</dt><dd>{report.unreadable}</dd>
                </dl></details>
                {#if report.conflicts || report.unreadable || report.skipped_unsafe}<p>Не все файлы удалось обработать. Оригиналы и существующие записи не изменялись.</p>{/if}
            {/if}
        </div>
    {/if}
</div>
<style>
    .repair { margin:24px;max-width:760px;line-height:1.5; }
    .card { padding:16px 18px;margin:12px 0;border:1px solid var(--border);border-radius:14px; }
    h3 { margin:0 0 6px; } p { margin:8px 0 12px; }
    .repair-button { border:0;border-radius:9px;padding:10px 16px;background:var(--accent-fill);color:white;font:inherit;cursor:pointer; }
    button:disabled { opacity:.5;cursor:wait; }
    details { margin-top:16px; } summary { cursor:pointer; }
    .report { margin-top:20px;padding:14px;border:1px solid var(--border);border-radius:10px; }
    dl { display:grid;grid-template-columns:minmax(0,1fr) auto;gap:6px 20px; }
    dd { margin:0;font-weight:600; }
    .error { color:var(--danger); }
</style>
