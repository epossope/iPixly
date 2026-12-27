<script lang="ts">
    import {onMount,onDestroy} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import CloudSyncCard from './CloudSyncCard.svelte';
    import {cloudControls,cloudProgress,safeTransferSummary,safeDeviceLabel,sameScope,scopedStatus,targetMatches,type CloudSyncTarget,type CloudSyncStatus,type CloudSyncAction,type CloudSyncActionKind,type CloudV4Progress,type CloudTargetReason} from './cloudSync';
    export let archive:string|null=null;
    export let visible=false;
    type Mode='checking'|'unavailable'|'native';
    let mode:Mode='checking',target:CloudSyncTarget|null=null,status:CloudSyncStatus|null=null,targetReason:CloudTargetReason|null=null;
    let unreachable=false,actionPending:CloudSyncActionKind|null=null;
    let mounted=false,disposed=false,flight=false,refreshQueued=false,invokeSettled=false,generation=0;
    let contextArchive:string|null=null,contextVisible=false;
    let timer:ReturnType<typeof setTimeout>|undefined;
    const activePhases=new Set(['connecting','authenticating','checking','syncing','saving','pausing','disconnecting']);
    $: if(mounted)contextChanged(archive,visible);

    // The production page has exactly one cloud lane. Any disabled, absent or
    // malformed native response is fail-closed, never an older test path.
    function contextChanged(root:string|null,shown:boolean){
        const changed=contextArchive!==root,entered=shown&&!contextVisible;
        contextArchive=root;contextVisible=shown;
        if(changed){generation++;target=null;status=null;targetReason=null;unreachable=false}
        if(changed||entered)refreshNow();
    }
    function schedule(){
        clearTimeout(timer);
        if(disposed)return;
        const active=!!actionPending||!!status?.active||!!status?.pause_pending||activePhases.has(status?.phase??'');
        timer=setTimeout(refreshNow,active?2000:contextVisible?10000:30000);
    }
    function refreshNow(){
        clearTimeout(timer);
        if(disposed)return;
        if(flight){refreshQueued=true;return}
        void refresh();
    }
    function unknownCommand(e:unknown){
        const msg=typeof e==='string'?e:e instanceof Error?e.message:'';
        return /^Command cloud_sync_status not found\.?$/i.test(msg.trim());
    }
    function onlyProgress(p:CloudV4Progress|null|undefined):CloudV4Progress|null{
        if(!p||!cloudProgress(p))return null;
        return {library_count:p.library_count,unavailable_assets:p.unavailable_assets??0,scanned_assets:p.scanned_assets,scanned_this_batch:p.scanned_this_batch??null,resumed_from:p.resumed_from??null,next_rank:p.next_rank??null,reached_provider_end:p.reached_provider_end??null,restarted:p.restarted??null,
            planned_resources:p.planned_resources,skipped_saved:p.skipped_saved,deferred:p.deferred,deferred_unsupported:p.deferred_unsupported,
            deferred_scope:p.deferred_scope,deferred_unavailable:p.deferred_unavailable,staged:p.staged,committed:p.committed,
            failed:p.failed,staged_bytes:p.staged_bytes,committed_bytes:p.committed_bytes,
            published_originals:p.published_originals??null,content_aliases:p.content_aliases??null,recovered_receipts:p.recovered_receipts??null,closed:p.closed,enumeration_complete:p.enumeration_complete,failure:p.failure};
    }
    function receive(value:unknown,root:string|null){
        if(!value||typeof value!=='object'||!('feature_enabled' in value)||typeof value.feature_enabled!=='boolean'||!('target' in value)||!('status' in value))throw new Error('Invalid cloud status');
        const envelope=value as {feature_enabled:boolean;target:CloudSyncTarget|null;status:CloudSyncStatus|null;target_reason?:CloudTargetReason|null;availability_reason?:string|null};
        if(!envelope.feature_enabled){
            if(mode==='native'||envelope.target!==null||envelope.status!==null)throw new Error('Unexpected feature state');
            mode='unavailable';target=null;status=null;unreachable=false;return;
        }
        if(envelope.availability_reason){
            if(mode==='native'){unreachable=true;return}
            mode='unavailable';target=null;status=null;unreachable=false;return;
        }
        mode='native';
        targetReason=['no_archive','archive_unavailable','binding_unavailable'].includes(envelope.target_reason??'')?envelope.target_reason!:null;
        if(envelope.target===null&&envelope.status===null){target=null;status=null;unreachable=false;return}
        if(!targetMatches(envelope.target,root)){target=null;status=null;throw new Error('Wrong archive scope')}
        const t=envelope.target;
        const cleanTarget:CloudSyncTarget={scope:{binding_token:t.scope.binding_token,epoch:t.scope.epoch},archive:t.archive,device_label:safeDeviceLabel(t.device_label),linked_to_phone:typeof t.linked_to_phone==='boolean'?t.linked_to_phone:undefined};
        if(envelope.status===null){target=cleanTarget;status=null;unreachable=false;return}
        if(!scopedStatus(cleanTarget,root,envelope.status)){target=null;status=null;throw new Error('Wrong status scope')}
        const s=envelope.status;
        target=cleanTarget;targetReason=null;
        status={scope:{binding_token:s.scope.binding_token,epoch:s.scope.epoch},phase:s.phase,session:s.session,
            enabled:s.enabled,paused:s.paused,active:s.active,pause_pending:s.pause_pending,progress_current:s.progress_current,scan_kind:s.scan_kind??null,progress:onlyProgress(s.progress),transfer_summary:safeTransferSummary(s.transfer_summary)};
        unreachable=false;
    }
    async function refresh(){
        if(disposed||flight)return;
        flight=true;refreshQueued=false;const ticket=generation,root=contextArchive;
        try{
            const result=await invoke<unknown>('cloud_sync_status');
            if(!disposed&&ticket===generation&&root===archive)receive(result,root);
        }catch(e){
            if(!disposed&&ticket===generation&&root===archive){
                if(mode!=='native'&&unknownCommand(e)){mode='unavailable';target=null;status=null;unreachable=false}
                else unreachable=true;
            }
        }finally{
            flight=false;
            if(!disposed){
                if(invokeSettled&&ticket===generation&&root===archive){actionPending=null;invokeSettled=false}
                if(refreshQueued||ticket!==generation||root!==archive)refreshNow();else schedule();
            }
        }
    }
    async function request(action:CloudSyncAction){
        // Re-check synchronously, not just a reactive disabled state. Scope
        // carries no account/URL/path and all authority remains in native.
        if(disposed||!visible||mode!=='native'||unreachable||actionPending||!targetMatches(target,archive)||!scopedStatus(target,archive,status)||
            !sameScope(action.scope,target.scope)||!cloudControls(status)[action.kind])throw new Error('Cloud action unavailable');
        const scope={binding_token:target.scope.binding_token,epoch:target.scope.epoch};
        const clean:CloudSyncAction=action.kind==='set_enabled'?{kind:'set_enabled',scope,enabled:action.enabled===true}:{kind:action.kind,scope};
        actionPending=clean.kind;invokeSettled=false;generation++;
        // Refresh while native login/other action is active, but serialize
        // every status read even across archive switches/action completion.
        refreshNow();
        try{
            if(clean.kind==='connect'||clean.kind==='reauthenticate')await invoke('cloud_sync_connect',{scope,dark:document.documentElement.dataset.theme!=='light'});
            else await invoke('cloud_sync_action',{action:clean});
        }catch{throw new Error('Cloud action failed')}
        finally{if(!disposed){invokeSettled=true;generation++;refreshNow()}}
    }
    onMount(()=>{contextArchive=archive;contextVisible=visible;mounted=true;refreshNow()});
    onDestroy(()=>{disposed=true;generation++;clearTimeout(timer)});
</script>

{#if mode==='native'}
    <CloudSyncCard featureEnabled={true} selectedArchive={archive} {target} {status} {targetReason} {unreachable} {actionPending} onAction={request}/>
{:else}
    <section class="cloud-check" aria-label="iCloud">
        <h3>iCloud</h3>
        <p role="status">{mode==='unavailable'?'Подключение iCloud пока недоступно.':unreachable?'Статус подключения пока недоступен. Повторяем проверку.':'Проверяем возможность подключения…'}</p>
    </section>
{/if}
<style>
.cloud-check{padding:18px 0;color:var(--text-primary);min-width:0}
.cloud-check h3{margin:0;font-size:16px;letter-spacing:-.2px;font-weight:650}
.cloud-check p{font-size:12px;color:var(--text-secondary);margin:10px 0 0;line-height:1.45}
</style>
