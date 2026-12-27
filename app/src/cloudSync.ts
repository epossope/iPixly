// Renderer-only contract for the native V4 archive coordinator.
// No credentials, provider URLs, raw account/library IDs or filesystem authority.
import {sameArchive} from './wifiTransfer';

export type CloudSyncScope={binding_token:string;epoch:number};
export type CloudSyncTarget={scope:CloudSyncScope;archive:string;device_label:string;linked_to_phone?:boolean};
export type CloudFailure='protocol'|'retryable_transport'|'stale_or_cancelled'|'provider_count'|'provider_page'|'provider_fetch'|'provider_refused'|'authentication'|'local_disk'|'native_verification';
export type CloudV4Progress={
    library_count:number|null;unavailable_assets?:number;
    // Current DTO: absolute seen rank plus raw batch count and settled checkpoint.
    // Older native wire DTOs had batch scanned_assets; legacy fixtures used absolute.
    scanned_assets:number;scanned_this_batch?:number|null;resumed_from?:number|null;next_rank?:number|null;
    reached_provider_end?:boolean|null;restarted?:boolean|null;planned_resources:number;skipped_saved:number;
    deferred:number;deferred_unsupported:number;deferred_scope:number;deferred_unavailable:number;
    staged:number;committed:number;failed:number;staged_bytes:number;committed_bytes:number;
    // Native durable ACK outcomes; absence means no physical-file breakdown.
    published_originals?:number|null;content_aliases?:number|null;recovered_receipts?:number|null;
    closed:boolean;enumeration_complete:boolean;failure:CloudFailure|null;
};
export type CloudSyncPhase='unavailable'|'disconnected'|'connecting'|'authenticating'|'checking'|'syncing'|'saving'|'waiting'|'disabled'|'paused'|'pausing'|'retry'|'network_unavailable'|'archive_unavailable'|'reauthenticate'|'session_not_saved'|'completed'|'partial'|'error'|'disconnecting';
export type CloudSyncSession='none'|'authenticated'|'expired'|'unknown'|'unstored';
export type CloudTargetReason='no_archive'|'archive_unavailable'|'binding_unavailable';
export type CloudTransferSummary={published_since_connect:number;coverage:{library_count:number;from_rank:number;to_rank:number;covered_objects:number;already_saved:number;deferred_unsupported:number;deferred_scope:number;deferred_unavailable:number;unavailable_objects:number;gap_reason_counts?:number[]}|null};
export type CloudSyncStatus={
    scope:CloudSyncScope;phase:CloudSyncPhase;session:CloudSyncSession;
    enabled:boolean;paused:boolean;active:boolean;pause_pending:boolean;
    progress:CloudV4Progress|null;transfer_summary?:CloudTransferSummary;progress_current?:boolean;scan_kind?:'full'|'lightweight'|null;
};
export type CloudSyncAction=
    | {kind:'connect'|'reauthenticate'|'sync'|'pause'|'resume'|'disconnect';scope:CloudSyncScope}
    | {kind:'set_enabled';scope:CloudSyncScope;enabled:boolean};
export type CloudSyncActionKind=CloudSyncAction['kind'];
const failures=new Set<CloudFailure>(['protocol','retryable_transport','stale_or_cancelled','provider_count','provider_page','provider_fetch','provider_refused','authentication','local_disk','native_verification']);
const phases=new Set<CloudSyncPhase>(['unavailable','disconnected','connecting','authenticating','checking','syncing','saving','waiting','disabled','paused','pausing','retry','network_unavailable','archive_unavailable','reauthenticate','session_not_saved','completed','partial','error','disconnecting']);
const sessions=new Set<CloudSyncSession>(['none','authenticated','expired','unknown','unstored']);
const count=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const text=(x:unknown):x is string=>typeof x==='string'&&x.length>0&&x.length<=32768&&!/[\u0000-\u001f]/.test(x);
export function validScope(s:CloudSyncScope|null|undefined):s is CloudSyncScope{
    return !!s&&typeof s.binding_token==='string'&&/^[a-f0-9]{64}$/.test(s.binding_token)&&/[1-9a-f]/.test(s.binding_token)&&count(s.epoch)&&s.epoch>0;
}
export function sameScope(a:CloudSyncScope|null|undefined,b:CloudSyncScope|null|undefined){
    return validScope(a)&&validScope(b)&&a.binding_token===b.binding_token&&a.epoch===b.epoch;
}
export function targetMatches(t:CloudSyncTarget|null|undefined,archive:string|null|undefined):t is CloudSyncTarget{
    return !!t&&validScope(t.scope)&&text(t.archive)&&text(archive)&&sameArchive(t.archive,archive);
}
export function safeTransferSummary(value:CloudTransferSummary|undefined):CloudTransferSummary|undefined{
    if(!value||!count(value.published_since_connect))return undefined;
    const c=value.coverage;
    if(c===null)return {published_since_connect:value.published_since_connect,coverage:null};
    if(!c||![c.library_count,c.from_rank,c.to_rank,c.covered_objects,c.already_saved,c.deferred_unsupported,c.deferred_scope,c.deferred_unavailable,c.unavailable_objects].every(count)||
        c.from_rank>c.to_rank||c.to_rank>c.library_count||c.covered_objects>c.to_rank-c.from_rank||c.unavailable_objects>c.covered_objects||
        c.already_saved+c.deferred_unsupported+c.deferred_scope+c.deferred_unavailable>2*c.covered_objects)return undefined;
    const reasons=c.gap_reason_counts;
    if(reasons!==undefined&&(!Array.isArray(reasons)||reasons.length!==5||!reasons.every(count)||reasons.reduce((a,b)=>a+b,0)!==c.unavailable_objects))return undefined;
    return {published_since_connect:value.published_since_connect,coverage:{
        library_count:c.library_count,from_rank:c.from_rank,to_rank:c.to_rank,covered_objects:c.covered_objects,already_saved:c.already_saved,
        deferred_unsupported:c.deferred_unsupported,deferred_scope:c.deferred_scope,
        deferred_unavailable:c.deferred_unavailable,unavailable_objects:c.unavailable_objects,gap_reason_counts:reasons?.slice()}};
}
export function scopedStatus(t:CloudSyncTarget|null|undefined,archive:string|null|undefined,s:CloudSyncStatus|null|undefined):s is CloudSyncStatus{
    return targetMatches(t,archive)&&!!s&&sameScope(t.scope,s.scope)&&phases.has(s.phase)&&sessions.has(s.session)&&
        [s.enabled,s.paused,s.active,s.pause_pending].every(x=>typeof x==='boolean')&&
        (s.progress_current===undefined||typeof s.progress_current==='boolean')&&(s.scan_kind==null||s.scan_kind==='full'||s.scan_kind==='lightweight')&&
        (s.phase!=='disconnected'||s.session==='none')&&(s.phase!=='reauthenticate'||s.session==='expired')&&
        (s.phase!=='session_not_saved'||s.session==='unstored')&&
        (s.session==='authenticated'||(s.active&&s.phase==='checking'&&s.session==='none')||
         (s.phase==='session_not_saved'&&s.session==='unstored'&&!s.active)||['unavailable','disconnected','connecting','authenticating','disconnecting','archive_unavailable','network_unavailable','reauthenticate','retry','error'].includes(s.phase));
}
// Wire progress is objective role/resource evidence. Never divide resource
// counts by library_count (logical objects); staging is NOT archive commit.
export function cloudProgress(p:CloudV4Progress|null|undefined){
    if(!p||!(p.library_count===null||count(p.library_count))||![p.scanned_assets,p.planned_resources,p.skipped_saved,p.deferred,p.deferred_unsupported,p.deferred_scope,p.deferred_unavailable,p.staged,p.committed,p.failed,p.staged_bytes,p.committed_bytes].every(count)||
        typeof p.closed!=='boolean'||typeof p.enumeration_complete!=='boolean'||!(p.failure===null||failures.has(p.failure)))return null;
    const start=p.resumed_from??0;
    if(!count(start))return null;
    const hasCheckpoint=p.next_rank!=null;
    if((p.reached_provider_end!=null&&typeof p.reached_provider_end!=='boolean')||
        (p.restarted!=null&&(typeof p.restarted!=='boolean'||p.restarted&&start!==0)))return null;
    const scannedThisPass=p.scanned_this_batch!=null?p.scanned_this_batch:hasCheckpoint?p.scanned_assets:p.scanned_assets-start;
    if(!count(scannedThisPass))return null;
    const seen=start+scannedThisPass;
    if(!count(seen)||seen>(p.library_count??0)||(p.scanned_this_batch!=null&&(p.scanned_assets!==seen||!hasCheckpoint)))return null;
    const position=hasCheckpoint?p.next_rank!:seen;
    if(!count(position)||position<start||position>seen||
        (hasCheckpoint&&p.closed&&position!==seen))return null;
    const reachedProviderEnd=p.reached_provider_end??p.enumeration_complete;
    if(reachedProviderEnd&&(!p.closed||p.library_count===null||position!==p.library_count))return null;
    const gaps=p.unavailable_assets??0;
    if(!count(gaps)||gaps>scannedThisPass)return null;
    const offered=scannedThisPass-gaps;
    if(p.planned_resources<offered||p.planned_resources>offered*2||p.deferred!==p.deferred_unsupported+p.deferred_scope+p.deferred_unavailable||
        p.committed>p.staged||p.staged>p.planned_resources||p.committed_bytes>p.staged_bytes)return null;
    const archived=p.committed+p.skipped_saved;
    const settled=archived+p.deferred+p.failed;
    if(!count(settled)||settled>p.planned_resources||
        (p.closed&&(settled!==p.planned_resources||p.failed>0||p.failure!==null))||
        (p.enumeration_complete&&(!p.closed||!reachedProviderEnd||start!==0)))return null;
    const pending=p.planned_resources-settled;
    const outcomes=[p.published_originals,p.content_aliases,p.recovered_receipts];
    let native:{published:number;aliases:number;recovered:number;other:number;withoutCopy:number}|null=null;
    if(outcomes.some(n=>n!=null)){
        const [published,aliases,recovered]=outcomes;
        if(!count(published)||!count(aliases)||!count(recovered))return null;
        const classified=published+aliases+recovered;
        if(!count(classified)||classified>p.committed)return null;
        native={published,aliases,recovered,other:p.committed-classified,withoutCopy:aliases+recovered};
    }
    // Complete means this enumerated resource pass, not whole logical archive.
    const complete=gaps===0&&p.closed&&p.enumeration_complete&&p.failure===null&&p.deferred===0&&p.failed===0&&pending===0;
    return {archived,pending,native,gaps,scannedThisPass,resumedFrom:start,position,reachedProviderEnd,complete,limited:p.closed&&!reachedProviderEnd,unresolved:p.deferred+p.failed+pending};
}
export function safeDeviceLabel(label:string|undefined){
    return typeof label==='string'&&label.length<=128&&text(label)&&!/@|https?:\/\/|[a-f0-9]{64}/i.test(label)?label:'iPhone';
}
export function archiveDisplay(p:string){return p.replace(/^\\\\\?\\UNC\\/i,'\\\\').replace(/^\\\\\?\\/,'')}
export const busyCloudPhases=new Set<CloudSyncPhase>(['connecting','authenticating','pausing','disconnecting']);
export function cloudControls(s:CloudSyncStatus|null|undefined){
    if(!s)return {connect:false,reauthenticate:false,set_enabled:false,sync:false,pause:false,resume:false,disconnect:false};
    const transitioning=busyCloudPhases.has(s.phase)||s.pause_pending;
    const auth=s.session==='authenticated',parked=!s.active&&!transitioning;
    const operable=auth&&s.phase!=='unavailable'&&s.phase!=='archive_unavailable';
    return {
        connect:parked&&((s.session==='none'&&s.phase==='disconnected')||(s.session==='unstored'&&s.phase==='session_not_saved')),
        reauthenticate:parked&&s.session==='expired'&&s.phase==='reauthenticate',
        set_enabled:parked&&operable,
        sync:parked&&operable&&s.enabled&&!s.paused&&!['network_unavailable','retry','reauthenticate'].includes(s.phase),
        pause:operable&&s.enabled&&!s.paused&&!transitioning,
        resume:parked&&operable&&s.enabled&&s.paused,
        // Disconnect only after the native worker has stopped; the host
        // additionally rechecks archive scope and revokes session/grant.
        disconnect:parked&&(s.session==='authenticated'||s.session==='expired'||s.session==='unstored'||s.session==='unknown')&&s.phase!=='unavailable'
    };
}
