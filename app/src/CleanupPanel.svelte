<script lang="ts">
    import {createEventDispatcher,onDestroy} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    export let archive:string|null=null;
    type Candidate={asset_id:number;rel_path:string;browse_session:number|null;size:number;reason:'duplicate'|'small_file'|'blur_hint'|'screenshot_hint';group:string|null;score:number|null};
    type Progress={total:number;examined:number;hashed:number;hashed_bytes:number;decoded:number;decode_skipped:number;skipped:number;result_count:number;limited:boolean;done:boolean;cancelled:boolean};
    type Poll={progress:Progress;candidates:Candidate[];next:number};
    const dispatch=createEventDispatcher();
    let token:number|null=null,progress:Progress|null=null,results:Candidate[]=[],offset=0,starting=false,cancelling=false,error='',generation=0;
    let filter:'all'|Candidate['reason']='all',page=1;const pageSize=60;
    const labels={duplicate:'Точные копии',small_file:'Небольшие файлы',blur_hint:'Возможная нерезкость',screenshot_hint:'Возможные скриншоты'};
    let mounted=true,lastArchive=archive,timer:ReturnType<typeof setTimeout>|null=null;
    $: if(archive!==lastArchive){lastArchive=archive;reset()}
    $: visible=results.filter(r=>filter==='all'||r.reason===filter);
    $: displayed=visible.slice(0,page*pageSize);
    $: duplicateCount=results.filter(r=>r.reason==='duplicate').length;
    $: duplicateGroups=new Set(results.filter(r=>r.reason==='duplicate').map(r=>r.group)).size;
    $: busy=starting||!!progress&&!progress.done||token!==null&&progress===null;
    function reset(){generation++;if(timer)clearTimeout(timer);timer=null;if(token!==null)void invoke('cleanup_cancel',{token}).catch(()=>{});token=null;progress=null;results=[];offset=0;error='';starting=false;cancelling=false;page=1;filter='all'}
    onDestroy(()=>{mounted=false;reset()});
    async function start(){
        if(!archive||busy)return;reset();starting=true;const run=++generation;
        try{const r=await invoke<{token:number}>('cleanup_start');if(!mounted||run!==generation){void invoke('cleanup_cancel',{token:r.token}).catch(()=>{});return}token=r.token;void poll(run)}
        catch(e){if(run===generation)error=String(e)}finally{if(run===generation)starting=false}
    }
    async function poll(run:number){
        if(!mounted||run!==generation||token===null)return;
        try{const r=await invoke<Poll>('cleanup_poll',{token,offset});if(!mounted||run!==generation)return;progress=r.progress;results=[...results,...r.candidates];offset=r.next;
            if(!r.progress.done||offset<r.progress.result_count)timer=setTimeout(()=>void poll(run),offset<r.progress.result_count?50:500);else cancelling=false;
        }catch(e){if(run===generation){error=String(e);cancelling=false;token=null;if(progress)progress={...progress,done:true,limited:true}}}
    }
    async function cancel(){if(token===null||cancelling)return;cancelling=true;try{await invoke('cleanup_cancel',{token})}catch(e){error=String(e);cancelling=false}}
    const number=(n:number)=>n.toLocaleString('ru-RU');
    const size=(n:number)=>n<1024?number(n)+' Б':n<1024*1024?(n/1024).toFixed(1)+' КБ':(n/(1024*1024)).toFixed(1)+' МБ';
    function chooseFilter(key:string){if(key in labels){filter=key as Candidate["reason"];page=1}}
    const reason=(r:Candidate)=>r.reason==='duplicate'?'Одинаковый SHA-256 и размер: группа '+r.group?.slice(0,12):r.reason==='small_file'?'Размер файла ≤ 80 КБ; качество не установлено':r.reason==='screenshot_hint'?'На скриншот указывает имя файла, это не проверка изображения':'Низкая резкость на декодированном образце; однотонные изображения тоже могут попасть сюда';
</script>
<section class="cleanup-panel" aria-label="Очистка медиатеки">
    <h1>Очистка медиатеки</h1>
    <p>Найдите точные копии и возможные неудачные снимки. Анализ выполняется только в выбранной папке на этом компьютере. Ничего не удаляется автоматически.</p>
    <div class="cleanup-actions"><button class="primary" disabled={!archive||busy} on:click={start}>{progress?.done?'Проверить снова':'Начать анализ'}</button>{#if busy}<button disabled={cancelling||token===null} on:click={cancel}>{cancelling?'Останавливаем…':'Остановить'}</button>{/if}</div>
    {#if !archive}<p>Сначала выберите архив.</p>{/if}
    {#if progress}<div class="cleanup-progress" role="status"><strong>{progress.cancelled?'Остановлено':progress.done?'Анализ завершён':'Проверяем файлы'}</strong><progress max={Math.max(1,progress.total)} value={progress.examined}></progress><span>{number(progress.examined)} / {number(progress.total)}</span><p>Проверено хешей: {number(progress.hashed)} · оценено резкости: {number(progress.decoded)} · резкость не оценена: {number(progress.decode_skipped)} · недоступно/изменено: {number(progress.skipped)}</p>{#if progress.limited||progress.cancelled||progress.decode_skipped>0}<p class="hint">Результаты частичные: лимит анализа, неподдерживаемые форматы или остановка. Отсутствие файла в списке не означает, что он проверен или качественный.</p>{/if}</div>{/if}
    {#if error}<p role="alert" class="cleanup-error">{error}</p>{/if}
    {#if results.length}<div class="cleanup-summary"><strong>{number(duplicateCount)} файлов в {number(duplicateGroups)} группах точных копий</strong><span>Результаты являются снимком на момент анализа. Перед ручной очисткой перепроверьте выбранные файлы.</span></div>{/if}
    <div class="cleanup-filters" aria-label="Категории"><button class:active={filter==='all'} on:click={()=>{filter='all';page=1}}>Все ({number(results.length)})</button>{#each Object.entries(labels) as [key,label]}<button class:active={filter===key} on:click={()=>chooseFilter(key)}>{label} ({number(results.filter(r=>r.reason===key).length)})</button>{/each}</div>
    {#if displayed.length}<ul class="cleanup-results">{#each displayed as r (r.rel_path+'|'+r.reason)}<li><div><strong title={r.rel_path}>{r.rel_path.split('/').pop()}</strong><small>{r.rel_path} · {size(r.size)}</small><small>{reason(r)}</small></div><button type="button" on:click={()=>dispatch('open',{asset_id:r.asset_id,rel_path:r.rel_path,browse_session:r.browse_session})}>Просмотр</button></li>{/each}</ul>{:else}<p>{progress?.done?'В этой категории кандидаты не найдены.':'Результаты появятся во время анализа.'}</p>{/if}
    {#if displayed.length<visible.length}<button on:click={()=>page++}>Показать ещё ({number(visible.length-displayed.length)})</button>{/if}
    <p class="hint">Для удаления пока используйте ручную проверку файлов. Здесь нет кнопки удаления, и программа не меняет каталог, альбомы или оригиналы.</p>
</section>
<style>
.cleanup-panel{max-width:1000px;margin:0 auto;padding:24px;color:var(--text-primary)}h1{font-size:24px;margin:0 0 16px}p{font-size:13px;line-height:1.5;color:var(--text-secondary)}button{font:inherit;color:inherit;border:1px solid var(--border);border-radius:7px;background:var(--bg-secondary);padding:8px 12px;cursor:pointer}button:disabled{opacity:.5;cursor:default}.primary{background:var(--accent-fill);color:white;font-weight:600;border-color:var(--accent-fill)}.cleanup-actions,.cleanup-filters{display:flex;gap:6px;flex-wrap:wrap;margin:12px 0}.cleanup-progress,.cleanup-summary{display:grid;gap:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:10px;padding:12px;margin:12px 0}.cleanup-progress progress{width:100%;height:6px}.cleanup-filters button{font-size:12px}.cleanup-filters .active{background:var(--accent-fill);color:white}.cleanup-results{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:10px;overflow:hidden}.cleanup-results li{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:10px;border-bottom:1px solid var(--border)}.cleanup-results li div{min-width:0;display:grid;gap:4px}.cleanup-results strong,.cleanup-results small{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.cleanup-results small,.cleanup-summary span{color:var(--text-secondary);font-size:12px}.cleanup-error{color:var(--danger)}.hint{font-size:12px}
</style>