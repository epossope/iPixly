<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import { invoke } from '@tauri-apps/api/core';
    import { createEventDispatcher,onDestroy } from 'svelte';
    export let archivePath: string;
    const dispatch = createEventDispatcher();
    type Report = {
        scanned:number; quick_matched:number; hashed:number; full_verify:boolean;
        imported_missing:boolean; skipped_non_media:number; indexed:number; already_indexed:number; duplicates:number;
        conflicts:number; skipped_unsafe:number; unreadable:number;
    };
    let scanning: 'browse'|'recover'|'full'|'dates'|null = null;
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
    type DatePage={next_id:number|null;examined:number;matched:number;no_date:number;unavailable:number;too_large:number};
    let dateReport:Omit<DatePage,'next_id'>|null=null;
    let dateStop=false,dateComplete=false,destroyed=false;
    onDestroy(()=>{destroyed=true;dateStop=true;});
    async function recoverDates(){
        if(scanning)return;
        scanning='dates';error='';dateStop=false;dateComplete=false;
        dateReport={examined:0,matched:0,no_date:0,unavailable:0,too_large:0};
        let cursor=0;const root=archivePath;
        try{
            while(!dateStop&&!destroyed&&archivePath===root){
                const page=await invoke<DatePage>('recover_embedded_dates_page',{archivePath:root,afterId:cursor,limit:16});
                if(destroyed||archivePath!==root)return;
                dateReport={examined:dateReport.examined+page.examined,matched:dateReport.matched+page.matched,no_date:dateReport.no_date+page.no_date,unavailable:dateReport.unavailable+page.unavailable,too_large:dateReport.too_large+page.too_large};
                if(page.next_id===null){dateComplete=true;break}
                if(page.next_id<=cursor||page.examined===0)throw new Error('Не удалось продолжить проверку дат');
                cursor=page.next_id;
                await new Promise(resolve=>setTimeout(resolve,250));
            }
        }catch(e){if(!destroyed)error=String(e)}
        finally{scanning=null;if(!destroyed&&dateReport?.matched)dispatch('done')}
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
    <div class="card">
        <h3>Даты съёмки</h3>
        <p>Уточняет даты из метаданных уже сохранённых файлов, если дата iPhone неизвестна. Оригиналы не меняются. Проверяет только подходящие самостоятельные фото и видео.</p>
        <button type="button" class="btn" on:click={recoverDates} disabled={!!scanning}>Восстановить даты съёмки</button>
        {#if scanning==='dates'}
            <button type="button" class="btn" on:click={()=>dateStop=true} disabled={dateStop}>{dateStop?'Останавливаем…':'Остановить'}</button>
        {/if}
        {#if dateReport}
            <p role="status">{scanning==='dates'?'Проверяем…':dateComplete?'Проверка завершена':'Проверка прервана'} Проверено: {dateReport.examined} · Уточнено: {dateReport.matched} · Без даты: {dateReport.no_date} · Пропущено: {dateReport.unavailable+dateReport.too_large}</p>
        {/if}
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
