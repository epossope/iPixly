// One authoritative status snapshot, shared by the Wi-Fi page and the titlebar.
export type WifiCounts={new_files:number;restored?:number;rechecked:number;known:number;missing:number;in_trash?:number;purged?:number;deferred:number;listed:number;remaining_page:number;more_pages:boolean;transfer_bytes?:number;transfer_ms?:number};
export type WifiTransfer={written_bytes:number;total_bytes:number;bytes_per_second?:number|null};
export type WifiCoverageCounts={visible_dcim:number;observed_dcim:number;eligible_dcim:number;settled_dcim:number;removed_dcim?:number;non_dcim_visible:number;outside_sync?:number;outside_cpl?:number;outside_other?:number;outside_unset?:number};
export type WifiCoverageYear=WifiCoverageCounts&{year:number|null};
type UnobservedSource={nested:number;unsafe_path:number;unsupported_type:number;root_not_seen:number;root_seen_path_unobserved:number;root_unknown:number;cloud_linked:number;cloud_unlinked:number;cloud_link_unknown:number;cloud_state_as_stored:number[]};
type OutsideOtherDetail={missing_filename:number;mutations:number;thumbnails:number;metadata:number;other_photodata:number;other_root:number};
export type WifiCoverage=WifiCoverageCounts&{source_unobserved?:UnobservedSource|null;outside_other_detail?:OutsideOtherDetail|null;full:boolean;bounded:boolean;history_dcim?:number|null;history_unconfirmed_dcim?:number|null;years:WifiCoverageYear[]};
export type WifiDevice={id:string;label:string;archive:string;enabled:boolean;phase:string;detail:string|null;last_sync:string|null;queued:number;active?:boolean;counts?:WifiCounts|null;current_transfer?:WifiTransfer|null;secondary_transfer?:WifiTransfer|null;queue_control?:'running'|'paused'|'cancelled';pause_pending?:boolean;pass_active?:boolean;revision_only?:boolean;coverage?:WifiCoverage|null;preview_check_available?:boolean;preview_check?:{phase:"pending"|"complete"|"unavailable";candidates:number;checked:number;available:number}|null};
export type WifiStatus={devices:WifiDevice[];can_enroll:boolean;available:boolean;reason:string|null};
export type WifiControl='pause'|'resume'|'cancel';
export type WifiAction={id:string|null;kind:'enroll'|'toggle'|'sync'|'setup'|WifiControl};
export const wifiControl=(d:WifiDevice)=>d.queue_control??'running';
export const wifiPass=(d:WifiDevice)=>d.pass_active??!!d.active;
export const wifiSyncMotion=(d:WifiDevice)=>d.enabled&&wifiControl(d)==='running'&&!d.pause_pending&&wifiPass(d)&&['checking','connecting','catalog_check','metadata_read','listing','comparing','syncing','saving','continuing'].includes(d.phase);
export const wifiWorking=(d:WifiDevice)=>(d.enabled&&wifiPass(d))||!!d.active||!!d.pause_pending;
export const wifiVisible=(d:WifiDevice)=>d.enabled&&(wifiWorking(d)||wifiControl(d)!=='running');
export const wifiCanPause=(d:WifiDevice)=>d.enabled&&wifiControl(d)==='running'&&!d.pause_pending;
export const wifiCanResume=(d:WifiDevice)=>d.enabled&&wifiControl(d)!=='running'&&!d.pause_pending&&!d.active;
export const wifiCanCancel=(d:WifiDevice)=>d.enabled&&wifiControl(d)!=='cancelled'&&!d.pause_pending&&(wifiWorking(d)||wifiControl(d)==='paused');
export function sameArchive(a:string|null|undefined,b:string|null|undefined){
    if(!a||!b)return false;
    const norm=(s:string)=>s.replace(/^\\\\\?\\UNC\\/i,'\\\\').replace(/^\\\\\?\\/,'').replace(/\\/g,'/').replace(/\/+$/,'').toLowerCase();
    return norm(a)===norm(b);
}
export function wifiBrief(d:WifiDevice){
    if(d.pause_pending)return d.current_transfer?'Завершаем файл':'Останавливаем…';
    if(wifiControl(d)==='paused')return 'На паузе';
    if(wifiControl(d)==='cancelled')return 'Остановлено';
    if(d.phase==='reconnecting')return 'Повторяем подключение';
    if(['checking','network_check','trust_check','usb_check','connecting','archive_check','queue_check'].includes(d.phase))return 'Подключаем iPhone';
    if(['phone_wait','network_wait','trust_wait','usb_wait','metadata_wait','listing_wait','transfer_wait','queue_busy'].includes(d.phase))return 'Ждём подключения';
    return 'Синхронизация';
}

// Coverage describes source primary objects, unlike resource/file job counts.
function countsValid(c:WifiCoverageCounts):boolean{
    const outside=[c.outside_sync,c.outside_cpl,c.outside_other,c.outside_unset];
    if(outside.some(n=>n!==undefined)&&(!outside.every(n=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0)||outside.reduce<number>((a,n)=>a+(n??0),0)!==c.non_dcim_visible))return false;
    return [c.visible_dcim,c.observed_dcim,c.eligible_dcim,c.settled_dcim,c.non_dcim_visible].every(n=>Number.isSafeInteger(n)&&n>=0)&&
        Number.isSafeInteger(c.removed_dcim??0)&&(c.removed_dcim??0)>=0&&c.settled_dcim+(c.removed_dcim??0)<=c.eligible_dcim&&c.eligible_dcim<=c.observed_dcim&&c.observed_dcim<=c.visible_dcim&&Number.isSafeInteger(c.visible_dcim+c.non_dcim_visible);
}
export function validCoverage(c:WifiCoverage|null|undefined):c is WifiCoverage{
    return !!c&&typeof c.full==='boolean'&&typeof c.bounded==='boolean'&&(c.history_dcim==null||Number.isSafeInteger(c.history_dcim)&&c.history_dcim>=0&&c.history_dcim<=c.visible_dcim)&&countsValid(c)&&
        (c.history_unconfirmed_dcim==null||(c.history_dcim!=null&&Number.isSafeInteger(c.history_unconfirmed_dcim)&&c.history_unconfirmed_dcim>=0&&
            c.history_unconfirmed_dcim<=c.history_dcim&&c.history_unconfirmed_dcim<=c.visible_dcim-c.settled_dcim-(c.removed_dcim??0)))&&Array.isArray(c.years)&&c.years.length<=300&&
        c.years.every(r=>(r.year===null||Number.isSafeInteger(r.year)&&r.year>=1800&&r.year<=9999)&&countsValid(r));
}
function validPartition(counts:number[],total:number){return Number.isSafeInteger(total)&&total>=0&&counts.every(n=>Number.isSafeInteger(n)&&n>=0)&&counts.reduce((a,b)=>a+b,0)===total}
export function sourceGap(c:WifiCoverage|null|undefined){
    if(!validCoverage(c)||!c.full||!c.bounded||!c.source_unobserved)return null;
    const d=c.source_unobserved,n=c.visible_dcim-c.observed_dcim;
    if(!validPartition([d.nested,d.unsafe_path,d.unsupported_type,d.root_not_seen,d.root_seen_path_unobserved,d.root_unknown],n)||
        !validPartition([d.cloud_linked,d.cloud_unlinked,d.cloud_link_unknown],n)||!Array.isArray(d.cloud_state_as_stored)||d.cloud_state_as_stored.length!==11||!validPartition(d.cloud_state_as_stored,n))return null;
    return d;
}
export function outsideOtherDetail(c:WifiCoverage|null|undefined){
    if(!validCoverage(c)||!c.full||!c.bounded||!c.outside_other_detail)return null;
    const d=c.outside_other_detail;if(!validPartition([d.missing_filename,d.mutations,d.thumbnails,d.metadata,d.other_photodata,d.other_root],c.outside_other??0))return null;
    return d;
}
export const coverageTotal=(c:WifiCoverageCounts)=>c.visible_dcim+c.non_dcim_visible;
/** The four mutually exclusive primary-object buckets of a completed scan.
 * Do not use file/Live-component counts or history-only counts as the numerator. */
export function coverageBreakdown(c:WifiCoverage|null|undefined){
    if(!validCoverage(c)||!c.full||!c.bounded)return null;
    const removed=c.removed_dcim??0;
    return {saved:c.settled_dcim,total:coverageTotal(c),removed,outside:c.non_dcim_visible,
        unconfirmed:c.visible_dcim-c.settled_dcim-removed,
        notObserved:c.visible_dcim-c.observed_dcim,
        observedNotEligible:c.observed_dcim-c.eligible_dcim,
        eligibleNotConfirmed:c.eligible_dcim-c.settled_dcim-removed};
}

/** The optional year table is only reliable if every row partitions the
 * aggregate; malformed/duplicate/missing years cannot suggest coverage. */
export function coverageYears(c:WifiCoverage|null|undefined):WifiCoverageYear[]{
    if(!validCoverage(c)||!c.full||!c.bounded||!c.years.length)return [];
    const seen=new Set<number|null>();
    for(const row of c.years){if(seen.has(row.year))return [];seen.add(row.year)}
    const fields=['visible_dcim','observed_dcim','eligible_dcim','settled_dcim','removed_dcim','non_dcim_visible'] as const;
    if(fields.some(k=>c.years.reduce((sum,row)=>sum+(row[k]??0),0)!==(c[k]??0)))return [];
    return [...c.years].sort((a,b)=>(b.year??0)-(a.year??0));
}
