export type QueueSummary = {
    total:number;archived_done?:number;archived_cancelled?:number;archived_errors?:number;discovered:number;queued:number;copying:number;verifying:number;done:number;
    paused:number;error:number;source_unavailable:number;verified_bytes:number;known_total_bytes:number;unknown_sizes:number;
    known_media_objects?:number;known_media_done?:number;known_media_files?:number;
};
export type Preparation={active:boolean;total:number;prepared:number;committed:number};
export type QueueRate={filesPerMinute:number;verifiedBytesPerSecond:number};
export type QueueJob={
    id:number;state:string;source?:string;rel_path:string;expected_size?:number|null;bytes_done?:number;
    attempts:number;transport:string|null;last_error:string|null;updated_at?:string;
};
export type RuntimeProgress={total:number;done:number;imported:number;duplicates:number;failed:number;paused:boolean;running:boolean;errors:string[]};
const stateNames:Record<string,string>={discovered:'Обнаружен',queued:'В очереди',copying:'Копируется',verifying:'Проверяется',done:'Готово',cancelled:'Отменено',paused:'На паузе',error:'Ошибка',source_unavailable:'Источник недоступен'};
export function stateLabel(state:string):string{return stateNames[state]??'Неизвестно'}
export function sourceLabel(source:string|null|undefined):string{
    return source==='apple_usb'?'iPhone по USB':source==='icloud_native'?'iCloud':source==='icloud_local'?'iCloud (старый импорт)':source==='apple_wifi'?'iPhone по Wi-Fi':source==='localsend'?'Старый импорт':source==='folder'?'Папка Windows':source==='safari'?'Локальный импорт':!source?'—':'Другой источник';
}
/** Manual queue is independent of the two automatic import lanes. */
export function isManualQueueJob(j:Pick<QueueJob,'source'|'transport'>):boolean{
    return j.source!=='icloud_native'&&!['apple_wifi','icloud_native','icloud_local'].includes(j.transport??'');
}
export function friendlyError(raw:string|null|undefined):string {
    if(!raw)return '';
    const l=raw.toLowerCase();
    if(/unavailable|not connected|unplug|device disconnected|source not found|usb scan|session grant|source unavailable|permission|not approved|не найден|недоступ|подключ|разрешен/.test(l))return 'Источник недоступен или требуется повторное подключение/выбор файла.';
    if(/disk full|no space|not enough space|недостаточно места|не хватает места/.test(l))return 'Недостаточно свободного места на диске архива.';
    if(/hash|sha-256|changing|changed|length|size|измен|контрольн/.test(l))return 'Файл изменился или не прошёл проверку целостности. Оригинал не заменён.';
    if(/timeout|время ожидания/.test(l))return 'Истекло время ожидания. Проверьте подключение.';
    return 'Не удалось обработать файл. Подробности доступны ниже.';
}
export function bytesLabel(n:number|undefined|null):string {
    if(n==null||!Number.isFinite(n))return '—';
    if(n>=1e12)return (n/1e12).toFixed(2).replace('.',',')+' ТБ';
    if(n>=1e9)return (n/1e9).toFixed(2).replace('.',',')+' ГБ';
    if(n>=1e6)return (n/1e6).toFixed(1).replace('.',',')+' МБ';
    if(n>=1e3)return (n/1e3).toFixed(0)+' КБ';
    return n.toLocaleString('ru-RU')+' Б';
}
/** Durable progress is per queue record (including verified duplicates), not
 * byte throughput or library asset count. Runtime done includes failure
 * attempts, so expose it only as a distinct processed-session fallback. */
export function queueProgress(summary:QueueSummary|null,runtime:RuntimeProgress|null){
    const total=summary?.total??runtime?.total??0;
    const done=summary?.done??runtime?.done??0;
    return {total,done,percent:total>0?Math.min(100,Math.floor(done*100/total)):0};
}
/** Logical progress covers current queue records only, not all source
 * resources (e.g. a Live motion not yet queued). Never infer legacy links. */
export function queueMediaProgress(s:QueueSummary|null){
    if(!s)return null;
    const {known_media_objects:objects,known_media_done:done,known_media_files:files,total}=s;
    const count=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0;
    if(!count(objects)||!count(done)||!count(files)||!count(total)||!count(s.done)||
        objects>files||files>total||done>objects||done>s.done||(files>0&&objects===0))return null;
    return {objects,done,files,unknownFiles:total-files,exact:total>0&&files===total,
        percent:objects?Math.floor(100*done/objects):0};
}
export function pendingCount(s:QueueSummary):number{return s.discovered+s.queued+s.copying+s.verifying+s.paused}
/** Completed/history-only journals do not occupy the global titlebar. */
export function queueCanCancel(summary:QueueSummary|null,runtime:RuntimeProgress|null):boolean{
    if(summary)return pendingCount(summary)>0||summary.source_unavailable>0;
    return !!runtime&&(runtime.running||runtime.total>runtime.done);
}
export function queueChromeVisible(summary:QueueSummary|null,runtime:RuntimeProgress|null,preparation:Preparation|null,busy=false,error=""):boolean{
    if(preparation?.active||busy||error)return true;
    if(summary)return pendingCount(summary)>0||summary.source_unavailable>0||!!runtime?.running;
    return !!runtime&&(runtime.running||runtime.total>runtime.done);
}
export function statusLabel(s:QueueSummary,p:RuntimeProgress|null,prep:Preparation|null):string{
    if(prep?.active)return prep.committed?'Очередь записана':'Подготовка очереди';
    if(s.copying||s.verifying)return p?.paused?'Завершается текущий файл':'Выполняется импорт';
    if(p?.paused&&pendingCount(s)||s.paused&&!s.queued&&!s.discovered&&!p?.running)return 'На паузе';
    if(s.queued||s.discovered)return 'Ожидают передачи';
    if(s.error||s.source_unavailable)return 'Нужна проверка файлов';
    return s.total?'Готово':'Очередь пуста';
}
/** The screen never invents an optimistic queue state. A command is disabled
 * during transactional preparation; pause applies to runnable work, resume
 * explicitly rechecks parked/unavailable work against current grants. */
export type QueueAction='pause'|'resume'|'none';
export function queueActionFor(summary:QueueSummary|null,runtime:RuntimeProgress|null,configPaused:boolean,prep:Preparation|null):QueueAction{
    if(prep?.active)return 'none';
    const runnable=summary?summary.discovered+summary.queued+summary.copying+summary.verifying:0;
    const parked=summary?summary.paused+summary.source_unavailable:0;
    const runtimeWork=!!runtime&&(runtime.running||runtime.total>runtime.done);
    const hasWork=summary?runnable+parked>0||!!runtime?.running:runtimeWork;
    if(!hasWork)return 'none';
    // The persisted command reply plus current worker pause flag are authoritative;
    // mixed paused rows do not turn an actively running queue into "Play".
    if(configPaused||runtime?.paused)return 'resume';
    if(runnable>0||runtime?.running)return 'pause';
    if(parked>0)return 'resume';
    return runtimeWork?'pause':'none';
}
export const queueActionLabel=(action:QueueAction):string=>action==='resume'?'Продолжить очередь':action==='pause'?'Приостановить очередь':'Нет файлов для передачи';
/** Observed verified completions only, never wire throughput. Reset sampling
 * on pause, new selection, restart/recheck or stale snapshots. */
export class RateSampler {
    private samples:{at:number;done:number;bytes:number;total:number}[]=[];
    update(s:QueueSummary,active:boolean,now=Date.now()):QueueRate|null{
        const last=this.samples.at(-1);
        if(!active||last&&(s.total!==last.total||s.done<last.done||s.verified_bytes<last.bytes||now-last.at>4500))this.samples=[];
        if(!active)return null;
        this.samples.push({at:now,done:s.done,bytes:s.verified_bytes,total:s.total});
        this.samples=this.samples.filter(x=>now-x.at<=45000);
        const first=this.samples[0],elapsed=(now-first.at)/1000,done=s.done-first.done,bytes=s.verified_bytes-first.bytes;
        if(elapsed<5||done<=0||bytes<0)return null;
        return {filesPerMinute:done*60/elapsed,verifiedBytesPerSecond:bytes/elapsed};
    }
}