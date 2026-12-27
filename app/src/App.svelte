<script lang="ts">
    import {readPreference} from "./preferences";
    import FriendlyError from './FriendlyError.svelte';
    import { onMount, tick } from 'svelte';
    import packageInfo from '../package.json';
    import Titlebar from './Titlebar.svelte';
    import HeaderMark from './ipixly-motion/HeaderMark.svelte';
    import WelcomePixi from './ipixly-motion/WelcomePixi.svelte';
    import UpdatePixi from './ipixly-motion/UpdatePixi.svelte';
    import logoLight from './brand/ipixly-logo-light.svg';
    import logoDark from './brand/ipixly-logo-dark.svg';
    import {readTheme,persistTheme,applyTheme,type ThemeChoice} from './theme';

    import Collections from './Collections.svelte';
    import CleanupPanel from './CleanupPanel.svelte';
    import RecoveryPanel from './RecoveryPanel.svelte';
    import WifiPanel from './WifiPanel.svelte';
    import WifiReconciliation from './WifiReconciliation.svelte';
    import CloudSyncHost from './CloudSyncHost.svelte';
    import CloudBackgroundQueue from './CloudBackgroundQueue.svelte';
    import ManualBackgroundQueue, {type BackgroundManual} from './ManualBackgroundQueue.svelte';
    import MiniSettings from './MiniSettings.svelte';
    import QueueToggle from './QueueToggle.svelte';
    import {sameArchive,wifiWorking,wifiCanPause,wifiCanResume,wifiCanCancel,wifiBrief,wifiControl,type WifiStatus,type WifiAction,type WifiControl} from './wifiTransfer';
    import UsbGallery from './UsbGallery.svelte';
    import ArchiveGallery from './ArchiveGallery.svelte';
    import PhotoViewer from './PhotoViewer.svelte';
    import QueuePanel from './QueuePanel.svelte';
    import {RateSampler,pendingCount,queueCanCancel,queueChromeVisible,queueActionFor,type QueueAction,type QueueSummary,type Preparation,type QueueRate,type QueueJob} from './queueStatus';
    import { localDate,archiveDay,sortArchiveItems } from './photoLayout';
    import { invoke, convertFileSrc } from '@tauri-apps/api/core';
    import { listen } from '@tauri-apps/api/event';
    let decoderBootstrap='';
    let cloudPulse:{archive:string;active:boolean}|null=null;

    type Item = {
        asset_id: number;
        asset_uuid: string;
        kind: string;
        favorite: boolean;
        hidden: boolean;
        taken_at_utc: string | null;
        date_source?:'apple_capture'|'file_modified'|'icloud_asset_date'|null;tz_offset_minutes?:number|null;embedded_original_local?:string|null;embedded_original_offset_minutes?:number|null;embedded_original_source?:'exif_original'|'quicktime_creation'|null;imported_at?:string;
        resource_kind: string;
        rel_path: string;
        abs_path: string;
        size: number;
        sha256: string;
        preview?:string|null;verified_import?:boolean;available?:boolean;browse_session?:number|null;
        live_companion_asset_id?:number|null;
        live_companion_rel_path?:string|null;
        live_is_motion?:boolean;
    };
    type Config = { archive: string | null; metadata_path?:string|null; install_path?:string|null; manual_archives?:string[]; free_bytes: number; room: number; paused: boolean };
    type Job = QueueJob;
    type ImportStatus = { total: number; done: number; imported: number; duplicates: number; failed: number; paused: boolean; running: boolean; errors: string[] };
    let progress: ImportStatus | null = null;
    let backgroundManual: BackgroundManual[] = [], backgroundPolling=false;
    $: usbArchives=config?.archive?[...new Set([config.archive,...(config.manual_archives??[])])]:[];
    async function pollBackgroundManual(){
        if(backgroundPolling||document.hidden)return;
        backgroundPolling=true;
        try{backgroundManual=await invoke<BackgroundManual[]>('background_manual_queues')}
        catch{backgroundManual=[]}
        finally{backgroundPolling=false}
    }
    let queueSummary:QueueSummary|null=null,manualSummary:QueueSummary|null=null;
    let wifiPanel:WifiPanel,wifiStatus:WifiStatus|null=null,wifiAction:WifiAction|null=null,wifiUnreachable=false,wifiCleanupPausing=false;
    $: wifiArchiveDevices=(wifiStatus?.devices??[]).filter(d=>sameArchive(d.archive,config?.archive));
    $: wifiWriterBusy=wifiArchiveDevices.some(wifiWorking);
    $: wifiPauseAvailable=!wifiUnreachable&&!!wifiStatus?.available&&wifiArchiveDevices.some(d=>wifiWorking(d)&&wifiCanPause(d))&&!wifiCleanupPausing&&!wifiAction;
    $: wifiPausePending=wifiCleanupPausing||wifiArchiveDevices.some(d=>!!d.pause_pending);
    async function handleWifiControl(e:{id:string;kind:WifiControl}){
        if(e.kind==='cancel'){section='wifi';wifiPanel?.requestCancel(e.id);return}
        const ok=await wifiPanel?.control(e.kind,e.id);if(!ok){section='wifi'}
    }
    async function pauseWifiForCleanup(){
        if(!wifiPauseAvailable||wifiCleanupPausing||queuePending>0)return;
        const root=config?.archive,ids=wifiArchiveDevices.filter(d=>wifiWorking(d)&&wifiCanPause(d)).map(d=>d.id);
        wifiCleanupPausing=true;
        try{for(const id of ids){if(!sameArchive(root,config?.archive)||!await wifiPanel?.control('pause',id))break;}}
        finally{wifiCleanupPausing=false;void pollImport(true)}
    }

    let preparation:Preparation|null=null;
    let queueRate:QueueRate|null=null;
    const queueSampler=new RateSampler();
    let lastLibraryRefresh=0;
    let resumeBusy=false,queueSyncPending=false,queueControlError='',queuePollToken=0;
    let cancelBusy=false,cancelRevision=0,cancelDialog:HTMLDialogElement,cancelKeep:HTMLButtonElement,cancelArchivePath:string|null=null;
    $: cancelAvailable=queueCanCancel(manualSummary,progress);
    $: cancelDisabled=resumeBusy||queueSyncPending||!!preparation?.active||!config?.archive;
    $: cancelReason="Отменить оставшиеся задания ручной очереди";
    $: queueAction=queueActionFor(manualSummary,progress,config?.paused??false,preparation);
    $: activeQueueSources=[
        preparation?.active?'Подготовка очереди':progress?.running&&!progress.paused||backgroundManual.some(a=>a.progress.running&&!a.progress.paused)?'USB / ПК':null,
        !wifiUnreachable&&wifiStatus?.devices.some(wifiWorking)?'Wi-Fi':null,
        cloudTransferring?'iCloud':null
    ].filter((label):label is string=>label!==null);
    $: queueActivity=activeQueueSources.join(' · ');
    $: queueVisible=!!queueActivity||queueChromeVisible(queueSummary,progress,preparation,resumeBusy||queueSyncPending,queueControlError);
    let importing = false;
    let polling = false;

    type UpdateInfo={version:string;tag:string;asset_name:string;size:number;sha256:string};
    let updateInfo:UpdateInfo|null=null,downloadedUpdate:UpdateInfo|null=null;
    let updateAction:'check'|'download'|'install'|null=null,updateNotice='',updateError='',updateDialog:HTMLDialogElement,updateDisposed=false,updateInstallStarted=false;
    type UpdateReadiness={ready:boolean;reason:string|null};
    let updateFlowBusy=false,updateIntentGeneration=0;
    let updateErrorStage:'check'|'download'|'install'|null=null,updateDetails:HTMLDetailsElement;
    $: updateBusy=!!updateAction||updateFlowBusy&&readinessPending;
    $: updateBlocked=!!downloadedUpdate&&updateReadiness?.ready===false;
    $: updateErrorTitle=updateErrorStage==='download'?'Не удалось скачать обновление':updateErrorStage==='install'?'Не удалось начать установку':'Не удалось проверить обновление';
    function updateBlockMessage(reason:string|null|undefined){
        if(!reason)return 'Установка пока недоступна. Подождите и повторите.';
        if(reason.includes('текущего файла'))return 'Дождитесь завершения текущего файла.';
        if(reason.includes('очередь на паузу'))return 'Поставьте очередь на паузу.';
        if(reason.includes('приём по Wi-Fi'))return 'Остановите приём по Wi-Fi.';
        if(reason.includes('отмены очереди'))return 'Дождитесь завершения отмены очереди.';
        if(reason.includes('установщик вручную')||reason.includes('Установите вручную'))return 'Нужна ручная установка через официальный установщик.';
        if(reason.includes('Обновление изменилось'))return 'Обновление изменилось. Проверьте его заново.';
        return 'Установка пока недоступна. Повторяем проверку.';
    }
    let updateReadiness:UpdateReadiness|null=null,readinessPending=false,readinessGeneration=0;
    let nextUpdateCheckAt=0,updateTimer:ReturnType<typeof setTimeout>|undefined;
    const currentVersion=packageInfo.version;
    const UPDATE_INTERVAL_MS=84*60*60*1000;
    const UPDATE_DUE_KEY='ipixly-update-next-84h-v1',UPDATE_BADGE_KEY='ipixly-update-known-version-v1';
    let cachedUpdateVersion:string|null=null;
    try{
        const stored=Number(readPreference(UPDATE_DUE_KEY));
        if(Number.isSafeInteger(stored)&&stored>0){nextUpdateCheckAt=Math.min(stored,Date.now()+UPDATE_INTERVAL_MS);localStorage.setItem(UPDATE_DUE_KEY,String(nextUpdateCheckAt))}
        const known=readPreference(UPDATE_BADGE_KEY);
        if(known&&newerVersion(known))cachedUpdateVersion=known;
    }catch{}
    $: availableUpdateVersion=updateInfo?.version??cachedUpdateVersion;
    function persistUpdateCheck(){
        nextUpdateCheckAt=Date.now()+UPDATE_INTERVAL_MS;
        try{localStorage.setItem(UPDATE_DUE_KEY,String(nextUpdateCheckAt))}catch{}
        scheduleUpdateCheck();
    }
    function rememberUpdateVersion(version:string|null){
        cachedUpdateVersion=version;
        try{if(version)localStorage.setItem(UPDATE_BADGE_KEY,version);else localStorage.removeItem(UPDATE_BADGE_KEY)}catch{}
    }
    function newerVersion(version:string):boolean{
        const parse=(v:string)=>/^\d+\.\d+\.\d+$/.test(v)?v.split(".").map(Number):[];
        const a=parse(version),b=parse(currentVersion);
        if(a.length!==3||b.length!==3||a.some(v=>!Number.isSafeInteger(v)))return false;
        for(let i=0;i<3;i++){if(a[i]!==b[i])return a[i]>b[i]}
        return false;
    }
    function sameUpdate(a:UpdateInfo|null,b:UpdateInfo|null){
        return !!a&&!!b&&a.version===b.version&&a.tag===b.tag&&a.asset_name===b.asset_name&&a.size===b.size&&a.sha256===b.sha256
    }
    function openUpdate(){
        if(!updateDialog?.open){if(updateDetails)updateDetails.open=false;closeViewer();usbNavigation++;updateDialog?.showModal();updateMotionOpen=!!updateDialog?.open}
        if(downloadedUpdate)void refreshUpdateReadiness();
    }
    function invalidateReadiness(){readinessGeneration++;updateReadiness=null;readinessPending=false}
    async function refreshUpdateReadiness(){
        if(updateDisposed||updateInstallStarted||readinessPending||!updateDialog?.open||!sameUpdate(updateInfo,downloadedUpdate)||updateAction)return;
        const token=++readinessGeneration;readinessPending=true;let timeout:ReturnType<typeof setTimeout>|undefined;
        try{
            const status=await Promise.race([
                invoke<UpdateReadiness>('update_install_readiness'),
                new Promise<null>(resolve=>{timeout=setTimeout(()=>resolve(null),4000)})
            ]);
            if(!updateDisposed&&token===readinessGeneration)updateReadiness=typeof status?.ready==='boolean'?status:null;
        }catch{
            // IPC can be temporarily busy; let the authoritative install
            // command recheck rather than permanently disabling the button.
            if(!updateDisposed&&token===readinessGeneration)updateReadiness=null;
        }finally{clearTimeout(timeout);if(token===readinessGeneration)readinessPending=false}
    }
    function scheduleUpdateCheck(){
        clearTimeout(updateTimer);
        if(updateDisposed||updateInstallStarted)return;
        // A backwards clock adjustment must not defer checks for months.
        const maxDue=Date.now()+UPDATE_INTERVAL_MS;
        if(nextUpdateCheckAt>maxDue){nextUpdateCheckAt=maxDue;try{localStorage.setItem(UPDATE_DUE_KEY,String(maxDue))}catch{}}
        const delay=Math.max(1000,nextUpdateCheckAt-Date.now());
        updateTimer=setTimeout(automaticUpdateCheck,delay);
    }
    function automaticUpdateCheck(){
        if(updateDisposed||updateInstallStarted)return;
        if(Date.now()<nextUpdateCheckAt){scheduleUpdateCheck();return}
        if(updateAction||updateDialog?.open){
            clearTimeout(updateTimer);updateTimer=setTimeout(automaticUpdateCheck,60000);return;
        }
        void checkUpdate();
    }
    async function checkUpdate(manual=false){
        if(manual)openUpdate();
        if(updateAction)return;
        persistUpdateCheck();
        updateAction='check';if(manual){if(updateDetails)updateDetails.open=false;updateNotice='Проверяем версию…';updateError='';updateErrorStage=null}
        try{
            const response=await invoke<UpdateInfo|null>('check_update',{force:manual});
            const next=response&&newerVersion(response.version)?response:null;
            if(updateDisposed)return;
            if(!sameUpdate(next,downloadedUpdate)){downloadedUpdate=null;invalidateReadiness()}
            updateInfo=next;rememberUpdateVersion(next?.version??null);
            if(manual)updateNotice=next?'Доступна новая версия.':'Установлена актуальная версия.';
        }catch(e){
            if(!updateDisposed&&manual){updateError=String(e);updateErrorStage='check';updateNotice=''}
        }finally{if(!updateDisposed){updateAction=null;persistUpdateCheck()}}
    }
    async function downloadUpdate(){
        if(!updateInfo||updateAction)return;
        const expected=updateInfo;if(updateDetails)updateDetails.open=false;updateAction='download';updateNotice='Скачиваем и проверяем установщик…';updateError='';updateErrorStage=null;downloadedUpdate=null;invalidateReadiness();
        try{
            const verified=await invoke<UpdateInfo>('download_update');
            if(updateDisposed)return;
            if(!sameUpdate(expected,verified)){updateInfo=newerVersion(verified.version)?verified:null;rememberUpdateVersion(updateInfo?.version??null);updateNotice='Версия изменилась. Проверьте обновление перед установкой.';return}
            downloadedUpdate=verified;updateInfo=verified;rememberUpdateVersion(verified.version);updateNotice='Установщик скачан и проверен.';
        }catch(e){if(!updateDisposed){updateError=String(e);updateErrorStage='download';updateNotice=''}}
        finally{if(!updateDisposed)updateAction=null}
    }
    async function updateNow(){
        if(updateFlowBusy||updateAction||!updateInfo||updateInstallStarted)return;
        updateFlowBusy=true;const intent=updateIntentGeneration;
        try{
            if(!sameUpdate(updateInfo,downloadedUpdate))await downloadUpdate();
            if(updateDisposed||!sameUpdate(updateInfo,downloadedUpdate))return;
            await refreshUpdateReadiness();
            // The one explicit Update click covers download and restart only
            // while this dialog remains open. A blocked or dismissed attempt
            // never implicitly installs later after a queue state change.
            if(updateDialog?.open&&intent===updateIntentGeneration&&updateReadiness?.ready!==false)await installUpdate();
        }finally{if(!updateDisposed)updateFlowBusy=false}
    }
    async function installUpdate(){
        if(!sameUpdate(updateInfo,downloadedUpdate)||updateAction||updateReadiness?.ready===false||updateInstallStarted)return;
        invalidateReadiness();if(updateDetails)updateDetails.open=false;updateAction='install';updateNotice='Запускаем проверенный установщик…';updateError='';updateErrorStage=null;
        try{await invoke('install_update');if(!updateDisposed){updateInstallStarted=true;updateNotice='Установщик запущен.'}}
        catch(e){if(!updateDisposed){updateError=String(e);updateErrorStage='install';updateNotice=''}}
        finally{if(!updateDisposed){updateAction=null;void refreshUpdateReadiness()}}
    }
    onMount(()=>{
        automaticUpdateCheck();
        const readinessTimer=setInterval(()=>{void refreshUpdateReadiness()},2000);
        const onFocus=()=>{if(!document.hidden){automaticUpdateCheck();void refreshUpdateReadiness()}};
        window.addEventListener('focus',onFocus);document.addEventListener('visibilitychange',onFocus);
        return()=>{updateDisposed=true;invalidateReadiness();clearTimeout(updateTimer);clearInterval(readinessTimer);window.removeEventListener('focus',onFocus);document.removeEventListener('visibilitychange',onFocus)}
    });
    let config: Config | null = null;
    let items: Item[] = [];
    let jobs: Job[] = [];
    let section = 'library';
    let themeChoice=readTheme();
    applyTheme(themeChoice);persistTheme(themeChoice);
    function setTheme(choice:ThemeChoice){
        themeChoice=choice;persistTheme(choice);applyTheme(choice);
    }
    function toggleTheme(){setTheme(themeChoice==="dark"?"light":"dark")}
    let sidebarCollapsed=false,importExpanded=false;
    try{sidebarCollapsed=readPreference('ipixly-sidebar-collapsed-v1')==='1';importExpanded=readPreference('ipixly-import-expanded-v1')==='1'}catch{}
    function toggleSidebar(){
        sidebarCollapsed=!sidebarCollapsed;try{localStorage.setItem('ipixly-sidebar-collapsed-v1',sidebarCollapsed?'1':'0')}catch{}
    }
    function toggleImport(){
        importExpanded=!importExpanded;try{localStorage.setItem('ipixly-import-expanded-v1',importExpanded?'1':'0')}catch{}
    }
    $: importCurrent=['usb','wifi','queue'].includes(section);
    $: if(importCurrent)importExpanded=true;
    $: queuePending=manualSummary?pendingCount(manualSummary):jobs.filter(j=>j.transport!=="apple_wifi"&&["discovered","queued","copying","verifying","paused"].includes(j.state)).length;
    $: allPending=queueSummary?pendingCount(queueSummary):jobs.filter(j=>["discovered","queued","copying","verifying","paused"].includes(j.state)).length;
    let query = '';
    let loading = false;
    let error = '';
    let toast = '';
    type DeleteRef={asset_id:number;browse_session:number|null};
    type DeletePlan={token:number;count:number;file_count:number;bytes:number;live_count:number};
    type DeleteResult={removed:DeleteRef[];failed:(DeleteRef&{error:string})[];quarantine_path:string};
    let deleteDialog:HTMLDialogElement,deleteKeep:HTMLButtonElement,deletePlan:DeletePlan|null=null,deleteArchive='',deleteError='',deleteCount=0,deleteGeneration=0,deleteRevision=0,deletePreparing=false,deleteCommitting=false;
    $: deleteUnsafe=archiveSwitching||usbImporting||importing||liveReindexRunning||favoriteBatchBusy||resumeBusy||cancelBusy||!!preparation?.active||!!progress?.running||allPending>0||wifiWriterBusy||wifiPausePending||!!queueSummary&&(queueSummary.copying+queueSummary.verifying>0);
    $: deleteDisabled=deleteUnsafe||deletePreparing||deleteCommitting;
    function closeDelete(){if(deleteCommitting)return;deleteDialog?.close();onDeleteClosed()}
    function onDeleteClosed(){deleteGeneration++;deletePreparing=false;deletePlan=null;deleteError='';deleteArchive=''}
    async function requestDelete(list:Item[]){
        if(deleteDisabled||!config?.archive||deleteDialog?.open)return;
        let map=new Map<string,DeleteRef>();for(const i of list){if(!i||!Number.isSafeInteger(i.asset_id)||i.asset_id===0)continue;const r={asset_id:i.asset_id,browse_session:i.browse_session??null};map.set(r.asset_id+':'+r.browse_session,r)}
        const entries=[...map.values()];if(!entries.length)return;
        const archivePath=config.archive,seq=++deleteGeneration;deleteCount=entries.length;deleteArchive=archivePath;deletePlan=null;deleteError='';deletePreparing=true;
        closeViewer();await tick();if(seq!==deleteGeneration)return;
        deleteDialog.showModal();deleteKeep?.focus();
        try{
            if(entries.length>128)throw new Error('Выберите не более 128 объектов за один раз.');
            const p=await invoke<DeletePlan>('library_delete_prepare',{archivePath,entries});
            if(seq===deleteGeneration&&deleteDialog.open&&config?.archive===archivePath)deletePlan=p;
        }catch(e){if(seq===deleteGeneration)deleteError=String(e)}finally{if(seq===deleteGeneration)deletePreparing=false}
    }
    async function confirmDelete(){
        const plan=deletePlan,archivePath=deleteArchive;if(!plan||deletePreparing||deleteCommitting||deleteUnsafe||config?.archive!==archivePath||!deleteDialog.open)return;
        deleteCommitting=true;deleteError='';deletePlan=null;
        try{
            const result=await invoke<DeleteResult>('library_delete_commit',{archivePath,token:plan.token,confirm:true});
            if(config?.archive!==archivePath)return;
            const removed=new Set(result.removed.map(r=>r.asset_id+':'+(r.browse_session??null)));
            items=items.filter(i=>!removed.has(i.asset_id+':'+(i.browse_session??null)));
            deleteRevision++;await refreshLibrary();void pollBrowse();
            if(result.failed.length){deleteError='Перемещено: '+result.removed.length+'. Не удалось: '+result.failed.length+'. '+result.failed[0].error;}
            else {toast='Перемещено в корзину iPixly: '+result.removed.length.toLocaleString('ru-RU');setTimeout(()=>toast='',7000);deleteDialog.close();onDeleteClosed()}
        }catch(e){deleteError=String(e);deleteRevision++;await refreshLibrary();void pollBrowse()}finally{deleteCommitting=false}
    }
    let viewerItem: Item | null = null;let viewerSection='',usbNavigation=0;
    $: if(viewerItem&&viewerSection!==section)closeViewer();
    let usbDevices:string[]=[];
    let deviceSearchBusy=false;
    let deviceSearchError='',discoveryGrace=false,discoveryErrorSince:number|null=null,discoveryTerminal=false,discoveryLastError='';
    let discoveryGraceTimer:ReturnType<typeof setTimeout>|undefined;
    let usbDisposed=false;
    let usbImporting=false;
    let initialReady=false;
    let firstSetup=false,phoneMotion=false,updateMotionOpen=false;
    async function discoverUsb(){
        if(deviceSearchBusy||usbDisposed)return;
        deviceSearchBusy=true;
        try{
            const found=await invoke<string[]>('usb_devices');
            if(usbDisposed)return;
            const changed=found.join('|')!==usbDevices.join('|');
            if(changed)usbDevices=found;
            clearTimeout(discoveryGraceTimer);deviceSearchError='';discoveryGrace=false;discoveryErrorSince=null;discoveryTerminal=false;discoveryLastError='';
        }catch(e){
            if(!usbDisposed){
                const message=String(e),now=performance.now();
                discoveryLastError=message;
                if(discoveryErrorSince===null){
                    discoveryErrorSince=now;
                    discoveryGraceTimer=setTimeout(()=>{
                        if(!usbDisposed&&discoveryErrorSince!==null&&discoveryGrace){
                            discoveryGrace=false;deviceSearchError=discoveryLastError;
                        }
                    },30000);
                }
                // Startup service contention is retried by the existing 4.5s poll.
                // Permission, configuration and explicit unsupported errors are terminal.
                const terminal=/access denied|permission denied|forbidden|not allowed|unsupported|not supported|invalid|не разреш|отказано в доступе|не поддерживается|недопустим/i.test(message);
                discoveryTerminal=discoveryTerminal||terminal;discoveryGrace=!discoveryTerminal&&now-discoveryErrorSince<30000;
                if(!discoveryGrace)clearTimeout(discoveryGraceTimer);
                deviceSearchError=discoveryGrace?'':message;
            }
        }
        finally{deviceSearchBusy=false}
    }
    function enterUsb(){usbNavigation++;section='usb';void discoverUsb()}
    async function usbQueued(e:CustomEvent<{queued:number;total:number}>){
        toast='Добавлено в очередь: '+e.detail.queued.toLocaleString('ru-RU');
        if(section==='usb')section='queue';await pollImport();
        setTimeout(()=>toast='',7000);
    }
    const IMAGES = new Set(['jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp', 'avif']);
    const VIDEOS = new Set(['mp4', 'mov', 'm4v', 'webm','avi']);

    function ext(rel: string): string {
        const m = /\.([a-z0-9]+)$/i.exec(rel);
        return m ? m[1].toLowerCase() : '';
    }
    function isImage(i: Item): boolean { return IMAGES.has(ext(i.rel_path)); }
    function isVideo(i: Item): boolean { return VIDEOS.has(ext(i.rel_path)); }

    function readablePath(value:string|null|undefined,fallback:string){
        if(!value)return fallback;
        // Display-only simplification. Keep the backend's original path for IPC.
        if(value.startsWith('\\\\?\\UNC\\'))return '\\\\'+value.slice(8);
        if(value.startsWith('\\\\?\\'))return value.slice(4);
        return value;
    }
    function fmtBytes(n: number): string {
        if (n >= 1e9) return (n / 1e9).toFixed(1) + ' ГБ';
        if (n >= 1e6) return (n / 1e6).toFixed(1) + ' МБ';
        if (n >= 1e3) return (n / 1e3).toFixed(0) + ' КБ';
        return n + ' Б';
    }

    // Reactive derived list: re-runs whenever items or section change
    // (a plain function call inside {#each} has no reactive deps in Svelte 4).
    $: visibleItems =
        section === 'favorites'
            ? items.filter((i) => i.favorite && !i.hidden)
            : section === 'hidden'
              ? items.filter((i) => i.hidden)
              : items.filter((i) => !i.hidden);

    let libraryToken=0,archiveSwitching=false,browsePolling=false,browseRevision=-1;let browseSession=-1,browseChange=0,browseLastRefresh=0,galleryEpoch=0;
    let libraryPending=false,libraryRefreshing=false;
    let browseStatus:{found:number;examined:number;skipped:number;unavailable?:number;excluded?:number;done:boolean;limited:boolean;limit_reason?:'resident_rows'|'worker_unavailable'|null;revision:number}|null=null;
    function available(i:Item){return i.available??(!!i.abs_path||i.browse_session!=null)}
    function thumbEntry(i:Item){return {asset_id:i.asset_id,rel_path:i.rel_path,browse_session:i.browse_session??null}}
    function sameLibraryRows(a:Item[],b:Item[]):boolean{
        if(a.length!==b.length)return false;
        return a.every((row,index)=>{const next=b[index];const keys=Object.keys(row) as (keyof Item)[];return keys.length===Object.keys(next).length&&keys.every(k=>row[k]===next[k])});
    }
    async function refreshLibrary(background=false):Promise<void>{
        const archivePath=config?.archive;if(!archivePath||archiveSwitching)return;
        if(background&&libraryRefreshing){libraryPending=true;return}
        const token=++libraryToken,search=query.trim();
        libraryRefreshing=true;lastLibraryRefresh=Date.now();libraryPending=false;
        try{
            const next=search?await invoke<Item[]>('search',{archivePath,query:search}):await invoke<Item[]>('list_library',{archivePath});
            if(token===libraryToken&&config?.archive===archivePath&&!archiveSwitching&&search===query.trim()){
                const changed=!sameLibraryRows(items,next);if(changed)items=next;
                // A deduplicated import may update Apple album metadata without
                // adding media rows. Let the mounted Collections view refresh too.
                if(changed||background)browseChange++;
            }
        }catch(e){if(token===libraryToken&&config?.archive===archivePath&&!archiveSwitching){if(background)libraryPending=true;else error=String(e)}}
        finally{if(token===libraryToken)libraryRefreshing=false}
    }
    async function flushLibraryRefresh(){
        if(libraryPending&&!libraryRefreshing&&Date.now()-lastLibraryRefresh>=2500)await refreshLibrary(true);
    }
    async function refresh():Promise<void>{
        if(!config?.archive){items=[];return}
        if(archiveSwitching)return;
        loading=true;error='';const archivePath=config.archive;
        try{await refreshLibrary();const next=await invoke<Job[]>('get_jobs');if(config?.archive===archivePath&&!archiveSwitching)jobs=next}
        catch(e){if(config?.archive===archivePath&&!archiveSwitching)error=String(e)}
        finally{if(config?.archive===archivePath&&!archiveSwitching)loading=false}
    }
    async function pollBrowse(){
        const archivePath=config?.archive;if(!archivePath||archiveSwitching||browsePolling)return;
        browsePolling=true;
        try{
            const result=await invoke<{archive_path:string;session:number;status:NonNullable<typeof browseStatus>}>('get_browse_status');
            if(config?.archive!==archivePath||result.archive_path!==archivePath||archiveSwitching)return;
            const changedSession=browseSession!==result.session;
            if(changedSession&&browseSession>=0){galleryEpoch++;items=[];closeViewer()}
            const completedNow=result.status.done&&browseStatus?.done!==true;
            browseSession=result.session;
            browseStatus=result.status;
            if(changedSession||result.status.revision!==browseRevision){
                // Full snapshots become costly with many resident rows. Counters stay
                // responsive every poll; issue a final refresh immediately on completion.
                const refreshInterval=result.status.found>=50000?5000:result.status.found>=10000?2500:900;
                if(changedSession||!items.length||completedNow||Date.now()-browseLastRefresh>=refreshInterval){
                    browseRevision=result.status.revision;browseLastRefresh=Date.now();await refreshLibrary(true)
                }
            }
        }catch{/* Older mock/runtime: normal catalog remains available. */}
        finally{browsePolling=false}
    }
    async function chooseArchive():Promise<void>{
        if(archiveSwitching||usbImporting||importing||resumeBusy||deletePreparing||deleteCommitting)return;
        try{
            const path=await invoke<string|null>('pick_folder');if(!path)return;
            archiveSwitching=true;libraryToken++;libraryRefreshing=false;queuePollToken++;polling=false;closeViewer();
            const next=await invoke<Config>('set_archive',{path});
            config=next;firstSetup=false;items=[];jobs=[];queueSummary=null;manualSummary=null;progress=null;preparation=null;queueRate=null;
            browseStatus=null;browseRevision=-1;browseSession=-1;browseChange++;libraryPending=false;libraryRefreshing=false;query='';section='library';error='';
        }catch(e){error=String(e);return}
        finally{archiveSwitching=false}
        await refresh();void pollBrowse();void pollImport(true);
    }

    async function pollImport(force=false): Promise<void> {
        if (!config?.archive || archiveSwitching || resumeBusy&&!force || polling&&!force) return;
        const token=++queuePollToken,archivePath=config.archive;
        const current=()=>token===queuePollToken&&config?.archive===archivePath;
        polling=true;
        try {
            const previous=progress,oldSummary=queueSummary;
            const nextProgress=await invoke<ImportStatus>('get_import_status');
            if(!current())return;
            let nextSummary:QueueSummary|null=null;
            try{nextSummary=await invoke<QueueSummary>('get_queue_summary')}catch{}
            let nextManual:QueueSummary|null=null;
            try{nextManual=await invoke<QueueSummary>('get_manual_queue_summary')}catch{}
            if(!current())return;
            progress=nextProgress;queueSummary=nextSummary;manualSummary=nextManual;
            if(config&&config.paused!==progress.paused)config={...config,paused:progress.paused};
            queueSyncPending=false;
            // A verified import already belongs to the catalog. Do not restart the
            // filesystem index after every Wi-Fi object: that revokes the session,
            // destroys scroll/preview state, and repeatedly rereads the whole disk.
            if((oldSummary!=null&&oldSummary.done!==nextSummary?.done)||previous?.done!==nextProgress.done||previous?.running!==nextProgress.running)libraryPending=true;
            queueRate=manualSummary?queueSampler.update(manualSummary,!!progress.running&&!progress.paused&&!preparation?.active):null;
            if(section==='queue'||oldSummary?.done!==queueSummary?.done||previous?.running!==progress.running){
                const nextJobs=await invoke<Job[]>('get_jobs');if(!current())return;jobs=nextJobs;
            }
            // Keep the trailing refresh even after the final completed object.
            await flushLibraryRefresh();
        }catch(e){if(current()){if(resumeBusy||queueSyncPending)queueControlError='Не удалось обновить статус очереди. '+String(e);else error=String(e)}}
        finally{if(token===queuePollToken)polling=false}
    }

    async function importFolder(): Promise<void> {
        importing = true;
        try {
            if (!config?.archive) await chooseArchive();
            if (!config?.archive) return;
            const path = await invoke<string | null>('pick_folder');
            if (!path) return;
            toast = 'Добавление файлов в очередь…';
            const result = await invoke<{queued:number}>('import_folder', { path });
            toast = "Добавлено в очередь: " + result.queued;
            await pollImport();
            setTimeout(() => (toast = ''), 7000);
        } catch (e) {
            error = String(e);
            toast = '';
        } finally { importing=false; }
    }


    let favoriteBatchBusy=false;
    async function favoriteBatch(list:Item[]){
        if(favoriteBatchBusy||!config?.archive)return;
        const archive=config.archive;favoriteBatchBusy=true;let saved=0;
        try{
            for(const item of list){
                if(config?.archive!==archive)throw Error('Архив изменился.');
                await invoke('favorite',{assetId:item.asset_id,favorite:true});
                saved++;
            }
            toast='Добавлено в избранное: '+saved;setTimeout(()=>toast='',7000);
        }catch(e){error='Обработано '+saved+' из '+list.length+': '+String(e)}
        finally{favoriteBatchBusy=false;await refresh()}
    }
    async function toggleFav(i: Item): Promise<void> {
        try {
            const next = !i.favorite;
            await invoke('favorite', { assetId: i.asset_id, favorite: next });
            // Svelte 4: assign a new array — mutating a field of a function
            // parameter alone does not invalidate the {#each} block.
            items = items.map((it) =>
                it.asset_id === i.asset_id ? { ...it, favorite: next } : it
            );
            if (viewerItem && viewerItem.asset_id === i.asset_id) {
                viewerItem = { ...viewerItem, favorite: next };
            }
        } catch (e) {
            error = String(e);
        }
    }

    async function toggleHide(i: Item): Promise<void> {
        try {
            const next = !i.hidden;
            await invoke('hide', { assetId: i.asset_id, hidden: next });
            items = items.map((it) =>
                it.asset_id === i.asset_id ? { ...it, hidden: next } : it
            );
            if (viewerItem && viewerItem.asset_id === i.asset_id) closeViewer();
        } catch (e) {
            error = String(e);
        }
    }

    async function togglePause(requested:QueueAction): Promise<void> {
        if(!config?.archive||resumeBusy||queueSyncPending||preparation?.active)return;
        const action=queueActionFor(manualSummary,progress,config.paused,preparation);
        if(action==='none'||action!==requested)return; // stale click must not issue the opposite command
        const archivePath=config.archive;
        resumeBusy=true;queueSyncPending=true;queueControlError='';toast='';
        // An earlier background poll may have captured the pre-command pause
        // state. Invalidate its result before sending the exact explicit action.
        ++queuePollToken;polling=false;
        try{
            if(action==='resume'){
                toast='Продолжим после текущего файла, если он занят.';
                const r=await invoke<{config:Config;matched:number;unavailable:number;pending:number}>('resume_queue');
                if(config?.archive!==archivePath)return;
                config=r.config;
                if(r.unavailable)toast='Доступно: '+r.matched.toLocaleString('ru-RU')+' · недоступно: '+r.unavailable.toLocaleString('ru-RU')+'. Готовые файлы не копируются повторно.';
                else toast='Ручная очередь продолжена.';
                setTimeout(()=>toast='',7000);
            }else{
                const next=await invoke<Config>('pause_queue');if(config?.archive!==archivePath)return;config=next;
                toast='Ручная очередь на паузе. Wi-Fi управляется отдельно.';setTimeout(()=>toast='',7000);
            }
        }catch(e){
            toast='';queueControlError=String(e);
            if(action==='resume'&&usbDevices.length&&section==='queue'&&queueControlError.includes('сканирован'))section='usb';
        }finally{
            if(config?.archive===archivePath)await pollImport(true);
            else queueSyncPending=false;
            resumeBusy=false;
        }
    }

    function requestCancelQueue(){
        if(!config?.archive||cancelDisabled||!queueCanCancel(manualSummary,progress)||cancelDialog?.open)return;
        closeViewer();usbNavigation++;
        cancelArchivePath=config.archive;
        cancelDialog.showModal();
        cancelKeep?.focus();
    }
    function closeCancelQueue(){cancelDialog?.close();cancelArchivePath=null}
    async function confirmCancelQueue(){
        const archivePath=cancelArchivePath;
        closeCancelQueue();
        if(!archivePath||config?.archive!==archivePath||cancelDisabled||!queueCanCancel(manualSummary,progress))return;
        cancelBusy=true;resumeBusy=true;queueSyncPending=true;queueControlError='';toast='';
        ++queuePollToken;polling=false;
        try{
            const r=await invoke<{cancelled:number;archived_done:number;archived_errors:number}>('cancel_queue');
            if(config?.archive!==archivePath)return;
            cancelRevision++;toast='Очередь отменена: '+r.cancelled.toLocaleString('ru-RU')+'. Готовые оригиналы сохранены, записи в истории.';
            setTimeout(()=>toast='',7000);
        }catch(e){if(config?.archive===archivePath)queueControlError=String(e)}
        finally{
            if(config?.archive===archivePath)await pollImport(true);else queueSyncPending=false;
            resumeBusy=false;cancelBusy=false;
        }
    }
    let localImage:string|null=null,localVideo:string|null=null,localPoster:string|null=null,localQuality='',localMessage='',localBusy=false;
    let localPreviewTicket=0,localLive=false,localPlaybackFailed=false,localPreviewFallback:string|null=null;
    let autoplayLive=true;
    try{autoplayLive=localStorage.getItem('ipixly-live-autoplay-v1')!=='0'}catch{}
    function setAutoplayLive(value:boolean){autoplayLive=value;try{localStorage.setItem('ipixly-live-autoplay-v1',value?'1':'0')}catch{}}
    let liveReindexRunning=false,liveReindexCancel=false,liveReindexStatus='';
    async function reindexLive(){
        if(!config?.archive||liveReindexRunning)return;
        const archivePath=config.archive;
        liveReindexRunning=true;liveReindexCancel=false;liveReindexStatus='Проверяем метаданные оригиналов…';
        let cursor=0,examined=0,matched=0,unavailable=0;
        try{
            for(let page=0;page<10000&&!liveReindexCancel;page++){
                const r=await invoke<{next_id:number|null;examined:number;matched:number;unavailable:number}>('reindex_live_page',{archivePath,afterId:cursor,limit:32});
                examined+=r.examined;matched+=r.matched;unavailable+=r.unavailable;
                liveReindexStatus='Проверено '+examined+'; подтверждено идентификаторов '+matched+'; недоступно '+unavailable;
                if(r.next_id===null)break;
                if(r.next_id<=cursor)throw Error('Проверка не продвигается.');cursor=r.next_id;
                await new Promise(resolve=>setTimeout(resolve,30));
            }
            if(liveReindexCancel)liveReindexStatus='Проверка остановлена. '+liveReindexStatus;
            await refresh();
        }catch(e){liveReindexStatus='Проверка не завершена: '+String(e)}
        finally{liveReindexRunning=false}
    }
    let localVideoRequest="",localCompatTried=false;
    type ArchiveVideoPreview={kind:"video"|"unavailable";path:string|null;data:null;quality:"compatible"|"original"|"unavailable";message:string|null;companion:null};
    function localRequestId(){return typeof crypto.randomUUID==="function"?crypto.randomUUID():Array.from(crypto.getRandomValues(new Uint8Array(16)),(b,i)=>([4,6,8,10].includes(i)?"-":"")+(i===6?((b&15)|64):i===8?((b&63)|128):b).toString(16).padStart(2,"0")).join("")}
    function closeLocalVideoRequest(){const old=localVideoRequest;localVideoRequest="";if(old)void invoke("archive_video_close",{request:old}).catch(()=>{})}
    let localViewerQueue:Item[]|null=null;
    $: viewerList=localViewerQueue??sortArchiveItems(visibleItems.filter(i=>i.resource_kind!=='live_video'&&!i.live_is_motion));
    $: localViewerIndex=viewerItem?viewerList.findIndex(i=>i.asset_id===viewerItem?.asset_id&&i.rel_path===viewerItem?.rel_path):-1;
    function findLocalCompanion(item:Item|null,list:Item[]){
        if(!item||isVideo(item)||item.live_is_motion)return undefined;
        return list.find(i=>available(i)&&(item.live_companion_asset_id!=null&&item.live_companion_rel_path
            ?i.asset_id===item.live_companion_asset_id&&i.rel_path===item.live_companion_rel_path
            :i.asset_id===item.asset_id&&i.resource_kind==='live_video'));
    }
    $: localCompanion=findLocalCompanion(viewerItem,items);
    function openCleanup(){query='';section='cleanup';void refreshLibrary()}
    async function openCleanupItem(ref:{asset_id:number;rel_path:string;browse_session:number|null}){
        const archivePath=config?.archive;if(!archivePath||archiveSwitching||section!=='cleanup')return;
        try{
            const list=await invoke<Item[]>('list_library',{archivePath});
            if(config?.archive!==archivePath||archiveSwitching||section!=='cleanup')return;
            const item=list.find(i=>!i.hidden&&available(i)&&i.asset_id===ref.asset_id&&i.rel_path===ref.rel_path&&(i.browse_session??null)===(ref.browse_session??null));
            if(!item)throw new Error('Файл изменился или больше недоступен. Обновите анализ.');
            openViewer(item,[item]);
        }catch(e){if(config?.archive===archivePath)error=String(e)}
    }
    function openViewer(i:Item,siblings?:Item[]):void{
        if(!i)return;
        if(archiveSwitching||!config?.archive)return;
        viewerSection=section;viewerItem=i;localViewerQueue=siblings??null;localLive=false;localPoster=null;localMessage='';
        const companion=findLocalCompanion(i,items);
        if(autoplayLive&&companion){localLive=true;localPoster=null;void loadLocal(companion);if(!localPoster)void fetchLivePoster(i,localPreviewTicket)}
        else void loadLocal(i);
    }
    async function fetchLivePoster(item:Item,ticket:number){
        const archivePath=config?.archive;if(!archivePath||!available(item))return;
        for(let attempt=0;attempt<2;attempt++){
            if(ticket!==localPreviewTicket||!localLive||config?.archive!==archivePath)return;
            try{const r=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:[thumbEntry(item)],size:1600});
                if(ticket!==localPreviewTicket||!localLive||config?.archive!==archivePath)return;
                if(r[0]){localPoster=r[0];return;}
            }catch{/* A busy thumbnail worker may become available shortly. */}
            if(attempt===0)await new Promise(resolve=>setTimeout(resolve,500));
        }
    }
    function closeViewer(): void {
        localPreviewTicket++;closeLocalVideoRequest();viewerItem=null;localViewerQueue=null;localImage=null;localVideo=null;localPoster=null;localPreviewFallback=null;localLive=false;localBusy=false;
    }
    async function loadLocal(i:Item){
        const ticket=++localPreviewTicket,archivePath=config?.archive;
        closeLocalVideoRequest();localCompatTried=false;localPlaybackFailed=false;
        localPreviewFallback=i.preview??null;
        localImage=null;localVideo=null;localQuality='';localMessage='';localBusy=false;
        if(!available(i)){localMessage='Файл недоступен в выбранной папке.';return}
        if(isVideo(i)){if(!localLive)localPoster=localPreviewFallback;localBusy=true;localMessage='Открываем видео…';return}
        if(!archivePath)return;
        localImage=localPreviewFallback;
        localQuality=localImage?'Предпросмотр':'';
        localBusy=true;
        const current=()=>ticket===localPreviewTicket&&config?.archive===archivePath&&!archiveSwitching;
        // A thumbnail already on screen remains useful while higher resolution
        // competes with background window thumbnail generation.
        try{
            for(let attempt=0;attempt<3&&current();attempt++){
                try{
                    const r=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:[thumbEntry(i)],size:1600});
                    if(!current())return;
                    if(r[0]){localImage=r[0];localQuality='Предпросмотр';localMessage='';return}
                }catch{/* A busy worker or interrupted decode may recover. */}
                if(attempt<2)await new Promise(resolve=>setTimeout(resolve,attempt===0?400:1000));
            }
            if(!current())return;
            // In a dense grid an unopened tile may not yet have its own thumbnail.
            // Request the verified small preview explicitly before reporting failure.
            if(!localImage){
                try{
                    const small=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:[thumbEntry(i)],size:256});
                    if(!current())return;
                    if(small[0]){localImage=small[0];localQuality='Миниатюра'}
                }catch{/* Preserve the original; show a clear retryable error below. */}
            }
            if(!current())return;
            localMessage=localImage?'Показана миниатюра: полноразмерный предпросмотр недоступен.':/\.(heic|heif|avif)$/i.test(i.rel_path)?'Не удалось открыть фото HEIF. Оригинал сохранён.':'Не удалось открыть изображение. Проверьте доступ к файлу и повторите.';
        }finally{if(current())localBusy=false}
    }
    async function prepareNativeVideo(_item:Item,ticket:number){
        if(!config?.archive||ticket!==localPreviewTicket)return;
        await localMediaError();
    }
    async function openExternalVideo(){
        const item=localLive&&localCompanion?localCompanion:viewerItem;
        if(!item||!config?.archive||!isVideo(item))return;
        try{await invoke('archive_video_external_open',{archivePath:config.archive,assetId:item.asset_id,relPath:item.rel_path,browseSession:item.browse_session??null})}
        catch{localMessage='Внешний плеер недоступен. Оригинал остался в архиве.'}
    }
    $: nativeItem=localLive&&localCompanion?localCompanion:viewerItem;
    $: nativeMedia=nativeItem&&config?.archive&&available(nativeItem)&&isVideo(nativeItem)?{archivePath:config.archive,assetId:nativeItem.asset_id,relPath:nativeItem.rel_path,browseSession:nativeItem.browse_session??null}:null;
    function enterNativePane(){
        // Invalidate any outstanding WebView playback/transcode before using
        // the separately scoped native player. Never play duplicate audio.
        localPreviewTicket++;closeLocalVideoRequest();localVideo=null;localImage=null;localBusy=false;
    }
    function leaveNativePane(reason:'user'|'hidden'|'error'|'unavailable'){
        if((reason==='user'||reason==='error'||reason==='unavailable')&&nativeItem&&!document.hidden){
            localCompatTried=false;void prepareNativeVideo(nativeItem,++localPreviewTicket);
        }
        else{localMessage='Встроенный плеер остановлен. Нажмите, чтобы снова открыть видео.';localBusy=false}
    }
    function navigateLocal(delta:number){const item=viewerList[localViewerIndex+delta];if(item)openViewer(item,viewerList)}
    function toggleLocalLive(){if(!viewerItem||!localCompanion)return;if(localLive){localLive=false;void loadLocal(viewerItem)}else{localLive=true;localPoster=localImage;void loadLocal(localCompanion)}}
    async function localMediaError(){
        if(localQuality==='Предпросмотр'&&localPreviewFallback&&localImage!==localPreviewFallback&&!localLive){
            localImage=localPreviewFallback;localPreviewFallback=null;localBusy=false;
            localMessage='Показана миниатюра: не удалось открыть изображение в полном размере.';return;
        }
        localImage=null;localVideo=null;if(!localLive)localPoster=null;
        if(localQuality==='Предпросмотр'||!viewerItem||!config?.archive){localQuality='';localMessage='Не удалось открыть формат. Оригинал сохранён.';return}
        const item=localLive&&localCompanion?localCompanion:viewerItem;
        const archivePath=config.archive;
        const ticket=++localPreviewTicket;localBusy=true;localQuality='';
        if(isVideo(item)&&!localCompatTried){
            localCompatTried=true;closeLocalVideoRequest();
            const request=localRequestId();localVideoRequest=request;
            localMessage='Кодек Windows не воспроизвёл оригинал. Готовим совместимую копию, оригинал не изменяется.';
            try{
                const r=await invoke<ArchiveVideoPreview>('archive_video_open',{archivePath,assetId:item.asset_id,relPath:item.rel_path,browseSession:item.browse_session??null,request,forceTranscode:true});
                if(ticket!==localPreviewTicket){void invoke('archive_video_close',{request}).catch(()=>{});return}
                if(r.quality==='compatible'&&r.kind==='video'&&r.path){
                    localVideo=convertFileSrc(r.path);localQuality='Совместимое видео';localMessage=r.message??'Оригинал сохранён без изменений.';localBusy=false;return
                }
            }catch{/* a thumbnail is still useful when conversion cannot run */}
            if(ticket!==localPreviewTicket)return;
            closeLocalVideoRequest();
        }else if(localVideoRequest){closeLocalVideoRequest()}
        if(isVideo(item))localPlaybackFailed=true;
        try{const r=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:[thumbEntry(item)],size:1600});if(ticket===localPreviewTicket){localImage=r[0]??null;localQuality=localImage?'Предпросмотр':'';localMessage=isVideo(item)?'Видео не воспроизводится. Показан только кадр, если он доступен; оригинал сохранён.':'Не удалось открыть изображение. Оригинал сохранён.'}}
        catch{if(ticket===localPreviewTicket)localMessage='Не удалось открыть формат. Оригинал сохранён.'}
        finally{if(ticket===localPreviewTicket)localBusy=false}
    }
    let searchTimer: ReturnType<typeof setTimeout> | undefined;
    function onSearch(): void {
        clearTimeout(searchTimer);
        searchTimer = setTimeout(refresh, 250);
    }

    onMount(() => {
        void (async () => {
            try { config=await invoke<Config>('get_config'); firstSetup=!config.archive; if(config.archive){await refresh();await pollImport();} initialReady=true; }
            catch(e){error=String(e);}
        })();
        void discoverUsb();
        let unlistenDecoder:(()=>void)|undefined,decoderDisposed=false,decoderEvents=0;
        let unlistenCloud:(()=>void)|undefined;
        void listen<{archive:string;active:boolean}>('cloud:transfer',event=>{
            const p=event.payload;
            if(decoderDisposed||typeof p?.archive!=='string'||typeof p?.active!=='boolean')return;
            cloudPulse=p;
            // Verified receipt skips may backfill dates or Apple covers without
            // adding a row. Coalesce with USB/Wi-Fi refreshes, retaining selection.
            if(!p.active&&sameArchive(p.archive,config?.archive)){libraryPending=true;void flushLibraryRefresh()}
        }).then(stop=>{if(decoderDisposed)stop();else unlistenCloud=stop}).catch(()=>{});
        function applyDecoderStage(stage:string){
            if(decoderDisposed||!['checking','downloading','ready','unavailable'].includes(stage)||decoderBootstrap===stage)return;
            decoderBootstrap=stage;
            if(stage==='ready'){
                browseChange++;
                if(viewerItem&&!localLive&&!isVideo(viewerItem)&&!localBusy&&(!localImage||!!localMessage))void loadLocal(viewerItem);
            }
        }
        void listen<string>('decoder:bootstrap',event=>{decoderEvents++;applyDecoderStage(event.payload)})
            .then(async stop=>{
                if(decoderDisposed){stop();return}
                unlistenDecoder=stop;
                const snapshot=decoderEvents;
                try{const stage=await invoke<string>('decoder_bootstrap_status');if(decoderEvents===snapshot)applyDecoderStage(stage)}catch{}
            }).catch(()=>{});
        const timer=setInterval(()=>{if(!document.hidden)void pollImport()},1000);
        const manualTimer=setInterval(pollBackgroundManual,2000);
        void pollBackgroundManual();
        const browseTimer=setInterval(()=>{if(!document.hidden)void pollBrowse()},450);void pollBrowse();
        const usbTimer=setInterval(()=>{if(!document.hidden)void discoverUsb()},4500);
        return ()=>{decoderDisposed=true;unlistenDecoder?.();unlistenCloud?.();usbDisposed=true;closeLocalVideoRequest();clearInterval(timer);clearInterval(manualTimer);clearInterval(browseTimer);clearInterval(usbTimer);clearTimeout(discoveryGraceTimer);clearTimeout(searchTimer);};
    });
    // Native syncing/saving are actual original-copy and verified publication
    // stages (not metadata/availability polling). Keep the approved pulse
    // alive across per-file progress gaps, then stop for waiting or errors.
    $: wifiTransferring=!!wifiStatus?.devices.some(d=>d.enabled&&d.active&&!d.pause_pending&&wifiControl(d)==='running'&&['syncing','saving'].includes(d.phase));
    $: cloudTransferring=!!cloudPulse?.active;
    $: animateHeader=!!preparation?.active||!!progress?.running&&!progress?.paused||wifiTransferring||cloudTransferring||backgroundManual.some(a=>a.progress.running&&!a.progress.paused);
    $: stopHeader=(!wifiTransferring&&!cloudTransferring&&(!!progress?.paused||!!queueControlError||cancelBusy))||archiveSwitching||section==='wifi'&&(phoneMotion||cloudTransferring)||updateMotionOpen;
</script>




<Titlebar>
<div slot="brand" class="frame-brand" class:rail={sidebarCollapsed}>
    {#if sidebarCollapsed}
        <button type="button" class="brand-rail-toggle" aria-label="Развернуть панель" title="Развернуть панель" aria-expanded="false" aria-controls="ipixly-navigation" on:click={toggleSidebar}><span class="sidebar-logo"><HeaderMark active={animateHeader} halted={stopHeader}/></span></button>
    {:else}
        <button type="button" class="sidebar-brand brand-name-toggle" aria-label="Свернуть панель" title="Свернуть панель" aria-expanded="true" aria-controls="ipixly-navigation" on:click={toggleSidebar}><span class="sidebar-logo"><HeaderMark active={animateHeader} halted={stopHeader}/></span><span class="brand-wordmark"><img class="wordmark-light" src={logoLight} alt="iPixly"/><img class="wordmark-dark" src={logoDark} alt="iPixly"/></span></button>
    {/if}
</div>
{#if queueVisible}
    <QueuePanel compact unified summary={queueSummary} runtime={progress} {preparation} activityLabel={queueActivity} on:open={()=>{section='queue';void pollImport()}}/>
{/if}
</Titlebar>
<div class="layout" class:sidebar-collapsed={sidebarCollapsed}>
    <aside class="sidebar" class:rail={sidebarCollapsed} aria-label="Навигация">
        <nav id="ipixly-navigation" class="sidebar-navigation" aria-label="Разделы iPixly">
            <button type="button" class="sidebar-item" class:active={section==='library'} aria-label="Медиатека" aria-current={section==='library'?'page':undefined} title="Медиатека" data-tip="Медиатека" on:click={()=>{closeViewer();section='library';refresh()}}>
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m3 17 6-5 4 4 3-3 5 5"/></svg><span class="nav-label">Медиатека</span>
            </button>
            <button type="button" class="sidebar-item" class:active={section==='favorites'} aria-label="Избранное" aria-current={section==='favorites'?'page':undefined} title="Избранное" data-tip="Избранное" on:click={()=>{closeViewer();section='favorites'}}>
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><path d="M20.8 8.4c0 4.4-8.8 10-8.8 10s-8.8-5.6-8.8-10c0-5 6-6 8.8-1.7 2.8-4.3 8.8-3.3 8.8 1.7z"/></svg><span class="nav-label">Избранное</span>
            </button>
            <button type="button" class="sidebar-item" class:active={section==='collections'} aria-label="Коллекции" aria-current={section==='collections'?'page':undefined} title="Коллекции" data-tip="Коллекции" on:click={()=>{closeViewer();section='collections'}}>
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="4" y="4" width="7" height="7" rx="1.5"/><rect x="13" y="4" width="7" height="7" rx="1.5"/><rect x="4" y="13" width="7" height="7" rx="1.5"/><rect x="13" y="13" width="7" height="7" rx="1.5"/></svg><span class="nav-label">Коллекции</span>
            </button>
            <button type="button" class="sidebar-item import-parent" class:parent-current={importCurrent} aria-label="Импорт" aria-expanded={importExpanded} aria-controls="import-navigation" title="Импорт" data-tip="Импорт" on:click={toggleImport}>
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="10" height="18" rx="2.5"/><path d="M6 5h4M6 18h4M16 7h5m-2-2 2 2-2 2M21 15h-5m2-2-2 2 2 2"/></svg><span class="nav-label">Импорт</span>
                {#if !importExpanded&&(usbDevices.length||queuePending)}<span class="nav-dot online" aria-hidden="true"></span>{/if}
                <svg class="nav-chevron" class:expanded={importExpanded} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>
            </button>
            <div id="import-navigation" class="import-submenu" hidden={!importExpanded}>
                <button type="button" class="sidebar-item sub-item" class:active={section==='usb'} aria-label="iPhone по USB" aria-current={section==='usb'?'page':undefined} title="iPhone по USB" data-tip="iPhone по USB" on:click={enterUsb}>
                    <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M10 19h4"/></svg><span class="nav-label">iPhone по USB</span>{#if usbDevices.length>1}<span class="nav-badge" title={usbDevices.length+" устройств"}>{usbDevices.length}</span>{:else if usbDevices.length===1}<span class="nav-dot online" title="Подключён" aria-label="Подключён"></span>{/if}
                </button>
                <button type="button" class="sidebar-item sub-item" class:active={section==='wifi'} aria-label="Приём по Wi-Fi" aria-current={section==='wifi'?'page':undefined} title="Приём по Wi-Fi" data-tip="Приём по Wi-Fi" on:click={()=>section='wifi'}>
                    <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="M3 9a14 14 0 0 1 18 0M6 12.5a9 9 0 0 1 12 0M9 16a4.5 4.5 0 0 1 6 0"/><circle cx="12" cy="19" r="1" fill="currentColor" stroke="none"/></svg><span class="nav-label">Приём по Wi‑Fi</span>
                </button>
                <button type="button" class="sidebar-item sub-item" class:active={section==='queue'} aria-label="Очередь" aria-current={section==='queue'?'page':undefined} title="Очередь" data-tip="Очередь" on:click={()=>section='queue'}>
                    <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="M5 6h14M5 11h14M5 16h8"/><path d="m16 16 2 2 4-4"/></svg><span class="nav-label">Очередь</span>{#if queuePending}<span class="nav-badge" title={String(queuePending)+' в очереди'}>{queuePending>999?'999+':queuePending}</span>{/if}
                </button>
            </div>
        </nav>
        <button type="button" class="sidebar-theme" aria-label={themeChoice==="dark"?"Включить светлую тему":"Включить тёмную тему"} title={themeChoice==="dark"?"Светлая тема":"Тёмная тема"} data-tip={themeChoice==="dark"?"Светлая тема":"Тёмная тема"} on:click={toggleTheme}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                {#if themeChoice==="dark"}<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.93 4.93l1.42 1.42m11.3 11.3 1.42 1.42M19.07 4.93l-1.42 1.42m-11.3 11.3-1.42 1.42"/>
                {:else}<path d="M20 15.5A8.5 8.5 0 0 1 8.5 4 8.5 8.5 0 1 0 20 15.5Z"/>{/if}
            </svg>
        </button>
        {#if availableUpdateVersion}
            <button type="button" class="sidebar-update" aria-label={"Доступно обновление iPixly "+availableUpdateVersion} title={"Доступно обновление "+availableUpdateVersion} data-tip={"Обновление "+availableUpdateVersion} on:click={openUpdate}>
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.5"/><circle cx="12" cy="16.5" r=".8" fill="currentColor" stroke="none"/></svg>
            </button>
        {/if}
        <div class="sidebar-bottom">
        <button type="button" class="sidebar-archive" aria-label={config?.archive?'Архив: '+config.archive+'. Свободно: '+fmtBytes(config.free_bytes):'Выбрать архив'} title={readablePath(config?.archive,'Архив не выбран')} data-tip={readablePath(config?.archive,'Архив не выбран')} on:click={()=>section='settings'}>
            <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="7" width="18" height="12" rx="2"/><path d="m3 10 3-5h12l3 5M6 16h7"/><circle cx="17.5" cy="15.5" r=".7" fill="currentColor" stroke="none"/></svg>
            <span class="archive-nav-info"><span class="archive-nav-path">{readablePath(config?.archive,'Архив не выбран')}</span>{#if config?.archive}<small>{fmtBytes(config.free_bytes)} свободно</small>{/if}</span>
        </button>
            <button type="button" class="sidebar-settings" class:active={section==='settings'||section==='hidden'||section==='recovery'} aria-label="Настройки" aria-current={section==='settings'?'page':undefined} title="Настройки" data-tip="Настройки" on:click={()=>section='settings'}>
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="m10 3-.6 3-2 .9-2.5-1.7-2 3.5 2.7 1.5v2.4l-2.7 1.5 2 3.5 2.5-1.7 2 .9.6 3h4l.6-3 2-.9 2.5 1.7 2-3.5-2.7-1.5v-2.4l2.7-1.5-2-3.5-2.5 1.7-2-.9L14 3z"/></svg>
            </button>
        </div>
    </aside>

    <main class="main">
        {#if decoderBootstrap==='downloading'}<div class="decoder-bootstrap" role="status">Подготавливаем воспроизведение видео…</div>{/if}

        {#if error}
            <div class="error-text"><FriendlyError message={error} fallback="Не удалось выполнить действие."/></div>
        {/if}


        <div class="content" class:feed-content={section==='usb'||section==='library'||section==='favorites'||section==='hidden'||section==='collections'}>
            {#each usbArchives as root (root)}
                {@const current=section==='usb'&&sameArchive(root,config?.archive)}
                <section class="persistent-usb" hidden={!current} aria-hidden={!current}>
                    <UsbGallery active={current} devices={usbDevices} discovering={deviceSearchBusy||discoveryGrace} discoveryError={deviceSearchError} archive={root} {autoplayLive} {usbNavigation} {decoderBootstrap} on:discover={discoverUsb} on:queued={e=>{if(sameArchive(root,config?.archive))void usbQueued(e)}} on:busy={e=>{if(sameArchive(root,config?.archive))usbImporting=e.detail}} on:preparing={e=>{if(sameArchive(root,config?.archive))preparation=e.detail}}/>
                </section>
            {/each}
            <section class="persistent-wifi" hidden={section!=='wifi'} aria-hidden={section!=='wifi'}>
                <WifiPanel archive={config?.archive ?? null} bind:this={wifiPanel} bind:status={wifiStatus} bind:action={wifiAction} bind:unreachable={wifiUnreachable} visible={section==="wifi"&&!updateMotionOpen} bind:phoneMotion/>
            </section>
            {#if section === 'wifi'}
                <!-- Persistent Wi-Fi panel above. -->
            {:else if section === 'settings'}
                <section class="storage-settings">
                    <div class="settings-heading"><h2>Настройки</h2><button type="button" class="btn update-check-button" on:click={()=>checkUpdate(true)} disabled={updateAction==="check"}>Обновление</button></div>
                    <div class="live-setting"><div><strong>Live Photo</strong><small>Автоматически воспроизводить при открытии</small></div><button type="button" role="switch" aria-label="Автовоспроизведение Live Photo" aria-checked={autoplayLive} class:enabled={autoplayLive} on:click={()=>setAutoplayLive(!autoplayLive)}><span></span></button></div>
                    <div class="settings-grid">
                        <MiniSettings/>
                    <div class="storage-card">
                        <h3>Папка архива</h3>
                        <p>Здесь хранятся оригиналы фотографий и видео.</p>
                        <div class="setting-path-row"><input aria-label="Путь к архиву" readonly value={readablePath(config?.archive,'Архив не выбран')} title={readablePath(config?.archive,'Архив не выбран')}/><button class="btn" on:click={chooseArchive} disabled={archiveSwitching||usbImporting||importing||liveReindexRunning||favoriteBatchBusy}>Изменить…</button></div>
                        {#if config?.archive}<small class="storage-free">{fmtBytes(config.free_bytes)} свободно</small>{/if}
                    </div>
                    <div class="storage-card action-card">
                        <h3>Добавить с компьютера</h3>
                        <p>Скопировать фотографии и видео из выбранной папки в архив.</p>
                        <button class="btn" on:click={importFolder} disabled={loading||importing||usbImporting}>Выбрать папку…</button>
                    </div>
                    <div class="storage-card action-card">
                        <h3>Скрытые фотографии</h3>
                        <p>Посмотреть скрытые в медиатеке снимки.</p>
                        <button class="btn" on:click={()=>section='hidden'} disabled={!config?.archive}>Открыть скрытые</button>
                    </div>
                    <div class="storage-card action-card">
                        <h3>Проверка и восстановление</h3>
                        <p>Обновить список файлов или восстановить каталог по необходимости.</p>
                        <button class="btn" on:click={()=>section='recovery'} disabled={!config?.archive}>Обслуживание архива…</button>
                    </div>
                    </div>
                </section>
            {:else if !config?.archive}
                <div class="notice">
                    {#if initialReady&&config&&firstSetup&&!archiveSwitching}<WelcomePixi/>{/if}
                    <h2>Выберите папку архива</h2>
                    <p>
                        Оригиналы будут храниться обычными файлами в выбранной папке.<br />
                        Ничего не удаляется и не изменяется на телефоне.
                    </p>
                    <button class="btn primary" on:click={chooseArchive} disabled={usbImporting||importing}>Выбрать архив…</button>
                </div>
            {:else if section === 'recovery'}
                {#key config.archive}<RecoveryPanel archivePath={config.archive} on:done={refresh} on:browse={()=>{section='library';void refreshLibrary()}}/>{/key}
            {:else if section === 'cleanup'}
                {#key config.archive}<CleanupPanel archive={config.archive} deletionEnabled={true} importActive={deleteUnsafe} {wifiPauseAvailable} {wifiPausePending} manualPending={queuePending>0||!!progress?.running||!!preparation?.active} on:wifiPause={()=>void pauseWifiForCleanup()} on:queue={()=>{section='queue';void pollImport()}} on:open={e=>openCleanupItem(e.detail)} on:back={()=>{section='library';void refreshLibrary()}} on:changed={()=>void refreshLibrary()}/>{/key}
            {:else if section === 'collections'}
                {#key config.archive+":"+galleryEpoch}<Collections archivePath={config.archive} browseRevision={browseChange} {decoderBootstrap} {deleteRevision} {deleteDisabled} on:delete={e=>requestDelete(e.detail)} onOpen={openViewer}/>{/key}
            {:else if section === 'usb'}
                <!-- Persistent gallery mounted above. -->
            {:else if section === 'queue'}
                {#key config.archive}
                    <QueuePanel unified summary={queueSummary} runtime={progress} {jobs} refreshKey={cancelRevision} on:changed={()=>pollImport()} rate={queueRate}>
                        <svelte:fragment slot="controls" let:source>
                            {#if source==='all'}
                                {#if queueAction!=='none'||cancelAvailable||queueControlError}
                                    <div class="queue-lane" aria-label="Ручной импорт">
                                        <span>Ручной импорт с USB и ПК</span>
                                        {#if preparation?.active}<small>Подготовка {preparation.prepared} / {preparation.total} файлов</small>{/if}
                                        <QueueToggle action={queueAction} busy={resumeBusy} disabled={queueSyncPending||!!preparation?.active} on:toggle={e=>togglePause(e.detail)}/>
                                        {#if cancelAvailable}<button type="button" class="queue-cancel" disabled={cancelDisabled||cancelBusy} title={cancelReason} on:click={requestCancelQueue}>Отменить</button>{/if}
                                        {#if queueControlError}<span role="alert">{queueControlError}</span>{/if}
                                    </div>
                                {/if}
                            {/if}
                            {#if source==='usb'||source==='all'}
                                <ManualBackgroundQueue rows={backgroundManual} on:changed={pollBackgroundManual}/>
                            {/if}
                            {#if source==='wifi'||source==='all'}
                                {#each (wifiStatus?.devices??[]) as device (device.id)}
                                    <div class="queue-lane" aria-label="Очередь iPhone по Wi-Fi">
                                        <span title={device.archive}>{device.label}</span>
                                        {#if !sameArchive(device.archive,config.archive)}<small>{readablePath(device.archive,'')}</small>{/if}
                                        <small>{wifiUnreachable?'Проверяем подключение':wifiBrief(device)}</small>
                                        <div class="queue-lane-coverage"><WifiReconciliation {device} unreachable={wifiUnreachable}/></div>
                                        <QueueToggle action={wifiCanResume(device)?'resume':wifiCanPause(device)?'pause':'none'} busy={!!wifiAction} disabled={wifiUnreachable||!wifiStatus?.available} on:toggle={e=>void handleWifiControl({kind:e.detail,id:device.id})}/>
                                        {#if wifiCanCancel(device)}<button type="button" disabled={!!wifiAction||wifiUnreachable} on:click={()=>void handleWifiControl({kind:'cancel',id:device.id})}>Отменить</button>{/if}
                                    </div>
                                {/each}
                            {/if}
                            {#if source==='icloud'}
                                <CloudSyncHost archive={config.archive} visible/>
                            {/if}
                            {#if source==='icloud'||source==='all'}
                                <CloudBackgroundQueue archive={config.archive}/>
                            {/if}
                        </svelte:fragment>
                    </QueuePanel>
                {/key}
            {:else}
                {#key config.archive+section+":"+galleryEpoch}<ArchiveGallery archivePath={config.archive} section={section} items={visibleItems} {browseStatus} {decoderBootstrap} bind:query on:search={onSearch} on:open={e=>openViewer(e.detail.item,e.detail.siblings)} on:favorite={e=>toggleFav(e.detail)} on:hide={e=>toggleHide(e.detail)} selectionBusy={favoriteBatchBusy} {deleteRevision} {deleteDisabled} on:delete={e=>requestDelete(e.detail)} on:cleanup={openCleanup} on:favoritebatch={e=>favoriteBatch(e.detail)}/>{/key}
            {/if}
        </div>
    </main>
</div>

{#if viewerItem}
    <PhotoViewer mediaKey={viewerItem.asset_id+':'+viewerItem.rel_path+':'+(viewerItem.browse_session??'')} name={viewerItem.rel_path.split(/[\\/]/).pop()??viewerItem.rel_path} detail={localDate(archiveDay(viewerItem))+' · '+fmtBytes(viewerItem.size)}
        image={localImage} video={localVideo} poster={localPoster} busy={localBusy} quality={localQuality} message={localMessage}
        live={!!localCompanion} playingLive={localLive} canPrevious={localViewerIndex>0} canNext={localViewerIndex>=0&&localViewerIndex<viewerList.length-1}
        externalPlayback={localPlaybackFailed&&!localBusy&&!!(localLive?localCompanion&&isVideo(localCompanion):isVideo(viewerItem))} {nativeMedia} on:nativeenter={enterNativePane} on:nativeexit={e=>leaveNativePane(e.detail)} on:external={openExternalVideo} localActions={viewerItem.asset_id>0} deleteAvailable={section!=='cleanup'} {deleteDisabled} on:delete={()=>viewerItem&&requestDelete([viewerItem])} favorite={viewerItem.favorite} hidden={viewerItem.hidden} on:close={closeViewer}
        on:previous={()=>navigateLocal(-1)} on:next={()=>navigateLocal(1)} on:favorite={()=>viewerItem&&viewerItem.asset_id>0&&toggleFav(viewerItem)}
        on:hide={()=>viewerItem&&viewerItem.asset_id>0&&toggleHide(viewerItem)} on:live={toggleLocalLive} on:mediaerror={localMediaError} {decoderBootstrap} retryImage={!localBusy&&!nativeMedia&&!!localMessage} on:retry={()=>viewerItem&&loadLocal(viewerItem)}/>
{/if}
{#if toast}
    <div class="toast">{toast}</div>
{/if}

<dialog class="cancel-queue-dialog library-delete-dialog" aria-labelledby="library-delete-title" bind:this={deleteDialog} on:cancel={e=>{e.preventDefault();closeDelete()}}>
    <h2 id="library-delete-title">Удалить из архива?</h2>
    <p>Выбрано объектов: {(deletePlan?.count??deleteCount).toLocaleString('ru-RU')}. Переместить их из архива в корзину iPixly? Восстановление доступно через очистку медиатеки. Файлы на iPhone не изменятся.</p>
    {#if deletePlan}<p>{deletePlan.file_count.toLocaleString('ru-RU')} файл(ов) · {fmtBytes(deletePlan.bytes)}{#if deletePlan.live_count} · Live Photo: {deletePlan.live_count}{/if}</p>{/if}
    {#if deletePreparing||deleteCommitting}<p role="status">{deletePreparing?'Проверяем выбранные объекты…':'Перемещаем в корзину…'}</p>{/if}
    {#if deleteError}<div class="delete-error"><FriendlyError message={deleteError} fallback="Не удалось переместить все выбранные файлы."/></div>{/if}
    {#if deleteUnsafe&&deletePlan}<p role="status">Остановите импорт или приём по Wi-Fi перед удалением.</p>{/if}
    <div class="cancel-queue-actions"><button type="button" class="btn" bind:this={deleteKeep} disabled={deleteCommitting} on:click={closeDelete}>{deleteError&&!deletePlan?'Закрыть':'Отмена'}</button><button type="button" class="btn cancel-confirm" disabled={!deletePlan||deleteUnsafe||deletePreparing||deleteCommitting} on:click={confirmDelete}>В корзину</button></div>
</dialog>
<dialog class="cancel-queue-dialog" aria-labelledby="cancel-queue-title" aria-describedby="cancel-queue-description" bind:this={cancelDialog} on:close={()=>cancelArchivePath=null}>
    <h2 id="cancel-queue-title">Отменить очередь?</h2>
    <p id="cancel-queue-description">Текущий файл может завершиться, оставшиеся задания будут отменены. Уже сохранённые оригиналы не удаляются, результаты останутся в истории.</p>
    <div class="cancel-queue-actions">
        <button type="button" class="btn" bind:this={cancelKeep} on:click={closeCancelQueue}>Продолжить работу</button>
        <button type="button" class="btn cancel-confirm" on:click={confirmCancelQueue}>Отменить очередь</button>
    </div>
</dialog>
<dialog class="update-dialog" aria-labelledby="update-title" bind:this={updateDialog} on:close={()=>{updateIntentGeneration++;updateMotionOpen=false}}>
    <div class="update-title-row"><h2 id="update-title">Обновление iPixly</h2><button type="button" class="update-close" aria-label="Закрыть обновление" title="Закрыть" on:click={()=>updateDialog.close()}>×</button></div>
    {#if updateMotionOpen}<UpdatePixi halted={updateAction==='install'||updateInstallStarted}/>{/if}
    <div class="update-versions"><span>Установлена <strong>{currentVersion}</strong></span>{#if availableUpdateVersion}<span class="version-arrow" aria-hidden="true">→</span><span class="version-new">Доступна <strong>{availableUpdateVersion}</strong></span>{/if}</div>
    <div class="update-state" class:state-error={!!updateError} class:state-warning={updateBlocked&&!updateError}>
        {#if updateBusy}
            <p class="update-status" role="status">{updateAction==='check'?'Проверяем версию…':updateAction==='download'?'Скачиваем и проверяем установщик…':updateAction==='install'?'Запускаем проверенный установщик…':'Проверяем готовность к установке…'}</p>
            <progress class="update-progress" aria-label="Выполняется обновление"></progress>
        {:else if updateError}
            <p class="update-error" role="alert">{updateErrorTitle}.</p><p class="update-hint">Попробуйте ещё раз.</p>
        {:else if updateBlocked}
            <p class="update-warning" role="status">{updateBlockMessage(updateReadiness?.reason)}</p>
        {:else if updateInstallStarted}
            <p class="update-status" role="status">Установщик запущен.</p><p class="update-hint">iPixly откроется после завершения установки.</p>
        {:else if downloadedUpdate}
            <p class="update-status" role="status">Установщик скачан и проверен.</p><p class="update-hint">Обновление перезапустит iPixly.</p>
        {:else if updateInfo}
            <p class="update-status" role="status">{updateNotice||'Доступна новая версия.'}</p><p class="update-hint">Скачает, проверит и установит новую версию. iPixly перезапустится.</p>
        {:else if cachedUpdateVersion}
            <p class="update-status" role="status">Проверьте доступность новой версии.</p>
        {:else}
            <p class="update-status" role="status">{updateNotice||'Проверьте, есть ли новая версия.'}</p>
        {/if}
    </div>
    {#if updateError||updateBlocked&&updateReadiness?.reason||updateInfo}
        <details class="update-details" bind:this={updateDetails}><summary>Подробности</summary>
            {#if updateError}<p class="update-detail-error">{updateError}</p>{/if}
            {#if updateBlocked&&updateReadiness?.reason}<p class="update-detail-warning">{updateReadiness.reason}</p>{/if}
            {#if updateInfo}<dl><dt>Файл</dt><dd>{updateInfo.asset_name}</dd><dt>Размер</dt><dd>{updateInfo.size>=1024*1024?`${(updateInfo.size/1024/1024).toFixed(1)} МБ`:`${Math.ceil(updateInfo.size/1024)} КБ`}</dd>{#if downloadedUpdate}<dt>SHA-256</dt><dd>{downloadedUpdate.sha256}</dd>{/if}</dl>{/if}
        </details>
    {/if}
    <div class="update-actions">
        <button type="button" class="btn" on:click={()=>updateDialog.close()}>{updateInstallStarted?'Закрыть':'Позже'}</button>
        {#if updateInfo&&updateErrorStage!=='check'}
            <button type="button" class="btn primary" title="Скачать, проверить, установить и перезапустить" disabled={!!updateAction||updateFlowBusy||sameUpdate(updateInfo,downloadedUpdate)&&updateReadiness?.ready===false||updateInstallStarted} on:click={updateNow}>{updateInstallStarted?"Запущен":"Обновить"}</button>
        {:else if cachedUpdateVersion}<button type="button" class="btn primary" disabled={!!updateAction} on:click={()=>checkUpdate(true)}>Проверить обновление</button>
        {:else}
            <button type="button" class="btn primary" disabled={!!updateAction} on:click={()=>checkUpdate(true)}>Проверить</button>
        {/if}
    </div>
</dialog>
<style>
.decoder-bootstrap{padding:5px 12px;color:var(--text-secondary);font-size:11px;flex:none;border-bottom:1px solid var(--border)}
.storage-settings{max-width:1120px;margin:0 auto;padding:12px 14px}
.live-setting{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:8px 11px;margin:0 0 8px;border:1px solid var(--border);border-radius:11px;background:var(--bg-secondary)}.live-setting strong{display:block;font-size:13px;font-weight:620}.live-setting small{display:block;font-size:11px;color:var(--text-secondary);margin-top:3px}.live-setting button{width:37px;height:21px;padding:2px;border:0;border-radius:20px;display:flex;align-items:center;background:var(--border-strong);cursor:pointer;flex:none}.live-setting button.enabled{background:var(--accent-fill)}.live-setting button span{width:17px;height:17px;background:#fff;border-radius:50%;box-shadow:0 1px 3px #0003;transition:transform .15s}.live-setting button.enabled span{transform:translateX(16px)}
.storage-settings h2{font-size:18px;font-weight:650;margin:0 0 9px}
.settings-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,285px),1fr));gap:8px}.storage-card{min-width:0;padding:10px 11px;margin:0;border-radius:13px;background:var(--bg-secondary);border:1px solid var(--border)}
.storage-card h3{font-size:13px;font-weight:620;margin:0 0 3px}
.storage-card p,.storage-free{font-size:11px;color:var(--text-secondary);line-height:1.4;margin:3px 0}
.storage-card input{box-sizing:border-box;display:block;width:100%;min-width:0;font:inherit;font-size:12px;padding:6px 8px;margin:5px 0;color:var(--text-primary);background:var(--bg-grid);border:1px solid var(--border);border-radius:6px}
.setting-path-row{display:flex;gap:6px;align-items:center}.setting-path-row button{flex:none}
.storage-card.action-card{display:flex;flex-direction:column;align-items:flex-start}.storage-card.action-card .btn{margin-top:auto;align-self:flex-start;white-space:normal;text-align:left}
.cancel-queue-dialog{width:min(420px,calc(100vw - 32px));border:1px solid var(--border);border-radius:15px;background:var(--glass-solid);color:var(--text-primary);padding:18px;box-shadow:var(--shadow)}
.cancel-queue-dialog::backdrop{background:#1118}.library-delete-dialog .delete-error{color:var(--danger);overflow-wrap:anywhere;max-height:150px;overflow:auto}
.cancel-queue-dialog h2{font-size:17px;margin:0 0 8px}.cancel-queue-dialog p{font-size:13px;line-height:1.5;color:var(--text-secondary);margin:0 0 15px}
.cancel-queue-actions{display:flex;justify-content:flex-end;gap:7px;flex-wrap:wrap}
.cancel-queue-actions .cancel-confirm{color:var(--danger);border-color:var(--danger-border);background:var(--danger-bg)}
.cancel-queue-actions .cancel-confirm:hover{background:var(--danger-bg);border-color:var(--danger)}
.settings-heading{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:9px}.settings-heading h2{margin:0}.update-check-button{font-size:11px;color:var(--text-secondary)}
.sidebar-update{align-self:flex-end;flex:none;display:grid;place-items:center;width:30px;height:30px;padding:5px;border:0;border-radius:7px;background:transparent;color:var(--warning);cursor:pointer;position:relative}
.sidebar-update svg{width:18px;height:18px}.sidebar-update:hover{background:var(--warning-bg)}.sidebar.rail .sidebar-update{align-self:center}
.update-dialog{box-sizing:border-box;width:min(385px,calc(100vw - 24px));max-height:calc(100vh - 24px);overflow:auto;border:1px solid var(--border);border-radius:14px;background:var(--glass-solid);color:var(--text-primary);padding:17px 18px;box-shadow:var(--shadow)}
.update-dialog::backdrop{background:#0007}.update-title-row{display:flex;justify-content:space-between;align-items:center;gap:12px}.update-title-row h2{font-size:17px;line-height:1.3;margin:0;font-weight:650}.update-close{width:28px;height:28px;display:grid;place-items:center;flex:none;border:0;border-radius:7px;background:transparent;color:var(--text-secondary);cursor:pointer;font-size:22px;line-height:1}.update-close:hover{background:var(--hover)}
.update-versions{display:flex;align-items:center;gap:10px;padding:12px 0;border-bottom:1px solid var(--border)}.update-versions span{display:flex;flex-direction:column;gap:3px;flex:0 1 auto;padding:0;background:transparent;border:0;color:var(--text-secondary);font-size:11px;min-width:0;overflow-wrap:anywhere}.update-versions strong{font-size:15px;color:var(--text-primary);font-weight:620}.update-versions .version-arrow{font-size:17px;flex:none;color:var(--text-tertiary);padding:9px 3px 0}.update-versions .version-new strong{color:var(--accent)}
.update-state{padding:11px 0 4px;min-height:44px}.update-dialog .update-state p{font-size:13px;line-height:1.4;overflow-wrap:anywhere;margin:0 0 5px;color:var(--text-primary);font-weight:600}.update-dialog .update-state .update-hint{font-weight:400;font-size:12px;color:var(--text-secondary);margin:0}.update-dialog .update-state .update-warning{color:var(--warning);font-weight:600}.update-dialog .update-state .update-error{color:var(--danger)}.update-progress{display:block;width:100%;height:5px;margin:9px 0 3px;accent-color:var(--accent-fill)}
.update-details{font-size:11px;color:var(--text-secondary);margin:5px 0 0;overflow-wrap:anywhere}.update-details summary{cursor:pointer;width:max-content;max-width:100%;padding:5px 0;line-height:1.4;color:var(--accent)}.update-dialog .update-details p{font-size:11px;line-height:1.4;font-weight:400;margin:4px 0 6px;color:var(--text-secondary);max-height:85px;overflow:auto;white-space:pre-wrap}.update-details dl{display:grid;grid-template-columns:max-content minmax(0,1fr);gap:4px 10px;margin:5px 0 7px}.update-details dt{color:var(--text-secondary)}.update-details dd{margin:0;color:var(--text-primary);overflow-wrap:anywhere}
.update-actions{display:flex;justify-content:flex-end;gap:7px;margin-top:12px;flex-wrap:wrap}.update-actions .btn{min-height:32px;max-width:100%;white-space:normal}.update-actions .primary{min-width:100px}
@media(max-width:360px){.update-dialog{padding:14px}.update-actions .btn{flex:1}.update-versions{gap:7px}.update-versions strong{font-size:14px}}
.queue-lane{display:flex;align-items:center;flex-wrap:wrap;gap:8px;margin:0 0 10px;padding:8px 10px;border:1px solid var(--border);border-radius:9px;color:var(--text-secondary);font-size:12px}
.queue-lane-coverage{flex:1 0 100%;min-width:0}
.queue-lane span:first-child{color:var(--text-primary);font-weight:600;margin-right:auto}
.queue-lane button{background:var(--bg-grid);color:inherit;border:1px solid var(--border);border-radius:6px;padding:4px 8px;cursor:pointer}
.queue-lane button:disabled{opacity:.5;cursor:default}
</style>
